//! The active note, its audience and the operation receipt commit together.
use super::{Agent, Notebook, Receipt, Revision, decode};
use anyhow::{Context, Result, ensure};
use turso::{
    Connection,
    transaction::{Transaction, TransactionBehavior},
};

pub(super) async fn write<T>(
    db: &mut Connection,
    change: impl AsyncFnOnce(&Transaction<'_>) -> Result<T>,
) -> Result<T> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    match change(&tx).await {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            // Turso otherwise holds the writer lock until this connection is used again.
            tx.rollback()
                .await
                .context("Could not roll back the memory change.")?;
            Err(error)
        }
    }
}

pub(super) async fn initialize(db: &Connection) -> Result<()> {
    // Earlier profiles have only the current version. Its origin and date are unknown.
    db.execute_batch(
        r#"CREATE TABLE IF NOT EXISTS note_revisions (
               scope TEXT NOT NULL, name TEXT NOT NULL, revision INTEGER NOT NULL,
               document TEXT NOT NULL UNIQUE, body TEXT, action TEXT NOT NULL,
               reason TEXT NOT NULL, source_job INTEGER, at_ms INTEGER, excerpt TEXT,
               audience TEXT NOT NULL, operation TEXT UNIQUE, digest TEXT,
               CHECK ((operation IS NULL) = (digest IS NULL)),
               PRIMARY KEY(scope,name,revision)
           );
           CREATE TABLE IF NOT EXISTS note_shares (
               recipient TEXT NOT NULL, name TEXT NOT NULL, document TEXT NOT NULL,
               PRIMARY KEY(recipient,name)
           );
           CREATE INDEX IF NOT EXISTS shares_by_note ON note_shares(document);
           CREATE TABLE IF NOT EXISTS note_capture (
               agent TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0),
               enabled INTEGER NOT NULL CHECK(enabled IN (0,1))
           );
           INSERT INTO note_revisions
             (scope,name,revision,document,body,action,reason,audience)
           SELECT scope,name,revision,document,body,'import','"legacy"','[]' FROM approved_notes n
           WHERE NOT EXISTS (SELECT 1 FROM note_revisions h WHERE h.document=n.document);"#,
    )
    .await?;
    Ok(())
}

impl Notebook {
    /// Resolve the current fact or the same job's retry without loading older history.
    pub async fn correction_source(
        &self,
        agent: Agent,
        key: &str,
        expected: i64,
        job: i64,
    ) -> Result<Option<Revision>> {
        let mut latest = revisions(&self.db, agent.id(), key, 2).await?.into_iter();
        let Some(current) = latest.next() else {
            return Ok(None);
        };
        let source = if current.job == Some(job) && current.action == "correct" {
            latest.next()
        } else {
            Some(current)
        };
        Ok(source.filter(|s| s.note.revision == expected && s.note.text.is_some()))
    }

    /// Only the originating agent may inspect sources or earlier versions.
    pub async fn history(&self, agent: Agent, key: &str) -> Result<Vec<Revision>> {
        revisions(&self.db, agent.id(), key, -1).await
    }
}

pub(super) async fn revisions(
    db: &Connection,
    scope: &str,
    key: &str,
    limit: i64,
) -> Result<Vec<Revision>> {
    let mut rows = db.query(
        "SELECT scope,name,revision,body,document,action,reason,source_job,at_ms,excerpt,audience
         FROM note_revisions WHERE scope=?1 AND name=?2 ORDER BY revision DESC LIMIT ?3",
        (scope,key,limit)
    ).await?;
    let mut versions = Vec::new();
    while let Some(row) = rows.next().await? {
        versions.push(Revision {
            note: decode(&row)?,
            action: row.get(5)?,
            reason: serde_json::from_str(&row.get::<String>(6)?)?,
            job: row.get(7)?,
            at_ms: row.get(8)?,
            excerpt: row.get(9)?,
            audience: serde_json::from_str(&row.get::<String>(10)?)?,
        });
    }
    Ok(versions)
}

pub(super) async fn replay(
    tx: &Transaction<'_>,
    operation: &str,
    digest: &str,
) -> Result<Option<Receipt>> {
    let Some(row) = tx
        .query(
            "SELECT scope,name,revision,document,digest FROM note_revisions WHERE operation=?1",
            [operation],
        )
        .await?
        .next()
        .await?
    else {
        return Ok(None);
    };
    ensure!(
        row.get::<String>(4)? == digest,
        "This memory request was already used for another change."
    );
    Ok(Some(Receipt {
        scope: row.get(0)?,
        key: row.get(1)?,
        revision: row.get(2)?,
        id: row.get(3)?,
    }))
}

pub(super) async fn store(
    tx: &Transaction<'_>,
    change: &Revision,
    previous: Option<&Revision>,
    receipt: Option<(&str, &str)>,
) -> Result<()> {
    let n = &change.note;
    let updated = tx
        .execute(
            "INSERT INTO approved_notes(scope,name,revision,body,document) VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(scope,name) DO UPDATE SET
            revision=excluded.revision,body=excluded.body,document=excluded.document
         WHERE approved_notes.revision = excluded.revision - 1",
            (
                n.scope.as_str(),
                n.key.as_str(),
                n.revision,
                n.text.as_deref(),
                n.id.as_str(),
            ),
        )
        .await?;
    ensure!(
        updated == 1,
        "This note changed. Check its version before editing."
    );
    if let Some(previous) = previous {
        // A withdrawn fact can survive both in a resumed thread and in old replies.
        // Retire those sources atomically with the grant, without deleting the owner's chats.
        if n.text.is_none() && previous.note.text.is_some() {
            crate::ledger::withdraw_history(tx, &n.scope).await?;
        }
        for recipient in &previous.audience {
            if !change.audience.contains(recipient) {
                crate::ledger::withdraw_history(tx, recipient.id()).await?;
            }
        }
        tx.execute(
            "DELETE FROM note_shares WHERE document=?1",
            [previous.note.id.as_str()],
        )
        .await?;
    }
    if n.text.is_none() {
        // Versions and receipt digests can reject stale writes without keeping the note or excerpt.
        tx.execute(
            "UPDATE note_revisions SET body=NULL, excerpt=NULL WHERE scope=?1 AND name=?2",
            [n.scope.as_str(), n.key.as_str()],
        )
        .await?;
    }
    let (operation, digest) = receipt.unzip();
    tx.execute(
        "INSERT INTO note_revisions
           (scope,name,revision,document,body,action,reason,source_job,at_ms,excerpt,audience,operation,digest)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        (n.scope.as_str(), n.key.as_str(), n.revision, n.id.as_str(), n.text.as_deref(),
         change.action.as_str(), serde_json::to_string(&change.reason)?, change.job,
         change.at_ms, change.excerpt.as_deref(), serde_json::to_string(&change.audience)?,
         operation, digest),
    ).await?;
    for recipient in &change.audience {
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO note_shares(recipient,name,document) VALUES(?1,?2,?3)",
                (recipient.id(), n.key.as_str(), n.id.as_str()),
            )
            .await?;
        ensure!(
            inserted == 1,
            "Another agent already shares this topic with the recipient."
        );
    }
    Ok(())
}

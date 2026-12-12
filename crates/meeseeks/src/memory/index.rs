//! Remote search can rank document IDs. Only the local owner approves the text.
use super::{Agent, Note, Notebook, decode, valid_scope};
use anyhow::{Context, Result, ensure};
use uuid::Uuid;

pub struct Publication {
    pub bank: String,
    pub document: String,
    pub text: String,
    pub indexed: bool,
}

#[derive(Default)]
pub struct Hits {
    pub destination: String,
    pub agent: Vec<String>,
    pub company: Vec<String>,
}

impl Notebook {
    /// Record the exact revision before sending it. A lost response leaves it unconfirmed.
    pub async fn approve_index(
        &mut self,
        scope: &str,
        key: &str,
        revision: i64,
        destination: &str,
    ) -> Result<Publication> {
        valid_scope(scope)?;
        let note = self
            .get(scope, key)
            .await?
            .filter(|n| n.revision == revision)
            .context("Check the current note version before indexing.")?;
        let text = note.text.context("Retired notes cannot be indexed.")?;
        let tx = self.db.unchecked_transaction().await?;
        tx.execute(
            "INSERT OR IGNORE INTO memory_banks(scope, bank, destination) VALUES(?1,?2,?3)",
            (scope, format!("m-{}-{scope}", Uuid::new_v4()), destination),
        )
        .await?;
        tx.execute(
            "INSERT OR IGNORE INTO note_index(document,bank,confirmed)
             SELECT ?1,bank,0 FROM memory_banks WHERE scope=?2 AND destination=?3",
            (note.id.as_str(), scope, destination),
        )
        .await?;
        let row = tx
            .query(
                "SELECT b.bank,i.confirmed FROM approved_notes n
             JOIN memory_banks b ON b.scope=n.scope
             JOIN note_index i ON n.document=i.document AND i.bank=b.bank
             WHERE n.document=?1 AND b.destination=?2",
                (note.id.as_str(), destination),
            )
            .await?
            .next()
            .await?
            .context("Note changed before indexing.")?;
        let bank = row.get(0)?;
        let indexed = row.get::<i64>(1)? == 1;
        tx.commit().await?;
        Ok(Publication {
            bank,
            document: note.id,
            text,
            indexed,
        })
    }

    pub async fn confirm_index(&mut self, item: &Publication) -> Result<()> {
        let changed = self
            .db
            .execute(
                "UPDATE note_index SET confirmed=1 WHERE document=?1 AND bank=?2
             AND EXISTS (SELECT 1 FROM approved_notes n JOIN memory_banks b ON n.scope=b.scope
                         WHERE n.document=?1 AND b.bank=?2 AND n.body=?3)",
                (
                    item.document.as_str(),
                    item.bank.as_str(),
                    item.text.as_str(),
                ),
            )
            .await?;
        ensure!(
            changed == 1,
            "The note changed during indexing. The earlier version may remain in Hindsight."
        );
        Ok(())
    }

    pub async fn banks(&self, agent: Agent, destination: &str) -> Result<[Option<String>; 2]> {
        let mut banks = [None, None];
        let mut rows = self
            .db
            .query(
                "SELECT b.scope,b.bank FROM memory_banks b
             WHERE b.scope IN (?1,'company') AND b.destination=?2 AND EXISTS (
               SELECT 1 FROM approved_notes n JOIN note_index i ON n.document=i.document
               WHERE n.scope=b.scope AND n.body IS NOT NULL AND i.confirmed=1 AND i.bank=b.bank
             )",
                (agent.id(), destination),
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let company = row.get::<String>(0)? == "company";
            banks[usize::from(company)] = Some(row.get(1)?);
        }
        Ok(banks)
    }

    pub(super) async fn add_hits(
        &self,
        agent: Agent,
        hits: &Hits,
        notes: &mut Vec<Note>,
    ) -> Result<()> {
        for (scope, ids) in [(agent.id(), &hits.agent), ("company", &hits.company)] {
            for id in ids.iter().take(8) {
                if notes.len() == 3 {
                    return Ok(());
                }
                let row = self
                    .db
                    .query(
                        "SELECT n.scope,n.name,n.revision,n.body,n.document FROM approved_notes n
                     JOIN note_index i ON i.document=n.document
                     JOIN memory_banks b ON b.bank=i.bank AND n.scope=b.scope
                     WHERE b.destination=?4 AND n.scope=?1 AND n.document=?2 AND n.body IS NOT NULL AND i.confirmed=1
                       AND (n.scope=?3 OR NOT EXISTS (
                         SELECT 1 FROM approved_notes a
                         WHERE a.scope=?3 AND a.name=n.name AND a.body IS NOT NULL))",
                        (scope, id.as_str(), agent.id(),hits.destination.as_str()),
                    )
                    .await?
                    .next()
                    .await?;
                if let Some(row) = row {
                    let note = decode(row)?;
                    if !notes.iter().any(|n| n.key == note.key) {
                        notes.push(note);
                    }
                }
            }
        }
        Ok(())
    }
}

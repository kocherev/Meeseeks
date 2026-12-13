use super::{Abort, Installation, Phase, Receipt, Ticket, Workspace};
use anyhow::{Context, Result, anyhow, bail, ensure};
use meeseeks_computer::{Files, validate_files};
use meeseeks_device::AgentId;
use turso::{
    Connection, Row,
    transaction::{Transaction, TransactionBehavior},
};

pub(super) struct Snapshot {
    pub revision: i64,
    pub profile: i64,
    pub files: Files,
}

pub(super) struct Saved {
    pub receipt: Receipt,
    pub profile: i64,
    pub input: String,
    pub output: Option<String>,
    nonce: String,
}

pub(super) async fn installation(db: &Connection) -> Result<(i64, Option<String>)> {
    let row = db
        .query(
            "SELECT revision,identity FROM computer_installation WHERE id=1",
            (),
        )
        .await?
        .next()
        .await?
        .context("Computer installation missing.")?;
    Ok((row.get(0)?, row.get(1)?))
}

// The ledger needs run receipts even when no workspace has been opened yet.
pub(crate) async fn install_runs(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS computer_runs (
            seq INTEGER PRIMARY KEY, agent TEXT NOT NULL REFERENCES agent_profiles(agent),
            job INTEGER NOT NULL UNIQUE REFERENCES jobs(id), nonce TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision>=0), profile INTEGER NOT NULL,
            input_digest TEXT NOT NULL, output_digest TEXT, at_ms INTEGER NOT NULL,
            phase TEXT NOT NULL CHECK(phase IN
                ('running','committed','failed','cancelled','uncertain')),
            status INTEGER CHECK(status BETWEEN 0 AND 255)
        );
        CREATE INDEX IF NOT EXISTS computer_history ON computer_runs(agent,seq);
        CREATE UNIQUE INDEX IF NOT EXISTS computer_busy ON computer_runs(agent)
            WHERE phase='running';
        CREATE TRIGGER IF NOT EXISTS computer_job_ended AFTER UPDATE OF status ON jobs
        WHEN OLD.status='running' AND NEW.status<>'running' BEGIN
            UPDATE computer_runs SET phase='uncertain',at_ms=MAX(at_ms,unixepoch()*1000)
            WHERE job=NEW.id AND phase='running';
        END;",
    )
    .await?;
    Ok(())
}

impl Workspace {
    /// Open after Ledger and Registry in the same profile database.
    pub async fn open(db: Connection) -> Result<Self> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS computer_installation (
                id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL CHECK(revision>=0),
                identity TEXT CHECK(identity IS NULL OR length(identity)=64)
            );
            INSERT OR IGNORE INTO computer_installation(id,revision) VALUES(1,0);
            CREATE TABLE IF NOT EXISTS computer_workspaces (
                agent TEXT PRIMARY KEY NOT NULL REFERENCES agent_profiles(agent),
                revision INTEGER NOT NULL CHECK(revision>0), files TEXT NOT NULL
            );",
        )
        .await?;
        Ok(Self { db })
    }

    pub(super) async fn observe(
        &self,
        probe: impl Future<Output = Option<String>>,
    ) -> Result<Installation> {
        let (revision, prior) = installation(&self.db).await?;
        let identity = probe.await;
        let available = identity.is_some();
        // A slow probe must not overwrite a transition observed while it was running.
        let revision = if prior == identity {
            ensure!(
                installation(&self.db).await?.0 == revision,
                "Computer installation changed."
            );
            revision
        } else {
            let next = revision
                .checked_add(1)
                .context("Computer revision exhausted.")?;
            let changed = self
                .db
                .execute(
                    "UPDATE computer_installation SET revision=?1, identity=?2
                     WHERE id=1 AND revision=?3",
                    (next, identity, revision),
                )
                .await?;
            ensure!(changed == 1, "Computer installation changed.");
            next
        };
        Ok(Installation {
            available,
            revision,
        })
    }

    /// Run once under the startup profile lock. No stored record can dispatch work.
    pub async fn recover(&mut self) -> Result<u64> {
        Ok(self
            .db
            .execute(
                "UPDATE computer_runs SET phase='uncertain',at_ms=?1 WHERE phase='running'",
                [now()],
            )
            .await?)
    }

    pub async fn abort(&mut self, ticket: &Ticket, why: Abort) -> Result<Receipt> {
        let phase = match why {
            Abort::Cancelled => "cancelled",
            Abort::Uncertain => "uncertain",
        };
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let result = async {
            tx.execute(
                "UPDATE computer_runs SET phase=?1,at_ms=?2
                 WHERE agent=?3 AND job=?4 AND nonce=?5 AND phase='running'",
                (
                    phase,
                    now(),
                    ticket.agent.id(),
                    ticket.job,
                    ticket.nonce.as_str(),
                ),
            )
            .await?;
            let receipt = verify(&tx, ticket).await?.receipt;
            ensure!(
                matches!(receipt.phase, Phase::Cancelled | Phase::Uncertain),
                "This computer run already finished."
            );
            Ok(receipt)
        }
        .await;
        finish(tx, result).await
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub(super) async fn finish<T>(tx: Transaction<'_>, result: Result<T>) -> Result<T> {
    if result.is_ok() {
        tx.commit().await?;
    } else {
        // Turso defers rollback on drop and can leave the next writer blocked.
        tx.rollback().await?;
    }
    result
}

pub(super) async fn snapshot(
    db: &Connection,
    agent: AgentId,
    job: Option<i64>,
) -> Result<Snapshot> {
    let row = db
        .query(
            "SELECT COALESCE(w.revision,0),COALESCE(w.files,'{}'),
                    COALESCE((SELECT MAX(revision) FROM roster_receipts WHERE agent=p.agent),0)
             FROM agent_profiles p LEFT JOIN computer_workspaces w ON w.agent=p.agent
             WHERE p.agent=?1 AND p.archived=0 AND (?2 IS NULL OR EXISTS(
                SELECT 1 FROM jobs WHERE id=?2 AND agent=p.agent AND status='running'))",
            (agent.id(), job),
        )
        .await?
        .next()
        .await?
        .context("The agent or its turn is no longer active.")?;
    let raw: String = row.get(1)?;
    ensure!(
        raw.len() <= meeseeks_computer::MAX_FRAME_BYTES,
        "Invalid workspace snapshot."
    );
    let files: Files =
        serde_json::from_str(&raw).map_err(|_| anyhow!("Invalid workspace snapshot."))?;
    validate_files(&files)?;
    // Stored snapshots are canonical maps. Reject duplicate names instead of
    // silently overwriting an earlier value when reading a damaged snapshot.
    ensure!(
        serde_json::to_string(&files)? == raw,
        "Invalid workspace snapshot."
    );
    Ok(Snapshot {
        revision: row.get(0)?,
        profile: row.get(2)?,
        files,
    })
}

pub(super) async fn reserve(
    db: &Connection,
    ticket: &Ticket,
    state: &Snapshot,
    digest: &str,
) -> Result<()> {
    db.execute(
        "INSERT INTO computer_runs(agent,job,nonce,revision,profile,input_digest,at_ms,phase)
         VALUES(?1,?2,?3,?4,?5,?6,?7,'running')",
        (
            ticket.agent.id(),
            ticket.job,
            ticket.nonce.as_str(),
            state.revision,
            state.profile,
            digest,
            now(),
        ),
    )
    .await?;
    Ok(())
}

pub(super) async fn replace(
    db: &Connection,
    agent: AgentId,
    expected: i64,
    files: &Files,
) -> Result<()> {
    let revision = expected
        .checked_add(1)
        .context("Workspace revision limit.")?;
    let changed = db
        .execute(
            "INSERT INTO computer_workspaces(agent,revision,files) VALUES(?1,?2,?3)
             ON CONFLICT(agent) DO UPDATE SET files=excluded.files,revision=excluded.revision
             WHERE computer_workspaces.revision=?4",
            (
                agent.id(),
                revision,
                serde_json::to_string(files)?,
                expected,
            ),
        )
        .await?;
    ensure!(changed == 1, "The workspace changed.");
    Ok(())
}

pub(super) async fn record(
    db: &Connection,
    ticket: &Ticket,
    status: u8,
    digest: &str,
) -> Result<Receipt> {
    let phase = if status == 0 { "committed" } else { "failed" };
    let changed = db
        .execute(
            "UPDATE computer_runs SET phase=?1,status=?2,output_digest=?3,at_ms=?4,
         revision=revision+?5 WHERE job=?6 AND agent=?7 AND nonce=?8 AND phase='running'",
            (
                phase,
                i64::from(status),
                digest,
                now(),
                i64::from(status == 0),
                ticket.job,
                ticket.agent.id(),
                ticket.nonce.as_str(),
            ),
        )
        .await?;
    ensure!(changed == 1, "This run is no longer active.");
    Ok(verify(db, ticket).await?.receipt)
}

fn receipt(row: &Row) -> Result<Receipt> {
    let phase = match row.get::<String>(3)?.as_str() {
        "running" => Phase::Running,
        "committed" => Phase::Committed,
        "failed" => Phase::Failed,
        "cancelled" => Phase::Cancelled,
        "uncertain" => Phase::Uncertain,
        _ => bail!("Unknown computer run state."),
    };
    Ok(Receipt {
        agent: row.get::<String>(0)?.parse()?,
        job: row.get(1)?,
        revision: row.get(2)?,
        phase,
        status: row.get::<Option<i64>>(4)?.map(u8::try_from).transpose()?,
        at_ms: row.get(5)?,
    })
}

pub(super) async fn find(db: &Connection, agent: AgentId, job: i64) -> Result<Option<Saved>> {
    let Some(row) = db
        .query(
            "SELECT agent,job,revision,phase,status,at_ms,profile,input_digest,output_digest,nonce
             FROM computer_runs WHERE agent=?1 AND job=?2",
            (agent.id(), job),
        )
        .await?
        .next()
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(Saved {
        receipt: receipt(&row)?,
        profile: row.get(6)?,
        input: row.get(7)?,
        output: row.get(8)?,
        nonce: row.get(9)?,
    }))
}

pub(super) async fn verify(db: &Connection, ticket: &Ticket) -> Result<Saved> {
    find(db, ticket.agent, ticket.job)
        .await?
        .filter(|saved| saved.nonce == ticket.nonce)
        .context("Unknown computer reservation.")
}

pub(super) async fn recent(
    db: &Connection,
    agent: AgentId,
    job: Option<i64>,
    limit: usize,
) -> Result<Vec<Receipt>> {
    let mut rows = db
        .query(
            "SELECT r.agent,r.job,r.revision,r.phase,r.status,r.at_ms
             FROM computer_runs r JOIN agent_profiles p ON p.agent=r.agent AND p.archived=0
             WHERE r.agent=?1 AND (?2 IS NULL OR r.job=?2) ORDER BY r.seq DESC LIMIT ?3",
            (agent.id(), job, limit as i64),
        )
        .await?;
    let mut receipts = Vec::new();
    while let Some(row) = rows.next().await? {
        receipts.push(receipt(&row)?);
    }
    Ok(receipts)
}

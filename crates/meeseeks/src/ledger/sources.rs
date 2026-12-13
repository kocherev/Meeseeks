//! A provider can reuse tool output long after the call. Keep only provenance
//! here so that revocation can detach a context without copying the tool data.
use super::{Agent, Connection, Ledger, history};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Serialize, Deserialize, Clone, Debug, Eq, PartialEq)]
pub enum LibrarySource {
    Skill { id: String, version: String },
    Feed { id: String },
    Management,
}

pub(super) async fn install(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS library_sources (
            agent TEXT NOT NULL, source TEXT NOT NULL, job INTEGER NOT NULL REFERENCES jobs(id),
            PRIMARY KEY(agent,source)
        );
        CREATE TABLE IF NOT EXISTS hidden_sources (
            job INTEGER PRIMARY KEY REFERENCES jobs(id)
        );",
    )
    .await?;
    Ok(())
}

impl Ledger {
    /// Bind the actual source to the first turn that saw it. Never trust an agent
    /// or a message number selected by the model.
    pub async fn bind_source(&self, job: i64, source: &LibrarySource) -> Result<()> {
        let key = serde_json::to_string(source)?;
        let count = self
            .db
            .execute(
                "INSERT INTO library_sources(agent,source,job)
             SELECT j.agent,?2,j.id FROM jobs j JOIN capability_grants g ON g.job=j.id
             WHERE j.id=?1 AND j.status='running'
             ON CONFLICT(agent,source) DO UPDATE SET job=min(library_sources.job,excluded.job)",
                (job, key),
            )
            .await?;
        ensure!(count == 1, "This message is no longer active.");
        Ok(())
    }

    pub async fn library_sources(&self) -> Result<HashMap<Agent, Vec<LibrarySource>>> {
        let mut rows = self
            .db
            .query("SELECT agent,source FROM library_sources", ())
            .await?;
        let mut result = HashMap::<Agent, Vec<LibrarySource>>::new();
        while let Some(row) = rows.next().await? {
            result
                .entry(row.get::<String>(0)?.parse()?)
                .or_default()
                .push(serde_json::from_str(&row.get::<String>(1)?)?);
        }
        Ok(result)
    }

    /// Later messages in this context can repeat material from the first read.
    /// Keep earlier sources available to the new context and all messages visible to the owner.
    pub async fn detach_library(&mut self, agent: Agent) -> Result<()> {
        let tx = self.db.unchecked_transaction().await?;
        let result: Result<()> = async {
            let first = tx
                .query(
                    "SELECT min(job) FROM library_sources WHERE agent=?1",
                    [agent.id()],
                )
                .await?
                .next()
                .await?
                .expect("aggregate")
                .get::<Option<i64>>(0)?;
            let Some(first) = first else { return Ok(()) };
            history::rotate(&tx, agent.id()).await?;
            tx.execute(
                "INSERT OR IGNORE INTO hidden_sources(job)
                 SELECT id FROM jobs WHERE agent=?1 AND id>=?2 AND status!='queued'",
                (agent.id(), first),
            )
            .await?;
            tx.execute("DELETE FROM library_sources WHERE agent=?1", [agent.id()])
                .await?;
            Ok(())
        }
        .await;
        if result.is_ok() {
            tx.commit().await?
        } else {
            tx.rollback().await?
        }
        result
    }
}

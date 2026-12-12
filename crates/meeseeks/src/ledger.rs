//! A private profile owns exactly one conversation and its request ID namespace.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use turso::{Connection, Row};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: i64,
    pub request: String,
    pub prompt: String,
    pub status: String,
    pub output: String,
}

impl Job {
    fn from_row(row: Row) -> Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            request: row.get(1)?,
            prompt: row.get(2)?,
            status: row.get(3)?,
            output: row.get(4)?,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub job: i64,
    pub status: String,
}

pub struct Ledger {
    db: Connection,
}

impl Ledger {
    pub async fn open(db: Connection) -> Result<Self> {
        // Each event commits in the same statement transaction as its job change.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs (
                id INTEGER PRIMARY KEY,
                request TEXT NOT NULL UNIQUE,
                prompt TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'queued'
                    CHECK (status IN ('queued','running','complete','failed','attention')),
                output TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS job_queue ON jobs(status, id);
            CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY,
                job INTEGER NOT NULL REFERENCES jobs(id),
                status TEXT NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS job_accepted AFTER INSERT ON jobs BEGIN
                INSERT INTO events(job,status) VALUES (NEW.id,NEW.status);
            END;
            CREATE TRIGGER IF NOT EXISTS job_changed AFTER UPDATE OF status ON jobs
            WHEN OLD.status <> NEW.status BEGIN
                INSERT INTO events(job,status) VALUES (NEW.id,NEW.status);
            END;",
        )
        .await?;
        Ok(Self { db })
    }

    pub async fn accept(&mut self, request: &str, prompt: &str) -> Result<Job> {
        ensure!(!request.trim().is_empty(), "Missing request ID.");
        ensure!(!prompt.trim().is_empty(), "Missing message.");
        self.db
            .execute(
                "INSERT INTO jobs(request,prompt) VALUES (?1,?2) ON CONFLICT(request) DO NOTHING",
                (request, prompt),
            )
            .await?;
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt,status,output FROM jobs WHERE request=?1",
                [request],
            )
            .await?;
        let job = Job::from_row(
            rows.next()
                .await?
                .context("Missing job after acceptance.")?,
        )?;
        ensure!(
            job.prompt == prompt,
            "This request ID belongs to a different message."
        );
        Ok(job)
    }

    /// Only one turn can run in the profile's conversation at a time.
    pub async fn claim(&mut self) -> Result<Option<Job>> {
        let mut rows = self
            .db
            .query(
                "UPDATE jobs SET status='running'
                 WHERE id=(SELECT id FROM jobs WHERE status='queued' ORDER BY id LIMIT 1)
                 AND NOT EXISTS (SELECT 1 FROM jobs WHERE status='running')
                 RETURNING id,request,prompt,status,output",
                (),
            )
            .await?;
        let job = rows.next().await?.map(Job::from_row).transpose()?;
        // Step RETURNING through commit before the worker can send anything.
        if job.is_some() {
            ensure!(rows.next().await?.is_none(), "Claimed multiple jobs.");
        }
        Ok(job)
    }

    pub async fn finish(&mut self, id: i64, status: &str, output: &str) -> Result<()> {
        ensure!(
            matches!(status, "complete" | "failed" | "attention"),
            "Invalid final status."
        );
        let updated = self
            .db
            .execute(
                "UPDATE jobs SET status=?1, output=?2 WHERE id=?3 AND status='running'",
                (status, output, id),
            )
            .await?;
        ensure!(updated == 1, "Job is not running.");
        Ok(())
    }

    /// Run once at startup under the profile lock, before starting any new work.
    pub async fn recover(&mut self) -> Result<()> {
        self.db
            .execute(
                "UPDATE jobs SET status='attention', output=?1 WHERE status='running'",
                ["Work interrupted. Check the original conversation before retrying."],
            )
            .await?;
        Ok(())
    }

    pub async fn get(&mut self, id: i64) -> Result<Option<Job>> {
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt,status,output FROM jobs WHERE id=?1",
                [id],
            )
            .await?;
        rows.next().await?.map(Job::from_row).transpose()
    }

    pub async fn recent(&mut self, limit: i64) -> Result<Vec<Job>> {
        ensure!(limit > 0, "Expected a positive limit.");
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt,status,output FROM jobs ORDER BY id DESC LIMIT ?1",
                [limit],
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(Job::from_row(row)?);
        }
        Ok(jobs)
    }

    pub async fn events(&mut self, after: i64, limit: i64) -> Result<Vec<Event>> {
        ensure!(after >= 0 && limit > 0, "Invalid event cursor or limit.");
        let mut rows = self
            .db
            .query(
                "SELECT seq,job,status FROM events WHERE seq>?1 ORDER BY seq LIMIT ?2",
                (after, limit),
            )
            .await?;
        let mut events = Vec::new();
        while let Some(row) = rows.next().await? {
            events.push(Event {
                seq: row.get(0)?,
                job: row.get(1)?,
                status: row.get(2)?,
            });
        }
        Ok(events)
    }
}

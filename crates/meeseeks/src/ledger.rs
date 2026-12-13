//! A profile has one ordered event log. Each agent claims only its own work.

use anyhow::{Context, Result, ensure};
use meeseeks_device::{Agent, CHANGES_LIMIT, Change, PAGE, Updates, image};
pub use meeseeks_device::{Event, Job};
use turso::{Connection, Row};

mod access;
pub use access::ChatAccess;
mod archive;
pub mod delegation;
mod history;
mod sources;
pub use sources::LibrarySource;
mod reactions;
mod reminders;
pub(crate) use history::withdraw_history;
pub use history::{
    HistoryOrigin, HistoryQuery, HistorySource, advance_history_floor, context_revision,
    install_history_limits,
};
pub use reminders::{
    ChatTools, ReminderAction, ReminderPoll, Reply as ReminderReply, ScriptApprovals, Task,
};

fn from_row(row: Row) -> Result<Job> {
    Ok(Job {
        agent: row.get::<String>(6)?.parse()?,
        id: row.get(0)?,
        request: row.get(1)?,
        prompt: row.get(2)?,
        status: row.get(3)?,
        output: row.get(4)?,
        has_image: row.get::<i64>(5)? != 0,
    })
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
            CREATE TABLE IF NOT EXISTS lookup_jobs (
                job INTEGER PRIMARY KEY REFERENCES jobs(id),
                destination TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS reminder_actions (
                job INTEGER PRIMARY KEY REFERENCES jobs(id),
                device TEXT,
                tasks INTEGER NOT NULL DEFAULT 0,
                used INTEGER NOT NULL DEFAULT 0,
                digest TEXT,
                receipt TEXT,
                CHECK ((digest IS NULL) = (receipt IS NULL))
            );
            CREATE TABLE IF NOT EXISTS chat_grants (
                job INTEGER PRIMARY KEY REFERENCES reminder_actions(job),
                tools INTEGER NOT NULL CHECK(tools>0)
            );
            CREATE TABLE IF NOT EXISTS context_grants (
                job INTEGER PRIMARY KEY REFERENCES reminder_actions(job),
                version INTEGER NOT NULL CHECK(version>0),
                capture INTEGER CHECK(capture>0)
            );
            CREATE TABLE IF NOT EXISTS capability_grants (
                job INTEGER PRIMARY KEY REFERENCES context_grants(job),
                revision INTEGER NOT NULL CHECK(revision>0)
            );
            CREATE TABLE IF NOT EXISTS reminders (
                job INTEGER PRIMARY KEY REFERENCES jobs(id),
                due INTEGER NOT NULL CHECK(due>0),
                rule TEXT,
                message TEXT NOT NULL,
                paused INTEGER NOT NULL DEFAULT 0 CHECK(paused IN (0,1))
            );
            CREATE INDEX IF NOT EXISTS reminder_clock ON reminders(paused,due,job);
            CREATE TABLE IF NOT EXISTS scheduled_tasks (
                job INTEGER PRIMARY KEY REFERENCES jobs(id),
                authority INTEGER NOT NULL REFERENCES reminder_actions(job),
                run INTEGER UNIQUE REFERENCES jobs(id)
            );
            CREATE TABLE IF NOT EXISTS scheduled_scripts (
                job INTEGER PRIMARY KEY REFERENCES scheduled_tasks(job),
                digest TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS task_conditions (
                job INTEGER PRIMARY KEY REFERENCES scheduled_tasks(job),
                only_if TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS quiet_runs (
                run INTEGER PRIMARY KEY REFERENCES jobs(id)
            );
            CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY,
                job INTEGER NOT NULL REFERENCES jobs(id),
                status TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS reactions (
                seq INTEGER PRIMARY KEY, operation TEXT NOT NULL UNIQUE, edit TEXT NOT NULL
            );
            CREATE TRIGGER IF NOT EXISTS job_accepted AFTER INSERT ON jobs BEGIN
                INSERT INTO events(job,status) VALUES (NEW.id,NEW.status);
            END;
            CREATE TRIGGER IF NOT EXISTS job_changed AFTER UPDATE OF status ON jobs
            WHEN OLD.status <> NEW.status BEGIN
                INSERT INTO events(job,status) VALUES (NEW.id,NEW.status);
            END;
            CREATE TRIGGER IF NOT EXISTS settle_task AFTER UPDATE OF status ON jobs
            WHEN OLD.status IN ('queued','running') AND NEW.request GLOB 'reminder:task:*'
                AND NEW.status IN ('complete','failed','attention')
            BEGIN
                DELETE FROM reminders WHERE NEW.status='complete' AND rule IS NULL
                    AND job=(SELECT job FROM scheduled_tasks WHERE run=NEW.id);
                UPDATE reminders SET paused=1 WHERE NEW.status!='complete'
                    AND job=(SELECT job FROM scheduled_tasks WHERE run=NEW.id);
            END;",
        )
        .await?;
        let mut permissions = db.query("PRAGMA table_info(reminder_actions)", ()).await?;
        let mut tasks = false;
        while let Some(row) = permissions.next().await? {
            tasks |= row.get::<String>(1)? == "tasks";
        }
        drop(permissions);
        if !tasks {
            db.execute(
                "ALTER TABLE reminder_actions ADD COLUMN tasks INTEGER NOT NULL DEFAULT 0",
                (),
            )
            .await?;
        }
        let mut table = db.query("PRAGMA table_info(jobs)", ()).await?;
        let mut attachment = false;
        let mut has_agent = false;
        while let Some(row) = table.next().await? {
            let name = row.get::<String>(1)?;
            attachment |= name == "image";
            has_agent |= name == "agent";
        }
        drop(table);
        if !attachment {
            db.execute("ALTER TABLE jobs ADD COLUMN image TEXT", ())
                .await?;
        }
        if !has_agent {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN agent TEXT NOT NULL DEFAULT 'chad'",
                (),
            )
            .await?;
        }
        db.execute(
            "CREATE INDEX IF NOT EXISTS agent_queue ON jobs(agent,status,id)",
            (),
        )
        .await?;
        delegation::install(&db).await?;
        history::install(&db).await?;
        sources::install(&db).await?;
        crate::computer::install_runs(&db).await?;
        Ok(Self { db })
    }

    fn validate_request(request: &str) -> Result<()> {
        ensure!(!request.trim().is_empty(), "Missing request ID.");
        ensure!(
            !request.starts_with(meeseeks_device::batch::SALES_REQUEST)
                && !request.starts_with(meeseeks_device::reminder::DELIVERY)
                && !request.starts_with(delegation::PREFIX),
            "Reserved request ID."
        );
        Ok(())
    }

    pub async fn accept(&mut self, request: &str, prompt: &str) -> Result<Job> {
        self.accept_with_image(request, prompt, None).await
    }

    pub async fn accept_with_image(
        &mut self,
        request: &str,
        prompt: &str,
        image: Option<&str>,
    ) -> Result<Job> {
        self.accept_for(Agent::Chad, request, prompt, image).await
    }

    pub async fn accept_for(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        image: Option<&str>,
    ) -> Result<Job> {
        if let Some(value) = image {
            image::validate(value)?;
        }
        Self::validate_request(request)?;
        ensure!(!prompt.trim().is_empty(), "Missing message.");
        let failure = if meeseeks_device::batch::retired(prompt) {
            Some(meeseeks_device::batch::RETIRED)
        } else {
            meeseeks_device::reminder::body(prompt).map(|_| meeseeks_device::reminder::LEGACY)
        };
        Ok(
            Self::insert(&self.db, agent, request, prompt, image, failure)
                .await?
                .0,
        )
    }

    /// Bind permission to the original receipt. A replay cannot opt in a legacy message.
    pub async fn accept_lookup(
        &mut self,
        agent: Agent,
        request: &str,
        prompt: &str,
        destination: &str,
    ) -> Result<Job> {
        use meeseeks_device::recall::{question, valid_question};
        Self::validate_request(request)?;
        ensure!(
            question(prompt).is_some_and(valid_question) && !destination.is_empty(),
            "Invalid note search."
        );
        let tx = self.db.unchecked_transaction().await?;
        let (job, inserted) = Self::insert(&tx, agent, request, prompt, None, None).await?;
        if inserted {
            tx.execute(
                "INSERT INTO lookup_jobs(job,destination) VALUES(?1,?2)",
                (job.id, destination),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(job)
    }

    pub async fn allows_lookup(&self, job: i64, destination: &str) -> Result<bool> {
        Ok(self
            .db
            .query(
                "SELECT 1 FROM lookup_jobs WHERE job=?1 AND destination=?2",
                (job, destination),
            )
            .await?
            .next()
            .await?
            .is_some())
    }

    async fn insert(
        db: &Connection,
        agent: Agent,
        request: &str,
        prompt: &str,
        image: Option<&str>,
        failure: Option<&str>,
    ) -> Result<(Job, bool)> {
        let status = if failure.is_some() {
            "failed"
        } else {
            "queued"
        };
        let inserted = db.execute(
                "INSERT INTO jobs(request,prompt,image,agent,status,output) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(request) DO NOTHING",
                (request, prompt,image,agent.id(),status, failure.unwrap_or_default()),
            ).await?;
        let mut rows = db.query(
                "SELECT id,request,prompt,status,output,image IS NOT NULL,agent FROM jobs WHERE request=?1 AND image IS ?2",
                (request,image),
            )
            .await?;
        let job = from_row(
            rows.next()
                .await?
                .context("Request not found or attachment differs.")?,
        )?;
        ensure!(
            job.agent == agent && job.prompt == prompt,
            "This request ID belongs to a different message."
        );
        Ok((job, inserted == 1))
    }

    pub async fn image(&self, id: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query("SELECT image FROM jobs WHERE id=?1", [id])
            .await?
            .next()
            .await?
            .context("Missing job.")?
            .get(0)?)
    }

    pub async fn cancel_queued(&mut self, id: i64) -> Result<bool> {
        Ok(self.db.execute("UPDATE jobs SET status='failed',output='Stopped before sending.' WHERE id=?1 AND status='queued'",[id]).await?==1)
    }

    pub async fn changes(&self, after: i64) -> Result<Updates> {
        ensure!(after >= 0, "Invalid cursor.");
        if after > 0 {
            let mut check = self
                .db
                .query("SELECT 1 FROM events WHERE seq=?1", [after])
                .await?;
            ensure!(
                check.next().await?.is_some(),
                "History changed. Recover the device before resuming."
            );
        }
        let mut rows=self.db.query(
            "SELECT j.id,j.request,j.prompt,e.status,CASE WHEN e.status IN ('queued','running') THEN '' ELSE j.output END,
            j.image IS NOT NULL,j.agent,e.seq,
            e.status='complete' AND EXISTS(SELECT 1 FROM quiet_runs WHERE run=j.id)
            FROM events e JOIN jobs j ON e.job=j.id
            WHERE e.seq>?1 ORDER BY e.seq LIMIT ?2",(after,PAGE+1)).await?;
        let mut result = Updates::default();
        let mut bytes = 0;
        while let Some(row) = rows.next().await? {
            let seq = row.get(7)?;
            let change = Change {
                seq,
                hidden: row.get::<i64>(8)? == 1,
                job: from_row(row)?,
            };
            bytes += serde_json::to_vec(&change)?.len() + 1;
            if result.changes.len() == PAGE as usize || bytes > CHANGES_LIMIT {
                ensure!(
                    !result.changes.is_empty(),
                    "Result is too large for device sync."
                );
                result.more = true;
                break;
            }
            result.changes.push(change);
        }
        Ok(result)
    }

    pub async fn claim(&mut self) -> Result<Option<Job>> {
        self.claim_for(Agent::Chad).await
    }

    pub async fn claim_for(&mut self, agent: Agent) -> Result<Option<Job>> {
        let mut rows = self
            .db
            .query(
                "UPDATE jobs SET status='running'
                 WHERE id=(SELECT j.id FROM jobs j WHERE j.agent=?1 AND j.status='queued'
                     AND (j.request NOT GLOB 'delegation:*' OR j.id IN (
                        SELECT coalesce(d.review,d.peer) FROM delegations d
                        JOIN jobs s ON s.id=d.source WHERE d.due>?2 AND s.status='complete'))
                     ORDER BY (j.request GLOB 'reminder:task:*'), j.id LIMIT 1)
                 AND NOT EXISTS (SELECT 1 FROM jobs WHERE agent=?1 AND status='running')
                 RETURNING id,request,prompt,status,output,image IS NOT NULL,agent",
                (agent.id(), jiff::Timestamp::now().as_millisecond()),
            )
            .await?;
        let job = rows.next().await?.map(from_row).transpose()?;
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
        if status != "complete" && self.recover_owner_actions(Some(id)).await? {
            return Ok(());
        }
        let updated = self
            .db
            .execute(
                "UPDATE jobs SET status=?1, output=?2 WHERE id=?3 AND status='running'
                     AND request NOT GLOB 'delegation:*'",
                (status, output, id),
            )
            .await?;
        ensure!(updated == 1, "Job is not running.");
        Ok(())
    }

    /// Run once at startup under the profile lock, before starting any new work.
    pub async fn recover(&mut self) -> Result<()> {
        self.hold_reviews().await?;
        self.recover_owner_actions(None).await?;
        // The same trigger holds the series on a crash, device loss or manual stop.
        self.db
            .execute(
                "UPDATE jobs SET status='attention', output=?1 WHERE status='running'",
                ["Work interrupted. Check the original conversation before retrying."],
            )
            .await?;
        self.reconcile_delegations(jiff::Timestamp::now().as_millisecond())
            .await?;
        Ok(())
    }

    pub async fn get(&mut self, id: i64) -> Result<Option<Job>> {
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt,status,output,image IS NOT NULL,agent FROM jobs WHERE id=?1",
                [id],
            )
            .await?;
        rows.next().await?.map(from_row).transpose()
    }

    pub async fn recent(&mut self, limit: i64) -> Result<Vec<Job>> {
        self.recent_for(None, limit).await
    }

    pub async fn recent_for(&mut self, agent: Option<Agent>, limit: i64) -> Result<Vec<Job>> {
        ensure!(limit > 0, "Expected a positive limit.");
        let mut rows = self
            .db
            .query(
                "SELECT id,request,prompt,status,output,image IS NOT NULL,agent FROM jobs WHERE (?2 IS NULL OR agent=?2) ORDER BY id DESC LIMIT ?1",
                (limit,agent.as_ref().map(Agent::id)),
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(from_row(row)?);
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

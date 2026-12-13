//! One offline replica per paired installation. The last committed event is the cursor.
use super::*;
use anyhow::bail;
use replay::{Cursor, Decision};
use reqwest::{Client, StatusCode};
use serde_json::json;
use std::{fs, num::NonZeroU64};
use turso::Connection;
use uuid::Uuid;
mod reactions;
mod roster;

// The marker covers queued grant formats as well as database columns.
const CACHE_VERSION: i64 = 7;

fn status(error: &anyhow::Error) -> Option<StatusCode> {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
}

#[derive(Debug)]
pub struct AccessDenied;
impl std::fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device access denied.")
    }
}
impl std::error::Error for AccessDenied {}

pub struct Device {
    _lock: fs::File,
    dir: std::path::PathBuf,
    http: Client,
    url: String,
    token: String,
    db: Connection,
}

pub(crate) enum Submission {
    Accepted(String, Value),
    RefreshRoster,
    Unsupported,
}

fn restore_context(request: Request, saved: Option<String>) -> Result<Request> {
    let Some(value) = saved else {
        return Ok(request);
    };
    let grant = serde_json::from_str(&value)?;
    let request = request.with_context(grant);
    ensure!(
        matches!(request, Request::Submit { context: Some(actual), .. } if actual == grant),
        "Unsupported memory grant in the queue."
    );
    Ok(request)
}

impl Device {
    pub async fn open(dir: &Path) -> Result<Self> {
        private_home(dir)?;
        ensure!(
            pairing::confirmed(dir).await?,
            "This device has no confirmed pairing."
        );
        let current_path = dir.join(pairing::CONFIRMED);
        let legacy = dir.join(pairing::LEGACY);
        let upgrading = legacy.try_exists()?;
        let path = if upgrading { &legacy } else { &current_path };
        let lock = fs::File::open(path)?;
        lock.try_lock()
            .context("Another client is using this device.")?;
        // Sign-out could have unlinked this credential between open and lock.
        let held = lock.metadata()?;
        let current = fs::symlink_metadata(path)?;
        ensure!(
            (held.dev(), held.ino()) == (current.dev(), current.ino()),
            "Device pairing changed. Reopen this device."
        );
        // Legacy clients ignore agent IDs. Move the locked credential before any Sales
        // work can enter this cache so an old client cannot send it to Chad.
        if upgrading {
            ensure!(
                !current_path.try_exists()?,
                "Conflicting device credentials."
            );
            fs::rename(path, &current_path)?;
            fs::File::open(dir)?.sync_all()?;
        }
        let (http, url, token) = pairing::connect(dir)?;
        let db =
            turso::Builder::new_local(dir.join("cache.db").to_str().context("Use a UTF-8 path.")?)
                .build()
                .await?
                .connect()?;
        let version: i64 = db
            .query("PRAGMA user_version", ())
            .await?
            .next()
            .await?
            .context("Missing device schema version.")?
            .get(0)?;
        ensure!(
            matches!(version, 0..=CACHE_VERSION),
            "Update Meeseeks to open this device."
        );
        // Never reconstruct an empty queue under an existing version marker.
        if version > 0 {
            let schema = if version >= 5 {
                "SELECT agent,request,prompt,job,recall,reminder,agent_tools,roster,context_grant,context_settings,context_active FROM outbox,settings LIMIT 0"
            } else if version == 4 {
                "SELECT agent,request,prompt,job,recall,reminder,agent_tools,roster FROM outbox,settings LIMIT 0"
            } else if version == 3 {
                "SELECT agent,request,prompt,job,recall,reminder FROM outbox LIMIT 0"
            } else if version == 2 {
                "SELECT agent,request,prompt,job,recall FROM outbox LIMIT 0"
            } else {
                "SELECT agent,request,prompt,job FROM outbox LIMIT 0"
            };
            db.prepare(schema)
                .await
                .context("Incomplete device queue. Restore the local cache.")?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS outbox (
        id INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, prompt TEXT NOT NULL, job INTEGER
    );
    CREATE TABLE IF NOT EXISTS inbox (
        seq INTEGER PRIMARY KEY, job INTEGER NOT NULL, status TEXT NOT NULL, result TEXT
    );
    CREATE INDEX IF NOT EXISTS by_job ON inbox(job,seq);
    CREATE TABLE IF NOT EXISTS settings (
        id INTEGER PRIMARY KEY CHECK(id=1), draft TEXT NOT NULL DEFAULT '', alerts INTEGER NOT NULL DEFAULT 0
    );
    INSERT OR IGNORE INTO settings(id) VALUES(1);
    CREATE TABLE IF NOT EXISTS attachments(request TEXT PRIMARY KEY, data TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS reactions (
        id INTEGER PRIMARY KEY, operation TEXT UNIQUE NOT NULL,
        request TEXT NOT NULL, side INTEGER NOT NULL, edit TEXT NOT NULL,
        seq INTEGER UNIQUE, sent INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS reaction_messages ON reactions(request,side);
    CREATE INDEX IF NOT EXISTS reaction_pending ON reactions(sent,id);
    CREATE TRIGGER IF NOT EXISTS release_attachment AFTER UPDATE OF job ON outbox WHEN NEW.job IS NOT NULL BEGIN
        DELETE FROM attachments WHERE request=NEW.request;
    END;",
        )
        .await?;
        // The original schema had one conversation. Move its draft and tag every
        // cached event and pending send together, before the first offline read.
        if version == 0 {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE inbox ADD COLUMN agent TEXT NOT NULL DEFAULT 'chad';
                 ALTER TABLE outbox ADD COLUMN agent TEXT NOT NULL DEFAULT 'chad';
                 CREATE UNIQUE INDEX accepted_job ON outbox(job) WHERE job IS NOT NULL;
                 CREATE INDEX agent_history ON inbox(agent,job) WHERE result IS NOT NULL;
                 CREATE INDEX agent_busy ON inbox(status,agent) WHERE result IS NOT NULL;
                 CREATE TABLE agents(
                     agent TEXT PRIMARY KEY, draft TEXT NOT NULL DEFAULT '', known INTEGER NOT NULL DEFAULT 0
                 );
                 INSERT INTO agents SELECT 'chad',draft,1 FROM settings;
                 INSERT INTO agents(agent) VALUES('sales');
                 UPDATE settings SET draft='';
                 DROP TRIGGER IF EXISTS clear_sent_draft;
                 CREATE TRIGGER clear_agent_draft AFTER INSERT ON outbox BEGIN
                     UPDATE agents SET draft='' WHERE agent=NEW.agent AND draft=NEW.prompt;
                 END;
                 PRAGMA user_version=1;
                 COMMIT;",
            ).await?;
        }
        if version < 2 {
            // A message composed before /recall existed cannot opt into an external lookup.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE outbox ADD COLUMN recall INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version=2;
                 COMMIT;",
            )
            .await?;
        }
        if version < 3 {
            // A previously queued message must never create a new recurring reminder.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE outbox ADD COLUMN reminder INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version=3;
                 COMMIT;",
            )
            .await?;
        }
        if version < 4 {
            // A queued message can never acquire management tools from a later sync.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE settings ADD COLUMN roster TEXT;
                 ALTER TABLE outbox ADD COLUMN agent_tools INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version=4;
                 COMMIT;",
            )
            .await?;
        }
        if version < 5 {
            // Preserve the latest policy across server rollbacks, without using it on old peers.
            db.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE settings ADD COLUMN context_settings TEXT;
                 ALTER TABLE settings ADD COLUMN context_active INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE outbox ADD COLUMN context_grant TEXT;
                 PRAGMA user_version=5;
                 COMMIT;",
            )
            .await?;
        }
        if version < CACHE_VERSION {
            // Older clients cannot send or export a newer grant. Leave saved grants intact.
            db.execute_batch(&format!("PRAGMA user_version={CACHE_VERSION};"))
                .await?;
        }
        Ok(Self {
            _lock: lock,
            dir: dir.to_owned(),
            http,
            url,
            token,
            db,
        })
    }
    pub async fn draft(&self, text: &str) -> Result<()> {
        self.draft_for(self.main_agent().await?, text).await
    }

    pub async fn draft_for(&self, agent: Agent, text: &str) -> Result<()> {
        let saved = self
            .db
            .execute(
                "UPDATE agents SET draft=?1 WHERE agent=?2",
                (text, agent.id()),
            )
            .await?;
        ensure!(saved == 1, "Missing agent draft.");
        Ok(())
    }

    pub async fn read_draft(&self, agent: Agent) -> Result<String> {
        Ok(self
            .db
            .query("SELECT draft FROM agents WHERE agent=?1", [agent.id()])
            .await?
            .next()
            .await?
            .context("Missing agent draft.")?
            .get(0)?)
    }

    pub async fn known_agents(&self) -> Result<Vec<Agent>> {
        self.agent_list("SELECT agent FROM agents WHERE known=1 ORDER BY rowid")
            .await
    }

    pub async fn busy_agents(&self) -> Result<Vec<Agent>> {
        self.agent_list(
            "SELECT agent FROM outbox UNION
             SELECT agent FROM inbox
             WHERE result IS NOT NULL AND status IN ('queued','running') ORDER BY agent",
        )
        .await
    }

    async fn agent_list(&self, query: &str) -> Result<Vec<Agent>> {
        let mut rows = self.db.query(query, ()).await?;
        let mut agents = Vec::new();
        while let Some(row) = rows.next().await? {
            agents.push(row.get::<String>(0)?.parse()?);
        }
        Ok(agents)
    }

    pub async fn agent_for_job(&self, id: i64) -> Result<Option<Agent>> {
        let mut rows = self
            .db
            .query(
                "SELECT agent FROM inbox WHERE job=?1 AND result IS NOT NULL
             UNION ALL SELECT agent FROM outbox WHERE job=?1
                AND NOT EXISTS (SELECT 1 FROM inbox WHERE job=?1) LIMIT 1",
                [id],
            )
            .await?;
        rows.next()
            .await?
            .map(|row| row.get::<String>(0)?.parse())
            .transpose()
    }

    // Core records each new job in the event stream on insert. Only the inbox
    // advances in order. A newer outbox receipt can arrive before earlier jobs.
    pub(crate) async fn inbox_reached(&self, id: i64) -> Result<bool> {
        Ok(self
            .db
            .query("SELECT 1 FROM inbox WHERE job>=?1 LIMIT 1", [id])
            .await?
            .next()
            .await?
            .is_some())
    }

    pub async fn preferences(&self) -> Result<(String, bool)> {
        let row = self
            .db
            .query(
                "SELECT a.draft,s.alerts FROM agents a, settings s
                 WHERE a.agent=COALESCE(json_extract(s.roster,'$.main'),'chad') AND s.id=1",
                (),
            )
            .await?
            .next()
            .await?
            .context("Device preferences missing.")?;
        Ok((row.get(0)?, row.get::<i64>(1)? == 1))
    }

    // A negative preference is off locally and still needs a server receipt.
    // Only the preference goes to disk. APNs issues a fresh token on launch.
    pub async fn notifications(&self, enabled: bool) -> Result<()> {
        self.db
            .execute(
                "UPDATE settings SET alerts=?1 WHERE id=1",
                [if enabled { 1 } else { -1 }],
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn pending_opt_out(&self) -> Result<bool> {
        Ok(self
            .db
            .query("SELECT 1 FROM settings WHERE alerts<0", ())
            .await?
            .next()
            .await?
            .is_some())
    }

    pub(crate) async fn confirm_opt_out(&self) -> Result<()> {
        self.db
            .execute("UPDATE settings SET alerts=0 WHERE alerts<0", ())
            .await?;
        Ok(())
    }

    pub(crate) fn alert_scope(&self) -> AlertScope {
        AlertScope::for_device(&fingerprint(&self.token))
    }

    pub async fn register(&self, token: Option<String>) -> Result<()> {
        let enabled = token.is_some();
        let reply: Value = self.request(Request::Push { token }).await?;
        ensure!(
            reply["enabled"] == enabled,
            "Device alert settings were not confirmed."
        );
        Ok(())
    }
    pub async fn cancel(&self, id: i64) -> Result<()> {
        let reply: Value = self.request(Request::Cancel { id }).await?;
        ensure!(reply["id"] == id, "Unexpected job.");
        Ok(())
    }

    pub async fn logout(self) -> Result<()> {
        self.request_logout().await?;
        self.clear()
    }

    pub(crate) async fn request_logout(&self) -> Result<()> {
        let mut pending = self
            .db
            .query(
                "SELECT 1 FROM outbox WHERE job IS NULL
                    UNION ALL SELECT 1 FROM reactions WHERE sent=0 LIMIT 1",
                (),
            )
            .await?;
        ensure!(
            pending.next().await?.is_none(),
            "This device has unsent changes. Sync before signing out."
        );
        drop(pending);
        let reply = pairing::device_request(&self.http, &self.url, &self.token)
            .timeout(IO_LIMIT * 2)
            .json(&Request::Logout)
            .send()
            .await?;
        ensure!(
            matches!(reply.status(), StatusCode::OK | StatusCode::UNAUTHORIZED),
            "Sign-out was not confirmed."
        );
        Ok(())
    }

    /// Keep only work that originated here and was never acknowledged.
    /// It must not flow into a different account on the next pairing.
    pub(crate) async fn retire(
        self,
        mut unsaved: std::collections::HashMap<Agent, String>,
    ) -> Result<bool> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        let mut drafts = Vec::new();
        for agent in self.agent_list("SELECT agent FROM agents").await? {
            let draft = match unsaved.remove(&agent) {
                Some(text) => text,
                None => self.read_draft(agent).await?,
            };
            if !draft.is_empty() {
                drafts.push((agent, draft));
            }
        }
        let mut rows = self
            .db
            .query(
                "SELECT o.id,o.request,o.prompt,a.data,o.agent,o.recall,o.reminder,o.agent_tools,o.context_grant FROM outbox o
             LEFT JOIN attachments a ON a.request=o.request WHERE o.job IS NULL",
                (),
            )
            .await?;
        let mut next = rows.next().await?;
        let mut edits = self
            .db
            .query("SELECT id,edit FROM reactions WHERE sent=0 ORDER BY id", ())
            .await?;
        let mut reaction = edits.next().await?;
        let recover = next.is_some() || !drafts.is_empty() || reaction.is_some();
        if recover {
            let dir = self
                .dir
                .with_file_name(format!("unsent-{}", Uuid::new_v4()));
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            for (agent, draft) in drafts {
                let filename = match agent {
                    Agent::Chad => "draft.txt".to_owned(),
                    _ => format!("draft-{}.txt", agent.id()),
                };
                let mut file = fs::File::options()
                    .mode(0o600)
                    .write(true)
                    .create_new(true)
                    .open(dir.join(filename))?;
                file.write_all(draft.as_bytes())?;
                file.sync_all()?;
            }
            while let Some(row) = next {
                let id: i64 = row.get(0)?;
                let request = Request::queued(
                    row.get::<String>(4)?.parse()?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get::<i64>(5)? == 1,
                    row.get::<i64>(6)?,
                    row.get::<i64>(7)?.try_into()?,
                );
                let request = restore_context(request, row.get(8)?)?;
                save_private(&dir.join(format!("message-{id}.json")), &request)?;
                next = rows.next().await?;
            }
            while let Some(row) = reaction {
                let id: i64 = row.get(0)?;
                let edit: crate::reactions::Edit = serde_json::from_str(&row.get::<String>(1)?)?;
                save_private(&dir.join(format!("reaction-{id}.json")), &edit)?;
                reaction = edits.next().await?;
            }
            fs::File::open(&dir)?.sync_all()?;
            fs::File::open(dir.join(".."))?.sync_all()?;
        }
        drop(rows);
        drop(edits);
        self.clear()?;
        Ok(recover)
    }

    pub(crate) fn clear(self) -> Result<()> {
        // Hold the pairing lock until the cache and its credential are gone.
        drop(self.db);
        for name in [
            "cache.db-wal",
            "cache.db-shm",
            "cache.db-journal",
            "cache.db",
            pairing::CONFIRMED,
        ] {
            if let Err(e) = fs::remove_file(self.dir.join(name))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        Ok(())
    }
    pub async fn queue(&self, prompt: &str) -> Result<Value> {
        self.enqueue(prompt, None).await
    }

    pub async fn enqueue(&self, prompt: &str, path: Option<&Path>) -> Result<Value> {
        self.enqueue_for(self.main_agent().await?, prompt, path)
            .await
    }

    pub async fn enqueue_for(
        &self,
        agent: Agent,
        prompt: &str,
        path: Option<&Path>,
    ) -> Result<Value> {
        let roster = self.roster().await?;
        let active = match &roster {
            Some(roster) => roster.active().any(|id| id == agent),
            None => self.known_agents().await?.contains(&agent),
        };
        ensure!(
            active,
            "Connect to a server with this active agent and sync first."
        );
        let attachment = path.map(image::read).transpose()?;
        let prompt = if prompt.trim().is_empty() && attachment.is_some() {
            "Describe this image."
        } else {
            prompt
        };
        ensure!(!prompt.trim().is_empty(), "Enter a message.");
        let request = Uuid::new_v4().to_string();
        let chat = path.is_none() && reminder::chat(prompt);
        let agent_tools = u8::from(chat && roster.as_ref().is_some_and(|r| r.main == agent));
        let context = if chat {
            self.context_for(roster.as_ref())
                .await?
                .and_then(|settings| settings.grant(agent))
        } else {
            None
        };
        let mut payload = Request::queued(
            agent,
            request.clone(),
            prompt.to_owned(),
            None,
            true,
            reminder::PROGRAMS,
            agent_tools,
        );
        if let (Some(grant), Some(roster)) = (context, roster.as_ref()) {
            payload = payload.with_context(grant).with_delegation(roster);
        }
        ensure!(
            serde_json::to_vec(&payload)?.len() < REQUEST_LIMIT,
            "Message too large."
        );
        let Request::Submit {
            agent_tools,
            context,
            ..
        } = payload
        else {
            unreachable!()
        };
        let tx = self.db.unchecked_transaction().await?;
        if let Some(data) = attachment {
            tx.execute(
                "INSERT INTO attachments(request,data) VALUES(?1,?2)",
                (request.as_str(), data),
            )
            .await?;
        }
        tx.execute(
            "INSERT INTO outbox(request,prompt,agent,recall,reminder,agent_tools,context_grant) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            (
                request.as_str(),
                prompt,
                agent.id(),
                i64::from(recall::question(prompt).is_some()),
                // The first enqueue fixes the grant, including for older unsent drafts.
                if chat {
                    reminder::PROGRAMS
                } else if reminder::body(prompt).is_some() {
                    reminder::MESSAGES
                } else {
                    0
                },
                i64::from(agent_tools),
                context.as_ref().map(serde_json::to_string).transpose()?,
            ),
        )
        .await?;
        tx.commit().await?;
        Ok(json!({"request":request,"agent":agent,"status":"local"}))
    }

    pub(crate) async fn request<T: DeserializeOwned>(&self, mut request: Request) -> Result<T> {
        loop {
            let result = self.send(&request).await;
            // A previous server can reject one or both optional long-poll cursors.
            if result
                .as_ref()
                .is_err_and(|e| status(e) == Some(StatusCode::UNPROCESSABLE_ENTITY))
                && let Request::Updates {
                    context_revision,
                    roster_revision,
                    ..
                } = &mut request
                && (context_revision.take().is_some() || roster_revision.take().is_some())
            {
                continue;
            }
            return result;
        }
    }

    async fn send<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        let wait = matches!(request, Request::Updates { follow: true, .. });
        let mut response = pairing::device_request(&self.http, &self.url, &self.token)
            .timeout(if wait {
                LONG_POLL + IO_LIMIT
            } else {
                IO_LIMIT * 2
            })
            .json(&request)
            .send()
            .await?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED => return Err(AccessDenied.into()),
            _ => {
                response.error_for_status_ref()?;
                bail!("Unexpected gateway response.");
            }
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                data.len() + chunk.len() <= RESPONSE_LIMIT,
                "Response too large."
            );
            data.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&data)?)
    }

    pub(crate) async fn pending(&self, commands: Commands) -> Result<Option<Request>> {
        let mut rows = self
            .db
            .query(
                "SELECT o.request,o.prompt,a.data,o.agent,o.recall,o.reminder,o.agent_tools,o.context_grant FROM outbox o
             LEFT JOIN attachments a ON o.request=a.request
             WHERE o.job IS NULL AND o.agent IN (SELECT agent FROM agents WHERE known=1)
                AND (o.context_grant IS NULL OR json_extract(o.context_grant,'$.version') <=
                     (SELECT json_extract(context_settings,'$.version') FROM settings WHERE id=1 AND context_active=1))
             ORDER BY o.id",
                (),
            )
            .await?;
        while let Some(row) = rows.next().await? {
            let prompt: String = row.get(1)?;
            if !commands.supports(&prompt) {
                continue;
            }
            let request = Request::queued(
                row.get::<String>(3)?.parse()?,
                row.get(0)?,
                prompt,
                row.get(2)?,
                row.get::<i64>(4)? == 1,
                row.get::<i64>(5)?,
                row.get::<i64>(6)?.try_into()?,
            );
            return Ok(Some(restore_context(request, row.get(7)?)?));
        }
        Ok(None)
    }

    pub(crate) async fn acknowledge(&self, request: &str, receipt: Value) -> Result<()> {
        ensure!(receipt["request"] == request, "Unexpected receipt.");
        let id = receipt["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .context("Missing job ID.")?;
        let agent: Agent = receipt
            .get("agent")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let matched = self
            .db
            .execute(
                "UPDATE outbox SET job=?1 WHERE request=?2 AND agent=?3 AND (job IS NULL OR job=?1)
             AND NOT EXISTS (SELECT 1 FROM inbox WHERE job=?1)",
                (id, request, agent.id()),
            )
            .await?;
        if matched == 1 {
            return Ok(());
        }
        // The event may have won the race. Older clients also left a pending row in this case.
        let tx = self.db.unchecked_transaction().await?;
        let row = tx
            .query(
                "SELECT result FROM inbox WHERE job=?1 AND agent=?2 AND result IS NOT NULL",
                (id, agent.id()),
            )
            .await?
            .next()
            .await?
            .context("Receipt does not match the pending message.")?;
        let job: Job = serde_json::from_str(&row.get::<String>(0)?)?;
        ensure!(
            job.id == id && job.request == request && job.agent == agent,
            "Unexpected receipt."
        );
        Self::reconcile_outbox(&tx, &job).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn reconcile_outbox(tx: &Connection, job: &Job) -> Result<bool> {
        // A prior submit receipt has already released the image. Otherwise the
        // queued attachment must match before the event can confirm this send.
        let request = job.request.as_str();
        let mut conflict = tx.query(
            "SELECT 1 FROM inbox WHERE job=?1 AND (agent<>?2 OR json_extract(result,'$.request')<>?3)
             UNION ALL SELECT 1 FROM outbox o LEFT JOIN attachments a ON a.request=o.request
             WHERE (o.job=?1 AND o.request<>?3)
                OR (o.request=?3 AND (o.agent<>?2 OR o.prompt<>?4
                    OR (o.job IS NOT NULL AND o.job<>?1)
                    OR (o.job IS NULL AND (a.request IS NOT NULL)<>?5))) LIMIT 1",
            (job.id, job.agent.id(), request, job.prompt.as_str(), job.has_image),
        ).await?;
        ensure!(
            conflict.next().await?.is_none(),
            "Job does not match the conversation."
        );
        drop(conflict);
        // Roster preflight can recover a lost receipt before the queue is flushed.
        // A row with a job ID was already counted by a successful submission.
        let mut removed = tx
            .query(
                "DELETE FROM outbox WHERE request=?1 RETURNING job IS NULL",
                [request],
            )
            .await?;
        let Some(row) = removed.next().await? else {
            return Ok(false);
        };
        let recovered = row.get::<i64>(0)? != 0;
        removed.next().await?;
        if job.has_image {
            tx.execute("DELETE FROM attachments WHERE request=?1", [request])
                .await?;
        }
        Ok(recovered)
    }

    // Old servers reject new fields before accepting the request.
    // Refresh its roster without losing this request or blocking the other queue.
    pub(crate) async fn submit_pending(&self, mut item: Request) -> Result<Submission> {
        let Request::Submit {
            agent,
            archive_review,
            recall,
            reminder,
            context,
            ref request,
            ..
        } = item
        else {
            unreachable!()
        };
        let id = request.clone();
        let unsupported = |e: &anyhow::Error| status(e) == Some(StatusCode::UNPROCESSABLE_ENTITY);
        let mut result = self.send(&item).await;
        // Replaying a request to correct or forget a fact as plain chat could
        // claim success without changing memory. Leave the exact request queued.
        if context.is_some() && result.as_ref().is_err_and(unsupported) {
            bail!("Update Core to sync messages with conversational memory.");
        }
        // Only an explicit schema rejection permits a downgrade. Keep the same
        // request ID and preserve reminder access on a reminder-only service.
        while result.as_ref().is_err_and(unsupported) {
            let Request::Submit {
                ref mut agent_tools,
                ref mut script_tools,
                ref mut task_tools,
                ref mut reminder_tools,
                ..
            } = item
            else {
                unreachable!()
            };
            if std::mem::take(agent_tools) == 0
                && !std::mem::take(script_tools)
                && !std::mem::take(task_tools)
                && !std::mem::take(reminder_tools)
            {
                break;
            }
            result = self.send(&item).await;
        }
        match result {
            Ok(receipt) => Ok(Submission::Accepted(id, receipt)),
            Err(e) if status(&e) == Some(StatusCode::CONFLICT) => Ok(Submission::RefreshRoster),
            Err(e)
                if (archive_review
                    || recall.is_some()
                    || reminder.is_some()
                    || agent != Agent::Chad)
                    && unsupported(&e) =>
            {
                Ok(Submission::Unsupported)
            }
            Err(e) => Err(e),
        }
    }

    async fn flush(&self, mut commands: Commands) -> Result<usize> {
        let mut sent = 0;
        while let Some(item) = self.pending(commands).await? {
            let Request::Submit {
                archive_review,
                recall,
                reminder,
                ..
            } = item
            else {
                unreachable!()
            };
            match self.submit_pending(item).await? {
                Submission::Accepted(id, receipt) => {
                    self.acknowledge(&id, receipt).await?;
                    sent += 1;
                }
                Submission::RefreshRoster => break,
                Submission::Unsupported => {
                    if self.roster().await?.is_some() {
                        break;
                    } else if archive_review {
                        commands.archive_review = false;
                    } else if recall.is_some() {
                        commands.recall = false;
                    } else if reminder.is_some() {
                        commands.reminder = false;
                    } else {
                        self.remember_agents(&[]).await?;
                    }
                }
            }
        }
        Ok(sent)
    }

    pub async fn cursor(&self) -> Result<i64> {
        Ok(self
            .db
            .query("SELECT COALESCE(MAX(seq),0) FROM inbox", ())
            .await?
            .next()
            .await?
            .context("Missing cursor.")?
            .get(0)?)
    }

    pub async fn pull(
        &self,
        after: i64,
        follow: bool,
        seen: Option<(i64, usize)>,
    ) -> Result<Updates> {
        let roster = self.roster().await?;
        self.request(Request::Updates {
            after,
            follow,
            roster_revision: roster.as_ref().map(|r| r.revision),
            context_revision: self.context_for(roster.as_ref()).await?.map(|c| c.revision),
            seen,
            stream: true,
            reactions_after: None,
            activity: None,
        })
        .await
    }

    /// Only contiguous events enter the cache. A gap requests replay from the committed prefix.
    pub async fn apply(&self, changes: Vec<Change>) -> Result<bool> {
        Ok(self.apply_page(changes).await?.0)
    }

    async fn apply_page(&self, changes: Vec<Change>) -> Result<(bool, usize)> {
        if changes.is_empty() {
            return Ok((false, 0));
        }
        let mut cursor = Cursor(self.cursor().await?.try_into()?);
        let tx = self.db.unchecked_transaction().await?;
        let mut gap = false;
        let mut recovered = 0;
        for change in changes {
            let seq = NonZeroU64::new(change.seq.try_into()?).context("Invalid sequence.")?;
            match cursor.classify(seq) {
                Decision::Duplicate => continue,
                Decision::ReplayAfter(_) => {
                    gap = true;
                    break;
                }
                Decision::Apply { next } => cursor = next,
            }
            let job = change.job;
            ensure!(
                job.id > 0
                    && !job.request.is_empty()
                    && !job.prompt.is_empty()
                    && matches!(
                        job.status.as_str(),
                        "queued" | "running" | "complete" | "failed" | "attention"
                    )
                    && (job.status != "complete" || !job.output.is_empty()),
                "Invalid job snapshot."
            );
            ensure!(
                !change.hidden
                    || (job.status == "complete" && job.request.starts_with(reminder::TASK)),
                "Only completed scheduled checks can be hidden."
            );
            let result = (!change.hidden)
                .then(|| serde_json::to_string(&job))
                .transpose()?;
            let agent = job.agent.id();
            recovered += usize::from(Self::reconcile_outbox(&tx, &job).await?);
            tx.execute(
                "UPDATE inbox SET result=NULL WHERE job=?1 AND result IS NOT NULL",
                [job.id],
            )
            .await?;
            tx.execute(
                "INSERT INTO inbox(seq,job,status,result,agent) VALUES(?1,?2,?3,?4,?5)",
                (change.seq, job.id, job.status, result, agent),
            )
            .await?;
        }
        tx.commit().await?;
        Ok((gap, recovered))
    }

    pub async fn sync(&self, follow: bool) -> Result<Value> {
        let mut roster = self.roster().await?;
        let mut context = self.context_for(roster.as_ref()).await?;
        // A different device may have archived this agent while we were offline.
        let mut checked = roster.is_none().then_some(Commands::default());
        let mut sent = if let Some(commands) = checked {
            self.flush(commands).await?
        } else {
            0
        };
        let mut after = self.cursor().await?;
        let mut wait = follow && sent == 0 && self.pending(Commands::ALL).await?.is_none();
        let mut gap_at = None;
        loop {
            let page: Updates = self
                .request(Request::Updates {
                    after,
                    follow: wait,
                    roster_revision: roster.as_ref().map(|r| r.revision),
                    context_revision: context.as_ref().map(|c| c.revision),
                    seen: None,
                    stream: false,
                    reactions_after: None,
                    activity: None,
                })
                .await?;
            wait = false;
            let roster_changed = self
                .remember_page(&page, roster.as_ref(), context.as_ref())
                .await?;
            roster = page.roster;
            context = page.context;
            let (gap, recovered) = self.apply_page(page.changes).await?;
            sent += recovered;
            let cursor = self.cursor().await?;
            let resumed = if !gap && (roster_changed || Some(page.commands) != checked) {
                checked = Some(page.commands);
                self.flush(page.commands).await?
            } else {
                0
            };
            if gap {
                ensure!(
                    gap_at != Some(cursor),
                    "Persistent gap after event {cursor}."
                );
                gap_at = Some(cursor);
            } else if resumed > 0 {
                sent += resumed;
            } else if !page.more {
                return Ok(json!({"cursor":cursor,"sent":sent}));
            } else {
                ensure!(cursor > after, "Replay made no progress.");
            }
            after = cursor;
        }
    }

    pub async fn timeline(&self, limit: i64) -> Result<Vec<Job>> {
        self.timeline_for(self.main_agent().await?, limit).await
    }

    pub async fn timeline_for(&self, agent: Agent, limit: i64) -> Result<Vec<Job>> {
        ensure!(limit > 0, "Invalid history limit.");
        let mut rows = self
            .db
            .query(
                "SELECT result FROM inbox WHERE agent=?1 AND result IS NOT NULL ORDER BY job DESC LIMIT ?2",
                (agent.id(), limit),
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(serde_json::from_str(&row.get::<String>(0)?)?);
        }
        jobs.reverse();
        let mut pending = self
            .db
            .query(
                "SELECT o.request,o.prompt,o.job,a.request IS NOT NULL FROM outbox o
             LEFT JOIN attachments a ON a.request=o.request WHERE o.agent=?1
             AND (o.job IS NULL OR NOT EXISTS (SELECT 1 FROM inbox i WHERE i.job=o.job))
             ORDER BY o.id",
                [agent.id()],
            )
            .await?;
        while let Some(row) = pending.next().await? {
            let id = row.get::<Option<i64>>(2)?;
            jobs.push(Job {
                agent,
                id: id.unwrap_or(0),
                request: row.get(0)?,
                prompt: row.get(1)?,
                status: if id.is_some() { "queued" } else { "local" }.into(),
                output: String::new(),
                has_image: row.get::<i64>(3)? != 0,
            });
        }
        Ok(jobs)
    }

    pub async fn history(&self) -> Result<Value> {
        self.history_for(self.main_agent().await?).await
    }

    pub async fn history_for(&self, agent: Agent) -> Result<Value> {
        let mut rows = self
            .db
            .query(
                "SELECT result FROM inbox WHERE agent=?1 AND result IS NOT NULL
                 AND status IN ('complete','failed','attention') ORDER BY seq DESC LIMIT 20",
                [agent.id()],
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(serde_json::from_str::<Value>(&row.get::<String>(0)?)?);
        }
        Ok(Value::Array(jobs))
    }

    pub async fn follow(&self) -> Result<()> {
        let mut delay = Duration::from_millis(100);
        loop {
            match self.sync(true).await {
                Ok(status) => {
                    println!("{status}");
                    delay = Duration::from_millis(100);
                }
                Err(err)
                    if err
                        .downcast_ref::<reqwest::Error>()
                        .is_some_and(|e| e.status().is_none_or(|s| s.is_server_error())) =>
                {
                    tokio::time::sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_secs(2));
                }
                Err(err) => return Err(err),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn an_old_batch_waits_for_archive_support_without_delaying_chat() -> Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let listener = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
        let compatible = Arc::new(AtomicBool::new(false));
        let flag = compatible.clone();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let app = Router::new().route(
            "/v1/request",
            post(move |Json(value): Json<Value>| {
                let supported = flag.load(Ordering::SeqCst);
                let messages = log.clone();
                async move {
                    if value["op"] == "submit" {
                        let mut calls = messages.lock().unwrap();
                        calls.push(value.clone());
                        Json(json!({"request":value["request"],"id":calls.len()}))
                    } else {
                        let mut page = json!({"changes":[],"more":false,"agents":["chad","sales"],"qualification":true});
                        if supported {
                            page["archive_review"] = json!(true);
                            page["recall"] = json!(true);
                            page["reminder"] = json!(true);
                        }
                        Json(page)
                    }
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let device = Device::open(&dir).await?;
        let key = device.queue("/qualify demo").await?;
        let lookup = device.queue("/recall region").await?;
        device
            .db
            .execute(
                "INSERT INTO outbox(request,prompt,agent) VALUES('legacy','/recall old','chad')",
                (),
            )
            .await?;
        let clock = device.queue("/remind in 5m Coffee").await?;
        device.db.execute(
            "INSERT INTO outbox(request,prompt,agent) VALUES('old-timer','/remind in 1h Hello','chad')", ()
        ).await?;
        device.queue("ordinary").await?;
        assert_eq!(device.sync(false).await?["sent"], 1);
        assert_eq!(sent.lock().unwrap()[0]["prompt"], "ordinary");
        assert!(device.request_logout().await.is_err());
        drop(device);
        compatible.store(true, Ordering::SeqCst);
        let device = Device::open(&dir).await?;
        assert_eq!(device.sync(false).await?["sent"], 5);
        assert_eq!(device.sync(false).await?["sent"], 0);
        let log = sent.lock().unwrap();
        assert_eq!(log.len(), 6);
        assert_eq!(log[4]["request"], clock["request"]);
        assert_eq!(log[4]["reminder"], true);
        assert_eq!(log[5]["reminder"], false);
        assert!(log[0].get("reminder").is_none());
        assert_eq!(log[2]["request"], lookup["request"]);
        assert_eq!(log[2]["recall"], true);
        assert_eq!(log[3]["request"], "legacy");
        assert_eq!(log[3]["recall"], false);
        assert!(log[0].get("recall").is_none());
        assert_eq!(log[1]["request"], key["request"]);
        assert_eq!(log[1]["archive_review"], true);
        assert!(log[1].get("qualification").is_none());
        assert!(log[0].get("archive_review").is_none());
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn a_reminder_only_gateway_keeps_its_original_grant_on_retry() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        let listener = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
        let queued = device.queue("Remind me to check the brief.").await?;
        let expected = queued["request"].clone();
        let app = Router::new().route(
            "/v1/request",
            post(move |Json(item): Json<Value>| {
                let expected = expected.clone();
                async move {
                    assert_eq!(item["request"], expected);
                    assert_eq!(item["reminder_tools"], true);
                    if item["task_tools"] == true {
                        (StatusCode::UNPROCESSABLE_ENTITY, Json(Value::Null))
                    } else {
                        assert!(item.get("task_tools").is_none());
                        (
                            StatusCode::OK,
                            Json(json!({"request":item["request"],"id":1})),
                        )
                    }
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let item = device.pending(Commands::ALL).await?.unwrap();
        let Submission::Accepted(id, reply) = device.submit_pending(item).await? else {
            panic!("The reminder gateway did not accept the message.");
        };
        assert_eq!(queued["request"], id);
        assert_eq!(reply["id"], 1);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn unsupported_sales_keeps_its_queue_without_blocking_chad() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        let listener = tokio::net::UnixListener::bind(home.path().join("device.sock"))?;
        let upgraded = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = upgraded.clone();
        let app = Router::new().route(
            "/v1/request",
            post(move |Json(item): Json<Value>| {
                let supported = flag.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    match item["op"].as_str().unwrap() {
                        "submit" if supported => (
                            StatusCode::OK,
                            Json(json!({"request":item["request"],"id":2,"agent":"sales"})),
                        ),
                        "updates" if supported => (
                            StatusCode::OK,
                            Json(json!({"changes":[],"more":false,"agents":["chad","sales"]})),
                        ),
                        "submit" if item["reminder_tools"] == true || item["agent"] == "sales" => {
                            (StatusCode::UNPROCESSABLE_ENTITY, Json(Value::Null))
                        }
                        "submit" => (
                            StatusCode::OK,
                            Json(json!({"request":item["request"],"id":1})),
                        ),
                        _ => (StatusCode::OK, Json(json!({"changes":[],"more":false}))),
                    }
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        device.remember_agents(&Agent::ALL).await?;
        let sales = device.enqueue_for(Agent::Sales, "Research", None).await?;
        device.queue("Summarize").await?;
        assert_eq!(device.sync(false).await?["sent"], 1);
        assert_eq!(device.known_agents().await?, [Agent::Chad]);
        assert!(
            device
                .enqueue_for(Agent::Sales, "Another", None)
                .await
                .is_err()
        );
        assert!(device.pending(Commands::ALL).await?.is_none());
        assert!(device.request_logout().await.is_err());
        upgraded.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(device.sync(false).await?["sent"], 1);
        let jobs = device.timeline_for(Agent::Sales, 10).await?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].request, sales["request"]);
        assert_eq!(jobs[0].id, 2);
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn a_retried_sales_receipt_binds_only_its_job_and_conversation() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        device.remember_agents(&Agent::ALL).await?;
        let queued = device.enqueue_for(Agent::Sales, "Review", None).await?;
        let request = queued["request"].as_str().unwrap();
        let receipt = json!({"request":request,"id":8,"agent":"sales"});
        device.acknowledge(request, receipt.clone()).await?;
        device.acknowledge(request, receipt).await?;
        assert!(device.pending(Commands::ALL).await?.is_none());
        assert_eq!(device.agent_for_job(8).await?, Some(Agent::Sales));
        let chad = device.queue("Review").await?;
        let other = chad["request"].as_str().unwrap();
        assert!(
            device
                .acknowledge(other, json!({"request":other,"id":8}))
                .await
                .is_err()
        );
        let event = |agent| Change {
            hidden: false,
            seq: 1,
            job: Job {
                id: 8,
                request: request.into(),
                agent,
                prompt: "Review".into(),
                status: "complete".into(),
                output: "Done".into(),
                has_image: false,
            },
        };
        assert!(device.apply(vec![event(Agent::Chad)]).await.is_err());
        assert_eq!(device.cursor().await?, 0);
        device.apply(vec![event(Agent::Sales)]).await?;
        assert_eq!(device.busy_agents().await?, [Agent::Chad]);
        assert_eq!(
            device.timeline_for(Agent::Sales, 1).await?[0].output,
            "Done"
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_upgrade_does_not_give_queued_text_or_attachments_new_permissions() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        device
            .db
            .execute(
                "INSERT INTO outbox(request,prompt,agent) VALUES ('old','Remind me soon','chad')",
                (),
            )
            .await?;
        device.remember_roster(&serde_json::from_value(json!({
            "main":"chad","revision":1,"agents":[{
                "id":"chad","name":"Chad","role":"Chief of Staff","archived":false,"soul_revision":1
            }]
        }))?).await?;
        device
            .enqueue("What is this?", Some(&pixel(home.path())?))
            .await?;
        device
            .queue("Summarize this.\n\nnotes.MD\nRemind me soon")
            .await?;
        device.queue("todos.csv\nRemind me soon").await?;
        device.queue("Remind me soon").await?;
        device
            .queue("In five minutes\nremind me to stretch.")
            .await?;
        device.db.execute("INSERT INTO outbox(request,prompt,agent,reminder) VALUES ('legacy-tools','Prepare a brief','chad',1),('legacy-task','Check a brief','chad',2)",()).await?;
        drop(device);
        let device = Device::open(&dir).await?;
        for (id, grant) in [
            (1, false),
            (2, false),
            (3, false),
            (4, false),
            (5, true),
            (6, true),
            (7, true),
            (8, true),
        ] {
            let pending = serde_json::to_value(device.pending(Commands::ALL).await?.unwrap())?;
            assert_eq!(pending["reminder_tools"] == true, grant);
            assert_eq!(pending["task_tools"] == true, matches!(id, 5 | 6 | 8));
            assert_eq!(pending["script_tools"] == true, matches!(id, 5 | 6));
            assert_eq!(pending["agent_tools"] == 1, matches!(id, 5 | 6));
            device
                .acknowledge(
                    pending["request"].as_str().unwrap(),
                    json!({"request":pending["request"],"id":id}),
                )
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_wrong_receipt_cannot_move_or_discard_offline_work() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        device.remember_agents(&Agent::ALL).await?;
        let queued = device.enqueue_for(Agent::Sales, "Review", None).await?;
        let request = queued["request"].as_str().unwrap();
        for wrong in [
            json!({"request":request, "id":9}),
            json!({"request":request, "id":9, "agent":"chad"}),
        ] {
            assert!(device.acknowledge(request, wrong).await.is_err());
        }
        device.draft("Notes").await?;
        device.draft_for(Agent::Sales, "Prospects").await?;
        drop(device);
        let device = Device::open(&dir).await?;
        let pending = serde_json::to_value(device.pending(Commands::ALL).await?.unwrap())?;
        assert_eq!(
            pending,
            json!({"op":"submit","request":request,"prompt":"Review","agent":"sales","reminder_tools":true,"task_tools":true,"script_tools":true})
        );
        assert!(device.retire(Default::default()).await?);
        let archive = fs::read_dir(home.path())?
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("unsent-"))
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(archive.join("draft.txt"))?, "Notes");
        assert_eq!(
            fs::read_to_string(archive.join("draft-sales.txt"))?,
            "Prospects"
        );
        assert_eq!(
            read_private::<Value>(&archive.join("message-1.json"))?,
            pending
        );
        Ok(())
    }

    fn pixel(dir: &Path) -> Result<std::path::PathBuf> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let pic = dir.join("pixel.png");
        fs::write(&pic, STANDARD.decode(PIXEL)?)?;
        Ok(pic)
    }

    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    #[tokio::test]
    async fn only_a_matching_event_before_its_receipt_releases_an_attachment() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        let prompt = "/qualify demo";
        let queued = device.enqueue(prompt, Some(&pixel(home.path())?)).await?;
        drop(device);
        let device = Device::open(&dir).await?;
        assert!(device.pending(Commands::default()).await?.is_none());
        let event = |agent, prompt: &str, has_image| Change {
            hidden: false,
            seq: 1,
            job: Job {
                id: 8,
                request: queued["request"].as_str().unwrap().into(),
                agent,
                prompt: prompt.into(),
                status: "failed".into(),
                output: batch::RETIRED.into(),
                has_image,
            },
        };
        let mut conflict = event(Agent::Chad, prompt, true);
        conflict.seq = 2;
        conflict.job.request = "other".into();
        for page in [
            vec![event(Agent::Sales, prompt, true)],
            vec![event(Agent::Chad, "Different", true)],
            vec![event(Agent::Chad, prompt, false)],
            vec![event(Agent::Chad, prompt, true), conflict],
        ] {
            assert!(device.apply(page).await.is_err());
            assert_eq!(device.cursor().await?, 0);
            let pending = serde_json::to_value(device.pending(Commands::ALL).await?.unwrap())?;
            assert_eq!(pending["request"], queued["request"]);
            assert_eq!(pending["image"], format!("data:image/png;base64,{PIXEL}"));
        }
        device.apply(vec![event(Agent::Chad, prompt, true)]).await?;
        assert!(device.pending(Commands::ALL).await?.is_none());
        assert!(device.busy_agents().await?.is_empty());
        let mut images = device.db.query("SELECT 1 FROM attachments", ()).await?;
        assert!(images.next().await?.is_none());
        drop(images);
        assert!(!device.retire(Default::default()).await?);
        assert!(
            !fs::read_dir(home.path())?
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("unsent-"))
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_event_before_its_receipt_accepts_only_the_original_acknowledgment() -> Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("device");
        pairing::local(&dir, home.path())?;
        let device = Device::open(&dir).await?;
        device.remember_agents(&Agent::ALL).await?;
        let queued = device
            .enqueue_for(Agent::Sales, "/recall region", None)
            .await?;
        let request = queued["request"].as_str().unwrap();
        device
            .apply(vec![Change {
                hidden: false,
                seq: 1,
                job: Job {
                    id: 8,
                    request: request.into(),
                    agent: Agent::Sales,
                    prompt: "/recall region".into(),
                    status: "complete".into(),
                    output: "Florida".into(),
                    has_image: false,
                },
            }])
            .await?;
        assert!(device.busy_agents().await?.is_empty());
        let receipt = json!({"request":request,"id":8,"agent":"sales"});
        device.acknowledge(request, receipt.clone()).await?;
        assert!(device.busy_agents().await?.is_empty());
        // An older client could leave the local row alongside the accepted event.
        for previous in [None, Some(8)] {
            device.db.execute(
                "INSERT INTO outbox(request,prompt,agent,job) VALUES(?1,'/recall region','sales',?2)",
                (request, previous),
            ).await?;
            device.acknowledge(request, receipt.clone()).await?;
            assert!(device.busy_agents().await?.is_empty());
        }
        assert!(device.pending(Commands::ALL).await?.is_none());
        for wrong in [
            json!({"request":request,"id":9,"agent":"sales"}),
            json!({"request":request,"id":8,"agent":"chad"}),
        ] {
            assert!(device.acknowledge(request, wrong).await.is_err());
        }
        let second = device
            .enqueue_for(Agent::Sales, "/recall region", None)
            .await?;
        let other = second["request"].as_str().unwrap();
        assert!(
            device
                .acknowledge(other, json!({"request":other,"id":8,"agent":"sales"}))
                .await
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(device.pending(Commands::ALL).await?.unwrap())?["request"],
            other
        );
        Ok(())
    }

    #[tokio::test]
    async fn revoked_device_preserves_only_unacknowledged_local_work() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("device");
        pairing::local(&dir, temp.path())?;
        let device = Device::open(&dir).await?;
        let receipt = device.queue("already saved on server").await?;
        let id = receipt["request"].as_str().unwrap();
        device
            .acknowledge(id, json!({"request":id, "id":1}))
            .await?;
        let pic = pixel(temp.path())?;
        let queued = device.enqueue("Please check", Some(&pic)).await?;
        assert!(device.retire(Default::default()).await?);
        assert!(!dir.join("cache.db").exists());
        assert!(!dir.join(pairing::CONFIRMED).exists());
        let archive = fs::read_dir(temp.path())?
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("unsent-"))
            .unwrap()
            .path();
        private_home(&archive)?;
        let files = fs::read_dir(&archive)?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 1);
        let saved: Value = read_private(&files[0].path())?;
        assert_eq!(saved["request"], queued["request"]);
        assert_eq!(saved["prompt"], "Please check");
        assert_eq!(saved["image"], format!("data:image/png;base64,{PIXEL}"));
        Ok(())
    }

    #[tokio::test]
    async fn unsent_messages_and_drafts_are_distinct_and_survive_reopening() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path().join("replica");
        pairing::local(&home, temp.path())?;
        let device = Device::open(&home).await?;
        device.draft("first").await?;
        device.queue("first").await?;
        assert_eq!(device.preferences().await?.0, "");
        device.draft("typing").await?;
        drop(device);
        let device = Device::open(&home).await?;
        let jobs = device.timeline(50).await?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].prompt, "first");
        assert_eq!(jobs[0].status, "local");
        assert_eq!(device.preferences().await?.0, "typing");
        assert!(device.logout().await.is_err());
        assert!(home.join(pairing::CONFIRMED).exists());
        Ok(())
    }

    #[tokio::test]
    async fn gaps_replay_and_a_missing_answer_does_not_advance_the_saved_cursor() {
        let home = tempfile::tempdir().unwrap();
        let replica = home.path().join("device");
        pairing::local(&replica, home.path()).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let observed = calls.clone();
        let listener = tokio::net::UnixListener::bind(home.path().join("device.sock")).unwrap();
        let app=Router::new().route("/v1/request",post(move |headers:axum::http::HeaderMap, Json(request):Json<Value>| {
            let observed=observed.clone();
            async move {
                assert_eq!(headers["x-meeseeks-agents"], "1");
                let mut requests=observed.lock().unwrap();
                requests.push(request);
                let change=|seq:i64,status:&str,output:&str|json!({"seq":seq,"job":{"id":7,"request":"x","prompt":"test","status":status,"output":output}});
                let queue=change(1,"queued","");
                let running=change(2,"running","");
                let done=change(3,"complete","ok");
                let changes=match requests.len(){
                    1=>json!([queue,done]),
                    2=>json!([queue,running]),
                    3=>json!([change(3,"complete","")]),
                    4=>json!([done]),
                    _=>json!([]),
                };
                Json(json!({"changes":changes,"live":null,"more":requests.len()==2}))
            }
        }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(
            Device::open(&replica)
                .await
                .unwrap()
                .sync(false)
                .await
                .is_err()
        );
        Device::open(&replica)
            .await
            .unwrap()
            .sync(false)
            .await
            .unwrap();
        Device::open(&replica)
            .await
            .unwrap()
            .sync(false)
            .await
            .unwrap();
        server.abort();
        let requests = calls.lock().unwrap();
        let cursors: Vec<_> = requests
            .iter()
            .filter_map(|q| q["after"].as_i64())
            .collect();
        assert_eq!(cursors, [0, 1, 2, 2, 3]);
        assert!(requests.iter().all(|q| q["op"] == "updates"));
    }
}

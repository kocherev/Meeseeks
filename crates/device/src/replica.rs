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

impl Device {
    pub async fn open(dir: &Path) -> Result<Self> {
        private_home(dir)?;
        ensure!(
            pairing::confirmed(dir).await?,
            "This device has no confirmed pairing."
        );
        let path = dir.join("pairing.json");
        let lock = fs::File::open(&path)?;
        lock.try_lock()
            .context("Another client is using this device.")?;
        // Sign-out could have unlinked this credential between open and lock.
        let held = lock.metadata()?;
        let current = fs::symlink_metadata(path)?;
        ensure!(
            (held.dev(), held.ino()) == (current.dev(), current.ino()),
            "Device pairing changed. Reopen this device."
        );
        let (http, url, token) = pairing::connect(dir)?;
        let db =
            turso::Builder::new_local(dir.join("cache.db").to_str().context("Use a UTF-8 path.")?)
                .build()
                .await?
                .connect()?;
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
    CREATE TRIGGER IF NOT EXISTS clear_sent_draft AFTER INSERT ON outbox BEGIN
        UPDATE settings SET draft='' WHERE draft=NEW.prompt;
    END;
    CREATE TRIGGER IF NOT EXISTS release_attachment AFTER UPDATE OF job ON outbox WHEN NEW.job IS NOT NULL BEGIN
        DELETE FROM attachments WHERE request=NEW.request;
    END;",
        )
        .await?;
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
        self.db
            .execute("UPDATE settings SET draft=?1 WHERE id=1", [text])
            .await?;
        Ok(())
    }
    pub async fn preferences(&self) -> Result<(String, bool)> {
        let row = self
            .db
            .query("SELECT draft,alerts FROM settings WHERE id=1", ())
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
        let reply = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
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
    pub(crate) async fn retire(self) -> Result<bool> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        let draft = self.preferences().await?.0;
        let mut rows = self
            .db
            .query(
                "SELECT o.id, o.request, o.prompt, a.data FROM outbox o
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
        let recover = next.is_some() || !draft.is_empty() || reaction.is_some();
        if recover {
            let dir = self
                .dir
                .with_file_name(format!("unsent-{}", Uuid::new_v4()));
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            if !draft.is_empty() {
                let mut file = fs::File::options()
                    .mode(0o600)
                    .write(true)
                    .create_new(true)
                    .open(dir.join("draft.txt"))?;
                file.write_all(draft.as_bytes())?;
                file.sync_all()?;
            }
            while let Some(row) = next {
                let id: i64 = row.get(0)?;
                let request = Request::Submit {
                    request: row.get(1)?,
                    prompt: row.get(2)?,
                    image: row.get(3)?,
                };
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
            "pairing.json",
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
        let attachment = path.map(image::read).transpose()?;
        let prompt = if prompt.trim().is_empty() && attachment.is_some() {
            "Describe this image."
        } else {
            prompt
        };
        ensure!(!prompt.trim().is_empty(), "Enter a message.");
        let request = Uuid::new_v4().to_string();
        let payload = Request::Submit {
            request: request.clone(),
            prompt: prompt.to_owned(),
            image: None,
        };
        ensure!(
            serde_json::to_vec(&payload)?.len() < REQUEST_LIMIT,
            "Message too large."
        );
        let tx = self.db.unchecked_transaction().await?;
        if let Some(data) = attachment {
            tx.execute(
                "INSERT INTO attachments(request,data) VALUES(?1,?2)",
                (request.as_str(), data),
            )
            .await?;
        }
        tx.execute(
            "INSERT INTO outbox(request,prompt) VALUES(?1,?2)",
            (request.as_str(), prompt),
        )
        .await?;
        tx.commit().await?;
        Ok(json!({"request":request,"status":"local"}))
    }

    pub(crate) async fn request<T: DeserializeOwned>(&self, request: Request) -> Result<T> {
        let wait = matches!(request, Request::Updates { follow: true, .. });
        let mut response = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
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

    pub(crate) async fn pending(&self) -> Result<Option<Request>> {
        let mut rows=self.db.query(
            "SELECT o.request,o.prompt,a.data FROM outbox o LEFT JOIN attachments a ON o.request=a.request
             WHERE o.job IS NULL ORDER BY o.id LIMIT 1",()).await?;
        let Some(row) = rows.next().await? else {
            return Ok(None);
        };
        Ok(Some(Request::Submit {
            request: row.get(0)?,
            prompt: row.get(1)?,
            image: row.get(2)?,
        }))
    }

    pub(crate) async fn acknowledge(&self, request: &str, receipt: Value) -> Result<()> {
        ensure!(receipt["request"] == request, "Unexpected receipt.");
        let id = receipt["id"]
            .as_i64()
            .filter(|id| *id > 0)
            .context("Missing job ID.")?;
        self.db
            .execute("UPDATE outbox SET job=?1 WHERE request=?2", (id, request))
            .await?;
        Ok(())
    }

    async fn flush(&self) -> Result<usize> {
        let mut sent = 0;
        while let Some(item) = self.pending().await? {
            let Request::Submit { ref request, .. } = item else {
                unreachable!()
            };
            let id = request.clone();
            let receipt = self.request(item).await?;
            self.acknowledge(&id, receipt).await?;
            sent += 1;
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
        self.request(Request::Updates {
            after,
            follow,
            seen,
            stream: true,
            reactions_after: None,
        })
        .await
    }

    /// Only contiguous events enter the cache. A gap requests replay from the committed prefix.
    pub async fn apply(&self, changes: Vec<Change>) -> Result<bool> {
        if changes.is_empty() {
            return Ok(false);
        }
        let mut cursor = Cursor(self.cursor().await?.try_into()?);
        let tx = self.db.unchecked_transaction().await?;
        let mut gap = false;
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
            let result = serde_json::to_string(&job)?;
            tx.execute(
                "UPDATE inbox SET result=NULL WHERE job=?1 AND result IS NOT NULL",
                [job.id],
            )
            .await?;
            tx.execute(
                "INSERT INTO inbox(seq,job,status,result) VALUES(?1,?2,?3,?4)",
                (change.seq, job.id, job.status, result),
            )
            .await?;
            tx.execute(
                "DELETE FROM outbox WHERE request=?1 AND job=?2",
                (job.request, job.id),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(gap)
    }

    pub async fn sync(&self, follow: bool) -> Result<Value> {
        let sent = self.flush().await?;
        let mut after = self.cursor().await?;
        let mut wait = follow && sent == 0;
        let mut gap_at = None;
        loop {
            let page: Updates = self
                .request(Request::Updates {
                    after,
                    follow: wait,
                    seen: None,
                    stream: false,
                    reactions_after: None,
                })
                .await?;
            wait = false;
            let gap = self.apply(page.changes).await?;
            let cursor = self.cursor().await?;
            if gap {
                ensure!(
                    gap_at != Some(cursor),
                    "Persistent gap after event {cursor}."
                );
                gap_at = Some(cursor);
            } else if !page.more {
                return Ok(json!({"cursor":cursor,"sent":sent}));
            } else {
                ensure!(cursor > after, "Replay made no progress.");
            }
            after = cursor;
        }
    }

    pub async fn timeline(&self, limit: i64) -> Result<Vec<Job>> {
        ensure!(limit > 0, "Invalid history limit.");
        let mut rows = self
            .db
            .query(
                "SELECT result FROM inbox WHERE result IS NOT NULL ORDER BY job DESC LIMIT ?1",
                [limit],
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(serde_json::from_str(&row.get::<String>(0)?)?);
        }
        jobs.reverse();
        let mut pending=self.db.query(
            "SELECT o.request,o.prompt,o.job,a.request IS NOT NULL FROM outbox o LEFT JOIN attachments a ON a.request=o.request
             WHERE o.job IS NULL OR NOT EXISTS (SELECT 1 FROM inbox i WHERE i.job=o.job) ORDER BY o.id",()).await?;
        while let Some(row) = pending.next().await? {
            let id = row.get::<Option<i64>>(2)?;
            jobs.push(Job {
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
        let mut rows = self
            .db
            .query(
                "SELECT result FROM inbox WHERE result IS NOT NULL AND status IN ('complete','failed','attention') ORDER BY seq DESC LIMIT 20",
                (),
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
    async fn revoked_device_preserves_only_unacknowledged_local_work() -> Result<()> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("device");
        pairing::local(&dir, temp.path())?;
        let device = Device::open(&dir).await?;
        let receipt = device.queue("already saved on server").await?;
        let id = receipt["request"].as_str().unwrap();
        device
            .acknowledge(id, json!({"request":id, "id":1}))
            .await?;
        let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let pic = temp.path().join("pixel.png");
        fs::write(&pic, STANDARD.decode(pixel)?)?;
        let queued = device.enqueue("Please check", Some(&pic)).await?;
        assert!(device.retire().await?);
        assert!(!dir.join("cache.db").exists());
        assert!(!dir.join("pairing.json").exists());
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
        assert_eq!(saved["image"], format!("data:image/png;base64,{pixel}"));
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
        assert!(home.join("pairing.json").exists());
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
        let app=Router::new().route("/v1/request",post(move |Json(request):Json<Value>| {
            let observed=observed.clone();
            async move {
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

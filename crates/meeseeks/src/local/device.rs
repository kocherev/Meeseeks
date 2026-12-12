//! One offline replica per paired installation. The last committed event is the cursor.
use super::*;
use anyhow::bail;
use meeseeks::ledger::{Event, Job};
use replay::{Cursor, Decision};
use reqwest::{Client, StatusCode};
use serde_json::json;
use std::{
    fs,
    io::Write,
    num::NonZeroU64,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};
use turso::Connection;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
struct Pairing {
    socket: PathBuf,
    token: String,
}

pub fn create(dir: &Path, home: &Path) -> Result<String> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir)
        .context("Choose a new device directory.")?;
    let pairing = Pairing {
        socket: home.join("device.sock"),
        token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
    };
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("pairing.json"))?;
    file.write_all(&serde_json::to_vec(&pairing)?)?;
    file.sync_all()?;
    Ok(fingerprint(&pairing.token))
}

struct Device {
    http: Client,
    token: String,
    db: Connection,
}

pub async fn run(dir: &Path, args: &[&str]) -> Result<()> {
    private_home(dir)?;
    let pairing: Pairing = serde_json::from_slice(&fs::read(dir.join("pairing.json"))?)?;
    let lock = fs::File::open(dir.join("pairing.json"))?;
    lock.try_lock()
        .context("Another client is using this device.")?;
    let db = turso::Builder::new_local(dir.join("cache.db").to_str().context("Use a UTF-8 path.")?)
        .build()
        .await?
        .connect()?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS outbox (
        id INTEGER PRIMARY KEY, request TEXT NOT NULL UNIQUE, prompt TEXT NOT NULL, job INTEGER
    );
    CREATE TABLE IF NOT EXISTS inbox (
        seq INTEGER PRIMARY KEY, job INTEGER NOT NULL, status TEXT NOT NULL, result TEXT
    );",
    )
    .await?;
    let device = Device {
        http: Client::builder()
            .unix_socket(pairing.socket)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(LONG_POLL + IO_LIMIT)
            .build()?,
        token: pairing.token,
        db,
    };
    let result = match args {
        ["queue", message] => device.queue(message).await?,
        ["sync"] => device.sync(false).await?,
        ["history"] => device.history().await?,
        ["follow"] => return device.follow().await,
        _ => bail!("Use queue MESSAGE, sync, follow or history."),
    };
    println!("{result}");
    Ok(())
}

impl Device {
    async fn queue(&self, prompt: &str) -> Result<Value> {
        ensure!(!prompt.trim().is_empty(), "Enter a message.");
        let request = Uuid::new_v4().to_string();
        let payload = Request::Submit {
            request: request.clone(),
            prompt: prompt.to_owned(),
        };
        ensure!(
            serde_json::to_vec(&payload)?.len() < REQUEST_LIMIT,
            "Message too large."
        );
        self.db
            .execute(
                "INSERT INTO outbox(request,prompt) VALUES(?1,?2)",
                (request.as_str(), prompt),
            )
            .await?;
        Ok(json!({"request":request,"status":"local"}))
    }

    async fn request<T: DeserializeOwned>(&self, request: Request) -> Result<T> {
        let mut response = self
            .http
            .post("http://localhost/v1/request")
            .bearer_auth(&self.token)
            .json(&request)
            .send()
            .await?;
        match response.status() {
            StatusCode::OK => (),
            StatusCode::UNAUTHORIZED => bail!("Device access denied."),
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

    async fn flush(&self) -> Result<usize> {
        let mut sent = 0;
        loop {
            let mut pending = self
                .db
                .query(
                    "SELECT request,prompt FROM outbox WHERE job IS NULL ORDER BY id LIMIT 1",
                    (),
                )
                .await?;
            let Some(row) = pending.next().await? else {
                return Ok(sent);
            };
            let request: String = row.get(0)?;
            let prompt = row.get(1)?;
            drop(pending);
            let receipt: Value = self
                .request(Request::Submit {
                    request: request.clone(),
                    prompt,
                })
                .await?;
            ensure!(receipt["request"] == request, "Unexpected receipt.");
            let id = receipt["id"].as_i64().context("Missing job ID.")?;
            self.db
                .execute("UPDATE outbox SET job=?1 WHERE request=?2", (id, request))
                .await?;
            sent += 1;
        }
    }

    async fn sync(&self, follow: bool) -> Result<Value> {
        let sent = self.flush().await?;
        let mut cursor = Cursor(
            self.db
                .query("SELECT COALESCE(MAX(seq),0) FROM inbox", ())
                .await?
                .next()
                .await?
                .context("Missing cursor.")?
                .get::<i64>(0)?
                .try_into()?,
        );
        let mut wait = follow && sent == 0;
        let mut replayed = None;
        'pages: loop {
            let events: Vec<Event> = self
                .request(Request::Events {
                    after: cursor.0.try_into()?,
                    follow: wait,
                })
                .await?;
            wait = false;
            let count = events.len();
            let before = cursor;
            for event in events {
                let seq = NonZeroU64::new(event.seq.try_into()?).context("Invalid sequence.")?;
                let next = match cursor.classify(seq) {
                    Decision::Duplicate => continue,
                    Decision::ReplayAfter(saved) => {
                        ensure!(
                            replayed != Some(saved),
                            "Persistent gap after event {}.",
                            saved.0
                        );
                        replayed = Some(saved);
                        continue 'pages;
                    }
                    Decision::Apply { next } => next,
                };
                let result = if matches!(event.status.as_str(), "complete" | "attention" | "failed")
                {
                    let job: Job = self
                        .request(Request::Job {
                            id: event.job,
                            wait: false,
                        })
                        .await?;
                    ensure!(
                        job.id == event.job && job.status == event.status,
                        "Inconsistent job result."
                    );
                    Some(serde_json::to_string(&job)?)
                } else {
                    None
                };
                self.db
                    .execute(
                        "INSERT INTO inbox(seq,job,status,result) VALUES(?1,?2,?3,?4)",
                        (event.seq, event.job, event.status, result),
                    )
                    .await?;
                cursor = next;
            }
            ensure!(
                count < PAGE as usize || cursor != before,
                "Replay made no progress."
            );
            if count < PAGE as usize {
                return Ok(json!({"cursor":cursor.0,"sent":sent}));
            }
        }
    }

    async fn history(&self) -> Result<Value> {
        let mut rows = self
            .db
            .query(
                "SELECT result FROM inbox WHERE result IS NOT NULL ORDER BY seq DESC LIMIT 20",
                (),
            )
            .await?;
        let mut jobs = Vec::new();
        while let Some(row) = rows.next().await? {
            jobs.push(serde_json::from_str::<Value>(&row.get::<String>(0)?)?);
        }
        Ok(Value::Array(jobs))
    }

    async fn follow(&self) -> Result<()> {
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
    async fn gaps_replay_and_a_missing_answer_does_not_advance_the_saved_cursor() {
        let home = tempfile::tempdir().unwrap();
        let replica = home.path().join("device");
        create(&replica, home.path()).unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let observed = calls.clone();
        let listener = tokio::net::UnixListener::bind(home.path().join("device.sock")).unwrap();
        let app=Router::new().route("/v1/request",post(move |Json(request):Json<Value>| {
            let observed=observed.clone();
            async move {
                let mut requests=observed.lock().unwrap();
                requests.push(request);
                let queue=json!({"seq":1,"job":7,"status":"queued"});
                let running=json!({"seq":2,"job":7,"status":"running"});
                let done=json!({"seq":3,"job":7,"status":"complete"});
                Json(match requests.len() {
                    1=>json!([queue,done]),
                    2=>json!([queue,running,done]),
                    3=>Value::Null,
                    4=>json!([done]),
                    5=>json!({"id":7,"request":"x","prompt":"test","status":"complete","output":"ok"}),
                    _=>json!([]),
                })
            }
        }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(run(&replica, &["sync"]).await.is_err());
        run(&replica, &["sync"]).await.unwrap();
        run(&replica, &["sync"]).await.unwrap();
        server.abort();
        let requests = calls.lock().unwrap();
        let cursors: Vec<_> = requests
            .iter()
            .filter_map(|q| q["after"].as_i64())
            .collect();
        assert_eq!(cursors, [0, 1, 2, 3]);
        assert_eq!(requests.iter().filter(|q| q["op"] == "job").count(), 2);
    }
}

//! One request per restricted SSH session. Only the host supplies the destination and token.
use super::*;
use axum::{
    Json,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode as Code, Version, header},
    response::IntoResponse,
};
use hyper::{body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use meeseeks_device::{IO_LIMIT, recall::valid_question, roster::MAX_PROFILES};
use std::convert::Infallible;
use tokio::{io, time::timeout};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: String,
    token: String,
    banks: Vec<String>,
}

struct Gate {
    client: Client,
    banks: HashSet<String>,
}

impl Gate {
    fn open(path: &Path) -> Result<Self> {
        let info = path.symlink_metadata()?;
        // The full roster of 64-byte specialist bank IDs alone exceeds 4 KiB.
        ensure!(info.mode() & 0o7777 == 0o600 && info.nlink() == 1 && info.len() <= 8 * 1024);
        let settings: Settings = read_private(path)?;
        ensure!((1..=MAX_PROFILES + 1).contains(&settings.banks.len()));
        let mut banks = HashSet::new();
        for bank in settings.banks {
            ensure!(valid_bank(&bank) && banks.insert(bank));
        }
        let client = Client::loopback(Config {
            url: settings.url,
            token: Some(settings.token),
            chat_queries: false,
        })?;
        Ok(Self { client, banks })
    }

    async fn handle(&self, request: Request<Incoming>) -> Result<Json<Value>, Code> {
        let (parts, body) = request.into_parts();
        if parts.method != Method::POST
            || parts.version != Version::HTTP_11
            || parts.uri.authority().is_some()
            || parts.uri.query().is_some()
            || parts.headers.contains_key(header::EXPECT)
        {
            return Err(Code::BAD_REQUEST);
        }
        let (bank, action) = parts
            .uri
            .path()
            .strip_prefix("/v1/default/banks/")
            .and_then(|s| s.split_once('/'))
            .ok_or(Code::BAD_REQUEST)?;
        if !self.banks.contains(bank) {
            return Err(Code::FORBIDDEN);
        }
        let mut headers = parts.headers.get_all(DOCUMENTS_HEADER).iter();
        let mut tags = Vec::new();
        let mut limit = 4096;
        if let Some(value) = headers.next() {
            if action != "memories/recall"
                || headers.next().is_some()
                || value.len() > 37 * MAX_DOCUMENT_TAGS - 1
            {
                return Err(Code::BAD_REQUEST);
            }
            tags = value
                .to_str()
                .map_err(|_| Code::BAD_REQUEST)?
                .split(',')
                .take(MAX_DOCUMENT_TAGS + 1)
                .map(str::to_owned)
                .collect();
            if !valid_tags(&tags) {
                return Err(Code::BAD_REQUEST);
            }
            // Keep the optional list inside the original 4 KiB budget.
            limit -= DOCUMENTS_HEADER.len() + 4 + value.len();
        }
        let bytes = timeout(IO_LIMIT, to_bytes(Body::new(body), limit))
            .await
            .map_err(|_| Code::REQUEST_TIMEOUT)?
            .map_err(|_| Code::BAD_REQUEST)?;
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| Code::BAD_REQUEST)?;
        match action {
            "memories" => {
                let item = &body["items"][0];
                let document = item["document_id"].as_str().ok_or(Code::BAD_REQUEST)?;
                let text = item["content"].as_str().ok_or(Code::BAD_REQUEST)?;
                if !uuid(document) || !valid_question(text) || body != index_payload(document, text)
                {
                    return Err(Code::BAD_REQUEST);
                }
                self.client
                    .index(bank, document, text)
                    .await
                    .map_err(|_| Code::BAD_GATEWAY)?;
                Ok(Json(
                    json!({"success":true,"bank_id":bank,"items_count":1,"async":false,"tagged_document":document}),
                ))
            }
            "memories/recall" => {
                let query = body["query"].as_str().ok_or(Code::BAD_REQUEST)?;
                if !valid_question(query) || body != recall_payload(query, GATE_BUDGET) {
                    return Err(Code::BAD_REQUEST);
                }
                let ids = self
                    .client
                    .recall(bank, query, &tags)
                    .await
                    .map_err(|_| Code::BAD_GATEWAY)?;
                let results: Vec<_> = ids
                    .into_iter()
                    .map(|id| json!({"document_id":id}))
                    .collect();
                Ok(Json(json!({"results":results})))
            }
            _ => Err(Code::BAD_REQUEST),
        }
    }
}

pub(crate) async fn run(path: &Path) -> ! {
    let gate = Gate::open(path).ok();
    let service = service_fn(|request| async {
        let reply = match &gate {
            Some(gate) => gate.handle(request).await,
            None => Err(Code::SERVICE_UNAVAILABLE),
        };
        Ok::<_, Infallible>(reply.into_response())
    });
    let stdio = io::join(io::stdin(), io::stdout());
    let session = http1::Builder::new()
        .keep_alive(false)
        .half_close(true)
        .timer(TokioTimer::new())
        .header_read_timeout(IO_LIMIT)
        .serve_connection(TokioIo::new(stdio), service);
    let result = timeout(Duration::from_secs(35), session).await;
    // Tokio cannot cancel a blocked stdin read. Do not wait for SSH EOF at runtime shutdown.
    std::process::exit(i32::from(!matches!(result, Ok(Ok(())))));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::post};
    use meeseeks::memory::Notebook;
    use meeseeks_device::{Agent, save_private};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use uuid::Uuid;

    async fn recall(gate: &Gate, bank: &str) -> Result<String> {
        let (mut caller, relay) = io::duplex(2048);
        let body = recall_payload("Which currency?", GATE_BUDGET).to_string();
        let wire = format!(
            "POST /v1/default/banks/{bank}/memories/recall HTTP/1.1\r\nHost: test\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        caller.write_all(wire.as_bytes()).await?;
        let service = service_fn(|request| async {
            Ok::<_, Infallible>(gate.handle(request).await.into_response())
        });
        http1::Builder::new()
            .keep_alive(false)
            .serve_connection(TokioIo::new(relay), service)
            .await?;
        let mut reply = String::new();
        caller.read_to_string(&mut reply).await?;
        Ok(reply)
    }

    #[tokio::test]
    async fn a_full_roster_allows_only_the_reserved_specialist_bank() -> Result<()> {
        let db = turso::Builder::new_local(":memory:").build().await?;
        let mut notes = Notebook::open(db.connect()?).await?;
        let mut agents = vec![Agent::Chad];
        agents.resize_with(MAX_PROFILES, Agent::generate);
        let banks = notes.reserve_agent_banks("fixture", &agents).await?;
        let bank = &banks[MAX_PROFILES - 1];
        assert_eq!(bank.len(), 64);
        assert_eq!(banks.len(), MAX_PROFILES + 1);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("gate.json");
        save_private(
            &path,
            &json!({"url":url, "token":"x".repeat(2048), "banks":banks}),
        )?;
        assert!(path.metadata()?.len() > 4096);
        let gate = Gate::open(&path)?;
        let other = format!("m-{}-{}", Uuid::new_v4(), agents[MAX_PROFILES - 1].id());
        assert!(recall(&gate, &other).await?.starts_with("HTTP/1.1 403 "));
        let app = Router::new().route(
            &format!("/v1/default/banks/{bank}/memories/recall"),
            post(|| async { Json(json!({"results":[]})) }),
        );
        let upstream = tokio::spawn(async move { axum::serve(listener, app).await });
        let reply = recall(&gate, bank).await?;
        upstream.abort();
        assert!(reply.starts_with("HTTP/1.1 200 "));
        Ok(())
    }

    #[test]
    fn reject_unsupported_bank_sets_and_oversized_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("gate.json");
        let config = |banks: Vec<String>| json!({"url":"http://127.0.0.1:8888","token":"fixture-only","banks":banks});
        let short = || format!("m-{}-chad", Uuid::new_v4());
        save_private(&path, &config(vec![short()]))?;
        Gate::open(&path)?;
        for denied in [
            (0..MAX_PROFILES + 2).map(|_| short()).collect(),
            vec![short(), format!("m-{}-alex", Uuid::new_v4())],
            vec![short(), format!("m-{}-a{}", Uuid::new_v4(), "0".repeat(25))],
            vec![short(), format!("m-{}-a{}", Uuid::new_v4(), "Z".repeat(24))],
        ] {
            std::fs::write(&path, config(denied).to_string())?;
            assert!(Gate::open(&path).is_err());
        }
        let valid = config(vec![short()]).to_string();
        std::fs::write(&path, format!("{valid:8193}"))?;
        assert!(Gate::open(&path).is_err());
        Ok(())
    }
}

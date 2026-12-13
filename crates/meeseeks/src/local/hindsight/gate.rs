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
use meeseeks_device::{IO_LIMIT, recall::valid_question};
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
        ensure!(info.mode() & 0o7777 == 0o600 && info.nlink() == 1 && info.len() <= 4096);
        let settings: Settings = read_private(path)?;
        let mut banks = HashSet::new();
        for bank in settings.banks {
            ensure!(valid_bank(&bank) && banks.insert(bank));
        }
        ensure!(!banks.is_empty());
        let client = Client::configured(Config {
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
        let bytes = timeout(IO_LIMIT, to_bytes(Body::new(body), 4096))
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
                    json!({"success":true,"bank_id":bank,"items_count":1,"async":false}),
                ))
            }
            "memories/recall" => {
                let query = body["query"].as_str().ok_or(Code::BAD_REQUEST)?;
                if !valid_question(query) || body != recall_payload(query) {
                    return Err(Code::BAD_REQUEST);
                }
                let ids = self
                    .client
                    .recall(bank, query)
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

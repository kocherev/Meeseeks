//! Optional index of approved notes. Core resolves each hit against local scope and revocation.
use anyhow::{Result, anyhow, ensure};
use meeseeks::memory::MAX_DOCUMENT_TAGS;
use meeseeks_device::read_private;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, os::unix::fs::MetadataExt, path::Path, time::Duration};

pub(super) mod gate;

const RESPONSE_LIMIT: usize = 64 * 1024;
const DOCUMENTS_HEADER: &str = "x-meeseeks-documents";
// A private gate checks the exact Core payload, including on older installations.
const GATE_BUDGET: usize = 256;
// Hindsight can rank many superseded IDs before the current revision. This only
// widens candidate retrieval. Model input and the response byte cap stay fixed.
const RANKING_BUDGET: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    url: String,
    token: Option<String>,
    #[serde(default)]
    chat_queries: bool,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    origin: String,
    pub destination: String,
    via_gate: bool,
    pub chat_queries: bool,
}

fn uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|v| v.to_string() == id)
}

fn valid_tags(tags: &[String]) -> bool {
    let mut seen = HashSet::new();
    tags.len() <= MAX_DOCUMENT_TAGS && tags.iter().all(|id| uuid(id) && seen.insert(id))
}

fn valid_bank(bank: &str) -> bool {
    bank.strip_prefix("m-")
        .and_then(|v| v.split_at_checked(36))
        .is_some_and(|(id, suffix)| {
            uuid(id)
                && suffix.strip_prefix('-').is_some_and(|scope| {
                    scope == "company" || scope.parse::<meeseeks_device::Agent>().is_ok()
                })
        })
}

fn bounded(text: &str) -> bool {
    text.len() <= 512 && !text.trim().is_empty()
}

fn valid_socket(path: &str) -> bool {
    std::os::unix::net::SocketAddr::from_pathname(path).is_ok()
        && path.strip_prefix('/').is_some_and(|rest| {
            rest.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        })
}

fn index_payload(document: &str, text: &str) -> Value {
    json!({"items":[{"content":text,"document_id":document,"update_mode":"replace"}],"async":false})
}

fn recall_payload(query: &str, budget: usize) -> Value {
    json!({"query":query,"budget":"low","max_tokens":budget,"trace":false,"include":{"entities":null}})
}

impl Client {
    pub fn open(config: &Path, profile: &Path) -> Result<Self> {
        let invalid = || anyhow!("Use a private Hindsight configuration outside the profile.");
        let info = config.symlink_metadata().map_err(|_| invalid())?;
        let profile = profile.canonicalize().map_err(|_| invalid())?;
        let resolved = config.canonicalize().map_err(|_| invalid())?;
        ensure!(
            info.is_file()
                && info.nlink() == 1
                && info.len() <= 4096
                && !resolved.starts_with(profile),
            invalid()
        );
        let config: Config = read_private(&resolved).map_err(|_| invalid())?;
        let Some(path) = config.url.strip_prefix("unix://") else {
            return Self::loopback(config);
        };
        ensure!(valid_socket(path), "Use an absolute Unix socket path.");
        // HTTP needs an authority even when the socket supplies the entire route.
        Self::build(
            &config,
            "http://localhost",
            reqwest::Client::builder().unix_socket(path),
        )
    }

    fn loopback(config: Config) -> Result<Self> {
        // Parse the exact authority before URL normalization can accept host aliases.
        let port = config
            .url
            .strip_prefix("http://127.0.0.1:")
            .or_else(|| config.url.strip_prefix("http://[::1]:"));
        ensure!(
            port.is_some_and(
                |s| s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<u16>().is_ok_and(|n| n > 0)
            ),
            "Use a numeric loopback HTTP address with an explicit port."
        );
        Self::build(&config, &config.url, reqwest::Client::builder())
    }

    fn build(config: &Config, origin: &str, builder: reqwest::ClientBuilder) -> Result<Self> {
        // Consent to index a revision is specific to the endpoint and account.
        let destination = meeseeks_device::fingerprint(&format!(
            "{}\0{}",
            config.url,
            config.token.as_deref().unwrap_or_default()
        ));
        let mut headers = HeaderMap::new();
        if let Some(token) = &config.token {
            ensure!(
                (1..=2048).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic()),
                "Invalid Hindsight token."
            );
            let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| anyhow!("Invalid Hindsight token."))?;
            auth.set_sensitive(true);
            headers.insert(AUTHORIZATION, auth);
        }
        let http = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .default_headers(headers)
            .build()
            .map_err(|_| anyhow!("Could not configure Hindsight."))?;
        Ok(Self {
            http,
            destination,
            via_gate: config.url.starts_with("unix://"),
            origin: origin.to_owned(),
            chat_queries: config.chat_queries,
        })
    }

    async fn post(
        &self,
        bank: &str,
        suffix: &str,
        payload: Value,
        tags: &[String],
        timeout: Duration,
    ) -> Result<Value> {
        ensure!(valid_bank(bank), "Invalid memory bank.");
        let url = format!("{}/v1/default/banks/{bank}/memories{suffix}", self.origin);
        // reqwest errors may include the full URL. Never return the transport error or body.
        let mut request = self.http.post(url).timeout(timeout).json(&payload);
        if self.via_gate && !tags.is_empty() {
            // Older gates ignore this header and require the original request body.
            let mut ids = HeaderValue::from_str(&tags.join(","))?;
            ids.set_sensitive(true);
            request = request.header(DOCUMENTS_HEADER, ids);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow!("Hindsight request failed."))?;
        ensure!(
            response.status().is_success(),
            "Hindsight rejected the request."
        );
        let mut body = Vec::new();
        while let Some(bytes) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("Incomplete Hindsight response."))?
        {
            ensure!(
                bytes.len() <= RESPONSE_LIMIT - body.len(),
                "Hindsight response too large."
            );
            body.extend_from_slice(&bytes);
        }
        serde_json::from_slice(&body).map_err(|_| anyhow!("Invalid Hindsight response."))
    }

    /// Only a matching gate receipt confirms that the upstream write included the tag.
    pub async fn index(&self, bank: &str, document: &str, text: &str) -> Result<bool> {
        ensure!(uuid(document) && bounded(text), "Invalid approved memory.");
        let mut payload = index_payload(document, text);
        if !self.via_gate {
            payload["items"][0]["tags"] = json!([document]);
        }
        let ack = self
            .post(bank, "", payload, &[], Duration::from_secs(20))
            .await?;
        ensure!(
            ack["success"] == true
                && ack["bank_id"] == bank
                && ack["items_count"] == 1
                && ack["async"] == false,
            "Hindsight did not confirm the memory."
        );
        Ok(!self.via_gate || ack["tagged_document"] == document)
    }

    pub async fn recall(&self, bank: &str, query: &str, tags: &[String]) -> Result<Vec<String>> {
        ensure!(bounded(query), "Invalid memory query.");
        ensure!(valid_tags(tags), "Invalid document list.");
        let mut payload = recall_payload(
            query,
            if self.via_gate {
                GATE_BUDGET
            } else {
                RANKING_BUDGET
            },
        );
        if !self.via_gate && !tags.is_empty() {
            payload["tags"] = json!(tags);
            payload["tags_match"] = json!("any_strict");
        }
        let page = self
            .post(bank, "/recall", payload, tags, Duration::from_secs(1))
            .await?;
        ensure!(
            page.get("bank_id").is_none_or(|id| id == bank),
            "Unexpected memory bank."
        );
        let hits = page["results"]
            .as_array()
            .ok_or_else(|| anyhow!("Invalid memory results."))?;
        // Only local validation can tell which ranked IDs are still current.
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for hit in hits {
            ensure!(hit.is_object(), "Invalid memory result.");
            // Consolidated observations can have no backing document.
            match hit.get("document_id") {
                None | Some(Value::Null) => continue,
                Some(Value::String(id)) if uuid(id) => {
                    if seen.insert(id) && (tags.is_empty() || tags.contains(id)) {
                        ids.push(id.clone());
                    }
                }
                _ => anyhow::bail!("Invalid memory reference."),
            }
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        http::{StatusCode, Uri},
        response::IntoResponse,
        routing::post,
    };
    use std::{
        fs,
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    };

    const BANK: &str = "m-c5756af9-e98c-4416-982f-a20647c8cf65-sales";
    const DOC: &str = "6655c4c3-aead-4666-9aa5-a4c22886e9b8";

    #[test]
    fn config_must_be_private_outside_the_profile_and_http_must_be_loopback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let profile = dir.path().join("profile");
        fs::create_dir(&profile)?;
        let path = dir.path().join("settings.json");
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        file.write_all(br#"{"url":"http://127.0.0.1:8888"}"#)?;
        Client::open(&path, &profile)?;
        assert!(Client::open(&path, dir.path()).is_err());
        let link = dir.path().join("link");
        symlink(&path, &link)?;
        assert!(Client::open(&link, &profile).is_err());
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        assert!(Client::open(&path, &profile).is_err());
        let open = |url: &str| {
            Client::loopback(Config {
                url: url.into(),
                token: None,
                chat_queries: false,
            })
        };
        open("http://[::1]:8888")?;
        for invalid in [
            "http://localhost:8888",
            "http://127.1:8888",
            "http://[::2]:80",
            "http://127.0.0.1:0",
            "http://127.0.0.1:80/path",
            "http://127.0.0.1:80@example.org",
        ] {
            assert!(open(invalid).is_err());
        }
        Ok(())
    }

    async fn fake(app: Router) -> Result<Client> {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", socket.local_addr()?);
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        Client::loopback(Config {
            url,
            token: Some("fixture-only".into()),
            chat_queries: false,
        })
    }

    #[tokio::test]
    async fn core_uses_the_configured_unix_socket_and_binds_approval_to_its_path() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let profile = dir.path().join("profile");
        fs::create_dir(&profile)?;
        let file = dir.path().join("settings.json");
        let socket = dir.path().join("memory.sock");
        let url = format!("unix://{}", socket.display());
        meeseeks_device::save_private(&file, &json!({"url":url,"token":"fixture-only"}))?;
        let client = Client::open(&file, &profile)?;
        let listener = tokio::net::UnixListener::bind(&socket)?;
        let app = Router::new().fallback(post(|uri: Uri, headers: HeaderMap, Json(body):Json<Value>| async move {
            assert_eq!(body,json!({"query":"Explicit","budget":"low","max_tokens":256,"trace":false,"include":{"entities":null}}));
            assert_eq!(headers[AUTHORIZATION], "Bearer fixture-only");
            assert_eq!(
                uri.path(),
                format!("/v1/default/banks/{BANK}/memories/recall")
            );
            Json(json!({"results":[{"document_id":DOC}]}))
        }));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert_eq!(client.recall(BANK, "Explicit", &[]).await?, [DOC]);
        server.abort();

        let open = |url: &str, token: &str| -> Result<Client> {
            fs::write(&file, json!({"url":url,"token":token}).to_string())?;
            Client::open(&file, &profile)
        };
        assert_ne!(
            client.destination,
            open(&format!("{url}-new"), "fixture-only")?.destination
        );
        assert_ne!(client.destination, open(&url, "rotated")?.destination);
        for invalid in [
            "unix://relative",
            "unix://host/run/a",
            "unix:///",
            "unix:////a",
            "unix:///run/.",
            "unix:///run/../a",
            "unix:///run//a",
            "unix:///run/a/",
            "unix:///run/a?b",
            "unix:///run/a#b",
            "unix:///run/%2e",
            "unix:///run/a\n",
        ] {
            assert!(open(invalid, "fixture-only").is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_a_matching_gate_receipt_enables_strict_queries() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let socket = dir.path().join("memory.sock");
        let profile = dir.path().join("profile");
        fs::create_dir(&profile)?;
        let file = dir.path().join("settings.json");
        meeseeks_device::save_private(
            &file,
            &json!({"url":format!("unix://{}",socket.display())}),
        )?;
        let client = Client::open(&file, &profile)?;
        let listener = tokio::net::UnixListener::bind(&socket)?;
        const OTHER: &str = "ef1ecf9b-b359-4e98-973d-a41c71e18621";
        async fn reply(headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
            if let Some(text) = body["items"][0]["content"].as_str() {
                assert!(!headers.contains_key(DOCUMENTS_HEADER));
                assert_eq!(body, index_payload(DOC, text));
                let mut ack = json!({"success":true,"bank_id":BANK,"items_count":1,"async":false});
                match text {
                    "supported" => ack["tagged_document"] = json!(DOC),
                    "mismatch" => ack["tagged_document"] = json!(OTHER),
                    _ => (),
                }
                return Json(ack);
            }
            assert_eq!(body, recall_payload("Explicit", 256));
            assert_eq!(headers["x-meeseeks-documents"], DOC);
            // A rolled-back gate ignores the header and returns both IDs.
            Json(json!({"results":[{"document_id":OTHER},{"document_id":DOC}]}))
        }
        let app = Router::new().fallback(post(reply));
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        assert!(!client.index(BANK, DOC, "legacy").await?);
        assert!(!client.index(BANK, DOC, "mismatch").await?);
        assert!(client.index(BANK, DOC, "supported").await?);
        assert_eq!(
            client.recall(BANK, "Explicit", &[DOC.to_owned()]).await?,
            [DOC]
        );
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn only_an_approved_note_and_an_explicit_query_cross_the_wire() -> Result<()> {
        async fn handle(uri: Uri, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
            assert_eq!(headers[AUTHORIZATION], "Bearer fixture-only");
            assert!(!headers.contains_key(DOCUMENTS_HEADER));
            let base = format!("/v1/default/banks/{BANK}/memories");
            if uri.path() == base {
                assert_eq!(
                    body,
                    json!({"items":[{"content":"Approved","document_id":DOC,"update_mode":"replace","tags":[DOC]}],"async":false})
                );
                Json(
                    json!({"bank_id":BANK,"success":true,"items_count":1,"async":false,"usage":null}),
                )
            } else {
                assert_eq!(uri.path(), format!("{base}/recall"));
                assert_eq!(
                    body,
                    json!({"query":"Explicit","budget":"low","max_tokens":1024,"trace":false,"include":{"entities":null},"tags":[DOC],"tags_match":"any_strict"})
                );
                Json(
                    json!({"results":[{"document_id":DOC,"text":"Remote prose"},{"document_id":null},{"document_id":DOC}]}),
                )
            }
        }
        let client = fake(Router::new().fallback(post(handle))).await?;
        assert!(client.index(BANK, DOC, "Approved").await?);
        assert_eq!(
            client.recall(BANK, "Explicit", &[DOC.to_owned()]).await?,
            [DOC]
        );
        assert!(client.index(BANK, "../x", "Approved").await.is_err());
        assert!(
            client
                .recall(&format!("{BANK}/.."), "Explicit", &[])
                .await
                .is_err()
        );
        assert!(client.recall(BANK, &"é".repeat(257), &[]).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn keep_the_whole_bounded_ranking_until_local_revision_checks() -> Result<()> {
        let client = fake(Router::new().fallback(post(|| async {
            let mut hits: Vec<_> = (0..9)
                .map(|_| json!({"document_id":uuid::Uuid::new_v4().to_string()}))
                .collect();
            hits.push(json!({"document_id":DOC}));
            Json(json!({"results":hits}))
        })))
        .await?;
        let ids = client.recall(BANK, "Explicit", &[]).await?;
        assert_eq!(ids.last().map(String::as_str), Some(DOC));
        Ok(())
    }

    #[tokio::test]
    async fn errors_reveal_no_wire_data_and_redirects_never_reach_the_destination() -> Result<()> {
        let client = fake(Router::new().fallback(post(
            |uri: Uri, Json(body): Json<Value>| async move {
                if uri.path() == "/redirected" {
                    return Json(json!({"results":[]})).into_response();
                }
                match body["query"].as_str() {
                    Some("redirect") => (
                        StatusCode::TEMPORARY_REDIRECT,
                        [("location", "/redirected")],
                    )
                        .into_response(),
                    Some("overflow") => format!(
                        r#"{{"results":[],"text":"{}"}}"#,
                        "a".repeat(RESPONSE_LIMIT)
                    )
                    .into_response(),
                    Some("timeout") => std::future::pending().await,
                    Some("malformed") => "not JSON".into_response(),
                    Some(_) => Json(json!({"results":[{"document_id":"private-wire-text"}]}))
                        .into_response(),
                    None => {
                        let mut ack =
                            json!({"bank_id":BANK,"success":true,"items_count":1,"async":false});
                        match body["items"][0]["content"].as_str().unwrap() {
                            "scope" => ack["bank_id"] = json!("wrong"),
                            "count" => ack["items_count"] = json!(2),
                            "queued" => ack["async"] = json!(true),
                            _ => ack["success"] = json!(false),
                        }
                        Json(ack).into_response()
                    }
                }
            },
        )))
        .await?;
        for input in ["scope", "count", "queued", "failed"] {
            assert!(client.index(BANK, DOC, input).await.is_err());
        }
        for query in [
            "redirect",
            "overflow",
            "malformed",
            "private-input",
            "timeout",
        ] {
            let result =
                tokio::time::timeout(Duration::from_secs(2), client.recall(BANK, query, &[]))
                    .await?;
            let error = format!("{:?}", result.unwrap_err());
            for private in [
                BANK,
                "fixture-only",
                "private-wire-text",
                "private-input",
                "not JSON",
            ] {
                assert!(!error.contains(private));
            }
        }
        Ok(())
    }
}

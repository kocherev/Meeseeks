//! Pairing files stay in a private directory. Only the token digest identifies a device.
use super::*;
use reqwest::{Client, StatusCode};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    endpoint: Endpoint,
    key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Pairing {
    Local { socket: PathBuf, token: String },
    Secure { endpoint: Endpoint, token: String },
}

pub fn secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub fn invite(path: &Path, endpoint: Endpoint, key: String) -> Result<()> {
    ensure!(
        path.extension().is_some_and(|x| x == "meeseeks"),
        "Use a new .meeseeks invitation file."
    );
    save_private(path, &Invitation { endpoint, key })
}

const PENDING: &str = "pairing.pending";
pub(crate) const CONFIRMED: &str = "pairing-v2.json";
pub(crate) const LEGACY: &str = "pairing.json";

fn store(dir: &Path, name: &str, pairing: &Pairing) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir)
        .context("Choose a new device directory.")?;
    save_private(&dir.join(name), pairing)
}

pub fn local(dir: &Path, home: &Path) -> Result<String> {
    let token = secret();
    let id = fingerprint(&token);
    store(
        dir,
        CONFIRMED,
        &Pairing::Local {
            socket: home.join("device.sock"),
            token,
        },
    )?;
    Ok(id)
}

pub fn validate_host(host: &str) -> Result<()> {
    ensure!(
        host.len() <= 253
            && host.split('.').all(|s| !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "Use a hostname or IPv4 address without a port."
    );
    Ok(())
}

fn origin(endpoint: &Endpoint) -> Result<String> {
    validate_host(&endpoint.host)?;
    ensure!(endpoint.port > 0, "Missing HTTPS port.");
    Ok(format!("https://{}:{}", endpoint.host, endpoint.port))
}

pub async fn join(file: &Path, dir: &Path) -> Result<String> {
    redeem(read_private(file)?, dir).await
}

pub async fn import(input: &str, dir: &Path) -> Result<String> {
    let input = input.trim();
    let data = if input.starts_with('{') {
        input.as_bytes().to_vec()
    } else {
        let path = Path::new(input);
        ensure!(
            path.extension().is_some_and(|v| v == "meeseeks") && path.symlink_metadata()?.is_file(),
            "Choose an invitation."
        );
        use std::io::Read;
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(REQUEST_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        bytes
    };
    ensure!(data.len() <= REQUEST_LIMIT, "Invitation too large.");
    let invitation: Invitation =
        serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("Invalid invitation."))?;
    redeem(invitation, dir).await
}

async fn redeem(invitation: Invitation, dir: &Path) -> Result<String> {
    let Invitation { endpoint, key } = invitation;
    ensure!(
        key.len() == 64 && key.bytes().all(|v| v.is_ascii_hexdigit()),
        "Invalid invitation key."
    );
    let client = secure_client(&endpoint.certificate)?;
    let url = format!("{}/v1/redeem", origin(&endpoint)?);
    let token = secret();
    let id = fingerprint(&token);
    // A lost reply must not strand a registered device without its credential.
    store(dir, PENDING, &Pairing::Secure { endpoint, token })?;
    let outcome = client
        .post(url)
        .timeout(IO_LIMIT * 2)
        .json(&Redemption {
            invitation: key,
            device_id: id.clone(),
        })
        .send()
        .await;
    match outcome {
        Ok(response) if response.status() == StatusCode::NO_CONTENT => {
            fs::rename(dir.join(PENDING), dir.join(CONFIRMED))?;
            Ok(id)
        }
        Ok(response) if response.status() == StatusCode::UNAUTHORIZED => {
            discard_pending(dir)?;
            anyhow::bail!("Invitation rejected. Use a fresh invitation.")
        }
        Err(error) if error.is_connect() => {
            discard_pending(dir)?;
            anyhow::bail!("Could not verify the server. Check the address and connection.")
        }
        _ => {
            anyhow::bail!("Pairing unconfirmed. Sync this directory to check the saved credential.")
        }
    }
}

fn discard_pending(dir: &Path) -> Result<()> {
    fs::remove_file(dir.join(PENDING))?;
    fs::remove_dir(dir)?;
    Ok(())
}

pub(crate) async fn confirmed(dir: &Path) -> Result<bool> {
    if dir.join(CONFIRMED).try_exists()? || dir.join(LEGACY).try_exists()? {
        return Ok(true);
    }
    if !dir.join(PENDING).try_exists()? {
        return Ok(false);
    }
    // The server may have consumed the invitation before the connection dropped.
    // Prove the provisional token works before opening any chat or outbox.
    private_home(dir)?;
    let (http, url, token) = client_for(&dir.join(PENDING))?;
    let response = device_request(&http, &url, &token)
        .timeout(IO_LIMIT * 2)
        .json(&Request::Events {
            after: 0,
            follow: false,
        })
        .send()
        .await?;
    match response.status() {
        StatusCode::OK => {
            fs::rename(dir.join(PENDING), dir.join(CONFIRMED))?;
            Ok(true)
        }
        StatusCode::UNAUTHORIZED => {
            discard_pending(dir)?;
            Ok(false)
        }
        _ => anyhow::bail!("Pairing still unconfirmed."),
    }
}

// Provisional credentials need the same protocol negotiation as a paired device.
pub(crate) fn device_request(http: &Client, url: &str, token: &str) -> reqwest::RequestBuilder {
    http.post(url)
        .bearer_auth(token)
        .header("x-meeseeks-agents", "1")
        .header("x-meeseeks-roster", "1")
        .header("x-meeseeks-context", "1")
}

pub fn connect(dir: &Path) -> Result<(Client, String, String)> {
    client_for(&dir.join(CONFIRMED))
}

fn client_for(path: &Path) -> Result<(Client, String, String)> {
    let pairing: Pairing = read_private(path)?;
    let (client, base, token) = match pairing {
        Pairing::Local { socket, token } => (
            Client::builder()
                .unix_socket(socket)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(LONG_POLL + IO_LIMIT)
                .build()?,
            "http://localhost".to_string(),
            token,
        ),
        Pairing::Secure { endpoint, token } => (
            secure_client(&endpoint.certificate)?,
            origin(&endpoint)?,
            token,
        ),
    };
    Ok((client, format!("{base}/v1/request"), token))
}

pub fn secure_client(certificate: &[u8]) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .min_tls_version(reqwest::tls::Version::TLS_1_3)
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(certificate)?)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(IO_LIMIT)
        .timeout(LONG_POLL + IO_LIMIT)
        .build()?)
}

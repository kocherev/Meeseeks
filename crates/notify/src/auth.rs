use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::header::HeaderValue;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use rustix::{
    fs::{Mode, OFlags, open},
    process::geteuid,
};
use rustls_pki_types::{PrivatePkcs8KeyDer, pem::PemObject};
use serde::Deserialize;
use serde_json::json;
use std::{
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Environment {
    Sandbox,
    Production,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Config {
    pub environment: Environment,
    pub topic: String,
    team_id: String,
    key_id: String,
    key_file: PathBuf,
}

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = read_private(path)?;
        let config: Self =
            serde_json::from_slice(&bytes).map_err(|_| anyhow!("Invalid APNs configuration."))?;
        ensure!(
            [&config.team_id, &config.key_id]
                .iter()
                .all(|id| id.len() == 10 && id.bytes().all(|c| c.is_ascii_alphanumeric())),
            "Expected 10-character Apple team and key IDs."
        );
        ensure!(
            config.topic.len() <= 255
                && config.topic.split('.').all(|part| !part.is_empty()
                    && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')),
            "Invalid APNs bundle ID."
        );
        Ok(config)
    }

    pub fn signer(&self) -> Result<Signer> {
        let pem = read_private(&self.key_file)?;
        let key = Zeroizing::new(
            PrivatePkcs8KeyDer::from_pem_slice(&pem)
                .map_err(|_| anyhow!("Expected a PKCS#8 private key."))?,
        );
        let pair = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            key.secret_pkcs8_der(),
            &SystemRandom::new(),
        )
        .map_err(|_| anyhow!("Expected an Apple P-256 signing key."))?;
        Ok(Signer {
            pair,
            header: URL_SAFE_NO_PAD.encode(json!({"alg":"ES256","kid":self.key_id}).to_string()),
            issuer: self.team_id.clone(),
            cached: Mutex::new(None),
        })
    }
}

fn read_private(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    const LIMIT: u64 = 16 * 1024;
    ensure!(path.is_absolute(), "Use an absolute path for APNs files.");
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let input = File::from(open(path, flags, Mode::empty()).context("Cannot open APNs file.")?);
    let meta = input.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "APNs files must be private and owned by the service account."
    );
    let mut bytes = Zeroizing::new(Vec::new());
    input.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "APNs file is too large.");
    Ok(bytes)
}

pub(super) struct Signer {
    pair: EcdsaKeyPair,
    header: String,
    issuer: String,
    cached: Mutex<Option<(u64, HeaderValue)>>,
}

impl Signer {
    pub fn bearer(&self, now: u64) -> Result<HeaderValue> {
        // Apple permits updates only every 20 to 60 minutes, even on concurrent streams.
        let mut cached = self
            .cached
            .lock()
            .map_err(|_| anyhow!("APNs signing unavailable."))?;
        if let Some((issued, header)) = cached.as_ref() {
            ensure!(now >= *issued, "Check the APNs host clock.");
            if now - issued < 50 * 60 {
                return Ok(header.clone());
            }
        }
        let claims = URL_SAFE_NO_PAD.encode(json!({"iss":self.issuer,"iat":now}).to_string());
        let body = format!("{}.{claims}", self.header);
        let signature = self
            .pair
            .sign(&SystemRandom::new(), body.as_bytes())
            .map_err(|_| anyhow!("APNs signing failed."))?;
        let signed = Zeroizing::new(format!(
            "bearer {body}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        ));
        let mut bearer = HeaderValue::from_str(&signed)?;
        bearer.set_sensitive(true);
        *cached = Some((now, bearer.clone()));
        Ok(bearer)
    }
}

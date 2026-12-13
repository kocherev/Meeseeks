//! Apple push notifications for the private pilot.
mod auth;
#[cfg(test)]
mod tests;

use anyhow::Result;
use auth::{Config, Environment, Signer};
use reqwest::{Client, ClientBuilder, Response, Version, header::AUTHORIZATION};
use ring::digest::{SHA256, digest};
use serde_json::json;
use std::{
    env,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Complete,
    Reminder,
    Attention,
    Failed,
}

impl Alert {
    fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Complete => ("complete", "Your result is ready."),
            Self::Reminder => ("reminder", "You have a reminder."),
            Self::Attention => ("attention", "I need your input."),
            Self::Failed => ("failed", "I couldn't finish a task."),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// Apple accepted the alert. Device delivery is best effort.
    Accepted,
    /// Retire only the registration used for this attempt.
    InvalidToken,
    RetryAfter(Duration),
    Rejected,
    /// The server may have accepted the request. Do not send it again automatically.
    Uncertain,
}

/// APNs device tokens have variable length. Cap the encoded path at 4 KiB.
pub fn valid_token(token: &str) -> bool {
    (2..=4096).contains(&token.len())
        && token.len().is_multiple_of(2)
        && token.bytes().all(|b| b.is_ascii_hexdigit())
}

pub struct Apns {
    http: Client,
    origin: String,
    topic: String,
    signer: Signer,
}

impl Apns {
    /// Absent configuration keeps notifications off. Invalid settings never enable delivery.
    pub fn from_env() -> Result<Option<Self>> {
        env::var_os("MEESEEKS_APNS_CONFIG")
            .map(|path| Self::from_file(Path::new(&path)))
            .transpose()
    }

    pub fn from_file(path: &Path) -> Result<Self> {
        let config = Config::read(path)?;
        Ok(Self {
            signer: config.signer()?,
            topic: config.topic,
            origin: match config.environment {
                Environment::Sandbox => "https://api.sandbox.push.apple.com",
                Environment::Production => "https://api.push.apple.com",
            }
            .into(),
            http: Self::client().build()?,
        })
    }

    fn client() -> ClientBuilder {
        Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .http2_prior_knowledge()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(3600))
    }

    pub async fn send(&self, token: &str, job_id: i64, kind: Alert, route: &str) -> Delivery {
        if !valid_token(token) {
            return Delivery::InvalidToken;
        }
        if job_id <= 0
            || route.len() != 64
            || !route
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Delivery::Rejected;
        }
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return Delivery::Rejected;
        };
        let Ok(bearer) = self.signer.bearer(now.as_secs()) else {
            return Delivery::Rejected;
        };
        let token = token.to_ascii_lowercase();
        let (code, body) = kind.details();
        let identity = format!("{}:{token}:{job_id}:{code}:{route}", self.topic);
        let hash = digest(&SHA256, identity.as_bytes());
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&hash.as_ref()[..16]);
        let id = uuid::Builder::from_custom_bytes(bytes).into_uuid();
        let response = self
            .http
            .post(format!("{}/3/device/{token}", self.origin))
            .header(AUTHORIZATION, bearer)
            .header("apns-topic", &self.topic)
            .header("apns-id", id.to_string())
            .header("apns-collapse-id", id.to_string())
            .header("apns-priority", "10")
            .header("apns-expiration", now.as_secs() + 3600)
            .header("apns-push-type", "alert")
            .json(&json!({
                "aps":{"alert":{"title":"Meeseeks","body":body},"sound":"default","thread-id":"meeseeks"},
                "job":job_id.to_string(), "route":route
            }))
            .send()
            .await;
        match response {
            Ok(reply) => classify(reply, id).await,
            Err(error) if error.is_connect() => Delivery::RetryAfter(Duration::from_secs(30)),
            Err(_) => Delivery::Uncertain,
        }
    }
}

async fn classify(mut reply: Response, id: Uuid) -> Delivery {
    if reply.version() != Version::HTTP_2
        || reply
            .headers()
            .get("apns-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<Uuid>().ok())
            != Some(id)
    {
        return Delivery::Uncertain;
    }
    let status = reply.status().as_u16();
    match status {
        200 => return Delivery::Accepted,
        410 => return Delivery::InvalidToken,
        500..=599 => return Delivery::RetryAfter(Duration::from_secs(15 * 60)),
        400 | 429 => (),
        _ => return Delivery::Rejected,
    }
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = reply.chunk().await {
        if body.len() + chunk.len() > 4096 {
            return Delivery::Rejected;
        }
        body.extend_from_slice(&chunk);
    }
    let json = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
    match (status, json["reason"].as_str()) {
        (400, Some("BadDeviceToken" | "DeviceTokenNotForTopic")) => Delivery::InvalidToken,
        (429, Some("TooManyProviderTokenUpdates")) => {
            Delivery::RetryAfter(Duration::from_secs(1200))
        }
        (429, _) => Delivery::RetryAfter(Duration::from_secs(60)),
        _ => Delivery::Rejected,
    }
}

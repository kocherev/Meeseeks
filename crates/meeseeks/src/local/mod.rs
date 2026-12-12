//! The local owner and paired HTTP clients use separate private sockets.
mod client;
mod device;
mod service;

pub use client::{chat, run};

use anyhow::{Context, Result, ensure};
use rustix::process::geteuid;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const IO_LIMIT: Duration = Duration::from_secs(5);
const LONG_POLL: Duration = Duration::from_secs(20);
const REQUEST_LIMIT: usize = 64 * 1024;
const RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
const PAGE: i64 = 128;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Pair {
        id: String,
    },
    Devices,
    Revoke {
        id: String,
    },
    Status,
    Submit {
        request: String,
        prompt: String,
    },
    Job {
        id: i64,
        #[serde(default)]
        wait: bool,
    },
    Jobs,
    Events {
        after: i64,
        #[serde(default)]
        follow: bool,
    },
    Stop,
}

fn fingerprint(token: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

type Response = Result<Value, String>;

pub(crate) fn private_home(home: &Path) -> Result<()> {
    let meta = home.metadata()?;
    ensure!(
        meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "Choose a private MEESEEKS_HOME owned by you with mode 700."
    );
    Ok(())
}

fn authenticate(stream: &UnixStream) -> Result<()> {
    ensure!(
        stream.peer_cred()?.uid() == geteuid().as_raw(),
        "Unexpected local account."
    );
    Ok(())
}

async fn send(stream: &mut UnixStream, value: &impl Serialize, limit: usize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() < limit, "Local message exceeds {limit} bytes.");
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    Ok(())
}

async fn receive<T: DeserializeOwned>(stream: &mut UnixStream, limit: usize) -> Result<T> {
    let mut bytes = Vec::new();
    BufReader::new(stream.take(limit as u64))
        .read_until(b'\n', &mut bytes)
        .await?;
    ensure!(
        bytes.last() == Some(&b'\n'),
        "Incomplete or oversized local message."
    );
    serde_json::from_slice(&bytes).context("Invalid local message.")
}

//! The local owner and paired HTTP clients use separate private sockets.
mod client;
mod hindsight;
mod service;
mod tls;
mod tools;

pub use client::{chat, run};
pub(crate) use service::check_terminal;

use anyhow::{Context, Result, ensure};
pub(crate) use meeseeks_device::private_home;
use meeseeks_device::{
    Device, Endpoint, IO_LIMIT, LONG_POLL, PAGE, REQUEST_LIMIT, RESPONSE_LIMIT, Redemption,
    Request, fingerprint, pairing, read_private, save_private,
};
use rustix::process::geteuid;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::state::PROFILE_FORMAT;

type Response = Result<Value, String>;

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

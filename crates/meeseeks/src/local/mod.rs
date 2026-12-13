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
    let mut reader = BufReader::new(stream.take(limit as u64));
    reader.read_until(b'\n', &mut bytes).await?;
    ensure!(
        bytes.last() == Some(&b'\n'),
        "Incomplete or oversized local message."
    );
    // Each peer sends one frame. Dropping read-ahead would hide a computer cancellation.
    ensure!(
        reader.buffer().is_empty(),
        "Unexpected data after local message."
    );
    serde_json::from_slice(&bytes).context("Invalid local message.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer_request() -> Request {
        Request::ComputerTool {
            thread: "test".into(),
            turn: "one".into(),
            arguments: serde_json::json!({
                "action":"run","expected_revision":0,"script":"printf test"
            }),
        }
    }

    #[tokio::test]
    async fn reject_a_computer_request_and_trailing_byte_in_one_write() -> Result<()> {
        let (mut client, mut server) = UnixStream::pair()?;
        let mut bytes = serde_json::to_vec(&computer_request())?;
        bytes.extend_from_slice(b"\nx");
        assert_eq!(client.write(&bytes).await?, bytes.len());
        let result =
            tokio::time::timeout(IO_LIMIT, receive::<Request>(&mut server, REQUEST_LIMIT)).await?;
        assert!(result.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn one_message_each_way_needs_no_half_close() -> Result<()> {
        let (mut client, mut server) = UnixStream::pair()?;
        let message = computer_request();
        let length = serde_json::to_vec(&message)?.len() + 1;
        send(&mut client, &message, length).await?;
        let request = tokio::time::timeout(IO_LIMIT, receive(&mut server, length)).await??;
        assert!(matches!(request, Request::ComputerTool { .. }));
        let response: Response = Ok(Value::Bool(true));
        send(&mut server, &response, RESPONSE_LIMIT).await?;
        let reply: Response =
            tokio::time::timeout(IO_LIMIT, receive(&mut client, RESPONSE_LIMIT)).await??;
        assert_eq!(reply, response);
        Ok(())
    }
}

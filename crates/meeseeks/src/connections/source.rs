//! The operator chooses a fixed source. Lookup strings never become paths or socket input.
use super::{Feed, Lookup, Record, label};
use anyhow::{Result, ensure};
use meeseeks_device::{AgentId, roster::MAX_PROFILES};
use rustix::{
    fs::{Dir, Mode, OFlags, open, openat},
    process::geteuid,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    task::spawn_blocking,
    time::timeout,
};

const POLICY_BYTES: u64 = 32 * 1024;
const DATA_BYTES: u64 = 256 * 1024;
const MAX_MATCHES: usize = 8;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    File,
    Bridge,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Approved {
    pub id: String,
    pub label: String,
    pub agents: Vec<AgentId>,
    pub source: Source,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub revision: i64,
    pub feeds: Vec<Approved>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    as_of_ms: i64,
    records: Vec<Record>,
}

pub(super) fn valid_id(id: &str) -> bool {
    id != "approvals"
        && (1..=48).contains(&id.len())
        && id.as_bytes()[0].is_ascii_lowercase()
        && id.split('-').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

pub(super) async fn policy(root: PathBuf) -> Result<Policy> {
    spawn_blocking(move || {
        let bytes = read_file(&root, "approvals.json", POLICY_BYTES)?;
        let policy: Policy = serde_json::from_slice(&bytes)?;
        ensure!(policy.revision > 0 && policy.feeds.len() <= 32);
        let mut ids = HashSet::new();
        for feed in &policy.feeds {
            ensure!(valid_id(&feed.id) && ids.insert(&feed.id));
            ensure!(
                label(&feed.label, 80)
                    && feed
                        .label
                        .chars()
                        .all(|c| c.is_alphanumeric() || " ()&,-.".contains(c))
            );
            ensure!(
                (1..=MAX_PROFILES).contains(&feed.agents.len())
                    && feed.agents.iter().collect::<HashSet<_>>().len() == feed.agents.len()
            );
        }
        Ok(policy)
    })
    .await?
}

fn private(m: &Metadata) -> bool {
    m.uid() == geteuid().as_raw() && m.mode() & 0o7777 == 0o600 && m.nlink() == 1
}

pub(super) fn directory(root: &Path) -> Result<File> {
    ensure!(root.is_absolute() && root.canonicalize()?.as_os_str() == root.as_os_str());
    let dir = File::from(open(
        root,
        OFlags::DIRECTORY | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let m = dir.metadata()?;
    ensure!(m.uid() == geteuid().as_raw() && m.mode() & 0o7777 == 0o700);
    Ok(dir)
}

fn entry(root: &Path, name: &str) -> Result<File> {
    let dir = directory(root)?;
    // A case-insensitive filesystem can otherwise return a different operator entry.
    let mut found = false;
    for (index, entry) in Dir::read_from(&dir)?.enumerate() {
        ensure!(index < 128);
        found |= entry?.file_name().to_bytes() == name.as_bytes();
    }
    ensure!(found);
    Ok(dir)
}

fn read_file(root: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    let dir = entry(root, name)?;
    let file = File::from(openat(
        &dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    ensure!(meta.is_file() && private(&meta) && meta.len() <= limit);
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len());
    Ok(bytes)
}

async fn bridge(root: PathBuf, name: String) -> Result<Vec<u8>> {
    let path = spawn_blocking(move || {
        entry(&root, &name)?;
        let path = root.join(name);
        let meta = path.symlink_metadata()?;
        ensure!(meta.file_type().is_socket() && private(&meta));
        Ok::<_, anyhow::Error>(path)
    })
    .await??;
    receive(UnixStream::connect(path).await?).await
}

// Darwin keeps the peer UID after disconnect. Tokio asks for the PID first,
// which fails if a provider has already sent its whole reply and closed.
#[cfg(target_vendor = "apple")]
fn peer_uid(socket: &UnixStream) -> std::io::Result<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: The stream owns the descriptor and both outputs are valid for this call.
    if unsafe { libc::getpeereid(socket.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(uid)
}

#[cfg(not(target_vendor = "apple"))]
fn peer_uid(socket: &UnixStream) -> std::io::Result<u32> {
    Ok(socket.peer_cred()?.uid())
}

async fn receive(mut socket: UnixStream) -> Result<Vec<u8>> {
    ensure!(peer_uid(&socket)? == geteuid().as_raw());
    socket.shutdown().await?;
    let mut bytes = Vec::new();
    socket.take(DATA_BYTES + 1).read_to_end(&mut bytes).await?;
    ensure!(
        bytes.len() as u64 <= DATA_BYTES && bytes.pop() == Some(b'\n') && !bytes.contains(&b'\n')
    );
    Ok(bytes)
}

pub(super) async fn lookup(
    root: PathBuf,
    source: Source,
    feed: Feed,
    query: String,
) -> Result<Lookup> {
    let bytes = match source {
        Source::File => {
            let name = format!("{}.json", feed.id);
            spawn_blocking(move || read_file(&root, &name, DATA_BYTES)).await??
        }
        Source::Bridge => {
            timeout(
                Duration::from_secs(1),
                bridge(root, format!("{}.sock", feed.id)),
            )
            .await??
        }
    };
    spawn_blocking(move || search(&bytes, feed, &query)).await?
}

fn search(bytes: &[u8], source: Feed, query: &str) -> Result<Lookup> {
    let data: Data = serde_json::from_slice(bytes)?;
    ensure!(
        data.as_of_ms > 0
            && data.as_of_ms <= jiff::Timestamp::now().as_millisecond() + 300_000
            && data.records.len() <= 1024
    );
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut keys = HashSet::new();
    let mut records = Vec::new();
    for row in data.records {
        ensure!(
            label(&row.key, 64)
                && row
                    .key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        );
        ensure!(
            keys.insert(row.key.to_ascii_lowercase())
                && label(&row.title, 120)
                && label(&row.value, 480)
        );
        if row.key.eq_ignore_ascii_case(&query) {
            records.insert(0, row);
        } else if records.len() <= MAX_MATCHES {
            let text = format!("{} {} {}", row.key, row.title, row.value).to_lowercase();
            if terms.iter().all(|term| text.contains(term)) {
                records.push(row);
            }
        }
    }
    let truncated = records.len() > MAX_MATCHES;
    records.truncate(MAX_MATCHES);
    Ok(Lookup {
        source,
        as_of_ms: data.as_of_ms,
        records,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_bridge_can_close_before_core_checks_its_owner() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let path = dir.path().join("feed.sock");
        let listener = tokio::net::UnixListener::bind(&path)?;
        let socket = UnixStream::connect(path).await?;
        let (mut provider, _) = listener.accept().await?;
        provider.write_all(b"{}\n").await?;
        drop(provider);

        assert_eq!(receive(socket).await?, b"{}");
        Ok(())
    }
}

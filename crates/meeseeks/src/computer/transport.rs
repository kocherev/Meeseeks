//! Only the approved systemd socket receives the workspace. A half-close or
//! disconnect tells the worker to cancel, so keep both halves until EOF.
use super::{Dispatch, Reply};
use anyhow::{Context, Result, anyhow, ensure};
use meeseeks_computer::{MAX_FRAME_BYTES, Response, SOCKET};
use rustix::process::{getegid, geteuid, getgid, getuid};
use std::{
    fs::{Metadata, symlink_metadata},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::{Instant, timeout_at},
};

pub(super) async fn run(work: Dispatch) -> Result<Reply> {
    ensure!(
        cfg!(target_os = "linux"),
        "An approved Linux computer is required."
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let result = timeout_at(deadline, async {
        tokio::task::spawn_blocking(endpoint).await??;
        let stream = UnixStream::connect(SOCKET).await?;
        // systemd owns the listener. It passes an accepted socket to the worker.
        let peer = stream.peer_cred()?;
        ensure!(peer.uid() == 0 && peer.pid().is_some_and(|pid| pid > 0));
        exchange(stream, work).await
    })
    .await
    .context("Computer deadline reached.")?;
    ensure!(Instant::now() < deadline, "Computer deadline reached.");
    result.map_err(|_| anyhow!("Computer unavailable or response invalid."))
}

fn owned(m: &Metadata, uid: u32, gid: u32, permissions: u32) -> bool {
    m.uid() == uid && m.gid() == gid && m.mode() & 0o7777 == permissions
}

fn service_socket(m: &Metadata, gid: u32) -> bool {
    m.file_type().is_socket() && m.nlink() == 1 && owned(m, 0, gid, 0o660)
}

fn endpoint() -> Result<()> {
    let uid = geteuid().as_raw();
    let gid = getegid().as_raw();
    ensure!(uid != 0 && gid != 0 && getuid() == geteuid() && getgid() == getegid());
    // The Core unit declares a private StateDirectory for the service account.
    // Check the actual owner and group without trusting environment variables.
    let state = symlink_metadata("/var/lib/meeseeks")?;
    ensure!(state.is_dir() && owned(&state, uid, gid, 0o700));
    let run = symlink_metadata("/run")?;
    ensure!(run.is_dir() && owned(&run, 0, 0, 0o755));
    let dir = symlink_metadata(
        Path::new(SOCKET)
            .parent()
            .context("Missing socket directory.")?,
    )?;
    ensure!(dir.is_dir() && owned(&dir, 0, gid, 0o750));
    ensure!(service_socket(&symlink_metadata(SOCKET)?, gid));
    Ok(())
}

async fn exchange(mut stream: UnixStream, work: Dispatch) -> Result<Reply> {
    stream.write_all(&work.request.encode()?).await?;
    let mut frame = Vec::new();
    stream
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut frame)
        .await?;
    Ok(Reply {
        nonce: work.nonce,
        response: Response::decode(&frame)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        computer::{Prepared, Workspace},
        ledger::Ledger,
        roster::{ProfileSeed, Registry},
    };
    use meeseeks_computer::{Files, Request, VERSION};
    use meeseeks_device::AgentId::{Chad, Sales};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::time::timeout;

    #[test]
    fn reject_user_substitutions_and_inexact_endpoint_permissions() -> Result<()> {
        use std::{
            fs,
            os::unix::{
                fs::{PermissionsExt, symlink},
                net::UnixListener,
            },
        };
        let dir = tempfile::tempdir_in("/tmp")?;
        let path = dir.path().join("worker.sock");
        let _peer = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
        let socket = symlink_metadata(&path)?;
        let uid = socket.uid();
        let gid = socket.gid();
        assert!(owned(&socket, uid, gid, 0o660));
        assert_eq!(service_socket(&socket, gid), uid == 0);
        assert!(!owned(&socket, uid ^ 1, gid, 0o660));
        assert!(!owned(&socket, uid, gid ^ 1, 0o660));
        assert!(!owned(&socket, uid, gid, 0o600));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
        assert!(!service_socket(&symlink_metadata(&path)?, gid));
        let alias = dir.path().join("alternate");
        symlink(&path, &alias)?;
        assert!(!service_socket(&symlink_metadata(alias)?, gid));
        Ok(())
    }

    fn dispatch() -> Dispatch {
        Dispatch {
            nonce: "local".into(),
            request: request(),
        }
    }

    fn request() -> Request {
        Request {
            version: VERSION,
            script: "fixture only".into(),
            files: Files::from([("input".into(), "a\nb".into())]),
        }
    }

    fn response() -> Response {
        Response {
            version: VERSION,
            status: 0,
            stdout: "done".into(),
            stderr: String::new(),
            files: Files::from([("report".into(), "output".into())]),
        }
    }

    async fn receive(work: Dispatch, text: &str) -> Result<Reply> {
        let (client, peer) = UnixStream::pair()?;
        let worker = async {
            let mut peer = BufReader::new(peer);
            let mut frame = Vec::new();
            peer.read_until(b'\n', &mut frame).await?;
            let request = Request::decode(&frame)?;
            assert_eq!(request.script, "same fixture");
            let mut result = response();
            result.files.insert("report".into(), text.into());
            peer.into_inner().write_all(&result.encode()?).await?;
            Ok::<_, anyhow::Error>(())
        };
        let (actual, ()) = tokio::try_join!(exchange(client, work), worker)?;
        Ok(actual)
    }

    #[tokio::test]
    async fn concurrent_agent_replies_cannot_be_swapped() -> Result<()> {
        let db = turso::Builder::new_local(":memory:").build().await?;
        let mut ledger = Ledger::open(db.connect()?).await?;
        Registry::open(db.connect()?, ProfileSeed::Legacy, "Test").await?;
        let mut store = Workspace::open(db.connect()?).await?;
        let mut calls = Vec::new();
        for agent in [Chad, Sales] {
            ledger
                .accept_for(agent, agent.id(), "Compute", None)
                .await?;
            let job = ledger.claim_for(agent).await?.unwrap();
            let Prepared::Dispatch { ticket, work } =
                store.prepare(agent, job.id, 0, "same fixture").await?
            else {
                panic!("Expected a fresh dispatch")
            };
            calls.push((ticket, work));
        }
        let (sales, second) = calls.pop().unwrap();
        let (chad, first) = calls.pop().unwrap();
        let (a, b) = tokio::try_join!(receive(first, "one"), receive(second, "two"))?;
        assert!(store.commit(&chad, &b).await.is_err());
        assert!(store.commit(&sales, &a).await.is_err());
        assert!(store.status(Chad).await?.files.is_empty());
        assert!(store.status(Sales).await?.files.is_empty());
        store.commit(&sales, &b).await?;
        store.commit(&chad, &a).await?;
        assert_eq!(store.read(Chad, "report").await?, "one");
        assert_eq!(store.read(Sales, "report").await?, "two");
        Ok(())
    }

    #[tokio::test]
    async fn send_one_frame_keep_the_write_side_open_and_require_eof() -> Result<()> {
        let (client, peer) = UnixStream::pair()?;
        let worker = async {
            let mut peer = BufReader::new(peer);
            let mut frame = Vec::new();
            peer.read_until(b'\n', &mut frame).await?;
            assert_eq!(Request::decode(&frame)?, request());
            assert!(peer.buffer().is_empty());
            let mut peer = peer.into_inner();
            let err = peer.try_read(&mut [0]).unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
            let reply = response().encode()?;
            peer.write_all(&reply[..10]).await?;
            tokio::task::yield_now().await;
            peer.write_all(&reply[10..]).await?;
            Ok::<_, anyhow::Error>(())
        };
        let (reply, ()) = tokio::try_join!(exchange(client, dispatch()), worker)?;
        assert_eq!(reply.status(), 0);
        assert_eq!(reply.stdout(), "done");
        assert_eq!(reply.stderr(), "");
        assert_eq!(reply.response, response());
        Ok(())
    }

    #[tokio::test]
    async fn never_accept_partial_invalid_excess_or_multiple_replies() -> Result<()> {
        let frame = response().encode()?;
        let invalid = serde_json::to_vec(&Response {
            status: 2,
            ..response()
        })?;
        for bytes in [
            vec![],
            frame[..frame.len() - 1].to_vec(),
            frame.repeat(2),
            b"{}\n".to_vec(),
            vec![b'x'; MAX_FRAME_BYTES + 1],
            [invalid, vec![b'\n']].concat(),
        ] {
            let (client, mut peer) = UnixStream::pair()?;
            let worker = async move {
                let mut input = vec![0; request().encode()?.len()];
                peer.read_exact(&mut input).await?;
                peer.write_all(&bytes).await?;
                Ok::<_, anyhow::Error>(())
            };
            let (result, sent) = tokio::join!(exchange(client, dispatch()), worker);
            sent?;
            assert!(result.is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn cancelling_or_timing_out_drops_the_socket_even_after_a_complete_line() -> Result<()> {
        for cancel in [false, true] {
            let (client, mut peer) = UnixStream::pair()?;
            let mut task = Box::pin(exchange(client, dispatch()));
            let mut frame = vec![0; request().encode()?.len()];
            tokio::select! {
                received = peer.read_exact(&mut frame) => { received?; },
                _ = &mut task => panic!("Accepted a reply before reading the request"),
            }
            peer.write_all(&response().encode()?).await?;
            if cancel {
                drop(task);
            } else {
                assert!(timeout(Duration::from_millis(50), task).await.is_err());
            }
            let read = timeout(Duration::from_secs(1), peer.read(&mut [0])).await?;
            assert!(
                matches!(read, Ok(0))
                    || read.unwrap_err().kind() == std::io::ErrorKind::ConnectionReset
            );
        }
        Ok(())
    }
}

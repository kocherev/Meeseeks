//! The caller owns the connection. Closing it cancels the entire run.
use anyhow::{Result, ensure};
use meeseeks_computer::{MAX_FRAME_BYTES, MAX_OUTPUT_BYTES, Request};
use std::{
    io::{self, Read},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

pub fn receive(source: &mut impl Read) -> Result<Request> {
    let mut frame = vec![];
    let mut chunk = [0; 8192];
    loop {
        let size = chunk.len().min(MAX_FRAME_BYTES + 1 - frame.len());
        let n = source.read(&mut chunk[..size])?;
        ensure!(
            n > 0 && frame.len() + n <= MAX_FRAME_BYTES,
            "Invalid computer frame."
        );
        frame.extend_from_slice(&chunk[..n]);
        if chunk[..n].contains(&b'\n') {
            return Request::decode(&frame);
        }
    }
}

fn watch(fd: &impl AsRawFd) -> libc::pollfd {
    libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }
}

fn poll(fds: &mut [libc::pollfd], wait: Duration) -> Result<()> {
    // Only the first descriptor is a control channel. Once the request is
    // complete, any readable byte, EOF or hangup invalidates the run.
    // SAFETY: the slice describes initialized pollfd entries for this entire call.
    let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait.as_millis() as _) };
    ensure!(
        ready >= 0 && fds[0].revents == 0,
        "Lost computer connection."
    );
    Ok(())
}

pub fn connected(control: &impl AsRawFd) -> Result<()> {
    poll(&mut [watch(control)], Duration::ZERO)
}

fn drain(pipe: &mut impl Read, fd: &mut libc::pollfd, output: &mut Vec<u8>) -> Result<()> {
    if fd.revents == 0 {
        return Ok(());
    }
    ensure!(
        fd.revents & (libc::POLLERR | libc::POLLNVAL) == 0,
        "Output pipe failed."
    );
    let mut chunk = [0; MAX_OUTPUT_BYTES + 1];
    match pipe.read(&mut chunk) {
        Ok(0) => fd.fd = -1,
        Ok(n) => {
            ensure!(
                n + output.len() <= MAX_OUTPUT_BYTES,
                "Too much computer output."
            );
            output.extend_from_slice(&chunk[..n]);
        }
        Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

pub fn capture(
    control: &impl AsRawFd,
    mut stdout: impl Read + AsRawFd,
    mut stderr: impl Read + AsRawFd,
    deadline: Instant,
    mut status: impl FnMut() -> Result<Option<u8>>,
) -> Result<(u8, String, String)> {
    let mut fds = [watch(control), watch(&stdout), watch(&stderr)];
    let (mut out, mut err) = (vec![], vec![]);
    let mut exit = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Computer deadline reached.");
        if exit.is_none() {
            exit = status()?;
        }
        if let Some(code) = exit
            && fds[1].fd < 0
            && fds[2].fd < 0
        {
            connected(control)?;
            return Ok((code, String::from_utf8(out)?, String::from_utf8(err)?));
        }
        poll(&mut fds, remaining.min(Duration::from_millis(25)))?;
        drain(&mut stdout, &mut fds[1], &mut out)?;
        drain(&mut stderr, &mut fds[2], &mut err)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use meeseeks_computer::{Files, VERSION};
    use std::{
        io::{Cursor, Write},
        os::unix::net::UnixStream,
    };

    #[test]
    fn reading_a_request_is_bounded_and_does_not_wait_for_socket_close() -> Result<()> {
        let request = Request {
            version: VERSION,
            script: "test".into(),
            files: Files::new(),
        };
        let mut frame = request.encode()?;
        assert_eq!(receive(&mut Cursor::new(&frame))?, request);
        assert!(receive(&mut Cursor::new(frame.repeat(2))).is_err());
        frame.pop();
        assert!(receive(&mut Cursor::new(frame)).is_err());
        let mut excess = Cursor::new(vec![b' '; 2 * MAX_FRAME_BYTES]);
        assert!(receive(&mut excess).is_err());
        assert!(excess.position() <= MAX_FRAME_BYTES as u64 + 1);
        Ok(())
    }

    fn stream(data: &[u8]) -> Result<UnixStream> {
        let (mut writer, reader) = UnixStream::pair()?;
        writer.write_all(data)?;
        drop(writer);
        Ok(reader)
    }

    #[test]
    fn the_worker_drains_both_pipes_without_ever_mixing_them() -> Result<()> {
        let (_peer, control) = UnixStream::pair()?;
        let exact = "x".repeat(MAX_OUTPUT_BYTES);
        let (status, out, err) = capture(
            &control,
            stream(exact.as_bytes())?,
            stream(b"note")?,
            Instant::now() + Duration::from_secs(1),
            || Ok(Some(3)),
        )?;
        assert_eq!(status, 3);
        assert_eq!(out, exact);
        assert_eq!(err, "note");
        Ok(())
    }

    #[test]
    fn a_timeout_closed_peer_second_request_or_oversized_stream_aborts_the_run() -> Result<()> {
        let (mut peer, control) = UnixStream::pair()?;
        let due = Instant::now() + Duration::from_secs(2);
        let oversized = vec![b'a'; MAX_OUTPUT_BYTES + 1];
        assert!(
            capture(&control, stream(&oversized)?, stream(b"")?, due, || Ok(
                Some(0)
            ))
            .is_err()
        );
        assert!(
            capture(&control, stream(b"")?, stream(&oversized)?, due, || Ok(
                Some(0)
            ))
            .is_err()
        );
        assert!(
            capture(&control, stream(&[0xff])?, stream(b"")?, due, || Ok(Some(
                0
            )))
            .is_err()
        );
        assert!(
            capture(&control, stream(b"")?, stream(b"")?, Instant::now(), || Ok(
                None
            ))
            .is_err()
        );
        peer.write_all(b"extra")?;
        assert!(capture(&control, stream(b"")?, stream(b"")?, due, || Ok(Some(0))).is_err());
        let (peer, control) = UnixStream::pair()?;
        drop(peer);
        assert!(capture(&control, stream(b"")?, stream(b"")?, due, || Ok(None)).is_err());
        Ok(())
    }
}

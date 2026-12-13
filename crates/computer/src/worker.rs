//! One process per connection. systemd owns this process and every descendant.
mod isolation;

use crate::{transport, workspace};
use anyhow::{Context, Result, ensure};
use meeseeks_computer::{Files, Response, VERSION};
use std::{
    fs::File,
    io::{self, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub fn run() -> Result<()> {
    let socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    isolation::verify(&socket)?;
    // read(2) and write(2) work on the accepted connection without allowing
    // socket creation or sendmsg/recvmsg and their descriptor-passing features.
    let mut control = File::from(OwnedFd::from(socket));
    let request = transport::receive(&mut control)?;
    let directory = Path::new("/work");
    workspace::seed(directory, &request.files)?;
    transport::connected(&control)?;
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut child = Command::new("/bin/busybox")
        .args(["sh", "-s"])
        .env_clear()
        .env("PATH", "/bin")
        .env("HOME", directory)
        .env("TMPDIR", directory)
        .env("LC_ALL", "C")
        .env("TZ", "UTC0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // The entire script fits in one empty Linux pipe, even when a child
    // fills an output stream before it finishes reading its input.
    const {
        assert!(meeseeks_computer::MAX_SCRIPT_BYTES <= libc::PIPE_BUF);
    }
    child
        .stdin
        .take()
        .context("Missing input pipe.")?
        .write_all(request.script.as_bytes())?;
    let (status, stdout, stderr) = transport::capture(
        &control,
        child.stdout.take().context("Missing output pipe.")?,
        child.stderr.take().context("Missing error pipe.")?,
        deadline,
        || {
            let Some(exit) = child.try_wait()? else {
                return Ok(None);
            };
            isolation::no_descendants()?;
            Ok(Some(
                exit.code()
                    .context("Workload was interrupted.")?
                    .try_into()?,
            ))
        },
    )?;
    let files = if status == 0 {
        workspace::snapshot(directory)?
    } else {
        Files::new()
    };
    let reply = Response {
        version: VERSION,
        status,
        stdout,
        stderr,
        files,
    }
    .encode()?;
    ensure!(Instant::now() < deadline, "Computer deadline reached.");
    transport::connected(&control)?;
    control.write_all(&reply)?;
    Ok(())
}

//! Opt-in checks for a staged Linux socket. No scripts run in this process.
#[cfg(unix)]
use anyhow::{Context, Result, ensure};
#[cfg(unix)]
use meeseeks_computer::{Files, MAX_FRAME_BYTES, Request, Response, SOCKET, VERSION};
#[cfg(unix)]
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(not(unix))]
fn main() {
    std::process::exit(1)
}

#[cfg(unix)]
fn running(root: &Path, pid: u32, uid: u32) -> Result<Vec<(PathBuf, u32)>> {
    let mut groups = vec![];
    let suffix = format!("-{pid}-{uid}.service");
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("meeseeks-computer@") || !name.ends_with(&suffix) {
            continue;
        }
        match fs::read_to_string(entry.path().join("pids.current")) {
            Ok(text) => {
                let count = text.trim().parse()?;
                if count > 0 {
                    groups.push((entry.path(), count));
                }
            }
            // Instances are collected immediately after the last task exits.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(groups)
}

#[cfg(unix)]
fn limits(dir: &Path) -> Result<()> {
    for (file, expected) in [
        ("memory.max", "67108864"),
        ("memory.swap.max", "0"),
        ("pids.max", "16"),
    ] {
        ensure!(
            fs::read_to_string(dir.join(file))?.trim() == expected,
            "Unexpected {file}"
        );
    }
    let cpu = fs::read_to_string(dir.join("cpu.max"))?;
    let (quota, period) = cpu.trim().split_once(' ').context("Missing CPU quota")?;
    let quota = quota.parse::<u32>()?;
    ensure!(
        quota > 0 && quota.checked_mul(2) == Some(period.parse()?),
        "Unexpected CPU quota"
    );
    Ok(())
}

#[cfg(unix)]
fn wait_for(count: usize) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(3);
    // SAFETY: getuid takes no arguments and has no error return.
    let uid = unsafe { libc::getuid() };
    loop {
        let groups = running(
            Path::new("/sys/fs/cgroup/system.slice"),
            std::process::id(),
            uid,
        )?;
        if groups.len() == count && groups.iter().all(|(_, n)| *n > 1) {
            for (group, _) in groups {
                limits(&group)?;
            }
            return Ok(());
        }
        ensure!(
            Instant::now() < until,
            "Expected {count} active worker groups"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
fn start(script: &str, files: Files) -> Result<UnixStream> {
    let request = Request {
        version: VERSION,
        script: script.into(),
        files,
    };
    let mut socket = UnixStream::connect(SOCKET)?;
    socket.set_read_timeout(Some(Duration::from_secs(15)))?;
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    socket.write_all(&request.encode()?)?;
    Ok(socket)
}

#[cfg(unix)]
fn finish(socket: UnixStream) -> Result<Vec<u8>> {
    let mut frame = vec![];
    socket
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut frame)?;
    Ok(frame)
}

#[cfg(unix)]
fn run(script: &str) -> Result<Response> {
    Response::decode(&finish(start(script, Files::new())?)?)
}

#[cfg(unix)]
fn simultaneous() -> Result<()> {
    let script = r#"set -eu
test "$PWD" = /work
for path in / /worker /bin /bin/busybox; do
  if test -w "$path"; then exit 10; fi
done
for path in /etc /usr /proc /home /root /var /dev /sys /run /tmp; do
  test -d "$path" || exit 11
  if test -r "$path" || test -w "$path" || test -x "$path"; then exit 12; fi
done
busybox cat input > copy
busybox sleep 2
busybox id -u"#;
    let files = |value: &str| Files::from([("input".into(), value.into())]);
    let first = start(script, files("alpha"))?;
    let second = start(script, files("beta"))?;
    wait_for(2)?;
    let check = |socket, text: &str| -> Result<u32> {
        let reply = Response::decode(&finish(socket)?)?;
        let mut expected = files(text);
        expected.insert("copy".into(), text.into());
        ensure!(
            reply.status == 0 && reply.files == expected && reply.stderr.is_empty(),
            "Unexpected concurrent result"
        );
        let uid = reply.stdout.trim().parse()?;
        ensure!((61184..=65519).contains(&uid), "Unexpected worker UID");
        Ok(uid)
    };
    ensure!(
        check(first, "alpha")? != check(second, "beta")?,
        "Shared UID"
    );
    wait_for(0)
}

#[cfg(unix)]
fn main() -> Result<()> {
    ensure!(
        cfg!(target_os = "linux") && std::env::args().skip(1).eq(["--verify-isolated-worker"]),
        "Use --verify-isolated-worker on an approved Linux test host"
    );
    simultaneous().context("Concurrent workspaces and cgroup limits")?;
    println!("Separate users, workspaces, hidden paths and cgroup limits passed.");
    let network = run("busybox nc 127.0.0.1 1")?;
    ensure!(
        network.status != 0 && network.stderr.contains("Operation not permitted"),
        "Expected a denied loopback socket"
    );
    let failed = run("echo changed > draft; printf note >&2; exit 7")?;
    ensure!(
        failed.status == 7 && failed.files.is_empty() && failed.stderr == "note",
        "Failed run exported state or changed its status"
    );
    for invalid in [
        "busybox mkdir unexpected",
        "printf '%04100d' 7",
        "printf '\\000' > binary",
    ] {
        ensure!(
            finish(start(invalid, Files::new())?)?.is_empty(),
            "Invalid export produced a reply"
        );
    }
    println!("Network denial, failed runs, invalid files and output limits passed.");
    wait_for(0)?;
    let sleeper = "printf secret > prior; busybox sleep 20; exit 0";
    let socket = start(sleeper, Files::new())?;
    wait_for(1)?;
    drop(socket);
    wait_for(0).context("Cancellation did not clear the process tree")?;
    let started = Instant::now();
    let timed = finish(start(sleeper, Files::new())?)?;
    ensure!(
        timed.is_empty() && (7..12).contains(&started.elapsed().as_secs()),
        "Deadline not enforced"
    );
    wait_for(0)?;
    let fresh = run("test ! -e prior && test ! -e input && test ! -e copy && printf ready")?;
    ensure!(
        fresh.status == 0 && fresh.files.is_empty() && fresh.stdout == "ready",
        "Worker reuse failed"
    );
    wait_for(0)?;
    println!("Cancellation, deadline, clean cgroups and a fresh subsequent run passed.");
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn check_only_this_clients_running_workloads() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        for (name, count) in [
            ("meeseeks-computer@1-17-1000.service", 3),
            ("meeseeks-computer@2-17-1000.service", 1),
            ("meeseeks-computer@3-17-1000.service", 0),
            ("meeseeks-computer@1-171-1000.service", 2),
            ("meeseeks-computer@1-17-1001.service", 2),
            ("unrelated@1-17-1000.service", 2),
        ] {
            let dir = home.path().join(name);
            fs::create_dir(&dir)?;
            fs::write(dir.join("pids.current"), count.to_string())?;
        }
        let active = running(home.path(), 17, 1000)?;
        assert_eq!(active.len(), 2);
        assert_eq!(active.iter().filter(|(_, n)| *n > 1).count(), 1);
        Ok(())
    }

    #[test]
    fn missing_or_relaxed_limits_do_not_pass() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path();
        assert!(limits(dir).is_err());
        fs::write(dir.join("memory.max"), "67108864\n")?;
        fs::write(dir.join("memory.swap.max"), "0\n")?;
        fs::write(dir.join("pids.max"), "16\n")?;
        fs::write(dir.join("cpu.max"), "50000 100000\n")?;
        limits(dir)?;
        for (file, bad) in [
            ("memory.max", "67108865"),
            ("memory.swap.max", "max"),
            ("pids.max", "17"),
            ("cpu.max", "50001 100000"),
            ("cpu.max", "max 100000"),
        ] {
            let path = dir.join(file);
            let saved = fs::read(&path)?;
            fs::write(&path, bad)?;
            assert!(limits(dir).is_err());
            fs::write(path, saved)?;
        }
        Ok(())
    }
}

//! A unit can start with missing kernel features. Verify the effective restrictions
//! before reading anything from the client or creating a workload.
use anyhow::{Context, Result, ensure};
use meeseeks_computer::SOCKET;
use std::{
    env, fs, io, mem,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::Path,
};

pub(super) fn verify(socket: &UnixStream) -> Result<()> {
    identity(socket)?;
    restrictions()?;
    root()?;
    // SAFETY: these calls use scalar arguments. The worker has a single thread.
    // The child receives only its three pipes, even if more FDs were passed in.
    unsafe {
        ensure!(
            libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC
            ) == 0,
            "Cannot isolate inherited descriptors."
        );
        ensure!(
            libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1usize, 0usize, 0usize, 0usize) == 0,
            "Cannot supervise the process tree."
        );
    }
    Ok(())
}

fn identity(socket: &UnixStream) -> Result<()> {
    ensure!(
        socket.local_addr()?.as_pathname() == Some(Path::new(SOCKET)),
        "Unexpected worker socket."
    );
    let mut peer = libc::ucred {
        uid: 0,
        gid: 0,
        pid: 0,
    };
    let mut len = mem::size_of_val(&peer) as libc::socklen_t;
    let mut group = 0;
    // SAFETY: SO_PEERCRED fills exactly one Linux ucred. getgroups can write
    // at most one GID and fails if supplementary groups would not fit.
    unsafe {
        ensure!(
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut peer).cast(),
                &mut len
            ) == 0
                && len as usize == mem::size_of_val(&peer),
            "Missing connection identity."
        );
        let uid = libc::getuid();
        let groups = libc::getgroups(1, &mut group);
        ensure!(
            (61184..=65519).contains(&uid)
                && uid == libc::geteuid()
                && uid == libc::getgid()
                && uid == libc::getegid()
                && (groups == 0 || (groups == 1 && group == uid))
                && peer.uid != uid
                && peer.uid != 0
                && peer.pid > 0,
            "Expected an isolated dynamic user."
        );
    }
    // systemd 255 names each accepted local connection N-PID-UID. Bare
    // DynamicUser uses the template prefix and would share a UID between runs.
    let user = env::var("USER")?;
    let index = user
        .strip_prefix("mc")
        .and_then(|s| s.strip_suffix(&format!("-{}-{}", peer.pid, peer.uid)))
        .context("Wrong service instance.")?;
    ensure!(
        !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()),
        "Invalid service instance."
    );
    Ok(())
}

fn restrictions() -> Result<()> {
    // SAFETY: prctl takes machine words. The probes supply deliberately
    // invalid arguments so that even a missing filter cannot open a channel.
    unsafe {
        ensure!(
            libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0usize, 0usize, 0usize, 0usize) == 1
                && libc::prctl(libc::PR_GET_SECCOMP, 0usize, 0usize, 0usize, 0usize) == 2,
            "Worker restrictions are missing."
        );
        for cap in 0usize..=40 {
            ensure!(
                libc::prctl(libc::PR_CAPBSET_READ, cap, 0usize, 0usize, 0usize) == 0,
                "Unexpected capability."
            );
        }
        for call in [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_connect,
            libc::SYS_io_uring_setup,
            libc::SYS_io_uring_register,
            libc::SYS_io_uring_enter,
        ] {
            let code = libc::syscall(call, -1isize, 0usize, 0usize, 0usize, 0usize, 0usize);
            ensure!(
                code == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM),
                "Network or asynchronous I/O is not blocked."
            );
        }
    }
    for (limit, maximum) in [
        (libc::RLIMIT_AS, 96 * 1024 * 1024),
        (libc::RLIMIT_CPU, 3),
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_FSIZE, 64 * 1024),
        (libc::RLIMIT_NOFILE, 32),
        (libc::RLIMIT_NPROC, 16),
    ] {
        let mut bounds = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: bounds is a writable rlimit of the native ABI.
        ensure!(
            unsafe { libc::getrlimit(limit, &mut bounds) } == 0 && bounds.rlim_max <= maximum,
            "Missing hard resource limit."
        );
    }
    Ok(())
}

fn root() -> Result<()> {
    let mut root = mem::MaybeUninit::<libc::statvfs>::uninit();
    let mut work = mem::MaybeUninit::<libc::statvfs>::uninit();
    let mut mount = mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the C strings are NUL terminated and each result is read only on success.
    let (root, work, mount) = unsafe {
        ensure!(
            libc::statvfs(c"/".as_ptr(), root.as_mut_ptr()) == 0
                && libc::statvfs(c"/work".as_ptr(), work.as_mut_ptr()) == 0
                && libc::statfs(c"/work".as_ptr(), mount.as_mut_ptr()) == 0,
            "Missing workspace."
        );
        (root.assume_init(), work.assume_init(), mount.assume_init())
    };
    let flags = libc::ST_NODEV | libc::ST_NOEXEC | libc::ST_NOSUID;
    let base = fs::symlink_metadata("/")?;
    let directory = fs::symlink_metadata("/work")?;
    ensure!(
        root.f_flag & libc::ST_RDONLY != 0
            && work.f_flag & (flags | libc::ST_RDONLY) == flags
            && directory.is_dir()
            && directory.uid() == 0
            && directory.dev() != base.dev()
            && directory.mode() & 0o7777 == 0o1777
            && i128::from(mount.f_type) == i128::from(libc::TMPFS_MAGIC)
            && (1..=128).contains(&work.f_files)
            && (1..=1024 * 1024).contains(&work.f_blocks.saturating_mul(work.f_frsize))
            && env::current_dir()? == Path::new("/work")
            && fs::read_dir("/work")?.next().is_none(),
        "Expected a fresh, bounded memory workspace and a read-only root."
    );
    const HIDDEN: [&str; 10] = [
        "dev", "etc", "home", "proc", "root", "run", "sys", "tmp", "usr", "var",
    ];
    let mut hidden = 0;
    for entry in fs::read_dir("/")? {
        let entry = entry?;
        match entry.file_name().to_str() {
            Some("worker" | "bin" | "work") => {}
            Some(name) if HIDDEN.contains(&name) => {
                let meta = entry.metadata()?;
                ensure!(
                    meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o7777 == 0,
                    "Unexpected accessible directory."
                );
                hidden += 1;
            }
            _ => anyhow::bail!("Unexpected root entry."),
        }
    }
    ensure!(hidden == HIDDEN.len(), "Missing protected directory.");
    for path in ["/worker", "/bin", "/bin/busybox"] {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.uid() == 0
                && meta.dev() == base.dev()
                && meta.mode() & 0o7777 == 0o555
                && if path == "/bin" {
                    meta.is_dir()
                } else {
                    meta.is_file() && meta.nlink() == 1
                },
            "Unexpected executable root."
        );
    }
    ensure!(
        base.uid() == 0 && base.mode() & 0o7777 == 0o555 && fs::read_dir("/bin")?.count() == 1,
        "Expected a minimal executable root."
    );
    Ok(())
}

pub(super) fn no_descendants() -> Result<()> {
    // Orphaned children are reparented here. No writer may survive into export.
    // SAFETY: no status pointer is needed. A live or unreaped child aborts the run.
    let remaining = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
    ensure!(
        remaining == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD),
        "A background process outlived the shell."
    );
    Ok(())
}

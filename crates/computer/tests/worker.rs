use anyhow::Result;
use meeseeks_computer::{Files, Request, VERSION};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn each_accepted_connection_requires_a_separate_confined_service() {
    let socket = include_str!("../../../ops/computer/meeseeks-computer.socket");
    let unit = include_str!("../../../ops/computer/meeseeks-computer@.service");
    for line in [
        "Accept=yes",
        "SocketGroup=meeseeks",
        "SocketMode=0660",
        "MaxConnections=4",
    ] {
        assert!(socket.lines().any(|s| s == line), "{line}");
    }
    assert!(
        socket
            .lines()
            .any(|s| s == format!("ListenStream={}", meeseeks_computer::SOCKET))
    );
    for line in [
        "User=mc%i",
        "ConditionControlGroupController=v2",
        "ConditionControlGroupController=cpu memory pids",
        "Slice=system.slice",
        "DynamicUser=yes",
        "NoNewPrivileges=yes",
        "CapabilityBoundingSet=",
        "RootDirectory=/opt/meeseeks/computer",
        "ExecStart=/worker",
        "WorkingDirectory=/work",
        "MountAPIVFS=no",
        "ProtectSystem=strict",
        "PrivateMounts=yes",
        "PrivateIPC=yes",
        "DevicePolicy=strict",
        "DeviceAllow=/dev/null rw",
        "PrivateNetwork=yes",
        "IPAddressDeny=any",
        "RestrictNamespaces=yes",
        "StandardInput=socket",
        "StandardOutput=null",
        "StandardError=null",
        "SystemCallArchitectures=native",
        "SystemCallErrorNumber=EPERM",
        "KillMode=control-group",
        "KillSignal=SIGKILL",
        "RuntimeMaxSec=12s",
        "MemoryMax=64M",
        "MemorySwapMax=0",
        "TasksMax=16",
        "CPUQuota=50%",
        "LimitAS=96M",
        "LimitCORE=0",
        "LimitNPROC=16",
        "LimitCPU=3",
        "LimitFSIZE=64K",
        "LimitNOFILE=32",
        "TemporaryFileSystem=/work:rw,nosuid,nodev,noexec,mode=1777,size=1M,nr_inodes=128",
        "TemporaryFileSystem=/run:ro,nosuid,nodev,noexec,mode=0000,size=64K,nr_inodes=64",
    ] {
        assert!(unit.lines().any(|s| s == line), "{line}");
    }
    // Blocking /run itself prevents systemd from setting up its incoming mount.
    let hidden: Vec<_> = unit
        .lines()
        .filter_map(|s| s.strip_prefix("InaccessiblePaths="))
        .collect();
    assert_eq!(
        hidden,
        ["+/tmp +/var +/etc +/usr +/proc +/sys +/dev +/home +/root"]
    );
    assert!(!unit.lines().any(|s| s.starts_with("Bind")
        || s.starts_with("EnvironmentFile=")
        || s.starts_with("ExecStartPre=")));
    let calls: Vec<_> = unit
        .lines()
        .filter_map(|s| s.strip_prefix("SystemCallFilter="))
        .flat_map(str::split_whitespace)
        .collect();
    assert!(calls.contains(&"execve") && calls.contains(&"poll"));
    for call in [
        "socket",
        "socketpair",
        "connect",
        "sendto",
        "bind",
        "accept",
        "io_uring_setup",
        "io_uring_enter",
        "io_uring_register",
        "mount",
        "unshare",
        "setns",
        "ptrace",
        "bpf",
        "memfd_create",
        "kill",
        "setsid",
        "pidfd_getfd",
        "process_vm_writev",
    ] {
        assert!(!calls.contains(&call), "{call}");
    }
    assert!(!calls.iter().any(|s| s.starts_with(['~', '@'])));
}

#[test]
fn the_worker_refuses_a_normal_terminal_or_pipe() -> Result<()> {
    let request = Request {
        version: VERSION,
        script: "echo forbidden".into(),
        files: Files::new(),
    };
    let mut worker = Command::new(env!("CARGO_BIN_EXE_meeseeks-computer"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _ = worker.stdin.take().unwrap().write_all(&request.encode()?);
    let result = worker.wait_with_output()?;
    assert!(!result.status.success());
    assert!(result.stdout.is_empty() && result.stderr.is_empty());
    Ok(())
}

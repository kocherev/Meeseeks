# Single-use agent computers

Each approved run gets one Linux service, one temporary user and a fresh
filesystem. Core owns access decisions, receipts and each agent's saved files.
The worker receives only a script and copies of that agent's text files. There
is no profile path, credential, model call, network endpoint or agent selector
in the request. This is a limited BusyBox environment with a shared host kernel.
Keep the feature off on hosts that have not passed the checks below.

## Contract

Use [the Rust protocol](../crates/computer/src/lib.rs). Connect once to
`/run/meeseeks-computer/worker.sock`, send one LF-terminated JSON frame and
keep the write side open. A disconnect, an extra byte or a half-close cancels
work. Read to EOF with a 256 KiB frame cap and a 15 second overall deadline.
Validate the entire response before using any output.

```json
{"version":1,"script":"busybox cat input > copy","files":{"input":"sample"}}
{"version":1,"status":0,"stdout":"","stderr":"","files":{"copy":"sample","input":"sample"}}
```

All text must be UTF-8 without NUL bytes. The script and each output stream
are limited to 4 KiB each. A workspace holds up to 16 regular files, 8 KiB
per file and 32 KiB total. Names start with an ASCII letter or digit and
allow letters, digits, dots, underscores and hyphens, up to 64 bytes.
There are no subdirectories. The shell runs as `/bin/busybox sh -s`. Use
shell builtins or call applets explicitly, for example `busybox sort input`.

Only status zero returns a complete replacement workspace. Recheck the
grant, device, agent and workspace revision before committing it atomically.
A nonzero status can return diagnostics with an empty file map. A missing
service, invalid result, signal, timeout or lost connection leaves the prior
workspace intact. Cancel by closing the stream on revocation or stop. If Core
restarts during a run, hold the uncertain receipt and never resubmit it
automatically. There is no host execution fallback.

## Host preparation

Installation, access changes, service starts, live checks and rollback require
approval for the chosen host. The following is a staging checklist.

1. Target Ubuntu 24.04 x86-64, systemd 255 and Linux 6.8 with seccomp,
   namespaces and [cgroup v2 CPU, memory and PID controllers](https://github.com/systemd/systemd/blob/v255/man/systemd.unit.xml#L1615-L1630).
   Reserve dynamic UIDs 61184 through 65519 and exclude static accounts
   matching `mc<counter>-<pid>-<uid>`. Only the trusted service account
   should have access via the `meeseeks` group.
2. Build the worker and separate verifier with
   `cargo build --release --locked -p meeseeks-computer --target x86_64-unknown-linux-musl --bin meeseeks-computer --example verify`.
   Use the host's verified `/usr/bin/busybox`. The pilot package pin is
   `busybox-static=1:1.36.1-6ubuntu3.1`. Check `dpkg-query -W busybox-static`,
   `dpkg --verify busybox-static` and `readelf -lW` on both executables.
   Reject interpreters and nonstatic builds. Record SHA-256 digests for the
   reviewed binaries and unit files outside the worker root. Match them again
   after staging. The verifier stays outside that root.
3. Prepare a clean root at `/opt/meeseeks/computer` owned by root. Give
   the root, `bin`, `worker` and `bin/busybox` mode 0555. Copy each binary
   as a regular file with one link on the same filesystem. Create empty,
   root-owned 0555 directories `work`, `dev`, `home`, `proc`, `root`, `run`,
   `sys`, `tmp` and `var`. Keep all other files, links, mounts and secrets
   out. No ancestor may be writable by the service or dynamic users.
4. Stage [the tmpfiles rule and both units](../ops/computer) as root-owned
   0644 files in `/etc/tmpfiles.d` and `/etc/systemd/system` respectively.
   Check both units with `systemd-analyze verify`. Resolve warnings before
   enabling the feature. Create just the declared runtime directory with
   `systemd-tmpfiles --create /etc/tmpfiles.d/meeseeks-computer.conf`.
   Reload the manager and enable and start only `meeseeks-computer.socket`.
   Verify the directory is root:meeseeks 0750 and the socket root:meeseeks
   0660. Never start the service template directly.

## Verify and recover

Run `make check` for offline protocol, filesystem, cancellation and unit
policy checks. These checks do not exercise Linux isolation.

On the approved staging host run `verify --verify-isolated-worker` as
`meeseeks` outside Core with no production jobs. The verifier uses only
synthetic files and the private socket. It requires two overlapping services
with different numeric UIDs, separate files of the same name, inaccessible
host paths and a read-only executable root. It reads the active groups under
`/sys/fs/cgroup/system.slice` and checks 16 tasks, 50% of one CPU, 64 MiB
memory and zero swap. It requires the loopback socket attempt to fail with
EPERM, rejects invalid exports and excessive output, closes a running
connection, tests the eight second deadline and checks that no tasks remain.
A final fresh run must see no prior files. A failing check blocks activation.

Confirm the socket admits at most four services. The outer service limit is
12 seconds per instance. In a separate synthetic Core test, revoke a grant or
stop a job while it runs, interrupt Core and repeat a receipt. Check saved data
after each case, including a disconnected worker. No failed or uncertain run
may replace the workspace or cause a second invocation.

For rollback, disable new grants, close active streams and stop the socket.
Stop any remaining instances and check their cgroups are empty before
switching the root and units together to a known good version. Repeat the
digest and staging checks before reopening access. Saved files remain in Core.

## Why systemd

The host already has socket activation, cgroup supervision and tested
[dynamic users](https://github.com/systemd/systemd/blob/v255/src/test/test-execute.c#L811-L840)
and [cgroup cleanup](https://github.com/systemd/systemd/blob/v255/src/test/test-cgroup.c#L100-L111).
The [connection identifier](https://github.com/systemd/systemd/blob/v255/src/core/socket.c#L797-L804)
gives each active service a distinct `User=mc%i`. The [default dynamic name](https://github.com/systemd/systemd/blob/v255/src/core/unit.c#L3940-L4028)
can [share a UID between instances](https://github.com/systemd/systemd/issues/38246).
UIDs can be recycled after exit. No file is retained under them.

[Network namespace setup can degrade](https://github.com/systemd/systemd/blob/v255/src/core/exec-invoke.c#L4219-L4235).
The worker independently verifies hard limits, mount flags, identity, empty
capability bounds and kernel denials for new sockets and io_uring before
reading a script. The untrusted child gets only three pipes. A surviving
descendant prevents export. [The manager terminates the group](https://github.com/systemd/systemd/blob/v255/src/core/unit.c#L4493-L4505)
on worker exit. Runtime checks complement the host cgroup checks above.

[Bubblewrap](https://github.com/containers/bubblewrap/blob/main/bubblewrap.c)
has [sandbox](https://github.com/containers/bubblewrap/blob/main/tests/test-sandbox.py)
and [seccomp tests](https://github.com/containers/bubblewrap/blob/main/tests/test-seccomp.py).
It adds a separate dependency and [Ubuntu namespace policy constraints](https://github.com/containers/bubblewrap/issues/632)
while still needing resource supervision. No source was copied from either
project. The referenced systemd code uses [LGPL-2.1-or-later](https://github.com/systemd/systemd/blob/v255/LICENSE.LGPL2.1)
and bubblewrap uses LGPL-2.0-or-later. [BusyBox is GPL-2.0-only](https://github.com/mirror/busybox/blob/1_36_stable/LICENSE)
and runs as a separate executable from the host package. The Rust build
does not bundle it.

# Single-use agent computers

Each approved run gets one Linux service, one temporary user and a fresh
filesystem. Core owns access decisions, receipts and each agent's saved files.
The worker receives only a script and copies of that agent's text files. There
is no profile path, credential, model call, network endpoint or agent selector
in the request. This is a limited BusyBox environment with a shared host kernel.
Keep the feature off on hosts that have not passed the checks below.

## Use in chat

Ask Sales, “Use your computer to add the three amounts 120, 30 and 14. Save the total as total.txt.” Ask Chad what files are in its own workspace. Chad should have no access to Sales’ file. Under a different name, the same agent retains its files. Archiving an agent hides its workspace until the owner restores the same agent ID.

One new ordinary owner message with a current version 5 grant can request up to eight computer tool calls and one run. Attachments, forwarded file imports, reminders, scheduled work, older queued messages and specialist review turns cannot start a job. The computer has no connection to host files, business feeds, account login or the Internet. The model supplies a script and may incorporate text from the conversation. Keep secrets out of messages and files. Saved files are independent of memory and chat history. Forgetting a note does not delete any copies the owner saved in files or backups.

The tool uses `status` to inspect this agent’s workspace revision, file list and any receipt for this turn. `read` takes one name. `run` takes `expected_revision` from status and a script. Multiple calls with the same script and revision in this turn return the same receipt. A repeat never starts a second process or returns old output streams. A different script needs another owner message. The model sees only its current run’s receipt.

Inspect the signed-in owner’s saved files and earlier receipts with the [device protocol](connectivity.md#skills-connections-and-computer-access) or the terminal. These reads do not start a model turn or worker.

```sh
meeseeks computer status sales
meeseeks computer read sales total.txt
meeseeks computer audit sales 10
```

| Result | What to do |
| --- | --- |
| `available: false` | The installation check failed or the optional service is absent. Inspect saved files or contact the host administrator. |
| `running` | Wait or stop the original chat job. |
| `committed` | Read the saved file at the new revision. |
| `failed` | Inspect the nonzero exit status. The previous files remain. |
| `cancelled` | The run lost access, the caller disconnected or the owner stopped it. Files did not change. |
| `uncertain` | Check the prior files and this receipt. Core cannot confirm the outcome and will not run the script again automatically. |

If a single chat both changes a routine and starts a computer run, the two receipts are independent. After interruption, check the routine confirmation and the computer outcome before retrying. The chat needs attention even if the routine was saved.

A positive availability check confirms the socket configuration. A busy or unhealthy worker can still fail. The socket’s owner, group, mode and identity are checked before sending files. Core checks the active job, account, device, roster and permissions again before saving the result. A reboot or replacement socket requires a fresh grant.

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
2. Build the worker and both staging verifiers.

   ```sh
   cargo build --release --locked -p meeseeks-computer --target x86_64-unknown-linux-musl --bin meeseeks-computer --example verify
   cargo build --release --locked -p meeseeks --target x86_64-unknown-linux-musl --example verify_workspace
   ```

   Use the host's verified `/usr/bin/busybox`. The pilot package pin is
   `busybox-static=1:1.36.1-6ubuntu3.1`. Check `dpkg-query -W busybox-static`
   and `dpkg --verify busybox-static`. Resolve any missing package files,
   including examples omitted by minimal images. Run `readelf -lWd` on
   BusyBox, the worker and both verifiers. Reject any `INTERP` segment or
   `NEEDED` entry. Record SHA-256 digests for the binaries, units and
   tmpfiles rule outside the worker root. Check them again after staging.
   Keep both verifiers outside that root.
3. Prepare a clean root at `/opt/meeseeks/computer` owned by root. Give
   the root, `bin`, `worker` and `bin/busybox` mode 0555. Copy each binary
   as a root-owned regular file with one link on the same filesystem. Create empty,
   root-owned 0555 directories `work`, `dev`, `etc`, `home`, `proc`, `root`,
   `run`, `sys`, `tmp`, `usr` and `var`. Keep all other files, links, mounts
   and secrets out. No ancestor may be writable by the service or dynamic users.
4. Stage [the tmpfiles rule and both units](../ops/computer) as root-owned
   0644 files in `/etc/tmpfiles.d` and `/etc/systemd/system` respectively.
   Run the [unit check](#check-the-staged-units) and resolve any warnings.
5. Create just the declared runtime directory with
   `systemd-tmpfiles --create /etc/tmpfiles.d/meeseeks-computer.conf`.
   Run `systemctl daemon-reload` and `systemctl enable --now meeseeks-computer.socket`.
   Verify the directory is root:meeseeks 0750 and the socket root:meeseeks
   0660. Never start the service template directly.

## Check the staged units

On systemd 255 a direct `systemd-analyze verify` looks for `/worker` in
the manager's root even when the unit sets `RootDirectory=`. Use a
[temporary verification root](https://www.freedesktop.org/software/systemd/man/255/systemd-analyze.html#--root=)
with the staged files and system units. Run as root on the approved staging
host. The check creates no worker mount and starts no service.

```sh
(
    set -eu
    check=$(mktemp -d /run/meeseeks-check.XXXXXX)
    trap 'rm -rf -- "$check"' EXIT
    mkdir -p "$check/etc/systemd/system" "$check/usr/lib/systemd"
    cp -a /usr/lib/systemd/system "$check/usr/lib/systemd/"
    cp -L /etc/os-release "$check/etc/"
    cp /etc/systemd/system/meeseeks-computer.socket \
       /etc/systemd/system/meeseeks-computer@.service "$check/etc/systemd/system/"
    cp /opt/meeseeks/computer/worker "$check/worker"
    systemd-analyze --root="$check" verify meeseeks-computer.socket meeseeks-computer@.service
)
```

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
A final fresh run must see no prior files. Repeat after a clean boot and
recheck the staged digests and directory modes. A failing check blocks activation.

Run [the workspace verifier](../crates/meeseeks/examples/verify_workspace.rs)
with `verify_workspace --verify-isolated-workspace` under the staging Core
account with primary group `meeseeks`. Use a disposable guest with the same
service restrictions as [Core](../ops/meeseeks.service). The client checks
that `/run` is root:root 0755 and `/var/lib/meeseeks` is owned by the account
and its primary group with mode 0700. It uses a new temporary database in
`/tmp`. It needs no account login, device or model.

Expect seven accepted connections. Chad and Sales save different contents
under the same name. A nonzero exit, a cancelled receipt, an invalid export
and a lost commit must preserve the last good files. After reopening, the
lost run must stay uncertain. Replaying its receipt must issue no new work.
A new run copies and removes Chad's file. Reopen again to check both agents'
files and audit counts.

With four synthetic runs active, check that the socket drops a fifth
connection and all four runs still finish. The outer service limit is
12 seconds per instance. In a separate synthetic Core test, revoke a grant or
stop a job while it runs, interrupt Core and repeat a receipt. Check saved data
after each case, including a disconnected worker. No failed or uncertain run
may replace the workspace or cause a second invocation.

For a full Core check, build the `restart` fixture with `cargo test --locked --release -p meeseeks --test restart --no-run --target x86_64-unknown-linux-musl`. In a fresh disposable guest stage it beside the matching Core executable as `restart` and `meeseeks`. Keep both outside the worker root. With no real credentials and the socket off, run `restart --verify-no-computer` as the Core user. It must complete with no worker connections and no reservations. Start the tested socket in that guest and run `restart --verify-computer`. The [test fixture](../crates/meeseeks/tests/support/computer.rs) uses a synthetic Codex process, a paired client and Core’s real local tool connection. Expect ten accepted connections. Confirm both loss of the main role and early turn completion cancel pending runs. Check for zero open connections, no remaining workers and unchanged binary digests. Run this check only in a test guest.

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

systemd [prepares `/etc` and `/usr`](https://github.com/systemd/systemd/blob/v255/src/shared/base-filesystem.c#L31-L45)
even in a minimal root. The service hides both. It also needs
[`/run/systemd/incoming`](https://github.com/systemd/systemd/blob/v255/src/core/exec-invoke.c#L3085-L3092)
for a [final mount operation](https://github.com/systemd/systemd/blob/v255/src/core/namespace.c#L2592-L2595).
Putting `/run` in `InaccessiblePaths=` breaks startup with `226/NAMESPACE`.
Each invocation gets a private read-only `/run` with mode 0000. Before
reading a request the worker requires all ten hidden directories to be
root-owned with mode 0000. The only writable directory is `/work`.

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

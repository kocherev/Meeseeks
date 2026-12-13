# Private Ubuntu pilot

One dedicated Linux host runs one profile. Only the paired device API listens on TCP. The owner socket, Codex process, login and database stay local. Use synthetic data until you have recovered the installation on a fresh host and checked the physical clients.

## Rehearse first

Use stable Rust, Bash, SQLite 3, OpenSSL, curl with TLS 1.3 and public key pinning, jq, sha256sum and [Restic](https://restic.readthedocs.io/en/stable/020_installation.html). The drill was developed with Restic 0.20.0. Cache Cargo dependencies first. On macOS, select an OpenSSL build of curl in PATH if the system curl lacks pinning.

```bash
make check
ops/drill
```

The [drill](../ops/drill) runs the actual server on loopback with the existing Rust test double for Codex. It tests a busy profile, wrong host, wrong backup key, private file permissions, two release paths, a damaged release and rollback. It restores an encrypted local backup into a clean directory. A new client must retrieve the same result and event sequence. Old devices and unused invitations must fail. A duplicate submission must keep its original ID. New turns must resume both saved synthetic threads. Both workspaces must match the originals. The [archived pilot report](qualification.md) must match byte for byte. Retrying its receipt must start no new model turns.

This covers local recovery. Check systemd, outbound network access, off-host storage, real account recovery, notifications and phone connectivity separately.

## Build a release

On a trusted Linux builder matching the host architecture and Ubuntu version, pin the source revision and the [official Codex release](https://github.com/openai/codex/releases). Verify both `codex` and `codex-code-mode-host` from the same version and target. Set `CODEX_BIN` and `CODE_MODE_HOST_BIN` to the verified executables. Codex needs the host beside it to run tool calls in code mode. Record the chosen versions and the manifest hash outside the bundle. After activation, compare the running service’s `meeseeks status` fields `version` and `profile_format` with the release and its `PROFILE_FORMAT` file. Check the running executable against the release path as well.

```bash
set -eu
make check
cargo build --locked --release -p meeseeks
ops/bundle target/release/meeseeks "$CODEX_BIN" "$CODE_MODE_HOST_BIN" "$OUT"
sha256sum "$OUT/SHA256SUMS"
```

Transfer the bundle privately. Install it under a new, root-owned release directory. Verify the manifest hash against the trusted record **before** running any supplied executable. The manifest alone cannot authenticate its source.

## Configure an approved host

Use a fresh Ubuntu LTS Droplet. Apply a [DigitalOcean firewall](https://docs.digitalocean.com/products/networking/firewalls/how-to/configure-rules/) before exposing it. Limit SSH to the administrator's source. Initially keep TCP 8443 closed externally. Allow essential outbound DNS, time sync, HTTPS and the backup destination. Keep administrative access available while testing.

Choose the final host name before first start. Set a [DNS-only A record](https://developers.cloudflare.com/dns/proxy-status/) for the IPv4 listener. HTTPS terminates in Meeseeks. A proxy that substitutes its own certificate breaks the device pin. The profile stores its identity with the chosen name.

Run the following as an administrator on the verified new host. Use a fresh release ID such as the short source revision. The service needs curl, jq, OpenSSL, Bash and a working CA store. Install Restic for maintenance. Never put a private key in a release directory.

```bash
set -eu
umask 077
base=/opt/meeseeks
state=/var/lib/meeseeks
profile=$state/profile
release=$base/releases/${RELEASE:?Set the release ID}
useradd --system --user-group --home-dir "$state" --shell /usr/sbin/nologin meeseeks
install -d -m 0755 "$base" "$base/releases" /etc/meeseeks
install -d -m 0700 -o meeseeks -g meeseeks "$state" "$profile" "$profile/runtime"
sudo -u meeseeks touch "$profile/core.lock"
mkdir -m 0755 "$release"
install -m 0755 "$OUT"/{meeseeks,codex,codex-code-mode-host,health,maint} "$release/"
install -m 0644 "$OUT"/{meeseeks.service,PROFILE_FORMAT,SHA256SUMS} "$release/"
(cd "$release" && sha256sum --check SHA256SUMS)
"$release/maint" activate "$profile" "$base" "$RELEASE"
ln -s "$base/current/meeseeks.service" /etc/systemd/system/meeseeks.service
printf 'MEESEEKS_HOST=%s\n' "${HOST_NAME:?Set the final host name}" >/etc/meeseeks/pilot.env
chmod 0600 /etc/meeseeks/pilot.env
systemd-analyze verify /etc/systemd/system/meeseeks.service
systemctl daemon-reload
```

Use Bash for brace expansion. For push, add only the absolute `MEESEEKS_APNS_CONFIG` path to the environment file. Keep the config and key outside the profile, owned by the service account with mode 0600. See [notifications](notifications.md).

With the service stopped, complete [device sign-in](https://learn.chatgpt.com/docs/auth) in a private session. Use the same account when restoring. Keep sign-in prompts and codes out of logs and chat.

```bash
cd "$state"
pilot=(sudo -u meeseeks env -i HOME="$state" MEESEEKS_HOME="$profile" PATH="$base/current:/usr/bin:/bin")
# Initialize a new profile once. Never run this step on a restore.
test ! -e "$profile/core.db"
"${pilot[@]}" meeseeks </dev/null
"${pilot[@]}" CODEX_HOME="$profile/runtime" CODEX_SQLITE_HOME="$profile/runtime" codex login --device-auth
# Keep the boot link on the current release after a switch or rollback.
ln -s ../meeseeks.service /etc/systemd/system/multi-user.target.wants/meeseeks.service
systemctl daemon-reload
systemctl start meeseeks.service
"${pilot[@]}" MEESEEKS_HOST="$HOST_NAME" health
"${pilot[@]}" meeseeks status
```

The [unit](../ops/meeseeks.service) uses a dedicated account, private [state directory](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html), read-only system paths and bounded [failure restarts](https://www.freedesktop.org/software/systemd/man/latest/systemd.service.html). The [health probe](../ops/health) checks the owner API and a TLS 1.3 request using the profile's certificate and [public key pin](https://curl.se/docs/manpage.html#--pinnedpubkey). It expects HTTP 401 without a credential. It does not call the model.

Allow inbound TCP 8443 from the intended clients after local checks pass. Issue a separate invitation per device in a mode-0700 directory outside the release. Transfer the file privately within five minutes. Never put its contents in a ticket. Check a synthetic reply on Wi-Fi and cellular, revoke one test device and verify denial on its next request. Follow the [device test plan](connectivity.md).

For monitoring, check `systemctl show meeseeks -p ActiveState -p NRestarts -p MemoryCurrent -p CPUUsageNSec`, available disk space and the health probe. Investigate a failed probe, repeated restarts or stale backup. Keep journal output private. Configure an independent alert channel before unattended use.

## Back up during a maintenance window

Prepare a dedicated encrypted [Restic repository](https://restic.readthedocs.io/en/stable/030_preparing_a_new_repo.html) on a separate host. Keep a recoverable copy of its password independently. Give the service account temporary access to the repository and a mode-0400 password file only during maintenance. Keep the file outside the profile. Use a repository address without embedded credentials.

Run these commands in the same Bash session as above. Stop through the owner API while idle. It refuses to interrupt active work. Check that the unit is inactive before continuing. A failed operation leaves it stopped for inspection.

```bash
set -euo pipefail
"${pilot[@]}" meeseeks stop
test "$(systemctl show meeseeks -p ActiveState --value)" = inactive
vault=("${pilot[@]}" RESTIC_REPOSITORY="$REPO" RESTIC_PASSWORD_FILE="$KEY_FILE")
snapshot=$("${vault[@]}" maint backup "$profile" | jq -er 'select(.message_type=="summary") | .snapshot_id')
printf '%s\n' "$snapshot"
"${vault[@]}" restic --no-cache check --read-data
```

Keep the full snapshot ID with the release record. The [helper](../ops/maint.rs) holds the same exclusive lock as the service while reading the database, sidecars, instructions, TLS identity, original workspace, agent workspaces under `agents/` and Codex runtime. [Exclusions](https://restic.readthedocs.io/en/stable/040_backup.html#excluding-files) apply only at the root of the runtime directory. They cover `auth.json*`, `.credentials.json*`, `tmp` and `cache`. Linked login files stop the backup. Matching names inside the workspace and regular files ending in `.sock` are preserved.

The archive still contains sensitive data. Keep external credentials and backup keys separate. A [full read check](https://restic.readthedocs.io/en/stable/045_working_with_repos.html) downloads all stored packs.

Remove temporary backup access, start the approved release with `systemctl start meeseeks`, and repeat the health and client checks. This is an offline backup. Clients queue new messages during the outage. The recovery window is the time since the last verified snapshot.

## Restore onto a fresh host

Fence the old host first. Keep public ingress closed and the replacement unit disabled. Recreate the account and verified release as above. Leave the final profile path **absent**. Put the verified release on the maintenance PATH and use an unused directory under the private state directory.

Keep authorized devices offline until the owner checks for activity newer than the snapshot. Compare cached replies and receipts with the restored history and any external actions. Save missing evidence privately before reconnecting. The app clears a revoked device's history on contact. Its [recovery folder](app.md#pair-and-use) only preserves local drafts, unacknowledged messages and pending reactions.

```bash
set -eu
sudo -u meeseeks env -i HOME="$state" PATH="$release:/usr/bin:/bin" \
  RESTIC_REPOSITORY="$REPO" RESTIC_PASSWORD_FILE="$KEY_FILE" \
  "$release/maint" restore "$snapshot" "$state/recovery"
test ! -e "$profile"
test ! -L "$profile"
mv -nT "$state/recovery/profile" "$profile"
test ! -e "$state/recovery/profile"
"$release/maint" activate "$profile" "$base" "$RELEASE"
```

If the restore stops before promotion, keep the partial `incoming` directory private. Never start it. Retry the restore in a new directory and use that path in the move and verification steps.

Restic verifies the restored files. The helper rejects snapshots containing runtime login files or their backup copies. Before promotion, it revokes devices, clears invitations, pauses [all schedules](scheduling.md) and marks queued and running jobs as `attention` in one transaction. These jobs stay on hold without sending alerts. Check what happened after the snapshot before submitting new work. Ask each agent for its schedules and review them before you resume any. The older `/remind list` shortcut shows only message reminders. An ordinary restart resumes queued jobs and enabled schedules. It holds an interrupted task and pauses its series for review.

Store the profile at the original absolute path. Remove temporary backup access, sign in again and start with the original host name. Pair fresh clients, check the last expected job IDs and outputs and verify the saved conversation resumes. Only then return the new host to service.

## Upgrade or roll back

**Conversational schedules** use a private tool in the service executable. Check the Codex version with a synthetic chat before upgrading. The local checks used Codex CLI 0.177.3. Keep the MCP name `meeseeks` free. Set `MEESEEKS_TIME_ZONE` in the service environment if the owner has a preferred IANA time zone. Use a zone name such as `Europe/London`. No extra listener is required.

Leave `MEESEEKS_SCRIPTS` unset unless the owner approves a [private script directory](scheduling.md#approved-scripts). Keep it outside the profile and back up the reviewed source separately. The profile records names and digests. A restored installation needs the same files and a manual review before you resume any schedules.

**Agent computers require profile format 12.** Version 11 protects skill and connection grants. Earlier workers cannot check the current computer grant or recover an interrupted run. Verify a stopped backup before upgrading. Use the new release’s `maint` tool to switch the server first. Core and the standalone helper share one [format check](../crates/meeseeks/src/state/format.rs). The first startup can import legacy profiles and upgrade formats 7 through 11. The helper verifies both the release marker and the executable’s reported format. Check the running version and profile format with `meeseeks status`. Keep the matching maintenance binary for all later switches, backups and restores. Older workers can mistake a specialist task for an ordinary message and miss the parent’s cancellation or deadline.

Keep `MEESEEKS_CONNECTIONS` unset until the operator supplies a [reviewed export](connections.md). The profile backup includes the skill library, assignment history and connection switches. Back up private feed content and approvals separately. Check each target and increase the approval revision on a new host before you enable lookups.

Upgrade all clients before using Sales, syncing an old review, setting a reminder or asking for [notes](memory.md). Older workers cannot enforce the current memory boundaries. They can also misread script permissions, run linked jobs out of order or send a search command as ordinary chat. Keep optional Hindsight configuration outside the profile. Review the destination and retained notes before reconnecting a restored copy. Never start older workers on a migrated profile or reopen an upgraded device cache with an older client. To return to an earlier format, restore its matching pre-upgrade snapshot on a separate host, reconcile later work and pair fresh clients.

Core can run without a [computer worker](computers.md#host-preparation). The optional worker has a separate installation and approval. Before moving an existing worker, finish active runs or stop them through their owner chat. Confirm that no guest processes remain. A restored profile holds interrupted receipts for review and keeps agent files in the database. Check `meeseeks computer status chad` and inspect uncertain receipts with `meeseeks computer audit chad`. No script runs on restore. A socket replacement or host reboot changes the permission revision. New work needs a fresh owner message.

Stage a new verified bundle under a fresh release ID. Retain the previous directory. Record `readlink /opt/meeseeks/current`, take a verified backup and keep the service stopped. Use `"$release/maint" activate "$profile" "$base" "$RELEASE"` to check the profile format and all artifact hashes and atomically switch the link. Verify the unit, reload systemd, start it and repeat the checks.

To roll back a compatible release, repeat the switch with the previous ID. Keep the latest database. For an incompatible schema, recover onto a fresh host and reconcile newer work first. Never overwrite a live profile.

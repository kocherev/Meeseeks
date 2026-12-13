# Using Meeseeks locally

## Sign in

Install stable Rust and the [Codex CLI](https://developers.openai.com/codex/cli/). Build with `cargo build --locked --workspace`. The examples assume macOS or Linux. Keep profiles and device directories outside the repository.

New profiles use a [separate Codex home and SQLite index](https://learn.chatgpt.com/docs/environments/network-file-systems#run-independent-batch-jobs) under `$MEESEEKS_HOME/runtime`. Run `target/debug/meeseeks login` once with the service stopped and choose ChatGPT. Codex handles credentials. Meeseeks never copies your desktop login. A profile with a saved v0.0.2 thread continues to use its original Codex home. To keep new conversations separate, choose a fresh profile. There is no automatic history migration.

## Attached terminal

Run `target/debug/meeseeks start`, then `target/debug/meeseeks`. The terminal shows the last job. Send one message per line. It prints a request ID before sending, a job number after acceptance and the answer when complete. Use `/jobs` for recent receipts, `/show N` to wait for job N and `/status` for the worker status. Closing the terminal leaves accepted jobs with the service.

Try “Remind me in ten minutes to stretch.” Ask what is scheduled, then change or cancel the [reminder](scheduling.md). Use [approved notes](memory.md) for facts that apply to one agent or the company.

### Switch agents

Start the service. Chat opens the main agent, initially Chad. Ask the main agent to [create a specialist](agents.md). Run `target/debug/meeseeks agents` to find its ID. Use that ID in place of `sales` in these examples. Upgrades keep the original Sales ID. Run `target/debug/meeseeks chat --agent sales` to see only that agent’s jobs or `target/debug/meeseeks jobs` outside chat to see them all. To submit directly, run `target/debug/meeseeks submit --agent sales --id review-1 "Review the supplied records"`. A retry must keep the same agent, ID and content.

The first sync learns the server’s agent list. After that, `device DIR queue --agent sales "Review"` can queue a message offline. Use `device DIR sync` to send it and `device DIR history --agent sales` to see the result. If a specialist is archived, queued messages wait for restoration. A main-agent change cannot redirect them.

## Try two local clients

Use a running service and synthetic data. These commands create two private client directories on this computer. Store them somewhere durable if you want to keep them. Command arguments can appear in shell history.

```sh
core=target/debug/meeseeks
devices="$(mktemp -d)"
"$core" pair "$devices/a"
"$core" pair "$devices/b"
"$core" stop
"$core" device "$devices/a" queue "The pilot is on Thursday. Confirm briefly."
"$core" start
"$core" device "$devices/a" sync
"$core" jobs
"$core" device "$devices/b" follow
```

Use Ctrl+C to leave `follow`. Read the latest 20 cached outcomes with `"$core" device "$devices/b" history`. Use one command at a time per directory. A sync sends queued messages and catches up on available events. A follow keeps listening and reconnects automatically. A queued message stays local until sync or follow runs.

`"$core" devices` lists IDs in pairing order. Run `"$core" revoke ID` with the first ID. The first client should get an access error on its next sync. The second can still sync. Revocation blocks further server access. Existing local copies remain on disk. Keep each directory private. It contains a credential in `pairing-v2.json` and unencrypted messages in `cache.db`.

## Test a disconnect and restart

For an isolated test, run the following from the repository root. Use synthetic messages. Command arguments can appear in shell history and process listings.

```sh
export MEESEEKS_HOME="$(mktemp -d)"
core=target/debug/meeseeks
"$core" login
"$core" start
"$core" submit --id pilot-1 "Dana owns the Thursday pilot. Code Juniper-8407. Confirm briefly."
"$core" jobs
"$core" wait 1
"$core" stop
"$core" start
"$core" submit --id pilot-1 "Dana owns the Thursday pilot. Code Juniper-8407. Confirm briefly."
"$core" submit --id pilot-2 "Who owns it, on which day, and what was the code?"
"$core" wait 2
"$core" events 3
"$core" stop
unset MEESEEKS_HOME
```

Each `submit` client exits after the receipt. The repeated submission should return job 1. The second answer should include Dana, Thursday and Juniper-8407. The final command to read events should show job 2 progress through queued, running and complete. The test directory and Codex history remain on disk.

- **Lost receipt.** Repeat the original request with the same `--id` and exact message, including any trailing newline from stdin. A changed message under the same ID is rejected. A new ID creates new work. Without `--id`, the client generates an ID and prints it to standard error.
- **Disconnected client.** Use `jobs` to list the last 20 receipts, `job N` to inspect the prompt, result and status, or `wait N` to wait for the answer. Use `events 0 --follow` to stream job status changes. After disconnecting, replace zero with the last sequence number you saved.
- **Service restart.** Run `start` again after a crash or reboot. The worker processes queued jobs in order. A job left running becomes `attention`. Check the conversation before deciding whether to submit a new request. A `failed` job also requires an explicit decision. No interrupted job is automatically resent.
- **Clean shutdown.** Use `stop` while idle. The service closes Codex and releases the profile before confirming. Run `serve` in the foreground for diagnostics.

## Direct terminal mode

If the service is stopped and there is no socket, running `target/debug/meeseeks` alone opens a direct session. It streams reply text and reports token usage when available. Reminders require the service. Direct turns bypass the job ledger and closing the terminal can interrupt them. The following controls apply in direct mode.

| Control | Effect |
| --- | --- |
| `/status` | Show the workspace and saved thread ID without contacting Codex. |
| `/retry` | Send the stopped message as a new turn. Available in the same terminal only after Codex confirms a stall cancellation before any reply text. |
| Ctrl+C | Ask Codex to stop the current reply. At the input prompt, quit. |
| `/exit` or Ctrl+D | Close Meeseeks and its local Codex process. |

## Find an earlier message

Ask in the same agent’s chat for a short quote and its message number. The [continuity guide](continuity.md) covers access, compaction, source dates and token measurements. Use a new message through the service. A queued request keeps its original permissions.

## Read turn usage

Direct mode and foreground `serve` print one diagnostic line to standard error when a turn ends. For example, `Reported turn · 42 tokens in (12 cached) · 3 out · 1 compaction` means Codex reported 42 input tokens, including 12 cached tokens, and 3 output tokens across the turn. The counts come from changes in [Codex's cumulative counters](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/app-server-protocol/schema/json/v2/ThreadTokenUsageUpdatedNotification.json). They cannot determine credits, price or the number of model calls.

The first turn after a resume has no starting count. Missing or reset counters can also make a turn total unavailable. In these cases, `last reported` shows only the latest available input and output breakdown. Meeseeks keeps the latest totals in memory for that connection. It discards them after a missing report or a reply recovered from history because the stream may have lost token updates.

Meeseeks counts completed [context compactions](https://learn.chatgpt.com/docs/app-server#trigger-thread-compaction) in the live stream and the completed reply. Codex can [assign new IDs in saved history](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/app-server-protocol/src/protocol/thread_history.rs#L1878-L1888), so Meeseeks uses the larger count. It checks up to 64 distinct IDs of 1–128 bytes in each and prints `64+` at the limit. Reading these events adds no model requests. The diagnostic line omits IDs and text, and stays out of the saved reply.

## When a reply is slow

After 8 seconds without new text, the runtime logs a waiting notice. Before the first text, it asks Codex for the latest turn while continuing to read live events. It can recover a completed answer only when the turn ID matches. It checks again every 20 seconds while waiting. These checks never submit your message. Notices are visible in direct mode and foreground `serve`.

After 45 seconds without new reply text, Meeseeks asks Codex to stop. This can interrupt a legitimate long pause. A Codex retry notice allows up to 90 seconds from the first such notice per pause. Token counts and repeated notices cannot extend the deadline. If Codex fails to confirm the stop within 10 seconds, the service records `attention` or the direct session exits with an unknown outcome. Check the original conversation before resending.

Use `MEESEEKS_TIMING=1 target/debug/meeseeks` to print local startup and request durations and elapsed times from turn acceptance to first text and completion. The timing lines omit prompts, responses and identifiers. Keep the rest of your terminal output private.

## Local state and recovery

By default, Meeseeks creates `~/.meeseeks`. Set `MEESEEKS_HOME` to a private directory outside the checkout to use another location. One service or direct session owns the profile at a time. Multiple clients can attach over `core.sock`. The service requires an owner-only directory (mode 700). Both ends check the local account. Any process running as that account can access the service.

- `instructions.md` starts with [Chad’s default voice](../crates/meeseeks/instructions.md). Core imports owner edits on startup. Use [Soul](agents.md) for current instructions and revision history.
- `workspace/` belongs to Chad. Each specialist uses `agents/ID/workspace/`. [Codex App Server](https://learn.chatgpt.com/docs/app-server) starts on the first message and communicates over private standard input and output.
- `core.db` is a local [Turso](https://docs.turso.tech/sdk/rust/reference) database. It stores the thread ID and service requests, prompts, results and ordered status events in plaintext. Codex keeps the conversation history separately.

Use the same Meeseeks home, Codex home and ChatGPT account each time. A failed resume leaves the saved ID intact and stops before sending the message. Check those settings and restore missing Codex history before trying again. The ID alone cannot recover lost history. After a disconnect, check what Codex received before resending. Meeseeks never retries a message on its own.

Meeseeks requests a read-only workspace, disables shell commands, web search, the sleep tool and inherited integrations, and declines interactive approvals. The service checks the tools on one private MCP server. All agents have `reminders` for schedules and `memory` for [private facts](memory.md) during authorized chat turns. The current main agent can also use `agents` in authorized owner turns. [Approved scripts](scheduling.md#approved-scripts) are optional. Core checks the owner’s files and runs them outside the model. Direct mode and isolated note selection allow no MCP tools. Reserve the MCP name `meeseeks` for Core. Codex still uses its local account and can load global instructions. The workspace alone cannot isolate the process from the rest of the computer. Keep credentials and private company data out of this development build.

## Verify offline

With rustfmt, Clippy and Make installed, run `make check` for formatting, linting, workspace tests and Git whitespace checks. Once dependencies are cached, `cargo test --locked --offline -p meeseeks` runs the [restart and recovery test](../crates/meeseeks/tests/restart.rs) and [terminal checks](../crates/meeseeks/tests/terminal.rs) without a Codex installation or model call. The restart test launches the real CLI with a local Rust stand-in for Codex.

Run `MEESEEKS_STRESS=1 cargo test --locked --offline -p meeseeks --test restart` for 100 additional reconnect trials. Each trial accepts one synthetic request, discards the receipt before recording it in the outbox, waits for the answer, then launches a fresh CLI to sync. Timing covers that sync, including process startup, receipt recovery and local persistence. It excludes the model, the network and the separate readback check. A failed assertion stops the run.

See the [connectivity contract](connectivity.md) for the device tests that still need real hardware. Automatic service startup, backups on a replacement computer, remote access and rollback remain unverified.

# Meeseeks Core v0.0.2

Meeseeks is a read-only Chief of Staff for your terminal. Tell it what you decided, ask for the next step, then quit. Reopen it on the same computer to continue the conversation.

**Development preview for one user.** Use synthetic data for testing. Live messages go through Codex using your ChatGPT account. Start the local service to keep jobs running when you close the terminal. Continuing the conversation requires the original Codex history.

## Run on macOS or Linux

Install stable Rust with Cargo and the [Codex CLI](https://developers.openai.com/codex/cli/). The live check used Codex 0.177.3 on macOS. Run these commands from the repository root.

```sh
codex login status
cargo build --locked --workspace
target/debug/meeseeks start
target/debug/meeseeks
```

If the status check does not show a ChatGPT session, run `codex login` and choose ChatGPT before starting Meeseeks. Codex handles credentials. Run `target/debug/meeseeks --help` for all commands.

The attached terminal shows the last job. Send one message per line. It prints a request ID before sending, a job number after acceptance and the answer when complete. Use `/jobs` for recent receipts, `/show N` to wait for job N and `/status` for the worker status. Closing the terminal or pressing Ctrl+C leaves accepted jobs with the service.

## Test a disconnect and restart

For an isolated test, run the following from the repository root. Use synthetic messages. Command arguments can appear in shell history and process listings.

```sh
export MEESEEKS_HOME="$(mktemp -d)"
core=target/debug/meeseeks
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

If the service is stopped and there is no socket, running `target/debug/meeseeks` alone opens a direct session. It streams reply text and reports token usage when available. These turns bypass the job ledger and closing the terminal can interrupt them. The following controls apply in direct mode.

| Control | Effect |
| --- | --- |
| `/status` | Show the workspace and saved thread ID without contacting Codex. |
| `/retry` | Send the stopped message as a new turn. Available in the same terminal only after Codex confirms a stall cancellation before any reply text. |
| Ctrl+C | Ask Codex to stop the current reply. At the input prompt, quit. |
| `/exit` or Ctrl+D | Close Meeseeks and its local Codex process. |

## When a reply is slow

After 8 seconds without new text, the runtime logs a waiting notice. Before the first text, it asks Codex for the latest turn while continuing to read live events. It can recover a completed answer only when the turn ID matches. It checks again every 20 seconds while waiting. These checks never submit your message. Notices are visible in direct mode and foreground `serve`.

After 45 seconds without new reply text, Meeseeks asks Codex to stop. This can interrupt a legitimate long pause. A Codex retry notice allows up to 90 seconds from the first such notice per pause. Token counts and repeated notices cannot extend the deadline. If Codex fails to confirm the stop within 10 seconds, the service records `attention` or the direct session exits with an unknown outcome. Check the original conversation before resending.

Use `MEESEEKS_TIMING=1 target/debug/meeseeks` to print local startup and request durations and elapsed times from turn acceptance to first text and completion. The timing lines omit prompts, responses and identifiers. Keep the rest of your terminal output private.

## Local state and recovery

By default, Meeseeks creates `~/.meeseeks`. Set `MEESEEKS_HOME` to a private directory outside the checkout to use another location. One service or direct session owns the profile at a time. Multiple clients can attach over `core.sock`. The service requires an owner-only directory (mode 700). Both ends check the local account. Any process running as that account can access the service.

- `instructions.md` starts with the [default voice and working style](crates/meeseeks/instructions.md). Edit your local copy and reopen Meeseeks. The Chief of Staff keeps its identity and thread.
- `workspace/` is the working directory for Codex. [Codex App Server](https://learn.chatgpt.com/docs/app-server) starts on the first message and communicates over private standard input and output.
- `core.db` is a local [Turso](https://docs.turso.tech/sdk/rust/reference) database. It stores the thread ID and service requests, prompts, results and ordered status events in plaintext. Codex keeps the conversation history separately.

Use the same Meeseeks home, Codex home and ChatGPT account each time. A failed resume leaves the saved ID intact and stops before sending the message. Check those settings and restore missing Codex history before trying again. The ID alone cannot recover lost history. After a disconnect, check what Codex received before resending. Meeseeks never retries a message on its own.

This version requests a read-only sandbox, disables shell commands, web search and configured integrations, and declines approval requests. It checks the sandbox and MCP server status before sending the first message. Codex still uses its local account and can load global instructions. The workspace alone cannot isolate the process from the rest of the computer. Keep credentials and private company data out of this development build.

## Verify offline

With rustfmt, Clippy and Make installed, run `make check` for formatting, linting, workspace tests and Git whitespace checks. Once dependencies are cached, `cargo test --locked --offline -p meeseeks` runs the [restart and recovery test](crates/meeseeks/tests/restart.rs) and [terminal checks](crates/meeseeks/tests/terminal.rs) without a Codex installation or model call. The restart test launches the real CLI with a local Rust stand-in for Codex.

## Before production use

This preview runs on one computer. It has no automatic startup, remote access, device revocation or offline client queue. The [ledger tests](crates/meeseeks/tests/ledger.rs) and [service checks](crates/meeseeks/tests/support/service.rs) cover same-profile recovery. Backup restoration on a replacement computer and rollback still need verification. See the [release conditions](PLAN.md#release-conditions).

## Project

Run `make next` to read the [current assignment](docs/NEXT.md). See the [plan](PLAN.md), [working agreements](AGENTS.md), [connectivity contract](docs/connectivity.md) and [replay examples](crates/replay/tests/reconnect.rs). Select a license and a private security reporting channel before publishing.

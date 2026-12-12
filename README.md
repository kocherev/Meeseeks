# Meeseeks Core v0.0.1

Meeseeks is a read-only Chief of Staff for your terminal. Tell it what you decided, ask for the next step, then quit. Reopen it on the same computer to continue the conversation.

**Development preview for one user.** Use synthetic data for testing. Live messages go through Codex using your ChatGPT account. Meeseeks can resume completed turns while the original Codex history is available. Closing the terminal can stop unfinished work.

## Run

Install stable Rust with Cargo and the [Codex CLI](https://developers.openai.com/codex/cli/). The live check used Codex 0.177.3 on macOS. Run these commands from the repository root.

```sh
codex login status
cargo run --locked
```

If the status check does not show a ChatGPT session, run `codex login` and choose ChatGPT before starting Meeseeks. Codex handles credentials. After the first build, run `target/debug/meeseeks` directly.

Send one message per line. Replies stream to the terminal. After a reply, the token counts show the last model call when Codex reports usage. Cached tokens are part of the input count.

| Control | Effect |
| --- | --- |
| `/status` | Show the workspace and saved thread ID without contacting Codex. |
| `/retry` | Send the stopped message as a new turn. Available in the same terminal only after Codex confirms a stall cancellation before any reply text. |
| Ctrl+C | Ask Codex to stop the current reply. At the input prompt, quit. |
| `/exit` or Ctrl+D | Close Meeseeks and its local Codex process. |

## When a reply is slow

After 8 seconds without new text, Meeseeks shows a waiting notice. Before the first text, it asks Codex for the latest turn while continuing to read live events. It can recover a completed answer only when the turn ID matches. It checks again every 20 seconds while waiting. These checks never submit your message.

After 45 seconds without new reply text, Meeseeks asks Codex to stop. This can interrupt a legitimate long pause. A Codex retry notice allows up to 90 seconds from the first such notice per pause. Token counts and repeated notices cannot extend the deadline. If Codex fails to confirm the stop within 10 seconds, the program exits with an unknown outcome. Check the original conversation before resending. Piped input fails on a stall instead of advancing to the next command.

Use `MEESEEKS_TIMING=1 target/debug/meeseeks` to print local startup and request durations and elapsed times from turn acceptance to first text and completion. The timing lines omit prompts, responses and identifiers. Keep the rest of your terminal output private.

## Try a restart

For a separate test, set `export MEESEEKS_HOME="$(mktemp -d)"` once. Keep the same shell for both runs. The two messages use your ChatGPT account.

1. Run `cargo run --locked`. Say “We chose Thursday for the pilot. Our reference is Cedar-241. Confirm in one sentence.” Use your own made-up reference.
2. Wait for the reply. Enter `/status`, note the thread ID, then enter `/exit`.
3. Run `target/debug/meeseeks`. Ask “What did we decide about the pilot, and what was the reference?”
4. Check that the reply gives the day and the exact reference. Enter `/status` and compare the full thread ID. It should match.

When done with this test, enter `/exit` and run `unset MEESEEKS_HOME` to use the default home again. The temporary directory separates the test profile. Codex still stores the conversation in its own history.

## Local state and recovery

By default, Meeseeks creates `~/.meeseeks`. Set `MEESEEKS_HOME` to a private directory outside the checkout to use another location. Only one process can hold a home open at a time.

- `instructions.md` starts with the [default voice and working style](crates/meeseeks/instructions.md). Edit your local copy and reopen Meeseeks. The Chief of Staff keeps its identity and thread.
- `workspace/` is the working directory for Codex. [Codex App Server](https://learn.chatgpt.com/docs/app-server) starts on the first message and communicates over private standard input and output.
- `core.db` is a local [Turso](https://docs.turso.tech/sdk/rust/reference) database. It stores the Chief of Staff's thread ID. Codex keeps the conversation history separately.

Use the same Meeseeks home, Codex home and ChatGPT account each time. A failed resume leaves the saved ID intact and stops before sending the message. Check those settings and restore missing Codex history before trying again. The ID alone cannot recover lost history. After a disconnect, check what Codex received before resending. Meeseeks never retries a message on its own.

This version requests a read-only sandbox, disables shell commands, web search and configured integrations, and declines approval requests. It checks the sandbox and MCP server status before sending the first message. Codex still uses its local account and can load global instructions. The workspace alone cannot isolate the process from the rest of the computer. Keep credentials and private company data out of this development build.

## Verify offline

With rustfmt, Clippy and Make installed, run `make check` for formatting, linting, workspace tests and Git whitespace checks. Once dependencies are cached, `cargo test --locked --offline -p meeseeks` runs the [restart and recovery test](crates/meeseeks/tests/restart.rs) and [terminal checks](crates/meeseeks/tests/terminal.rs) without a Codex installation or model call. The restart test launches the real CLI with a local Rust stand-in for Codex.

## Before production use

This version has no background worker or durable job receipts. If a connection drops after a message is sent, you may need to check the conversation to find out whether Codex accepted it. Recovery on a replacement computer, access revocation and rollback still need verification. See the [release conditions](PLAN.md#release-conditions).

## Project

Run `make next` to read the [current assignment](docs/NEXT.md). See the [plan](PLAN.md), [working agreements](AGENTS.md), [connectivity contract](docs/connectivity.md) and [replay examples](crates/replay/tests/reconnect.rs). Select a license and a private security reporting channel before publishing.

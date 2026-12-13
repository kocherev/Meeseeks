# Meeseeks

Meet Chad, your Chief of Staff. Ask once. Close the app. Pick up the same conversation on another device.

```text
Mac · iPhone ── TLS ─┐
                     ├── Meeseeks Core ── Codex App Server
Terminal ────────────┘         │
                        Jobs & history
```

**Private pilot** · One owner · Chad and Sales · Reminders in chat

## Try the terminal

Install stable Rust and the [Codex CLI](https://developers.openai.com/codex/cli/). On macOS or Linux, choose ChatGPT when prompted.

```sh
cargo build --locked --workspace
target/debug/meeseeks login
target/debug/meeseeks start
target/debug/meeseeks
```

Try “Remind me in ten minutes to stretch.” Use `/jobs` for recent work, `/show N` for a result and `/exit` to disconnect. Open Sales with `target/debug/meeseeks chat --agent sales`.

[Search approved notes](docs/memory.md) · [How reminders work](docs/scheduling.md)

The [Apple app](docs/app.md) requires access to a private UI dependency. The terminal and server build independently.

[Local guide](docs/local.md) · [Server](docs/operations.md) · [Connectivity](docs/connectivity.md) · [Roadmap](PLAN.md) · [Contributing](AGENTS.md)

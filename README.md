# Meeseeks

Meet Chad, your Chief of Staff. Ask once. Close the app. Pick up the same conversation on another device.

```text
Mac · iPhone ── TLS ─┐
                     ├── Meeseeks Core ── Codex App Server
Terminal ────────────┘         │
                        Jobs & history
```

**Private pilot** · One owner · Chad and your specialists · Routines

## Try the terminal

Install stable Rust and the [Codex CLI](https://developers.openai.com/codex/cli/). On macOS or Linux, choose ChatGPT when prompted.

```sh
cargo build --locked --workspace
target/debug/meeseeks login
target/debug/meeseeks start
target/debug/meeseeks
```

Try “In ten minutes, summarize our latest decision.” Use `/jobs` for recent work, `/show N` for a result and `/exit` to disconnect. Ask Chad to create a specialist to compare quotes. Run `target/debug/meeseeks agents` for the specialist’s ID and `target/debug/meeseeks chat --agent ID` to open the new conversation.

[Manage agents and Soul](docs/agents.md) · [Use conversational memory](docs/memory.md) · [Find earlier decisions](docs/continuity.md) · [Schedule work](docs/scheduling.md)

[Delegate a task](docs/delegation.md) · [Assign skills](docs/skills.md) · [Connect a data source](docs/connections.md) · [Use an agent computer](docs/computers.md)

The [Apple app](docs/app.md) requires access to a private UI dependency. The terminal and server build independently.

[Local guide](docs/local.md) · [Server](docs/operations.md) · [Connectivity](docs/connectivity.md) · [Roadmap](PLAN.md) · [Contributing](AGENTS.md)

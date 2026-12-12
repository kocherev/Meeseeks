# Meeseeks

A read-only Chief of Staff for your terminal. Send a message, close the terminal and come back for the answer.

```text
   Terminal ────────────┐
                        ├── Meeseeks Core ── Codex App Server
   Local clients ── Axum┘         │
                           Jobs & history
```

**v0.0.3 preview** · One owner · One conversation · Local only

## Run

Install stable Rust and the [Codex CLI](https://developers.openai.com/codex/cli/). On macOS or Linux, choose ChatGPT when prompted.

```sh
cargo build --locked --workspace
target/debug/meeseeks login
target/debug/meeseeks start
target/debug/meeseeks
```

Use `/jobs` to see recent work, `/show N` to retrieve a result and `/exit` to disconnect. Use synthetic data while testing.

[Local guide](docs/local.md) · [Connectivity](docs/connectivity.md) · [Roadmap](PLAN.md) · [Contributing](AGENTS.md)

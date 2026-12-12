# Next assignment · Reconnect two devices locally

**Baseline** · Core v0.0.2 runs the Chief of Staff independently of terminal clients. On macOS, a real prompt completed after the submitting client exited. A fresh service retrieved the saved result and resumed the conversation. Repeating the same ID and prompt returned the original job. The original Codex history is still required to continue that conversation.

**Run offline** · Use `cargo test --locked -p meeseeks --test ledger` for atomic receipts and `cargo test --locked -p meeseeks --test restart` for the CLI, local socket, event feed and interrupted worker. The latter needs local Unix sockets. Run `make check` for the full suite. See the [README](../README.md) for the optional live test.

**Goal** · Prove the [delivery rules](connectivity.md) with two synthetic devices for the same owner. Local account checks alone cannot distinguish or revoke individual devices.

1. Start with a failing local test. Submit from device A, drop the receipt, reconnect from both devices and recover one job. Exercise independent, durable cursors and duplicate or missing events with the [replay library](../crates/replay/src/lib.rs).
2. Authenticate each device and authorize its conversation on each request. Revoke A during a pending read. It must receive no new content or receipts. B must still receive the result.
3. Reopen both clients. Check that a revoked device cannot resume or submit. Confirm that the allowed client recovers the exact result and cursor without a model call.

Keep the test local and deterministic. Reuse the existing job ledger. Defer deployment, external DNS, mobile UI and business data until the local contract passes. Measure network reconnection separately from model latency when testing on actual devices.

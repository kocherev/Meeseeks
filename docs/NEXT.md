# Next assignment · Recover a lost receipt

**Baseline** · Core v0.0.1 runs one Chief of Staff in a local terminal. After both Meeseeks and Codex exited, new processes recovered a synthetic pilot code, a name and a deadline from the same conversation. A separate forced close after a completed reply preserved a correction to the assignment. The local Turso row identifies the thread. Recovery also requires the original Codex history.

Run `cargo test --locked -p meeseeks --test restart` for offline recovery checks. Follow the [README](../README.md) to repeat the live check. Keep credentials, personal instructions and transcripts outside Git.

**Connectivity baseline** · Two live turns stopped before any reply text after successful resume and connection. The upstream cause is unknown. In a separate check, suppressing all answer and completion events on two real turns proved that Core can read back the saved answers without resubmitting. The offline restart test covers this path. Use `MEESEEKS_TIMING=1` to separate startup, acceptance and output delays. A long silent turn can still require an explicit retry.

**Remaining risk** · Work in progress can stop when the terminal closes. If a receipt is lost, the client cannot yet tell whether a job was accepted. The [project plan](../PLAN.md) separates these guarantees.

**Goal** · The server accepts a message, the receipt disappears and the client retries after a restart. The client must receive the same job ID. Read [delivery rules 1–3](connectivity.md) and run `make check`.

## Work

1. Add a focused Rust integration test using an isolated temporary Turso database. Start with an authenticated synthetic owner and a fixed request ID. Keep the test local and independent of a real client or model.
2. Implement the smallest storage operation that commits the request, job and ordered acceptance event together. Simulate a lost response by discarding the receipt. Close the database, reopen it and retry.
3. Prove the retry returns the original job ID with one job and one acceptance event. Cover concurrent duplicates, conflicting payloads, a fresh ID for the same text and a failure before commit. Inspect persisted records as well as the returned value.

**Finish** · Run `make check`. Record the focused test command and any storage limitations here, then set the next assignment to running jobs independently of the client. Stop before UI, model calls, deployment or outreach.

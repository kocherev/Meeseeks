# Connectivity contract

**Target** · The owner can use the same conversation on iPhone and Mac without opening a terminal, manually connecting a VPN or waiting for a model before seeing history.

**Core v0.0.17** · One owner controls one private profile. By default, the service accepts only local connections. The [private server](operations.md) can also accept paired devices over TLS. The [two-client test](local.md#try-two-local-clients) uses distinct credentials and independent databases on one computer. Measure cellular and Wi-Fi recovery separately.

| Path | Authority |
| --- | --- |
| `core.sock` | The owner controls the service, pairs clients and revokes access. Both ends check the local account. |
| `device.sock` | Axum serves HTTP requests on a private Unix socket. A paired client can submit, list or read jobs and replay events. |
| HTTPS listener | A one-use invitation pins the server certificate. Devices can redeem the invitation or call the device API. The owner socket stays private. |
| Device directory | The client stores its secret, draft, queued changes, event history and results. Each stream has its own durable cursor. |

The service stores a SHA-256 fingerprint per credential. It checks access while holding the same lock used for revocation and job acceptance. Revocation wakes pending reads so they check again before fetching new data. The local user can still access the owner socket. A remote device has no access to the owner socket. An expired invitation cannot pair a new device. If the response to pairing is lost, the device can check its pending credential on reconnect. Never expose an owner socket or a Codex runtime endpoint to the network.

The profile serves a single owner. Paired devices can read the owner’s conversations. Each agent has a separate thread, workspace, queue and draft. They share one account and runtime home. This separation does not protect one customer from another. Use a separate installation for each company.

Clients send `x-meeseeks-agents: 1` and `x-meeseeks-roster: 1`. The events page lists active IDs and includes a roster with its revision, main agent, names, roles, archive flags and Soul revision numbers. A client can wait for a different `roster_revision` even when there are no new jobs. Fetch private Soul text separately. A stale roster edit or a submit to an archived agent returns HTTP 409. Keep the draft and refresh the roster. Never substitute another agent.

A new message addressed to the main agent may request `agent_tools: 1`. Core records the original authority and checks the current role and device again at execution. A retry or a subsequent promotion cannot add management rights. Legacy clients without roster support get HTTP 426 after the first roster change. Their pairing remains valid. Older single-agent clients must also upgrade before receiving any other agent’s history. Keep `pairing-v2.json` in place.

With context protocol 3, a new message to the main agent can request `agent_tools: 2` for [delegation](delegation.md). Include the positive `context.roster_revision` seen when composing the message. An ordinary chat edit to an existing profile also needs this revision. Older requests can still create a new agent without a skill. The main agent’s own Soul uses its separate proposal and approval. An exact retry of a saved rename can recover the original receipt. A roster change can remove permission to start new work. It does not move the message to another agent. Keep the original grant across retries. The owner can stop linked work with any linked job number.

For [legacy lead reviews](qualification.md), only `archive_review: true` allows the device to send the saved request. A rolled-back server rejects the new field. A server that receives the old field returns the saved receipt or archives the request without invoking an agent.

Updates advertise `recall: true` when [note search](memory.md) is supported. This covers local search. It says nothing about the availability of Hindsight. Only a new explicit `/recall` can carry permission to query the configured index. A migrated queue keeps that permission off. At acceptance Core records the destination with the job. A subsequent retry, server restart or configuration change cannot widen the original permission.

A new plain chat message can carry `reminder_tools`, `task_tools` and `script_tools`. Each permission requires the ones before it. The owner must also [install each approved program](scheduling.md#approved-scripts) for that agent. The outbox fixes access when the owner sends the message. Text queued by an older app keeps its original permissions. Imported text with a filename header, images and slash commands have no chat grant. On HTTP 422 for an unsupported field, the client retries the same ID. Each retry drops one permission, starting with scripts, then tasks, then reminders. An accepted message cannot gain access on replay. The device API rejects direct tool calls.

At execution Core checks the device that last authorized the task. Revocation stops new runs and requests cancellation of active ones. Review the [schedule](scheduling.md) on a paired device. A stopped run can have effects that need review.

A completed check can advance a device’s history without showing a message. A `hidden` event applies only to a completed scheduled run. It removes the pending row and keeps the sequence number. A failure cannot be hidden. Clients without this option can show the saved status.

## Skills, connections and computer access

A server with context version 4 or later accepts a new chat’s `context.capability_revision` from the latest settings. The revision covers the roster, capture policies, library and approved feeds. Version 5 also covers changes to the installed computer service. A stale revision removes access for this turn. Ask the owner to send a new message after refreshing. Never upgrade a queued grant. A version 4 client can still use assigned skills after a server upgrade.

Use [the library operations](../crates/device/src/library.rs) and [computer inspection](../crates/device/src/computer.rs) only when the session advertises support. Pairing, roster and context headers are required. For example, send `{"op":"computer_owner","request":"info-1","agent":"chad","operation":{"kind":"status"}}`. A response can have `{"request":"info-1","agent":"chad","response":{"kind":"status","data":{"available":false,"status":{"revision":0,"files":[],"last":null}}}}`. This agent has no saved files or recent runs. The service is unavailable.

Check both agent and request before showing the response. Clear private results on a profile switch or lost access. Keep saved files and audits readable when only the worker is offline. Render file contents as text. A device cannot supply a script, run a tool directly or approve a new external connection. See [computer limits](computers.md#use-in-chat).

## History access

A server that reports `context.version` of 2 or later supports [source lookup](continuity.md) in normal chat. The header remains `x-meeseeks-context: 1`. Use the lesser of the client and server protocol versions for each new grant. Retain the queued version when resending. A version 1 grant can still use memory. It cannot read previous messages. Tool responses stay inside the private model turn. Message numbers in the answer refer to the same job IDs as the local timeline. Treat model-generated citations as unverified until checked against that agent’s original text.

## Memory controls

Send `x-meeseeks-agents: 1`, `x-meeseeks-roster: 1` and `x-meeseeks-context: 1` on paired requests. A page can contain `context` with a protocol version, a monotonic revision and an array of agent capture policies. Pass `context_revision` on the next poll. Use the policy for the message’s agent at enqueue time. Never add consent during a retry. If permission changed, Core can still deliver the message without automatic capture. Cache version 7 preserves drafts and existing queued grants from earlier versions. Older clients refuse the upgraded cache. Restore the pre-upgrade copy with its matching app if you need to roll back. Reconcile new drafts and unsent messages first.

The [native session](../crates/device/src/session.rs) exposes `Snapshot.context` and accepts `Command::Memory(memory::Query)`. Read [the operations and replies](../crates/device/src/memory.rs). Use a unique request ID of up to 110 letters, numbers, hyphens, underscores or dots. Match `Snapshot.memory` by agent and request ID before rendering it. The reply is transient. A new session does not recover a page of private text from the device database. Refresh after a confirmed change. If an outcome is uncertain, retry with the original ID. Re-read after HTTP 409. Disable unsupported controls on 426. An unpaired client cannot call the API. No device can issue a model tool request.

For example, `{"op":"memory_owner","agent":"chad","request":"read-1","arguments":{"action":"list","offset":0}}` returns `{"entries":[],"next":null}` for an empty notebook. See [the source and visibility rules](memory.md) and [synthetic session checks](../crates/device/tests/context.rs).

## What a user can trust

| Visible status | Required evidence |
| --- | --- |
| Saved on this device | The client persisted the message and its request ID before sending. |
| Received | The server committed the request, its job ID and an acceptance event together. A retry returns the original receipt. |
| Running | The server has evidence the worker started the job. Closing a client leaves the job running. |
| Needs attention | A decision is required, or an external action may have completed and the outcome is unknown. Reconcile before retry. |
| Complete | The result and evidence are durable and retrievable by job ID. |

## Delivery rules

Keep request, job, conversation and runtime thread IDs distinct. A retry reuses its request ID to recover the same job. The job record must survive replacement of the runtime thread.

1. Authenticate the device and authorize the conversation on every send and resume. Never trust a supplied owner ID. Logout clears private local state. A revoked device must fail its next online request.
2. Generate a unique request ID for each deliberate send. Use the authenticated owner and request ID as the uniqueness key. Compare the immutable request, including conversation, bot and payload, on retries. Reject a changed request under the same key. Identical text sent under a fresh ID is a new request.
3. Assign each immutable server event a positive, contiguous sequence number within the owner profile. Cache all agents before filtering the display. Reconnect by sending the last locally committed sequence. A fresh device starts at zero.
4. Ignore duplicates, apply only the next sequence and request replay on a gap. Commit the event's effect and cursor together. Resume from the last durable cursor after a crash. If history has expired, recover a verified snapshot and its matching cursor before resuming.
5. After a worker interruption, check the last verified checkpoint. A receipt guarantees accepted work can be recovered. It cannot guarantee a third-party write happened only once.

The Apple clients follow job changes with `stream: false`. While a job runs, they show its status and keep unfinished text out of chat, search and reactions. The terminal can request transient text with `stream: true`. A fragment cannot advance the durable cursor. The worker saves the final answer when the turn completes. It excludes progress notes and partial answers. An interrupted or failed turn has a separate status.

Reactions have a separate revision stream. Store a set, replace or clear operation with a unique operation ID. A retry uses the same ID and content. Store the new revision and cursor in a single transaction, keeping later pending edits visible. Only the server determines the order of concurrent edits. Devices that predate the reaction stream can still read messages.

The [replay library](../crates/replay/src/lib.rs) implements the ordering decision in rule 4. Local conversation recovery and remote job delivery need separate tests.

## Check offline questions and recovery

Run `cargo test --locked -p meeseeks --test restart`. The [paired note test](../crates/meeseeks/tests/support/memory.rs) stops a local server, queues the same question for two agents on separate test clients and changes an approved note before delivery. Each agent must use the current notes for its role. Both devices must recover the exact saved replies after another restart, with one model turn per request. This test uses a synthetic runtime.

To measure the read path separately, use an idle, synchronized test device. Close its app first. Use a device directory that has already opened with this client version. The reader opens the cache under the device lock and can run a schema migration.

```sh
cargo run --locked -p meeseeks-device --example measure_reads -- "$DEVICE_DIR"
```

The [reader](../crates/device/examples/measure_reads.rs) checks for new events and live text at the current cursor. It measures 100 reads with a reused client and 100 that each open a new client and cache. It does not submit the queue or call a model. Record the path, sample count, failures and latency in microseconds. Report a changed conversation as an interrupted measurement. Measure sending, screen rendering and network changes separately.

## Demonstration across devices

- Send a synthetic two-minute job from iPhone. Drop the reply after the server commits. Retry, lock the phone and switch from Wi-Fi to cellular. On Mac, observe one job in the same thread.
- Sleep the Mac and force-quit the phone client. Verify the server finishes the job with both absent. Reopen both and compare their final event sequences and result with the server.
- Repeat with an offline send, duplicate and delayed events, a gateway restart and an expired session. Restore a backup into a clean instance. Verify accepted work and recovered results.
- Revoke a device. Verify that new events and cached server responses cannot be fetched. Verify that deliberate sign-out requires synchronization, then clears the local cache. Test [recovery of unsent work](app.md#pair-and-use) after revocation.

## Release targets

| Measure | Proposed target |
| --- | --- |
| Open to cached history and usable composer | p95 ≤ 1 second, including authorized offline use |
| Send to durable receipt on a healthy connection | p95 ≤ 2 seconds |
| Network restored to current conversation visible | p95 ≤ 3 seconds |
| Acknowledged work lost, duplicate jobs, missing results, unauthorized reads or writes | Zero in the suite |

Use at least 100 trials per applicable device and network path. Report version, device, path, sample count, failures and percentiles. Separate cold starts from warm resumes. Report failed trials even if no latency could be measured. Once a model is connected, measure first output separately.

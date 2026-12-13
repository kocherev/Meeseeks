# Meeseeks project plan

**Decision · 12 December 2026** · Start with one Chief of Staff, one owner and one continuous conversation. Run the Rust core locally or on a dedicated server, directly on [Codex App Server](https://learn.chatgpt.com/docs/app-server).

## Core v0.0.1 · The first useful conversation

Open Meeseeks in a terminal. Give the Chief of Staff a priority, discuss the next action and quit. Reopen Meeseeks and ask where you left off. The same assistant should know the decision without asking for a recap.

| Owner | Responsibility |
| --- | --- |
| Meeseeks Core | Keep the bot's identity, instructions and workspace stable. Use Turso for the local association with its Codex thread. Preserve the association on failure. |
| Codex App Server | Handle ChatGPT sign-in, thread history, model turns and tools over a private local connection. Keep credentials with Codex. |
| Terminal | Accept prompts, stream replies, expose usage and support interruption and exit. Make failed or uncertain operations clear. |

**Voice.** Lead with the answer or the next useful action. Use natural, plain language and match the owner's language, tone and preferred detail. Ask a focused question only when it changes the decision. Be candid about uncertainty. Distinguish a suggestion from an action taken. Use simplified English as a writing guide and avoid forced personality or a fixed reply template.

**Acceptance.** Complete a live turn with a unique synthetic decision. Close both the terminal program and its runtime. Start fresh processes with the same local state. Ask for the decision without repeating it. Check the returned value and the thread identity. Keep a sanitized transcript. Separately test offline that a failed resume cannot silently start a replacement conversation. A missing Codex history is a recovery problem. Saving a thread ID alone is insufficient to restore a lost history.

The first release covers completed turns on one computer.

**Connectivity comes first.** Two live turns stalled after acceptance and before the first text. Both established the model connection. The test clients ended the waits at 120 and 125 seconds. The upstream cause remains unknown. Core now measures each stage, checks for a missed completed answer and bounds the wait for reply text. An uncertain outcome must never trigger automatic resubmission. Keep the [recovery checks](docs/local.md#when-a-reply-is-slow) in place before adding unattended work.

## Core v0.0.2 · Persistent local execution

**Implemented locally.** Start a Rust service for one owner and one conversation. Terminal clients can leave after a durable receipt, reconnect, replay status changes and retrieve answers. The service serializes turns and reuses Codex. After a crash it resumes queued work and marks interrupted work for review. It never silently resends an uncertain turn.

**Evidence.** The [service test](crates/meeseeks/tests/support/service.rs) drops a receipt, follows events, interrupts a worker and verifies the next startup. The [ledger tests](crates/meeseeks/tests/ledger.rs) check concurrent delivery and rollback. The [live check](docs/local.md#test-a-disconnect-and-restart) exercises saved answers and conversation recall across processes. The upstream cause of the earlier model stalls remains unknown.

## Core v0.0.3 · Local device connectivity

New profiles have a dedicated Codex home. Existing threads retain their original history. The Axum gateway accepts paired clients over a private Unix socket. Clients save offline messages, recover receipts, replay events and cache results. The owner can revoke a client during a pending read.

**Evidence.** Run the [offline reconnect trials](docs/local.md#verify-offline). They measure local synchronization with a synthetic model. Network recovery, phone behavior and cross-device sign-out still need tests.

## Core v0.0.4 · Private Apple pilot

One owner pairs a Mac and an iPhone with a dedicated server. Each client saves its own draft, receives updates and resumes from durable cursors. Chad is the only agent. Reactions record the owner's feedback on an individual message. They do not start a model turn or change Chad's instructions.

- Keep the server's Codex session and administrative socket private. Issue a short-lived invitation for each device. Verify the server's identity before sending a credential.
- Open the conversation from the roster. Show both panes on a wide screen. Keep the message field and attachment button aligned when the keyboard appears. Use system controls on iOS and respect accessibility settings.
- Show three dots while Chad works. Deliver each final answer as one message. Keep progress notes and partial text out of the saved answer. Show restored history without replaying the entrance.
- Protect notification content. Registration, acceptance by Apple, display on a locked device and tap recovery are four separate checks.
- Keep the public Core build independent of the private Soft Glass dependency. Resolve distribution rights and a clean installation path before a public Apple release.

See the [pilot checks](docs/NEXT.md), [app guide](docs/app.md), [notifications](docs/notifications.md) and [operations guide](docs/operations.md).

## Core v0.0.5 · Two conversations

Chad remains the default. Sales reviews supplied evidence in a separate thread. Each agent has one queue, workspace and set of instructions. Both belong to the same owner and share a Codex login. The owner can talk to either agent and use either device. A job has one agent for its entire lifetime.

**Acceptance.** Hold a Sales request open. Complete a Chad request, stop one job without stopping the other and restart. Verify both thread identities, cached histories, drafts, alert destinations and receipts. Restore both workspaces from the same encrypted snapshot. See the [offline checks](docs/local.md#verify-offline) and [device gates](docs/NEXT.md).

## Core v0.0.6 · A reviewed lead list

Chad hands one [read-only batch](docs/qualification.md) to Sales. Core filters duplicates, checks quotes and preserves every record. Chad reviews the decisions. Each step uses a temporary conversation. Normal chat histories stay separate.

**Acceptance.** Verify one outcome per input. Refuse a fabricated quote. Stop a run from Chad’s chat. Drop a receipt, restart between steps and confirm that each agent ran once. Restore the private report from an encrypted backup and compare it with the original. Keep outreach off.

## Core v0.0.7 · Approved notes

The owner can [save a fact](docs/memory.md) for one agent or the company. Only relevant topics enter ordinary chat. Never learn automatically from messages or reactions. Preserve the latest revision on restart and reject stale edits. Keep source records and workflow instructions separate from recalled facts.

**Acceptance.** Test both agents against the same topic before and after a correction. Use `/recall` for explicit lookup. Check local fallback, old clients and interrupted saves. With Hindsight enabled, verify each search uses only approved versions for the selected agent and company. Test real ranking separately from the offline API fixture.

## Core v0.0.8 · Private pilot reliability

Keep [reminders](docs/scheduling.md) in the conversation where the owner sets them. The service owns the clock and saves each delivery beside the next deadline. A reminder never invokes a model or a business process. Keep new workflows and distribution on hold.

**Acceptance.** Reconcile a missing receipt with replayed events and restart both clients. Compare Chad and Sales on the same question, including a changed note and a failed private connection. Deliver one scheduled message while both apps are closed. Verify the alert opens the correct chat. Confirm a restored backup holds unfinished work and pauses reminders.

## Build order

1. **Chief of Staff.** Prove Core v0.0.1 in the terminal. Keep test automation offline and run the live conversation as a separate check.
2. **Persistent execution.** Keep the core running independently of clients. Record requests, jobs and events. Verify that retrying after a lost acknowledgement returns the same job. Reconcile uncertain external effects before retrying.
3. **Connectivity.** Use Tokio and Axum for authenticated device access. Keep the Rune app independent of model execution. Test the [delivery and recovery contract](docs/connectivity.md) on iPhone and Mac with a deterministic job, then the real Chief of Staff. Measure reconnect time separately from inference.
4. **Memory and scheduling.** Evaluate [Hindsight](https://hindsight.ai/oss/developer/api/memory-banks) with approved examples. Measure whether it improves relevance and preserves isolation. Core schedules reminder messages in the existing ledger. Check the runtime and ownership of each deadline before expanding the scope.
5. **Business proof.** Qualify a read-only lead batch. Preserve rejected records and reasons, reconcile all inputs and require evidence for recommendations. Measure accepted results per hour of owner review, tokens and actual buyer conversations. Keep external actions approval-bound.
6. **Distribution.** Document a reproducible installation, recovery, upgrade and rollback. Publish synthetic benchmarks and known failures. Decide on hosted accounts only after independent installations work.

## Decisions that keep the product small

- Hermes, Grok Bot, OpenBot and Rakazo inform the design. Hermes stays outside the execution path. Reuse upstream Codex capabilities before building alternatives. No new agent loop.
- The owner can use several devices. Another company runs another installation with separate storage, secrets, runtime state and memory. Team invitations, roles, shared hosting and billing are deferred.
- Introduce further specialists only when a real assignment needs one. Defer messaging integrations, visual workflow builders and a separate service for each bot.
- Keep instructions stable and short. Retrieve details on demand. Pass other bots the goal, constraints, evidence references and open question. Measure total and cached input, output, background calls and review time per accepted result.
- Company processes stay private. A deployment may use Linear for business decisions, GitHub for versioned workflows and Twenty for relationships. These services are optional for the public application.

## Release conditions

Before publishing a release, select a license and private vulnerability channel, review dependencies and scan for private data and secrets. Before using live business data, demonstrate access revocation, backup restoration on a fresh host, rollback and safe handling of uncertain external actions. Before hosted use, verify model access terms and isolation for each customer.

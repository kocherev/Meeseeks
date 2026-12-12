# Meeseeks project plan

**Decision · 12 December 2026** · Start with one Chief of Staff, one owner and one continuous conversation. Build a local Rust application directly on [Codex App Server](https://learn.chatgpt.com/docs/app-server).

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

**Next.** Test encrypted loopback connections and one-time pairing before any rollout. See the [next assignment](docs/NEXT.md).

## Build order

1. **Chief of Staff.** Prove Core v0.0.1 in the terminal. Keep test automation offline and run the live conversation as a separate check.
2. **Persistent execution.** Keep the core running independently of clients. Record requests, jobs and events. Verify that retrying after a lost acknowledgement returns the same job. Reconcile uncertain external effects before retrying.
3. **Connectivity.** Add authenticated device access with Tokio and Axum. Evaluate the existing Rune client and design system when available. Test the [delivery and recovery contract](docs/connectivity.md) on iPhone and Mac with a deterministic job, then the real Chief of Staff. Measure reconnect time separately from inference.
4. **Memory and scheduling.** Connect [Hindsight](https://hindsight.ai/oss/developer/api/memory-banks) for scoped recall. Verify relevance and isolation. Use one scheduler for recurring work. Check the pinned runtime before adding a timer. If needed, persist each intended run time and submit through the same request path as chat.
5. **Business proof.** Qualify a read-only lead batch. Preserve rejected records and reasons, reconcile all inputs and require evidence for recommendations. Measure accepted results per hour of owner review, tokens and actual buyer conversations. Keep external actions approval-bound.
6. **Distribution.** Document a reproducible installation, recovery, upgrade and rollback. Publish synthetic benchmarks and known failures. Decide on hosted accounts only after independent installations work.

## Decisions that keep the product small

- Hermes, Grok Bot, OpenBot and Rakazo inform the design. Hermes stays outside the execution path. Reuse upstream Codex capabilities before building alternatives. No new agent loop.
- The owner can use several devices. Another company runs another installation with separate storage, secrets, runtime state and memory. Team invitations, roles, shared hosting and billing are deferred.
- Introduce specialist bots only when a real assignment needs one. Defer messaging integrations, visual workflow builders and a separate service for each bot.
- Keep instructions stable and short. Retrieve details on demand. Pass other bots the goal, constraints, evidence references and open question. Measure total and cached input, output, background calls and review time per accepted result.
- Company processes stay private. A deployment may use Linear for business decisions, GitHub for versioned workflows and Twenty for relationships. These services are optional for the public application.

## Release conditions

Before publishing, select a license and private vulnerability channel, review dependencies and scan for private data and secrets. Before using live business data, demonstrate access revocation, backup restoration on a fresh host, rollback and safe handling of uncertain external actions. Before hosted use, verify model access terms and isolation for each customer.

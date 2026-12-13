# Meeseeks project plan

**Direction · 13 December 2026** · Talk to an agent in ordinary language. It can answer, ask for a missing detail or use an authorized tool. Chad is the default. A person can use Meeseeks for personal matters, for work or for both. No company setup, specialist or command syntax is required.

Core can [send reminders, run agent tasks and run approved scripts](docs/scheduling.md) in any agent’s chat. [Legacy reviews](docs/qualification.md) remain available for reference. The private pilot needs a separate [device check](docs/NEXT.md).

## What belongs where

| Owner | Responsibility |
| --- | --- |
| [Codex App Server](https://learn.chatgpt.com/docs/app-server) | Sign-in, conversation history, resume, turns, tool selection and calls, interruption and context management. Keep one agent loop. |
| Meeseeks Core | Identify the owner, agent and conversation. Check permissions at execution. Save actions, results, deadlines and delivery receipts. Recover after disconnects and restarts. |
| [Hindsight](https://hindsight.ai/oss/developer/api/memory-banks) | Find relevant approved memories across conversations. Use it as the only semantic memory service. Keep Codex cross-thread memory off. |
| Mac, iPhone and terminal | Send ordinary messages. Show one final reply, action status and recovery options. Let the owner inspect and change what the agent saved or scheduled. |

## Build order

1. **Complete · Retire the lead demo.** Core no longer runs `/qualify`. Keep old reports and history readable. Protect queued requests from accidental execution. No replacement workflow or bundled sales skill.
2. **Implemented locally · Let Codex act in an existing chat.** Use one private [MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) connection to Core. Start with reminders. “Remind me in ten minutes to stretch” must produce one saved reminder, one confirmation and one delivery after a restart. Keep timers independent of model availability. Use the same actions for follow-up changes and cancellation.
3. **Implemented locally · Run scheduled work in every agent’s chat.** Let a person ask for a one-time task or a recurring automation. At the deadline, the selected agent does the work and returns the result. A reminder still delivers saved text. An approved script can run without a model. Use the same clock, permissions, job history and delivery path for all agents. See [the execution plan](#scheduled-work).
4. **Make agents configurable.** Replace the [fixed pair](crates/device/src/agent.rs) with stable IDs and editable names, instructions and permissions. Preserve existing IDs, chats, drafts, jobs and alert destinations. Scope the thread, workspace and memory to the owner, agent and personal or shared space. Never reuse a personal thread for shared work. Prove a third agent can be added and renamed without changing product code.
5. **Use memory through conversation.** Let the owner ask an agent to remember, find, correct, share or forget a fact. Default to private. Sharing requires an explicit audience. Preserve existing shared notes within their original scope. Test conflicting facts for the same agent in two spaces and for two agents in one space.
6. **Let agents ask each other for help.** Either authorized agent can ask or reply. Link the request and reply in the existing job ledger. Send only the question and permitted context. A peer gains no access to the sender's history or permissions. Test cancellation, duplicate delivery, restart and limits on repeated exchanges. [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents) can handle temporary work within a turn. Named peers need their own persistent identity.

## Scheduled work

| Request | What runs when due | Evidence |
| --- | --- | --- |
| “Remind me to write a brief.” | Core delivers the saved message. | One message and no model call. |
| “Every Friday, write a brief from our latest discussion.” | The agent reads its current context and does the work. | One saved result in that chat, even with both apps closed. |
| “Run the approved inventory check every hour.” | Core runs a program the owner made available to that agent. | A result or a clear failure with no model call at execution. |

- Accept ordinary language in every chat. Preserve explicit times, time zones, intervals and five-field cron. Ask about missing details. Keep edit, list, pause, resume and cancel in the same conversation.
- Commit a due occurrence to the existing job queue with its next deadline. Keep one unfinished run per schedule. Coalesce missed ticks. Recheck access before execution. Stop queued work on pause or cancellation. Hold uncertain outcomes for inspection after interruption.
- Run agent tasks through Codex App Server. A scheduled turn cannot create another schedule. Run only owner-approved scripts. The model cannot supply shell code, arguments or a filesystem path. Keep script approval outside the chat and check it again before launch.
- Give the owner a way to avoid routine alerts when a check has no update. Surface failures. Preserve the run record. External data requires an actual authorized integration.
- Verify both agents with synthetic work. Test offline clients, clock changes, concurrent jobs, cancellation, access loss, crash recovery and backup restore. See [the verification plan](docs/NEXT.md).

**Local proof.** The [schedule tests](crates/meeseeks/tests/automations.rs) cover old grants, waiting jobs, changed instructions and missed deadlines. The [service checks](crates/meeseeks/tests/support/reminders.rs) use both agents and restart Core without Codex to run an approved program. The [restore drill](ops/drill) keeps all three kinds of work paused. For a private pilot, verify format 7 and both clients before enabling schedules. Scripts are optional and start disabled.

### Decisions from existing implementations

- [T3 Code](https://github.com/pingdotgg/t3code/blob/6d955515f37eb81fcc514c4ea6734581c41d80ff/apps/server/src/scheduledTasks/ScheduledTaskService.test.ts#L1108) tests pause during dispatch. Cover jobs already waiting for the agent. Check that other work still runs after an [interrupted turn](https://github.com/pingdotgg/t3code/issues/51017).
- [Goose](https://github.com/aaif-goose/goose/blob/b87aff279222ebf269f228651120043023c749bf/crates/goose/src/agents/schedule_tool.rs#L89) exposes schedule controls together. Keep ours on one private tool. A [duplicate cron report](https://github.com/aaif-goose/goose/issues/11695) shows why each occurrence needs a durable ID and one service must own the clock.
- [Hermes](https://github.com/NousResearch/hermes-agent/blob/main/cron/scheduler.py) skips agent startup for script jobs. Keep that property. Test [delivery after a restart](https://github.com/NousResearch/hermes-agent/issues/168110) from the saved result.

These are design references. Keep our Rust runtime, Jiff, Turso and existing worker per agent. No extra scheduler service or business-specific workflow.

## Reuse for the first tool

Keep the existing Rust scheduler, Jiff time zones, Turso transactions and delivery loop. Codex can choose a tool in the current turn. Use the [Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk/blob/0bc8613e84cdab13a6b3f76621a5dcfed876a271/examples/servers/src/counter_stdio.rs) for the local connection. Keep tool permissions, validation and receipts inside Core. Add no scheduler service, intent classifier or model call at delivery.

- [T3 Code](https://github.com/pingdotgg/t3code/blob/6d955515f37eb81fcc514c4ea6734581c41d80ff/apps/server/src/mcp/OrchestratorMcpService.ts#L2688) scopes calls to a session. Adapt its [restart cases](https://github.com/pingdotgg/t3code/blob/6d955515f37eb81fcc514c4ea6734581c41d80ff/apps/server/src/scheduledTasks/ScheduledTaskService.test.ts#L338) to the existing job ledger.
- [Goose](https://github.com/aaif-goose/goose/blob/b87aff279222ebf269f228651120043023c749bf/crates/goose/src/agents/schedule_tool.rs) separates tool arguments from scheduling. Share the same reminder operations with older clients.
- [Pi](https://github.com/earendil-works/pi/blob/fa1dfe54714cb1f59a5d53d2fc84cbf3d9735e00/packages/coding-agent/examples/extensions/todo.ts#L136) groups related actions under a small tool. Keep the model input small and store the authoritative state in Core.

## Findings from the first tool

- On Codex CLI 0.177.3, adding an experimental dynamic tool on resume left an existing chat without it. The private MCP server worked on both new and resumed threads. It uses the same Rust executable over local pipes. A sidecar runs for each open agent runtime.
- The default approval behavior blocked a real write with interactive prompts disabled. Use the [per-tool setting](https://learn.chatgpt.com/docs/config-file/config-reference) only for the verified local reminder tool. Core checks permission again on every call.
- A resumed model remembered an earlier refusal and tried to sleep for ten minutes. Disable the sleep tool. Send a [developer message](https://learn.chatgpt.com/docs/app-server) when the saved capabilities change. Store a digest so a restart with the same policy adds no extra context.
- Tool calls are part of a normal Codex turn. That turn can require several model requests. A due message needs no model, active app or connection to Hindsight.

## Memory and cost

Keep the [approved notes](docs/memory.md) and their access rules, revisions and deletion records in Core. Hindsight ranks candidates. Core checks each returned ID against current access and approved text before use. This preserves exact local lookup during an outage. Storing the only copy remotely would require a different recovery and deletion design.

Offer scoped [recall](https://hindsight.ai/oss/developer/api/recall) in the current turn. Keep the existing search consent until the owner opts into conversational lookup. Send the smallest useful query and cap the results. Skip retrieval when the current conversation is sufficient. Never export whole chats. Treat recalled material as data. A correction must block stale results immediately. Explain separately what remains in prior chats, backups and remote copies.

Use [skills](https://learn.chatgpt.com/docs/build-skills) for optional, reusable methods that an owner installs or approves. Load relevant instructions on demand. A skill cannot grant access. Measure model calls, tokens, time to a confirmed result and errors against the same prompts before adding another model pass or removing an existing check.

## Limits

Keep [connectivity and recovery](docs/connectivity.md) as release checks for every step. Preserve queued work and reconcile uncertain effects before any retry. Keep one owner per installation. Defer business workflows, shared hosting, billing and public distribution. Before release, check licensing, private dependencies, data isolation, restore, rollback and access revocation.

<details>
<summary>Earlier pilot milestones and evidence · v0.0.1 to v0.0.8</summary>

These sections describe earlier builds. The build order above supersedes their product direction.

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

</details>

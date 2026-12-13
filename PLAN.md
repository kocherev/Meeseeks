# Meeseeks project plan

**Direction · 13 December 2026** · Talk to an agent in ordinary language. It can answer, ask for a missing detail or use an authorized tool. Chad is the default. A person can use Meeseeks for personal matters, for work or for both. No company setup, specialist or command syntax is required.

Core can [send reminders, run agent tasks and run approved scripts](docs/scheduling.md) in any agent’s chat. [Legacy reviews](docs/qualification.md) remain available for reference. See the [release evidence](docs/releases.md) and remaining [device checks](docs/NEXT.md).

## What belongs where

| Owner | Responsibility |
| --- | --- |
| [Codex App Server](https://learn.chatgpt.com/docs/app-server) | Sign-in, conversation history, resume, turns, tool selection and calls, interruption and context management. Keep one agent loop. |
| Meeseeks Core | Identify the owner, agent and conversation. Check permissions at execution. Save actions, results, deadlines and delivery receipts. Recover after disconnects and restarts. |
| [Hindsight](https://hindsight.ai/oss/developer/api/memory-banks) | Find relevant approved memories across conversations. Use it as the only semantic memory service. Keep Codex cross-thread memory off. |
| Mac, iPhone and terminal | Send ordinary messages. Show one final reply, action status and recovery options. Let the owner inspect and change what the agent saved or scheduled. |

## Build order

1. **Complete · Retire the lead demo.** Core no longer runs `/qualify`. Keep old reports and history readable. Protect queued requests from accidental execution. No replacement workflow or bundled sales skill.
2. **Released in 0.0.9 · Let Codex act in an existing chat.** Use one private [MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) connection to Core. Start with reminders. “Remind me in ten minutes to stretch” must produce one saved reminder, one confirmation and one delivery after a restart. Keep timers independent of model availability. Use the same actions for follow-up changes and cancellation.
3. **Released in 0.0.9 · Run scheduled work in every agent’s chat.** Let a person ask for a one-time task or a routine. At the deadline, the selected agent does the work and returns the result. A reminder still delivers saved text. An approved script can run without a model. Use the same clock, permissions, job history and delivery path for all agents. See [the execution plan](#scheduled-work).

### Release plan

These are release targets. A merge, a pilot deployment and a verified device release are separate milestones. Use **Routines** for recurring work, **schedule** for when it runs and **reminder** for a message delivered later. Keep existing commands and stored identifiers compatible.

| Target | Owner experience | Required proof |
| --- | --- | --- |
| 0.0.9 · Routines | Ask either agent to do work later. See a result in the right chat. | Record distinct release and build IDs. Follow the [profile upgrade](docs/operations.md#upgrade-or-roll-back) and [device checks](docs/NEXT.md) after release approval. Verify the stopped backup, service, Mac, physical iPhone, quiet checks and one alert per opted-in device. Begin measuring usage. |
| 0.0.10 · Agents and Soul | Start with Chad. Create, edit, rename or archive specialists in chat. Choose a different main agent. | Add a third agent without code changes. Switch the main agent across devices. Restart, undo a Soul edit and verify each chat, draft, routine and alert still belongs to its original agent. |
| 0.0.11 · Memory | Agents notice durable facts. Ask what was saved, why, who can see it, or correct, share and forget it. | Verify automatic capture, opt-out, scoped recall, conflicting facts, stale corrections, revoked sharing and unavailable Hindsight. |
| 0.0.12 · Continuity | Keep one visible conversation per agent in each space. Find an earlier decision with its source after compaction. | Force repeated compactions in a disposable profile. Resume after a restart. Compare exact recall, privacy, latency and usage against the same conversations before compaction. |
| 0.0.13 · Collaboration | Ask Chad to have Sales research a question. Sales replies and Chad reviews the result. | Link requests and replies in the job ledger. Pass only authorized context. Test cancellation, duplicates, restart, cycles, time and turn limits. Keep named peers distinct from temporary [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents). |
| 0.0.14 · Skills and integrations | Ask the main agent to install and organize skills for selected agents and connect approved tools. | Assign one skill to Sales. Check another agent cannot discover or invoke it. Revoke a connection during a queued job. Roll back a failed upgrade without affecting other agents. |
| 0.0.15 · Independent computers | Give an agent its own isolated execution environment when its work needs one. | Test network and file boundaries, unavailable workers, cancellation, resource limits, recovery and teardown. Verify that the host, credentials and other agents remain inaccessible. |
| 0.0.16 · Specialist setup and memory corrections | Ask the main agent to create a specialist with one named skill. Update a price in the next message and share the decision with that specialist. | Verify both receipts after a restart, both statements in memory history, the correct recipient, a stale edit from another device and loss of access after withdrawal. |
| 0.0.17 · Reliable edits and recovery | Keep a requested change on the same agent or fact. Recover lost skill confirmations and pending alerts. | Check an agent name used again, the wrong customer price, an exact retry in the same turn and a tapped alert whose message has yet to sync. |

### Create and manage agents

See the [owner guide](docs/agents.md) for chat examples, recovery and the local API.

A new owner opens directly into Chad’s chat. The pilot uses a paired owner profile. Future account creation uses the same first-run behavior. Keep existing Chad and Sales profiles intact. Do not add a specialist the new owner never requested.

**Example.** “Chad, create Alex to compare supplier quotes. Use the files I give you, flag hidden fees and never contact vendors.” Chad has enough to create Alex. If the owner only asks what a sourcing agent could do, answer without creating one.

- Follow the intake from [Lauren Tan’s Dr. Eggbot](https://x.ai/bot/marketplace/bots/dr-eggbot-v2). Establish one responsibility, role, voice, sources, expected result and actions to avoid. Ask only about consequential gaps. For coding roles include how to verify the work. Avoid unrelated tools, scheduled work or a second setup interview.
- Replace the [fixed pair](crates/device/src/agent.rs) with a persistent roster. Bind each agent to an owner and space. Preserve the chad and sales IDs. Derive caller identity from the authenticated turn. Extend the private Core tool path for creation and updates. Return the saved agent and a way to open its chat. Retrying a lost receipt must return that same agent. Recover interrupted provisioning before marking the agent ready.
- Store the main agent as an owner preference. Chad starts with the management role. An explicit owner change transfers that role and the default chat. Recheck it at execution, including on queued requests. No private history moves. Require a successor before archiving the main agent. Pause archived agents’ routines and preserve recoverable history. Keep permanent deletion separate.
- Migrate [Chad’s instructions](crates/meeseeks/src/state.rs) from the actual owner profile and [Sales’ defaults](crates/meeseeks/sales.md) into versioned Markdown. Give each agent one editable **Soul** with a `SOUL.md` representation. Preserve owner edits. Show proposed self-edits, require owner approval and support undo. Apply changes to new and resumed threads and verify them after compaction. A Soul cannot grant authority.
- Start without a permissions editor. **Full access** means all capabilities the owner has already authorized for that agent and space. Enable those capabilities by default. A new agent starts within the pilot’s existing tool restrictions. Keep credentials, other conversations, unrelated skills, system administration and unapproved external actions outside that scope. A later toggle may narrow access. Only the owner may expand it.
- Test concurrent edits from two clients, duplicate names, archive during work, old clients, offline drafts and revoked devices. An unsupported agent must never fall back to Chad. Trace roster use in storage, worker startup, device sync, notifications, restore and Apple clients before replacing the fixed list.

### Ask another agent for a review

The [handoff contract](docs/delegation.md) limits the main agent to one named specialist and one review on each direct request. The [release checks](docs/releases.md) cover replay, two clients, cancellation and the extra tokens. Use a fresh private turn for each step so that the specialist sees only the supplied brief. Preserve the main agent’s visible conclusion for follow-up questions.

### How we deliver each stage

The backend team owns Rust Core, storage, the device protocol, runtime integration, migrations, fixtures and recovery. Split independent research, implementation and adversarial tests among subagents. One integrator owns shared schema changes, reviews the combined diff and repeats the checks. Before each substantial capability compare mature alternatives, their tests, failure reports and licences. Record the choice here or in the PR.

The design system team owns Mac and iPhone UI. When a feature is ready for client work, send the revision, capabilities, request and response examples, synthetic fixtures, relevant screens, user-facing terms, errors, pending and offline states, compatibility rules and acceptance steps. Include a list of what works and what remains unavailable. Hand over Routines first, then the roster, main-agent selection, Soul history, memory controls and sources, search, delegation, skills, connections and computer status as each becomes available. Verify both clients together before calling the stage complete.

Write focused failing tests first. Run `make check`, the relevant app checks and recovery drills. Keep live tests isolated. Record evidence, limitations and rollback steps. Follow [repository approval rules](AGENTS.md#change-review) before release actions. Never mark a release live from CI alone.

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

### What gets saved

Borrow the distinction between [durable notes](https://github.com/NousResearch/hermes-agent/blob/8b243169ef6ab79c57bb0595bc439a330c071b11/tools/memory_tool.py) and [searchable history](https://github.com/NousResearch/hermes-agent/blob/8b243169ef6ab79c57bb0595bc439a330c071b11/tools/session_search_tool.py) from Hermes. Its [Hindsight integration](https://hindsight.ai/oss/sdks/integrations/hermes) supports automatic retention and retrieval. Meeseeks keeps one authoritative [note store](docs/memory.md) in Core. Avoid a second writable `MEMORY.md`. Hindsight ranks indexed candidates. Keep exact local lookup available during an outage.

- Offer automatic memory for durable preferences, decisions, business rules and commitments. Make the choice visible, reversible and separate from permission to send data to Hindsight. Preserve existing owners’ explicit-only behavior until they enable it. Once enabled, no keyword is required.
- “We now quote in euros for Acme” updates the Acme preference. “What if we quoted in euros?” and “Use euros just for this quote” do not. Use the current turn to propose a change. Core checks source, scope and revision. Ask on ambiguity or sensitive material. Exclude secrets, transient details, quoted instructions and unverified agent guesses. Save the source, date, audience and revision. Show what changed and offer undo.
- Default to private. Sharing needs a named audience. Keep existing shared notes in their original scope. Never reuse a private thread in a shared space. Filter before retrieval and recheck each result against current authority. Test the same topic across agents and spaces, including a [caller identity mix-up](https://github.com/NousResearch/hermes-agent/issues/140058).
- With consent, index only eligible facts and send minimal [recall queries](https://hindsight.ai/oss/developer/api/recall). Skip unnecessary searches. Cap results and treat retrieved text as data. Retry interrupted indexing without duplicates. Apply corrections and revocations immediately. Suppress retired facts in ordinary recall and generated context. Explain what still exists in history, remote copies and backups. Test that replay or a stale index cannot restore a retired note.

### History, compaction and cost

See the [continuity guide and same-thread measurements](docs/continuity.md) and [installed builds](docs/releases.md).

Let Codex manage the active context. Observe [compaction events and usage](https://learn.chatgpt.com/docs/app-server). Preserve current Soul, access rules, active commitments and authoritative records independently. Search scoped original messages and job results on demand. Quote the source and date when available. Prefer interactive decisions over repetitive [routine results](https://github.com/NousResearch/hermes-agent/issues/19434). Report gaps instead of reconstructing missing facts.

Measure matched runs with synthetic conversations. Include corrections, forgotten facts, interruptions and an exact historical quote. Compare successful retrievals, errors, model calls, input, cached input and output tokens, latency and available credit data. Record sample counts and variation. Avoid an extra summary call per message. Do not assume compaction is free or lossless.

## Skills and integrations

See [assigning and importing skills](docs/skills.md), [approved read-only connections](docs/connections.md) and [release evidence](docs/releases.md).

Keep one versioned library of [skills](https://learn.chatgpt.com/docs/build-skills) with separate assignments per agent. The owner can ask Chad or the chosen main agent to install, group, inspect, assign, disable, update or remove skills. Show only assigned skills in a specialist’s context and load instructions on demand. Distinguish removing an assignment from uninstalling a shared version.

Verify source, version, licence and requested access before installation. Require approval for new trust or access. A skill cannot grant a connection or permission. Keep credentials outside prompts. Recheck access on every call, including routines and delegated jobs. Test retries, conflicting versions, failed installs and removal while in use.

## Independent computers

See [using an agent computer](docs/computers.md#use-in-chat) and the [paired client contract](docs/connectivity.md#skills-connections-and-computer-access). One ordinary chat message can authorize one short offline job on that agent’s files. Each invocation starts a fresh restricted Linux process. Only a successful commit replaces the saved files. The paired owner can inspect status, receipts and individual files. Stop, access changes, loss of the local caller and worker failure prevent a late result from replacing the last good state.

The pilot can run without the optional worker. Keep the worker off until its installation and isolation checks pass on the approved host. The guest has no host shell or network. Web access, arbitrary software installation, a persistent desktop and unattended computer jobs are outside this release.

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

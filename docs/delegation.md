# Ask a specialist

In a chat with the current main agent, send one self-contained request. Include the
specialist’s display name and every fact they need.

> Ask Sales to compare the Vela quote of $20 with two $12 charges.

The shared brief is “compare the Vela quote of $20 with two $12 charges.” The main agent
first confirms the queue receipt. Sales answers once and the main agent reviews that
answer once. The two extra turns can use model credits. Both use the assigned
agent’s current name, role and Soul in a fresh read-only, temporary thread. Neither
gets tools, private chats, saved notes or attachments. They cannot research the web,
contact anyone or start more work.

## Request and result

- Use `Ask NAME to …`, `Ask NAME: …`, `Have NAME …` or `Delegate to NAME: …`.
  Direct questions such as “Ask Sales whether the quote includes tax” also work.
  An optional opening such as “Chad, could you please” is fine. Use one line
  and a brief of 1 to 4,096 UTF-8 bytes. Leave out examples, quotations,
  conditions, additional requests and private asides. Core declines ambiguous
  names, archived agents and self-delegation.
- Each job has its own number. The owner sees a source message, a specialist
  job in the specialist’s chat and a review in the original chat. Core shows
  “Specialist request for message #42” and “Review for message #42” in place of
  internal prompts. It publishes only finished answers. Eligible devices get an
  alert for the final review or a running job that fails. Intermediate successes
  and explicit stops stay quiet.
- For “What was the Vela conclusion?” the main agent can search its own
  history and cite the completed review by number and date. A history result with
  `origin: "review"` contains the visible review text only. The original specialist
  reply and the internal prompts stay out of history search and direct reads.
  A withdrawal covering the source also hides the review. The owner’s device
  history still contains the original jobs.

With the service running, inspect the returned job numbers, for example 42, 43
and 47. Other conversations can add jobs between steps.

```sh
meeseeks submit --id vela-quote 'Ask Sales to compare the Vela quote of $20 with two $12 charges.'
meeseeks jobs
meeseeks job 42
meeseeks wait 47
```

To stop while work is pending, use `meeseeks cancel 42` or the paired-device
request `{"op":"cancel","id":42}`. Any linked number stops the unfinished work.
Completed answers stay visible. An active stop returns `{"id":42,"stopping":true}`.
Read the job again for its final state. A new attempt needs a new owner request.

## Access and recovery

1. Core advertises context version 3. At composition, the device pins
   `agent_tools: 2` and `context: {"version":3,"roster_revision":7}` for a new
   plain-text chat with the known main agent on roster revision 7. Memory
   capture has its own separate revision. Earlier messages keep their original
   grants. Unsynced messages wait when the server lacks their context version.
   A changed roster removes delegation permission from a queued message.
2. Only the private main-agent MCP tool accepts
   `mcp__meeseeks__delegate({"agent":"Sales"})`. A stable ID also works.
   The model cannot supply a brief. Core verifies the live thread, turn,
   original device, owner grant, name and roster against the stored owner
   message. Specialists, routines, standalone chats and paired-device API
   callers cannot invoke the tool directly.
3. The receipt `{"source":42,"peer":43,"due":1800000000000}` uses an absolute
   deadline in Unix milliseconds. Retries keep that receipt and deadline. A
   peer job `delegation:peer:42` waits for successful completion of message 42.
   Saving its answer and creating `delegation:review:42` form one transaction.
   Each result must fit 16 KiB including its trailing newline.
4. The whole chain has ten minutes from the receipt, including queue time.
   Unpairing the original device or editing the roster stops active work.
   Cancel before archiving a busy agent. On restart Core resumes eligible
   queued work and marks uncertain or expired turns for attention. It never
   resends a running turn automatically.

## Basis and checks

[Hermes Agent’s child interruption](https://github.com/NousResearch/hermes-agent/blob/851cb2d820cf1f10bc976b6d906947e709ed6249/agent/subagents/spawn.py#L388),
[retry tests](https://github.com/NousResearch/hermes-agent/blob/851cb2d820cf1f10bc976b6d906947e709ed6249/tests/agent/subagents/test_async_delegation_requeue.py)
and [timeout report](https://github.com/NousResearch/hermes-agent/issues/105628)
informed the single deadline and linked cancellation.
[Deep Agents’ context selection](https://github.com/langchain-ai/deepagents/blob/b07213c12789e57092e9cfe02e9dc3155664d5eb/libs/deepagents/deepagents/middleware/subagents.py#L918-L935),
[reply tests](https://github.com/langchain-ai/deepagents/blob/b07213c12789e57092e9cfe02e9dc3155664d5eb/libs/deepagents/tests/unit_tests/test_subagents.py#L162)
and [checkpoint report](https://github.com/langchain-ai/deepagents/issues/573)
informed the separate, durable job records. Both implementations use the MIT
license ([Hermes](https://github.com/NousResearch/hermes-agent/blob/851cb2d820cf1f10bc976b6d906947e709ed6249/LICENSE),
[Deep Agents](https://github.com/langchain-ai/deepagents/blob/b07213c12789e57092e9cfe02e9dc3155664d5eb/LICENSE)).
Core uses the existing Rust ledger and workers. This limits each request to one
specialist and one review without copying private chat context or adding a second scheduler.

Run `cargo test --locked -p meeseeks --test delegation --test history --test restart`
and `cargo test --locked -p meeseeks-device --test context`. The restart fixture
uses synthetic profiles, the real service and MCP bridge, and a fake Codex server.
It checks private data boundaries, receipts, edits, stops, timeouts, recovery
and follow-ups. Use a separate authorized live check to measure model behavior,
credits and device delivery.

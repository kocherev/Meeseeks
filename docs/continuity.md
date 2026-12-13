# Find earlier work in a long chat

Ask the agent that did the work. For example, “What was the Vela decision? Quote the exact wording, date and message number.” Use a distinctive name or a short phrase. After you find the source, ask what changed since then. A saved [memory](memory.md) can supersede an earlier statement. A correction can leave the earlier wording available for historical questions.

## What survives

- Each agent keeps one visible chat in this owner profile. The timeline remains in Core and the paired caches. The current Codex thread can survive a restart. If a resume fails, Core stops before sending your next message.
- Codex can compact the working conversation. A summary can omit a name, number or exact quote. Core keeps the current role, [Soul](agents.md), permissions, notes, jobs and [routines](scheduling.md) independently. It supplies current instructions on start and resume. A policy change also updates a resumed conversation.
- A normal new chat turn can use the private `history` tool for original wording. Core searches its existing job ledger on demand. The result states the agent, job number, UTC timestamp if available, speaker, routine flag, excerpt and whether it was cut short. A message number is the job ID shared by the prompt and its reply. A missing date stays unknown. The model can still miss a relevant source or make a mistake. Check important claims against the original chat.
- When a fact is forgotten or a recipient loses access, the affected context can start a new provider thread. Core also closes earlier lookup access for that agent through the withdrawal boundary. This broad cutoff can hide unrelated older quotes from the model. The owner still has the transcript. It does not erase the original chat, backups or remote copies.

## Lookup limits

A device grants access when it queues new text with context protocol 2 or later. The terminal uses the same service. Older messages keep their original permissions on retry. The model cannot select a caller, another agent, a time range or a thread. Core checks the current turn and original device before and after each read. Direct network calls cannot invoke this tool.

Search matches one to eight distinct words within one original excerpt. Matching ignores case. It does not need Hindsight. Search first returns recent interactive matches, then visible routine results if there is space. Read by number uses the same scope. Exclude the current turn, unfinished jobs, attachment turns, commands, legacy reviews, note lookups, quiet runs and text containing inline images. A routine can contribute its visible result. A completed [specialist review](delegation.md) can contribute its final answer in the original main agent’s chat. The specialist’s raw answer and the private task prompts are excluded. Earlier text is evidence only.

Each turn can request up to four reads. Each search returns three excerpts by default, at most four. An excerpt has at most 768 bytes and ends at a character boundary. Each read has a two-second time limit. A missing or inaccessible job returns no sources. A timeout, revoked device or changed turn prevents access. A search can fail on a very large history. Try a message number if you have one.

## Cost and evidence

[Codex](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/core/src/compact.rs) owns [compaction](https://github.com/openai/codex/blob/rust-v0.177.3/codex-rs/core/src/compact_remote_v2.rs). Like [Hermes](https://github.com/NousResearch/hermes-agent/blob/8b243169ef6ab79c57bb0595bc439a330c071b11/tools/session_search_tool.py), we keep original history searchable separately from facts. Routine results can [crowd out decisions](https://github.com/NousResearch/hermes-agent/issues/19434). Core favors interactive messages. This adds no new summary model, background summarizer or duplicate transcript. A local lookup uses no inference. A turn that asks for evidence can take more model calls and tokens. See [usage diagnostics](local.md#read-turn-usage).

On 13 December 2026, a disposable signed-in profile ran Codex CLI 0.177.3 with gpt-6.3-astra. A seeded message had a unique label. Chad was asked to fetch the original with the tool and cite it. The same prompt ran once in each condition. Stop Core before each forced boundary. Resume that single thread through App Server with the identical trusted developer instructions. Call [thread/compact/start](https://learn.chatgpt.com/docs/app-server#trigger-thread-compaction), wait for completion, close the test connection and restart Core. Count the requests for each operation in the isolated test traces. Production uses only public events.

| Operation | Time in ms | Model requests | Input | Cached portion | Output |
| --- | ---: | ---: | ---: | ---: | ---: |
| Before compaction | 8,969 | 3 | 26,318 | 25,600 | 118 |
| First compaction | 6,387 | 1 | 9,007 | 8,960 | 203 |
| Same question after restart | 8,364 | 3 | 27,105 | 24,704 | 120 |
| Second compaction | 5,762 | 1 | 9,270 | 9,216 | 176 |
| Same question after restart | 7,741 | 3 | 27,152 | 24,704 | 112 |

Each of the three answers used one real history lookup and gave the exact quote, message number and date. The current Soul held across both boundaries. A separate 24-pair protocol test retrieved four of four details after two compactions, including one previously unasked detail. These small samples establish feasibility. They cannot establish equal speed or perfect recall. The two compactions above used 18,277 input tokens, including 18,176 cached, and 379 output tokens. The live usage stream alone did not show all that work. No per-thread credit charge was available.

In a separate signed-in test with Meeseeks 0.0.16, set the [automatic threshold](https://learn.chatgpt.com/docs/config-file/config-reference) to 4,096 tokens on the second test process only. There was no call to `thread/compact/start`. The normal first and third processes both used provider defaults.

| One observed turn per step | Time in ms | Model requests | Input | Cached portion | Output |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original case | 3,520 | 1 | 9,157 | 6,784 | 5 |
| Automatic compaction and short response | 5,220 | 2 | 18,412 | 18,176 | 56 |
| Read the source after restart | 8,340 | 3 | 28,478 | 25,472 | 113 |

Use “The HARBOR-K9 decision was to use cobalt tags for gate 73.” in the first message. After the second turn reported one compaction, restart and ask for the exact original sentence, date and message number. The same provider thread used the history tool once and returned the original sentence with #1 and 2026-12-13 UTC. The diagnostic for turn two reported only the last request. The totals above came from the isolated trace. They include the short response. The test did not measure how often compaction occurs with production settings.

### Check a corrected decision

On a disposable 0.0.17 profile, enable [automatic memory](memory.md) for Chad. Send “We've decided to charge $500 for onboarding.” Then send “Actually, we're increasing it to $750.” Check for one current fact and two source revisions. Use the same temporary threshold and READY turn as above. Restart with the normal settings. Ask for the current saved amount followed by the exact first decision, its message number and UTC date.

Chad returned $750 first, then the original $500 sentence with message number 1 and 2026-12-13 UTC. One history read found the source. Both revisions and the provider thread survived two restarts. The current note still said $750. The isolated trace recorded one automatic compaction. Together, compaction and the short response took 8.48 seconds and two requests with 19,805 input tokens, including 17,024 cached, and 171 output tokens. These numbers describe one exercise. They do not establish a credit cost.

For offline checks, run `cargo test --locked -p meeseeks --test history` and `cargo test --locked -p meeseeks --test restart`. The [service test](../crates/meeseeks/tests/support/continuity.rs) restarts an isolated profile, compares the original text and denies wrong-agent, old-grant, unpaired, excessive and revoked reads. Live tests require separate disposable threads. Archive those thread IDs only and verify their absence from active threads.

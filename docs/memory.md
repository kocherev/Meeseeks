# Approved notes

The owner can give Chad and Sales a few facts to use across conversations. Use `company` for a shared decision. Use an agent ID such as `chad` or `sales` for a fact specific to that role. Chat, reactions and model output never approve a note.

## Save a decision

Start [Core](local.md#attached-terminal). Run the commands on the server as the owner. These examples use fictional data.

```sh
m=target/debug/meeseeks
printf '%s\n' 'Our target market is Florida.' | "$m" memory set company target-market
printf '%s\n' 'Our sales review is on Tuesday.' | "$m" memory set sales sales-review
"$m" memory list company
"$m" memory recall sales 'When is the sales review for our target market?'
```

Ask that same question in Sales. The app and the terminal use the same selection rules. Chad can use the target market. His chat cannot retrieve the Sales review note. The `recall` command previews the current selection without starting a model turn.

Choose a topic of 2–48 UTF-8 bytes. Use lowercase letters or digits. Join words with a hyphen. A note is a single line of up to 512 bytes. Supply the content through standard input. Avoid shell history when you enter private information.

## Change or retire a decision

Check the version in `memory list`. Supply it when you change or retire a note.

```sh
printf '%s\n' 'Our target market is Georgia.' | "$m" memory set company target-market 1
"$m" memory retire company target-market 2
```

An exact retry returns the same revision. A delayed edit cannot replace a newer decision. A retired key keeps its revision and has no active text. Use that revision to set a new value. Retirement stops future retrieval. It cannot erase facts already in a chat, device cache or backup. Review restored notes before reopening an older backup.

## Private memory in Core

The [Notebook API](../crates/meeseeks/src/memory/changes.rs) keeps a revision history in the profile database. The commands above still work. Automatic proposals and named sharing require a service or client that uses the new API. Opening an older installation imports each current revision once, leaves unknown dates and sources blank and keeps automatic capture off.

Each agent has its own capture setting. Enabling it allows proposals for durable preferences, decisions, business rules and commitments. It grants no access to Hindsight. The service must verify the source message, its agent, and any named recipient against the active profile. It supplies the job, date and permission version from that request. Core rejects an automatic write if permission changed before the write, including after an off/on cycle.

| Operation | Effect |
| --- | --- |
| Save | Create a private fact. Saving a previously forgotten topic requires an explicit request with its current revision. |
| Correct | Replace the current text. The new revision starts private. |
| Share | Give one named agent local access to this fact. The recipient gets the text, topic, source agent and version. Source excerpts, older versions and search banks stay private. |
| Unshare | Remove the named agent. To restore access, share again explicitly. |
| Undo | Reverse the latest save, correction or share in a new revision. Undoing a correction keeps the restored text private. |
| Forget | Revoke access and clear the note text and source excerpts from the current record and earlier revisions. Undo cannot restore them. |

The originating agent’s history records the reason, source job and date when known, audience and revision. A verified source excerpt can contain one line of up to 160 UTF-8 bytes. Core keeps a receipt without note text so retrying a request after a disconnect cannot overwrite a correction or revive a forgotten note. Forgetting leaves the topic and audit metadata. It cannot remove copies from prior messages, backups, Hindsight or other providers.

Each change creates a new document ID. A pending result must still match the current selection before it is shown. Edits and sharing changes invalidate old index approvals. Only the owner can approve a new revision for indexing.

## How selection works

- Core looks for the complete topic in the current message. Case, spaces and punctuation can change. The topic `target-market` matches “target market” and does not match “target markets”.
- For the same topic, the agent’s own note takes priority, followed by a named share and then a company note. Only one agent can share a given topic with the same recipient at a time. Retiring an override restores the next eligible fact. Longer matches come first. Ties follow the order of the question.
- Core selects up to three notes. The context it adds, including the JSON and instructions, fits in 1,536 bytes. A note that cannot fit is skipped. Without a match, the model gets the original message.
- [Archived reviews](qualification.md) never trigger memory searches.
- The service keeps approved notes in the profile database. Notes have no device API. A reply can quote a fact, and every paired device can read both chat histories. Use separate installations for different owners. Never store passwords or credentials here.

Run `cargo test --locked -p meeseeks --test memory --test memory_changes` for selection, permission changes, failed writes, replay and restart. The restart test checks both agents and device access. The [restore drill](operations.md) compares each set of notes after an encrypted restore.

## Ask for a note in chat

Send `/recall target market` in either chat. Use one line of up to 512 bytes without attachments. A reply says which sources Core checked. If no approved note fits, edit the question and try the exact topic. Core skips the model when no note matches. The question and reply stay in the selected conversation.

When notes match, Codex uses one temporary turn to select those that directly answer the question. This also applies to local searches and Hindsight outages. A parking location alone cannot answer a question about parking fees. Core rechecks current versions and shows only approved text, scope, topic and version. Missing details, invalid selections or changed notes leave the answer empty. The check stays out of the agent’s ongoing Codex conversation.

## Optional Hindsight search

The default setup works offline for note selection. Chat answers still need Codex. Ordinary messages, lead batches and the owner’s `memory recall` preview never query Hindsight.

For broader matches, use a trusted local Hindsight installation or a [restricted private relay](hindsight-gate.md). Check which providers the installation sends data to before you enable it. Store the configuration outside the profile in a private file owned by the service user with mode `0600`. Set `MEESEEKS_HINDSIGHT_CONFIG` to its absolute path in the service environment before starting Core.

```json
{"url":"http://127.0.0.1:8888","chat_queries":false}
```

For a direct connection use a numeric loopback address with a port. For a private relay use the Unix socket path described in the [setup guide](hindsight-gate.md). If the service requires a bearer token, add a `token` field to that file. Never commit it or put it in the profile. An invalid configuration leaves local search available. Keep the local port and account dedicated to this installation. Replacing the service behind the same address and credential is invisible to Core.

On a dedicated [Hindsight 1.3.0 server](https://hindsight.ai/oss/developer/configuration), `HINDSIGHT_API_LLM_PROVIDER=none` stores notes as chunks without generating facts or observations. Review the separate embedding and reranking providers. This setting affects every bank on that server.

1. Inspect the exact revision with `meeseeks memory list company`. The following example assumes version 1 is active.
2. Run `meeseeks memory index company target-market 1` to [send that revision](https://hindsight.ai/oss/developer/api/retain). A confirmed retry does no network work. If the acknowledgement is lost, check the index before retrying. Core reuses the document ID.
3. Run `meeseeks memory search sales 'Which state do we serve?'` to [search](https://hindsight.ai/oss/developer/api/recall) without a model turn. The result includes the source. Separate banks hold each agent’s notes and the company’s notes.
4. Set `chat_queries` to `true` only if every paired device may send explicit `/recall` questions to this installation. Restart Core to apply the setting. Old clients and messages queued before the feature stay local. A retry cannot grant a search permission that the original receipt lacked.

Core skips banks with no eligible notes for this agent. It keeps exact topic matches first. For each bank it checks the returned IDs against current, confirmed local text. It alternates the eligible results, starting with the agent, so shared decisions have room too. Remote prose, other roles, old versions and overridden company notes cannot fill the three slots. If either search fails or reaches its one-second deadline, Core returns local matches without waiting for the other bank. Changing the URL or token requires fresh indexing for that destination.

The owner's `memory search` command previews the candidates without this model check. Use it to inspect the ranking separately from the final reply.

Editing or retiring a note blocks retrieval of the old revision. It does not delete copies in Hindsight, connected providers, earlier chats or backups. Manage those separately. Keep indexing disabled on restored test copies.

The offline tests run a local HTTP fixture. They verify request scope, response checks, disconnection and retries. Evaluate meaning and ranking on your own approved index before relying on semantic search.

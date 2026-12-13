# Conversational memory

Core keeps one private notebook for the owner. Each agent has its own facts. A named share makes one fact visible to another agent. A company entry applies across the profile. Each paired owner device can inspect all agents. Hindsight can rank individually approved revisions. There is no separate writable `MEMORY.md`.

## Try it in chat

Use these examples with a paired 0.0.11 client and Core. Older messages keep their original permissions.

1. Tell Chad “Please turn on automatic memory for this chat.” This choice applies to Chad on all paired devices. Capture starts off for all agents, including on upgrade.
2. Say “We now quote in euros for Acme.” The current turn can propose the rule without a request to remember it. Check the confirmation. “What if we quoted in euros?” and “Use euros for this quote only” should leave the notebook unchanged.
3. Ask “What do you remember about Acme quotes? Tell me the original source and who can see this memory.” Verify the wording, date when known and audience.
4. With an existing specialist called Alex, ask “Share the Acme quoting currency memory with Alex.” Ask Alex about the currency. Then tell Chad “Stop sharing the Acme currency memory with Alex.” Ask Alex again in the same chat and after restarting. The revoked memory should be unavailable.
5. Say “Actually, we now quote in pounds for Acme.” Inspect the new private version. “Undo that memory change” restores a prior eligible version.
6. Say “Turn off automatic memory.” This leaves saved facts intact. You can still say “Remember that I prefer morning meetings” or “Forget my saved memory about the currency we use to quote Acme.”

Core checks the source of each proposed save. A short, complete statement can appear before a separate task such as “Can you summarize the new policy?” One owner message can make one memory change. Core can decline ambiguous wording, incomplete quotes, multiple decisions, sensitive content, attachments and temporary exceptions. Detection is conservative and works best in English. Ask what was saved if you need a record. A chat acknowledgement by itself does not prove a write.

Forgetting removes saved text and source excerpts from the notebook. It leaves the audit trail, visible conversation, earlier backups and any provider copies. When a fact is forgotten or sharing ends, Core rotates the model context for each agent that lost access, including any running turn. Older messages in **that agent’s chat** stay visible to the owner but are excluded from the model’s history search. This can also remove unrelated context. Other agents retain their own conversations and eligible memories. An existing user-authored instruction, routine, independent copy or later message can still provide the same information.

### Correct a price in the next message

With automatic memory on in 0.0.16, try “We've decided to charge $500 for onboarding.” Check that Chad saved the decision. In the same chat, on the same device, say “Actually, we're increasing it to $750.” The note should keep the subject and show $750. The history should show both owner statements. A price change does not need a separate model turn for extraction.

Core can resolve “it” only for an immediate follow-up to one visible, private decision with one whole amount in dollars, euros or pounds up to 9,999. Another job, a changed device, a hidden source, two amounts, a different currency or a conflicting direction can prevent the change. Name the service, customer and terms if there is any doubt. Check the current record before relying on a change.

“What if we charged $1,000?” and “For this client only, waive onboarding” stay in the conversation. They leave the standard price alone. Give the customer and the lasting rule explicitly to save a separate exception. With automatic memory off, a request to update a quote does not change the notebook. For a deliberate correction, say “Update my memory: We charge $750 for onboarding.”

The agent selects the saved topic even when you ask for a correction explicitly. Core checks the subject, currency and direction of the price change for both requested and automatic chat edits. If the saved price names a customer, include that customer again. To replace a different rule deliberately, use the owner command with the exact topic key and current revision.

### Identify one fact and one recipient

In 0.0.16, name the saved subject and the agent that should see it. “Share the onboarding price memory with Alex” can identify one saved price. “Share the quote with Alex” can mean a document and does not grant memory access. If multiple rules have matching terms, add the customer or another distinguishing detail. “Undo that memory change” requires an immediately preceding change from this device with a visible source in the same chat.

A queued request can arrive after a recipient was renamed, archived or replaced. Core checks the current team against the permissions recorded for the message. When it cannot confirm the intended recipient, review the current list before asking again. On older clients, use a current device for a new request. Direct changes in the owner API use the permanent agent ID and expected note revision.

A stale edit from another client returns a conflict. Read the new version, review the difference and submit a new decision with a new request ID. To recover a lost receipt for the same decision, keep its original ID and arguments. The replay cannot undo a later change.

## Inspect settings and receipts

Use `meeseeks memory settings chad`, `meeseeks memory visible chad` and `meeseeks memory history chad acme-currency` with the actual topic key. A new setting has revision zero. To enable it from the terminal run `meeseeks memory capture chad 0 on`. Supply the latest revision to turn it off. To change a fact, pipe a single action to the owner command. This example assumes an existing Sales agent and topic revision 1.

```sh
printf '%s\n' '{"action":"share","key":"acme-currency","expected_revision":1,"recipient":"sales"}' |
    meeseeks memory apply chad share-currency-1
```

Reuse a request ID only to retry the same action. A changed revision requires a fresh decision. For a page of ten results, pass `{"action":"list","offset":0}` or `{"action":"history","key":"acme-currency","offset":0}` to the same command. Use the returned `next` offset while present. For the native session contract see [connectivity](connectivity.md#memory-controls).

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

The [Notebook API](../crates/meeseeks/src/memory/changes.rs) keeps a revision history in the profile database. The commands above also work with imported profiles. Opening an older installation imports each current revision once, leaves unknown dates and sources blank and keeps automatic capture off.

Each agent has its own capture setting. Enabling it allows proposals for durable preferences, decisions, business rules and commitments. It grants no access to Hindsight. The service verifies the source message, agent and named recipient against the active profile. It supplies the job, date and permission version from that request. Core rejects an automatic write if permission changed before the write, including after an off/on cycle.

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
- The service keeps approved notes in the profile database. A paired owner can use the memory API to inspect or edit entries. A reply can quote a fact. Use separate installations for different owners. Never store passwords or credentials here.

Run `cargo test --locked -p meeseeks --test memory --test memory_changes --test memory_admission` for selection, permission changes, failed writes, replay and restart. The restart test checks both agents and device access. The [restore drill](operations.md) compares each set of notes after an encrypted restore.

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

On each new approval, the direct client or updated gate sends the revision’s document UUID as its only tag. Core records tag support for that document and bank when the write succeeds. Upgrading does not resend existing notes. With at most 64 eligible notes in a bank, all confirmed with tags, Core asks Hindsight to [rank only those tags](https://hindsight.ai/oss/developer/api/recall) using `any_strict`. This keeps old versions out of the candidate page. Core still validates every returned ID against its local records.

For larger banks or an eligible note without a confirmed tag, Core searches the bank without a tag filter. This preserves older approvals and avoids excluding part of the bank. Direct requests and updated gates allow up to 1,024 tokens of candidates per bank. An older gate can ignore the filter and use a smaller page. Old revisions can crowd out a current match in these cases. Try the exact local topic if needed. The model’s note allowance stays the same.

The owner's `memory search` command previews the candidates without this model check. Use it to inspect the ranking separately from the final reply.

Editing or retiring a note blocks retrieval of the old revision. It does not delete copies in Hindsight, connected providers, earlier chats or backups. Manage those separately. Keep indexing disabled on restored test copies.

The offline tests run a local HTTP fixture. They verify request scope, response checks, disconnection and retries. Evaluate meaning and ranking on your own approved index before relying on semantic search.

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

## How selection works

- Core looks for the complete topic in the current message. Case, spaces and punctuation can change. The topic `target-market` matches “target market” and does not match “target markets”.
- A role-specific note takes precedence over a company note with the same topic. Retiring that override restores the shared note. Longer matches come first. Ties follow the order of the question.
- Core selects up to three notes. The context it adds, including the JSON and instructions, fits in 1,536 bytes. A note that cannot fit is skipped. Without a match, the model gets the original message.
- The [lead workflow](qualification.md) uses only the submitted list and its criterion. It does not read these notes.
- The service keeps approved notes in the profile database. Notes have no device API. A reply can quote a fact, and every paired device can read both chat histories. Use separate installations for different owners. Never store passwords or credentials here.

Run `cargo test --locked -p meeseeks --test memory` for the selection rules. The restart test checks both agents and device access. The [restore drill](operations.md) compares each set of notes after an encrypted restore.

# Agents and Soul

Start with Chad. A new private profile has one agent. An upgrade keeps your agents, their IDs and their conversations. You can always ask “Who is my main agent?”

## Add a specialist

In the main chat, try “Create Alex to compare supplier quotes from files I give you. Flag hidden fees, recommend the best offer in two sentences and never contact vendors.” Ask one question if you only want advice. The main agent should clarify important gaps and leave the roster alone until you request a change.

That request sets Alex’s role and Soul. To add one [reviewed skill](skills.md) at the same time, use one of these requests.

- “Create Alex to compare supplier quotes with the Quote Comparison skill in Pricing.” Alex gets the skill in the Pricing group.
- “Create Alex with the Quote Comparison skill.” Alex gets the skill in General.

Name the new agent and the exact bundled skill. A job description alone leaves the skill list empty. Core saves the agent and skill together. If it cannot save both, review the name and skill with your main agent before trying again. Adding instructions never authorizes a connection, a computer or a routine.

Once the agent appears, open Alex and ask “Which is cheaper, $17 plus a $3 fee or $19 all in?” Expect the second quote. Each agent keeps its own thread, queue, workspace, drafts, reminders and routines. Returning to Chad does not send Alex’s messages to Chad.

Try one change per message. Name the agent in the request. Core matches the action and name to the request and checks the original team revision before it changes an existing agent. If another device changed the team, review the list and send a new message. This protects an agent whose name was previously used by someone else. An older message without a team revision can still create a new agent without a skill. It cannot edit an existing specialist.

- “Rename Alex to Lex and change the role to Supplier analyst.” The chat and its history stay together.
- “Show Lex’s Soul.” The Soul is Markdown guidance for behavior, sources and limits. Keep credentials out. Writing a permission into a Soul cannot authorize it.
- “Keep the rest of Lex’s Soul and add a rule to show all fees separately.” Ask for the previous version or say “Undo Lex’s last Soul edit.” Undo saves another revision. A new turn uses the updated instructions even on a resumed thread.
- “Make Lex my main agent.” The new main agent manages the roster and opens by default. Pending specialist requests cannot gain management tools when that specialist becomes main.
- “Archive Chad.” “Remove Chad” also archives the agent. Choose another main agent first. Finish or cancel pending work. Core pauses routines, keeps history and holds offline messages for this agent. “Restore Chad” makes the chat available again. Review paused routines before resuming them.

A request to edit the main agent’s own Soul produces a preview. Review the full text. Send the exact approval shown, such as `Approve Soul 12`, as a separate message. The number refers to that proposal. It expires after 24 hours. If the roster changed, start a fresh proposal. Ignore an unwanted preview. No reply is required.

## Local owner controls

Run these commands as the owner with Core running. `agents` returns the main ID, roster revision and agent metadata. `agents soul ID [REVISION]` returns JSON. `soul ID [REVISION]` exports the exact Markdown. A local owner edit is direct. Only agent self-edits need chat approval.

```sh
m=target/debug/meeseeks
"$m" agents
# On a new disposable profile, expect revision 1 and main chad.
printf '%s\n' '{"action":"create","name":"Alex","role":"Sourcing","soul":"Compare the supplied quotes. Include fees. Never contact vendors."}' |
  "$m" agents apply sourcing-1 1
"$m" agents
"$m" agents soul chad
```

A change returns the stable agent ID and committed roster revision. Retrying the same request with the same input returns the original receipt, even if the roster advanced. Keep request IDs unique and use letters, digits, hyphen, underscore or period, up to 110 bytes. For a conflict, read the roster again and review the change before issuing a new request.

Use the ID from the receipt in place of `ID`. Use the **roster** revision for the command. The **Soul** revision selects an earlier version to restore.

| Intent | JSON for `agents apply REQUEST ROSTER_REVISION` |
| --- | --- |
| Change the display name or role | `{"action":"edit","id":"ID","name":"Lex","role":"Supplier analyst"}` |
| Transfer the main role | `{"action":"set_main","id":"ID"}` |
| Replace guidance | `{"action":"set_soul","id":"ID","soul":"Compare the files provided. Itemize fees. No outreach."}` |
| Restore earlier guidance | `{"action":"undo_soul","id":"ID","revision":1}` |
| Archive | `{"action":"archive","id":"ID"}` |
| Restore | `{"action":"restore","id":"ID"}` |

The profile holds up to 64 agents including archived ones. Keep names unique, up to 32 characters. Roles allow 64 characters. Soul text allows 8,192 UTF-8 bytes. To export privately, choose an empty owner-only folder outside the checkout and use `meeseeks soul chad > SOUL.md`. The export is a snapshot. Core stores revisions in the profile. It imports later edits to the legacy `instructions.md` when Chad is active at startup. An unchanged file cannot overwrite a newer Soul.

## Check recovery

Run `cargo test --locked -p meeseeks --test roster --test restart`, `cargo test --locked -p meeseeks-device` and [the restore drill](operations.md). Test two clients with different drafts before transferring the main role. Simulate a lost response, retry with the original request ID and verify exactly one change. Archive the specialist, attempt a stale send and check the original agent after restore. Keep the matching [server and client versions](connectivity.md) together.

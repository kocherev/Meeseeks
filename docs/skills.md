# Skills for each agent

A skill is a set of reviewed instructions. Each edition has a source, ID, exact version, license, SHA-256 digest and list of required capabilities. An assignment selects one edition and group for one agent. The catalog currently contains three Meeseeks skills at version `1.0.0`.

| Skill | Use |
| --- | --- |
| `quote-comparison` | Compare prices, fees, exclusions and missing amounts from supplied quotes. |
| `decision-brief` | Explain a choice, its evidence and the strongest reason to choose differently. |
| `table-check` | Check supplied rows, units, totals and missing values. |

## Ask your main agent

For a new agent, try “Create Alex to compare supplier quotes with the Quote Comparison skill in Pricing.” Or say “Create Alex with the Quote Comparison skill.” Omitting the group selects General. Name one new agent and one bundled skill with no access requirements. A role alone creates no assignment. Add other skills in separate messages after the agent appears.

Try one change per message. For a new profile, create Sales first. Use the exact displayed agent name. These examples refer to a built-in edition.

- “Install the quote-comparison skill for Sales in the Pricing group.”
- “Disable quote comparison for Sales.”
- “Enable quote comparison for Sales.”
- “Assign quote comparison to Sales under Purchasing.”
- “Remove quote comparison from Sales.”

“Install table check” installs it in the shared library. “Add table check to Sales” installs and assigns it in General. Use “Uninstall table check” only after removing every assignment. For a separately reviewed edition, include an exact version and group, for example “Assign shipping v1.0.0 to Sales under Delivery.” Keep group spelling and capitalization. If Core cannot verify one clear change, use a shorter request or the owner controls.

In Sales’ chat, ask it to use its quote comparison skill on two offers. It can list only enabled assignments with all required approvals. It loads the exact version on demand. The main agent can manage Sales’ assignments without reading Sales’ private feeds. Management follows the main role. A scheduled task, an attachment and an isolated specialist request grant no library access.

The paired owner API uses [typed operations](../crates/device/src/library.rs) at context version 4 or later. A fresh text message records the policy revision known to the sending device. Older and queued messages keep their original access. A change to the roster, memory policy, installed library, assignments or connection policy expires earlier library access. Ordinary chat can still arrive. Refresh the client and send a new message to use the new policy.

If an agent loses a skill or feed it used, Core stops any unfinished answer and starts a fresh provider context for that agent. It hides the affected stretch of chat from model history search, starting at the earliest protected read in that context. Earlier sources stay searchable. The owner still sees the full chat. This also applies when a main agent that used management data loses the role. Previously delivered answers, provider records and backups can remain. Each turn allows twelve library calls and returns up to eight entries per page. The local catalog, policy checks and file lookups use no model. Reading instructions and interpreting a lookup in chat consumes model context.

## Manage the library from the terminal

Run `meeseeks skills list` on the Core host. The JSON contains `catalog` and `snapshot`. Use `snapshot.revision` as the expected revision. Find the target ID with `meeseeks agents`.

For example, if the revision is 7 and Sales has ID `sales`, install and assign Decision Brief in one step.

```sh
printf '%s\n' '{"action":"add","agent":"sales","id":"decision-brief","version":"1.0.0","group":"Reports"}' | meeseeks skills apply sales-brief-1 7
meeseeks skills audit 10
```

Read the receipt or list again before the next change. Give each new decision a unique request ID of 1–110 ASCII letters, digits, periods, hyphens or underscores. If the reply is lost, repeat the exact input with the same request ID and revision. The audit returns the latest 20 changes by default. Choose a limit of 1–100.

## Library rules

- To create an agent with a skill, the main agent reads `agents list` and `library catalog`, then makes one `agents` call with action `create`. The outer `expected_revision` comes from the roster. For the Pricing example the additional field is `"initial_skill":{"id":"quote-comparison","version":"1.0.0","expected_revision":0,"group":"Pricing"}` if the catalog reports revision 0. The nested revision always comes from the skill library. Core selects the new agent ID.
- The owner must name the agent and skill in a fresh message with current roster and library access. Saving the change ends that message’s library access. An identical retry in the same active turn can recover both receipts without repeating the assignment. If the request fails, ask before changing it. Never drop the requested skill to make creation succeed. Older clients can still create an agent with a role and Soul alone.
- The current main agent and the owner can inspect and manage the library. Core authenticates the actor independently. Only an operator can admit a new source.
- Install a catalog edition once. Add installs and assigns it in one transaction. Assign selects an installed edition for one agent. Changing the group or edition preserves a disabled switch. To roll back, assign a previous edition.
- Removing a skill from one agent preserves the other assignments. Uninstall requires zero assignments, including disabled ones. This removes the instruction body. The source and digest remain reserved to prevent replacement under the same name.
- A specialist can list its available titles, groups, editions and descriptions. Read the instruction body only on demand. Check the current roster, the enabled assignment, its exact version, integrity and every required capability again. A skill cannot grant access. An archived agent cannot use skills.
- A write needs a unique request ID and expected revision. Retry the same change with both original values after a lost response. Read the current snapshot before a different change. The audit holds receipts without instructions.
- During an active chat turn, the main agent can recover a lost skill or connection receipt by repeating the exact call. The receipt expires when the turn ends or access changes. The retry cannot read the library or make another change.
- One profile can hold 128 installed editions. Each agent can have 32 assignments. Group names use up to 48 UTF-8 bytes. A body has a 16 KiB file limit.

## Admit an edition

Review the original text, provenance, ownership, license, access and digest first. Keep secrets and executable code outside the skill. Use the following restricted subset of [Agent Skills](https://agentskills.io/specification).

```markdown
---
name: shipping
description: Compare delivery windows and missing shipping costs.
license: MIT
---
Compare the supplied shipping windows in calendar days. Flag missing dates and fees.
```

Use single-line name and description fields. If present, the license must match the reviewed license. Use a lower-case ID with digits and internal hyphens. Supply a stable source label such as `local:logistics` or a fixed HTTPS source with no credentials, query or fragment. This is provenance only. Core does not fetch the URL. Keep the source constant across versions. Use an exact numeric version such as `1.1.0`. Compute the lowercase SHA-256 of the original bytes including line endings.

The [package format](../crates/meeseeks/src/skills/package.rs) accepts up to eight distinct exact capability names. It accepts reviewed MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, CC0-1.0 and owner-authored LicenseRef-Owner editions. A license label alone cannot establish permission. The parser accepts no extra front matter, commands, wildcards, directories or additional files.

After review, put the complete package in a private JSON file. Use the original Markdown as the `content` string and preserve all newlines, including the final newline. Use `shasum -a 256 SKILL.md` to check the digest against the reviewed copy. The complete example below matches the Markdown above with LF line endings.

```json
{
  "id": "shipping",
  "version": "1.0.0",
  "source": "local:logistics",
  "license": "MIT",
  "access": [],
  "digest": "31c6406072dc95722b2dafed648b5b9dc44ea5ee25279e87dcaf17149d3a1fe2",
  "content": "---\nname: shipping\ndescription: Compare delivery windows and missing shipping costs.\nlicense: MIT\n---\nCompare the supplied shipping windows in calendar days. Flag missing dates and fees.\n"
}
```

If `snapshot.revision` is now 8, import the reviewed package on the Core host. Import stages the edition. An agent can use it only after assignment. For example, if the import receipt shows revision 9, assign the reviewed edition to Sales.

```sh
meeseeks skills import reviewed-shipping-1 8 < reviewed-package.json
printf '%s\n' '{"action":"assign","agent":"sales","id":"shipping","version":"1.0.0","group":"Delivery"}' | meeseeks skills apply sales-shipping-1 9
```

## Design and checks

[Hermes installation](https://github.com/NousResearch/hermes-agent/blob/1b023c483be5048c91d793397149ea4b42361aa0/tools/skills_hub_install.py#L181-L236) and [trust tests](https://github.com/NousResearch/hermes-agent/blob/1b023c483be5048c91d793397149ea4b42361aa0/tests/hermes_cli/test_skills_install_trust_provenance.py#L46-L95) informed the provenance check. A [same-name installation report](https://github.com/NousResearch/hermes-agent/issues/78004) illustrates the cost of resolving by name alone. [OpenClaw configuration](https://github.com/openclaw/openclaw/blob/1880fdf4ba052d161770cfe8f6438d4d5b9abed6/src/skills/loading/config.ts#L93-L138), [discovery tests](https://github.com/openclaw/openclaw/blob/1880fdf4ba052d161770cfe8f6438d4d5b9abed6/src/skills/discovery/chat-commands.discovery.test.ts#L258-L310) and a [disabled-skill report](https://github.com/openclaw/openclaw/issues/64467) informed assignment updates. Both implementations use the MIT license. This Rust implementation uses the existing profile database and copies no upstream code.

Run `cargo test --locked -p meeseeks --test skills`. The [fixtures](../crates/meeseeks/tests/skills.rs) check a failed upgrade, a damaged body, two writers, exact replay, limits, changed ownership and disabled skills across versions. This layer does not execute an instruction or contact an external service.

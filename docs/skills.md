# Skills for each agent

A skill is a set of reviewed instructions. Each edition has a source, ID, exact version, license, SHA-256 digest and list of required capabilities. An assignment selects one edition and group for one agent. The catalog currently contains three Meeseeks skills at version `1.0.0`.

| Skill | Use |
| --- | --- |
| `quote-comparison` | Compare prices, fees, exclusions and missing amounts from supplied quotes. |
| `decision-brief` | Explain a choice, its evidence and the strongest reason to choose differently. |
| `table-check` | Check supplied rows, units, totals and missing values. |

## Library rules

- The current main agent and the owner can inspect and manage the library. Core authenticates the actor independently. Only an operator can admit a new source.
- Install a catalog edition once. Add installs and assigns it in one transaction. Assign selects an installed edition for one agent. Changing the group or edition preserves a disabled switch. To roll back, assign a previous edition.
- Removing a skill from one agent preserves the other assignments. Uninstall requires zero assignments, including disabled ones. This removes the instruction body. The source and digest remain reserved to prevent replacement under the same name.
- A specialist can list its available titles, groups, editions and descriptions. Read the instruction body only on demand. Check the current roster, the enabled assignment, its exact version, integrity and every required capability again. A skill cannot grant access. An archived agent cannot use skills.
- A write needs a unique request ID and expected revision. Retry the same change with both original values after a lost response. Read the current snapshot before a different change. The audit holds receipts without instructions.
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

## Design and checks

[Hermes installation](https://github.com/NousResearch/hermes-agent/blob/1b023c483be5048c91d793397149ea4b42361aa0/tools/skills_hub_install.py#L181-L236) and [trust tests](https://github.com/NousResearch/hermes-agent/blob/1b023c483be5048c91d793397149ea4b42361aa0/tests/hermes_cli/test_skills_install_trust_provenance.py#L46-L95) informed the provenance check. A [same-name installation report](https://github.com/NousResearch/hermes-agent/issues/78004) illustrates the cost of resolving by name alone. [OpenClaw configuration](https://github.com/openclaw/openclaw/blob/1880fdf4ba052d161770cfe8f6438d4d5b9abed6/src/skills/loading/config.ts#L93-L138), [discovery tests](https://github.com/openclaw/openclaw/blob/1880fdf4ba052d161770cfe8f6438d4d5b9abed6/src/skills/discovery/chat-commands.discovery.test.ts#L258-L310) and a [disabled-skill report](https://github.com/openclaw/openclaw/issues/64467) informed assignment updates. Both implementations use the MIT license. This Rust implementation uses the existing profile database and copies no upstream code.

Run `cargo test --locked -p meeseeks --test skills`. The [fixtures](../crates/meeseeks/tests/skills.rs) check a failed upgrade, a damaged body, two writers, exact replay, limits, changed ownership and disabled skills across versions. This layer does not execute an instruction or contact an external service.

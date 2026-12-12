# Meeseeks coding skills

Use `$ponytail` for implementation choices, `$pstack` for investigation and proof, and [`$meeseeks-ui`](meeseeks-ui/SKILL.md) for UI work. Clients without skill discovery can open the relevant guide directly.

## Design collections

Only the UI selector lives in the discovery directory. The [vendored sources](../../vendor/ui-skills/) are available offline and are read by task. For example, ask `$meeseeks-ui` to use `interrupt-ui` to check a sheet that jumps during reversal. The individual names are not registered as separate commands.

| Source | Local snapshot |
| --- | --- |
| [Emil Kowalski](https://github.com/emilkowalski/skills/tree/8191efe18fc813cc77854c0b7dc10960d18130fa) | [22 skills](../../vendor/ui-skills/emilkowalski/skills/) and both cheat sheets · [MIT](../../vendor/ui-skills/emilkowalski/LICENSE) |
| [Jakub Krehel](https://github.com/jakubkrehel/skills/tree/db4bc36c5ad3689c880b638a9d97aefee2ce25d4) | [17 skills](../../vendor/ui-skills/jakubkrehel/skills/) including the optional Playwright viewport tools · [MIT](../../vendor/ui-skills/jakubkrehel/LICENSE) |

To update, replace the relevant snapshot from a reviewed commit, preserving file paths and license. Check all skill names and explicit-only settings against the selector. Keep upstream plugins, hooks and project instructions outside the snapshot.

## Engineering skills

| Skill | Upstream source | Local scope |
| --- | --- | --- |
| [Ponytail](ponytail/SKILL.md) | [DietrichGebert/ponytail](https://github.com/DietrichGebert/ponytail) 4.9.0 · [MIT](ponytail/LICENSE) | Adapted the core decision ladder and review rules. Omitted persistent modes, response constraints and test limits. |
| [pstack](pstack/SKILL.md) | [painhardcore/pstack 1.2.1](https://github.com/painhardcore/pstack/tree/af212355c0a8f21d2545f20042628f3911048a4f/skills) · [MIT](pstack/LICENSE) | Local index with five guides loaded on demand. No lifecycle hooks, agent delegation or Git automation. |

The pstack references come from `tdd`, `principle-fix-root-causes`, `principle-test-behavior-not-implementation`, `principle-prove-it-works` and `benchmark-checklist`. The last two adapt artifact handling and profiling for this repository and omit references to unbundled workflows.

For updates, compare the upstream Markdown and licenses with the local files, review any new permissions or dependencies, and preserve the [repository rules](../../AGENTS.md). Check all three entry points with Codex App Server's `skills/list` from a clean copy before handing off.

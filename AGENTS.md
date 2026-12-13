# Repository guide

## Setup and commands

Use stable Rust with Cargo, rustfmt, Clippy and Make. Run commands from the workspace root.

- Build all crates with `cargo build --locked --workspace`.
- Test one crate with `cargo test --locked -p <crate>`. Append a test name to narrow the run.
- Format Rust changes with `cargo fmt --all`.
- Run `make check` before handing off. It checks formatting, Clippy, workspace tests and Git whitespace.

## Engineering principles

- Use the local [Ponytail](.agents/skills/ponytail/SKILL.md) skill for simplicity and [pstack](.agents/skills/pstack/SKILL.md) for nontrivial changes. Load only relevant guides. These repository rules apply even without skill discovery.
- Write product code in Rust. Use another language only for a concrete benefit Rust cannot provide. Explain the constraint and isolate the exception.
- Workspace members live under `crates/`. Keep domain logic independent of UI, storage and network adapters.
- Check callers before changing public types or behavior. Follow the owning crate's conventions.
- Prefer the smallest correct design. Reuse existing code and the standard library before adding dependencies or abstractions.
- Before a substantial new capability, compare two or three mature implementations. Read the relevant code, tests and failure reports. Reuse maintained libraries where they fit. Check licenses before adapting code. Record the choice and trade-offs in the plan or PR.
- Turn relevant failures into regression tests. Compare correctness, latency, resource use and model costs where applicable. Remove unnecessary complexity before merging.
- Improve responsiveness and remove unnecessary work in the path you touch. Measure before and after for performance claims. Flag larger opportunities separately.

## Testing

- Reproduce bugs before fixing them. When behavior is clear, write a failing test first, verify why it fails, implement the smallest fix, then refactor.
- Cover each behavior change with a focused test. Put public API tests in the crate's `tests/` directory.
- Consider boundary values, invalid input, concurrency, retries, interruption and recovery. Test each distinct failure mode that applies.
- Keep tests that catch meaningful regressions. Consolidate redundant cases only when the same risks remain covered. Never weaken a check to make it pass.
- Keep routine tests offline. Use synthetic fixtures and keep credentials, private prompts and company data outside the checkout.
- After live tests, archive only the new Codex threads created by that run. Match their IDs to the test profiles and verify they are gone from Recents.

## Proof of work

1. Before editing, define the observable result and how to reproduce it. Capture the baseline on the affected screen, device or code path. For a new feature, state the expected behavior.
2. After editing, repeat the same steps with matching inputs and conditions. Inspect the actual result and check the relevant edge cases. Fix discrepancies and repeat.
3. In the handoff, identify exactly where and how behavior changed. Give the reproduction steps, expected and observed results, and link or embed the evidence. State any missing baseline or unverified claim. Never present a partial check as full verification.

Choose evidence that demonstrates the change.

- **Visual changes** — show matching before and after screenshots. For motion, record both interactions at normal speed on the same viewport. Show the trigger through the settled state and point out what changed. Still images alone cannot prove an animation.
- **Behavior and reliability** — show the original failure and passing regression check, or a reproducible input and observed output. Verify persistent effects by reading them back.
- **Performance** — compare the same workload before and after. Include units, sample count, variation and failures. Claim improvement only when the measurements support it.

Use synthetic data. Inspect captures for secrets and personal information. Keep raw evidence outside Git and share only sanitized results.

## Change review

- Check `git status --short --branch` before editing. Work on a branch, preserve unrelated edits and keep each change focused.
- Review staged, unstaged and untracked files. Report what changed, which checks ran and what remains unverified.
- Get explicit approval before committing, pushing, opening or merging a PR, publishing, deploying, restarting services, changing access, deleting data or sending external messages. Never post GitHub comments or reviews.

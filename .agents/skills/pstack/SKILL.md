---
name: pstack
description: Use for nontrivial Meeseeks changes to reproduce bugs, design behavioral tests, assess performance and prove results on the affected surface.
license: MIT
---

# pstack for Meeseeks

Define the observable outcome and capture the starting behavior before editing. Read only the guides relevant to the assignment, relative to this file.

- Debugging — [trace the root cause](references/fix-root-causes.md).
- Regression or new behavior — [choose a behavioral assertion](references/test-behavior.md) and [run the failing test first](references/tdd.md) where feasible.
- Performance — [validate the benchmark](references/benchmark-checklist.md) before taking the baseline.
- Handoff — [verify the actual result](references/prove-it-works.md) and follow the repository's proof requirements.

Repeat the original action under the same conditions. Compare the results against the stated outcome. Report remaining gaps. Repository requirements for tests, proof, scope and approval apply throughout.

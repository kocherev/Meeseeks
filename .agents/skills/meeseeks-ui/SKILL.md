---
name: meeseeks-ui
description: Use only for UI design, UI implementation, motion, gestures, accessibility, visual QA or an explicit request for a bundled Emil or Jakub skill. Skip backend, infrastructure and unrelated tasks.
---

# Meeseeks UI skills

Start with [the Meeseeks design guide](../../../docs/design.md). Preserve message bubbles on both sides. For composition, reuse [the message composer](../../../docs/design.md#message-composer) and its native iOS implementation. Check the [inline and expanded states](../../../docs/design.md#inline-and-expanded-states) with real wrapping, explicit newlines and deletion. Keep the chat header clear on the right. At first wrap, span the two-line editor above both buttons with equal side margins. Grow one line at a time after that. Use the same layout for gray live speech and switch to primary text on finalization. On iPhone keep the whole composer on the native keyboard layout guide through opening and dismissal. Move pinned messages with the [chat viewport](../../../docs/design.md#inline-and-expanded-states). Follow the displayed composer position during iOS keyboard travel, and reserve the composer curve for line changes. Check both directions with `testKeyboardTravel`. Hold the dismissal swipe past keyboard closure. The last reply must settle with the bar before lift. Preserve ordinary scrolling on the next swipe and when reading older replies. Anchor the [attachment menu](../../../docs/design.md#iphone-attachment-menu) to the plus and reuse the [dictation controls](../../../docs/design.md#iphone-dictation). Stop leaves an editable draft. Only Send can dispatch speech.

For each UI change, inspect the pinned Soft Glass component and its `skills/soft-glass/SKILL.md` in the dependency checkout. Reuse an existing component first. When a pattern changes, update its implementation, design guide entry and synthetic preview or regression check together. Record where to reuse it, its states, keyboard and accessibility behavior, and platform differences. Link new patterns here.

Choose the narrowest match below. Read just its SKILL.md from the repository root at `vendor/ui-skills/<author>/skills/<name>/SKILL.md`. Resolve its references relative to that file. Open another guide only for a distinct need. If a name is given, use that local copy. Do not bulk-read the collections.

Follow the repository's approval and proof rules. For Rune, translate relevant interaction principles using native APIs. Keep web, Expo, Sonner and Swift recipes scoped to their actual platforms. Use Emil for motion by default and Jakub for static polish. Keep the existing design system when suggestions conflict.

Reuse [conversation navigation](../../../docs/design.md#conversation-navigation) for pinned agent blocks, unpinned rows, the account circle and fixed sidebar toggle. Keep message history out of the roster. Use native iOS controls and preserve the distinction between a swipe to scroll and a hold to pick up a character. Check the `roster` and `chat` scenes, with Reduce Transparency on and off. Use the shared eased backdrop behind both chat headers and only the iOS composer. Verify the Mac thread stops above the composer, and check the iOS safe area and both transitions while scrolling.

## Select by task

Emil Kowalski · author folder **emilkowalski**

- Interaction design — `emil-design-eng`. Physical motion — `apple-design`. Touch, drag and swipe — `gestures`.
- Build a transition — `animate`. Coordinate elements — `choreograph`. Mid-animation reversal — `interrupt-ui`.
- Dropped frames — `animation-performance`. Remove distractions — `remove-animations`.
- Motion audit — `improve-animations`. Find useful motion — `find-animation-opportunities`. Identify a term — `animation-vocabulary`.
- Adverse input data — `break-ui`. Content jumps — `fix-layout-shift`.
- Mobile web — `mobile-native`. Expo — `animate-expo`. Sonner — `ask-sonner`. Swift — `write-swift`.

Jakub Krehel · author folder **jakubkrehel**

- Polish — `better-ui`. Type — `better-typography`. Color — `better-colors`. Layout — `better-layout`.
- Accessibility — `better-accessibility`. Interface copy — `better-writing`. Match Jakub's motion system — `better-motion`.
- Implement a provided design — `build-design`. Whole-interface review — `better-interface`.

## Explicit requests only

Load these only when the user specifically requests the named workflow. Do not activate them through cross-references, a general review or a task suggestion.

- **emilkowalski** — `ask-emil`, `learn-taste`, `pick-ui-library`, `prototype`, `review-animations`.
- **jakubkrehel** — `afk`, `break`, `explain-interface`, `interface-review`, `state-machine`, `upskill`, `variant`, `viewport-audit`.

An invocation grants no additional permissions. Keep private history, external tools, uploads, hooks, edits to persistent rules and unattended work within the user's authorized scope.

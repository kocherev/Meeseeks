# Meeseeks UI

Meeseeks is a messaging app. Keep replies in leading bubbles and the user's messages in trailing bubbles. Keep the conversation visible while composing. Use the agent's name and portrait to identify the conversation. Reserve strong contrast for the next available action. Leave the right side of the chat header clear. Tap the centered profile for settings and the Search action. On Mac, Command-F opens search directly.

Start with the Soft Glass version in [the app lockfile](../crates/app/Cargo.lock). Use its theme, typography, icons and controls where they fit. Keep product behavior in Meeseeks. Use native controls when the platform owns editing, input methods or accessibility. Keep selection neutral and use one material per group of controls.

## Message composer

Use [the composer](../crates/app/src/view/composer.rs) for a conversation with one draft and one send action. Mount it once below history with the current chat and layout. Keep notices, jump-to-latest and attachment previews outside the field. Search and pairing have different submission rules and keep their own fields.

| Part | Rule |
| --- | --- |
| Capsule | One glass surface spans the conversation column. Its end radius stays at half the single-line height as the editor grows. Use a solid surface with Reduce Transparency. |
| Attach | A quiet circular plus opens the native source menu on iPhone and the file picker on Mac. Keep it in place while sending and disable it until the pending send resolves. |
| Editor | Show “Message {agent}” when empty. Give the editor all remaining space. Grow upward, scroll at the line limit and keep the last line clear of both controls. |
| Send | On iPhone the empty field shows a microphone. Put Send in the same position when the user types or attaches an image. The Mac keeps its arrow visible. Use strong contrast only when the draft can be sent. Respect image readiness and uncommitted input. A ready image can be sent on its own. |
| Attachment | Show the thumbnail, filename and remove action above the field. With limited height, the thumbnail and remove action replace the plus beside the capsule. Restore the plus when the image is removed. |

### Inline and expanded states

Use the [Cursor iOS composer video](https://cursor.com/blog/ios-mobile-app#launch-and-track-agents-from-anywhere) for the compact pill and the iOS Messages interaction for line-by-line growth. In Meeseeks, the draft determines when to expand. Keep the chat visible and interactive.

1. Start with the plus, one line of text and the primary action in a single capsule. Focusing an empty field leaves its height unchanged.
2. On the first wrap or newline, expand the editor above both actions with matching 15-point text margins. Reserve two text lines and let each additional line add its own height. Use the original inline width to decide when to collapse so widening cannot reverse the transition.
3. Pin the actions to the bottom corners. Shrink by one line as text is deleted. Preserve focus, selection and the draft. Use the same measurements for dictation and typing.
4. Use the Soft Glass duration for resizing (220 ms). Retarget from the current position if typing reverses the change. Keep keystrokes immediate and skip travel with Reduce Motion. Below 320 points of usable height, keep the inline layout and let the editor scroll so the keyboard leaves room for the conversation.

**Mac.** Reuse `capsule` with an optional leading action, a growing editor and a trailing action. Use `action` for the circular buttons. The standard hit area is 38 points square with a 26-point disc. Pin both targets to the bottom corners. Return and the arrow share the guarded submit path. Shift-Return inserts a newline.

**iPhone.** [DraftModel](../crates/app/src/ios/native.rs) drives [the native draft](../crates/app/src/ios/controls.rs). Keep both buttons and the text view inside one native panel. At the default text size, allow 52 points for the first two lines including 10 points of vertical padding. The 44-point action row stays below the text. Use the inline layout in compact landscape. The inner area can grow to 152 points, then the editor scrolls. Keep a 4-point glass rim on each edge, for 52 points total height at rest. Each button gets 44 points square with a roughly 32-point symbol. Return inserts a newline. The arrow sends. Keep the same text view mounted through edits to preserve selection and marked text. Let UIKit animate the panel and its controls together, starting from the current frame. Keyboard and rotation changes own their own transitions.

The Soft Glass stock composer owns its own edit state. Meeseeks needs the existing per-agent draft, file picker, send acknowledgement and UIKit editor. Reuse the app composer for these flows. Keep send eligibility in [Chat](../crates/app/src/chat.rs).

### iPhone attachment menu

Attach [a UIKit menu](../crates/app/src/ios/attachments.rs) to the plus as its primary action. Let iOS animate it from the button and dismiss it on an outside tap. Keep the composer’s view controller in the responder chain so UIKit can present the menu. Offer Camera when available, Photo Library and Choose File with system symbols. Request camera access only after selection. Keep one photo in the current draft and let the user remove it. Cancellation keeps the previous draft. Check the conversation again after asynchronous work finishes.

- The photo library uses Rune’s system picker, limited to one still. The camera uses UIKit. Prepare a JPEG up to 2048 pixels on a background queue. The temporary file lives with the draft until removal, replacement or a send receipt.
- Files accepts PNG and JPEG images up to 5 MiB. For TXT, Markdown, CSV and JSON, insert the file name and UTF-8 text into the editor. Keep the combined draft within 48 KiB. Users can read and edit the text before sending.

### iPhone dictation

Reuse the [voice controls](../crates/app/src/ios/controls/voice.rs) and [session state](../crates/app/src/ios/dictation.rs). Start only after a tap. Replace the plus with Stop and the mic with Send. Keep the same text view. Render live words in the system secondary label gray. Replace tentative words in place and let text wrap using the ordinary draft layout. Return to primary ink on finalization, cancellation or interruption. Disable Send until speech produces text.

- Stop ends capture and leaves the text editable. Send waits for the final transcript and uses the usual send validation. An interruption keeps available text for review. Ignore callbacks from a closed session.
- [Hex’s iOS keyboard](https://github.com/anomalyco/hex/blob/62c11bd67cab7978f5100d9d3a6976caa369989e/ios/HEXKeyboard/AppleLiveTranscriber.swift) informed the choice of on-device recognition with live, revisable results. The [Swift adapter](../crates/app/apple/Dictation.swift) bridges Apple’s Swift-only SpeechAnalyzer API on iOS 26 and later. Use the installed language model. Where unavailable, require on-device support from SFSpeechRecognizer. Avoid storing recordings, sending audio to the agent, or downloading models without user action.
- On a phone, verify denied microphone access, rapid Stop, changing chats, app backgrounding and a spoken correction. Confirm that Stop never sends and Send dispatches once after finalization. Use synthetic phrases and a test account.

### Reproduce and review

From `crates/app`, replay [the wrap and shrink sequence](../crates/app/checks/composer.json) on the Rune preview. It types past the inline width, selects the draft and replaces it with a short message.

```sh
proof=$(mktemp -d)
cargo run --offline --locked --release --features preview -- --scene chat --theme dark --size 393x852 --scale 2 --fps 60 --frames 216 --script checks/composer.json --video "$proof/composer.mp4"
```

Run the [preview checks](app.md#reproduce-the-ui-checks) with synthetic data. Use the same viewport and appearance before and after.

- In `chat`, inspect both bubbles and the empty composer. Type a short reply, then add two lines. Check the plus and arrow stay level and the editor keeps focus. Open the profile, visit search and return to check draft retention.
- In `landscape` at 750 × 198, check the image, remove action, three lines and send arrow fit. Remove the image and check that the plus returns without losing text.
- Check light and dark appearances, larger text, keyboard focus, reduced motion and reduced transparency. Run `ChatTests/testAttachmentMenu` to verify source choices and cancellation. Run `ChatTests/testComposerWrapAndShrink` on the simulator to check focus, natural wrapping and deletion. Run `ChatTests/testNativeDraft` for explicit line breaks and draft retention.

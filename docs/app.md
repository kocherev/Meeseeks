# Meeseeks on Mac and iPhone

Each agent has one conversation. Each device has a private cache. A message marked **Saved on this device** is waiting to reach Meeseeks. You can close the app after that state appears. Reopen it with a connection to finish sending. A task the server has accepted can continue while both clients are closed.

## Pair and use

1. Set up the [private server](operations.md). On the server, run `meeseeks invite /private/path/phone.meeseeks` in the active profile. Use an existing, owner-only directory for the file.
2. Transfer the invitation privately. Within five minutes, choose **Open invitation** or paste its JSON in the secure field. A second device needs a fresh invitation. Keep invitations out of chat, tickets and logs.
3. A new profile opens with Chad. Ask the main agent to [create a specialist](agents.md), then select the specialist in the agent list. On a wide screen, the list stays beside the conversation. On a narrow screen, use Back to return to the list. Each conversation keeps its own draft. Unsent image selections last until the app closes. On Mac, Return sends and Shift-Return inserts a line break. On iPhone, Return inserts a line break and the arrow sends.
4. Use **+** for one PNG or JPEG up to 5 MiB, 20 megapixels and 8192 pixels per side. Text, Markdown, CSV and JSON are inserted into the draft so you can review what will be sent. The combined text import limit is 48 KiB.

Three dots mean the selected agent is working. **Stop** requests cancellation. Each finished reply appears as one message. The apps keep unfinished text out of chat, search and reactions. Restored messages appear immediately. Reduce Motion keeps new replies in place as they fade in.

An unfinished [legacy review](qualification.md) stays in chat for reference. You can copy the original message. The app never restarts the review.

Send `/recall target market` to either agent to ask about an [approved note](memory.md). Use one short line with no files. Check the source in the reply. The owner can enable Hindsight for these questions. If no note matches, **Edit** returns your question to the input field.

Ask “Remind me in ten minutes to check the kettle.” Wait for the confirmation. Ask “What reminders do I have here?” or “Cancel the kettle reminder” from either device. For work at a later time, try “Every Friday at 4 pm in New York, summarize this week’s decisions.” [Schedules](scheduling.md) and results stay in the chat that created them.

If a message fails, **Edit** puts the text back in an empty draft. Review it before you send. An interrupted reply may have finished on the server. Check the result first. **Retry** reconnects the device. It does not repeat a model turn. If the app cannot save your draft, copy the text before closing it. Free some space, then choose **Save**. If storage stops working during a chat, copy out each draft before closing the app. The copy controls show the agent’s name and keep the text off the error screen.

Hold a message on iPhone or use a secondary click on Mac. Choose 👍, 👎, ❤️, 😂, 😮 or ❓. Tap the badge to change it. Choose the same reaction again to remove it. You can react to your own message and the agent’s reply separately. Wait for a reply to finish before reacting. Use the copy button in the same menu to copy text.

Reactions sync after reconnecting. If two devices edit the same reaction while offline, the last edit accepted by the server wins. Replaying a request with its original operation ID cannot undo a later edit. Reactions never start a model turn or send an alert.

Open the gear or the agent’s name at the top of the conversation to choose that agent’s character and color. Choose **Fluffy**, **Flat** or **Glass** to change the finish for all agents on this device. You can also opt in to [notifications](notifications.md). Wait for **Ready on this device** and check one alert on the physical device.

Open search with the magnifying glass or ⌘F. Results filter as you type. Press Return or choose **Search earlier messages** to include older pages in the local archive. Select **Show in conversation** to return to the exact message. Use ⌘, for settings and Escape to return.

The Mac keeps its device credential, drafts and messages under `~/Library/Application Support/Meeseeks/device`. The same relative path is inside the iPhone app container. Protect the containing folder and backups. For an isolated Mac test, set `MEESEEKS_APP_HOME` to a new absolute directory outside the checkout. Sync pending messages and reactions before signing out. A successful sign-out removes this installation’s saved messages, credentials and drafts. If the server revokes access, the app keeps a private sibling folder named `unsent-<uuid>` only when there is local work to recover. It may contain per-agent drafts, message JSON with an image, or pending reaction edits. Review these files privately before sending anything again. A new pairing does not import them.

For a supervised first launch, an administrator can stage a private copy named `pending.meeseeks` directly in the Mac app home or in `tmp/` inside the iPhone app data container. Use a regular file owned by the container user, with mode `0600`. An already paired client ignores it. The unpaired client removes that staging copy after pairing. The normal file picker always leaves the selected original in place.

## Build

Use Apple silicon, stable Rust, Xcode and XcodeGen. This client has a separate Cargo workspace and lockfile. It requires read access to the private, pinned [Soft Glass Rune](https://github.com/kocherev/soft-glass-rune) dependency. Core builds separately without it. The app and UI are Rust. On iOS, a small bridge mounts UIKit text fields, buttons and the notification switch. On recent systems it uses the platform glass material. Older systems fall back to system blur. The Mac uses Soft Glass controls over Rune backdrop blur. The [bundle script](../crates/app/apple/bundle) uses Apple's build tools for the asset catalog, native app bundle, provisioning and code signature.

```sh
cd crates/app
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
export CARGO_BUILD_JOBS=2
cargo fetch --locked
cargo fmt --check
cargo clippy --offline --locked --all-targets --all-features -- -D warnings
cargo test --offline --locked --all-features
apple/bundle mac release
apple/bundle simulator preview
```

The script prints the bundle path. Without a team, the Mac and Simulator use ad hoc signatures. An unsigned iPhone package cannot run on the device. For this development pilot, first install matching Apple Development certificates and push-enabled profiles for `com.kocherev.meeseeks`. Set `MEESEEKS_TEAM` privately and run `apple/bundle mac release` and `apple/bundle iphone release`. These builds check the signed development push entitlement. Distribution needs separate signing and production APNs configuration.

### Choose an app icon

The default is `lagoon-light`. Set `MEESEEKS_APP_ICON` for one build to choose another [icon](../crates/app/apple/icons). The same choices work on Mac, Simulator and iPhone.

```sh
MEESEEKS_APP_ICON=glass-minimal apple/bundle mac release
MEESEEKS_APP_ICON=fluffy-minimal apple/bundle simulator preview
```

The other choices are `lagoon-dark`, `cloud-nine-light` and `cloud-nine-dark`. Each build uses one icon in both light and dark mode.

## Reproduce the UI checks

The **preview** build uses fixtures and a separate app identifier. It opens no device profile. Run these from `crates/app` with the build dependencies cached.

```sh
proof=$(mktemp -d)
cargo run --offline --locked --features preview -- --scene chat --theme dark --size 393x852 --scale 2 --at 1 --snap "$proof/chat.png"
cargo run --offline --locked --features preview -- --scene landscape --theme dark --size 750x198 --scale 2 --at 1 --snap "$proof/landscape.png"
cargo run --offline --locked --features preview -- --scene pair --theme light --size 393x852 --scale 2 --fps 60 --frames 154 --script checks/invitation.json --pointer --video "$proof/invitation.mp4"
cargo run --offline --locked --features preview -- --scene no-reply --theme dark --size 393x852 --scale 2 --fps 60 --frames 128 --script checks/recovery.json --pointer --video "$proof/recovery.mp4"
cargo run --offline --locked --features preview -- --scene arrival --theme dark --size 920x750 --scale 2 --fps 60 --frames 180 --video "$proof/arrival.mp4"
cargo run --offline --locked --features preview -- --scene chat --theme dark --size 920x750 --scale 2 --fps 60 --frames 180 --script checks/react.json --pointer --video "$proof/reaction.mp4"
cargo run --offline --locked --features preview -- --scene busy --theme light --size 920x750 --scale 2 --fps 60 --frames 390 --script checks/chat.json --pointer --video "$proof/chat.mp4"
cargo run --offline --locked --features preview -- --scene chat --theme dark --size 393x852 --scale 2 --fps 60 --frames 525 --script checks/appearance.json --pointer --video "$proof/appearance.mp4"
```

Check that an invalid invitation stays masked. The field and button stay in place as Chad tilts his head once. Reduce Motion disables the tilt. In the Sales recording, **Edit** must restore the text without sending a message. Use the `saved-offline`, `draft-error`, `interrupted`, `file-error` and `locked` scenes for still checks. Use `lead-update`, `lead-check`, `lead-problem`, `lead-review` and `lead-results` for the batch states. Compare `note-empty` with `note-offline` for a missing topic and an unavailable search service.

The landscape viewport models the space above the keyboard. The image, removal control, three lines of text and Send must all be visible. The arrival fixture delivers three partial updates followed by the final reply at 1.7 seconds. Only the finished bubble should appear. The reaction fixture selects the first reply with a secondary click and gives it a thumbs up. The other recordings show typing, changing characters, searching for a reply and returning to the draft. These are scripted renders. Check the keyboard, camera cutout, rotation, reconnects, locked-screen alerts and cold-start taps separately on the target devices. See the [connection tests](connectivity.md).

## Native iPhone checks

Apple’s UI testing runner uses Swift to exercise the real UIKit controls. Only the simulator preview project includes [these tests](../crates/app/checks/ChatTests.swift). Set `SIMULATOR_ID` to an available iPhone simulator and enable its software keyboard. Use the default text size for the 44-point comparison.

```sh
apple/bundle simulator preview
stage="${CARGO_TARGET_DIR:-$PWD/target}/apple/simulator/preview"
xcodebuild test -project "$stage/Meeseeks.xcodeproj" -scheme CheckChat \
  -destination "id=${SIMULATOR_ID:?Choose an iPhone simulator}" \
  -derivedDataPath "$stage/build" -configuration Debug -jobs 1 \
  -parallel-testing-enabled NO -collect-test-diagnostics never CODE_SIGN_IDENTITY=-
```

Check the screenshot attachments in the Xcode test result. Look for equal top and bottom edges on a single line, clear text above the keyboard, a masked invitation, a retained draft after search and settings, the correct reaction after a long press, and exactly one completed reply with no Stop button.

The [live portraits](../crates/app/avatars/) use the [Studio renderer](../crates/studio/) derived from open-bot-avatar. The bundle includes its [MIT notice](../crates/app/avatars/LICENSE).

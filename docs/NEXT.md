# Next assignment · Verify the Apple pilot

Chad and Sales each support [approved notes](memory.md) and [reminders](scheduling.md). Chad and Sales can run a [lead review](qualification.md). Read the [connectivity contract](connectivity.md) and [app guide](app.md). Run `make check` for Core and run the separate app checks with access to its pinned dependencies.

## Release checks

- Use an isolated account and synthetic prompts. Record the server release, app build, device, OS and network. Keep invitations and private captures outside Git.
- Run the [reply fixture](app.md#reproduce-the-ui-checks). Verify one finished bubble, no intermediate words, and no replay after reconnecting. Compare the saved answer with the final answer when the runtime also emits progress notes.
- Back up the stopped server before upgrading. Upgrade the server and both clients before the first Sales message. Check that the original conversation and pending messages still belong to Chad.
- Leave different drafts with each agent. Switch rapidly and restart. Hold a Sales turn open while Chad replies. Stop one and check the other. Tap a Sales alert from Chad and recover the matching message.
- Give Chad and Sales different notes on the same topic. Ask both agents with `/recall`, restart, change one note and check both again. Confirm that ordinary messages stay out of Hindsight and that an outage leaves local lookup available.
- Send `/qualify demo` to Chad. Check four outcomes and one final alert. Stop a second run and check both jobs. Confirm a blocked batch stays on the device until the server supports it.
- Create a reminder in Sales and leave Chad open. Close the apps, wait for delivery and tap the alert. Check both devices for one Sales reply. Verify pause, resume, cancel and restore without repeating a delivery.
- Open the same chat from both devices. Hold a reply, choose a reaction, change it on the other device and clear it. Repeat offline and after restarting. Verify one message and one model turn.
- Compare the attachment circle and message field on both platforms. Check empty, single-line, multiline, keyboard, split and compact layouts. Check alternate characters, dark appearance, reduced motion, larger type and reduced transparency.
- Switch between Wi-Fi and cellular with a request in flight. Resume after closing both apps. Measure the [delivery targets](connectivity.md#release-targets) separately from model latency.
- Verify [notifications](notifications.md) from opt-in through delivery and tap. Confirm a disabled or revoked device stops receiving new alerts.
- Follow the [recovery guide](operations.md) on an isolated host. Verify saved work, account continuity and rollback. Never connect a restored worker to real side effects during a drill.

Keep issues open until their evidence is reproducible. Measure the quality of the decisions separately from delivery. See the [roadmap](../PLAN.md).

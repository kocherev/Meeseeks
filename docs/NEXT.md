# Next assignment · Give an existing chat one reliable action

**Proof.** In a chat that predates the upgrade, say “Remind me in ten minutes to stretch.” Close both apps and restart the service before the deadline. Verify one saved reminder and one delivered message in that chat. Check the notification on each enabled device. The owner never needs to learn a command.

## Changes in order

1. **Retire the demo in a separate change.** Remove the lead review entry points from the app, terminal and [service](../crates/meeseeks/src/local/service.rs). Remove the fixed [qualification](../crates/meeseeks/src/qualification.rs) and [handoff](../crates/meeseeks/src/ledger/handoff.rs) execution paths. Preserve old reports and receipts. Test an upgrade with an unfinished job and an offline [batch](../crates/device/src/batch.rs) from an old client. Hold both for review. Never forward their contents as ordinary chat or silently discard them.
2. **Separate reminders from text parsing.** Extract the validated action from [schedule parsing](../crates/meeseeks/src/schedule.rs) and [ledger writes](../crates/meeseeks/src/ledger/reminders.rs). Let legacy requests and tool calls use the same action. Attach a tool result to the current job. Avoid creating a second user message, job or confirmation.
3. **Connect one private tool.** The [Codex adapter](../crates/meeseeks/src/codex.rs) disables integrations and refuses inbound requests. Allow only the Core-owned MCP server over local standard input and output. Verify its tool list. Keep other servers, shell, plugins and unsolicited approvals disabled. Bind the caller to the active job inside Core. Ignore any claimed identity in model input. A valid tool call still needs permission.
4. **Confirm the result.** Give Codex the trusted time and time zone. Ask only when the requested time is unclear. Save the deadline and action receipt atomically. Match retries to the original action even if the transport ID changes. Report success only after a confirmed write. Recover the receipt if the reply is lost. Surface unresolved outcomes for review.
5. **Complete the conversation.** Support listing, changing, pausing, resuming and cancelling reminders by reference. Resolve “move that to Friday” against the right conversation. Ask which reminder if several match. Keep the [delivery rules](scheduling.md) and the existing notification path.

## Why MCP first

On Codex CLI 0.177.3 a disposable local App Server test used a simulated model. A tool declared with experimental `dynamicTools` at thread creation survived a restart. Adding a tool to an older thread through `thread/resume` had no effect. Restarting with an allowlisted MCP server let the older thread call its permitted tool and receive the result with experimental APIs off. A second tool was absent from the model request. Both a read-only probe and a tool that wrote a temporary flag succeeded. The Codex workspace was read-only in both runs. The MCP process has its own access, so Core must enforce permissions on every call.

Repeat with isolated profiles and check the tool list and returned result on the same thread ID. This verifies protocol behavior only. Test real model selection and a saved reminder separately. The installed App Server schemas expose no scheduling RPC. Core already owns durable deadlines.

## Acceptance checks

- Replay a synthetic tool exchange offline. Test a restart before the action and after the write. Race an edit with cancellation and verify the cancelled reminder stays cancelled. See the [implementation references](../PLAN.md#reuse-for-the-first-tool).
- Compare a direct request, a quoted example, a question about reminders and an ambiguous time. Only the direct request should schedule anything. Test clock changes and a revoked grant.
- Lose a tool response after the write, disconnect a device and restart. Read the ledger and both clients. Verify one effect per intended action and no automatic retry of an unknown outcome. Two intentional requests may have identical text.
- Repeat with the other agent. Verify the thread, saved reminder and notification destination. No other agent may change it. Stop the model before delivery and verify the timer still fires.
- Run `make check` and the separate [app checks](app.md). Keep fixtures offline. Use synthetic requests for the live check. Record tool calls, latency, tokens, saved state and delivery counts. Archive only the test threads.

## Apple pilot regression checks

- Use an isolated account and synthetic prompts. Record the server release, app build, device, OS and network. Keep invitations and private captures outside Git.
- Run the [reply fixture](app.md#reproduce-the-ui-checks). Verify one finished bubble, no intermediate words, and no replay after reconnecting. Compare the saved answer with the final answer when the runtime also emits progress notes.
- Back up the stopped server before upgrading. Upgrade the server and both clients before the first Sales message. Check that the original conversation and pending messages still belong to Chad.
- Leave different drafts with each agent. Switch rapidly and restart. Hold a Sales turn open while Chad replies. Stop one and check the other. Tap a Sales alert from Chad and recover the matching message.
- Give Chad and Sales different notes on the same topic. Check explicit recall for both agents, restart, change one note and check both again. Confirm that ordinary messages stay out of Hindsight and that an outage leaves local lookup available.
- Create a reminder in Sales and leave Chad open. Close the apps, wait for delivery and tap the alert. Check both devices for one Sales reply. Verify pause, resume, cancel and restore without repeating a delivery.
- Open the same chat from both devices. Hold a reply, choose a reaction, change it on the other device and clear it. Repeat offline and after restarting. Verify one message and one model turn.
- Compare the attachment circle and message field on both platforms. Check empty, single-line, multiline, keyboard, split and compact layouts. Check alternate characters, dark appearance, reduced motion, larger type and reduced transparency.
- Switch between Wi-Fi and cellular with a request in flight. Resume after closing both apps. Measure the [delivery targets](connectivity.md#release-targets) separately from model latency.
- Verify [notifications](notifications.md) from opt-in through delivery and tap. Confirm a disabled or revoked device stops receiving new alerts.
- Follow the [recovery guide](operations.md) on an isolated host. Verify saved work, account continuity and rollback. Never connect a restored worker to real side effects during a drill.

Keep issues open until their evidence is reproducible. Measure the quality of the decisions separately from delivery. See the [roadmap](../PLAN.md).

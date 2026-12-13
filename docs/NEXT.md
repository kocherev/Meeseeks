# Verify the private pilot

The [three schedule types](scheduling.md) shipped to the pilot in 0.0.9. Verify real-device display and taps separately. See [release evidence](releases.md). Keep optional scripts disabled unless the owner installs approved files.

## Repeatable local checks

1. Ask Chad to summarize a synthetic decision in one minute. Change the decision after scheduling. Close the clients. Check that the due result reflects the change. Repeat with Sales and a different decision. Check both histories for one result in the right chat.
2. Set a recurring schedule. Block its agent, let a deadline pass, pause or cancel the queued task and release the agent. Verify no stale work runs. Change a paused task and resume it. Check the new time and content.
3. Stop the service before a deadline. Recover an overdue task once. Interrupt another after execution starts. Show the uncertain outcome without running it again. Check access loss, older clients, attachments and requests that only quote an example.
4. Exercise an owner-approved script with Codex absent. Reject an unapproved name, changed file or wrong agent. Check timeout, bounded output, cancellation and quiet checks. Confirm no command, secret or program path came from the model.
5. Restore a stopped backup. Keep all schedules paused until reviewed. Test the supported calendar, interval and cron rules around clock changes. Verify the result and notification counts separately.

## Release checks

1. Verify the target and approval for the [profile upgrade](operations.md#upgrade-or-roll-back). Record the installed Codex version. Take and verify a stopped backup. Upgrade the service and both clients. Confirm the chats, drafts and queued messages still belong to the original agents.
2. In Chad’s existing chat, say “Remind me in ten minutes to stretch.” Check the saved time, one confirmation and no alert yet. Quit both apps. Restart the service before the deadline. Verify one message, one alert per opted-in device and the correct chat after each tap.
3. Ask Sales for its reminders. Verify Chad’s entry is absent. Create a Sales timer. Change the time while paused, resume it and cancel it. Confirm every step from the other device.
4. In each chat, schedule a one-time summary and change the decision before the deadline. Close both apps. Verify a single final message in the correct chat on both devices. Check the alert opens the result.
5. Have one agent check a condition that is false. Check that both clients stay quiet, the server records the result and the next message still syncs. Interrupt a different test task. Verify a visible failure and a paused schedule.
6. Ask a question about reminders, quote a request and leave out the time. Check for zero new timers. Repeat after revoking a test device and after losing a receipt. Reconcile any unknown outcome before retrying.

## Repeat the iPhone upgrade on a simulator

Use a disposable iOS Simulator. Set `MEESEEKS_HOME` to a new private directory for both versions of Core. Leave the signing team, Codex login and live notification service unset. Use only synthetic messages.

1. At `a1cb5790` and `ea250563`, build Core with `cargo build --locked -p meeseeks`. Build the [app](app.md#build) from `crates/app` with `apple/bundle simulator release`. Keep both versions. Start the older Core with `serve --https 0`. Note the loopback port from `status`. Install build 7 and use a fresh [test invitation](app.md#pair-and-use). Use `meeseeks submit --agent sales "/remind in 50m Review the quote"` once and send two different reminders to Chad. Add a different draft in each chat and react to a reply. Wait for sync.
2. Quit the test app and stop Core. Using the older Core binary, run `meeseeks device DIR queue --agent sales "/remind list"` with the test app’s `Library/Application Support/Meeseeks/device` directory as `DIR`. With the app closed, check the queued request ID, the two drafts and the reaction in a read-only copy of the test cache. Keep pairing files private.
3. Install build 16 over build 7. Keep Core offline for the first launch. Wait for the app to open, then quit it. Inspect the cache only after the app releases its lock. Check that schema 3 advanced to 7 and the same rows survived. The pending message must have no new tool grant.
4. Start the newer Core with the same profile and loopback port. Reopen the app. Check that one Sales message reached Core. Add a specialist and make it the main agent with the [owner controls](agents.md#local-owner-controls). Check the roster on the phone. Restart both processes. Verify the same main agent, pairing and job count. After the roster syncs, stop both. Open the app offline once more. Check which agent is selected.
5. Stop the test app, Core and the dedicated simulator. Check that the test port closed. Verify physical delivery and taps separately on the paired hardware.

## Local regression checks

Run `make check`, the [app checks](app.md) and the [restore drill](operations.md). Use synthetic prompts in a disposable signed-in profile for real model tests. Read the ledger and both clients. Record calls, token use, latency and delivery counts. Archive only the test threads.

- [Protocol and restart](../crates/meeseeks/tests/support/reminders.rs) · Resume a thread without a saved tool policy. Refresh capabilities once. Verify the private tool list. Reject a wrong turn, forged identity and revoked device. Kill the service after the write. Retry the same request and check for one receipt.
- [Scheduling](../crates/meeseeks/tests/reminders.rs) · Test a failed receipt write, duplicate call, cancellation during an edit, clock rollback and daylight saving changes. Verify a stopped model cannot block delivery.
- [Agent tasks](../crates/meeseeks/tests/automations.rs) · Check job ownership, missed ticks, changes before execution, review after interruption and quiet results.
- [Approved scripts](../crates/meeseeks/src/local/service/scripts.rs) · Check the exact name, agent, file digest, output bounds and process cleanup.
- [Notifications](../crates/meeseeks/src/local/service/push.rs) · Keep reminder confirmations quiet. Check one alert per registered device for the due message and no replay.

## Remaining pilot checks

- After an unlocked launch, confirm the iPhone resumes both conversations. Inspect the first synchronization, the saved drafts and reaction, and routing from an authorized test notification on each device. The signed build number alone cannot prove a launch.
- Check the current [memory](memory.md) receipt, a stale edit from a second device and the selected recipient in the Apple interface. The [release exercises](releases.md) cover two disposable device sessions and [repeated compaction](continuity.md).
- Keep the computer unavailable on a host until the [worker checks](computers.md#host-preparation) pass there. Check the installed [Hindsight relay](memory.md#optional-hindsight-search) separately from Core. Verify the active search policy before promising the same recall as the isolated test environment.
- Use a synthetic account for [agent setup](agents.md), [specialist review](delegation.md), [skills](skills.md) and [connections](connections.md). Verify both clients before enabling real business feeds. Public distribution is outside this pilot.

## Apple pilot regression checks

- Use an isolated account and synthetic prompts. Record the server release, app build, device, OS and network. Keep invitations and private captures outside Git.
- Run the [reply fixture](app.md#reproduce-the-ui-checks). Verify one finished bubble, no intermediate words, and no replay after reconnecting. Compare the saved answer with the final answer when the runtime also emits progress notes.
- Leave different drafts with each agent. Switch rapidly and restart. Hold a Sales turn open while Chad replies. Stop one and check the other. Tap a Sales alert from Chad and recover the matching message.
- Give Chad and Sales different notes on the same topic. Check explicit recall for both agents, restart, change one note and check both again. Confirm that ordinary messages stay out of Hindsight and that an outage leaves local lookup available.
- Create a reminder in Sales and leave Chad open. Close the apps, wait for delivery and tap the alert. Check both devices for one Sales reply. Verify pause, resume, cancel and restore without repeating a delivery.
- Open the same chat from both devices. Hold a reply, choose a reaction, change it on the other device and clear it. Repeat offline and after restarting. Verify one message and one model turn.
- Compare the attachment circle and message field on both platforms. Check empty, single-line, multiline, keyboard, split and compact layouts. Check alternate characters, dark appearance, reduced motion, larger type and reduced transparency.
- Switch between Wi-Fi and cellular with a request in flight. Resume after closing both apps. Measure the [delivery targets](connectivity.md#release-targets) separately from model latency.
- Verify [notifications](notifications.md) from opt-in through delivery and tap. Confirm a disabled or revoked device stops receiving new alerts.
- Follow the [recovery guide](operations.md) on an isolated host. Verify saved work, account continuity and rollback. Never connect a restored worker to real side effects during a drill.

Keep issues open until their evidence is reproducible. Measure the quality of the decisions separately from delivery. See the [roadmap](../PLAN.md).

# Reminders

Ask Chad or Sales in the chat where you want the message. You can close both apps after the confirmation.

| Say | What to expect |
| --- | --- |
| “Remind me in ten minutes to stretch.” | A single confirmation in this chat and a message when the timer expires. |
| “Every weekday at 9 am in London, remind me to check the inbox.” | A repeating reminder that follows the local clock. |
| “What reminders do I have here?” | Only reminders in the current chat. |
| “Pause that one.” · “Move it to Friday at 11 am New York time.” | The saved reminder changes. A paused entry stays paused. |
| “Resume it.” · “Cancel it.” | The agent uses the existing reminder. It should ask which one if several match. |

Use one change per message. If the time or reminder is unclear, the agent should ask for the missing detail. Models can misunderstand. Check the saved list before repeating an uncertain request. A second message with the same words is a new request.

A relative delay starts when Core saves the reminder. For a time on the clock, specify the zone or set `MEESEEKS_TIME_ZONE` to an IANA name such as `America/New_York` in the **service** environment. Without a valid zone, the tool reports that the owner's zone is unknown. The clock on the server can differ from yours.

## How it works

A plain message from an updated client can use one [private tool](../crates/meeseeks/src/local/tools.rs) in the existing Codex turn. This requires a running service. Core checks the active thread, turn, original grant and device access. It picks the chat from the saved job. A list request gives the model the clock and this chat’s saved reminders. Only requested changes use the [shared scheduler](../crates/meeseeks/src/ledger/reminders.rs).

The [ledger](../crates/meeseeks/src/ledger/reminders/chat.rs) saves a change and its receipt together. A retried call returns the saved result even if its tool call ID changes. If the model loses the reply after the write, Core can finish the original job from the receipt. It puts interrupted work with no confirmed result on hold. Stopping the reply cannot undo a saved change. Ask to cancel the reminder if needed.

Use plain text without files. Update both clients and Core. Messages already in the offline queue keep their original permissions. See [device compatibility](connectivity.md).

## Command compatibility

Older clients can still use these commands with a compatible service. Commands go straight to Core and require no model.

| Send | Result |
| --- | --- |
| `/remind in 10m Check the kettle` | One reminder ten minutes after Core accepts it |
| `/remind at 2027-01-08T09:00-05:00 Check the calendar` | One reminder at the specified instant |
| `/remind daily 17:00 America/New_York Wrap up` | Every day at 5 pm in New York |
| `/remind weekdays 09:00 Europe/London Review notes` | Monday through Friday in London |
| `/remind fri 15:30 UTC Review the week` | Each Friday at 15:30 UTC |
| `/remind list` | Upcoming and paused entries in this chat |
| `/remind pause 7` · `/remind resume 7` · `/remind cancel 7` | Use the number from the confirmation or list |

Use a whole number with `s`, `m`, `h` or `d` for a delay of up to 366 days. A day is 24 hours. For a repeating reminder, use a 24-hour clock and an IANA time zone. Weekday names run from `mon` through `sun`. The first occurrence of a repeated hour wins. A missing hour moves forward by the clock change. One-time confirmations use UTC.

Keep the message to a single line of at most 512 UTF-8 bytes without attachments. Each chat can have 32 reminders, including paused ones. Cancel a reminder to free a slot. If a paused one-time reminder has expired, cancel it and set a new one.

## Delivery and recovery

Core must be running. You may close both apps. Wait for a confirmation before relying on the time. A device can queue a message offline. An absolute time that has already passed when Core receives the command needs a new time.

Core saves the message and advances the next due time in one transaction. A service restart catches up once per overdue series. Resuming a paused series skips missed dates. Restoring a backup pauses all reminders for review. Check each chat with `/remind list` before resuming.

The due message appears once in its chat. Each device that opted into [notifications](notifications.md) can receive a generic alert. Alerts can arrive late or fail. Open the chat to check the saved message. A conversational request uses Codex. A command or a due delivery uses no model turn and sends no text to the memory index. A delivery displays saved text. It cannot start work.

## Verify with the terminal

Start the service in a separate test profile with ChatGPT sign-in. Run `target/debug/meeseeks` and try the examples above. Check `target/debug/meeseeks status` after each change. Stop and restart the test service before a reminder is due. Check for one delivery in the original chat.

To check the compatible command path without Codex, send the same request twice.

```sh
m=target/debug/meeseeks
"$m" submit --agent sales --id kettle '/remind in 15s Check the kettle'
"$m" submit --agent sales --id kettle '/remind in 15s Check the kettle'
"$m" status
"$m" jobs
```

Both commands return the same receipt. After the due time, run `"$m" jobs` again. Check for one delivery in Sales. `"$m" status` shows enabled and paused counts without the messages.

Run `cargo test --locked -p meeseeks --test reminders --test restart` for offline submission, two clients, duplicate receipts, clock rollback and interrupted storage. The [restore drill](operations.md) checks that a backup cannot reactivate a reminder.

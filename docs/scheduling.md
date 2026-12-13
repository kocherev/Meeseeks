# Reminders

Send a command to Chad or Sales. The reminder belongs to that conversation. You can manage it from any paired device. Both agents can have reminders at the same time.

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

Core must be running. You may close both apps. Wait for a confirmation before relying on the time. A device can queue a command offline. An absolute time that has already passed when Core receives the command needs a new time.

Core saves the message and advances the next due time in one transaction. A service restart catches up once per overdue series. Resuming a paused series skips missed dates. Restoring a backup pauses all reminders for review. Check each chat with `/remind list` before resuming.

The due message appears once in its chat. Each device that opted into [notifications](notifications.md) can receive a generic alert. Alerts can arrive late or fail. Open the chat to check the saved message. Reminder commands and deliveries use no model turns, execute no instructions, and send no text to the memory index.

## Verify with the terminal

Start the service. In an isolated profile, send the same request twice.

```sh
m=target/debug/meeseeks
"$m" submit --agent sales --id kettle '/remind in 15s Check the kettle'
"$m" submit --agent sales --id kettle '/remind in 15s Check the kettle'
"$m" status
"$m" jobs
```

Both commands return the same receipt. After the due time, run `"$m" jobs` again. Check for one delivery in Sales. `"$m" status` shows enabled and paused counts without the messages.

Run `cargo test --locked -p meeseeks --test reminders --test restart` for offline submission, two clients, duplicate receipts, clock rollback and interrupted storage. The [restore drill](operations.md) checks that a backup cannot reactivate a reminder.

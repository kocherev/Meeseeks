# Routines and schedules

Ask the agent that should do the work. Each agent uses its own conversation. The Sales examples assume an upgraded profile that already has Sales. For a new profile, [create a specialist](agents.md) and substitute its ID. Wait for confirmation, then close the apps. Core keeps time on the server.

| Say | What to expect |
| --- | --- |
| “Remind me in ten minutes to stretch.” | A single confirmation in this chat and a message when the timer expires. |
| “Every weekday at 9 am in London, remind me to check the inbox.” | A repeating reminder that follows the local clock. |
| “In ten minutes, summarize our latest decision.” | A new turn uses the conversation at the deadline. The reply appears here. |
| “Every Friday at 4 pm in New York, write a short recap of this chat.” | The agent runs each Friday and posts its answer here. |
| “Every two hours, list the open questions from this chat.” | One task per interval, starting two hours from acceptance. |
| “Every Friday, check this week’s notes. Only tell me if a deadline moved.” | Each run checks the condition. A negative result stays in the job history. |
| “Every hour, run the approved script tally.” | Core runs the approved program for this agent without a model at the deadline. |
| “What’s scheduled here?” | Active and paused schedules for this agent. |
| “Pause that one.” · “Move it to Friday at 11 am New York time.” | The schedule changes. A paused entry stays paused. |
| “Resume it.” · “Cancel it.” | The agent uses the existing schedule. It should ask which one if several match. |

Use one change per message. If the time or target is unclear, the agent should ask for the missing detail. Models can misunderstand. Check the saved list before repeating an uncertain request. A second message with the same words is a new request.

A relative delay starts when Core saves the request. See [interval and five-field cron rules](triggers.md) for other options. For a time on the clock, specify the zone or set `MEESEEKS_TIME_ZONE` to an IANA name such as `America/New_York` in the **service** environment. Without a valid zone, the tool reports that the owner's zone is unknown. The clock on the server can differ from yours.

## What an agent can use

Each scheduled agent task is one Codex turn in the same thread. It sees the latest discussion and relevant approved notes in that agent’s scope. Tool access stays limited. It cannot schedule work, send an email, open a website or read a calendar. Ask for a result that the agent can produce from the information it has. No external memory search runs automatically.

## Approved scripts

Scripts are off by default. To use one, ask the agent which scripts it can run. Then give a name and a time. The same list, pause, move, resume and cancel controls work here. To change the program, cancel the old schedule and make a new one.

**Only install code you trust.** The program runs as the service account. It can read that account’s files and use its network access. Use a short read-only check. Put only information you want in chat on standard output. No chat text, arguments, paths or credentials from the model go to the program. The script does not inherit the service environment.

For a local test, use a separate test profile. Run these commands as the account that starts Core. They create a private temporary directory and a test program for Chad.

```sh
approved=$(mktemp -d)
export MEESEEKS_SCRIPTS="$(cd "$approved" && pwd -P)"
mkdir -m 700 "$MEESEEKS_SCRIPTS/chad"
printf '%s\n' '#!/bin/sh' 'date -u' > "$MEESEEKS_SCRIPTS/chad/clock"
chmod 700 "$MEESEEKS_SCRIPTS/chad/clock"
target/debug/meeseeks serve
```

Ask Chad “In one minute, run my approved script clock.” Verify that Chad receives the current UTC time. Ask Sales to list scripts. Sales has no access to Chad’s program.

- Set `MEESEEKS_SCRIPTS` to a real absolute directory outside the profile. Put each file in a directory named for its agent ID. The root, agent directory and file must belong to the service account with mode `0700`. Use no links. Keep each agent directory dedicated to scripts. More than 32 valid names or 128 total entries (including dot entries) disables the directory. Start with a lowercase ASCII letter. Use up to 48 lowercase letters, digits, hyphens or underscores.
- Use a standalone UTF-8 script of up to 64 KiB. Start with `#!/bin/sh` and a newline. Core checks the saved SHA-256 digest when you resume a schedule and again at launch. It sends those bytes to `/bin/sh -s` with working directory `/` and `PATH=/usr/bin:/bin`. Do not read standard input or start background work. The digest covers only this file.
- Return at most 16 KiB of plain UTF-8 text in 60 seconds. Success with blank output is quiet. Core discards standard error. A missing file, changed code, timeout, invalid output or unsuccessful exit holds the schedule for review. Stopping a script cannot undo its effects.

## Quiet checks

Tell the agent when to notify you. Include what to examine and the condition that matters. For example, “Every morning, read our approved launch notes. Only tell me if the date moves past Friday.” You can change the condition or say “Send me the result every time.”

The model evaluates the condition on every run, so a quiet run still uses a turn. Core suppresses only an explicit no-update result for a conditional task. Failures, an interrupted check or an inability to calculate the next time remain visible. Use `meeseeks jobs` and `meeseeks job ID` to inspect the run. Update both clients to keep quiet results out of chat.

## How it works

A plain message from an updated client can use one [private tool](../crates/meeseeks/src/local/tools.rs) in the existing Codex turn. This requires a running service. Core checks the active thread, turn, original grant and device access. It picks the chat from the saved job. A list request gives the model the clock and this chat’s saved schedules. Only requested changes use the [shared scheduler](../crates/meeseeks/src/ledger/reminders.rs).

The [ledger](../crates/meeseeks/src/ledger/reminders/chat.rs) saves a change and its receipt together. A retried call returns the saved result even if its tool call ID changes. If the model loses the reply after the write, Core can finish the original job from the receipt. It puts interrupted work with no confirmed result on hold. Stopping the reply cannot undo a saved change. Ask to cancel the reminder if needed.

Use plain text without files. Update both clients and Core. Messages already in the offline queue keep their original permissions. See [device compatibility](connectivity.md).

## Command compatibility

These commands manage message reminders only. They go straight to Core and require no model. Ask the agent in plain language to manage tasks.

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

Keep the message to a single line of at most 512 UTF-8 bytes without attachments. Each chat can have 32 schedules, including paused ones. Cancel a reminder to free a slot. If a paused one-time reminder has expired, cancel it and set a new one.

## Delivery and recovery

Core must be running. You may close both apps. Wait for a confirmation before relying on the time. A device can queue a message offline. An absolute time that has already passed when Core receives the command needs a new time.

Core saves a reminder delivery or queues a task together with the next deadline. One schedule can have only one pending or running task. The agent handles owner messages before waiting tasks. A long turn can delay the next task. Missed occurrences coalesce into one run. Pausing or cancelling a waiting task prevents it from starting. An edit to its text keeps its place in line.

If a task fails, gets stopped or loses access, Core pauses the schedule. It also pauses a series if it cannot find the next time. Review an interrupted run before trying again. Core never retries an uncertain outcome on its own. Change an expired one-time task to a future time before resuming it. A restored backup leaves all schedules paused.

A due reminder posts saved text without using Codex. An agent task uses Codex when due, with a five-minute limit. An approved script needs no model at execution. The result and each failure are available in the job history. Each device that opted into [notifications](notifications.md) can get a generic alert when a result is ready. Delivery can be late or fail. Open the chat to check the saved result.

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

Run `cargo test --locked -p meeseeks --test automations --test reminders --test restart` for offline submission, two clients, duplicate receipts, clock rollback and interrupted storage. The [restore drill](operations.md) checks recovery from a stopped backup.

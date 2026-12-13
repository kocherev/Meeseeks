# Recurring triggers

Use one rule per schedule. Core calculates the next deadline and stores the rule with it.

| Rule | Next deadline |
| --- | --- |
| `every 15m` | 15 minutes after Core accepts the request or processes the last occurrence |
| `cron 0 9 * * 1-5 America/New_York` | 9 am each weekday in New York |
| `cron */15 9-16 * * 1-5 Europe/London` | Each quarter hour from 9 am through 4:45 pm on London weekdays |

## Intervals

Use one whole number followed by `s`, `m`, `h` or `d`. The range is 60 seconds through 366 days. Each day is 24 elapsed hours. Confirmations show the deadline in UTC. After downtime, Core processes one overdue occurrence and starts the next interval from that poll. Use cron to stay on a local clock.

## Cron

Supply five fields in order, then an explicit IANA time zone or `UTC`. The fields are minute (0–59), hour (0–23), day of month (1–31), month (1–12) and day of week (0–7, Sunday is 0 or 7). Use `*`, lists (`9,17`), inclusive ranges (`1-5`) and positive steps on stars or ranges (`*/15`, `9-17/2`). Three-letter English month and weekday names also work.

If both day fields start with a number or name, either day can match. For example, `0 9 1 * MON` runs on Mondays and on the first of each month. If either day field starts with `*`, both must match.

Cron always selects a future minute. It skips missing local times and uses only the first occurrence of a repeated minute. In New York, a 2:30 am cron job skips the spring clock change. The existing `daily 02:30 America/New_York` rule moves to 3:30 am that day. An overdue cron series advances directly to its next future match.

Core rejects malformed rules, missing or unknown zones, and rules with no match in the next 2,928 days. This bound covers the eight-year leap-day gap around 2100. If the time zone disappears, Core pauses the series. Check the rule and zone before resuming.

## Check a rule

For a [reminder](scheduling.md), send `/remind every 15m Check queue` or `/remind cron 0 9 * * 1-5 America/New_York Review notes`. Run `cargo test --locked -p meeseeks --lib schedule::` for offline examples.

//! Resolve owner-entered times. The host's time zone never chooses a reminder's day.
use jiff::{SignedDuration, Timestamp, civil::Time, tz::TimeZone};
use meeseeks_device::reminder::{INVALID, PAST};

mod cron;

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

pub(crate) struct Schedule<'a> {
    pub due: i64,
    pub repeat: Option<&'a str>,
    pub text: &'a str,
}

fn interval(duration: &str) -> Option<i64> {
    let (digits, unit) = duration.split_at_checked(duration.len().checked_sub(1)?)?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    if !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let delta = digits.parse::<i64>().ok()?.checked_mul(seconds)?;
    (1..=366 * 86400).contains(&delta).then(|| delta * 1000)
}

fn word(s: &str) -> Option<(&str, &str)> {
    let (head, tail) = s.split_once(' ')?;
    Some((head, tail.trim_start_matches(' ')))
}

fn zone(name: &str) -> Option<TimeZone> {
    TimeZone::get(name).ok().filter(|tz| !tz.is_unknown())
}

/// Looking forward from now coalesces downtime without replaying missed occurrences.
pub(crate) fn next(rule: &str, now: i64) -> Option<i64> {
    if rule.len() >= 640 || rule.chars().any(char::is_control) {
        return None;
    }
    let (cadence, rest) = word(rule)?;
    let instant = Timestamp::from_millisecond(now).ok()?;
    if cadence == "every" {
        let delay = interval(rest).filter(|&ms| ms >= 60_000)?;
        let due = instant
            .checked_add(SignedDuration::from_millis(delay))
            .ok()?;
        return Some(due.as_millisecond());
    }
    if cadence == "cron" {
        return cron::next(rest, instant);
    }

    // Plain calendar rules shift missing times forward by the DST gap.
    let (clock, name) = word(rest)?;
    if clock.len() != 5 || clock.as_bytes()[2] != b':' {
        return None;
    }
    let time = Time::strptime("%H:%M", clock).ok()?;
    let tz = zone(name)?;
    let mut date = instant.to_zoned(tz.clone()).date();
    for _ in 0..8 {
        let day = date.weekday().to_monday_zero_offset() as usize;
        let matches = match cadence {
            "daily" => true,
            "weekdays" => day < 5,
            other => DAYS[day].eq_ignore_ascii_case(other),
        };
        if matches {
            let local = date.at(time.hour(), time.minute(), 0, 0);
            let due = tz.to_zoned(local).ok()?.timestamp().as_millisecond();
            if due > now {
                return Some(due);
            }
        }
        date = date.tomorrow().ok()?;
    }
    None
}

pub(crate) fn split(body: &str) -> Option<(&str, &str)> {
    if body.len() > 640 || body.chars().any(char::is_control) {
        return None;
    }
    let (kind, mut text) = word(body)?;
    let fields = match kind {
        "in" | "at" | "every" => 1,
        "cron" => 6,
        _ => 2,
    };
    for _ in 0..fields {
        text = word(text)?.1;
    }
    Some((body[..body.len() - text.len()].trim_end(), text))
}

pub(crate) fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
}

pub(crate) fn resolve<'a>(
    when: &'a str,
    text: &'a str,
    now: i64,
) -> Result<Schedule<'a>, &'static str> {
    if when.len() + text.len() >= 640 || when.chars().any(char::is_control) || !valid_text(text) {
        return Err(INVALID);
    }
    let (kind, value) = word(when).ok_or(INVALID)?;
    let (due, repeat) = match kind {
        "in" => (
            now.checked_add(interval(value).ok_or(INVALID)?)
                .ok_or(INVALID)?,
            None,
        ),
        "at" => {
            if value.contains('[') || value.contains(char::is_whitespace) {
                return Err(INVALID);
            }
            let time = value.parse::<Timestamp>().map_err(|_| INVALID)?;
            (time.as_millisecond(), None)
        }
        _ => (next(when, now).ok_or(INVALID)?, Some(when)),
    };
    if due <= now {
        return Err(PAST);
    }
    Ok(Schedule { due, repeat, text })
}

pub(crate) fn display(due: i64, rule: Option<&str>) -> String {
    let Ok(ts) = Timestamp::from_millisecond(due) else {
        return "Check the saved time".into();
    };
    let utc = ts.strftime("%Y-%m-%d %H:%M:%S UTC");
    if let Some(rule) = rule {
        if rule.starts_with("every ") {
            return format!("{utc} · {rule}");
        }
        if let Some((_, name)) = rule.rsplit_once(' ')
            && let Some(tz) = zone(name)
        {
            return format!("{} · {rule}", ts.to_zoned(tz).strftime("%b %-d %H:%M %Z"));
        }
    }
    utc.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str, now: i64) -> Result<Schedule<'_>, &'static str> {
        let (when, text) = split(body).ok_or(INVALID)?;
        resolve(when, text, now)
    }

    fn at(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn intervals_start_from_acceptance_and_advance_once_from_a_late_poll() {
        let now = at("2026-03-08T06:55:00.123Z");
        let spec = parse("every 15m Check queue", now).unwrap();
        assert_eq!(spec.repeat, Some("every 15m"));
        assert_eq!(spec.text, "Check queue");
        assert_eq!(spec.due, now + 900_000);
        assert!(display(spec.due, spec.repeat).ends_with("UTC · every 15m"));
        let late = now + 7_200_100;
        assert_eq!(next(spec.repeat.unwrap(), late), Some(late + 900_000));
        assert_eq!(next("every 60s", now), Some(now + 60_000));
        assert_eq!(next("every 1h", now), Some(now + 3_600_000));
        assert_eq!(next("every 366d", now), Some(now + 366 * 86_400_000));
        assert_eq!(next("every 1m", i64::MAX), None);
        assert_eq!(next("every 1m", Timestamp::MAX.as_millisecond()), None);
    }

    #[test]
    fn cron_keeps_the_zone_and_skips_missed_minutes() {
        let rule = "cron 0 9 * * 1-5 America/New_York";
        let spec = parse(
            "cron 0 9 * * 1-5 America/New_York Check queue",
            at("2026-03-06T14:00Z"),
        )
        .unwrap();
        assert_eq!(spec.repeat, Some(rule));
        assert_eq!(spec.text, "Check queue");
        assert_eq!(spec.due, at("2026-03-09T13:00Z"));
        assert!(display(spec.due, spec.repeat).contains("09:00 EDT · cron 0 9"));
        assert_eq!(
            next(rule, at("2026-03-12T13:10Z")),
            Some(at("2026-03-13T13:00Z"))
        );
        for (rule, now, expected) in [
            (
                "cron * * * * * UTC",
                "2026-12-31T23:59:59.999Z",
                "2027-01-01T00:00Z",
            ),
            (
                "cron */15 9-12,15 * MAR MON-FRI UTC",
                "2026-03-09T12:45Z",
                "2026-03-09T15:00Z",
            ),
            (
                "cron 0 0 29 2 * UTC",
                "2096-02-29T00:00Z",
                "2104-02-29T00:00Z",
            ),
            (
                "cron 0 0 1 * 7 UTC",
                "2026-03-05T00:00Z",
                "2026-03-08T00:00Z",
            ),
            (
                "cron 0 0 1 * 0 UTC",
                "2026-03-30T00:00Z",
                "2026-04-01T00:00Z",
            ),
        ] {
            assert_eq!(next(rule, at(now)), Some(at(expected)), "{rule}");
        }
        assert_eq!(
            next("cron * * * * * UTC", Timestamp::MAX.as_millisecond()),
            None
        );
    }

    #[test]
    fn cron_skips_gaps_and_uses_only_the_first_occurrence_of_a_fold() {
        for (fields, now, expected) in [
            ("30 2", "2026-03-08T06:59Z", "2026-03-09T06:30Z"),
            ("* *", "2026-03-08T06:59Z", "2026-03-08T07:00Z"),
            ("30 1", "2026-11-01T04:00Z", "2026-11-01T05:30Z"),
            ("30 1", "2026-11-01T05:30Z", "2026-11-02T06:30Z"),
            ("* *", "2026-11-01T06:10Z", "2026-11-01T07:00Z"),
        ] {
            let rule = format!("cron {fields} * * * America/New_York");
            assert_eq!(
                next(&rule, at(now)),
                Some(at(expected)),
                "{rule} after {now}"
            );
        }
        assert_eq!(
            next(
                "cron 15 2 * * * Australia/Lord_Howe",
                at("2026-10-03T15:00Z")
            ),
            Some(at("2026-10-04T15:15Z"))
        );
    }

    #[test]
    fn reject_invalid_or_unreachable_recurrences() {
        let now = at("2026-01-01T00:00Z");
        for rule in [
            "every 0s",
            "every 59s",
            "every 367d",
            "every 9223372036854775807h",
            "every -1m",
            "every +5m",
            "every 1.5m",
            "every 1h30m",
            "every 1h UTC",
            "cron @daily UTC",
            "cron 0 9 * * 1-5",
            "cron 0 0 9 * * 1-5 UTC",
            "cron 0 9 * * 1-5 UTC extra",
            "cron 0 9 * * 1-5 Etc/Unknown",
            "cron 0 9 * * * Unknown/Place",
            "cron 0 9 * * * +05:00",
            "cron 60 9 * * * UTC",
            "cron */0 * * * * UTC",
            "cron 0 24 * * * UTC",
            "cron 0 9 * * 5-1 UTC",
            "cron 0 9 * * 8 UTC",
            "cron 0 9 31 2 * UTC",
            "cron 0 9 * * * UTC ",
            "cron 0,,30 9 * * * UTC",
            "cron 0 9 * * * UTC\nrun",
        ] {
            assert!(
                matches!(resolve(rule, "Check queue", now), Err(INVALID)),
                "{rule}"
            );
        }
    }

    #[test]
    fn calendar_preserves_wall_time_through_gaps_folds_and_weekends() {
        let cases = [
            ("daily 02:30", "2026-03-08T06:59Z", "2026-03-08T07:30Z"),
            ("daily 02:30", "2026-03-08T07:30Z", "2026-03-09T06:30Z"),
            ("daily 01:30", "2026-11-01T04:00Z", "2026-11-01T05:30Z"),
            ("daily 01:30", "2026-11-01T05:30Z", "2026-11-02T06:30Z"),
            ("weekdays 09:00", "2026-03-06T14:00Z", "2026-03-09T13:00Z"),
            ("fri 09:00", "2026-03-06T14:00Z", "2026-03-13T13:00Z"),
        ];
        for (rule, now, expected) in cases {
            assert_eq!(
                next(&format!("{rule} America/New_York"), at(now)),
                Some(at(expected))
            );
        }
    }

    #[test]
    fn explicit_times_never_guess_a_zone_or_wrap_an_interval() {
        let now = at("2026-11-01T05:30Z");
        assert_eq!(
            parse("at 2026-11-01T01:30-05:00 Tea", now).unwrap().due,
            now + 3_600_000
        );
        assert_eq!(parse("in 1m Tea", now + 999).unwrap().due, now + 60_999);
        assert!(matches!(
            parse("at 2026-11-01T01:30-04:00 Tea", now),
            Err(PAST)
        ));
        for bad in [
            "in 0s Tea",
            "in -1h Tea",
            "in 99999999999999999d Tea",
            "in 9223372036854775807s Tea",
            "in -9223372036854775808s Tea",
            "in +5s Tea",
            "in 2h",
            "in 4é Hello",
            "at 2026-11-01T01:30 Tea",
            "daily 25:00 UTC Tea",
            "weekly 18:00 UTC Tea",
            "daily 12:00 Unknown/Place Tea",
            "daily 12:00 Etc/Unknown Tea",
            "at 2026-12-01T09:00-05:00[Asia/Tokyo] Tea",
            "in 5m Tea\n/qualify demo",
        ] {
            assert!(parse(bad, now).is_err(), "{bad}");
        }
    }
}

//! Resolve owner-entered times. The host's time zone never chooses a reminder's day.
use jiff::{Timestamp, civil::Time, tz::TimeZone};
use meeseeks_device::reminder::{INVALID, PAST};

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

/// Use the first instance of a repeated hour and shift a missing time by the DST gap.
/// Looking forward from now coalesces downtime without moving tomorrow's wall clock.
pub(crate) fn next(rule: &str, now: i64) -> Option<i64> {
    let (cadence, rest) = word(rule)?;
    let (clock, zone) = word(rest)?;
    if clock.len() != 5 || clock.as_bytes()[2] != b':' {
        return None;
    }
    let time = Time::strptime("%H:%M", clock).ok()?;
    let tz = TimeZone::get(zone).ok()?;
    if tz.is_unknown() {
        return None;
    }
    let mut date = Timestamp::from_millisecond(now)
        .ok()?
        .to_zoned(tz.clone())
        .date();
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
    let (kind, rest) = word(body)?;
    let (_, tail) = word(rest)?;
    let text = if matches!(kind, "in" | "at") {
        tail
    } else {
        word(tail)?.1
    };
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
    if let Some(rule) = rule
        && let Some((_, name)) = rule.rsplit_once(' ')
        && let Ok(zone) = TimeZone::get(name)
    {
        return format!("{} · {rule}", ts.to_zoned(zone).strftime("%b %-d %H:%M %Z"));
    }
    ts.strftime("%Y-%m-%d %H:%M:%S UTC").to_string()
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

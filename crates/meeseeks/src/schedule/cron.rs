use cronp::{CivilDateTime, Schedule, Vixie};
use jiff::{Timestamp, tz::AmbiguousOffset};

pub(super) fn next(rule: &str, now: Timestamp) -> Option<i64> {
    let (fields, name) = rule.rsplit_once(' ')?;
    if fields.split_ascii_whitespace().count() != 5 {
        return None;
    }
    let schedule = Schedule::<Vixie>::parse(fields).ok()?;
    let calendar = schedule.calendar()?;
    let zone = super::zone(name)?;
    let local = now.to_zoned(zone.clone()).datetime();
    let dates = std::iter::successors(Some(local.date()), |date| date.tomorrow().ok());
    let hours = (0..24).filter(|&h| calendar.admits_hour(h));
    let minutes = (0..60).filter(|&m| calendar.admits_minute(m));

    // Check one admitted time per date. Eight years spans the leap-day gap around 2100.
    let first_hour = hours.clone().next()?;
    let first_minute = minutes.clone().next()?;
    for date in dates.take(8 * 366 + 1) {
        let probe = CivilDateTime::new(
            date.year().try_into().ok()?,
            date.month() as u8,
            date.day() as u8,
            first_hour,
            first_minute,
            0,
        )
        .ok()?;
        if !calendar.matches(probe) {
            continue;
        }
        for hour in hours.clone() {
            if date == local.date() && hour < local.hour() as u8 {
                continue;
            }
            for minute in minutes.clone() {
                let candidate = date.at(hour as i8, minute as i8, 0, 0);
                if candidate <= local {
                    continue;
                }
                let time = zone.to_ambiguous_timestamp(candidate);
                if matches!(time.offset(), AmbiguousOffset::Gap { .. }) {
                    continue;
                }
                let due = time.earlier().ok()?;
                if due > now {
                    return Some(due.as_millisecond());
                }
            }
        }
    }
    None
}

//! Times as the human's clock shows them. Everything else counts seconds in UTC.

use jiff::civil::Date;
use jiff::{Timestamp, ToSpan, Zoned, tz::TimeZone};

/// `2026-12-26 14:05`
pub fn local(seconds: u64) -> String {
    let time = i64::try_from(seconds).ok().and_then(|s| Timestamp::from_second(s).ok()).unwrap_or_default();
    time.to_zoned(TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string()
}

/// When a day starts and ends: `today`, `yesterday` or `2026-12-25`.
pub fn day(text: &str) -> Option<(u64, u64)> {
    let today = Zoned::now().date();
    let date: Date = match text {
        "today" => today,
        "yesterday" => today.yesterday().ok()?,
        date => date.parse().ok()?,
    };
    let start = |d: Date| u64::try_from(d.to_zoned(TimeZone::system()).ok()?.timestamp().as_second()).ok();
    Some((start(date)?, start(date.checked_add(1.day()).ok()?)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_follow_each_other() {
        let (yesterday, today) = (day("yesterday").unwrap(), day("today").unwrap());
        assert_eq!(yesterday.1, today.0);
        // A day is an hour shorter or longer when the clocks change.
        assert!((23 * 3600..=25 * 3600).contains(&(today.1 - today.0)));
        assert!(local(today.0).ends_with(" 00:00") || local(today.0).ends_with(" 01:00"));
        assert_eq!(day("2026-12-25").map(|d| local(d.0)[..10].to_owned()).as_deref(), Some("2026-12-25"));
        assert_eq!((day("soon"), day("2026-13-01")), (None, None));
    }
}

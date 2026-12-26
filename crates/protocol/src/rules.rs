//! What the human decided about a key: when to be asked, and for how long.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// When the human is asked. A new host always asks. Later values ask less.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Also before every `run` that uses the key.
    EveryRun,
    /// Once for each project.
    #[default]
    Once,
    /// Every project may use it on the hosts that were already approved.
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    pub ask: Ask,
    /// Seconds until an approval expires.
    pub lasts: Option<u64>,
}

pub const HOUR: u64 = 3600;
pub const DAY: u64 = 24 * HOUR;
const LONGEST: u64 = 365 * DAY;

impl Rules {
    pub fn valid(&self) -> bool {
        self.lasts.is_none_or(|s| (HOUR..=LONGEST).contains(&s))
    }

    /// Whether these give agents more than `old` did, which only the human may do.
    pub fn looser_than(&self, old: &Rules) -> bool {
        self.ask > old.ask || self.lasts.unwrap_or(u64::MAX) > old.lasts.unwrap_or(u64::MAX)
    }

    /// When an approval given now ends, in seconds since 1970.
    pub fn expires(&self) -> Option<u64> {
        self.lasts.map(|s| now() + s)
    }
}

/// Seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `8h`, `7d` or `never`.
pub fn parse_lasts(text: &str) -> Option<Option<u64>> {
    if text == "never" {
        return Some(None);
    }
    let (number, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let unit = match unit {
        "h" => HOUR,
        "d" => DAY,
        _ => return None,
    };
    let lasts = Some(number.parse::<u64>().ok()?.checked_mul(unit)?);
    Rules { lasts, ..Default::default() }.valid().then_some(lasts)
}

/// How long a rule lasts, exactly: `8 hours`, `7 days`.
pub fn span(seconds: u64) -> String {
    match seconds {
        s if s.is_multiple_of(DAY) => count(s / DAY, "day"),
        s => count(s.div_ceil(HOUR), "hour"),
    }
}

/// How much time is left, rounded up: `40 minutes`, `7 days`.
pub fn left(until: u64) -> String {
    match until.saturating_sub(now()) {
        s if s > 47 * HOUR => count(s.div_ceil(DAY), "day"),
        s if s > 2 * HOUR => count(s.div_ceil(HOUR), "hour"),
        s => count(s.div_ceil(60).max(1), "minute"),
    }
}

fn count(n: u64, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_lasts("8h"), Some(Some(8 * HOUR)));
        assert_eq!(parse_lasts("7d"), Some(Some(7 * DAY)));
        assert_eq!(parse_lasts("never"), Some(None));
        for bad in ["", "h", "0h", "7", "366d", "-1d", "7é", "99999999999999999999d", "99999999999999999d"] {
            assert_eq!(parse_lasts(bad), None, "{bad}");
        }
        assert_eq!([DAY, 7 * DAY, HOUR, 50 * HOUR].map(span), ["1 day", "7 days", "1 hour", "50 hours"]);
        // The clock may move on by a second in between, so none of these is at an edge.
        let texts = [0, 90, 90 * 60 - 5, 20 * HOUR - 5, 2 * DAY - 5, 7 * DAY - 4 * HOUR].map(|s| left(now() + s));
        assert_eq!(texts, ["1 minute", "2 minutes", "90 minutes", "20 hours", "2 days", "7 days"]);
    }

    #[test]
    fn looser() {
        let rules = |ask, lasts| Rules { ask, lasts };
        let usual = rules(Ask::Once, Some(DAY));
        for more in [rules(Ask::Never, Some(DAY)), rules(Ask::Once, None), rules(Ask::EveryRun, Some(2 * DAY))] {
            assert!(more.looser_than(&usual), "{more:?}");
        }
        for less in [usual, rules(Ask::EveryRun, Some(DAY)), rules(Ask::Once, Some(HOUR))] {
            assert!(!less.looser_than(&usual), "{less:?}");
        }
    }
}

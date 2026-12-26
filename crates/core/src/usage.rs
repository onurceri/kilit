use crate::Usage;
use std::time::{SystemTime, UNIX_EPOCH};

fn today() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400)
}

impl Usage {
    pub fn today(&self, project: &str) -> u32 {
        if self.day == today() { self.counts.get(project).copied().unwrap_or(0) } else { 0 }
    }

    pub fn today_in_all(&self) -> u32 {
        if self.day == today() { self.counts.values().fold(0, |sum, n| sum.saturating_add(*n)) } else { 0 }
    }

    pub fn count(&mut self, project: &str) {
        if self.day != today() {
            *self = Usage { day: today(), counts: Default::default() };
        }
        *self.counts.entry(project.into()).or_default() += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_day_starts_at_zero() {
        let mut usage = Usage::default();
        ["/a", "/a", "/b"].iter().for_each(|p| usage.count(p));
        assert_eq!((usage.today("/a"), usage.today("/b"), usage.today_in_all()), (2, 1, 3));
        usage.day -= 1;
        assert_eq!((usage.today("/a"), usage.today_in_all()), (0, 0));
        usage.count("/a");
        assert_eq!((usage.today("/a"), usage.today("/b"), usage.today_in_all()), (1, 0, 1));
    }
}

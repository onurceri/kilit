//! Remembers when keys were asked for and used, on this computer only. It never decides
//! anything: if it cannot be written, keys work as before.

use crate::files::create_private;
use kilit_protocol::history::{Event, Filter, Happened, History, Pause, Project, Reason};
use kilit_protocol::{DAY, now, valid_host};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;
use std::sync::Mutex;

/// Whichever ends first.
const LONGEST: u64 = 30 * DAY;
const MOST: usize = 10_000;
/// So many go at once when there are too many, because the whole file is written again.
const BATCH: usize = 500;

/// The first line of the file. The others are one event each.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Head {
    since: u64,
    /// The last time it was off, without an end while it is.
    #[serde(default)]
    pause: Option<Pause>,
    #[serde(default)]
    damaged: bool,
}

impl Head {
    fn on(&self) -> bool {
        self.pause.is_none_or(|p| p.until.is_some())
    }
}

struct State {
    head: Head,
    events: VecDeque<Event>,
    /// The file still has events that ended.
    ended: bool,
    /// The file has a first line from here.
    begun: bool,
    /// The file lacks something that is in here.
    behind: bool,
}

/// The history of one user of the computer.
pub(crate) struct Log {
    path: PathBuf,
    state: Mutex<State>,
}

impl Log {
    pub fn open(path: PathBuf) -> Self {
        let fresh = Head { since: now(), pause: None, damaged: false };
        let (head, events) = match fs::read(&path) {
            Ok(data) => read(&data, fresh),
            Err(e) => (Head { damaged: e.kind() != ErrorKind::NotFound, ..fresh }, VecDeque::new()),
        };
        let log = Self { path, state: Mutex::new(State { head, events, ended: false, begun: false, behind: false }) };
        log.tidy();
        log
    }

    /// Takes what ended out of the file, too, and writes what could not be written before.
    pub fn tidy(&self) {
        self.tidy_up(&mut self.state.lock().unwrap());
    }

    fn tidy_up(&self, s: &mut State) {
        s.forget_old();
        if s.behind || s.ended {
            self.rewrite(s);
        }
    }

    pub fn add(
        &self,
        what: Happened,
        name: &str,
        project: &str,
        tool: Option<&str>,
        hosts: &[String],
        reason: Option<Reason>,
    ) {
        let mut s = self.state.lock().unwrap();
        if !s.head.on() {
            return;
        }
        // A host can be made up of anything, so only what looks like one is kept.
        let hosts = hosts.iter().filter(|h| valid_host(h)).cloned().collect();
        let (name, project, tool) = (name.into(), Project::of(project), tool.map(str::to_owned));
        let event = Event { time: now(), what, name, project, tool, hosts, reason };
        let line = serde_json::to_string(&event).unwrap_or_default();
        s.events.push_back(event);
        s.forget_old();
        // The first line has to be there before any event.
        if s.behind || s.ended || !s.begun {
            self.rewrite(&mut s);
        } else {
            let write = || fs::File::options().append(true).open(&self.path)?.write_all(format!("{line}\n").as_bytes());
            s.behind = write().is_err();
        }
    }

    pub fn find(&self, filter: &Filter, limit: usize) -> History {
        let mut s = self.state.lock().unwrap();
        self.tidy_up(&mut s);
        let mut found = History {
            on: s.head.on(),
            pause: s.head.pause.filter(|p| p.until.is_none_or(|t| t > s.head.since)),
            since: s.head.since,
            incomplete: s.behind || s.head.damaged,
            kept: s.events.len() as u32,
            counts: Default::default(),
            events: vec![],
        };
        for e in s.events.iter().rev().filter(|e| filter.matches(e)) {
            *found.counts.entry(e.what).or_default() += 1;
            if found.events.len() < limit {
                found.events.push(e.clone());
            }
        }
        found
    }

    /// What happens while it is off stays unknown. What is there stays there.
    pub fn keep(&self, on: bool) -> Result<(), String> {
        self.change(|s| match (&mut s.head.pause, on) {
            (Some(Pause { until: until @ None, .. }), true) => *until = Some(now()),
            (_, true) | (Some(Pause { until: None, .. }), false) => {}
            (pause, false) => *pause = Some(Pause { from: now(), until: None }),
        })
    }

    pub fn clear(&self) -> Result<(), String> {
        self.change(|s| {
            s.events.clear();
            let pause = (!s.head.on()).then(|| Pause { from: now(), until: None });
            s.head = Head { since: now(), pause, damaged: false };
        })
    }

    /// Deletes the file, too.
    pub fn remove(&self) -> Result<(), String> {
        self.clear()?;
        let mut s = self.state.lock().unwrap();
        s.begun = false;
        fs::remove_file(&self.path).map_err(|e| format!("cannot delete the history: {e}"))
    }

    fn change(&self, f: impl FnOnce(&mut State)) -> Result<(), String> {
        let mut s = self.state.lock().unwrap();
        f(&mut s);
        self.rewrite(&mut s);
        if s.behind { Err("cannot write the history".into()) } else { Ok(()) }
    }

    /// Replaces the file in one step, so that a crash never leaves half of it.
    fn rewrite(&self, s: &mut State) {
        let write = || -> io::Result<()> {
            let mut text = serde_json::to_string(&s.head)? + "\n";
            for e in &s.events {
                text += &(serde_json::to_string(e)? + "\n");
            }
            let new = self.path.with_extension("new");
            create_private(&new)?.write_all(text.as_bytes())?;
            fs::rename(&new, &self.path)
        };
        s.behind = write().is_err();
        if !s.behind {
            (s.ended, s.begun) = (false, true);
        }
    }
}

impl State {
    fn forget_old(&mut self) {
        let oldest = now().saturating_sub(LONGEST);
        self.head.since = self.head.since.max(oldest);
        while self.events.front().is_some_and(|e| e.time < oldest) {
            self.events.pop_front();
            self.ended = true;
        }
        if self.events.len() > MOST {
            self.events.drain(..self.events.len() + BATCH - MOST);
            self.head.since = self.events[0].time;
            self.ended = true;
        }
    }
}

/// Damaged lines are left out, and remembered.
fn read(data: &[u8], fresh: Head) -> (Head, VecDeque<Event>) {
    let mut lines = data.split(|b| *b == b'\n').filter(|l| !l.is_empty());
    let head = lines.next().and_then(|l| serde_json::from_slice(l).ok());
    let mut head = head.unwrap_or(Head { damaged: true, ..fresh });
    let mut events = VecDeque::new();
    for line in lines {
        match serde_json::from_slice(line) {
            Ok(event) => events.push_back(event),
            Err(_) => head.damaged = true,
        }
    }
    (head, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(log: &Log, name: &str) {
        log.add(Happened::Used, name, "/work/shop", Some("Codex"), &["fal.run".into()], None);
    }

    fn all(log: &Log) -> History {
        log.find(&Filter::default(), usize::MAX)
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("history-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stays_after_a_restart_and_can_be_stopped_and_cleared() {
        let dir = folder("restart");
        let open = || Log::open(dir.join("history"));
        let log = open();
        used(&log, "A_KEY");
        used(&log, "B_KEY");
        let log = open();
        used(&log, "C_KEY");
        let names: Vec<_> = all(&log).events.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["C_KEY", "B_KEY", "A_KEY"], "the newest first");
        log.keep(false).unwrap();
        used(&log, "D_KEY");
        let log = open();
        used(&log, "D_KEY");
        assert!(!all(&log).on && all(&log).kept == 3 && all(&log).pause.unwrap().until.is_none());
        log.clear().unwrap();
        assert!(!all(&open()).on && all(&open()).kept == 0, "it stays off");
        log.keep(true).unwrap();
        assert!(all(&log).pause.is_none(), "nothing was off since it was cleared");
        used(&log, "E_KEY");
        assert!(all(&open()).counts[&Happened::Used] == 1 && !all(&log).incomplete);
        log.remove().unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        used(&log, "F_KEY");
        assert_eq!(all(&open()).kept, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_30_days_and_10_000_events() {
        let dir = folder("limits");
        let path = dir.join("history");
        let line = |time: u64| {
            let project = Project::of("/a");
            let e = Event {
                time,
                what: Happened::Used,
                name: "A".into(),
                project,
                tool: None,
                hosts: vec![],
                reason: None,
            };
            serde_json::to_string(&e).unwrap() + "\n"
        };
        let head = |since| serde_json::to_string(&Head { since, pause: None, damaged: false }).unwrap() + "\n";
        let (old, edge) = (now() - LONGEST - 1, now() - LONGEST + 60);
        fs::write(&path, head(old) + &line(old) + &line(edge)).unwrap();
        let in_file = || fs::read_to_string(&path).unwrap().lines().count() - 1;
        let log = Log::open(path.clone());
        assert_eq!(in_file(), 1, "the old one is gone from the file before anyone asks");
        let found = all(&log);
        assert_eq!((found.kept, found.events[0].time), (1, edge));
        assert!(found.since > old);

        // Without anything that happens, and while it is off, it ends in the file, too.
        log.keep(false).unwrap();
        log.state.lock().unwrap().events[0].time = old;
        log.tidy();
        assert_eq!(in_file(), 0);

        let start = now() - 20_000;
        let many: String = (0..MOST as u64).map(|i| line(start + i)).collect();
        fs::write(&path, head(start) + &many).unwrap();
        let log = Log::open(path.clone());
        used(&log, "NEW");
        let found = all(&log);
        assert_eq!((found.kept as usize, found.since), (MOST - BATCH, start + BATCH as u64 + 1));
        assert_eq!(found.events[0].name, "NEW");
        for more in 1..=BATCH + 1 {
            used(&log, "NEW");
            let expected = if more <= BATCH { MOST - BATCH + more } else { MOST - BATCH };
            assert_eq!(all(&log).kept as usize, expected);
            if more >= BATCH {
                assert_eq!(in_file(), expected, "never more than the limit");
            }
        }
        assert_eq!(all(&Log::open(path)).kept as usize, MOST - BATCH);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn says_when_something_may_be_missing() {
        let dir = folder("broken");
        let path = dir.join("history");
        let log = Log::open(path.clone());
        used(&log, "A");
        fs::File::options().append(true).open(&path).unwrap().write_all(b"{\"time\":1,\"wha").unwrap();
        let again = Log::open(path.clone());
        assert!(all(&again).incomplete && all(&again).kept == 1);

        // The folder is gone, so nothing can be written. Later it can, and nothing was lost.
        let log = Log::open(dir.join("gone/history"));
        used(&log, "A");
        assert!(all(&log).incomplete && log.clear().is_err());
        used(&log, "B");
        fs::create_dir(dir.join("gone")).unwrap();
        assert!(!all(&log).incomplete);
        assert_eq!(all(&Log::open(dir.join("gone/history"))).kept, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_host_names_are_kept() {
        let dir = folder("hosts");
        let log = Log::open(dir.join("history"));
        let hosts = ["fal.run".to_owned(), "placeholder_not_a_real_key_1.fal.run".into(), "a b".into()];
        log.add(Happened::Used, "A", "/a", None, &hosts, None);
        assert_eq!(all(&log).events[0].hosts, ["fal.run"]);
        fs::remove_dir_all(dir).unwrap();
    }
}

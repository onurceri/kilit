//! When keys were asked for and used. The page asks for everything once and filters it here,
//! with the same rules as the service.

use super::*;
use crate::{HANDLE, update};
use kilit_client::{call, time, unexpected};
use kilit_protocol::Response;
use kilit_protocol::history::{Event, Filter, Happened, History, Project};
use std::collections::{BTreeMap, BTreeSet};
use std::thread;

/// How many events of a day are shown at first, and how many more each time.
const ROWS: usize = 100;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Time,
    Key,
    Project,
    Tool,
    Result,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Span {
    #[default]
    All,
    Today,
    Yesterday,
    Week,
}

/// With the width that each needs while nothing is chosen.
const PARTS: [(Part, &str, f32); 5] = [
    (Part::Time, "Time", 60.0),
    (Part::Key, "Key", 54.0),
    (Part::Project, "Project", 74.0),
    (Part::Tool, "Tool", 57.0),
    (Part::Result, "Result", 69.0),
];

const SPANS: [(Span, &str); 4] =
    [(Span::All, "All"), (Span::Today, "Today"), (Span::Yesterday, "Yesterday"), (Span::Week, "7 days")];

#[derive(Default)]
pub struct Activity {
    /// Without the time, which `span` says.
    pub filter: Filter,
    pub span: Span,
    /// Whose choices are open.
    pub menu: Option<Part>,
    /// The days that the human opened or closed.
    pub days: BTreeMap<String, bool>,
    /// Pages of `ROWS` beyond the first, for each day.
    pub more: BTreeMap<String, usize>,
    /// Nothing until the first answer.
    pub found: Option<Result<History, String>>,
}

/// What can be chosen: nothing for all of them, then the values with their names.
type Choices = Vec<(Option<String>, String)>;

impl Activity {
    fn wanted(&self) -> Filter {
        let (from, until) = match self.span {
            Span::All => (None, None),
            Span::Today | Span::Yesterday => {
                let day = time::day(if self.span == Span::Today { "today" } else { "yesterday" });
                (day.map(|d| d.0), day.map(|d| d.1))
            }
            Span::Week => (Some(now().saturating_sub(7 * DAY)), None),
        };
        Filter { from, until, ..self.filter.clone() }
    }

    fn chosen(&self, part: Part) -> Option<String> {
        match part {
            Part::Time => {
                SPANS.iter().find(|(s, _)| *s == self.span && *s != Span::All).map(|(_, name)| (*name).to_owned())
            }
            Part::Key => self.filter.name.clone(),
            Part::Project => self.filter.project.clone(),
            Part::Tool => self.filter.tool.clone(),
            Part::Result => self.filter.what.map(|w| w.word().to_owned()),
        }
    }

    fn choose(&mut self, part: Part, value: Option<String>) {
        match part {
            Part::Time => {
                self.span =
                    SPANS.iter().find(|(_, n)| Some(*n) == value.as_deref()).map_or(Span::All, |(span, _)| *span);
            }
            Part::Key => self.filter.name = value,
            Part::Project => self.filter.project = value,
            Part::Tool => self.filter.tool = value,
            Part::Result => {
                self.filter.what = Happened::ALL.iter().find(|(_, w)| Some(*w) == value.as_deref()).map(|(h, _)| *h);
            }
        }
        self.menu = None;
        self.more.clear();
    }

    /// Everything that is in the history, so that no choice needs to be typed.
    fn choices(&self, part: Part, s: &State) -> Choices {
        let events = self.events();
        let mut all: Vec<_> = match part {
            Part::Time => SPANS[1..].iter().map(|(_, n)| (Some((*n).to_owned()), (*n).to_owned())).collect(),
            Part::Key => {
                let names: BTreeSet<_> = events.iter().map(|e| &e.name).collect();
                names.into_iter().map(|n| (Some(n.clone()), n.clone())).collect()
            }
            Part::Project => {
                let projects: BTreeSet<_> = events.iter().map(|e| &e.project).collect();
                projects.into_iter().map(|p| (Some(p.id.clone()), project_name(p, events, s))).collect()
            }
            Part::Tool => {
                let tools: BTreeSet<_> = events.iter().map(|e| e.tool.as_deref()).collect();
                tools
                    .into_iter()
                    .map(|t| (Some(t.unwrap_or_default().into()), t.unwrap_or("Unknown tool").into()))
                    .collect()
            }
            Part::Result => Happened::ALL.iter().map(|(_, w)| (Some((*w).to_owned()), capital(w))).collect(),
        };
        // From a key's page it can be one that nothing happened to.
        if let Some(chosen) = self.chosen(part).filter(|c| all.iter().all(|(v, _)| v.as_ref() != Some(c))) {
            all.push((Some(chosen.clone()), chosen));
        }
        all.insert(0, (None, "All".into()));
        all
    }

    /// The newest first.
    pub fn matching(&self) -> Vec<&Event> {
        let wanted = self.wanted();
        self.events().iter().filter(|e| wanted.matches(e)).collect()
    }

    fn events(&self) -> &[Event] {
        self.found.as_ref().and_then(|f| f.as_ref().ok()).map_or(&[], |f| &f.events)
    }
}

/// Folders with the same name also need the folder that they are in. Only its id is in the
/// history, so the path is known only while a key still belongs to the project.
fn project_name(p: &Project, events: &[Event], s: &State) -> String {
    if events.iter().all(|e| e.project.label != p.label || e.project.id == p.id) {
        return p.label.clone();
    }
    let known = s.keys.iter().flat_map(|k| &k.projects).find(|a| Project::of(&a.project) == *p);
    let place = known.map_or(p.id.clone(), |a| short(split_path(&a.project).1));
    format!("{} ({place})", p.label)
}

fn capital(word: &str) -> String {
    let (first, rest) = word.split_at(1);
    first.to_uppercase() + rest
}

/// Opens the page, for one key or for all.
pub fn start(s: &mut State, tx: &mut Tx, name: Option<String>) {
    s.message = None;
    s.limit_of = None;
    s.keep_open = true;
    s.activity = Some(Activity { filter: Filter { name, ..Filter::default() }, ..Activity::default() });
    load();
    tx.focus("back", false);
}

pub fn ask() -> Result<History, String> {
    match call(&Request::History { filter: Filter::default(), limit: u32::MAX })? {
        Response::History(found) => Ok(found),
        other => Err(unexpected(other)),
    }
}

/// Asks the service again without blocking the window.
pub fn load() {
    if HANDLE.get().is_none() {
        return;
    }
    thread::spawn(|| {
        let found = ask();
        update(|s| {
            if let Some(activity) = &mut s.activity {
                activity.found = Some(found);
            }
        });
    });
}

/// One step back. Returns whether there was one.
pub fn leave(s: &mut State, tx: &mut Tx) -> bool {
    let Some(activity) = &mut s.activity else { return false };
    if activity.menu.take().is_none() {
        s.activity = None;
        s.message = None;
        tx.focus(if s.open.is_some() && !s.wide.get() { "key-activity" } else { "activity" }, false);
    }
    true
}

/// The width of the button below.
pub(super) const WIDTH: f32 = 92.0;

/// The button that opens the page, for one key or for all.
pub(super) fn button(key: &'static str, name: Option<String>, k: Look) -> El {
    let spoken = name.as_ref().map_or("Show when keys were used".into(), |n| format!("Show when {n} was used"));
    square(key, &spoken, &CLOCK, k)
        .w(WIDTH)
        .gap(6.0)
        .on_press(move |s: &mut State, tx: &mut Tx| start(s, tx, name.clone()))
        .child(text("Activity").font(type_::LABEL).color(k.t.text).a11y_hidden())
}

/// The same in a wide window, where the list stays beside the page.
pub(super) fn row_in_sidebar(chosen: bool, k: Look) -> El {
    let t = &k.t;
    row()
        .key("activity")
        .role("button")
        .label("Show when keys were used")
        .a11y_selected(chosen)
        .focusable(true)
        .w_full()
        .h(CONTROL)
        .px(space::S2)
        .gap(space::S2)
        .center_y()
        .radius(radius::MD)
        .fill(if chosen { t.control_track } else { t.control_track.alpha(0.0) })
        .hover(t.hover)
        .press(t.press)
        .on_press(|s: &mut State, tx: &mut Tx| {
            if s.adding.is_some() && !s.busy {
                s.stop_adding();
            }
            start(s, tx, None);
        })
        .child(row().w(SMALL_BADGE).center().child(icon(&CLOCK, 16.0).color(t.text_secondary)))
        .child(text("Activity").font(type_::TITLE).color(t.text).a11y_hidden())
}

pub(super) fn page(s: &State, activity: &Activity, k: Look) -> El {
    let t = &k.t;
    let plain = |value: String| text(value).font(type_::LABEL).color(t.text_secondary).wrap().w(k.inner);
    let label = match s.wide.get() {
        true => "Close",
        false if s.open.is_some() => "Key",
        false => "Keys",
    };
    let back = back_to(label, "Back to the keys", k, |s, tx| {
        if let Some(a) = &mut s.activity {
            a.menu = None;
        }
        leave(s, tx);
    });
    let found = activity.found.as_ref().and_then(|f| f.as_ref().ok());
    let events = activity.matching();
    let about = match found {
        Some(found) if found.kept > 0 => numbers(&events),
        _ => "When keys were asked for and used".into(),
    };
    let filtered = PARTS.iter().any(|(part, ..)| activity.chosen(*part).is_some());
    let clear = filtered.then(|| {
        let spoken = "Remove all filters".into();
        let clear = |s: &mut State, _: &mut Tx| {
            if let Some(a) = &mut s.activity {
                (a.filter, a.span, a.menu) = (Filter::default(), Span::All, None);
                a.more.clear();
            }
        };
        (row().mr(-space::S2).child(small_button("clear-filters".into(), "Show all", spoken, k.accent, t, clear)), 60.0)
    });
    let top = col()
        .w_full()
        .px(PAD)
        .pb(space::S3)
        .gap(space::S2)
        .child(row().w_full().child(back))
        .child(header(None, "Activity".into(), about, clear, k.inner, k))
        .child(filters(s, activity, k));

    let mut page = scrolled("page").gap(space::S3);
    if let Some(Err(message)) = &activity.found {
        page = page.child(alert("failed", message.clone(), true, k.inner, k));
    }
    if let Some(found) = found {
        if found.incomplete {
            let note = "Some events may be missing, because the history could not be written or read completely.";
            page = page.child(alert("incomplete", note.into(), true, k.inner, k));
        }
        if let Some(pause) = found.pause {
            let from = time::local(pause.from);
            let note = match pause.until {
                Some(until) => format!("The history was off from {from} to {}.", time::local(until)),
                None => format!("The history is off since {from}. Nothing new is written down."),
            };
            page = page.child(alert("pause", note, false, k.inner, k));
        }
        let nothing = |key: &'static str, title: &str, about: &str| {
            let notice = notice(tile_of(&CLOCK, k), title, &[about], None, None, k);
            col().key(key).w_full().grow(1.0).pt(PAD).child(notice)
        };
        if found.kept == 0 {
            page = page.child(nothing("empty", "No activity yet", "It shows here when a key is asked for or used."));
        } else if events.is_empty() {
            page = page.child(nothing("none", "Nothing matches these filters", "Change a filter, or show all events."));
        } else {
            page = page.child(days(activity, &events, &found.events, s, k));
        }
    }

    let about = "Kept for at most 30 days and only on this computer. The tool is a guess, and a program reports its \
                 own project.";
    let message = s.message.as_ref().map(|m| plain(m.clone()).key("note").color(k.danger));
    let end =
        footer(k).children(message).child(plain(about.into()).key("kept")).children(found.map(|f| controls(f, k)));
    col().key("history").w_full().grow(1.0).min_h(0.0).child(top).child(page).child(end)
}

/// One line of buttons, and the choices of the one that is open. What is chosen gets the room
/// that the others leave.
fn filters(s: &State, activity: &Activity, k: Look) -> El {
    let t = &k.t;
    const GAP: f32 = 6.0;
    let set = |part: Part| activity.chosen(part).is_some();
    let taken: f32 = PARTS.iter().filter(|(part, ..)| !set(*part)).map(|(.., width)| width).sum();
    let share = (k.inner - taken - GAP * (PARTS.len() - 1) as f32)
        / PARTS.iter().filter(|(part, ..)| set(*part)).count().max(1) as f32;
    let part = |&(part, label, width): &(Part, &'static str, f32)| {
        let open = activity.menu == Some(part);
        let chosen = activity.chosen(part);
        let on = chosen.is_some();
        let now = activity.choices(part, s).into_iter().find(|(v, _)| *v == chosen).map_or("All".into(), |(_, n)| n);
        // About as wide as the text.
        let width = if on { (now.chars().count() as f32 * 8.5 + 32.0).max(width).min(share) } else { width };
        let shown = if on { now.clone() } else { label.to_owned() };
        row()
            .key(format!("by {label}"))
            .role("button")
            .label(format!("{label}: {now}. Change this"))
            .expanded(open)
            .focusable(true)
            .w(width)
            .h(28.0)
            .px(space::S2)
            .gap(space::S1)
            .center_y()
            .radius(radius::MD)
            .fill(t.card)
            .border(1.0, if open || on { k.accent } else { t.separator })
            .hover(t.hover)
            .press(t.press)
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let Some(a) = &mut s.activity {
                    a.menu = (a.menu != Some(part)).then_some(part);
                }
            })
            .child(text(shown).font(type_::LABEL).color(t.text).truncate().grow(1.0).min_w(0.0).a11y_hidden())
            .child(icon(&DOWN, 10.0).color(t.text_secondary))
    };
    const ROW: f32 = 28.0;
    let menu = activity.menu.map(|part| {
        let chosen = activity.chosen(part);
        let options = activity.choices(part, s).into_iter().map(|(value, name)| {
            let on = value == chosen;
            row()
                .key(format!("pick {name}"))
                .role("button")
                .label(format!("{name}{}", if on { ", chosen" } else { "" }))
                .focusable(true)
                .w_full()
                .h(ROW)
                .px(space::S2)
                .center_y()
                .radius(radius::SM)
                .fill(if on { t.control_track } else { t.control_track.alpha(0.0) })
                .hover(t.hover)
                .press(t.press)
                .on_press(move |s: &mut State, _: &mut Tx| {
                    if let Some(a) = &mut s.activity {
                        a.choose(part, value.clone());
                    }
                })
                .child(text(name).font(type_::LABEL).color(t.text).truncate().grow(1.0).min_w(0.0).a11y_hidden())
        });
        let options: Vec<_> = options.collect();
        let height = (options.len() as f32 * ROW + 2.0 * space::S1 + 2.0).min(6.5 * ROW);
        card(t)
            .key("choices")
            .h(height)
            .px(space::S1)
            .py(space::S1)
            .scroll(ScrollSpec { stick_bottom: false })
            .children(options)
    });
    col().w_full().gap(space::S2).child(row().w_full().gap(GAP).children(PARTS.iter().map(part))).children(menu)
}

/// Uses, apart from what did not send a key. The filters tell the rest apart.
fn numbers(events: &[&Event]) -> String {
    let count = |what| events.iter().filter(|e| e.what == what).count();
    let used = match count(Happened::Used) {
        1 => "Used once".into(),
        n => format!("Used {n} times"),
    };
    let (blocked, declined) = (count(Happened::Blocked), count(Happened::Declined));
    let others = events.len() - count(Happened::Used) - blocked - declined;
    let other = if others == 1 { "other event" } else { "other events" };
    let rest = [(blocked, "blocked"), (declined, "declined"), (others, other)];
    let rest = rest.iter().filter(|(n, _)| *n > 0).map(|(n, what)| format!(" · {n} {what}"));
    used + &rest.collect::<String>()
}

/// The events under the day they belong to, so that each one only needs its time. Only the
/// newest day is open until the human opens others. Each day has its own limit, so that a busy
/// one does not hide the events of the others.
fn days(activity: &Activity, events: &[&Event], all: &[Event], s: &State, k: Look) -> El {
    let t = &k.t;
    let day = |seconds| time::local(seconds)[..10].to_owned();
    let today = day(now());
    let yesterday = time::day("yesterday").map(|(from, _)| day(from));
    let mut list = col().key("events").role("list").label("Events, newest first").w_full().gap(space::S2);
    for (i, events) in events.chunk_by(|a, b| day(a.time) == day(b.time)).enumerate() {
        let day = day(events[0].time);
        let open = activity.days.get(&day).copied().unwrap_or(i == 0);
        let name = match &day {
            d if *d == today => "Today",
            d if Some(d) == yesterday.as_ref() => "Yesterday",
            d => d,
        };
        let id = day.clone();
        let heading = heading(format!("day {day}"), name, events.len(), open, k)
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let Some(a) = &mut s.activity {
                    a.days.insert(id.clone(), !open);
                }
            })
            .child(text(events.len().to_string()).font(type_::LABEL).color(t.text_secondary).a11y_hidden());
        let pages = activity.more.get(&day).copied().unwrap_or(0) + 1;
        let shown = if open { events.len().min(ROWS * pages) } else { 0 };
        let rows = events[..shown].iter().enumerate().flat_map(|(i, e)| {
            let separator = (i > 0).then(|| line(t));
            separator.into_iter().chain([event(e, all, s, k)])
        });
        let rows = (shown > 0).then(|| card(t).children(rows));
        let hidden = if open { events.len() - shown } else { 0 };
        let more = (hidden > 0).then(|| {
            let label = format!("Show {} more", hidden.min(ROWS));
            let spoken = format!("{label} of {name}");
            let id = day.clone();
            let more = move |s: &mut State, _: &mut Tx| {
                if let Some(a) = &mut s.activity {
                    *a.more.entry(id.clone()).or_default() += 1;
                }
            };
            row().w_full().center().child(small_button(format!("more {day}"), &label, spoken, k.accent, t, more))
        });
        list = list.child(col().w_full().gap(space::S1).child(heading).children(rows).children(more));
    }
    list
}

fn event(e: &Event, all: &[Event], s: &State, k: Look) -> El {
    let t = &k.t;
    let color = match e.what {
        Happened::Used | Happened::Approved => k.success,
        Happened::Blocked | Happened::Declined => k.danger,
        Happened::Requested | Happened::Revoked => t.text_secondary,
    };
    let mut about = vec![project_name(&e.project, all, s), e.tool.clone().unwrap_or("Unknown tool".into())];
    about.extend((!e.hosts.is_empty()).then(|| e.hosts.join(", ")));
    let (about, at) = (about.join(" · "), time::local(e.time));
    let why = e.reason.map(|r| capital(r.words()));
    let spoken = [Some(e.name.clone()), Some(e.what.word().into()), Some(about.clone()), why.clone(), Some(at.clone())];
    let small = |value: String, color| text(value).font(type_::LABEL).color(color).a11y_hidden();
    let width = k.inner - 2.0 * space::S3 - 2.0 - SMALL_BADGE - space::S2;
    let first = row()
        .w_full()
        .gap(space::S2)
        .center_y()
        .child(text(e.name.clone()).font(type_::TITLE).color(t.text).truncate().grow(1.0).min_w(0.0).a11y_hidden())
        .child(small(capital(e.what.word()), color))
        .child(small(at[11..].to_owned(), t.text_secondary));
    row()
        .role("listitem")
        .label(spoken.into_iter().flatten().collect::<Vec<_>>().join(", "))
        .w_full()
        .px(space::S3)
        .py(space::S2)
        .gap(space::S2)
        .center_y()
        .child(badge(Provider::of_hosts(&e.hosts), SMALL_BADGE, k))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(first)
                .child(small(about, t.text_secondary).wrap_anywhere().w(width))
                .children(why.map(|why| small(why, t.text_secondary).wrap().w(width))),
        )
}

fn controls(found: &History, k: Look) -> El {
    let t = &k.t;
    let on = found.on;
    let (label, spoken) =
        if on { ("Turn off", "Stop writing the history") } else { ("Turn on", "Write the history again") };
    let keep = edge_button("keep", label, spoken.into(), t.text, t, move |s: &mut State, _: &mut Tx| {
        send_change(s, Request::KeepHistory { on: !on });
    });
    let spoken = "Delete the history. Keys and access stay".into();
    let clear = edge_button("clear", "Delete history", spoken, k.danger, t, |s: &mut State, _: &mut Tx| {
        send_change(s, Request::ClearHistory);
    });
    let since = format!("Known since {}", time::local(found.since));
    let since = text(since).key("since").font(type_::LABEL).color(t.text_secondary).grow(1.0).min_w(0.0);
    row().key("controls").w_full().center_y().gap(space::S2).child(since).child(keep).child(clear)
}

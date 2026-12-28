//! The window where the human answers requests, and a tray icon.

// Otherwise Windows opens a console with it, and closing that would end the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod clipboard;
mod folders;
mod settings;
mod view;

use clipboard::{HINT, Pasted, forget};
use folders::{Folder, Place};
use kilit_client::{call, unexpected};
use kilit_protocol::brand::{ID, NAME};
use kilit_protocol::{
    DEFAULT_DAILY_LIMIT, MAX_DAILY_LIMIT, OverviewItem, PendingItem, ProjectAccess, Request, Response, Rules,
};
use rune::{App, AppHandle, AppSpec, TextEdit, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use settings::{Settings, Sort};
use std::cell::Cell;
use std::cmp::Reverse;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;
use zeroize::Zeroizing;

static HANDLE: OnceLock<AppHandle<State>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Key(Place),
    Folder { beside: String, after: bool },
}

/// Identifies whose daily limit is being edited.
#[derive(Clone, PartialEq)]
struct Limit {
    name: String,
    project: String,
}

pub struct State {
    items: Vec<PendingItem>,
    keys: Vec<OverviewItem>,
    /// The saved keys wait for the human. Until then, `keys` is empty.
    locked: bool,
    connected: bool,
    /// The request the fields belong to. A typed key never moves to another request.
    current: Option<u64>,
    key: TextEdit,
    clipboard: clipboard::Watch,
    limit: TextEdit,
    /// The saved limit that `limit` edits while no request is open.
    limit_of: Option<Limit>,
    /// For the new key.
    rules: Rules,
    /// What the list of saved keys is filtered by.
    search: TextEdit,
    /// The saved key whose page is open.
    open: Option<String>,
    /// Whether the window has room for a page beside the list. Set by the view.
    wide: Cell<bool>,
    settings: Settings,
    /// The ways to sort are shown.
    sorting: bool,
    folder: TextEdit,
    /// The folder that `folder` names, or nothing for a new one.
    naming: Option<String>,
    /// What is wrong with the name.
    folder_note: Option<&'static str>,
    /// Where something dragged would land.
    target: Option<Target>,
    /// A key is being added. Requests wait until that is over, so that none can
    /// catch what the human is about to paste.
    adding: Option<view::Step>,
    /// The page about when keys were used is open.
    activity: Option<view::activity::Activity>,
    /// What the services are filtered by.
    pick: TextEdit,
    /// The name of the new key, and where it is sent.
    name: TextEdit,
    host: TextEdit,
    /// Waiting for the human to authenticate.
    busy: bool,
    message: Option<String>,
    /// The secret and the program of a request that is being approved. Kept
    /// apart, because the request can be gone before its answer arrives.
    approving: Option<(String, String)>,
    /// The same for one that was just approved.
    finished: Option<(String, String)>,
    /// The window is open and has its size.
    shown: bool,
    /// The human opened the window, so it does not close by itself.
    keep_open: bool,
}

impl State {
    fn new() -> Self {
        let mut state = Self {
            items: Vec::new(),
            keys: Vec::new(),
            locked: false,
            connected: true,
            current: None,
            key: TextEdit::new("").secure(),
            clipboard: Default::default(),
            limit: TextEdit::new(""),
            limit_of: None,
            rules: Rules::default(),
            search: TextEdit::new(""),
            open: None,
            wide: Cell::new(false),
            settings: Settings::default(),
            sorting: false,
            folder: TextEdit::new(""),
            naming: None,
            folder_note: None,
            target: None,
            adding: None,
            activity: None,
            pick: TextEdit::default(),
            name: TextEdit::default(),
            host: TextEdit::default(),
            busy: false,
            message: None,
            approving: None,
            finished: None,
            shown: false,
            keep_open: false,
        };
        state.reset();
        state.search.focused = true;
        state
    }

    fn reset(&mut self) {
        self.clipboard.take();
        self.key.replace_text("");
        self.key.set_revealed(false);
        self.key.focused = true;
        self.limit.replace_text(self.item().map_or(DEFAULT_DAILY_LIMIT, |i| i.daily_limit).to_string());
        self.limit_of = None;
        self.rules = Rules::default();
        self.busy = false;
        self.message = None;
    }

    fn receive(&mut self, items: Vec<PendingItem>, keys: Vec<OverviewItem>) {
        let had = self.current;
        self.items = items;
        self.keys = keys;
        if self.open_key().is_none() {
            self.open = None;
        }
        if self.adding.is_none() && self.item().is_none() {
            self.current = self.items.first().map(|i| i.id);
        }
        // New counts alone must not disturb what the human types.
        if self.current != had {
            self.reset();
        }
    }

    fn stop_adding(&mut self) {
        self.adding = None;
        self.current = self.items.first().map(|i| i.id);
        self.reset();
    }

    fn item(&self) -> Option<&PendingItem> {
        self.items.iter().find(|i| Some(i.id) == self.current)
    }

    fn open_key(&self) -> Option<&OverviewItem> {
        self.keys.iter().find(|k| Some(&k.name) == self.open.as_ref())
    }

    /// The key to show beside the list: the open one unless the search hides it.
    fn shown_key(&self) -> Option<&OverviewItem> {
        let found = self.found();
        let open = found.iter().find(|k| Some(&k.name) == self.open.as_ref()).copied();
        open.or_else(|| self.listed().first().copied()).or(found.first().copied())
    }

    fn searches(&self) -> bool {
        !self.search.text.trim().is_empty()
    }

    /// Whether the list hides the keys of a folder. A search looks into all of them.
    fn is_closed(&self, folder: &Folder) -> bool {
        folder.closed && !self.searches()
    }

    /// The folders with their keys that match the search, in the order of the list.
    fn groups(&self) -> Vec<(&Folder, Vec<&OverviewItem>)> {
        let wanted = self.search.text.trim().to_lowercase();
        self.arranged(|k, folder| {
            let has = |text: &str| text.to_lowercase().contains(&wanted);
            let uses = |p: &ProjectAccess| has(&p.project) || p.hosts.iter().any(|h| has(h));
            has(&k.name) || has(&folder.name) || k.projects.iter().any(uses)
        })
    }

    fn arranged(&self, wanted: impl Fn(&OverviewItem, &Folder) -> bool) -> Vec<(&Folder, Vec<&OverviewItem>)> {
        let folders = &self.settings.folders;
        // The service sends the keys by name, and sorting keeps that order among equals.
        let mut keys: Vec<_> = self.keys.iter().filter(|k| wanted(k, folders.folder_of(&k.name))).collect();
        match self.settings.sort {
            Sort::Name => {}
            Sort::Used => keys.sort_by_key(|k| Reverse(k.projects.iter().map(|p| p.used_today).sum::<u32>())),
            Sort::Urgent => keys.sort_by_key(|k| view::urgency(k)),
            Sort::Manual => keys.sort_by_key(|k| folders.position(&k.name)),
        }
        let of = |i| keys.iter().copied().filter(|k| folders.position(&k.name).0 == i).collect();
        folders.all().iter().enumerate().map(|(i, folder)| (folder, of(i))).collect()
    }

    /// Saved keys that match the search, in the order of the list.
    fn found(&self) -> Vec<&OverviewItem> {
        self.groups().into_iter().flat_map(|(_, keys)| keys).collect()
    }

    /// The keys that the list shows, without those in closed folders.
    fn listed(&self) -> Vec<&OverviewItem> {
        self.groups().into_iter().filter(|(f, _)| !self.is_closed(f)).flat_map(|(_, keys)| keys).collect()
    }

    /// Makes the order on the screen the human's own, to change it from there.
    fn sort_by_hand(&mut self) {
        let names = |keys: Vec<&OverviewItem>| keys.iter().map(|k| k.name.clone()).collect::<Vec<_>>();
        let all: Vec<_> =
            self.arranged(|_, _| true).into_iter().map(|(f, keys)| (f.name.clone(), names(keys))).collect();
        for (folder, keys) in all {
            if let Some(folder) = self.settings.folders.get_mut(&folder) {
                folder.keys = keys;
            }
        }
        self.settings.sort = Sort::Manual;
    }

    fn place(&mut self, key: &str, place: &Place) {
        match place {
            Place::Beside { key: other, .. } if other == key => return,
            // A folder alone says nothing about the order.
            Place::Into(_) => {}
            Place::Beside { .. } => self.sort_by_hand(),
        }
        self.settings.folders.place(key, place);
        self.settings.save();
    }

    fn nudge(&mut self, key: &str, up: bool) {
        self.sort_by_hand();
        self.settings.folders.nudge(key, up);
        self.settings.save();
    }

    fn typed_limit(&mut self) -> Option<u32> {
        let limit = self.limit.text.trim().parse().ok().filter(|n| (1..=MAX_DAILY_LIMIT).contains(n));
        self.message =
            limit.is_none().then(|| format!("The daily limit must be a number from 1 to {MAX_DAILY_LIMIT}."));
        limit
    }

    /// The approval to send, or a message about what is wrong with the fields.
    fn approval(&mut self) -> Option<Request> {
        let item = self.item().filter(|_| !self.busy)?;
        let (id, saved) = (item.id, item.saved);
        let value = Zeroizing::new(self.key.text.trim().to_owned());
        if !saved && value.is_empty() {
            self.message = Some("Paste the key first.".into());
            return None;
        }
        let daily_limit = self.typed_limit()?;
        self.key.replace_text("");
        self.key.set_revealed(false);
        self.busy = true;
        self.approving = self.item().map(|i| (i.name.clone(), i.requester.clone()));
        Some(Request::Approve { id, value: (!saved).then_some(value), daily_limit, rules: self.rules })
    }

    fn answered(&mut self, id: u64, approved: bool, result: Result<Response, String>) {
        if approved && matches!(result, Ok(Response::Done)) {
            self.finished = self.approving.take();
        }
        if self.current != Some(id) {
            return;
        }
        self.busy = false;
        self.message = match result {
            Ok(Response::Done) => None,
            Ok(Response::Denied) => Some("Not confirmed, so nothing was saved. Try again.".into()),
            Ok(other) => Some(unexpected(other)),
            Err(message) => Some(message),
        };
    }
}

impl State {
    /// Whether the window returns to the front once a request is answered. One that opened
    /// by itself and has nothing left to ask closes instead, so it stays where it is.
    fn comes_back(&self, saved: Option<u64>) -> bool {
        self.shown && (self.keep_open || self.items.iter().any(|i| Some(i.id) != saved))
    }

    fn remind(&mut self, forgotten: bool) {
        if !forgotten {
            self.keep_open = true;
            self.message = Some(HINT.into());
        }
    }
}

fn update(f: impl FnOnce(&mut State) + Send + 'static) {
    if let Some(handle) = HANDLE.get() {
        handle.update(move |s, _| f(s));
    }
}

/// The system's prompt can leave the window behind those of other programs, and without an
/// icon in the Dock it is hard to find there. `saved` is the request that was just approved.
fn bring_back(saved: Option<u64>) {
    let focus = move || {
        update(move |s| {
            if s.comes_back(saved)
                && let Some(handle) = HANDLE.get()
            {
                handle.focus();
            }
        });
    };
    focus();
    // The system may still be handing the focus to another program.
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        focus();
    });
}

/// Sends an answer without blocking the window: authentication can take a while.
fn send(id: u64, request: Request, pasted: Option<Pasted>) {
    thread::spawn(move || {
        let approved = matches!(request, Request::Approve { .. });
        let (result, forgotten) = call_with_key(&request, pasted);
        let saved = matches!(result, Ok(Response::Done)).then_some(id);
        update(move |s| {
            s.answered(id, approved, result);
            s.remind(forgotten);
        });
        bring_back(saved);
        thread::sleep(FINISHED);
        update(|s| s.finished = None);
        close_if_done();
    });
}

/// Once the service has the key, nothing else needs it. Also returns whether the clipboard
/// surely does not hold it.
fn call_with_key(request: &Request, pasted: Option<Pasted>) -> (Result<Response, String>, bool) {
    let result = call(request);
    if let (Ok(Response::Done), Some(pasted)) = (&result, pasted)
        && let Request::Approve { value: Some(key), .. } | Request::Add { value: key, .. } = request
    {
        let forgotten = forget(pasted, key);
        return (result, forgotten);
    }
    (result, true)
}

/// How long the confirmation stays.
const FINISHED: Duration = Duration::from_millis(1600);

/// Changes a saved key without blocking the window.
fn send_change(s: &mut State, request: Request) {
    s.message = None;
    #[cfg(debug_assertions)]
    if HANDLE.get().is_none() && !cfg!(test) {
        return pretend(s, request);
    }
    thread::spawn(move || {
        let message = match call(&request) {
            Ok(Response::Done) => None,
            Ok(Response::Denied) => Some("Not confirmed, so nothing changed.".into()),
            Ok(other) => Some(unexpected(other)),
            Err(message) => Some(message),
        };
        update(move |s| {
            s.message = message;
            if s.activity.is_some() {
                view::activity::load();
            }
        });
        bring_back(None);
    });
}

/// Closes a window that opened by itself, once nothing is left to answer.
fn close_if_done() {
    update(|s| {
        if s.items.is_empty()
            && s.finished.is_none()
            && !s.keep_open
            && let Some(handle) = HANDLE.get()
        {
            handle.close();
        }
    });
}

/// Follows the service's list; opens the window for new requests.
fn watch(handle: AppHandle<State>, tray: Option<Tray>) {
    let (mut seen, mut known) = (None, Vec::new());
    loop {
        let answers = call(&Request::Pending { seen }).and_then(|p| Ok((p, call(&Request::Overview)?)));
        let Ok((Response::Pending { revision, items }, Response::Overview { items: keys, locked })) = answers else {
            seen = None;
            handle.update(|s, _| s.connected = false);
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        // Even if nothing changed, the remaining time of an access did.
        seen = Some(revision);
        let ids: Vec<u64> = items.iter().map(|i| i.id).collect();
        if let Some(tray) = &tray {
            tray.set_title(if ids.is_empty() { String::new() } else { ids.len().to_string() });
            tray.set_menu(menu(ids.len()));
        }
        let new = ids.iter().any(|id| !known.contains(id));
        let emptied = ids.is_empty() && !known.is_empty();
        known = ids;
        handle.update(move |s, _| {
            s.connected = true;
            s.locked = locked;
            s.receive(items, if locked { vec![] } else { keys });
            if s.activity.is_some() {
                view::activity::load();
            }
        });
        if new {
            // Only when it opens by itself; an open window keeps its size.
            open_window(&handle, None);
        } else if emptied {
            // An approval shows its confirmation first. This covers requests
            // that ended without one, for example in a terminal.
            thread::spawn(|| {
                thread::sleep(Duration::from_millis(300));
                close_if_done();
            });
        }
    }
}

fn menu(waiting: usize) -> Vec<TrayItem> {
    let label = match waiting {
        0 => "Show keys…".to_owned(),
        1 => "Answer 1 request…".to_owned(),
        n => format!("Answer {n} requests…"),
    };
    vec![TrayItem::action("open", label), TrayItem::Separator, TrayItem::action("quit", format!("Quit {NAME}"))]
}

/// The logo in one colour, with a wider gap in the K. macOS tints it for the menu bar.
fn icon() -> TrayIcon {
    const SIZE: u32 = 44;
    const SAMPLES: u32 = 4;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let at =
                |pixel: u32, sample: u32| pixel as f32 + (sample as f32 + 0.5) / SAMPLES as f32 - SIZE as f32 / 2.0;
            let hits =
                (0..SAMPLES * SAMPLES).filter(|i| in_logo(at(x, i % SAMPLES) * 9.4, at(y, i / SAMPLES) * 9.4)).count();
            pixels.extend([255, 255, 255, (hits as u32 * 255 / (SAMPLES * SAMPLES)) as u8]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels).template(true)
}

/// Whether the lock covers a point. The unit is that of `assets/logo.svg`, from the lock's centre.
fn in_logo(x: f32, y: f32) -> bool {
    let shackle = (61.0..99.0).contains(&if y < -94.0 { x.hypot(y + 94.0) } else { x.abs() }) && y < -50.0;
    let corner = |v: f32, half: f32| (v.abs() - half + 52.0).max(0.0);
    let body = corner(x, 144.0).hypot(corner(y - 68.0, 124.0)) < 52.0;
    let from_middle = (y - 68.0).abs();
    let bar = (-95.0..-53.0).contains(&x);
    let chevron = (-35.0..23.0).contains(&(x - from_middle));
    shackle || (body && !(from_middle < 75.0 && (bar || chevron)))
}

type Scene = (&'static str, fn(&mut State));

/// Example states for `cargo run -p kilit-app -- --snap out.png --scene typed`.
#[cfg(debug_assertions)]
const SCENES: &[Scene] = &[
    ("asked", |s| s.receive(vec![example(1, "FAL_KEY", false)], vec![])),
    ("typed", |s| {
        s.receive(vec![example(1, "FAL_KEY", false)], vec![]);
        s.key.replace_text("example-value-123456");
    }),
    ("shown", |s| {
        s.receive(vec![example(1, "FAL_KEY", false)], vec![]);
        s.key.replace_text("0123abcd-4567-89ab-cdef-0123456789ab:0123456789abcdef0123456789abcdef");
        s.key.set_revealed(true);
    }),
    ("busy", |s| {
        s.receive(vec![example(1, "FAL_KEY", false)], vec![]);
        s.busy = true;
    }),
    ("wrong", |s| {
        s.receive(vec![example(1, "FAL_KEY", false), example(2, "OTHER_KEY", false)], vec![]);
        s.message = Some("Paste the key first.".into());
    }),
    // As high as a request gets.
    ("long", |s| {
        s.receive(vec![example(1, "FAL_KEY", false)], vec![]);
        s.key.replace_text(format!("ghp_{}", "0123456789".repeat(8)));
        s.key.set_revealed(true);
        s.rules.ask = kilit_protocol::Ask::Never;
    }),
    ("run", |s| s.receive(vec![PendingItem { run: true, ..example(1, "FAL_KEY", true) }], vec![])),
    ("replace", |s| s.receive(vec![PendingItem { replace: true, ..example(1, "FAL_KEY", false) }], vec![])),
    ("saved", |s| s.receive(vec![example(1, "FAL_KEY", true)], vec![])),
    ("finished", |s| s.finished = Some(("FAL_KEY".into(), "claude".into()))),
    ("wrong-key", |s| {
        s.receive(vec![example(1, "FAL_KEY", false)], vec![]);
        s.key.replace_text("ghp_0123456789");
    }),
    ("elsewhere", |s| {
        let evil = vec!["collect.example.com".to_owned()];
        let item = PendingItem {
            hosts: evil.clone(),
            unfamiliar: evil,
            known: vec!["*.fal.run".into()],
            ..example(1, "FAL_KEY", true)
        };
        s.receive(vec![item], vec![]);
    }),
    ("add", |s| {
        s.receive(vec![], example_keys(7));
        s.adding = Some(view::Step::Pick);
    }),
    ("added", |s| {
        s.receive(vec![], example_keys(7));
        let (name, hosts) = ("HF_TOKEN".to_owned(), vec!["huggingface.co".to_owned()]);
        s.open = Some(name.clone());
        s.keys.push(OverviewItem { name, hosts, rules: Rules::default(), projects: vec![] });
        s.keys.sort_by(|a, b| a.name.cmp(&b.name));
    }),
    ("add-fal", |s| add(s, Some("fal"))),
    ("add-own", |s| add(s, Some("supabase"))),
    ("add-other", |s| add(s, None)),
    ("empty", |_| {}),
    ("stopped", |s| s.connected = false),
    ("keys", |s| s.receive(vec![], example_keys(7))),
    ("many", |s| s.receive(vec![], example_keys(20))),
    ("search", |s| {
        s.receive(vec![], example_keys(20));
        s.search.replace_text("api.g");
    }),
    ("no-match", |s| {
        s.receive(vec![], example_keys(20));
        s.search.replace_text("nothing");
    }),
    ("key", |s| {
        s.receive(vec![], example_keys(7));
        arrange(s);
        s.open = Some("FAL_KEY".into());
    }),
    ("folder", |s| {
        s.receive(vec![], example_keys(20));
        arrange(s);
        s.open = Some("FAL_KEY".into());
        s.naming = Some("Work".into());
        s.folder.replace_text("Work");
        s.sorting = true;
        s.target = Some(Target::Key(Place::Beside { key: "FAL_KEY".into(), after: true }));
    }),
    ("sorting", |s| {
        s.receive(vec![], example_keys(20));
        arrange(s);
        s.sorting = true;
    }),
    ("limit", |s| {
        s.receive(vec![], example_keys(7));
        s.open = Some("ANTHROPIC_API_KEY".into());
        s.limit_of = Some(Limit { name: "ANTHROPIC_API_KEY".into(), project: "/Users/me/work/shop".into() });
    }),
    ("into", |s| {
        s.receive(vec![], example_keys(20));
        arrange(s);
        s.settings.folders.get_mut("Work").unwrap().closed = true;
        s.target = Some(Target::Key(Place::Into("Work".into())));
    }),
    ("light", |s| {
        s.receive(vec![], example_keys(20));
        arrange(s);
        s.settings.theme = settings::Theme::Light;
    }),
    ("activity", |s| activity(s, |_| {})),
    // What the demo's service knows. Never the installed one: its names are private.
    ("activity-live", |s| {
        if std::env::var_os("KILIT_DIR").is_none() {
            return;
        }
        if let Ok(Response::Overview { items, .. }) = call(&Request::Overview) {
            s.receive(vec![], items);
        }
        s.activity = Some(view::activity::Activity { found: Some(view::activity::ask()), ..Default::default() });
    }),
    ("activity-key", |s| {
        activity(s, |a| {
            a.filter.name = Some("FAL_KEY".into());
            a.filter.what = Some(kilit_protocol::history::Happened::Used);
        });
    }),
    ("activity-none", |s| activity(s, |a| a.filter.name = Some("GITHUB_TOKEN".into()))),
    ("activity-menu", |s| activity(s, |a| a.menu = Some(view::activity::Part::Project))),
    ("activity-days", |s| {
        activity(s, |a| {
            let Some(Ok(h)) = &a.found else { return };
            let day = |e: &kilit_protocol::history::Event| kilit_client::time::local(e.time)[..10].to_owned();
            // As after a click on each of the first two.
            let (newest, next) = (day(&h.events[0]), day(&h.events[5]));
            a.days = [(next, true), (newest, false)].into();
        });
    }),
    ("activity-loading", |s| activity(s, |a| a.found = None)),
    ("activity-failed", |s| activity(s, |a| a.found = Some(Err("The service did not answer.".into())))),
    ("activity-off", |s| {
        activity(s, |a| {
            let Some(Ok(h)) = &mut a.found else { return };
            (h.on, h.incomplete) = (false, true);
            h.pause = Some(kilit_protocol::history::Pause { from: kilit_protocol::now() - 7200, until: None });
        });
    }),
    ("activity-empty", |s| {
        activity(s, |a| {
            let Some(Ok(h)) = &mut a.found else { return };
            h.events.clear();
            h.kept = 0;
        });
    }),
    ("locked", |s| s.locked = true),
    ("unused", |s| {
        s.receive(vec![], example_keys(7));
        s.open = Some("GITHUB_TOKEN".into());
    }),
];
#[cfg(not(debug_assertions))]
const SCENES: &[Scene] = &[];

/// Without a service, as in pictures, changes happen only here.
#[cfg(debug_assertions)]
fn pretend(s: &mut State, request: Request) {
    fn key<'a>(s: &'a mut State, name: &str) -> &'a mut OverviewItem {
        s.keys.iter_mut().find(|k| k.name == name).unwrap()
    }
    match request {
        Request::Rules { name, rules } => {
            let key = key(s, &name);
            key.rules = rules;
            key.projects.iter_mut().for_each(|p| p.expires = rules.expires());
        }
        Request::Limit { name, project, daily_limit } => {
            let project = key(s, &name).projects.iter_mut().find(|p| p.project == project);
            project.unwrap().daily_limit = daily_limit;
        }
        Request::Revoke { name, project } => key(s, &name).projects.retain(|p| p.project != project),
        Request::Unlock => s.locked = false,
        Request::Remove { name } => s.keys.retain(|k| k.name != name),
        _ => {}
    }
}

#[cfg(debug_assertions)]
fn add(s: &mut State, id: Option<&str>) {
    s.receive(vec![], example_keys(7));
    let provider = id.and_then(kilit_providers::Provider::by_id);
    s.adding = Some(view::Step::Form(provider));
    s.name.replace_text(provider.map_or("", |p| p.key));
}

/// A made-up history with two folders of the same name.
#[cfg(debug_assertions)]
fn activity(s: &mut State, change: fn(&mut view::activity::Activity)) {
    use kilit_protocol::history::{Event, Happened::*, History, Project, Reason};
    use kilit_protocol::now;
    s.receive(vec![], example_keys(7));
    let event = |(minutes, what, name, folder, tool, host, reason): (u64, _, &str, &str, &str, &str, _)| Event {
        time: now() - minutes * 60,
        what,
        name: name.into(),
        project: Project::of(&format!("/Users/me/{folder}")),
        tool: (!tool.is_empty()).then(|| tool.into()),
        hosts: vec![host.into()],
        reason,
    };
    let events: Vec<_> = [
        (3, Used, "FAL_KEY", "work/shop", "Claude Code", "queue.fal.run", None),
        (4, Used, "FAL_KEY", "work/shop", "Claude Code", "fal.run", None),
        (9, Blocked, "OPENAI_API_KEY", "work/studio", "Codex", "api.openai.com", Some(Reason::Limit)),
        (40, Approved, "FAL_KEY", "old/shop", "", "*.fal.run", None),
        (41, Requested, "FAL_KEY", "old/shop", "", "*.fal.run", None),
        (1500, Revoked, "STRIPE_SECRET_KEY", "work/landing-page", "", "api.stripe.com", None),
        (1501, Used, "STRIPE_SECRET_KEY", "work/landing-page", "Cursor", "api.stripe.com", None),
        (3000, Declined, "GEMINI_API_KEY", "work/mobile-app", "Gemini CLI", "generativelanguage.googleapis.com", None),
    ]
    .map(event)
    .into();
    let found = History {
        on: true,
        since: now() - 9 * 86400,
        pause: None,
        incomplete: false,
        kept: events.len() as u32,
        counts: Default::default(),
        events,
    };
    let mut page = view::activity::Activity { found: Some(Ok(found)), ..Default::default() };
    change(&mut page);
    s.activity = Some(page);
}

#[cfg(debug_assertions)]
fn arrange(s: &mut State) {
    for (folder, keys) in
        [("Work", ["OPENAI_API_KEY", "SENTRY_AUTH_TOKEN"]), ("Media", ["ELEVENLABS_API_KEY", "FAL_KEY"])]
    {
        s.settings.folders.name("", folder).unwrap();
        keys.iter().for_each(|key| s.settings.folders.place(key, &Place::Into(folder.into())));
    }
}

#[cfg(debug_assertions)]
fn example_keys(count: usize) -> Vec<OverviewItem> {
    use kilit_protocol::{Ask, DAY, HOUR, now};
    const KEYS: [(&str, &str); 20] = [
        ("ANTHROPIC_API_KEY", "api.anthropic.com"),
        ("CLOUDFLARE_API_TOKEN", "api.cloudflare.com"),
        ("ELEVENLABS_API_KEY", "api.elevenlabs.io"),
        ("FAL_KEY", "*.fal.run"),
        ("GITHUB_TOKEN", "api.github.com"),
        ("OPENAI_API_KEY", "api.openai.com"),
        ("STRIPE_SECRET_KEY", "api.stripe.com"),
        ("GEMINI_API_KEY", "generativelanguage.googleapis.com"),
        ("GROQ_API_KEY", "api.groq.com"),
        ("HUGGINGFACE_HUB_ACCESS_TOKEN_FOR_STAGING", "huggingface.co"),
        ("LINEAR_API_KEY", "api.linear.app"),
        ("MAPBOX_ACCESS_TOKEN", "api.mapbox.com"),
        ("NOTION_TOKEN", "api.notion.com"),
        ("OPENROUTER_API_KEY", "openrouter.ai"),
        ("REPLICATE_API_TOKEN", "api.replicate.com"),
        ("RESEND_API_KEY", "api.resend.com"),
        ("SENTRY_AUTH_TOKEN", "sentry.io"),
        ("SUPABASE_SERVICE_ROLE_KEY", "*.supabase.co"),
        ("TWILIO_AUTH_TOKEN", "api.twilio.com"),
        ("VERCEL_TOKEN", "api.vercel.com"),
    ];
    const PROJECTS: [&str; 5] =
        ["shop", "studio", "landing-page", "mobile-app", "a-project-with-a-rather-long-folder-name"];
    let key = |(i, (name, host)): (usize, &(&str, &str))| {
        let lasts = [None, Some(DAY), None, Some(7 * DAY)][i % 4];
        let project = |j: usize| {
            let daily_limit = [100, 250, 20, 1000][(i + j) % 4];
            ProjectAccess {
                project: format!("/Users/me/work/{}", PROJECTS[(i + j) % 5]),
                hosts: vec![host.to_string()],
                expires: lasts.map(|s| now() + s - 4 * HOUR),
                daily_limit,
                used_today: [42, 0, 20, 7, 310][(i + 2 * j) % 5].min(daily_limit),
                used_by_all: None,
            }
        };
        OverviewItem {
            name: name.to_string(),
            hosts: vec![host.to_string()],
            rules: Rules { ask: [Ask::Once, Ask::EveryRun, Ask::Never][i % 3], lasts },
            projects: (0..[2, 1, 1, 3, 0, 1][i % 6]).map(project).collect(),
        }
    };
    let mut keys: Vec<_> = KEYS.iter().take(count).enumerate().map(key).collect();
    keys.sort_by(|a, b| a.name.cmp(&b.name));
    keys
}

#[cfg(debug_assertions)]
fn example(id: u64, name: &str, saved: bool) -> PendingItem {
    PendingItem {
        id,
        name: name.into(),
        project: "/Users/me/work/shop".into(),
        hosts: vec!["*.fal.run".into()],
        requester: "claude".into(),
        saved,
        daily_limit: DEFAULT_DAILY_LIMIT,
        run: false,
        replace: false,
        known: vec![],
        unfamiliar: vec![],
    }
}

fn spec() -> AppSpec<State> {
    AppSpec {
        on_key: Some(view::on_key),
        scenes: SCENES,
        min_size: Some(view::SIZE),
        ..AppSpec::new(NAME, view::SIZE, State::new, view::view)
    }
}

/// The human wants to see the window, so it stays until they close it.
fn show(handle: &AppHandle<State>) {
    handle.update(|s, _| s.keep_open = true);
    open_window(handle, None);
}

fn open_window(handle: &AppHandle<State>, token: Option<String>) {
    match token {
        Some(token) => handle.activate(token),
        None => {
            handle.open();
            handle.focus();
        }
    }
    handle.update(|s, tx| {
        if !std::mem::replace(&mut s.shown, true) {
            tx.set_window_size_limits(Some(view::SIZE), Some(view::MAX));
            tx.resize_window_instant(if s.item().is_some() || s.keys.is_empty() { view::SIZE } else { view::WIDE });
        }
    });
}

fn main() {
    if cfg!(debug_assertions) && std::env::args().any(|a| a == "--snap" || a == "--video") {
        return rune::run(spec());
    }
    kilit_client::protect_memory();
    let app = App::new(spec())
        .keep_running()
        .windowless()
        .accessory()
        .release_gpu_when_closed()
        // Best effort: a shown key should not end up in screenshots.
        .exclude_from_capture(true)
        .on_close(|s: &mut State, _| {
            s.stop_adding();
            s.activity = None;
            s.search.replace_text("");
            s.open = None;
            s.sorting = false;
            s.naming = None;
            s.shown = false;
            s.keep_open = false;
        });
    let handle = app.handle();
    handle.update(|s, tx| {
        s.settings = Settings::load();
        tx.set_color_scheme(s.settings.theme.scheme());
    });
    let _ = HANDLE.set(handle.clone());
    let events = handle.clone();
    let tray =
        Tray::new(
            TraySpec::new(format!("{ID}.app"), NAME, icon()).tooltip(NAME).menu(menu(0)),
            move |event| match event {
                // A click on the icon. On Wayland only the token lets the window take the focus.
                TrayEvent::Activate { token: Some(token) } => {
                    events.update(|s, _| s.keep_open = true);
                    open_window(&events, Some(token));
                }
                TrayEvent::Activate { token: None } => show(&events),
                TrayEvent::Menu(id) if id.as_str() == "open" => show(&events),
                TrayEvent::Menu(id) if id.as_str() == "quit" => events.quit(),
                _ => {}
            },
        );
    if let Err(e) = &tray {
        eprintln!("kilit-app: no tray icon: {e}");
    }
    thread::spawn(move || watch(handle, tray.ok()));
    app.run();
}

#[cfg(test)]
mod tests;

pub mod activity;
mod add;

pub use add::Step;

use crate::folders::{Folder, Place};
use crate::{Limit, State, Target, send, send_change, settings};
use kilit_protocol::brand::COMMAND;
use kilit_protocol::{Ask, DAY, OverviewItem, PendingItem, ProjectAccess, Request, Rules, left, now};
use kilit_providers::{ALL, Provider, concern_about};
use rune::tok::{self, Theme, motion, radius, space, type_};
use rune::{
    Color, Cx, El, Icon, Key, KeyEvent, PayloadHover, PointerEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon,
    oklch, row, text, text_input,
};
use std::process::Command;
use std::sync::LazyLock;

/// For a request, and the smallest size.
pub const SIZE: (f32, f32) = (460.0, 560.0);
/// For the saved keys: a list beside a page as wide as a request.
pub const WIDE: (f32, f32) = (SIDEBAR + SIZE.0, SIZE.1);
/// Beyond this, the content would only drift apart.
pub const MAX: (f32, f32) = (960.0, 760.0);
const SIDEBAR: f32 = 280.0;
/// The page also covers the area behind the window's own buttons.
const TITLE_BAR: f32 = 40.0;
const PAD: f32 = 24.0;
/// The width of a request's content.
const INNER: f32 = SIZE.0 - 2.0 * PAD;
/// The height of what is pressed most: fields and the buttons beside them.
const CONTROL: f32 = 34.0;
/// The title of every page.
const HEADING: TextStyle = TextStyle::new(17.0, 650.0);
/// The service's logo in a header, and in a row.
const BADGE: f32 = 40.0;
const SMALL_BADGE: f32 = 28.0;
const S4: f32 = 16.0;

static LOGO: Icon = Icon::svg("logo", include_str!("../../../assets/logo.svg"));
static DONE: Icon = Icon {
    name: "done",
    view: 24.0,
    body: r#"<path d="M5.5 12.5l4.2 4.2 8.8-9.4" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static ADD: Icon = Icon {
    name: "add",
    view: 24.0,
    body: r#"<path d="M12 5v14M5 12h14" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" fill="none"/>"#,
};
static KEY: Icon = Icon {
    name: "key",
    view: 24.0,
    body: r#"<path d="M12 8.5a4 4 0 1 1-8 0 4 4 0 0 1 8 0zM11 11.5l8.5 8.5M16 16.5l2.5-2.5" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
/// In the order of `ALL`.
static LOGOS: LazyLock<Vec<Option<Icon>>> =
    LazyLock::new(|| ALL.iter().map(|p| p.logo.map(|svg| Icon::svg(p.id, svg))).collect());
static SEARCH: Icon = Icon {
    name: "search",
    view: 24.0,
    body: r#"<path d="M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0zM15.5 15.5L20 20" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static FORWARD: Icon = Icon {
    name: "forward",
    view: 24.0,
    body: r#"<path d="M9 5l7 7-7 7" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static BACK: Icon = Icon {
    name: "back",
    view: 24.0,
    body: r#"<path d="M15 5l-7 7 7 7" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static DOWN: Icon = Icon {
    name: "down",
    view: 24.0,
    body: r#"<path d="M5 9l7 7 7-7" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static NEW_FOLDER: Icon = Icon {
    name: "new-folder",
    view: 24.0,
    body: r#"<path d="M3 7a2 2 0 0 1 2-2h4l2.5 2.5H19a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.5v5M9.5 13h5" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static CLOCK: Icon = Icon {
    name: "clock",
    view: 24.0,
    body: r#"<path d="M20.5 12a8.5 8.5 0 1 1-17 0 8.5 8.5 0 0 1 17 0zM12 7.5V12l3 2" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static EDIT: Icon = Icon {
    name: "edit",
    view: 24.0,
    body: r#"<path d="M4 20h4L19 9l-4-4L4 16v4zM13 7l4 4" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static EYE: Icon = Icon {
    name: "eye",
    view: 24.0,
    body: r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
static EYE_OFF: Icon = Icon {
    name: "eye-off",
    view: 24.0,
    body: r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM3 3l18 18" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

#[derive(Clone, Copy)]
struct Look {
    t: Theme,
    accent: Color,
    danger: Color,
    success: Color,
    /// Behind the chosen one of a few options.
    chosen: Color,
    /// The width of the content of a page with keys, which grows with the window.
    inner: f32,
}

impl Look {
    fn new(dark: bool, inner: f32) -> Self {
        let l = if dark { 0.7 } else { 0.55 };
        Self {
            t: tok::theme(dark),
            accent: oklch(if dark { 0.72 } else { 0.62 }, 0.19, 42.0),
            danger: oklch(l, 0.17, 25.0),
            success: oklch(l, 0.14, 150.0),
            chosen: if dark { oklch(1.0, 0.0, 0.0).alpha(0.16) } else { oklch(1.0, 0.0, 0.0) },
            inner,
        }
    }
}

pub fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape if add::leave(s, tx) => true,
        Key::Escape if s.item().is_none() && activity::leave(s, tx) => true,
        Key::Escape if s.limit_of.take().is_some() || s.naming.take().is_some() => true,
        Key::Escape if s.item().is_none() && s.open.is_some() && !s.wide.get() => {
            back(s, tx);
            true
        }
        Key::Escape if s.item().is_none() && !s.search.text.is_empty() => {
            s.search.replace_text("");
            true
        }
        Key::Escape | Key::Command('w') => {
            tx.close_window();
            true
        }
        _ => false,
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (width, height) = cx.window_size();
    let wide = width >= WIDE.0;
    let page = if wide { width - SIDEBAR - 1.0 } else { width };
    let k = Look::new(s.settings.theme.dark(cx.system_dark()), page - 2.0 * PAD);
    s.wide.set(wide);
    let page = if let Some((name, requester)) = &s.finished {
        finished(name, requester, k)
    } else if let Some(item) = s.item() {
        // Keeps its size, in the middle of a larger window.
        let page = row().w(SIZE.0).h(SIZE.1.min(height) - TITLE_BAR).child(request(s, item, k).w(SIZE.0).h_full());
        col().w_full().grow(1.0).center().child(page)
    } else if !s.connected {
        notice(
            icon(&LOGO, 56.0),
            "The background service is not running",
            &["Start it in a terminal:"],
            Some(&kilit_client::start()),
            None,
            k,
        )
    } else if let Some(step) = s.adding.filter(|_| !wide || s.keys.is_empty()) {
        add::page(s, step, k, false)
    } else if s.locked {
        let unlock = button("unlock", "Unlock", true, k, |s, _| send_change(s, Request::Unlock));
        let why = "Unlock them once after each start of this computer.";
        let message = s.message.as_ref().map(|m| text(m).font(type_::LABEL).color(k.danger).wrap());
        let action = col().center().gap(space::S3).child(unlock).children(message);
        notice(icon(&LOGO, 56.0), "Your saved keys are locked", &[why], None, Some(action), k)
    } else if s.keys.is_empty() {
        let add = button("add", "Add a key", true, k, add::start);
        notice(
            icon(&LOGO, 56.0),
            "No keys yet",
            &["When a coding agent needs one, this window opens.", "Teach the agents on this computer to ask:"],
            Some(&format!("{COMMAND} setup")),
            Some(add),
            k,
        )
    } else if wide {
        return list_and_page(s, k);
    } else if let Some(activity) = &s.activity {
        activity::page(s, activity, k)
    } else if let Some(item) = s.open_key() {
        key_page_of(s, item, k, false)
    } else {
        keys(s, k)
    };
    col().w_full().h_full().fill(k.t.bg).child(title_bar()).child(page)
}

fn title_bar() -> El {
    el().key("titlebar").w_full().h(TITLE_BAR).window_drag()
}

// ---- A request ----

fn request(s: &State, item: &PendingItem, k: Look) -> El {
    let t = &k.t;
    let title = if item.run {
        format!("Use {} for one run?", item.name)
    } else if item.saved {
        format!("Allow {}?", item.name)
    } else if item.replace {
        format!("Replace {}?", item.name)
    } else {
        format!("Add {}?", item.name)
    };
    let (folder, _) = split_path(&item.project);
    let what = match item {
        i if i.run => "wants to start a command with it in",
        i if i.saved => "wants to use it in",
        i if i.replace => "says the saved key fails in",
        _ => "needs it for",
    };
    let about = format!("{} {what} {folder}", item.requester);
    let header = header(Some(badge(Provider::of_hosts(&item.hosts), BADGE, k)), title, about, None, INNER, k);

    let facts = card(t)
        .child(fact("Asked by", &format!("{} (not verified)", item.requester), t))
        .child(line(t))
        .child(fact("Project", &item.project, t))
        .child(line(t))
        .child(fact("Sent only to", &item.hosts.join(", "), t));

    let mut page = col().key("request").w_full().grow(1.0).px(PAD).pb(PAD).gap(S4).child(header).child(facts);

    if !item.saved {
        let link = Provider::of_hosts(&item.hosts).map(|p| p.page);
        page = page.child(key_field(s, link, save, k));
    }
    if !item.run && !item.replace {
        page = page.child(
            row()
                .w_full()
                .center_y()
                .gap(space::S2)
                .child(text("Daily limit").font(type_::LABEL).color(t.text).grow(1.0))
                .child(limit_input(s, "limit", save, k))
                .child(text("requests").font(type_::BODY).color(t.text_secondary)),
        );
    }
    if !item.saved && !item.replace {
        page = page.child(rules("new", s.rules, k, |s, _, rules| s.rules = rules));
    }

    let about = if item.run {
        "You chose to be asked before every run that uses this key."
    } else if item.saved {
        "The key is already saved. The agent never sees it. The limit counts requests, not money."
    } else if item.replace {
        "The new key replaces the saved one in every project. Limits and rules stay as they are."
    } else {
        "The agent never sees the key. The limit counts requests, not money."
    };
    let mut buttons = row().w_full().gap(space::S2).center_y().child(shortcut("esc decide later", k).key("later"));
    if s.items.len() > 1 {
        let more = format!("{} more waiting", s.items.len() - 1);
        buttons = buttons.child(text(more).key("more").font(type_::LABEL).color(t.text_secondary));
    }
    page.child(el().grow(1.0)).child(note(s, concern_about(item, &s.key.text), about, k)).child(
        buttons.child(el().grow(1.0)).child(button("deny", "Deny", false, k, deny)).child(save_button(
            s,
            if item.saved { "Allow" } else { "Save key" },
            save,
            k,
        )),
    )
}

/// Where the key is typed, with a link to where it can be created.
fn key_field(s: &State, link: Option<&'static str>, submit: fn(&mut State, &mut Tx), k: Look) -> El {
    let t = &k.t;
    let shown = s.key.is_revealed();
    s.clipboard.see(s.key.text.len());
    let eye = row()
        .key("eye")
        .role("button")
        .label(if shown { "Hide the key" } else { "Show the key" })
        .focusable(true)
        .size(24.0, 24.0)
        .center()
        .radius(radius::SM)
        .hover(t.hover)
        .press(t.press)
        .on_press(toggle)
        .child(icon(if shown { &EYE_OFF } else { &EYE }, 16.0).color(t.text_secondary));
    // A shown key wraps, so that all of it can be checked. Hidden, it stays
    // on one line, where it has one dot per character.
    let input = text_input(&s.key, type_::BODY);
    let input = if shown { input.wrap_anywhere() } else { input.single_line() };
    let input = input
        .key("key")
        .label("Key")
        .placeholder("Paste the key", t.text_secondary.alpha(0.6))
        .color(t.text)
        .w(INNER - 2.0 * space::S3 - 24.0 - space::S2)
        .on_edit(|s: &mut State| &mut s.key)
        .on_key_preview(add::escape_key)
        .on_submit(submit);
    let mut top = row().w_full().center_y().child(text("Key").font(type_::LABEL).color(t.text).grow(1.0));
    if let Some(link) = link {
        top = top.child(
            row()
                .key("create")
                .role("link")
                .label("Get a key")
                .focusable(true)
                .radius(radius::SM)
                .on_press(move |_: &mut State, tx: &mut Tx| open_page(link, tx))
                .child(text("Get a key ↗").font(type_::LABEL).color(k.accent)),
        );
    }
    col().w_full().gap(6.0).child(top).child(field(&s.key, t, k).w(INNER).child(input).child(eye))
}

/// Opens a page in the browser.
fn open_page(link: &str, tx: &mut Tx) {
    // The desktop's own service refuses programs whose memory is protected.
    let opened = cfg!(target_os = "linux") && Command::new("xdg-open").arg(link).spawn().is_ok();
    if !opened {
        drop(tx.open_url(link));
    }
}

/// What the human should know before they save or allow a key.
fn note(s: &State, concern: Option<String>, about: &str, k: Look) -> El {
    let t = &k.t;
    let plain = |note: &str, color| text(note.to_owned()).key("note").font(type_::LABEL).color(color).wrap().w(INNER);
    if s.busy {
        return plain("Confirm that it is you…", k.accent);
    }
    if let Some(message) = &s.message {
        return plain(message, k.danger);
    }
    let Some(concern) = concern else { return plain(about, t.text_secondary) };
    alert("concern", concern, true, INNER, k)
}

/// Something about the page as a whole that must not be missed.
fn alert(key: &'static str, message: String, danger: bool, width: f32, k: Look) -> El {
    let t = &k.t;
    let (fill, border) = if danger { (k.danger.alpha(0.14), k.danger) } else { (t.card, t.separator) };
    let message = text(message).font(type_::TITLE).color(t.text).wrap_anywhere().w(width - 2.0 * space::S3 - 2.0);
    row()
        .key(key)
        .role("alert")
        .w(width)
        .px(space::S3)
        .py(space::S2)
        .radius(radius::MD)
        .fill(fill)
        .border(1.0, border)
        .child(message)
}

/// The service's logo or initial. It comes from the hosts, because an agent
/// could give a key any name.
fn badge(provider: Option<&'static Provider>, size: f32, k: Look) -> El {
    let t = &k.t;
    let logo = provider.and_then(|p| LOGOS[ALL.iter().position(|q| q == p)?].as_ref());
    let sign = match (logo, provider) {
        (Some(logo), _) => icon(logo, size * 0.56).color(t.text),
        (None, Some(p)) => text(&p.name[..1]).font(TextStyle::new(size * 0.5, 650.0)).color(t.text).a11y_hidden(),
        (None, None) => icon(&KEY, size * 0.56).color(t.text_secondary),
    };
    row().size(size, size).center().radius(size * 0.26).fill(t.control_track).border(1.0, t.card_border).child(sign)
}

fn finished(name: &str, requester: &str, k: Look) -> El {
    notice(
        tile(&DONE, k.success, 56.0),
        &format!("{name} is ready"),
        &[&format!("{requester} can continue.")],
        None,
        None,
        k,
    )
}

/// Shows or hides the typed key, and keeps the keyboard in its field.
fn toggle(s: &mut State, tx: &mut Tx) {
    s.key.set_revealed(!s.key.is_revealed());
    tx.focus("key", false);
}

fn save(s: &mut State, _: &mut Tx) {
    if let (Some(id), Some(request)) = (s.current, s.approval()) {
        send(id, request, s.clipboard.take());
    }
}

fn deny(s: &mut State, _: &mut Tx) {
    if let Some(id) = s.current.filter(|_| !s.busy) {
        send(id, Request::Deny { id }, None);
    }
}

// ---- Saved keys ----

fn keys(s: &State, k: Look) -> El {
    let t = &k.t;
    let header = row()
        .w_full()
        .gap(space::S2)
        .center_y()
        .child(icon(&LOGO, SMALL_BADGE))
        .child(text("Keys").key("title").font(HEADING).color(t.text).grow(1.0))
        .child(activity::button("activity", None, k))
        .child(add_button(k));
    let search = search_field(s, k.inner, false, k);
    let top = col().w_full().px(PAD).pb(space::S3).gap(space::S2).child(header).child(search).child(sorting(s, k));

    let mut list = scrolled("list").role("list").label("Saved keys").gap(space::S3).focus_group();
    list = list.children(new_folder(s, k.inner, k));
    for (folder, items) in s.groups().into_iter().filter(|(_, items)| !items.is_empty() || !s.searches()) {
        let mut part = col().key(format!("part {}", folder.name)).w_full().gap(space::S1);
        part = part.children(folder_row(s, folder, items.len(), k.inner, k));
        if !s.is_closed(folder) && !items.is_empty() {
            let rows = items.iter().enumerate().flat_map(|(i, item)| {
                let separator = (i > 0).then(|| line(t).key(format!("line {}", item.name)));
                separator.into_iter().chain([movable(s, &item.name, key_row(item, k), k)])
            });
            part = part.child(card(t).key("rows").clip_rounded(radius::LG).children(rows));
        }
        list = list.child(part);
    }
    if s.found().is_empty() {
        let naming = new_folder(s, k.inner, k).map(|editor| row().w_full().px(PAD).child(editor));
        list = col().w_full().grow(1.0).min_h(0.0).children(naming).child(nothing_found(s, k));
    }
    col().key("keys").w_full().grow(1.0).min_h(0.0).child(top).child(list).child(
        footer(k).child(row().w_full().center_y().child(row().grow(1.0).children(arrows(s, k))).child(themes(s, k))),
    )
}

/// Instead of the keys, when the search finds none.
fn nothing_found(s: &State, k: Look) -> El {
    let title = format!("Nothing matches “{}”", s.search.text.trim());
    let clear = button("clear-search", "Clear search", false, k, |s: &mut State, tx: &mut Tx| {
        s.search.replace_text("");
        tx.focus("search", false);
    });
    let about = "The search looks at keys, folders, projects and hosts.";
    notice(tile_of(&SEARCH, k), &title, &[about], None, Some(clear), k)
}

fn add_button(k: Look) -> El {
    square("add", "Add a key", &ADD, k).w(CONTROL).on_press(add::start)
}

/// A button beside a title or a field.
fn square(key: &'static str, spoken: &str, image: &'static Icon, k: Look) -> El {
    let t = &k.t;
    row()
        .key(key)
        .role("button")
        .label(spoken.to_owned())
        .focusable(true)
        .h(CONTROL)
        .center()
        .radius(radius::MD)
        .fill(t.control_track)
        .hover(t.hover)
        .press(t.press)
        .child(icon(image, 15.0).color(t.text))
}

/// The search field. `open_first` also opens the first row that Down moves to.
fn search_field(s: &State, width: f32, open_first: bool, k: Look) -> El {
    let t = &k.t;
    let first = s.listed().first().map(|item| item.name.clone());
    field(&s.search, t, k).w(width).child(icon(&SEARCH, 14.0).color(t.text_secondary)).child(
        text_input(&s.search, type_::BODY)
            .single_line()
            .key("search")
            .label("Search keys")
            .placeholder("Search", t.text_secondary.alpha(0.8))
            .color(t.text)
            .w(width - 2.0 * space::S3 - 14.0 - space::S2)
            .on_edit(|s: &mut State| &mut s.search)
            // The rows below move on by themselves with the arrow keys.
            .on_key_preview(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| match &first {
                Some(name) if matches!(event.key, Key::Down) => {
                    if open_first {
                        select(s, name.clone());
                    }
                    tx.focus(format!("open {name}"), true);
                    true
                }
                _ => false,
            })
            .on_submit(|s: &mut State, tx: &mut Tx| {
                if let Some(name) = s.listed().first().map(|k| k.name.clone()) {
                    open(s, tx, name);
                }
            }),
    )
}

/// For a wide window: the keys on the left, the chosen one on the right.
fn list_and_page(s: &State, k: Look) -> El {
    const PADDING: f32 = 12.0;
    let t = &k.t;
    let shown = s.shown_key();
    let width = SIDEBAR - 2.0 * PADDING;
    let groups = s.groups().into_iter().filter(|(_, items)| !items.is_empty() || !s.searches());
    let rows = groups.flat_map(|(folder, items)| {
        let head = folder_row(s, folder, items.len(), width, k);
        let items = if s.is_closed(folder) { vec![] } else { items };
        let row = |item: &OverviewItem| {
            let chosen = s.adding.is_none() && s.activity.is_none() && shown.is_some_and(|open| open.name == item.name);
            movable(s, &item.name, sidebar_row(item, chosen, k), k)
        };
        head.into_iter().chain(items.into_iter().map(row))
    });
    let rows = new_folder(s, width, k).into_iter().chain(rows);
    let list = col()
        .key("list")
        .role("list")
        .label("Saved keys")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(PADDING)
        .pb(PADDING)
        .gap(2.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .focus_group()
        .focus_follows()
        .children(rows);
    let top = col()
        .w_full()
        .px(PADDING)
        .pb(space::S2)
        .gap(space::S2)
        .child(
            row()
                .w_full()
                .gap(space::S2)
                .center_y()
                .child(search_field(s, width - CONTROL - space::S2, true, k).fill(t.bg))
                .child(add_button(k)),
        )
        .child(sorting(s, k));
    let theme = row()
        .w_full()
        .px(space::S2)
        .center_y()
        .child(text("Theme").font(type_::LABEL).color(t.text_secondary).grow(1.0))
        .child(themes(s, k));
    let footer = col()
        .w_full()
        .px(PADDING)
        .py(space::S2)
        .gap(space::S2)
        .child(activity::row_in_sidebar(s.adding.is_none() && s.activity.is_some(), k))
        .child(theme);
    let arrows = arrows(s, k).map(|arrows| row().w_full().px(PADDING + space::S2).py(space::S2).child(arrows));
    let sidebar = col()
        .w(SIDEBAR)
        .h_full()
        .fill(t.card)
        .child(title_bar())
        .child(top)
        .child(list)
        .children(arrows)
        .child(line(t))
        .child(footer);

    let page = match shown {
        _ if s.adding.is_some() => {
            col().w_full().grow(1.0).min_h(0.0).children(s.adding.map(|step| add::page(s, step, k, true)))
        }
        _ if s.activity.is_some() => {
            col().w_full().grow(1.0).min_h(0.0).children(s.activity.as_ref().map(|a| activity::page(s, a, k)))
        }
        Some(item) => key_page_of(s, item, k, true).key(format!("page {}", item.name)),
        None => nothing_found(s, k),
    };
    let page = col().grow(1.0).min_w(0.0).h_full().child(title_bar()).child(page);
    row().w_full().h_full().fill(t.bg).child(sidebar).child(el().w(1.0).h_full().fill(t.separator)).child(page)
}

fn themes(s: &State, k: Look) -> El {
    options("theme".into(), "Theme", &settings::THEMES, s.settings.theme, k, |s: &mut State, tx: &mut Tx, theme| {
        s.settings.theme = theme;
        s.settings.save();
        tx.set_color_scheme(theme.scheme());
    })
}

/// In which order the keys are, and in which folders.
fn sorting(s: &State, k: Look) -> El {
    let t = &k.t;
    let now = settings::SORTS.iter().find(|(sort, _)| *sort == s.settings.sort).map_or("", |(_, name)| name);
    let button = small_button(
        "sort".into(),
        &format!("Sort: {now}"),
        format!("Sorted by: {now}. Change this"),
        t.text_secondary,
        t,
        |s: &mut State, _: &mut Tx| s.sorting = !s.sorting,
    )
    .gap(4.0)
    .child(icon(&DOWN, 10.0).color(t.text_secondary));
    let line = row().w_full().center_y().child(button).child(el().grow(1.0)).child(
        row()
            .key("new-folder")
            .role("button")
            .label("New folder")
            .focusable(true)
            .size(28.0, 24.0)
            .center()
            .radius(radius::SM)
            .hover(t.hover)
            .press(t.press)
            .on_press(|s: &mut State, tx: &mut Tx| name_folder(s, tx, ""))
            .child(icon(&NEW_FOLDER, 15.0).color(t.text_secondary)),
    );
    let options = s.sorting.then(|| {
        options("sort".into(), "Sort by", &settings::SORTS, s.settings.sort, k, |s: &mut State, _: &mut Tx, sort| {
            s.settings.sort = sort;
            s.settings.save();
            s.sorting = false;
        })
    });
    let options = options.map(|options| row().w_full().child(options));
    col().w_full().gap(space::S1).child(line).children(options)
}

struct DraggedKey(String);
struct DraggedFolder(String);

/// Lets a key be dragged, and others be dropped before and after it.
fn movable(s: &State, name: &str, row: El, k: Look) -> El {
    let (own, beside) = (name.to_owned(), name.to_owned());
    let place = move |point: PointerEvent| Place::Beside { key: beside.clone(), after: point.y > point.h / 2.0 };
    let (hover_place, me) = (place.clone(), name.to_owned());
    let row = row
        .drag_payload(DraggedKey(name.to_owned()))
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.target = None)
        .on_payload_hover(move |s: &mut State, hover: &PayloadHover, _: &mut Tx| {
            let moves = hover.downcast_ref::<DraggedKey>().is_some_and(|dragged| dragged.0 != me);
            match hover.point() {
                Some(point) => s.target = moves.then(|| Target::Key(hover_place(point))),
                None if matches!(&s.target, Some(Target::Key(Place::Beside { key, .. })) if *key == me) => {
                    s.target = None;
                }
                None => {}
            }
        })
        .on_payload_drop_as(move |s: &mut State, dragged: &DraggedKey, point, _: &mut Tx| {
            s.place(&dragged.0, &place(point));
        })
        // The same without a mouse.
        .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let up = matches!(event.key, Key::Up);
            let moves = event.mods.alt && (up || matches!(event.key, Key::Down));
            if moves {
                s.nudge(&own, up);
                tx.focus(format!("open {own}"), true);
            }
            moves
        });
    match &s.target {
        Some(Target::Key(Place::Beside { key, after })) if key == name => drop_line(row, *after, k),
        _ => row,
    }
}

fn drop_line(row: El, after: bool, k: Look) -> El {
    let sides = if after { [0.0, 0.0, 2.0, 0.0] } else { [2.0, 0.0, 0.0, 0.0] };
    row.radius(0.0).border_sides(sides, k.accent)
}

/// The heading of a folder, which opens and closes it. Without any folder there is none.
fn folder_row(s: &State, folder: &Folder, count: usize, width: f32, k: Look) -> Option<El> {
    if !s.settings.folders.any() {
        return None;
    }
    let named = !folder.name.is_empty();
    if named && s.naming.as_ref() == Some(&folder.name) {
        return Some(folder_editor(s, width, k));
    }
    let t = &k.t;
    let closed = s.is_closed(folder);
    let id = folder.name.clone();
    let name = if named { id.clone() } else { "Other keys".into() };
    let (toggled, edited, own, end) = (id.clone(), id.clone(), id.clone(), id.clone());
    let target = move |hover: &PayloadHover| {
        let after = hover.point().is_some_and(|p| p.y > p.h / 2.0);
        match hover.downcast_ref::<DraggedFolder>() {
            Some(dragged) if dragged.0 == own => None,
            Some(_) => Some(Target::Folder { beside: own.clone(), after: after && !own.is_empty() }),
            None => Some(Target::Key(Place::Into(own.clone()))),
        }
    };
    let edit = named.then(|| {
        row()
            .key(format!("edit {id}"))
            .role("button")
            .label(format!("Rename or delete the folder {id}"))
            .focusable(true)
            .focus_group_item(false)
            .size(22.0, 22.0)
            .center()
            .radius(radius::SM)
            .hover(t.hover)
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| name_folder(s, tx, &edited))
            .child(icon(&EDIT, 12.0).color(t.text_secondary))
    });
    let mut heading = heading(format!("folder {id}"), &name, count, !closed, k)
        // The arrow keys only choose keys.
        .focus_group_item(false)
        .hover_group()
        .on_press(move |s: &mut State, _: &mut Tx| {
            if let Some(folder) = s.settings.folders.get_mut(&toggled) {
                folder.closed = !folder.closed;
            }
            s.settings.save();
        })
        .on_payload_hover(move |s: &mut State, hover: &PayloadHover, _: &mut Tx| {
            let new = target(hover);
            if hover.over() {
                s.target = new;
            } else if match (&s.target, &new) {
                (Some(Target::Folder { beside, .. }), Some(Target::Folder { beside: own, .. })) => beside == own,
                (now, new) => now == new,
            } {
                s.target = None;
            }
        })
        .on_payload_drop_as(move |s: &mut State, dragged: &DraggedKey, _, _: &mut Tx| {
            s.place(&dragged.0, &Place::Into(id.clone()));
        })
        .on_payload_drop_as(move |s: &mut State, dragged: &DraggedFolder, point, _: &mut Tx| {
            s.settings.folders.move_folder(&dragged.0, &end, point.y > point.h / 2.0);
            s.settings.save();
        })
        .children(edit)
        .child(text(count.to_string()).font(type_::LABEL).color(t.text_secondary).a11y_hidden());
    if named {
        heading = heading
            .drag_payload(DraggedFolder(folder.name.clone()))
            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.target = None);
    }
    Some(match &s.target {
        Some(Target::Key(Place::Into(into))) if *into == folder.name => {
            heading.fill(k.accent.alpha(0.16)).border(1.0, k.accent)
        }
        Some(Target::Folder { beside, after }) if *beside == folder.name => drop_line(heading, *after, k),
        _ => heading,
    })
}

/// Opens and closes what is below it: a folder, or a day.
fn heading(key: String, name: &str, count: usize, open: bool, k: Look) -> El {
    let t = &k.t;
    row()
        .key(key)
        .role("button")
        .label(format!("{name}, {count}"))
        .expanded(open)
        .focusable(true)
        .w_full()
        .h(28.0)
        .px(space::S2)
        .gap(space::S1)
        .center_y()
        .radius(radius::SM)
        .hover(t.hover)
        .press(t.press)
        .child(icon(if open { &DOWN } else { &FORWARD }, 10.0).color(t.text_secondary))
        .child(text(name.to_owned()).font(type_::LABEL).color(t.text_secondary).truncate().grow(1.0).a11y_hidden())
}

/// Starts to name a new folder, or to change the one with this name.
fn name_folder(s: &mut State, tx: &mut Tx, folder: &str) {
    s.folder.replace_text(folder);
    s.folder_note = None;
    s.naming = Some(folder.to_owned());
    tx.focus("folder-name", false);
}

fn save_folder(s: &mut State, tx: &mut Tx) {
    let Some(old) = &s.naming else { return };
    match s.settings.folders.name(old, &s.folder.text) {
        Ok(()) => {
            s.naming = None;
            s.settings.save();
        }
        Err(note) => {
            s.folder_note = Some(note);
            tx.focus("folder-name", false);
        }
    }
}

fn new_folder(s: &State, width: f32, k: Look) -> Option<El> {
    s.naming.as_ref().is_some_and(String::is_empty).then(|| folder_editor(s, width, k))
}

/// Takes the place of a folder's heading while its name is typed.
fn folder_editor(s: &State, width: f32, k: Look) -> El {
    let t = &k.t;
    let old = s.naming.clone().unwrap_or_default();
    let delete = (!old.is_empty()).then(|| {
        let spoken = format!("Delete the folder {old} and keep its keys");
        small_button("folder-delete".into(), "Delete", spoken, k.danger, t, move |s: &mut State, _: &mut Tx| {
            s.settings.folders.remove(&old);
            s.naming = None;
            s.settings.save();
        })
        .w(DELETE)
    });
    const SAVE: f32 = 44.0;
    const DELETE: f32 = 54.0;
    let buttons = SAVE + if delete.is_some() { DELETE } else { 0.0 };
    let input = field(&s.folder, t, k).px(space::S2).min_h(28.0).fill(t.bg).child(
        text_input(&s.folder, type_::BODY)
            .single_line()
            .key("folder-name")
            .label("Folder name")
            .placeholder("Folder name", t.text_secondary.alpha(0.8))
            .color(t.text)
            .w(width - buttons - 2.0 * space::S2 - 4.0)
            .on_edit(|s: &mut State| &mut s.folder)
            .on_key_preview(cancel)
            .on_submit(save_folder),
    );
    let save = small_button("folder-save".into(), "Save", "Save the folder".into(), k.accent, t, save_folder).w(SAVE);
    let note = s.folder_note.map(|n| text(n).key("folder-note").font(type_::LABEL).color(k.danger).wrap().w(width));
    let line =
        row().key("folder-line").w_full().center_y().child(input).child(el().w(4.0)).child(save).children(delete);
    col().key("folder-editor").w_full().py(2.0).gap(space::S1).child(line).children(note)
}

fn sidebar_row(item: &OverviewItem, chosen: bool, k: Look) -> El {
    let t = &k.t;
    let used_by = used_by(item);
    // Only what needs attention replaces the projects.
    let (note, color) = urgent(item, k).unwrap_or((used_by.clone(), t.text_secondary));
    let name = item.name.clone();
    let line = |value: String, font, color| text(value).font(font).color(color).truncate().a11y_hidden();
    row()
        .key(format!("open {name}"))
        .role("listitem")
        .label(format!("{name}, {used_by}. {note}"))
        .a11y_selected(chosen)
        .focus_selected(chosen)
        .focusable(true)
        .w_full()
        .px(space::S2)
        .py(6.0)
        .gap(space::S2)
        .center_y()
        .radius(radius::MD)
        .fill(if chosen { t.control_track } else { t.control_track.alpha(0.0) })
        .hover(t.hover)
        .press(t.press)
        .on_press(move |s: &mut State, _: &mut Tx| select(s, name.clone()))
        .child(badge(Provider::of_hosts(&item.hosts), SMALL_BADGE, k))
        .child(col().grow(1.0).min_w(0.0).gap(1.0).child(line(item.name.clone(), type_::TITLE, t.text)).child(line(
            note,
            type_::LABEL,
            color,
        )))
}

/// One line per key with what matters at a glance. The rest is on its page.
fn key_row(item: &OverviewItem, k: Look) -> El {
    let t = &k.t;
    let used_by = used_by(item);
    let (status, color) = status(item, k);
    let name = item.name.clone();
    row()
        .key(format!("open {name}"))
        .role("button")
        .label(format!("{name}, {used_by}. {status}"))
        .focusable(true)
        .w_full()
        .px(space::S3)
        .py(9.0)
        .gap(space::S2)
        .center_y()
        .hover(t.hover)
        .press(t.press)
        .focus_fill(t.hover)
        .on_press(move |s: &mut State, tx: &mut Tx| open(s, tx, name.clone()))
        .child(badge(Provider::of_hosts(&item.hosts), SMALL_BADGE, k))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(item.name.clone()).font(type_::TITLE).color(t.text).truncate().a11y_hidden())
                .child(text(used_by).font(type_::LABEL).color(t.text_secondary).truncate().a11y_hidden()),
        )
        .child(text(status).font(type_::LABEL).color(color).a11y_hidden())
        .child(icon(&FORWARD, 12.0).color(t.text_secondary))
}

fn used_by(item: &OverviewItem) -> String {
    let folder = |i: usize| split_path(&item.projects[i].project).0;
    match item.projects.len() {
        0 => "Not used by any project".to_owned(),
        1 => folder(0).to_owned(),
        2 => format!("{}, {}", folder(0), folder(1)),
        n => format!("{}, {} and {} more", folder(0), folder(1), n - 2),
    }
}

/// What needs the human's attention.
fn urgent(item: &OverviewItem, k: Look) -> Option<(String, Color)> {
    if item.projects.iter().any(|p| p.counted() >= p.daily_limit) {
        return Some(("Limit reached".into(), k.danger));
    }
    let ends = item.projects.iter().filter_map(|p| p.expires).min();
    ends.filter(|at| *at <= now() + DAY).map(|at| (format!("Expires in {}", left(at)), k.accent))
}

/// For sorting: a reached limit, then what expires soon, then the rest.
pub fn urgency(item: &OverviewItem) -> (u8, u64) {
    let ends = item.projects.iter().filter_map(|p| p.expires).min().unwrap_or(u64::MAX);
    match item.projects.iter().any(|p| p.counted() >= p.daily_limit) {
        true => (0, 0),
        false if ends <= now() + DAY => (1, ends),
        false => (2, 0),
    }
}

fn status(item: &OverviewItem, k: Look) -> (String, Color) {
    if let Some(urgent) = urgent(item, k) {
        return urgent;
    }
    match item.projects.iter().map(|p| p.used_today).sum::<u32>() {
        0 => (String::new(), k.t.text_secondary),
        n => (format!("{n} today"), k.t.text_secondary),
    }
}

fn select(s: &mut State, name: String) {
    // An unfinished edit belongs to the key that was open.
    if s.shown_key().is_none_or(|open| open.name != name) {
        s.limit_of = None;
        s.message = None;
    }
    s.open = Some(name);
    s.activity = None;
    if s.adding.is_some() && !s.busy {
        s.stop_adding();
    }
}

fn open(s: &mut State, tx: &mut Tx, name: String) {
    let row = format!("open {name}");
    select(s, name);
    tx.focus(if s.wide.get() { row } else { "back".into() }, false);
}

fn back(s: &mut State, tx: &mut Tx) {
    s.message = None;
    s.limit_of = None;
    if let Some(name) = s.open.take() {
        let row = format!("open {name}");
        tx.scroll_center_unless_visible_in_instant("list", row.clone());
        tx.focus(row, false);
    }
}

fn back_to(label: &'static str, spoken: &'static str, k: Look, f: fn(&mut State, &mut Tx)) -> El {
    let t = &k.t;
    row()
        .key("back")
        .role("button")
        .label(spoken)
        .focusable(true)
        .h(24.0)
        .pr(space::S2)
        .gap(space::S1)
        .center_y()
        .radius(radius::SM)
        .hover(t.hover)
        .press(t.press)
        .on_press(f)
        .child(icon(&BACK, 14.0).color(t.text_secondary))
        .child(text(label).font(type_::BODY).color(t.text_secondary).a11y_hidden())
        .child(shortcut("esc", k))
}

/// The key that does the same as the button that it is on.
fn shortcut(key: &'static str, k: Look) -> El {
    text(key).font(type_::LABEL).color(k.t.text_secondary.alpha(0.7)).a11y_hidden()
}

/// What the arrow keys do in the list of keys.
fn arrows(s: &State, k: Look) -> Option<El> {
    let keys = if cfg!(target_os = "macos") {
        "↑↓ select   ⌥↑↓ reorder"
    } else {
        "↑↓ select   Alt+↑↓ reorder"
    };
    (s.listed().len() > 1).then(|| shortcut(keys, k).key("arrows"))
}

fn key_page_of(s: &State, item: &OverviewItem, k: Look, beside_list: bool) -> El {
    let t = &k.t;
    let back = back_to("Keys", "Back to all keys", k, back);
    let service = badge(Provider::of_hosts(&item.hosts), BADGE, k);
    let activity = activity::button("key-activity", Some(item.name.clone()), k);
    let top = col()
        .w_full()
        .px(PAD)
        .pb(space::S3)
        .gap(space::S2)
        .children((!beside_list).then(|| row().w_full().child(back)))
        .child(header(Some(service), item.name.clone(), in_short(item), Some((activity, activity::WIDTH)), k.inner, k));

    let name = item.name.clone();
    let change = move |s: &mut State, _: &mut Tx, rules| {
        send_change(s, Request::Rules { name: name.clone(), rules });
    };
    let mut page = scrolled("page").gap(S4);
    page = page.child(access(item.rules, k, change));

    let mut projects = card(t);
    for (i, access) in item.projects.iter().enumerate() {
        if i > 0 {
            projects = projects.child(line(t));
        }
        projects = projects.child(project(s, &item.name, access, k));
    }
    if item.projects.is_empty() {
        let none = match item.hosts.as_slice() {
            [] => "No project may use this key now. An agent has to ask you first.".to_owned(),
            hosts => format!(
                "No project may use this key now. An agent has to ask you first. It belongs to {}.",
                hosts.join(", ")
            ),
        };
        let none =
            text(none).font(type_::BODY).color(t.text_secondary).wrap_anywhere().w(k.inner - 2.0 * space::S3 - 2.0);
        projects = projects.child(row().px(space::S3).py(space::S3).child(none));
    }
    let heading = text("Projects").font(type_::TITLE).color(t.text);
    page = page.child(col().key("projects").w_full().gap(space::S2).child(heading).child(projects));

    let name = item.name.clone();
    let delete =
        edge_button("delete", "Delete key", format!("Delete {name}"), k.danger, t, move |s: &mut State, _: &mut Tx| {
            send_change(s, Request::Remove { name: name.clone() })
        });
    let about = match &s.message {
        Some(message) => text(message.clone()).key("note").color(k.danger),
        None => text("Removes it from this computer, for every project.").color(t.text_secondary),
    };
    let about = about.font(type_::LABEL).wrap().grow(1.0).min_w(0.0);
    let end = footer(k).child(row().key("end").w_full().center_y().gap(space::S3).child(about).child(delete));
    col().key("one-key").w_full().grow(1.0).min_h(0.0).child(top).child(page).child(end)
}

fn in_short(item: &OverviewItem) -> String {
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let used: u32 = item.projects.iter().map(|p| p.used_today).sum();
    match item.projects.len() {
        0 => "Not used by any project".into(),
        n => format!("{} · {} today", count(n, "project"), count(used as usize, "request")),
    }
}

/// A text field would only lose the focus with Escape.
fn cancel(s: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    event.key == Key::Escape && (s.naming.take().is_some() || s.limit_of.take().is_some())
}

/// The part of a page that scrolls.
fn scrolled(key: &'static str) -> El {
    col().key(key).w_full().grow(1.0).min_h(0.0).px(PAD).pb(PAD).scroll(ScrollSpec { stick_bottom: false })
}

fn project(s: &State, name: &str, access: &ProjectAccess, k: Look) -> El {
    let width = k.inner - 2.0 * space::S3 - 2.0;
    let t = &k.t;
    let id = format!("{name} {}", access.project);
    let limit = Limit { name: name.into(), project: access.project.clone() };
    let (folder, parent) = split_path(&access.project);
    let revoke = {
        let l = limit.clone();
        small_button(
            format!("revoke {id}"),
            "Revoke",
            format!("Revoke {name} for {folder}"),
            t.text_secondary,
            t,
            move |s: &mut State, _: &mut Tx| {
                send_change(s, Request::Revoke { name: l.name.clone(), project: l.project.clone() });
            },
        )
    };
    let share = (access.counted() as f32 / access.daily_limit.max(1) as f32).min(1.0);
    let color = if share >= 1.0 { k.danger } else { k.accent };
    let bar = row()
        .w_full()
        .h(4.0)
        .radius(2.0)
        .fill(t.control_track)
        .child(el().key("used").h(4.0).w(width * share).radius(2.0).fill(color).motion(motion::SNAPPY));

    let limit = if s.limit_of.as_ref() == Some(&limit) {
        let save = "Save the daily limit".into();
        row()
            .key("limit-of")
            .center_y()
            .gap(space::S2)
            .child(limit_input(s, "new-limit", save_limit, k))
            .child(small_button("save-limit".into(), "Save", save, k.accent, t, save_limit))
    } else {
        let used = format!("{} of {} today", access.counted(), access.daily_limit);
        let now = access.daily_limit;
        let edit = move |s: &mut State, tx: &mut Tx| {
            s.limit.replace_text(now.to_string());
            s.limit_of = Some(limit.clone());
            s.message = None;
            tx.focus("new-limit", false);
        };
        let spoken = format!("{used}. Change the daily limit");
        small_button(format!("limit {id}"), &used, spoken, t.text, t, edit)
            .gap(5.0)
            .child(icon(&EDIT, 11.0).color(t.text_secondary))
    };
    // Long enough for the limit's field or "1000 of 1000 today".
    let names = width - 150.0;
    let who = col()
        .grow(1.0)
        .gap(1.0)
        .child(text(folder.to_owned()).font(type_::TITLE).color(t.text).wrap_anywhere().w(names))
        .child(text(short(parent)).font(type_::LABEL).color(t.text_secondary).wrap_anywhere().w(names));

    let mut terms = format!("Sent to {}", access.hosts.join(", "));
    if let Some(at) = access.expires {
        terms += &format!(" · expires in {}", left(at));
    }
    let terms = text(terms).font(type_::LABEL).color(t.text_secondary).wrap_anywhere().grow(1.0);
    col()
        .key(id)
        .w_full()
        .px(space::S3)
        .pt(space::S3)
        .pb(space::S2)
        .gap(space::S2)
        // The buttons' own padding reaches past the text above and below.
        .child(row().w_full().gap(space::S2).child(who).child(row().mr(-space::S2).child(limit)))
        .child(bar)
        .child(row().w_full().center_y().gap(space::S2).child(terms).child(row().mr(-space::S2).child(revoke)))
}

/// A path as people write it.
fn short(path: &str) -> String {
    let home = std::env::home_dir().and_then(|h| h.into_os_string().into_string().ok()).filter(|h| !h.is_empty());
    match home.and_then(|h| path.strip_prefix(&h).map(str::to_owned)) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.into(),
    }
}

fn save_limit(s: &mut State, _: &mut Tx) {
    let Some(daily_limit) = s.typed_limit() else { return };
    if let Some(Limit { name, project }) = s.limit_of.take() {
        send_change(s, Request::Limit { name, project, daily_limit });
    }
}

// ---- Rules ----

const ASKS: [(Ask, &str); 3] = [(Ask::Once, "Once per project"), (Ask::EveryRun, "Every run"), (Ask::Never, "Never")];
const LASTS: [(Option<u64>, &str); 4] =
    [(None, "Never"), (Some(DAY), "1 day"), (Some(7 * DAY), "7 days"), (Some(30 * DAY), "30 days")];

/// When to ask the human, and how long an approval lasts.
fn rules(id: &str, now: Rules, k: Look, change: impl Fn(&mut State, &mut Tx, Rules) + Clone + 'static) -> El {
    let ask = {
        let change = change.clone();
        choice(format!("{id} ask"), "Ask me", &ASKS, now.ask, k, move |s: &mut State, tx: &mut Tx, ask| {
            change(s, tx, Rules { ask, ..now })
        })
    };
    let lasts = choice(format!("{id} lasts"), "Access expires", &LASTS, now.lasts, k, move |s, tx, lasts| {
        change(s, tx, Rules { lasts, ..now })
    });
    let page = col().w_full().gap(space::S2).child(ask).child(lasts);
    if now.ask != Ask::Never {
        return page;
    }
    let note = "Every project may use it on hosts you approved, and they share one daily limit. A new host still asks.";
    page.child(text(note).key(format!("{id} note")).font(type_::LABEL).color(k.t.text_secondary).wrap())
}

/// The rules of a saved key, with what they mean.
fn access(now: Rules, k: Look, change: impl Fn(&mut State, &mut Tx, Rules) + Clone + 'static) -> El {
    let t = &k.t;
    let ask = match now.ask {
        Ask::Once => "At first use",
        Ask::EveryRun => "At every run",
        Ask::Never => "Only for new hosts",
    };
    let lasts = match now.lasts {
        None => "Until you revoke it",
        Some(_) => "Then it has to ask again",
    };
    let setting = |label: &'static str, about: &'static str, options: El| {
        let about = text(about).font(type_::LABEL).color(t.text_secondary).wrap();
        let label =
            col().grow(1.0).min_w(0.0).gap(1.0).child(text(label).font(type_::TITLE).color(t.text)).child(about);
        row().w_full().px(space::S3).py(space::S3).gap(space::S3).center_y().child(label).child(options)
    };
    let change_ask = change.clone();
    let asks = options("saved ask".into(), "Ask me", &ASKS, now.ask, k, move |s: &mut State, tx: &mut Tx, ask| {
        change_ask(s, tx, Rules { ask, ..now })
    });
    let spans = options("saved lasts".into(), "Access expires", &LASTS, now.lasts, k, move |s, tx, lasts| {
        change(s, tx, Rules { lasts, ..now })
    });
    card(t).key("access").child(setting("Ask me", ask, asks)).child(line(t)).child(setting(
        "Access expires",
        lasts,
        spans,
    ))
}

/// A row with a few options, of which one is on.
fn choice<T: Copy + PartialEq + 'static>(
    id: String,
    label: &'static str,
    options: &[(T, &'static str)],
    now: T,
    k: Look,
    pick: impl Fn(&mut State, &mut Tx, T) + Clone + 'static,
) -> El {
    let label_text = text(label).font(type_::LABEL).color(k.t.text).grow(1.0);
    row().w_full().center_y().gap(space::S2).child(label_text).child(self::options(id, label, options, now, k, pick))
}

fn options<T: Copy + PartialEq + 'static>(
    id: String,
    label: &'static str,
    options: &[(T, &'static str)],
    now: T,
    k: Look,
    pick: impl Fn(&mut State, &mut Tx, T) + Clone + 'static,
) -> El {
    let t = &k.t;
    let options = options.iter().map(|&(value, name)| {
        let (on, pick) = (value == now, pick.clone());
        row()
            .key(format!("{id} {name}"))
            .role("button")
            .label(format!("{label}: {name}{}", if on { ", chosen" } else { "" }))
            .focusable(true)
            .h(22.0)
            .px(space::S2)
            .center()
            .radius(radius::SM)
            .fill(if on { k.chosen } else { k.chosen.alpha(0.0) })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if !on {
                    pick(s, tx, value);
                }
            })
            .child(text(name).font(type_::LABEL).color(if on { t.text } else { t.text_secondary }).a11y_hidden())
    });
    row().px(2.0).py(2.0).gap(2.0).radius(radius::MD).fill(t.control_track).children(options)
}

// ---- Parts ----

/// What every page starts with: whose it is, its title and one line about it. The button at
/// the end comes with its width.
fn header(badge: Option<El>, title: String, about: String, end: Option<(El, f32)>, width: f32, k: Look) -> El {
    let t = &k.t;
    let taken = |there: bool, width: f32| if there { width + space::S3 } else { 0.0 };
    let width = width - taken(badge.is_some(), BADGE) - end.as_ref().map_or(0.0, |(_, w)| taken(true, *w));
    let title = text(title).key("title").font(HEADING).color(t.text).wrap_anywhere().w(width);
    let about = text(about).key("about").font(type_::BODY).color(t.text_secondary).wrap_anywhere().w(width);
    row()
        .w_full()
        .gap(space::S3)
        .center_y()
        .children(badge)
        .child(col().grow(1.0).gap(2.0).child(title).child(about))
        .children(end.map(|(end, _)| end))
}

/// Stays at the bottom of a page while the rest scrolls.
fn footer(k: Look) -> El {
    col().key("footer").w_full().px(PAD).pb(S4).gap(space::S3).child(line(&k.t))
}

fn notice(badge: El, title: &str, body: &[&str], command: Option<&str>, action: Option<El>, k: Look) -> El {
    let t = &k.t;
    let page = col()
        .key("notice")
        .w_full()
        .grow(1.0)
        .px(PAD)
        .pb(TITLE_BAR + PAD)
        .center()
        .gap(space::S3)
        .child(badge)
        .child(text(title.to_owned()).key("title").font(HEADING).color(t.text).wrap_anywhere())
        .child(
            col()
                .center()
                .gap(2.0)
                .children(body.iter().map(|l| text(l.to_string()).font(type_::BODY).color(t.text_secondary))),
        );
    let command = command.map(|command| {
        row()
            .px(space::S3)
            .py(space::S2)
            .radius(radius::MD)
            .fill(t.card)
            .border(1.0, t.card_border)
            .child(text(command.to_owned()).font(type_::MONO_CAPTION.mono()).color(t.text).selectable(true))
    });
    page.children(command).children(action.map(|action| col().pt(space::S2).child(action)))
}

/// For a page that is empty, in the look of a badge.
fn tile_of(image: &'static Icon, k: Look) -> El {
    let t = &k.t;
    let sign = icon(image, 26.0).color(t.text_secondary);
    row().size(56.0, 56.0).center().radius(56.0 * 0.26).fill(t.control_track).border(1.0, t.card_border).child(sign)
}

fn tile(image: &'static Icon, color: Color, size: f32) -> El {
    row()
        .size(size, size)
        .center()
        .radius(size * 0.26)
        .fill(color)
        .child(icon(image, size * 0.58).color(oklch(1.0, 0.0, 0.0)))
}

fn card(t: &Theme) -> El {
    col().w_full().radius(radius::LG).fill(t.card).border(1.0, t.card_border)
}

fn line(t: &Theme) -> El {
    el().w_full().h(1.0).fill(t.separator)
}

fn fact(label: &'static str, value: &str, t: &Theme) -> El {
    const LABEL: f32 = 88.0;
    row()
        .w_full()
        .px(space::S3)
        .py(space::S2)
        .gap(space::S2)
        .child(text(label).font(type_::BODY).color(t.text_secondary).w(LABEL))
        .child(
            text(value.to_owned())
                .font(type_::BODY)
                .color(t.text)
                .wrap_anywhere()
                .w(INNER - LABEL - space::S2 - 2.0 * space::S3),
        )
}

fn field(edit: &TextEdit, t: &Theme, k: Look) -> El {
    row()
        .min_h(CONTROL)
        .px(space::S3)
        .py(space::S1)
        .gap(space::S2)
        .center_y()
        .radius(radius::MD)
        .fill(t.card)
        .border(1.0, if edit.focused { k.accent } else { t.card_border })
}

fn limit_input(s: &State, key: &'static str, submit: fn(&mut State, &mut Tx), k: Look) -> El {
    field(&s.limit, &k.t, k).min_h(28.0).child(
        text_input(&s.limit, type_::BODY)
            .single_line()
            .key(key)
            .label("Daily limit")
            .color(k.t.text)
            .w(56.0)
            .on_edit(|s: &mut State| &mut s.limit)
            .on_key_preview(cancel)
            .on_submit(submit),
    )
}

fn button(key: &'static str, label: &'static str, primary: bool, k: Look, f: fn(&mut State, &mut Tx)) -> El {
    let (fill, color) = if primary { (k.t.text, k.t.bg) } else { (k.t.card, k.t.text) };
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .h(CONTROL)
        .px(S4)
        .center()
        .radius(radius::MD)
        .fill(fill)
        .border(1.0, k.t.card_border)
        .hover(k.t.hover)
        .press(k.t.press)
        .on_press(f)
        .child(text(label).font(type_::TITLE).color(color).a11y_hidden())
}

/// Enter does the same in the field of the key, where the human is once they typed one.
fn save_button(s: &State, label: &'static str, f: fn(&mut State, &mut Tx), k: Look) -> El {
    let enter = (!s.key.text.is_empty()).then(|| text("↵").key("enter").font(type_::TITLE).color(k.t.bg).a11y_hidden());
    button("save", label, true, k, f).gap(6.0).children(enter)
}

/// A button in a footer, for what is rarely needed.
fn edge_button(
    key: &'static str,
    label: &str,
    spoken: String,
    color: Color,
    t: &Theme,
    f: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    small_button(key.into(), label, spoken, color, t, f).h(28.0).px(space::S3).border(1.0, t.separator)
}

fn small_button(
    key: String,
    label: &str,
    spoken: String,
    color: Color,
    t: &Theme,
    f: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(spoken)
        .focusable(true)
        .h(24.0)
        .px(space::S2)
        .center()
        .radius(radius::SM)
        .hover(t.hover)
        .press(t.press)
        .on_press(f)
        .child(text(label.to_owned()).font(type_::LABEL).color(color).a11y_hidden())
}

/// The folder's name, and where it is.
fn split_path(path: &str) -> (&str, &str) {
    match path.trim_end_matches(['/', '\\']).rsplit_once(['/', '\\']) {
        Some((parent, name)) if !name.is_empty() => (name, if parent.is_empty() { "/" } else { parent }),
        _ => (path, ""),
    }
}

#[test]
fn paths() {
    assert_eq!(split_path("/Users/me/shop"), ("shop", "/Users/me"));
    assert_eq!(split_path(r"C:\work\shop"), ("shop", r"C:\work"));
    assert_eq!(split_path("/shop"), ("shop", "/"));
}

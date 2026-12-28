//! Saving a key before any agent asks for it: first which service, then the key.

use super::*;
use crate::{bring_back, call_with_key, update};
use kilit_client::unexpected;
use kilit_protocol::{Response, valid_host, valid_name};
use kilit_providers::{ALL, Hosts, concern};
use std::thread;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Pick,
    /// For a known service, or any other.
    Form(Option<&'static Provider>),
}

impl State {
    fn picks(&self) -> Vec<&'static Provider> {
        let wanted = self.pick.text.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&wanted);
        ALL.iter().filter(|p| has(p.name) || has(p.key) || has(p.id)).collect()
    }

    /// Where the key will be sent, as typed so far.
    fn typed_hosts(&self) -> Vec<String> {
        if let Some(Step::Form(Some(Provider { hosts: Hosts::Shared(_, hosts), .. }))) = self.adding {
            return hosts.iter().map(|h| h.to_string()).collect();
        }
        let host = |h: &str| {
            let h = h.trim().to_lowercase();
            // People copy whole addresses.
            let h = h.strip_prefix("https://").unwrap_or(&h);
            h.split('/').next().unwrap_or_default().to_owned()
        };
        self.host.text.split(',').map(host).filter(|h| !h.is_empty()).collect()
    }

    /// The key to save, or what is wrong with the fields.
    pub fn new_key(&self) -> Result<Request, String> {
        let Some(Step::Form(provider)) = self.adding else { return Err(String::new()) };
        let (name, hosts) = (self.name.text.trim().to_owned(), self.typed_hosts());
        if !valid_name(&name) {
            return Err("The name must look like FAL_KEY.".into());
        }
        if self.keys.iter().any(|k| k.name == name) {
            return Err(format!("{name} is already saved. Delete it first, or use another name."));
        }
        if hosts.is_empty() {
            return Err("Say where the key is sent.".into());
        }
        if let Some(h) = hosts.iter().find(|h| !valid_host(h)) {
            return Err(format!("{h} is not an address like api.example.com."));
        }
        if let Some(p @ Provider { hosts: Hosts::Own(domain, example), .. }) = provider {
            if Provider::of_hosts(&hosts) != Some(p) {
                return Err(format!("An address at {} looks like {example}.", p.name));
            }
            if hosts.iter().any(|h| h == domain || h.starts_with("*.")) {
                return Err(format!("Use only your own address, like {example}."));
            }
        }
        let value = Zeroizing::new(self.key.text.trim().to_owned());
        if value.is_empty() {
            return Err("Paste the key first.".into());
        }
        Ok(Request::Add { name, value, hosts, rules: self.rules })
    }
}

pub fn start(s: &mut State, tx: &mut Tx) {
    s.reset();
    s.pick.replace_text("");
    s.activity = None;
    s.adding = Some(Step::Pick);
    // Also if a request had opened the window.
    s.keep_open = true;
    tx.focus("pick", false);
}

fn choose(s: &mut State, tx: &mut Tx, provider: Option<&'static Provider>) {
    s.reset();
    s.adding = Some(Step::Form(provider));
    s.name.replace_text(provider.map_or("", |p| p.key));
    s.host.replace_text("");
    tx.focus(
        match provider {
            None => "name",
            Some(Provider { hosts: Hosts::Own(..), .. }) => "host",
            Some(_) => "key",
        },
        false,
    );
}

/// One step back. Returns whether there was one.
pub fn leave(s: &mut State, tx: &mut Tx) -> bool {
    match s.adding {
        None => return false,
        // The system still asks who it is.
        Some(_) if s.busy => {}
        Some(Step::Form(_)) => {
            s.reset();
            s.adding = Some(Step::Pick);
            tx.focus("pick", false);
        }
        Some(Step::Pick) => {
            s.stop_adding();
            tx.focus("add", false);
        }
    }
    true
}

fn escape(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    event.key == Key::Escape && leave(s, tx)
}

fn save(s: &mut State, _: &mut Tx) {
    if s.busy {
        return;
    }
    let request = match s.new_key() {
        Ok(request) => request,
        Err(message) => return s.message = Some(message),
    };
    let Request::Add { name, .. } = &request else { return };
    let (name, pasted) = (name.clone(), s.clipboard.take());
    s.key.replace_text("");
    s.key.set_revealed(false);
    s.message = None;
    s.busy = true;
    thread::spawn(move || {
        let (result, forgotten) = call_with_key(&request, pasted);
        update(move |s| {
            s.added(name, result);
            s.remind(forgotten);
        });
        bring_back(None);
    });
}

impl State {
    pub fn added(&mut self, name: String, result: Result<Response, String>) {
        // The window was closed meanwhile.
        if self.adding.is_none() {
            return;
        }
        self.busy = false;
        self.message = Some(match result {
            Ok(Response::Done) => {
                self.stop_adding();
                self.open = Some(name);
                return;
            }
            Ok(Response::Denied) => "Not confirmed, so nothing was saved. Try again.".into(),
            Ok(other) => unexpected(other),
            Err(message) => message,
        });
    }
}

pub fn page(s: &State, step: Step, k: Look, beside_list: bool) -> El {
    match step {
        Step::Pick => picker(s, k, beside_list),
        Step::Form(provider) => form(s, provider, k),
    }
}

fn back_button(label: &'static str, k: Look) -> El {
    back_to(label, "Go back", k, |s: &mut State, tx: &mut Tx| {
        leave(s, tx);
    })
}

fn picker(s: &State, k: Look, beside_list: bool) -> El {
    let t = &k.t;
    let picks = s.picks();
    let first = picks.first().map_or("other", |p| p.id);
    let search = field(&s.pick, t, k).w(k.inner).child(icon(&SEARCH, 14.0).color(t.text_secondary)).child(
        text_input(&s.pick, type_::BODY)
            .single_line()
            .key("pick")
            .label("Search services")
            .placeholder("Search services", t.text_secondary.alpha(0.8))
            .color(t.text)
            .w(k.inner - 2.0 * space::S3 - 14.0 - space::S2)
            .on_edit(|s: &mut State| &mut s.pick)
            .on_key_preview(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
                if event.key == Key::Down {
                    tx.focus(format!("pick {first}"), true);
                    return true;
                }
                escape(s, event, tx)
            })
            .on_submit(|s: &mut State, tx: &mut Tx| {
                let first = s.picks().first().copied();
                choose(s, tx, first);
            }),
    );
    let about = "Save it now, and agents only have to ask you to use it.";
    let top = col()
        .w_full()
        .px(PAD)
        .pb(space::S3)
        .gap(space::S2)
        .child(row().w_full().child(back_button(if beside_list { "Close" } else { "Keys" }, k)))
        .child(header(None, "Add a key".into(), about.into(), None, k.inner, k))
        .child(search);

    let service = |p: &'static Provider| {
        let saved = s.keys.iter().any(|key| Provider::of_hosts(&key.hosts) == Some(p));
        pick_row(p.id, badge(Some(p), SMALL_BADGE, k), p.name, p.key, saved, k, Some(p))
    };
    let other =
        pick_row("other", badge(None, SMALL_BADGE, k), "Other service", "Type its name and address", false, k, None);
    let rows = picks.into_iter().map(service).chain([other]).enumerate().flat_map(|(i, row)| {
        let separator = (i > 0).then(|| line(t).key(format!("line {i}")));
        separator.into_iter().chain([row])
    });
    let list = scrolled("services")
        .role("list")
        .label("Services")
        .focus_group()
        .child(card(t).key("rows").clip_rounded(radius::LG).children(rows));
    col().key("add-pick").w_full().grow(1.0).min_h(0.0).child(top).child(list)
}

fn pick_row(
    id: &'static str,
    badge: El,
    name: &'static str,
    about: &'static str,
    saved: bool,
    k: Look,
    provider: Option<&'static Provider>,
) -> El {
    let t = &k.t;
    let small = |value: &'static str| text(value).font(type_::LABEL).color(t.text_secondary).a11y_hidden();
    row()
        .key(format!("pick {id}"))
        .role("button")
        .label(format!("{name}, {about}{}", if saved { ", has a key" } else { "" }))
        .focusable(true)
        .w_full()
        .px(space::S3)
        .py(space::S2)
        .gap(space::S2)
        .center_y()
        .hover(t.hover)
        .press(t.press)
        .focus_fill(t.hover)
        .on_press(move |s: &mut State, tx: &mut Tx| choose(s, tx, provider))
        .child(badge)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(name).font(type_::TITLE).color(t.text).truncate().a11y_hidden())
                .child(small(about).truncate()),
        )
        .children(saved.then(|| small("Saved")))
        .child(icon(&FORWARD, 12.0).color(t.text_secondary))
}

fn form(s: &State, provider: Option<&'static Provider>, k: Look) -> El {
    let t = &k.t;
    let title = provider.map_or("Add another key".to_owned(), |p| format!("Add a key for {}", p.name));
    let about = match provider {
        Some(Provider { hosts: Hosts::Shared(_, hosts), .. }) => format!("It is sent only to {}.", hosts.join(", ")),
        _ => "It is sent only to the address below.".into(),
    };
    let header = header(Some(badge(provider, BADGE, k)), title, about, None, INNER, k);
    let name = labelled(
        "Name",
        "The variable that apps read, like FAL_KEY",
        text_input(&s.name, type_::BODY).key("name").on_edit(|s: &mut State| &mut s.name),
        &s.name,
        "NAME",
        k,
    );
    let mut page = col()
        .key("add-form")
        .w_full()
        .grow(1.0)
        .px(PAD)
        .pb(PAD)
        .gap(S4)
        .child(col().w_full().gap(space::S2).child(row().w_full().child(back_button("Services", k))).child(header))
        .child(name);
    let example = match provider {
        Some(Provider { hosts: Hosts::Shared(..), .. }) => None,
        Some(Provider { hosts: Hosts::Own(_, example), .. }) => Some((*example, "Yours, not one for all customers")),
        None => Some(("api.example.com", "Where the app sends the key")),
    };
    page = page.children(example.map(|(example, about)| {
        let input = text_input(&s.host, type_::BODY).key("host").on_edit(|s: &mut State| &mut s.host);
        labelled("Address", about, input, &s.host, example, k)
    }));
    page =
        page.child(key_field(s, provider.map(|p| p.page), save, k))
            .child(rules("new", s.rules, k, |s, _, rules| s.rules = rules));

    let about = match s.rules.ask {
        Ask::Never => "The agent never sees the key.",
        _ => "Projects still have to ask before they can use it.",
    };
    let hosts = s.typed_hosts();
    let concern = concern(&s.key.text, &hosts).filter(|_| !hosts.is_empty());
    let mut buttons = row().w_full().gap(space::S2).center_y();
    if !s.items.is_empty() {
        let waiting = text("An agent is waiting too").key("more").font(type_::LABEL).color(t.text_secondary);
        buttons = buttons.child(waiting);
    }
    let cancel = button("cancel", "Cancel", false, k, |s: &mut State, tx: &mut Tx| {
        if !s.busy {
            s.stop_adding();
            tx.focus("add", false);
        }
    });
    page.child(el().grow(1.0))
        .child(note(s, concern, about, k))
        .child(buttons.child(el().grow(1.0)).child(cancel).child(save_button(s, "Save key", save, k)))
}

fn labelled(
    label: &'static str,
    about: &'static str,
    input: El,
    edit: &TextEdit,
    placeholder: &'static str,
    k: Look,
) -> El {
    let t = &k.t;
    let top = row()
        .w_full()
        .center_y()
        .gap(space::S2)
        .child(text(label).font(type_::LABEL).color(t.text).grow(1.0))
        .child(text(about).font(type_::LABEL).color(t.text_secondary));
    let input = input
        .single_line()
        .label(label)
        .placeholder(placeholder, t.text_secondary.alpha(0.6))
        .color(t.text)
        .w(INNER - 2.0 * space::S3)
        .on_key_preview(escape)
        .on_submit(save);
    col().w_full().gap(6.0).child(top).child(field(edit, t, k).w(INNER).child(input))
}

/// For the field of the key, which requests use too.
pub fn escape_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    s.clipboard.key(event);
    escape(s, event, tx)
}

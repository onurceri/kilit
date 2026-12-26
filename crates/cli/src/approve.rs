//! The terminal interface for the human. It must run in a terminal the agent
//! does not control; the system's authentication is what actually protects.

use crate::Result;
use crate::clipboard::{Pasted, forgotten};
use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::{Ask, DAY, DEFAULT_DAILY_LIMIT, MAX_DAILY_LIMIT, PendingItem, Request, Response, Rules, span};
use kilit_providers::{Provider, concern_about};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::prelude::*;
use ratatui::widgets::{Block, BorderType, Padding, Paragraph, Wrap};
use std::io::{IsTerminal, stdin, stdout};
use std::process::ExitCode;
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

const ACCENT: Color = Color::Rgb(255, 90, 31);

const ASKS: [(Ask, &str); 3] =
    [(Ask::Once, "once per project"), (Ask::EveryRun, "every run"), (Ask::Never, "never, except for new hosts")];
const LASTS: [Option<u64>; 4] = [None, Some(DAY), Some(7 * DAY), Some(30 * DAY)];

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Key,
    Limit,
    Ask,
    Lasts,
}

/// For a key. Large enough that it does not move, which would leave a copy behind.
pub fn room() -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(4096))
}

/// The entry `by` places after the current one, around the end.
fn cycle<T: Copy + PartialEq>(all: &[T], now: T, by: isize) -> T {
    let at = all.iter().position(|x| *x == now).unwrap_or(0) as isize;
    all[(at + by).rem_euclid(all.len() as isize) as usize]
}

/// A key and what it does stay together when a narrow terminal needs more lines.
fn in_lines(keys: &[(&'static str, &'static str)], width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::default()];
    for (key, does) in keys {
        let gap = if lines.last().unwrap().spans.is_empty() { 0 } else { 3 };
        if gap > 0 && lines.last().unwrap().width() + gap + Line::from(format!("{key} {does}")).width() > width {
            lines.push(Line::default());
        }
        let line = lines.last_mut().unwrap();
        if !line.spans.is_empty() {
            line.push_span(" ".repeat(gap));
        }
        line.push_span(key.fg(ACCENT).bold());
        line.push_span(format!(" {does}"));
    }
    lines
}

struct App {
    items: Vec<PendingItem>,
    /// The request the fields belong to. A typed key never moves to another request.
    current: Option<u64>,
    key: Zeroizing<String>,
    /// What the clipboard held when the key came from it.
    pasted: Option<Pasted>,
    limit: String,
    rules: Rules,
    field: Field,
    message: String,
}

enum Action {
    None,
    Quit,
    Send(Request),
}

impl App {
    fn new() -> Self {
        let mut app = Self {
            items: Vec::new(),
            current: None,
            key: Default::default(),
            pasted: None,
            limit: String::new(),
            rules: Rules::default(),
            field: Field::Key,
            message: String::new(),
        };
        app.select(None);
        app
    }

    fn update(&mut self, items: Vec<PendingItem>) {
        self.items = items;
        if self.item().is_none() {
            self.select(self.items.first().map(|i| i.id));
        }
    }

    fn select(&mut self, id: Option<u64>) {
        self.current = id;
        self.key = room();
        self.pasted = None;
        self.limit = self.item().map_or(DEFAULT_DAILY_LIMIT, |i| i.daily_limit).to_string();
        self.rules = Rules::default();
        self.field = self.fields()[0];
    }

    fn item(&self) -> Option<&PendingItem> {
        self.items.iter().find(|i| Some(i.id) == self.current)
    }

    /// What the human can fill in for this request.
    fn fields(&self) -> &'static [Field] {
        match self.item() {
            Some(i) if i.run => &[Field::Key], // nothing is shown for it
            Some(i) if i.saved => &[Field::Limit],
            Some(i) if i.replace => &[Field::Key],
            _ => &[Field::Key, Field::Limit, Field::Ask, Field::Lasts],
        }
    }

    fn choose(&mut self, by: isize) {
        match self.field {
            Field::Ask => self.rules.ask = cycle(&ASKS.map(|a| a.0), self.rules.ask, by),
            Field::Lasts => self.rules.lasts = cycle(&LASTS, self.rules.lasts, by),
            _ => {}
        }
    }

    fn position(&self) -> usize {
        self.items.iter().position(|i| Some(i.id) == self.current).unwrap_or(0)
    }

    /// Not with an arrow, which people use to move between the fields: a pasted key is dropped.
    fn next_request(&mut self) {
        if self.items.len() > 1 {
            let at = (self.position() + 1) % self.items.len();
            self.select(Some(self.items[at].id));
            self.message.clear();
        }
    }

    fn approve(&mut self) -> Action {
        let Some(item) = self.item() else { return Action::None };
        let (id, saved) = (item.id, item.saved);
        let limit = self.limit.parse().ok().filter(|n| (1..=MAX_DAILY_LIMIT).contains(n));
        let Some(daily_limit) = limit else {
            self.message = format!("The daily limit must be from 1 to {MAX_DAILY_LIMIT}.");
            return Action::None;
        };
        if !saved && self.key.is_empty() {
            self.message = "Paste the key first.".into();
            return Action::None;
        }
        let value = (!saved).then(|| std::mem::take(&mut self.key));
        Action::Send(Request::Approve { id, value, daily_limit, rules: self.rules })
    }

    fn insert(&mut self, text: &str) {
        match self.field {
            Field::Limit => self.limit.extend(text.chars().filter(char::is_ascii_digit)),
            Field::Key if self.item().is_some_and(|i| !i.saved) => self.key.push_str(text),
            _ => {}
        }
    }

    fn on(&mut self, event: Event) -> Action {
        let key = match event {
            Event::Paste(mut text) => {
                self.insert(text.trim());
                text.zeroize();
                return Action::None;
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => key,
            _ => return Action::None,
        };
        let mut none = String::new();
        let field: &mut String = match self.field {
            Field::Key => &mut self.key,
            Field::Limit => &mut self.limit,
            _ => &mut none,
        };
        match key.code {
            KeyCode::Esc => return Action::Quit,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return Action::Quit,
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return self.current.map_or(Action::None, |id| Action::Send(Request::Deny { id }));
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => self.next_request(),
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => field.zeroize(),
            KeyCode::Char(c) if key.modifiers.difference(KeyModifiers::SHIFT).is_empty() => {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            KeyCode::Backspace => drop(field.pop()),
            KeyCode::Tab | KeyCode::Down => self.field = cycle(self.fields(), self.field, 1),
            KeyCode::BackTab | KeyCode::Up => self.field = cycle(self.fields(), self.field, -1),
            KeyCode::Right => self.choose(1),
            KeyCode::Left => self.choose(-1),
            KeyCode::Enter => return self.approve(),
            _ => {}
        }
        Action::None
    }

    /// The keys that do something right now, and what.
    fn shortcuts(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = Vec::new();
        if let Some(item) = self.item() {
            if self.fields().len() > 1 {
                keys.push(("↑↓", "move"));
            }
            if matches!(self.field, Field::Ask | Field::Lasts) {
                keys.push(("←→", "change"));
            }
            if item.saved {
                keys.push(("enter", "allow"));
            } else if !self.key.is_empty() {
                keys.push(("enter", "save"));
            }
            keys.push(("ctrl+d", "deny"));
            if self.items.len() > 1 {
                keys.push(("ctrl+n", "next request"));
            }
        }
        keys.push(("esc", "quit"));
        keys
    }

    fn draw(&self, frame: &mut Frame) {
        let mut lines = Vec::new();
        if let Some(item) = self.item() {
            let field = |name: &str, value: String| Line::from(vec![format!("{name:<16}").dim(), value.into()]);
            let input = |name: &str, value: String, active: bool| {
                let cursor = if active { "▏" } else { "" };
                let mark = if active { "› ".fg(ACCENT) } else { "  ".into() };
                Line::from(vec![format!("{name:<14}").dim(), mark, value.into(), cursor.fg(ACCENT)])
            };
            let title = if item.run {
                format!("Use {} for one run?", item.name)
            } else if item.saved {
                format!("Allow {}?", item.name)
            } else if item.replace {
                format!("Replace {}?", item.name)
            } else {
                format!("Add {}?", item.name)
            };
            lines.push(Line::from(title).bold());
            lines.push(Line::default());
            lines.push(field("Asked by", format!("{} (not verified)", item.requester)));
            lines.push(field("Project", item.project.clone()));
            lines.push(field("Sent only to", item.hosts.join(", ")));
            if let Some(page) = Provider::of_hosts(&item.hosts).map(|p| p.page).filter(|_| !item.saved) {
                lines.push(field("Get a key at", page.into()));
            }
            lines.push(Line::default());
            if !item.saved {
                let mut line = input("Key", "•".repeat(self.key.chars().count().min(40)), self.field == Field::Key);
                if self.key.is_empty() {
                    line.push_span("paste it here".dim());
                }
                lines.push(line);
            }
            if !item.run && !item.replace {
                lines.push(input("Daily limit", self.limit.clone(), self.field == Field::Limit));
            }
            if !item.saved && !item.replace {
                let choice = |name: &str, value: String, active: bool| {
                    let (mark, value) =
                        if active { ("› ".fg(ACCENT), format!("‹ {value} ›")) } else { ("  ".into(), value) };
                    Line::from(vec![format!("{name:<14}").dim(), mark, value.into()])
                };
                let ask = ASKS.iter().find(|a| a.0 == self.rules.ask).map_or("", |a| a.1);
                lines.push(choice("Ask me", ask.into(), self.field == Field::Ask));
                let lasts = self.rules.lasts.map_or("never".into(), span);
                lines.push(choice("Access expires", lasts, self.field == Field::Lasts));
            }
            if let Some(concern) = concern_about(item, &self.key) {
                lines.push(Line::default());
                lines.push(concern.yellow().bold().into());
            }
            lines.push(Line::default());
            let hint = match item {
                i if i.run => "You chose to be asked before every run that uses this key.",
                i if i.saved => {
                    "The key is already saved. The agent never sees it. The limit counts requests, not money."
                }
                i if i.replace => {
                    "The agent says the saved key fails. The new one replaces it in every project. Limits and rules stay as they are."
                }
                _ => "The agent never sees the key. The limit counts requests, not money.",
            };
            lines.push(hint.dim().into());
        } else {
            lines.push("Nothing is waiting.".bold().into());
            lines.push("New requests appear here.".dim().into());
        }
        if !self.message.is_empty() {
            lines.push(Line::default());
            lines.push(self.message.clone().yellow().into());
        }
        let mut block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().dim())
            .title(format!(" {NAME} ").bold().fg(ACCENT))
            .padding(Padding::symmetric(2, u16::from(frame.area().height >= 24)));
        if self.items.len() > 1 {
            let count = format!(" {} of {} ", self.position() + 1, self.items.len());
            block = block.title(Line::from(count).right_aligned());
        }
        let inside = block.inner(frame.area());
        frame.render_widget(block, frame.area());
        // Always in sight, also when the rest does not fit.
        let shortcuts = in_lines(&self.shortcuts(), inside.width as usize);
        let [above, _, below] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1), Constraint::Length(shortcuts.len() as u16)])
                .areas(inside);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), above);
        frame.render_widget(Paragraph::new(shortcuts), below);
    }
}

pub fn approve() -> Result<ExitCode> {
    if !stdin().is_terminal() || !stdout().is_terminal() {
        return Err(format!("`{COMMAND} approve` is for the human, in their own terminal"));
    }
    kilit_client::protect_memory();
    let mut app = App::new();
    app.update(pending()?);
    let mut terminal = open();
    let result = main_loop(&mut terminal, &mut app);
    close();
    result.map(|_| ExitCode::SUCCESS)
}

fn open() -> ratatui::DefaultTerminal {
    let terminal = ratatui::init();
    let _ = execute!(stdout(), EnableBracketedPaste);
    terminal
}

fn close() {
    let _ = execute!(stdout(), DisableBracketedPaste);
    ratatui::restore();
}

fn pending() -> Result<Vec<PendingItem>> {
    match kilit_client::call(&Request::Pending { seen: None })? {
        Response::Pending { items, .. } => Ok(items),
        other => Err(kilit_client::unexpected(other)),
    }
}

fn main_loop(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|f| app.draw(f)).map_err(|e| e.to_string())?;
        if event::poll(Duration::from_millis(700)).map_err(|e| e.to_string())? {
            let event = event::read().map_err(|e| e.to_string())?;
            if matches!(event, Event::Paste(_)) && app.field == Field::Key {
                app.pasted = Pasted::now();
            }
            match app.on(event) {
                Action::None => continue,
                Action::Quit => return Ok(()),
                Action::Send(request) => {
                    app.message = "Confirm that it is you…".into();
                    terminal.draw(|f| app.draw(f)).map_err(|e| e.to_string())?;
                    app.message = send(&request, terminal)?;
                    if let Request::Approve { value: Some(value), .. } = &request
                        && app.message == APPROVED
                    {
                        app.message += forgotten(app.pasted.take(), value);
                    }
                }
            }
        }
        app.update(pending()?);
    }
}

const APPROVED: &str = "Done. The agent can continue.";

fn send(request: &Request, terminal: &mut ratatui::DefaultTerminal) -> Result<String> {
    let approval = matches!(request, Request::Approve { .. });
    let answer = if approval && cfg!(target_os = "linux") {
        // The password prompt may need this terminal.
        close();
        let answer = kilit_client::with_terminal_prompt(|| kilit_client::call(request));
        *terminal = open();
        answer?
    } else {
        kilit_client::call(request)?
    };
    Ok(match answer {
        Response::Done if approval => APPROVED.into(),
        Response::Done => "Denied.".into(),
        Response::Denied => "Not confirmed, so nothing was saved.".into(),
        other => kilit_client::unexpected(other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn item(id: u64, name: &str, saved: bool) -> PendingItem {
        PendingItem {
            id,
            name: name.into(),
            project: "/tmp/shop".into(),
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

    fn screen(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(80, 18)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        terminal.backend().to_string()
    }

    fn press(app: &mut App, code: KeyCode) -> Action {
        app.on(Event::Key(code.into()))
    }

    fn next_request(app: &mut App) {
        app.on(Event::Key(event::KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL)));
    }

    #[test]
    fn shows_the_request_but_never_the_key() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", false), item(2, "B_KEY", false)]);
        app.on(Event::Paste("super-secret\n".into()));
        let screen = screen(&app);
        for text in ["Add FAL_KEY?", "claude", "/tmp/shop", "*.fal.run", "••••••••••••▏", "1 of 2"]
        {
            assert!(screen.contains(text), "{text} missing in\n{screen}");
        }
        assert!(!screen.contains("super"));
    }

    #[test]
    fn a_typed_key_never_reaches_another_request() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", false), item(2, "OTHER_KEY", false)]);
        app.on(Event::Paste("fal-value".into()));
        app.update(vec![item(2, "OTHER_KEY", false)]); // the first one was answered elsewhere
        assert_eq!((app.current, app.key.as_str()), (Some(2), ""));
        app.on(Event::Paste("other".into()));
        next_request(&mut app);
        assert_eq!(app.key.as_str(), "other", "the only request stays as it is");
    }

    #[test]
    fn arrows_move_between_the_fields_and_keep_the_key() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", false), item(2, "OTHER_KEY", false)]);
        app.on(Event::Paste("fal-value".into()));
        let marked = |app: &App| {
            let shown = screen(app);
            shown.lines().find(|l| l.contains('›')).map(|l| l[4..].trim().to_owned()).unwrap()
        };
        use KeyCode::{Down, Up};
        for (code, field) in [(Down, "Daily limit"), (Down, "Ask me"), (Down, "Access"), (Down, "Key"), (Up, "Access")]
        {
            press(&mut app, code);
            assert!(marked(&app).contains(field), "{field}: {}", marked(&app));
        }
        let shown = screen(&app);
        for hint in ["↑↓ move", "←→ change", "ctrl+n next request", "esc quit"] {
            assert!(shown.contains(hint), "{hint} missing in\n{shown}");
        }
        assert_eq!((app.current, app.key.as_str()), (Some(1), "fal-value"));
        next_request(&mut app);
        assert_eq!((app.current, app.key.as_str()), (Some(2), ""));
    }

    #[test]
    fn sends_the_key_and_the_edited_limit() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", false)]);
        assert!(matches!(press(&mut app, KeyCode::Enter), Action::None));
        app.on(Event::Paste("fal-value".into()));
        press(&mut app, KeyCode::Tab);
        for code in [KeyCode::Backspace, KeyCode::Char('x'), KeyCode::Char('5')] {
            press(&mut app, code);
        }
        let Action::Send(Request::Approve { id: 1, value, daily_limit: 105, .. }) = press(&mut app, KeyCode::Enter)
        else {
            panic!("limit is {:?}", app.limit)
        };
        assert_eq!(value.unwrap().as_str(), "fal-value");
    }

    #[test]
    fn a_saved_key_only_needs_consent() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", true)]);
        assert!(screen(&app).contains("Allow FAL_KEY?") && !screen(&app).contains("•"));
        app.on(Event::Paste("not-a-number".into()));
        let sent = press(&mut app, KeyCode::Enter);
        assert!(matches!(sent, Action::Send(Request::Approve { value: None, daily_limit: 100, .. })));
    }

    #[test]
    fn a_replacement_only_needs_the_new_key() {
        let mut app = App::new();
        app.update(vec![PendingItem { replace: true, ..item(1, "FAL_KEY", false) }]);
        let shown = screen(&app);
        assert!(shown.contains("Replace FAL_KEY?") && !shown.contains("Daily limit"), "{shown}");
        assert!(matches!(press(&mut app, KeyCode::Enter), Action::None), "without a key there is nothing to send");
        app.on(Event::Paste("new-value".into()));
        press(&mut app, KeyCode::Tab);
        let Action::Send(Request::Approve { value, .. }) = press(&mut app, KeyCode::Enter) else { panic!() };
        assert_eq!(value.unwrap().as_str(), "new-value");
    }

    #[test]
    fn chooses_when_to_ask_and_how_long_it_lasts() {
        let mut app = App::new();
        app.update(vec![item(1, "FAL_KEY", false)]);
        app.on(Event::Paste("fal-value".into()));
        for code in [KeyCode::Tab, KeyCode::Tab, KeyCode::Right, KeyCode::Tab, KeyCode::Left] {
            press(&mut app, code);
        }
        let shown = screen(&app);
        assert!(shown.contains("every run") && shown.contains("‹ 30 days ›"), "{shown}");
        let Action::Send(Request::Approve { rules, .. }) = press(&mut app, KeyCode::Enter) else { panic!() };
        assert_eq!(rules, Rules { ask: Ask::EveryRun, lasts: Some(30 * DAY) });
        app.update(vec![item(2, "B_KEY", false)]);
        assert_eq!(app.rules, Rules::default(), "choices do not carry over");
    }

    #[test]
    fn shows_only_the_keys_that_do_something_now() {
        let keys = |app: &App| app.shortcuts().iter().map(|(key, _)| *key).collect::<Vec<_>>();
        let mut app = App::new();
        assert_eq!(keys(&app), ["esc"]);
        app.update(vec![item(1, "FAL_KEY", false)]);
        assert_eq!(keys(&app), ["↑↓", "ctrl+d", "esc"]);
        assert!(screen(&app).contains("paste it here"));
        app.on(Event::Paste("fal-value".into()));
        press(&mut app, KeyCode::Up);
        assert_eq!(keys(&app), ["↑↓", "←→", "enter", "ctrl+d", "esc"]);
        app.update(vec![item(2, "B_KEY", true), item(3, "C_KEY", true)]);
        assert_eq!(keys(&app), ["enter", "ctrl+d", "ctrl+n", "esc"]);
        // A small terminal shows them all, on more lines.
        let mut terminal = Terminal::new(TestBackend::new(34, 10)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        let shown = terminal.backend().to_string();
        for hint in ["enter allow", "ctrl+d deny", "ctrl+n next request", "esc quit"] {
            assert!(shown.contains(hint), "{hint} missing in\n{shown}");
        }
    }

    #[test]
    fn one_run_only_needs_a_yes() {
        let mut app = App::new();
        app.update(vec![PendingItem { run: true, ..item(1, "FAL_KEY", true) }]);
        let shown = screen(&app);
        assert!(shown.contains("Use FAL_KEY for one run?") && !shown.contains("Daily limit"), "{shown}");
        app.on(Event::Paste("text".into()));
        assert!(matches!(press(&mut app, KeyCode::Enter), Action::Send(Request::Approve { value: None, .. })));
    }
}

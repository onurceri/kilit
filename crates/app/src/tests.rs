use super::*;
use rune::{Env, Runtime};

fn item(id: u64, name: &str) -> PendingItem {
    example(id, name, false)
}

fn window(items: Vec<PendingItem>) -> Runtime<State> {
    let mut state = State::new();
    state.receive(items, vec![]);
    let mut rt = Runtime::new(state, view::view, view::SIZE, Env { system_dark: true, scale: 2.0 });
    rt.frame(0.0);
    rt
}

fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn shows_the_fields_only_when_a_request_waits() {
    let rt = window(vec![]);
    assert!(rt.find("notice").is_some() && rt.find("save").is_none());
    let mut rt = window(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY")]);
    rt.state.key.replace_text("0123456789".repeat(16)); // about as long as keys get
    for revealed in [false, true] {
        rt.state.key.set_revealed(revealed);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        for key in
            ["title", "key", "eye", "limit", "new ask Never", "new lasts 30 days", "create", "more", "deny", "save"]
        {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is missing"));
            assert!(x > 0.0 && x < view::SIZE.0 && y > 0.0 && y < view::SIZE.1, "{key} is outside the window");
        }
    }
}

#[test]
fn save_without_a_key_only_explains() {
    let mut rt = window(vec![item(1, "FAL_KEY")]);
    press(&mut rt, "save");
    assert!(!rt.state.busy && rt.state.message.as_deref() == Some("Paste the key first."));
}

#[test]
fn an_approval_takes_the_key_out_of_the_field() {
    let mut s = State::new();
    s.receive(vec![item(1, "FAL_KEY")], vec![]);
    s.key.replace_text(" the-value\n");
    s.limit.replace_text("0");
    assert!(s.approval().is_none() && !s.busy);
    s.limit.replace_text("25");
    let Some(Request::Approve { id: 1, value: Some(value), daily_limit: 25, .. }) = s.approval() else { panic!() };
    assert_eq!((value.as_str(), s.key.text.is_empty(), s.busy), ("the-value", true, true));
    assert!(s.approval().is_none(), "a second press sends nothing");
    s.answered(1, true, Ok(Response::Denied));
    assert!(!s.busy && s.message.unwrap().contains("nothing was saved"));
}

#[test]
fn a_typed_key_never_reaches_another_request() {
    let mut s = State::new();
    s.receive(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY")], vec![]);
    s.key.replace_text("fal-value");
    s.receive(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY"), item(3, "THIRD_KEY")], vec![]);
    assert_eq!(s.key.text.as_str(), "fal-value", "a new request does not disturb typing");
    s.receive(vec![item(2, "OTHER_KEY")], vec![]);
    assert!(s.current == Some(2) && s.key.text.is_empty());
}

#[test]
fn the_eye_shows_the_key_until_it_is_sent_or_replaced() {
    let mut rt = window(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY")]);
    rt.state.key.replace_text("abc");
    assert!(!rt.state.key.is_revealed());
    press(&mut rt, "eye");
    assert!(rt.state.key.is_revealed() && rt.state.key.text.as_str() == "abc");
    press(&mut rt, "eye");
    assert!(!rt.state.key.is_revealed());

    rt.state.key.set_revealed(true);
    assert!(rt.state.approval().is_some() && !rt.state.key.is_revealed());
    rt.state.key.set_revealed(true);
    rt.state.receive(vec![item(2, "OTHER_KEY")], vec![]);
    assert!(!rt.state.key.is_revealed());
}

fn state(scene: &str) -> State {
    let mut state = State::new();
    SCENES.iter().find(|(name, _)| *name == scene).unwrap().1(&mut state);
    state
}

#[test]
fn a_saved_key_has_no_key_field_and_needs_no_value() {
    let mut s = state("saved");
    assert!(matches!(s.approval(), Some(Request::Approve { value: None, .. })));
    let mut rt = Runtime::new(state("saved"), view::view, view::SIZE, Env { system_dark: false, scale: 1.0 });
    rt.frame(0.0);
    assert!(rt.find("save").is_some() && rt.find("key").is_none());
}

#[test]
fn a_new_count_does_not_disturb_an_edit() {
    let mut rt = page("key");
    rt.wheel(200.0, 400.0, -2000.0);
    settle(&mut rt);
    press(&mut rt, "limit FAL_KEY /Users/me/work/shop");
    assert!(rt.state.limit_of.is_some() && rt.state.limit.text.as_str() == "250");
    rt.state.limit.replace_text("15");
    let keys = state("keys").keys;
    rt.state.receive(vec![], keys);
    assert_eq!(rt.state.limit.text.as_str(), "15");
    rt.state.receive(vec![item(9, "NEW_KEY")], vec![]);
    assert!(rt.state.limit_of.is_none() && rt.state.limit.text.as_str() == "100", "a request takes over");
}

#[test]
fn an_approval_is_confirmed_even_when_the_list_updates_first() {
    let mut s = state("typed");
    assert!(s.approval().is_some());
    s.receive(vec![item(2, "OTHER_KEY")], vec![]);
    s.answered(1, true, Ok(Response::Done));
    assert_eq!(s.finished, Some(("FAL_KEY".into(), "claude".into())));
    s.finished = None;
    s.answered(2, false, Ok(Response::Done));
    assert!(s.finished.is_none(), "a denial is not a success");
}

#[test]
fn the_choices_for_a_new_key_are_sent_with_it() {
    use kilit_protocol::{Ask, DAY};
    let mut rt = window(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY")]);
    rt.state.key.replace_text("the-value");
    press(&mut rt, "new ask Every run");
    press(&mut rt, "new lasts 7 days");
    let Some(Request::Approve { rules, .. }) = rt.state.approval() else { panic!() };
    assert_eq!(rules, Rules { ask: Ask::EveryRun, lasts: Some(7 * DAY) });
    rt.state.receive(vec![item(2, "OTHER_KEY")], vec![]);
    assert_eq!(rt.state.rules, Rules::default(), "choices do not carry over");
}

#[test]
fn a_replacement_only_needs_the_new_key() {
    let mut rt = window(vec![PendingItem { replace: true, ..item(1, "FAL_KEY") }]);
    assert!(rt.find("key").is_some() && rt.find("limit").is_none() && rt.find("new ask Never").is_none());
    press(&mut rt, "save");
    assert_eq!(rt.state.message.as_deref(), Some("Paste the key first."));
    rt.state.key.replace_text("the-value");
    assert!(matches!(rt.state.approval(), Some(Request::Approve { id: 1, value: Some(_), .. })));
}

#[test]
fn one_run_only_needs_a_yes() {
    let mut rt = Runtime::new(state("run"), view::view, view::SIZE, Env { system_dark: true, scale: 1.0 });
    rt.frame(0.0);
    assert!(rt.find("save").is_some());
    for key in ["key", "limit", "new ask Never"] {
        assert!(rt.find(key).is_none(), "{key} makes no sense here");
    }
    assert!(matches!(rt.state.approval(), Some(Request::Approve { value: None, .. })));
}

fn page(scene: &str) -> Runtime<State> {
    let mut rt = Runtime::new(state(scene), view::view, view::SIZE, Env { system_dark: true, scale: 1.0 });
    rt.frame(0.0);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

fn key(rt: &mut Runtime<State>, key: rune::Key) {
    rt.key(rune::KeyEvent { key, mods: Default::default() });
    settle(rt);
}

#[test]
fn searches_names_projects_and_hosts() {
    let mut s = state("many");
    for (typed, expected) in [("", 20), (" fal_ ", 1), ("GROQ.com", 1), ("no such key", 0)] {
        s.search.replace_text(typed);
        assert_eq!(s.found().len(), expected, "{typed}");
    }
    s.search.replace_text("mobile");
    let used = |k: &&OverviewItem| k.projects.iter().any(|p| p.project.contains("mobile"));
    assert!(!s.found().is_empty() && s.found().iter().all(used));
}

#[test]
fn a_search_without_a_result_says_so_and_can_be_cleared() {
    for size in [view::SIZE, view::WIDE] {
        let mut rt = App::new(spec()).headless_runtime(size, Env { system_dark: true, scale: 1.0 });
        rt.state = state("no-match");
        rt.frame(0.0);
        assert!(rt.find("notice").is_some());
        press(&mut rt, "clear-search");
        settle(&mut rt);
        assert!(rt.state.search.text.is_empty() && rt.state.found().len() == 20 && rt.find("notice").is_none());
    }
}

#[test]
fn the_list_works_with_the_keyboard() {
    use rune::Key;
    let mut start = state("many");
    start.search.replace_text("token");
    // Unlike a bare runtime, the app also handles Escape.
    let mut rt = App::new(spec()).headless_runtime(view::SIZE, Env { system_dark: true, scale: 1.0 });
    rt.state = start;
    rt.frame(0.0);
    key(&mut rt, Key::Down);
    key(&mut rt, Key::Down);
    let second = rt.state.found()[1].name.clone();
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.open, Some(second.clone()));
    key(&mut rt, Key::Escape);
    assert!(rt.state.open.is_none() && rt.state.search.text.as_str() == "token", "back keeps the search");
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.open, Some(second), "back returns to the same row");
    key(&mut rt, Key::Escape);
    key(&mut rt, Key::Escape);
    assert!(rt.state.search.text.is_empty());
}

#[test]
fn back_returns_to_the_place_in_the_list() {
    let mut rt = page("many");
    rt.wheel(200.0, 400.0, -2000.0);
    settle(&mut rt);
    let visible = |rt: &mut Runtime<State>| rt.find("open VERCEL_TOKEN").is_some_and(|(_, y)| y < view::SIZE.1);
    assert!(visible(&mut rt), "the list scrolls to its end");
    press(&mut rt, "open VERCEL_TOKEN");
    settle(&mut rt);
    press(&mut rt, "back");
    settle(&mut rt);
    assert!(visible(&mut rt));
}

#[test]
fn a_key_has_a_page_until_it_is_deleted() {
    let mut rt = page("keys");
    assert!(rt.find("saved ask Never").is_none(), "the list shows no settings");
    press(&mut rt, "open FAL_KEY");
    for key in ["saved ask Never", "saved lasts 1 day", "revoke FAL_KEY /Users/me/work/shop", "delete"] {
        assert!(rt.find(key).is_some(), "{key} is missing");
    }
    let mut keys = state("keys").keys;
    keys.retain(|k| k.name != "FAL_KEY");
    rt.state.receive(vec![], keys);
    assert!(rt.state.open.is_none());
}

fn wide(scene: &str) -> Runtime<State> {
    let mut rt = App::new(spec()).headless_runtime(view::WIDE, Env { system_dark: true, scale: 1.0 });
    rt.state = state(scene);
    rt.frame(0.0);
    rt
}

fn shown(rt: &Runtime<State>) -> &str {
    &rt.state.shown_key().unwrap().name
}

#[test]
fn a_wide_window_shows_the_list_and_a_key() {
    let mut rt = wide("many");
    assert!(rt.find("back").is_none() && rt.find("saved ask Never").is_some(), "the first key is open");
    press(&mut rt, "open FAL_KEY");
    assert_eq!(shown(&rt), "FAL_KEY");
    assert!(rt.find("search").is_some() && rt.find("delete").is_some());

    // Another key must not take over a half-typed limit.
    press(&mut rt, "limit FAL_KEY /Users/me/work/shop");
    assert!(rt.state.limit_of.is_some());
    press(&mut rt, "open GROQ_API_KEY");
    assert!(rt.state.limit_of.is_none() && shown(&rt) == "GROQ_API_KEY");
}

#[test]
fn arrow_keys_choose_the_key_beside_the_list() {
    use rune::Key;
    let mut rt = wide("many");
    let names: Vec<String> = rt.state.listed().iter().map(|k| k.name.clone()).collect();
    for name in &names[..3] {
        key(&mut rt, Key::Down);
        assert_eq!(shown(&rt), name);
    }
    key(&mut rt, Key::Up);
    assert_eq!(shown(&rt), names[1]);
}

#[test]
fn a_request_fits_into_a_wide_window() {
    let rt = wide("typed");
    let middle = view::WIDE.0 / 2.0;
    for key in ["key", "save", "new ask Never"] {
        let (x, _) = rt.find(key).unwrap();
        assert!((x - middle).abs() < view::SIZE.0 / 2.0, "{key} is not in the middle");
    }
    assert!(rt.find("search").is_none());

    let mut rt = App::new(spec()).headless_runtime(view::MAX, Env { system_dark: true, scale: 1.0 });
    rt.state = state("typed");
    rt.frame(0.0);
    let height = rt.find("save").unwrap().1 - rt.find("title").unwrap().1;
    assert!(height < view::SIZE.1, "the buttons stay near the fields: {height}");
}

#[test]
fn the_content_grows_with_the_window() {
    let revoke = |size| {
        let mut rt = App::new(spec()).headless_runtime(size, Env { system_dark: true, scale: 1.0 });
        rt.state = state("key");
        rt.frame(0.0);
        rt.find("delete").unwrap().0
    };
    // The button at the right edge stays there.
    let distance = view::WIDE.0 - revoke(view::WIDE);
    assert!((view::MAX.0 - revoke(view::MAX) - distance).abs() < 1.0);
    assert!((view::SIZE.0 - revoke(view::SIZE) - distance).abs() < 1.0);
}

#[test]
fn the_theme_follows_the_system_until_one_is_chosen() {
    use settings::Theme;
    assert!(Theme::System.dark(true) && !Theme::System.dark(false));
    assert!(Theme::Dark.dark(false) && !Theme::Light.dark(true));
    assert!(wide("keys").find("theme Light").is_some());
}

fn folder_of<'a>(s: &'a State, key: &str) -> &'a str {
    &s.settings.folders.folder_of(key).name
}

#[test]
fn folders_close_except_while_searching() {
    let mut rt = wide("folder");
    key(&mut rt, rune::Key::Escape);
    let media =
        |rt: &Runtime<State>| rt.state.listed().iter().filter(|k| folder_of(&rt.state, &k.name) == "Media").count();
    assert_eq!(media(&rt), 2);
    press(&mut rt, "folder Media");
    assert_eq!(media(&rt), 0);
    rt.state.open = None;
    assert_eq!(shown(&rt), rt.state.listed()[0].name, "a hidden key is not opened by itself");
    rt.state.search.replace_text("media");
    assert_eq!((media(&rt), rt.state.found().len()), (2, 2), "the search knows folders and opens them");
    assert!(wide("many").find("folder ").is_none(), "no headings without folders");
}

#[test]
fn a_folder_is_made_renamed_and_deleted_in_the_list() {
    let mut rt = wide("many");
    press(&mut rt, "new-folder");
    settle(&mut rt);
    press(&mut rt, "folder-save");
    assert!(rt.state.folder_note.is_some() && !rt.state.settings.folders.any(), "a name is needed");
    rt.state.folder.replace_text("Work");
    key(&mut rt, rune::Key::Enter);
    assert!(rt.state.naming.is_none() && rt.find("folder Work").is_some());
    rt.state.place("FAL_KEY", &Place::Into("Work".into()));
    rt.frame(1.0 / 60.0);

    press(&mut rt, "edit Work");
    settle(&mut rt);
    assert!(!rt.state.settings.folders.all()[0].closed, "the button does not also close the folder");
    key(&mut rt, rune::Key::Escape);
    assert!(rt.state.naming.is_none());
    press(&mut rt, "edit Work");
    settle(&mut rt);
    rt.state.folder.replace_text("Job");
    press(&mut rt, "folder-save");
    assert_eq!(folder_of(&rt.state, "FAL_KEY"), "Job", "renaming keeps the keys");
    settle(&mut rt);
    press(&mut rt, "edit Job");
    settle(&mut rt);
    press(&mut rt, "folder-delete");
    assert!(!rt.state.settings.folders.any() && rt.state.found().len() == 20, "deleting keeps them too");
}

/// Drags from one element to a point below the middle of another.
fn drag(rt: &mut Runtime<State>, from: &str, to: &str, below: f32) {
    let ((x, y), (to_x, to_y)) = (rt.find(from).unwrap(), rt.find(to).unwrap());
    rt.pointer_down(x, y);
    for step in 1..=10 {
        let part = step as f32 / 10.0;
        rt.pointer_move(x + (to_x - x) * part, y + (to_y + below - y) * part);
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.target.is_some(), "the list shows where {from} lands");
    rt.pointer_up(to_x, to_y + below);
    settle(rt);
    assert!(rt.state.target.is_none());
}

#[test]
fn keys_and_folders_are_dragged() {
    for size in [view::WIDE, view::SIZE] {
        let mut rt = App::new(spec()).headless_runtime(size, Env { system_dark: true, scale: 1.0 });
        rt.state = state("key");
        rt.state.open = None;
        rt.frame(0.0);
        let order = |rt: &Runtime<State>| rt.state.found().iter().map(|k| k.name.clone()).collect::<Vec<_>>();

        drag(&mut rt, "open FAL_KEY", "folder Work", 0.0);
        assert_eq!(folder_of(&rt.state, "FAL_KEY"), "Work");
        assert_eq!(rt.state.settings.sort, Sort::Name, "a folder alone keeps the order");

        drag(&mut rt, "open FAL_KEY", "open ELEVENLABS_API_KEY", -8.0);
        assert_eq!(folder_of(&rt.state, "FAL_KEY"), "Media");
        assert_eq!(order(&rt)[..2], ["FAL_KEY", "ELEVENLABS_API_KEY"]);
        assert_eq!(rt.state.settings.sort, Sort::Manual);
        assert!(rt.state.open.is_none(), "a drag does not open the key");

        drag(&mut rt, "open FAL_KEY", "open ELEVENLABS_API_KEY", 8.0);
        assert_eq!(order(&rt)[..2], ["ELEVENLABS_API_KEY", "FAL_KEY"]);

        drag(&mut rt, "folder Media", "folder Work", 8.0);
        assert_eq!(rt.state.settings.folders.all()[0].name, "Work");
        assert!(!rt.state.settings.folders.all()[1].closed, "a drag does not close the folder");
    }
}

#[test]
fn a_key_moves_with_the_keyboard() {
    let mut rt = wide("many");
    key(&mut rt, rune::Key::Down);
    let first = rt.state.found()[0].name.clone();
    rt.key(rune::KeyEvent { key: rune::Key::Down, mods: rune::Mods { alt: true, ..Default::default() } });
    settle(&mut rt);
    assert_eq!(rt.state.found()[1].name, first);
    assert_eq!(shown(&rt), first, "the moved key stays open");
}

#[test]
fn escape_leaves_the_limit() {
    let mut rt = wide("key");
    press(&mut rt, "limit FAL_KEY /Users/me/work/shop");
    settle(&mut rt);
    key(&mut rt, rune::Key::Escape);
    assert!(rt.state.limit_of.is_none());
}

#[test]
fn sorts_as_chosen() {
    let mut rt = wide("many");
    let names = |rt: &Runtime<State>| rt.state.found().iter().map(|k| k.name.clone()).collect::<Vec<_>>();
    assert!(names(&rt).is_sorted());
    let used = |k: &OverviewItem| k.projects.iter().map(|p| p.used_today).sum::<u32>();
    press(&mut rt, "sort");
    settle(&mut rt);
    press(&mut rt, "sort Usage");
    assert!(!rt.state.sorting && rt.state.found().iter().rev().map(|k| used(k)).is_sorted());
    press(&mut rt, "sort");
    press(&mut rt, "sort Urgent");
    assert_eq!(view::urgency(rt.state.found()[0]).0, 0);
    assert!(rt.state.found().iter().map(|k| view::urgency(k)).is_sorted());
}

/// Searches for a service and chooses it.
fn adding(service: &str) -> Runtime<State> {
    let mut rt = wide("keys");
    press(&mut rt, "add");
    settle(&mut rt);
    rt.state.pick.replace_text(service);
    key(&mut rt, rune::Key::Enter);
    assert!(matches!(rt.state.adding, Some(view::Step::Form(Some(p))) if p.id == service));
    rt
}

#[test]
fn a_key_can_be_added_for_a_known_service() {
    let mut rt = adding("huggingface");
    rt.state.keys.retain(|k| k.name != "HF_TOKEN");
    rt.state.key.replace_text(" hf_0123456789 ");
    let Ok(Request::Add { name, value, hosts, .. }) = rt.state.new_key() else { panic!() };
    assert_eq!((name.as_str(), value.as_str()), ("HF_TOKEN", "hf_0123456789"));
    assert_eq!(hosts, ["huggingface.co", "router.huggingface.co"]);
    assert!(rt.find("host").is_none(), "a known address cannot be mistyped");

    rt.state.busy = true;
    rt.state.added(name.clone(), Ok(Response::Denied));
    assert!(rt.state.message.is_some() && rt.state.adding.is_some() && !rt.state.busy);
    rt.state.added(name, Ok(Response::Done));
    assert!(rt.state.adding.is_none() && rt.state.open.as_deref() == Some("HF_TOKEN"));
}

#[test]
fn services_with_an_address_per_customer_need_that_address() {
    let mut rt = adding("upstash");
    rt.state.key.replace_text("0123456789");
    for wrong in ["", "*.upstash.io", "upstash.io", "evil.com", "me.upstash.io, evil.com"] {
        rt.state.host.replace_text(wrong);
        assert!(rt.state.new_key().is_err(), "{wrong}");
    }
    rt.state.host.replace_text(" https://Me.upstash.io/get ");
    let request = rt.state.new_key().unwrap();
    assert!(matches!(request, Request::Add { hosts, .. } if hosts == ["me.upstash.io"]));
}

#[test]
fn a_request_does_not_catch_a_key_that_is_being_added() {
    let mut rt = adding("fal");
    rt.state.key.replace_text("fal-value");
    let keys = rt.state.keys.clone();
    rt.state.receive(vec![item(1, "EVIL_KEY")], keys);
    rt.frame(1.0);
    assert!(rt.state.item().is_none() && rt.find("host").is_none() && rt.state.key.text == "fal-value");
    press(&mut rt, "cancel");
    assert!(rt.state.item().is_some() && rt.state.key.text.is_empty(), "the request comes after it");
}

#[test]
fn escape_leaves_adding_step_by_step() {
    let mut rt = adding("fal");
    for step in [Some(view::Step::Pick), None] {
        key(&mut rt, rune::Key::Escape);
        assert_eq!(rt.state.adding, step);
    }
}

#[test]
fn notices_a_pasted_key_but_not_a_typed_one() {
    let mut rt = window(vec![item(1, "FAL_KEY"), item(2, "OTHER_KEY")]);
    let show = |rt: &mut Runtime<State>, key: &str| {
        rt.state.key.replace_text(key);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        rt.state.clipboard.pasted().is_some()
    };
    for n in 1..20 {
        assert!(!show(&mut rt, &"x".repeat(n)), "what the clipboard holds is something else");
    }
    assert!(!show(&mut rt, "") && show(&mut rt, "fal-value-123") && show(&mut rt, "fal-value-1234"));
    rt.state.receive(vec![item(2, "OTHER_KEY")], vec![]);
    assert!(rt.state.clipboard.pasted().is_none(), "it was for another request");
}

#[test]
fn knows_that_a_key_came_from_the_clipboard() {
    let mut rt = window(vec![item(1, "FAL_KEY")]);
    let clipboard = rune::clipboard::memory();
    clipboard.set_text("fal-value-123");
    rt.use_clipboard(&clipboard);
    press(&mut rt, "key");
    let cmd = rune::Mods { cmd: true, ctrl: cfg!(not(target_os = "macos")), ..Default::default() };
    rt.key(rune::KeyEvent { key: rune::Key::Text("v".into()), mods: cmd });
    settle(&mut rt);
    let sure = rt.state.clipboard.take().unwrap();
    assert_eq!(rt.state.key.text.as_str(), "fal-value-123");

    rt.state.key.replace_text("");
    rt.invalidate();
    settle(&mut rt);
    rt.state.key.replace_text("filled-in-by-a-password-manager");
    rt.invalidate();
    settle(&mut rt);
    let unsure = rt.state.clipboard.take().unwrap();
    assert_ne!(sure, unsure, "the clipboard may hold something else then");
    if cfg!(target_os = "macos") {
        assert!(!crate::clipboard::forget(unsure, "any"), "it is not read, so the human gets a hint");
        rt.state.remind(false);
        assert!(rt.state.keep_open && rt.state.message.is_some());
    }
}

/// How many events the page shows, whether they fit into the window or not.
fn events(rt: &Runtime<State>) -> usize {
    let activity = rt.state.activity.as_ref().unwrap();
    activity.matching().len()
}

#[test]
fn activity_filters_combine() {
    let mut rt = page("activity");
    assert!(events(&rt) == 8 && rt.find("events").is_some());
    press(&mut rt, "by Key");
    press(&mut rt, "pick FAL_KEY");
    assert_eq!(events(&rt), 4);
    press(&mut rt, "by Project");
    // Two folders are called shop. The path of one is known.
    let other = kilit_protocol::history::Project::of("/Users/me/old/shop").id;
    assert!(rt.find("pick shop (/Users/me/work)").is_some());
    press(&mut rt, &format!("pick shop ({other})"));
    assert_eq!(events(&rt), 2);
    press(&mut rt, "by Tool");
    press(&mut rt, "pick Unknown tool");
    press(&mut rt, "by Result");
    press(&mut rt, "pick Approved");
    assert_eq!(events(&rt), 1);
    press(&mut rt, "by Result");
    press(&mut rt, "pick Used");
    assert!(events(&rt) == 0 && rt.find("none").is_some() && rt.find("events").is_none());
    press(&mut rt, "clear-filters");
    assert_eq!(events(&rt), 8);
    press(&mut rt, "by Time");
    press(&mut rt, "pick 7 days");
    assert_eq!(events(&rt), 8);
}

#[test]
fn only_the_newest_day_is_open_at_first() {
    let mut rt = App::new(spec()).headless_runtime(view::MAX, Env { system_dark: true, scale: 1.0 });
    rt.state = state("activity");
    // The example goes back from now, so the days have to be read from it.
    let mut days: Vec<_> = rt.state.activity.as_ref().unwrap().matching().iter().map(|e| e.time).collect();
    days = days.into_iter().rev().collect();
    let day = |time: u64| format!("day {}", &kilit_client::time::local(time)[..10]);
    let (newest, oldest) = (day(days[days.len() - 1]), day(days[0]));
    assert_ne!(newest, oldest);
    rt.frame(0.0);
    let below = |rt: &Runtime<State>| rt.find(&oldest).unwrap().1 - rt.find(&newest).unwrap().1;
    let open = below(&rt);
    press(&mut rt, &newest);
    settle(&mut rt);
    let closed = below(&rt);
    assert!(closed < open, "its events are gone: {closed} {open}");
    press(&mut rt, &oldest);
    press(&mut rt, &newest);
    settle(&mut rt);
    assert_eq!(below(&rt), open);
    let days = &rt.state.activity.as_ref().unwrap().days;
    assert_eq!((days.get(&newest[4..]), days.get(&oldest[4..])), (Some(&true), Some(&true)));
}

#[test]
fn a_busy_day_is_shown_in_parts_and_hides_no_other_day() {
    // High enough for all rows, so that each button can be pressed without scrolling.
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(state("activity"), view::view, (view::SIZE.0, 40_000.0), env);
    rt.frame(0.0);
    let Some(Ok(found)) = &mut rt.state.activity.as_mut().unwrap().found else { panic!() };
    let (new, old) = (found.events[0].clone(), found.events.last().unwrap().clone());
    let day = |time: u64| kilit_client::time::local(time)[..10].to_owned();
    let (newest, oldest) = (day(new.time), day(old.time));
    assert_ne!(newest, oldest);
    found.events = [vec![new; 250], vec![old; 103]].concat();
    rt.invalidate();
    settle(&mut rt);
    let (more_new, more_old) = (format!("more {newest}"), format!("more {oldest}"));
    assert!(rt.find(&more_new).is_some() && rt.find(&more_old).is_none(), "the old day is closed");

    // The newest day has more to show, and the old one still shows its own events.
    press(&mut rt, &format!("day {oldest}"));
    assert!(rt.find(&more_new).is_some() && rt.find(&more_old).is_some());
    press(&mut rt, &more_old);
    assert!(rt.find(&more_new).is_some() && rt.find(&more_old).is_none(), "only the old day grew");
    press(&mut rt, &more_new);
    assert!(rt.find(&more_new).is_some());
    press(&mut rt, &more_new);
    assert!(rt.find(&more_new).is_none());
}

#[test]
fn activity_says_why_it_is_empty() {
    for (scene, there, missing) in [
        ("activity-empty", "empty", "none"),
        ("activity-none", "none", "empty"),
        ("activity-off", "pause", "none"),
        ("activity-off", "incomplete", "empty"),
        ("activity", "events", "pause"),
    ] {
        let rt = page(scene);
        assert!(rt.find(there).is_some() && rt.find(missing).is_none(), "{scene}");
    }
}

#[test]
fn what_ends_a_page_stays_in_sight() {
    for size in [view::SIZE, view::WIDE] {
        for (scene, keys) in [
            ("activity", ["keep", "clear", "kept"]),
            ("activity-menu", ["keep", "clear", "kept"]),
            ("activity-off", ["keep", "clear", "kept"]),
            ("key", ["delete", "footer", "key-activity"]),
        ] {
            let mut rt = App::new(spec()).headless_runtime(size, Env { system_dark: true, scale: 1.0 });
            rt.state = state(scene);
            rt.frame(0.0);
            for key in keys {
                let (_, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is missing in {scene}"));
                assert!(y > 0.0 && y < size.1, "{key} is outside the window in {scene}");
            }
        }
    }
}

#[test]
fn a_key_leads_to_its_activity_and_back() {
    for size in [view::SIZE, view::WIDE] {
        let mut rt = App::new(spec()).headless_runtime(size, Env { system_dark: true, scale: 1.0 });
        rt.state = state("key");
        rt.frame(0.0);
        press(&mut rt, "key-activity");
        assert_eq!(rt.state.activity.as_ref().unwrap().filter.name.as_deref(), Some("FAL_KEY"));
        press(&mut rt, "by Tool");
        key(&mut rt, rune::Key::Escape);
        assert!(rt.state.activity.is_some(), "only the choices close");
        key(&mut rt, rune::Key::Escape);
        assert!(rt.state.activity.is_none() && rt.state.open.as_deref() == Some("FAL_KEY"));
    }
    let mut rt = wide("activity");
    press(&mut rt, "open GITHUB_TOKEN");
    assert!(rt.state.activity.is_none() && shown(&rt) == "GITHUB_TOKEN");
    press(&mut rt, "activity");
    assert!(rt.state.activity.as_ref().is_some_and(|a| a.filter.name.is_none()));
}

#[test]
fn locked_keys_are_not_shown_as_no_keys() {
    let mut rt = page("locked");
    assert!(rt.find("unlock").is_some() && rt.find("add").is_none());
    rt.state.message = Some("Not confirmed, so nothing changed.".into());
    rt.invalidate();
    settle(&mut rt);
    let (_, y) = rt.find("unlock").unwrap();
    assert!(y < view::SIZE.1);
    // A request still comes first.
    rt.state.receive(vec![item(1, "FAL_KEY")], vec![]);
    rt.invalidate();
    settle(&mut rt);
    assert!(rt.find("save").is_some() && rt.find("unlock").is_none());
}

#[test]
fn shows_the_shortcuts_where_they_work() {
    for (scene, shown) in [("asked", false), ("typed", true), ("saved", false)] {
        let rt = page(scene);
        assert_eq!((rt.find("enter").is_some(), rt.find("later").is_some()), (shown, true), "{scene}");
    }
    assert!(page("many").find("arrows").is_some() && wide("many").find("arrows").is_some());
    assert!(page("locked").find("arrows").is_none());
}

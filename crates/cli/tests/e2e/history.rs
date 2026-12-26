//! What the history says about the use of keys, and what it must not say.

use super::*;
use kilit_protocol::history::{Event, Filter, Happened, History, Project, Reason};
use std::path::PathBuf;

/// Two projects and two agents, which the service tells apart by the programs that call it.
struct Office {
    w: World,
    dir: PathBuf,
}

impl Office {
    fn new() -> Self {
        let w = World::new();
        w.fake.looks.store(true, SeqCst);
        let dir = w.dir.path().canonicalize().unwrap().join("office");
        for folder in ["a/shop", "b/shop", "bin"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        // An agent is a program with its name that starts other programs, which this one can.
        for agent in ["amp", "codex", "mystery"] {
            std::fs::copy(env!("CARGO_BIN_EXE_kilit"), dir.join("bin").join(agent)).unwrap();
        }
        w.start_service(&dir);
        let entry = Entry::new(REAL.to_owned().into(), Rules::default()).belongs_to(vec!["*.fal.run".into()]);
        w.fake.put("FAL_KEY", &entry).unwrap();
        Self { w, dir }
    }

    fn project(&self, project: &str) -> Project {
        Project::of(self.dir.join(project).to_str().unwrap())
    }

    /// Has an agent run `kilit` with these arguments in a project.
    fn agent(&self, agent: &str, project: &str, args: &[&str]) -> Output {
        let script = format!(r#"cd "{}" && exec "$0" "$@""#, self.dir.join(project).display());
        let mut c = Command::new(self.dir.join("bin").join(agent));
        c.args(["run", "--", "sh", "-c", &script, env!("CARGO_BIN_EXE_kilit")]).args(args);
        c.current_dir(&self.dir).env("KILIT_DIR", &self.dir).output().unwrap()
    }

    fn curl(&self, agent: &str, project: &str, options: &str) -> String {
        let script = format!(r#"curl -sS {options} -H "Authorization: Key $FAL_KEY""#);
        text(&self.agent(agent, project, &["run", "--", "sh", "-c", &script]))
    }

    fn cli(&self, args: &[&str]) -> String {
        let mut c = self.w.command_in(&self.dir, args);
        text(&c.env("KILIT_DIR", &self.dir).output().unwrap())
    }

    fn call(&self, request: &Request) -> Response {
        let mut s = UnixStream::connect(self.dir.join("secretd.sock")).unwrap();
        writeln!(s, "{}", serde_json::to_string(request).unwrap()).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn find(&self, filter: Filter) -> History {
        let Response::History(found) = self.call(&Request::History { filter, limit: 1000 }) else { panic!() };
        found
    }

    fn all(&self) -> Vec<Event> {
        let mut events = self.find(Filter::default()).events;
        events.reverse();
        events
    }

    fn count(&self, project: &str, what: Happened) -> u32 {
        let filter = Filter { project: Some(self.project(project).id), what: Some(what), ..Default::default() };
        self.find(filter).counts.get(&what).copied().unwrap_or(0)
    }
}

/// What an agent that nobody knows is taken for: nothing, unless a known one runs these tests.
fn outside() -> Option<String> {
    kilit_protocol::history::tool(&kilit_platform::describe(std::process::id())).map(str::to_owned)
}

const REQUEST: [&str; 4] = ["request", "FAL_KEY", "--host", "*.fal.run"];

#[test]
fn says_which_project_used_a_key_and_which_only_asked() {
    let mut o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    let url = "https://queue.fal.run/x?token=hidden-in-the-address";
    assert!(o.curl("amp", "a/shop", url).contains("ok"));
    assert!(o.curl("amp", "a/shop", &format!("-X POST -d hidden-in-the-body {url}")).contains("ok"));
    o.w.fake.refuse.store(true, SeqCst);
    assert!(!o.agent("codex", "b/shop", &REQUEST).status.success());

    use Happened::*;
    let check = |o: &Office| {
        assert_eq!([Used, Approved, Declined, Blocked].map(|w| o.count("a/shop", w)), [2, 1, 0, 0]);
        assert_eq!([Used, Approved, Declined, Requested].map(|w| o.count("b/shop", w)), [0, 0, 1, 1]);
    };
    check(&o);
    let counts = o.w.fake.get("FAL_KEY").unwrap().unwrap().usage.counts;
    assert_eq!(counts.into_iter().collect::<Vec<_>>(), [(o.dir.join("a/shop").to_str().unwrap().to_owned(), 1)]);
    let events = o.all();
    assert!(
        events
            .iter()
            .all(|e| e.tool.as_deref() == Some(if e.project == o.project("a/shop") { "Amp" } else { "Codex" }))
    );
    assert!(events.iter().filter(|e| e.what == Used).all(|e| e.hosts == ["queue.fal.run"]));

    // After a restart it is still there, and another tool in the same project gets its own name.
    o.w._runtime = tokio::runtime::Runtime::new().unwrap();
    o.w.fake.refuse.store(false, SeqCst);
    o.w.start_service(&o.dir);
    check(&o);
    assert!(o.curl("codex", "a/shop", url).contains("ok") && o.curl("mystery", "a/shop", url).contains("ok"));
    let tools: Vec<_> = o.all().into_iter().filter(|e| e.what == Used).map(|e| e.tool).collect();
    assert_eq!(tools, [Some("Amp".into()), Some("Amp".into()), Some("Codex".into()), outside()]);

    let file = std::fs::read_to_string(o.dir.join("history")).unwrap();
    let shown = o.cli(&["history"]) + &file;
    for private in [REAL, "placeholder_", "hidden-in", "token", "office", "mystery", "/x"] {
        assert!(!shown.contains(private), "{private}: {shown}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(o.dir.join("history")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn counts_a_request_once_and_only_when_it_is_sent() {
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    let used = || o.count("a/shop", Happened::Used);
    o.agent("amp", "a/shop", &["run", "--", "true"]);
    assert_eq!(used(), 0, "a session alone");
    std::fs::write(o.dir.join("a/shop/.env.local"), "FAL_KEY=secret://FAL_KEY\nOTHER=secret://FAL_KEY\n").unwrap();
    o.curl("amp", "a/shop", r#"-H "X-Api-Key: $OTHER" https://fal.run/x"#);
    // fal takes its key in one header only, so the second one stops the request.
    assert_eq!((used(), o.count("a/shop", Happened::Blocked)), (0, 1));
    o.curl("amp", "a/shop", r#"-H "Authorization: Key $OTHER" https://fal.run/x"#);
    assert_eq!(used(), 1, "twice in one request");
    o.curl("amp", "a/shop", "-X OPTIONS https://fal.run/x");
    o.curl("amp", "a/shop", "https://fal.run.example/x");
    assert_eq!(used(), 1, "sent without the key");
    let socket = "-H 'Connection: Upgrade' -H 'Upgrade: websocket' --max-time 2 https://fal.run/ws";
    o.curl("amp", "a/shop", socket);
    assert_eq!(used(), 2, "a WebSocket, whatever is said in it");
}

#[test]
fn says_why_a_use_was_blocked() {
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    let project = o.dir.join("a/shop").to_str().unwrap().to_owned();
    o.w.edit(|e| e.grants.get_mut(&project).unwrap().daily_limit = 1);
    let script = r#"for i in 1 2 3 4; do curl -sS -X POST https://fal.run/x -H "Authorization: Key $FAL_KEY"; done"#;
    o.agent("amp", "a/shop", &["run", "--", "sh", "-c", script]);
    assert_eq!(o.count("a/shop", Happened::Used), 1);
    o.w.edit(|e| e.grants.get_mut(&project).unwrap().expires = Some(now()));
    assert!(!o.agent("amp", "a/shop", &["run", "--", "true"]).status.success());
    let blocked: Vec<_> = o.all().into_iter().filter(|e| e.what == Happened::Blocked).map(|e| e.reason).collect();
    assert_eq!(blocked, [Some(Reason::Limit), Some(Reason::Expired)], "only the first of the same kind in a run");

    // In a run that goes on while the access ends.
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    let project = o.dir.join("a/shop").to_str().unwrap().to_owned();
    o.w.edit(|e| e.grants.get_mut(&project).unwrap().expires = Some(now() + 2));
    let script = r#"sleep 3; for i in 1 2; do curl -sS https://fal.run/x -H "Authorization: Key $FAL_KEY"; done"#;
    o.agent("amp", "a/shop", &["run", "--", "sh", "-c", script]);
    let last = o.all().pop().unwrap();
    assert_eq!(
        (last.what, last.reason, last.hosts),
        (Happened::Blocked, Some(Reason::Expired), vec!["fal.run".into()])
    );
    assert_eq!(o.count("a/shop", Happened::Blocked), 1);

    assert!(o.cli(&["revoke", "FAL_KEY"]).contains("no access"));
}

#[test]
fn taking_access_away_is_an_event_and_stops_new_requests() {
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    assert!(o.agent("amp", "b/shop", &REQUEST).status.success());
    assert!(o.agent("mystery", "a/shop", &["revoke", "FAL_KEY"]).status.success());
    assert!(o.curl("amp", "a/shop", "https://fal.run/x").contains("no access"));
    let last: Vec<_> = o.all().into_iter().rev().take(2).map(|e| (e.what, e.reason)).collect();
    assert_eq!(last, [(Happened::Blocked, Some(Reason::NoAccess)), (Happened::Revoked, None)]);
    assert!(o.w.received.lock().unwrap().is_empty());
    assert!(o.cli(&["remove", "FAL_KEY"]).contains("deleted"));
    let last = o.all().pop().unwrap();
    assert_eq!((last.what, last.reason, last.project), (Happened::Revoked, Some(Reason::Deleted), o.project("b/shop")));
}

#[test]
fn only_the_human_stops_or_clears_it_and_the_keys_stay() {
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    o.curl("amp", "a/shop", "-X POST https://fal.run/x");
    let kept = || o.find(Filter::default()).kept;
    let before = kept();
    o.w.fake.refuse.store(true, SeqCst);
    assert!(o.cli(&["history", "off"]).contains("not approve") && o.cli(&["history", "clear"]).contains("not approve"));
    assert!(kept() == before && o.find(Filter::default()).on);
    o.w.fake.refuse.store(false, SeqCst);
    let off = o.cli(&["history", "off"]);
    assert!(off.contains("Nothing new") && off.contains("still deleted after 30 days"), "{off}");
    assert!(o.curl("amp", "a/shop", "https://fal.run/x").contains("ok"), "keys work as before");
    assert_eq!(kept(), before);
    assert!(o.cli(&["history"]).contains("It is off since"));
    assert!(o.cli(&["history", "clear"]).contains("was deleted") && kept() == 0);
    let entry = o.w.fake.get("FAL_KEY").unwrap().unwrap();
    assert!(entry.grants.len() == 1 && entry.usage.counts.values().sum::<u32>() == 1);
    let prompts = o.w.fake.prompts.load(SeqCst);
    assert!(o.cli(&["history", "on"]).contains("goes on") && o.w.fake.prompts.load(SeqCst) == prompts);
    o.curl("amp", "a/shop", "https://fal.run/x");
    assert_eq!(kept(), 1);
}

#[test]
fn keys_work_when_the_history_cannot_be_written() {
    let o = Office::new();
    assert!(o.agent("amp", "a/shop", &REQUEST).status.success());
    std::fs::remove_file(o.dir.join("history")).unwrap();
    std::fs::create_dir_all(o.dir.join("history/in-the-way")).unwrap();
    assert!(o.curl("amp", "a/shop", "https://fal.run/x").contains("ok"));
    assert!(o.cli(&["history"]).contains("Some events may be missing"));
}

#[test]
fn runs_at_the_same_time_do_not_mix() {
    let o = Office::new();
    for project in ["a/shop", "b/shop"] {
        assert!(o.agent("amp", project, &REQUEST).status.success());
    }
    std::thread::scope(|s| {
        for (agent, project) in [("amp", "a/shop"), ("codex", "b/shop"), ("codex", "a/shop")] {
            let o = &o;
            s.spawn(move || (0..5).for_each(|_| drop(o.curl(agent, project, "https://fal.run/x"))));
        }
    });
    let count = |tool: &str, project: &str| {
        let project = Some(o.project(project).id);
        let filter = Filter { tool: Some(tool.into()), project, what: Some(Happened::Used), ..Default::default() };
        o.find(filter).events.len()
    };
    let seen =
        [("Amp", "a/shop"), ("Amp", "b/shop"), ("Codex", "a/shop"), ("Codex", "b/shop")].map(|(t, p)| count(t, p));
    assert_eq!(seen, [5, 0, 5, 5]);
}

#[test]
fn the_command_filters_and_explains() {
    let o = Office::new();
    assert!(o.cli(&["history"]).contains("Nothing has happened yet"));
    for project in ["a/shop", "b/shop"] {
        assert!(o.agent("amp", project, &REQUEST).status.success());
    }
    o.curl("codex", "a/shop", "https://fal.run/x");
    o.curl("mystery", "b/shop", "https://fal.run/x");
    let shown = o.cli(&["history"]);
    let id = o.project("a/shop").id;
    assert!(shown.contains(&format!("shop ({id})")) && shown.contains("Used 2 times"), "{shown}");
    let a = o.dir.join("a/shop");
    let one =
        o.cli(&["history", "--tool", "codex", "--project", a.to_str().unwrap(), "--day", "today", "--key", "FAL_KEY"]);
    assert!(one.contains("Used once.") && one.lines().filter(|l| l.contains("FAL_KEY")).count() == 1, "{one}");
    if outside().is_none() {
        let unknown = o.cli(&["history", "--tool", "unknown", "--only", "used"]);
        assert!(unknown.contains("Unknown") && unknown.contains("Used once."), "{unknown}");
    }
    assert!(o.cli(&["history", "--day", "yesterday"]).contains("Nothing matches"));
    assert!(o.cli(&["history", "--last", "1"]).contains("The latest 1 of 6"));
    for bad in [&["history", "--tool", "nobody"][..], &["history", "--day"], &["history", "what"]] {
        assert!(!o.w.command_in(&o.dir, bad).output().unwrap().status.success());
    }
}

#[test]
fn a_folder_inside_a_project_means_the_project() {
    let o = Office::new();
    let shop = o.dir.join("a/shop");
    std::fs::create_dir_all(shop.join(".git")).unwrap();
    std::fs::create_dir_all(shop.join("src/deep")).unwrap();
    assert!(o.agent("amp", "a/shop/src", &REQUEST).status.success());
    assert!(o.agent("amp", "b/shop", &REQUEST).status.success());
    let requested = |folder: &str, project: &str| {
        let args = ["history", "--project", project, "--only", "requested"];
        let mut c = o.w.command_in(&o.dir.join(folder), &args);
        text(&c.env("KILIT_DIR", &o.dir).output().unwrap()).matches("requested  FAL_KEY").count()
    };
    for (folder, project) in
        [("a/shop", "."), ("a/shop/src", "."), ("a/shop/src", ".."), ("a/shop/src/deep", "."), ("bin", "../a/shop/src")]
    {
        assert_eq!(requested(folder, project), 1, "{project} from {folder}");
    }
    assert_eq!((requested("bin", "."), requested("bin", "shop")), (0, 2), "another folder, and a name");
}

/// Keeps keys in real files, like the services with their own account. The seal says it is locked.
struct Locked(Arc<AtomicBool>);

impl kilit_core::Seal for Locked {
    fn seal(&self, _: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.to_vec())
    }
    fn open(&self, _: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        if self.locked() { Err("read while locked".into()) } else { Ok(data.to_vec()) }
    }
    fn locked(&self) -> bool {
        self.0.load(SeqCst)
    }
    fn unlock(&self) -> Result<bool, String> {
        panic!("nothing here needs the keys")
    }
}

#[test]
fn it_lies_beside_locked_keys_and_needs_no_unlocking() {
    use kilit_core::{FileVault, Vault};
    use std::os::unix::fs::PermissionsExt;

    let w = World::new();
    let dir = w.dir.path().join("files");
    std::fs::create_dir(&dir).unwrap();
    let (keys, locked) = (dir.join("keys"), Arc::new(AtomicBool::new(false)));
    let vault = Arc::new(FileVault::with(keys.clone(), Box::new(Locked(locked.clone()))).unwrap());
    vault.put("FAL_KEY", &Entry::new(REAL.to_owned().into(), Rules::default())).unwrap();
    let file = keys.join("history");
    w.start_with(&dir, vault.clone(), file.clone());
    let o = Office { w, dir };
    // Something to see.
    let hosts = vec!["fal.run".into()];
    let ask = Request::Access { name: "FAL_KEY".into(), project: "/a".into(), hosts };
    std::thread::scope(|s| {
        s.spawn(|| o.call(&ask));
        let id = loop {
            let Response::Pending { items, .. } = o.call(&Request::Pending { seen: None }) else { panic!() };
            match items.first() {
                Some(item) => break item.id,
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        assert_eq!(o.call(&Request::Deny { id }), Response::Done);
    });
    locked.store(true, SeqCst);
    assert!(o.all().iter().any(|e| e.what == Happened::Declined));
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode, vault.names().unwrap()), (0o600, vec!["FAL_KEY".to_owned()]));
    for request in
        [Request::KeepHistory { on: false }, Request::KeepHistory { on: true }, Request::ClearHistory, Request::Clear]
    {
        assert_eq!(o.call(&request), Response::Done, "{request:?}");
    }
    assert_eq!(std::fs::read_dir(&keys).unwrap().count(), 0, "neither keys nor history stay");
}

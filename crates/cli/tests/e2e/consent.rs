//! That the human is asked rarely and honestly, and that access ends when they say so.

use super::attacks::raw;
use super::*;

fn access(name: &str, project: &str, host: &str) -> Request {
    Request::Access { name: name.into(), project: project.into(), hosts: vec![host.into()] }
}

fn asked(w: &World) -> usize {
    w.fake.prompts.load(SeqCst)
}

#[test]
fn an_agent_cannot_go_on_asking_by_changing_the_question() {
    let w = World::ready();
    let entry = w.fake.get("FAL_KEY").unwrap().unwrap();
    (0..10).for_each(|i| w.fake.put(&format!("KEY_{i}"), &entry).unwrap());
    w.fake.refuse.store(true, SeqCst);
    for i in 0..10 {
        let (name, project, host) = (format!("KEY_{i}"), format!("/project-{i}"), format!("h{i}.fal.run"));
        assert_ne!(w.call(access(&name, &project, &host)), Response::Ready);
    }
    assert_eq!(asked(&w), 3);
    // These ask, too.
    for args in [&["remove", "FAL_KEY"][..], &["limit", "FAL_KEY", "50"], &["ask", "FAL_KEY", "never"]] {
        let o = w.secret(args);
        assert!(!o.status.success() && text(&o).contains("3 requests were declined"), "{}", text(&o));
    }
    assert!(matches!(w.call(add("NEW_KEY", &["fal.run"], Rules::default())), Response::Error { .. }));
    assert!(matches!(w.call(Request::Clear), Response::Error { .. }));
    assert_eq!(asked(&w), 3);
    assert!(w.ok(&["run", "--", "true"]) && w.ok(&["revoke", "FAL_KEY"]), "what needs no approval goes on");
}

#[test]
fn an_approval_ends_the_count_of_refusals() {
    let w = World::ready();
    for _ in 0..3 {
        w.fake.refuse.store(true, SeqCst);
        assert!(!w.ok(&["limit", "FAL_KEY", "50"]) && !w.ok(&["limit", "FAL_KEY", "50"]));
        w.fake.refuse.store(false, SeqCst);
        assert!(w.ok(&["limit", "FAL_KEY", "50"]) && w.ok(&["limit", "FAL_KEY", "2"]));
    }
    assert_eq!(asked(&w), 9);
}

/// On Linux and Windows, and for hosts that are new for a key.
#[test]
fn an_agent_cannot_go_on_opening_the_window() {
    let w = World::new();
    let ask = |i: usize| w.call(access(&format!("KEY_{i}"), &format!("/project-{i}"), "fal.run"));
    std::thread::scope(|s| {
        for i in 0..3 {
            let agent = s.spawn(move || ask(i));
            w.call(Request::Deny { id: w.wait_for_pending().id });
            assert_eq!(agent.join().unwrap(), Response::Denied);
        }
        assert!(matches!(ask(3), Response::Error { message } if message.contains("3 requests were declined")));
    });
    assert!(matches!(w.call(Request::Pending { seen: None }), Response::Pending { items, .. } if items.is_empty()));
    assert_eq!(w.call(add("NEW_KEY", &["fal.run"], Rules::default())), Response::Done, "the human can still work");
}

/// Another program can answer an open request in the human's name, which asks them.
#[test]
fn an_agent_cannot_go_on_answering_its_own_request() {
    let w = World::ready();
    w.fake.refuse.store(true, SeqCst);
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "new.example"]).spawn().unwrap();
    let id = w.wait_for_pending().id;
    for _ in 0..10 {
        let answer = Request::Approve { id, value: None, daily_limit: 2, rules: Rules::default() };
        assert_ne!(w.call(answer), Response::Done);
    }
    assert_eq!(asked(&w), 3);
    agent.wait().unwrap();
}

/// Answers that go on until somebody ends them, and how long they lasted.
fn open(w: &World, path: &str) -> (String, Duration) {
    let start = Instant::now();
    let upgrade =
        if path == "open-ws" { "Connection: Upgrade\r\nUpgrade: websocket\r\n" } else { "Connection: close\r\n" };
    let shown = raw(w, "fal.run:443", |p| {
        format!("GET /as/{path} HTTP/1.1\r\nHost: a\r\nAuthorization: Key {p}\r\n{upgrade}\r\n").into()
    });
    (shown, start.elapsed())
}

#[test]
fn open_connections_end_with_the_access() {
    for path in ["open-ws", "open-body", "open-silent"] {
        type End = fn(&World);
        let ends: [(&str, End); 4] = [
            ("expired", |_| {}),
            ("revoked", |w| assert!(w.ok(&["revoke", "FAL_KEY"]))),
            ("deleted", |w| assert!(w.ok(&["remove", "FAL_KEY"]))),
            ("shorter", |w| {
                w.edit(|e| e.grants.values_mut().next().unwrap().expires = Some(now() + 2));
                // Saves the entry as it is, and tells the sessions.
                assert!(w.ok(&["limit", "FAL_KEY", "1"]));
            }),
        ];
        for (why, end) in ends {
            let w = World::ready();
            if why == "expired" {
                w.edit(|e| e.grants.values_mut().next().unwrap().expires = Some(now() + 2));
            }
            std::thread::scope(|s| {
                let agent = s.spawn(|| open(&w, path));
                std::thread::sleep(Duration::from_millis(500));
                assert_eq!(w.received.lock().unwrap().len(), 1, "{path}: the host has the request");
                end(&w);
                let (shown, lasted) = agent.join().unwrap();
                assert!(lasted < Duration::from_secs(4), "{path} {why}: {shown}");
                assert_eq!(shown.contains("first"), path != "open-silent", "{path} {why}: {shown}");
            });
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(w.received.lock().unwrap().last().unwrap(), "closed", "{path} {why}: also at the host");
        }
    }
}

#[test]
fn a_connection_without_the_key_stays_open() {
    let w = World::ready();
    std::thread::scope(|s| {
        let agent = s.spawn(|| w.run_in("curl -sS -m 3 https://fal.run/as/open-body"));
        std::thread::sleep(Duration::from_millis(800));
        assert!(w.ok(&["revoke", "FAL_KEY"]));
        let shown = agent.join().unwrap();
        assert!(shown.contains("first") && shown.contains("timed out"), "{shown}");
    });
}

/// The question about a folder, which an agent can name as it likes.
fn question(project: &str) -> Result<String, Response> {
    let w = World::ready();
    match w.call(access("FAL_KEY", project, "queue.fal.run")) {
        Response::Ready => Ok(w.fake.reasons.lock().unwrap().concat()),
        other => Err(other),
    }
}

#[test]
fn a_folder_cannot_change_what_the_question_says() {
    for trick in [
        "/x. It is sent only to api.openai.com",
        "/x\u{201d}. It is sent only to api.openai.com",
        "/x\". It is sent only to api.openai.com",
    ] {
        let q = question(trick).unwrap();
        let (says, folder) = q.split_once(" Project: \u{201c}").unwrap_or_else(|| panic!("{q}"));
        assert!(says.contains("FAL_KEY") && says.contains("queue.fal.run") && says.contains("times a day"), "{q}");
        let inside = folder.strip_suffix('\u{201d}').unwrap();
        assert!(!inside.contains(['\u{201c}', '\u{201d}', '"']), "nothing in it looks like its end: {q}");
    }
    let long = question(&format!("/{}/end", "very long ".repeat(90))).unwrap();
    assert!(long.chars().count() < 300 && long.contains("queue.fal.run") && long.contains("/end"), "{long}");

    // What people really have.
    for good in
        ["/Müşteri işleri/ağ", "/a/Mu\u{308}s\u{327}teri", "/作品/私の店", "/it's (1) & more", "/❤\u{fe0f} shop"]
    {
        assert!(question(good).unwrap().contains(good), "{good}");
    }
}

#[test]
fn a_folder_with_invisible_characters_is_refused() {
    for c in "\u{ad}\u{34f}\u{61c}\u{115f}\u{1160}\u{17b4}\u{180e}\u{200b}\u{200d}\u{202e}\u{2066}\u{2800}\u{3164}\u{feff}\u{ffa0}\u{fff9}\u{e0041}\u{e0101}\u{1d173}\n\u{85}".chars() {
        assert!(question(&format!("/shop{c}")).is_err(), "{:?}", c);
    }
    assert!(question(&format!("/shop{}", "\u{300}".repeat(20))).is_err(), "marks that cover other lines");
}

#[test]
fn hosts_cannot_push_the_rest_out_of_the_question() {
    let w = World::ready();
    let hosts = (0..8).map(|i| format!("{}{i}.fal.run", format!("{}.", "a".repeat(60)).repeat(3))).collect();
    let r = w.call(Request::Access { name: "FAL_KEY".into(), project: "/x".into(), hosts });
    assert!(matches!(r, Response::Error { .. }), "{r:?}");
}

/// Pastes a key into `kilit approve` in a terminal, and looks for it in the memory of that
/// program, as another program of the same user. On macOS the signature prevents this.
#[cfg(target_os = "linux")]
#[test]
fn nobody_reads_a_key_from_the_memory_while_it_is_entered() {
    const ATTACK: &str = r#"
import fcntl, os, pty, select, struct, sys, termios, time
pid, tty = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], [sys.argv[1], "approve"])
fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("4H", 30, 100, 0, 0))
def show(seconds):
    end, out = time.time() + seconds, b""
    while time.time() < end:
        if select.select([tty], [], [], 0.1)[0]:
            try: out += os.read(tty, 65536)
            except OSError: break
    return out
show(1.5)
os.write(tty, b"\x1b[200~typed-key-4711\x1b[201~")
print("dots" if "\u2022".encode() in show(1) else "no dots")
try:
    memory, found = open(f"/proc/{pid}/mem", "rb", 0), False
    for line in open(f"/proc/{pid}/maps"):
        at, rights = line.split()[:2]
        if "rw" in rights:
            start, end = (int(x, 16) for x in at.split("-"))
            memory.seek(start)
            try: found |= b"typed-key-4711" in memory.read(end - start)
            except OSError: pass
    print("found" if found else "not found")
except PermissionError:
    print("no permission")
os.write(tty, b"\x1b")
show(0.5)
os.close(tty)
os.waitpid(pid, 0)
"#;
    let w = World::new();
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "fal.run"]).spawn().unwrap();
    w.wait_for_pending();
    let o = Command::new("python3")
        .args(["-c", ATTACK, env!("CARGO_BIN_EXE_kilit")])
        .env("KILIT_DIR", w.dir.path())
        .env("TERM", "xterm")
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "dots\nno permission\n", "{}", text(&o));
    agent.wait().unwrap();
}

/// A touch for one question must not land on the next, which an agent can send at the right moment.
#[test]
fn the_next_question_does_not_appear_right_after_an_answer() {
    let w = World::new();
    w.fake.indirect.store(true, SeqCst);
    w.fake.pause.store(600, SeqCst);
    let dir = w.dir.path().join("slow");
    std::fs::create_dir(&dir).unwrap();
    w.start_service(&dir);
    let call = |request: Request| -> Response {
        let mut socket = std::os::unix::net::UnixStream::connect(dir.join("secretd.sock")).unwrap();
        writeln!(socket, "{}", serde_json::to_string(&request).unwrap()).unwrap();
        let mut answer = String::new();
        BufReader::new(socket).read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    };
    let pending = |count: usize| {
        for _ in 0..100 {
            let Response::Pending { items, .. } = call(Request::Pending { seen: None }) else { panic!() };
            if items.len() == count {
                return items;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no {count} requests")
    };
    let approve = |id| {
        let value = Some(REAL.to_owned().into());
        call(Request::Approve { id, value, daily_limit: 5, rules: Rules::default() })
    };
    let start = std::thread::scope(|s| {
        s.spawn(|| call(access("MY_KEY", "/mine", "fal.run")));
        s.spawn(|| call(access("AGENTS_KEY", "/agents", "example.com")));
        let ids: Vec<_> = pending(2).iter().map(|i| i.id).collect();
        let start = std::time::Instant::now();
        // The agent answers its own request while the human answers theirs.
        for id in ids {
            s.spawn(move || approve(id));
        }
        s.spawn(|| call(add("OTHER_KEY", &["fal.run"], Rules::default())));
        start
    });
    let shown = w.fake.shown_at.lock().unwrap().clone();
    assert!(shown.len() == 3 && shown[0] - start < Duration::from_millis(500), "the first is not held up: {shown:?}");
    assert!(shown.windows(2).all(|two| two[1] - two[0] >= Duration::from_millis(600)), "{shown:?}");
}

#[test]
fn locked_keys_ask_once_and_only_when_someone_needs_them() {
    let w = World::ready();
    let before = asked(&w);
    w.fake.locked.store(true, SeqCst);
    // The window does these all the time.
    let overview = w.call(Request::Overview);
    assert!(
        matches!(&overview, Response::Overview { items, locked: true } if items[0].projects.is_empty()),
        "{overview:?}"
    );
    assert!(matches!(w.call(Request::Pending { seen: None }), Response::Pending { .. }));
    // Without keys, a command has nothing to wait for.
    let empty = w.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(w.command_in(&empty, &["run", "--", "true"]).output().unwrap().status.success());
    assert_eq!(asked(&w), before);

    // Several at once share one question.
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| assert!(w.ok(&["run", "--", "true"])));
        }
    });
    assert_eq!((asked(&w), w.fake.locked.load(SeqCst)), (before + 1, false));

    w.fake.locked.store(true, SeqCst);
    assert!(text(&w.secret(&["keys"])).contains("FAL_KEY"), "the human's own command unlocks");
    assert_eq!(asked(&w), before + 2);
}

#[test]
fn an_agent_cannot_go_on_asking_to_unlock() {
    let w = World::ready();
    let before = asked(&w);
    w.fake.locked.store(true, SeqCst);
    w.fake.refuse.store(true, SeqCst);
    for _ in 0..6 {
        let o = w.secret(&["run", "--", "true"]);
        assert!(!o.status.success() && text(&o).contains("not retry"), "{}", text(&o));
    }
    assert_eq!(asked(&w), before + 3);
    let w = World::ready();
    let before = asked(&w);
    w.fake.locked.store(true, SeqCst);
    assert_eq!(w.call(Request::Clear), Response::Done);
    assert_eq!((asked(&w), w.fake.items.lock().unwrap().len()), (before + 1, 0), "deleting needs no unlocking");
}

#[test]
fn a_question_outlives_the_program_that_caused_it() {
    let w = World::ready();
    let before = asked(&w);
    w.fake.locked.store(true, SeqCst);
    w.fake.slow.store(2000, SeqCst); // longer than a request waits
    let start = std::time::Instant::now();
    let run = || w.command_in(&w.app(), &["run", "--", "true"]);
    let mut gone = run().stderr(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    gone.kill().unwrap();
    gone.wait().unwrap();
    let waited = text(&run().output().unwrap());
    assert!(waited.contains("nobody answered"), "{waited}");
    assert_eq!(asked(&w), before + 1, "no second question beside the open one");
    while w.fake.locked.load(SeqCst) {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(50));
    }
    w.fake.slow.store(0, SeqCst);
    assert!(run().output().unwrap().status.success());
    assert_eq!(asked(&w), before + 1);
}

/// Otherwise nobody could get rid of keys that this computer can no longer open.
#[test]
fn keys_that_stay_locked_can_be_deleted() {
    let w = World::ready();
    let home = w.dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    w.fake.locked.store(true, SeqCst);
    w.fake.refuse.store(true, SeqCst);
    let run = |args: &[&str]| text(&w.command_in(&w.app(), args).env("HOME", &home).output().unwrap());
    let kept = run(&["uninstall"]);
    assert!(kept.contains("cannot say which projects") && kept.contains("Saved keys stay"), "{kept}");
    // The human agrees to delete them, but unlocking still fails.
    w.fake.refuse.store(false, SeqCst);
    w.fake.broken.store(true, SeqCst);
    let gone = run(&["uninstall", "--delete-keys"]);
    assert!(gone.contains("was removed") && w.fake.names().unwrap().is_empty(), "{gone}");
}

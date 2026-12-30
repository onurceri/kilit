//! Runs the real `kilit` binary and real tools against an in-process daemon,
//! with a fake keychain, a fake human and a fake fal server.
#![cfg(unix)]

use kilit_core::{Approver, Entry, Peer, Service, Upstream, Vault, serve};
use kilit_platform::Socket;
use kilit_protocol::brand::COMMAND;
use kilit_protocol::{Ask, DAY, HOUR, PendingItem, Request, Response, Rules, now};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::rustls;

#[path = "e2e/attacks.rs"]
mod attacks;
#[path = "e2e/consent.rs"]
mod consent;
#[path = "e2e/envfiles.rs"]
mod envfiles;
#[path = "e2e/history.rs"]
mod history;

const REAL: &str = "real-key-123";

#[derive(Clone, Default)]
struct Fake {
    items: Arc<Mutex<HashMap<String, Entry>>>,
    refuse: Arc<AtomicBool>,
    prompts: Arc<AtomicUsize>,
    /// Whether prompts explain themselves, as on macOS.
    indirect: Arc<AtomicBool>,
    /// What the human was asked.
    reasons: Arc<Mutex<Vec<String>>>,
    /// Reading a key takes this long, in milliseconds.
    slow: Arc<AtomicUsize>,
    /// Milliseconds between two prompts, for services that start after it is set.
    pause: Arc<AtomicUsize>,
    shown_at: Arc<Mutex<Vec<std::time::Instant>>>,
    /// Services that start after it is set look at which programs really call.
    looks: Arc<AtomicBool>,
    locked: Arc<AtomicBool>,
    /// The chip can no longer unlock.
    broken: Arc<AtomicBool>,
}

impl Vault for Fake {
    fn names(&self) -> Result<Vec<String>, String> {
        Ok(self.items.lock().unwrap().keys().cloned().collect())
    }
    fn get(&self, name: &str) -> Result<Option<Entry>, String> {
        if self.locked.load(SeqCst) {
            return Err("read while locked".into());
        }
        let entry = self.items.lock().unwrap().get(name).cloned();
        std::thread::sleep(Duration::from_millis(self.slow.load(SeqCst) as u64));
        Ok(entry)
    }
    fn put(&self, name: &str, entry: &Entry) -> Result<(), String> {
        self.items.lock().unwrap().insert(name.into(), entry.clone());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.items.lock().unwrap().remove(name);
        Ok(())
    }
    fn locked(&self) -> bool {
        self.locked.load(SeqCst)
    }
    fn unlock(&self) -> Result<bool, String> {
        if self.broken.load(SeqCst) {
            return Err("lost".into());
        }
        self.reasons.lock().unwrap().push("unlock".into());
        self.prompts.fetch_add(1, SeqCst);
        self.shown_at.lock().unwrap().push(std::time::Instant::now());
        std::thread::sleep(Duration::from_millis(self.slow.load(SeqCst) as u64));
        let agreed = !self.refuse.load(SeqCst);
        self.locked.fetch_and(!agreed, SeqCst);
        Ok(agreed)
    }
}

impl Approver for Fake {
    fn direct(&self) -> bool {
        !self.indirect.load(SeqCst)
    }
    fn authenticate(&self, _: &Peer, reason: &str) -> Result<bool, String> {
        self.reasons.lock().unwrap().push(reason.into());
        self.prompts.fetch_add(1, SeqCst);
        self.shown_at.lock().unwrap().push(std::time::Instant::now());
        Ok(!self.refuse.load(SeqCst))
    }
}

struct World {
    dir: tempfile::TempDir,
    fake: Fake,
    /// Raw request heads that reached the fake server.
    received: Arc<Mutex<Vec<String>>>,
    _runtime: tokio::runtime::Runtime,
}

impl World {
    fn new() -> Self {
        // Not the default temp dir: macOS limits socket paths to 104 bytes.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::create_dir(dir.path().join("app")).unwrap();
        let (fake, received) = (Fake::default(), Arc::new(Mutex::new(Vec::new())));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let world = Self { dir, fake, received, _runtime: runtime };
        world.start_service(world.dir.path());
        world
    }

    /// Starts a service with the same keys, whose clients use this directory.
    fn start_service(&self, dir: &Path) {
        self.start_with(dir, Arc::new(self.fake.clone()), dir.join("history"));
    }

    fn start_with(&self, dir: &Path, vault: Arc<dyn Vault>, history: std::path::PathBuf) {
        self._runtime.block_on(async {
            let upstream = fake_server(self.received.clone()).await;
            let service = Service {
                open_vault: Box::new(move |_| Ok(vault.clone())),
                history: Box::new(move |_| history.clone()),
                approver: Arc::new(self.fake.clone()),
                upstream,
                wait: Duration::from_millis(1500),
                pause: Duration::from_millis(self.fake.pause.load(SeqCst) as u64),
            };
            let describe =
                if self.fake.looks.load(SeqCst) { kilit_platform::describe } else { |_| "test agent".into() };
            let socket = Socket::bind(&dir.join("secretd.sock"), None, describe).await.unwrap();
            tokio::spawn(serve(socket, service));
        });
    }

    /// With FAL_KEY saved, granted and referenced.
    fn ready() -> Self {
        Self::ready_for("*.fal.run")
    }

    fn ready_for(host: &str) -> Self {
        let w = Self::new();
        let project = w.app().canonicalize().unwrap().to_str().unwrap().to_owned();
        let mut entry = Entry::new(REAL.to_owned().into(), Default::default());
        entry.grant(&project, &[host.into()], 2);
        w.fake.put("FAL_KEY", &entry).unwrap();
        std::fs::write(w.app().join(".env.local"), "FAL_KEY=secret://FAL_KEY\n").unwrap();
        w
    }

    fn app(&self) -> std::path::PathBuf {
        self.dir.path().join("app")
    }

    fn command_in(&self, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_kilit"));
        c.args(args).current_dir(dir).env("KILIT_DIR", self.dir.path());
        c
    }

    fn secret(&self, args: &[&str]) -> Output {
        self.command_in(&self.app(), args).output().unwrap()
    }

    fn call(&self, request: Request) -> Response {
        let mut s = UnixStream::connect(self.dir.path().join("secretd.sock")).unwrap();
        writeln!(s, "{}", serde_json::to_string(&request).unwrap()).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn wait_for_pending(&self) -> PendingItem {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if let Response::Pending { mut items, .. } = self.call(Request::Pending { seen: None })
                && let Some(item) = items.pop()
            {
                return item;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no request arrived");
    }
}

async fn fake_server(received: Arc<Mutex<Vec<String>>>) -> Upstream {
    let names = ["fal.run".to_owned(), "*.fal.run".to_owned(), "api.example.com".to_owned()];
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(made.cert.der().clone()).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let (acceptor, received) = (acceptor.clone(), received.clone());
            tokio::spawn(async move {
                let mut tls = acceptor.accept(tcp).await.unwrap();
                let (mut data, mut buf) = (Vec::new(), [0; 4096]);
                while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                    match tls.read(&mut buf).await {
                        Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                if data.windows(6).any(|w| w == b" /echo") {
                    let _ = tls.write_all(&echo(&data)).await;
                    let _ = tls.shutdown().await;
                }
                let raw = String::from_utf8_lossy(&data).into_owned();
                let head = raw.to_lowercase();
                let websocket = head.contains("upgrade: websocket");
                received.lock().unwrap().push(head);
                if let Some(answer) = attacks::hostile_answer(&raw) {
                    let _ = tls.write_all(&answer).await;
                } else if websocket {
                    let _ = tls.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n\x81\x05hello").await;
                } else {
                    let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}").await;
                }
                if raw.contains(" /as/open") {
                    while tls.read(&mut buf).await.is_ok_and(|n| n > 0) {}
                    received.lock().unwrap().push("closed".into());
                }
                let _ = tls.shutdown().await;
            });
        }
    });
    Upstream::fixed(address, roots)
}

/// Repeats the request, as many servers do in part, in a header and in small chunks.
fn echo(request: &[u8]) -> Vec<u8> {
    let line = String::from_utf8_lossy(request).replace("\r\n", " | ");
    let mut answer =
        format!("HTTP/1.1 200 {line}\r\nX-Echo: {line}\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes();
    for chunk in request.chunks(5) {
        answer.extend(format!("{:x}\r\n", chunk.len()).bytes().chain(chunk.iter().copied()).chain(*b"\r\n"));
    }
    answer.extend(b"0\r\n\r\n");
    answer
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// The tool must succeed and the server must see the real key.
fn check_tool(command: &[&str]) {
    let w = World::ready();
    let o = w.secret(&[&["run", "--"], command].concat());
    assert!(o.status.success(), "{}", text(&o));
    let got = w.received.lock().unwrap();
    assert_eq!(got.len(), 1);
    assert!(got[0].contains(&format!("authorization: key {REAL}\r\n")), "{}", got[0]);
    assert!(!got[0].contains("proxy-authorization"));
}

#[test]
fn node_fetch() {
    check_tool(&[
        "node",
        "-e",
        r#"fetch("https://fal.run/x",{method:"POST",body:"{}",headers:{Authorization:"Key "+process.env.FAL_KEY}}).then(r=>process.exit(r.ok?0:1))"#,
    ]);
}

#[test]
fn node_https() {
    check_tool(&[
        "node",
        "-e",
        r#"require("https").get("https://queue.fal.run/x",{headers:{Authorization:"Key "+process.env.FAL_KEY}},r=>process.exit(r.statusCode==200?0:1))"#,
    ]);
}

#[test]
fn curl() {
    check_tool(&["sh", "-c", r#"curl -sSf -H "Authorization: Key $FAL_KEY" https://fal.run/x"#]);
}

#[test]
fn python() {
    check_tool(&[
        "python3",
        "-c",
        r#"import os,urllib.request as u;u.urlopen(u.Request("https://fal.run/x",headers={"Authorization":"Key "+os.environ["FAL_KEY"]}))"#,
    ]);
}

/// As with `override: true` in dotenv, which replaces the placeholder.
#[test]
fn a_reference_from_the_env_file_works_too() {
    check_tool(&["curl", "-sSf", "-H", "Authorization: Key secret://FAL_KEY", "https://fal.run/x"]);

    let w = World::ready(); // the limit is 2
    let post =
        ["run", "--", "curl", "-sS", "-X", "POST", "-H", "Authorization: Key secret://FAL_KEY", "https://fal.run/x"];
    assert!(text(&w.secret(&post)).contains("ok") && text(&w.secret(&post)).contains("ok"));
    assert!(text(&w.secret(&post)).contains("daily limit"), "it counts like a placeholder");
}

#[test]
fn other_headers_for_authentication_work_too() {
    for header in ["x-api-key", "xi-api-key", "x-goog-api-key", "apikey"] {
        for value in ["$FAL_KEY", "secret://FAL_KEY"] {
            let w = World::ready_for("api.example.com");
            let script = format!(r#"curl -sSf -H "{header}: {value}" https://api.example.com/x"#);
            let o = w.secret(&["run", "--", "sh", "-c", &script]);
            assert!(o.status.success(), "{}", text(&o));
            let got = w.received.lock().unwrap();
            assert!(got[0].contains(&format!("{header}: {REAL}\r\n")), "{}", got[0]);
        }
    }
}

#[test]
fn a_host_that_repeats_the_request_does_not_show_the_key() {
    for value in ["$FAL_KEY", "secret://FAL_KEY"] {
        let w = World::ready();
        let script = format!(r#"curl -sSi --compressed -H "Authorization: Key {value}" https://fal.run/echo"#);
        let o = w.secret(&["run", "--", "sh", "-c", &script]);
        let hidden = format!("Key {}", "*".repeat(REAL.len()));
        assert!(o.status.success() && !text(&o).contains(REAL), "{}", text(&o));
        assert_eq!(text(&o).matches(&hidden).count(), 2, "in the header and in the body: {}", text(&o));
        let got = w.received.lock().unwrap();
        assert!(got[0].contains(REAL) && got[0].contains("accept-encoding: identity\r\n"), "{}", got[0]);
    }
}

#[test]
fn a_key_does_not_go_into_headers_that_servers_repeat() {
    let w = World::ready();
    let call =
        |args: &str| text(&w.secret(&["run", "--", "sh", "-c", &format!("curl -sSi {args} https://fal.run/echo")]));
    for value in ["$FAL_KEY", "secret://FAL_KEY"] {
        for header in ["X-Request-Id", "Origin", "User-Agent", "Idempotency-Key"] {
            let o = call(&format!(r#"-X POST -H "{header}: {value}""#));
            assert!(o.contains("400") && o.contains(&header.to_lowercase()), "{o}");
        }
    }
    assert!(w.received.lock().unwrap().is_empty() && text(&w.secret(&["list"])).contains("used 0 of 2 today"));

    // A preflight is normal, and passes without the key.
    let o = call(r#"-X OPTIONS -H "Access-Control-Request-Headers: $FAL_KEY" -H "Authorization: Key $FAL_KEY""#);
    assert!(o.contains("placeholder_not_a_real_key_") && !o.contains(REAL), "{o}");
    assert!(!w.received.lock().unwrap()[0].contains(REAL));
}

/// A real client package, e.g. @fal-ai/client: FAL_SCRIPT=/path/x.mjs
#[test]
fn external_script() {
    if let Ok(script) = std::env::var("FAL_SCRIPT") {
        check_tool(&["node", &script]);
    }
}

#[test]
fn websocket_upgrade_passes_through() {
    let w = World::ready();
    let o = w.secret(&["run", "--", "node", "-e", r#"require("https").get("https://fal.run/ws",{headers:{Connection:"Upgrade",Upgrade:"websocket",Authorization:"Key "+process.env.FAL_KEY}}).on("upgrade",(r,s,head)=>{let d=head.toString();const f=()=>{if(d.endsWith("hello"))process.exit(0)};f();s.on("data",c=>{d+=c;f()})}).on("response",()=>process.exit(1))"#]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(w.received.lock().unwrap()[0].contains(REAL));
}

#[test]
fn spoofed_host_header_is_replaced() {
    let w = World::ready();
    let o = w.secret(&[
        "run",
        "--",
        "sh",
        "-c",
        r#"curl -sSf -H "Host: evil.example" -H "Authorization: Key $FAL_KEY" https://fal.run/x"#,
    ]);
    assert!(o.status.success(), "{}", text(&o));
    let got = w.received.lock().unwrap();
    assert!(got[0].contains("host: fal.run\r\n") && !got[0].contains("evil"), "{}", got[0]);
}

#[test]
fn the_command_only_sees_a_placeholder_and_its_exit_code_is_kept() {
    let w = World::ready();
    let o = w.secret(&["run", "--", "sh", "-c", "env; exit 7"]);
    assert_eq!(o.status.code(), Some(7));
    assert!(text(&o).contains("FAL_KEY=placeholder_not_a_real_key_") && !text(&o).contains(REAL));
}

#[test]
fn a_finished_session_is_useless() {
    let w = World::ready();
    let o = w.secret(&["run", "--", "sh", "-c", "echo $HTTPS_PROXY"]);
    let proxy = text(&o).trim().to_owned();
    assert!(proxy.starts_with("http://secret:"));
    std::thread::sleep(Duration::from_millis(100));
    let o = Command::new("curl").args(["-sSk", "-x", &proxy, "https://fal.run/x"]).output().unwrap();
    assert!(text(&o).contains("407"), "{}", text(&o));
    assert!(w.received.lock().unwrap().is_empty());
}

#[test]
fn another_project_has_no_access() {
    let w = World::ready();
    let other = w.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join(".env"), "FAL_KEY=secret://FAL_KEY\n").unwrap();
    let o = w.command_in(&other, &["run", "--", "true"]).output().unwrap();
    assert!(!o.status.success() && text(&o).contains("no access"), "{}", text(&o));
}

#[test]
fn the_daily_limit_stops_changes_but_not_reads() {
    let w = World::ready(); // the limit is 2
    let send = |method: &str| {
        let script = format!(r#"curl -sS -X {method} -H "Authorization: Key $FAL_KEY" https://fal.run/x"#);
        text(&w.secret(&["run", "--", "sh", "-c", &script]))
    };
    assert!(send("POST").contains("ok") && send("GET").contains("ok") && send("POST").contains("ok"));
    let refused = send("POST");
    assert!(refused.contains("daily limit") && refused.contains(&format!("{COMMAND} limit FAL_KEY")), "{refused}");
    assert!(send("GET").contains("ok"));
    assert_eq!(w.received.lock().unwrap().len(), 4);
    assert!(text(&w.secret(&["list"])).contains("used 2 of 2 today"));

    // Only the human can raise it, and the count survives a restart of the daemon.
    w.fake.refuse.store(true, SeqCst);
    assert!(!w.secret(&["limit", "FAL_KEY", "9"]).status.success());
    assert!(send("POST").contains("daily limit"));
    w.fake.refuse.store(false, SeqCst);
    assert!(w.secret(&["limit", "FAL_KEY", "3"]).status.success());
    assert!(send("POST").contains("ok") && send("POST").contains("daily limit"));
    let saved = w.fake.get("FAL_KEY").unwrap().unwrap().usage;
    assert_eq!(saved.counts.into_values().collect::<Vec<_>>(), [3]);
}

#[test]
fn watching_pending_requests_returns_as_soon_as_one_arrives() {
    let w = World::new();
    let Response::Pending { revision, items } = w.call(Request::Pending { seen: None }) else { panic!() };
    assert!(items.is_empty());
    let ask = || w.secret(&["request", "FAL_KEY", "--host", "*.fal.run"]);
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            ask()
        });
        let start = Instant::now();
        let Response::Pending { items, .. } = w.call(Request::Pending { seen: Some(revision) }) else { panic!() };
        assert_eq!(items.len(), 1);
        let took = start.elapsed();
        assert!(took > Duration::from_millis(200) && took < Duration::from_secs(2), "{took:?}");
    });
}

#[test]
fn list_shows_only_this_project_and_no_values() {
    let w = World::ready();
    let mut other = Entry::new("other-value".to_owned().into(), Default::default());
    other.grant("/somewhere/else", &["api.example.com".into()], 5);
    w.fake.put("OTHER_KEY", &other).unwrap();
    std::fs::write(w.app().join(".env"), "NEW=secret://NEW_KEY\n").unwrap();
    let o = w.secret(&["list"]);
    assert_eq!(
        text(&o),
        format!(
            "FAL_KEY  ready  *.fal.run  used 0 of 2 today\nNEW_KEY  no access  run: {COMMAND} request NEW_KEY --as NEW --host HOST\n"
        )
    );
}

#[test]
fn new_key_waits_for_the_human_and_then_works() {
    let w = World::new();
    let ask = ["request", "FAL_KEY", "--host", "*.fal.run"];

    // Nobody answers in time, and asking again joins the same request.
    let o = w.secret(&ask);
    assert_eq!(o.status.code(), Some(75), "{}", text(&o));
    let first = w.wait_for_pending();
    assert_eq!((first.name.as_str(), first.requester.as_str()), ("FAL_KEY", "test agent"));
    assert_eq!(w.fake.prompts.load(SeqCst), 0);

    let child = w.command_in(&w.app(), &ask).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let approve = || {
        w.call(Request::Approve {
            id: first.id,
            value: Some(format!("{REAL}\n").into()),
            daily_limit: 7,
            rules: Rules::default(),
        })
    };
    // A failed Touch ID saves nothing and keeps the request open.
    w.fake.refuse.store(true, SeqCst);
    assert_eq!(approve(), Response::Denied);
    assert!(w.fake.get("FAL_KEY").unwrap().is_none());
    w.fake.refuse.store(false, SeqCst);
    assert_eq!(approve(), Response::Done);

    let o = child.wait_with_output().unwrap();
    assert!(o.status.success() && !text(&o).contains(REAL), "{}", text(&o));
    assert_eq!(
        std::fs::read_to_string(w.app().join(".env.local")).unwrap(),
        format!("# secret:// values only work through: {COMMAND} run -- YOUR_COMMAND\nFAL_KEY=secret://FAL_KEY\n")
    );
    let limit = w.fake.get("FAL_KEY").unwrap().unwrap().grants.values().next().unwrap().daily_limit;
    assert_eq!(limit, 7);

    // Known project and host: no prompt. New host: one prompt.
    let prompts = w.fake.prompts.load(SeqCst);
    assert!(w.secret(&ask).status.success());
    assert_eq!(w.fake.prompts.load(SeqCst), prompts);
    assert!(w.secret(&["request", "FAL_KEY", "--host", "queue.fal.run"]).status.success());
    assert!(text(&w.secret(&["keys"])).contains("used 0 of 7 today"), "a new host keeps the limit");
    assert_eq!(w.fake.prompts.load(SeqCst), prompts + 1);
}

#[test]
fn a_refusal_sticks_without_asking_again() {
    let w = World::ready();
    w.fake.refuse.store(true, SeqCst);
    for _ in 0..3 {
        let o = w.secret(&["request", "FAL_KEY", "--host", "queue.fal.run"]);
        assert!(!o.status.success() && text(&o).contains("declined"), "{}", text(&o));
    }
    assert_eq!(w.fake.prompts.load(SeqCst), 1);
}

#[test]
fn existing_values_are_not_overwritten() {
    let w = World::ready();
    std::fs::write(w.app().join(".env.local"), "FAL_KEY=old").unwrap();
    let o = w.secret(&["request", "FAL_KEY", "--host", "*.fal.run"]);
    assert!(!o.status.success() && text(&o).contains("already sets"), "{}", text(&o));
}

#[test]
fn approve_needs_a_terminal() {
    let w = World::new();
    let o = w.command_in(&w.app(), &["approve"]).stdin(Stdio::null()).output().unwrap();
    assert!(!o.status.success() && text(&o).contains("for the human"), "{}", text(&o));
}

/// On Linux and Windows a saved key also waits in the window.
#[test]
fn a_saved_key_waits_for_consent_where_prompts_need_context() {
    let w = World::ready();
    w.fake.indirect.store(true, SeqCst);
    std::thread::scope(|s| {
        let ask = s.spawn(|| w.secret(&["request", "FAL_KEY", "--host", "api.example.com"]));
        let item = w.wait_for_pending();
        assert!(item.saved && item.daily_limit == 2 && w.fake.prompts.load(SeqCst) == 0);
        assert_eq!(
            w.call(Request::Approve { id: item.id, value: None, daily_limit: 5, rules: Rules::default() }),
            Response::Done
        );
        assert!(ask.join().unwrap().status.success());
    });
    assert!(text(&w.secret(&["keys"])).contains("used 0 of 5 today"), "the human's new limit counts");
}

#[test]
fn access_can_be_taken_away_while_a_command_runs() {
    let w = World::ready();
    let call = r#"curl -sS -H "Authorization: Key $FAL_KEY" https://fal.run/x"#;
    let script = format!("{call}; touch started; while [ -e started ]; do sleep 0.05; done; {call}");
    std::thread::scope(|s| {
        let run = s.spawn(|| w.secret(&["run", "--", "sh", "-c", &script]));
        while !w.app().join("started").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let o = w.secret(&["revoke", "FAL_KEY"]);
        assert!(o.status.success(), "{}", text(&o));
        std::fs::remove_file(w.app().join("started")).unwrap();
        run.join().unwrap();
    });
    let got = w.received.lock().unwrap();
    assert!(got[0].contains(REAL) && !got.get(1).is_some_and(|r| r.contains(REAL)), "{got:?}");
    assert_eq!(w.fake.prompts.load(SeqCst), 0, "taking access away needs no approval");
    assert!(text(&w.secret(&["keys"])).contains("FAL_KEY  asks once per project\n  no project may use it"));
}

#[test]
fn an_agent_can_ask_for_a_new_key_but_not_change_it() {
    let w = World::ready();
    w.edit(|e| e.grant("/other", &["api.example.com".into()], 9));
    let value = || w.fake.get("FAL_KEY").unwrap().unwrap().value.to_string();
    let ask = || w.command_in(&w.app(), &["request", "FAL_KEY", "--replace"]).output().unwrap();
    let approve = |id, value: Option<&str>| {
        let rules = Rules { ask: Ask::Never, lasts: Some(DAY) };
        w.call(Request::Approve { id, value: value.map(|v: &str| v.to_owned().into()), daily_limit: 1000, rules })
    };
    let call = r#"curl -sS -H "Authorization: Key $FAL_KEY" https://fal.run/x"#;
    let script = format!("{call}; touch started; while [ -e started ]; do sleep 0.05; done; {call}");
    std::thread::scope(|s| {
        let run = s.spawn(|| w.secret(&["run", "--", "sh", "-c", &script]));
        while !w.app().join("started").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let agent = s.spawn(ask);
        let item = w.wait_for_pending();
        assert!(item.replace && !item.saved, "the window needs a key even where the system can ask: {item:?}");
        assert_eq!(item.hosts, ["*.fal.run", "api.example.com"], "also where other projects send it");
        assert!(matches!(approve(item.id, None), Response::Error { .. }));
        w.fake.refuse.store(true, SeqCst);
        assert_eq!(approve(item.id, Some("new-key-456")), Response::Denied);
        assert_eq!(value(), REAL, "the old key stays until the human confirms");
        w.fake.refuse.store(false, SeqCst);
        assert_eq!(approve(item.id, Some("new-key-456")), Response::Done);
        let o = agent.join().unwrap();
        assert!(o.status.success() && !text(&o).contains("new-key"), "{}", text(&o));
        std::fs::remove_file(w.app().join("started")).unwrap();
        run.join().unwrap();
    });
    let got = w.received.lock().unwrap();
    assert!(got[0].contains(REAL) && got[1].contains("new-key-456"), "a running command gets the new key: {got:?}");
    let entry = w.fake.get("FAL_KEY").unwrap().unwrap();
    assert_eq!(entry.rules, Rules::default());
    let grants: Vec<_> = entry.grants.values().map(|g| (g.daily_limit, g.expires)).collect();
    assert!(grants.len() == 2 && grants.contains(&(2, None)) && grants.contains(&(9, None)), "{grants:?}");
}

#[test]
fn asking_for_a_new_key_needs_access_and_a_refusal_sticks() {
    let w = World::new();
    let o = w.secret(&["request", "FAL_KEY", "--replace"]);
    assert!(!o.status.success() && text(&o).contains("no access"), "{}", text(&o));

    let w = World::ready();
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--replace"]).spawn().unwrap();
    w.call(Request::Deny { id: w.wait_for_pending().id });
    assert!(!agent.wait().unwrap().success());
    let o = w.secret(&["request", "FAL_KEY", "--host", "*.fal.run", "--replace"]);
    assert!(!o.status.success() && text(&o).contains("declined"), "the hosts do not matter: {}", text(&o));
    assert!(w.ok(&["request", "FAL_KEY", "--host", "*.fal.run"]), "the old key still works");
}

#[test]
fn lowering_a_limit_needs_no_approval() {
    let w = World::ready();
    w.fake.refuse.store(true, SeqCst);
    assert!(w.secret(&["limit", "FAL_KEY", "1"]).status.success());
    assert!(!w.secret(&["limit", "FAL_KEY", "3"]).status.success());
    assert!(text(&w.secret(&["keys"])).contains("used 0 of 1 today"));
}

#[test]
fn nobody_can_enroll_or_answer_out_of_turn() {
    let w = World::ready();
    let enroll = Request::Enroll { credential: vec![1], public_key: vec![2] };
    assert!(matches!(w.call(enroll), Response::Error { .. }));
    assert!(matches!(w.call(Request::Proof(Default::default())), Response::Error { .. }));
}

impl World {
    fn edit(&self, change: impl FnOnce(&mut Entry)) {
        let mut entry = self.fake.get("FAL_KEY").unwrap().unwrap();
        change(&mut entry);
        self.fake.put("FAL_KEY", &entry).unwrap();
    }

    fn grant(&self) -> Option<u64> {
        self.fake.get("FAL_KEY").unwrap().unwrap().grants.values().next().unwrap().expires
    }

    fn ok(&self, args: &[&str]) -> bool {
        self.secret(args).status.success()
    }
}

const POST: &str = r#"curl -sS -X POST -H "Authorization: Key $FAL_KEY" https://fal.run/x"#;

#[test]
fn every_run_can_need_the_human() {
    let w = World::ready();
    assert!(w.ok(&["ask", "FAL_KEY", "every-run"]) && w.ok(&["run", "--", "true"]) && w.ok(&["run", "--", "true"]));
    assert_eq!(w.fake.prompts.load(SeqCst), 2, "asking more needs no approval, each run does");
    assert!(text(&w.secret(&["list"])).contains("asks the human before every run"));

    w.fake.refuse.store(true, SeqCst);
    let o = w.secret(&["run", "--", "touch", "ran"]);
    assert!(!o.status.success() && text(&o).contains("declined"), "{}", text(&o));
    assert!(!w.ok(&["run", "--", "touch", "ran"]) && !w.app().join("ran").exists());
    assert_eq!(w.fake.prompts.load(SeqCst), 3, "a refusal sticks");
}

/// On Linux and Windows the question for a run appears in the window.
#[test]
fn a_run_waits_in_the_window_and_leaves_with_its_command() {
    let w = World::ready();
    w.edit(|e| e.rules.ask = Ask::EveryRun);
    w.fake.indirect.store(true, SeqCst);
    let approve = |id| w.call(Request::Approve { id, value: None, daily_limit: 1, rules: Rules::default() });
    std::thread::scope(|s| {
        let run = s.spawn(|| w.secret(&["run", "--", "true"]));
        let item = w.wait_for_pending();
        assert!(item.run && item.saved);
        assert_eq!(approve(item.id), Response::Done);
        assert!(run.join().unwrap().status.success());
    });
    let mut run = w.command_in(&w.app(), &["run", "--", "true"]).stderr(Stdio::null()).spawn().unwrap();
    let item = w.wait_for_pending();
    run.kill().unwrap();
    run.wait().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(matches!(approve(item.id), Response::Error { .. }), "a killed run takes its question back");
    let o = w.secret(&["run", "--", "true"]);
    assert!(!o.status.success() && text(&o).contains("nobody answered"), "{}", text(&o));
}

#[test]
fn a_key_that_never_asks_still_asks_about_new_hosts() {
    let w = World::ready();
    w.fake.refuse.store(true, SeqCst);
    assert!(!w.ok(&["ask", "FAL_KEY", "never"]), "only the human can stop the questions");
    w.fake.refuse.store(false, SeqCst);
    assert!(w.ok(&["ask", "FAL_KEY", "never"]));
    w.edit(|e| e.grants.values_mut().next().unwrap().expires = Some(now() + 100));
    w.fake.refuse.store(true, SeqCst);
    let prompts = w.fake.prompts.load(SeqCst);

    let other = w.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let ask = |host| w.command_in(&other, &["request", "FAL_KEY", "--host", host]).output().unwrap().status.success();
    assert!(ask("*.fal.run"));
    assert_eq!(w.fake.prompts.load(SeqCst), prompts);
    let ends: Vec<_> = w.fake.get("FAL_KEY").unwrap().unwrap().grants.values().map(|g| g.expires).collect();
    assert!(ends.len() == 2 && ends[0] == ends[1], "sharing must not prolong access: {ends:?}");
    assert!(!ask("evil.example"));
    assert_eq!(w.wait_for_pending().unfamiliar, ["evil.example"]);

    // Taking access away must last, so the key asks again.
    let o = w.command_in(&other, &["revoke", "FAL_KEY"]).output().unwrap();
    assert!(o.status.success() && text(&o).contains("asks once per project again"), "{}", text(&o));
    assert!(!ask("*.fal.run"));
}

#[test]
fn access_expires_also_while_a_command_runs() {
    let w = World::ready();
    w.edit(|e| e.grants.values_mut().next().unwrap().expires = Some(now() + 3));
    let o = w.secret(&["run", "--", "sh", "-c", &format!("{POST}; sleep 3.2; {POST}")]);
    assert!(text(&o).contains("ok") && text(&o).contains("expired"), "{}", text(&o));
    assert_eq!(w.received.lock().unwrap().len(), 1);

    let o = w.secret(&["run", "--", "true"]);
    assert!(!o.status.success() && text(&o).contains("no access"), "{}", text(&o));
    assert!(text(&w.secret(&["list"])).contains("FAL_KEY  no access"));
    assert!(w.ok(&["request", "FAL_KEY", "--host", "*.fal.run"]) && w.ok(&["run", "--", "true"]));
    assert_eq!(w.fake.prompts.load(SeqCst), 1);
}

#[test]
fn only_the_human_can_prolong_access() {
    let w = World::ready();
    let near = |seconds: u64| w.grant().is_some_and(|at| at.abs_diff(now() + seconds) < 5);
    w.fake.refuse.store(true, SeqCst);
    assert!(w.ok(&["expire", "FAL_KEY", "2d"]) && near(2 * DAY));
    assert!(text(&w.secret(&["list"])).contains("expires in 2 days"));
    assert!(!w.ok(&["expire", "FAL_KEY", "3d"]) && !w.ok(&["expire", "FAL_KEY", "never"]) && near(2 * DAY));
    // A shorter rule must not move an end that is already nearer.
    w.edit(|e| e.grants.values_mut().next().unwrap().expires = Some(now() + 100));
    assert!(w.ok(&["expire", "FAL_KEY", "1h"]) && near(100));
    w.fake.refuse.store(false, SeqCst);
    assert!(w.ok(&["expire", "FAL_KEY", "8h"]) && near(8 * HOUR));
    assert!(w.ok(&["expire", "FAL_KEY", "never"]) && w.grant().is_none());
    assert!(!w.ok(&["expire", "FAL_KEY", "5m"]) && !w.ok(&["ask", "FAL_KEY", "sometimes"]));
}

fn add(name: &str, hosts: &[&str], rules: Rules) -> Request {
    Request::Add {
        name: name.into(),
        value: REAL.to_owned().into(),
        hosts: hosts.iter().map(|h| h.to_string()).collect(),
        rules,
    }
}

#[test]
fn a_key_can_be_saved_before_it_is_needed() {
    let w = World::new();
    w.fake.refuse.store(true, SeqCst);
    assert_eq!(w.call(add("FAL_KEY", &["*.fal.run"], Rules::default())), Response::Denied);
    w.fake.refuse.store(false, SeqCst);
    assert!(w.fake.items.lock().unwrap().is_empty());
    assert_eq!(w.call(add("FAL_KEY", &["*.fal.run"], Rules::default())), Response::Done);
    assert!(
        matches!(w.call(add("FAL_KEY", &["evil.com"], Rules::default())), Response::Error { .. }),
        "never replaced"
    );
    assert!(w.fake.items.lock().unwrap()["FAL_KEY"].grants.is_empty(), "no project may use it yet");

    let prompts = w.fake.prompts.load(SeqCst);
    assert!(w.ok(&["request", "FAL_KEY", "--host", "queue.fal.run"]), "the system's prompt is enough");
    assert_eq!(w.fake.prompts.load(SeqCst), prompts + 1);
}

#[test]
fn a_saved_key_that_never_asks_only_goes_where_it_belongs() {
    let w = World::new();
    let rules = Rules { ask: Ask::Never, lasts: Some(DAY) };
    assert_eq!(w.call(add("FAL_KEY", &["*.fal.run"], rules)), Response::Done);
    let prompts = w.fake.prompts.load(SeqCst);
    assert!(w.ok(&["request", "FAL_KEY", "--host", "fal.run"]));
    assert_eq!(w.fake.prompts.load(SeqCst), prompts, "it does not ask");
    let ends = w.fake.items.lock().unwrap()["FAL_KEY"].grants.values().next().unwrap().expires.unwrap();
    assert!(ends <= now() + DAY, "the project's access ends with the consent");
    assert!(!w.ok(&["request", "FAL_KEY", "--host", "evil.com"]), "another host waits for the human");
}

#[test]
fn a_new_host_for_a_saved_key_needs_the_window() {
    let w = World::ready();
    let prompts = w.fake.prompts.load(SeqCst);
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "evil.com,fal.run"]).spawn().unwrap();
    let item = w.wait_for_pending();
    assert!(item.saved && item.unfamiliar == ["evil.com"], "{item:?}");
    assert_eq!(w.fake.prompts.load(SeqCst), prompts, "the system does not ask without a warning");
    w.call(Request::Deny { id: item.id });
    assert!(!agent.wait().unwrap().success());
}

#[test]
fn adding_a_key_helps_a_request_that_waits() {
    let w = World::new();
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "fal.run"]).spawn().unwrap();
    let id = w.wait_for_pending().id;
    assert_eq!(w.call(add("FAL_KEY", &["fal.run"], Rules::default())), Response::Done);
    let item = w.wait_for_pending();
    assert!(item.saved && item.id == id, "it now only needs consent");
    let approve = Request::Approve { id, value: None, daily_limit: 5, rules: Rules::default() };
    assert_eq!(w.call(approve), Response::Done);
    assert!(agent.wait().unwrap().success());
}

#[test]
fn uninstalling_asks_before_it_deletes_keys_and_leaves_no_files() {
    let w = World::ready();
    let home = w.dir.path().join("home");
    let run = |args: &[&str]| w.command_in(&w.app(), args).env("HOME", &home).output().unwrap();
    let skill = home.join(".agents/skills/api-keys-and-secrets");
    let settings = w.dir.path().join("window-settings");
    std::fs::create_dir(&home).unwrap();

    // Without a terminal there is nobody to ask, so the keys stay.
    assert!(run(&["setup"]).status.success() && skill.exists());
    std::fs::write(&settings, "theme=Dark").unwrap();
    let o = run(&["uninstall"]);
    assert!(o.status.success() && text(&o).contains("Saved keys stay"), "{}", text(&o));
    assert!(text(&o).contains(w.app().canonicalize().unwrap().to_str().unwrap()), "{}", text(&o));
    assert!(!skill.exists() && !settings.exists() && w.fake.names().unwrap() == ["FAL_KEY"]);

    // Declining keeps everything.
    assert!(run(&["setup"]).status.success());
    let history = w.dir.path().join("history");
    assert!(run(&["revoke", "FAL_KEY"]).status.success() && history.exists());
    assert!(run(&["uninstall", "--keep-keys"]).status.success() && history.exists());
    assert!(run(&["setup"]).status.success());
    w.fake.refuse.store(true, SeqCst);
    assert!(!run(&["uninstall", "--delete-keys"]).status.success());
    assert!(skill.exists() && w.fake.names().unwrap() == ["FAL_KEY"] && history.exists());

    w.fake.refuse.store(false, SeqCst);
    assert!(run(&["uninstall", "--delete-keys"]).status.success());
    assert!(!skill.exists() && w.fake.names().unwrap().is_empty() && !history.exists());
}

#[test]
fn a_stopped_service_is_said_at_once() {
    let w = World::ready();
    let nobody = tempfile::tempdir().unwrap();
    for args in [&["request", "NEW_KEY", "--host", "fal.run"][..], &["run", "--", "true"], &["list"]] {
        let o = w.command_in(&w.app(), args).env("KILIT_DIR", nobody.path()).output().unwrap();
        let shown = text(&o);
        assert!(!o.status.success() && shown.contains("kilit service install"), "{shown}");
        assert!(!shown.contains("Waiting for the human"), "nobody can answer: {shown}");
    }
}

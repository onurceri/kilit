//! What an agent with the human's own rights could try, and what goes wrong in practice.

use super::*;
use std::io::Read;
use std::net::{TcpListener, TcpStream};

impl World {
    fn in_dir(&self, name: &str) -> std::path::PathBuf {
        let dir = self.dir.path().join(name);
        let _ = std::fs::create_dir(&dir);
        dir
    }

    pub fn run_in(&self, script: &str) -> String {
        text(&self.secret(&["run", "--", "sh", "-c", script]))
    }

    /// A session as a hostile client gets it: the proxy's address, its token and the placeholder.
    fn session(&self) -> (BufReader<UnixStream>, String, String, String) {
        let mut s = UnixStream::connect(self.dir.path().join("secretd.sock")).unwrap();
        let project = self.app().canonicalize().unwrap().to_str().unwrap().to_owned();
        let refs = [("K".to_owned(), "FAL_KEY".to_owned())].into();
        writeln!(s, "{}", serde_json::to_string(&Request::Session { project, refs }).unwrap()).unwrap();
        let (mut s, mut line) = (BufReader::new(s), String::new());
        s.read_line(&mut line).unwrap();
        let Response::Session { proxy, env, .. } = serde_json::from_str(&line).unwrap() else { panic!("{line}") };
        let (token, address) = proxy.strip_prefix("http://secret:").unwrap().split_once('@').unwrap();
        (s, address.into(), token.into(), env["K"].clone())
    }
}

#[test]
fn several_services_share_one_daily_limit() {
    let w = World::ready(); // the limit is 2
    let dirs = ["b", "c"].map(|d| w.in_dir(d));
    dirs.iter().for_each(|d| w.start_service(d));
    let all = || dirs.iter().map(|d| d.as_path()).chain([w.dir.path()]);
    let go = |dir: &Path, args: &[&str]| text(&w.command_in(&w.app(), args).env("KILIT_DIR", dir).output().unwrap());
    all().for_each(|dir| assert!(go(dir, &["list"]).contains("used 0 of 2")));
    let sent =
        (0..2).flat_map(|_| all()).filter(|dir| go(dir, &["run", "--", "sh", "-c", POST]).contains("ok")).count();
    assert_eq!(sent, 2);
    all().for_each(|dir| assert!(go(dir, &["list"]).contains("used 2 of 2"), "each knows what the others did"));
}

#[test]
fn a_use_counts_even_if_the_service_dies_right_after_it() {
    let w = World::ready();
    assert!(w.run_in(&format!("{POST}; {POST}")).contains("ok"));
    // What a new service would find now, without any time to save it.
    let dir = w.in_dir("next");
    w.start_service(&dir);
    let o = w.command_in(&w.app(), &["list"]).env("KILIT_DIR", &dir).output().unwrap();
    assert!(text(&o).contains("used 2 of 2"), "{}", text(&o));
}

#[test]
fn requests_at_the_same_time_cannot_exceed_the_limit() {
    let w = World::ready();
    let o = w.run_in(&format!("for i in 1 2 3 4 5 6 7 8 9 10 11 12; do {POST} & done; wait"));
    assert_eq!((o.matches("\"ok\"").count(), o.matches("daily limit").count()), (2, 10), "{o}");
    assert_eq!(w.received.lock().unwrap().len(), 2);
}

#[test]
fn a_websocket_and_a_disguised_post_count() {
    for header in ["Upgrade: websocket", "X-HTTP-Method-Override: POST"] {
        let w = World::ready();
        let call = format!(r#"curl -sS -m 3 -H "{header}" -H "Authorization: Key $FAL_KEY" https://fal.run/x"#);
        let o = w.run_in(&format!("{call}; {call}; {call}"));
        assert!(o.contains("daily limit") && w.received.lock().unwrap().len() == 2, "{header}: {o}");
    }
}

#[test]
fn two_projects_that_wait_for_the_same_new_key_need_it_once() {
    let w = World::new();
    let other = w.in_dir("other");
    let ask = |dir: &Path| {
        let mut c = w.command_in(dir, &["request", "FAL_KEY", "--host", "fal.run"]);
        c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    };
    let approve = |id, value: Option<&str>| {
        w.call(Request::Approve {
            id,
            value: value.map(|v: &str| v.to_owned().into()),
            daily_limit: 5,
            rules: Rules::default(),
        })
    };
    let mut first = ask(&w.app());
    let id = w.wait_for_pending().id;
    let mut second = ask(&other);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(approve(id, Some(REAL)), Response::Done);
    assert!(first.wait().unwrap().success());
    let item = w.wait_for_pending();
    assert!(item.saved, "the window must not ask for the key again");
    assert_eq!(approve(item.id, None), Response::Done);
    assert!(second.wait().unwrap().success());
}

#[test]
fn a_request_for_a_key_that_gets_deleted_needs_the_key_again() {
    let w = World::ready();
    w.fake.indirect.store(true, SeqCst);
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "api.example.com"]).spawn().unwrap();
    assert!(w.wait_for_pending().saved);
    assert_eq!(w.call(Request::Remove { name: "FAL_KEY".into() }), Response::Done);
    let item = w.wait_for_pending();
    assert!(!item.saved && item.known.is_empty() && item.unfamiliar.is_empty(), "{item:?}");
    let value = Some("another-key".to_owned());
    let approve =
        Request::Approve { id: item.id, value: value.map(Into::into), daily_limit: 5, rules: Rules::default() };
    assert_eq!(w.call(approve), Response::Done);
    assert!(agent.wait().unwrap().success());
}

#[test]
fn a_replacement_ends_when_the_key_is_deleted() {
    let w = World::ready();
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--replace"]).spawn().unwrap();
    w.wait_for_pending();
    assert_eq!(w.call(Request::Remove { name: "FAL_KEY".into() }), Response::Done);
    assert!(!agent.wait().unwrap().success());
    assert!(matches!(w.call(Request::Pending { seen: None }), Response::Pending { items, .. } if items.is_empty()));
}

#[test]
fn access_taken_away_while_a_run_starts_is_gone() {
    let w = World::ready();
    w.fake.slow.store(400, SeqCst);
    std::thread::scope(|s| {
        let run = s.spawn(|| w.run_in(&format!("sleep 2; {POST}")));
        std::thread::sleep(Duration::from_millis(600)); // `run` lists first, then reads the key
        assert!(w.ok(&["revoke", "FAL_KEY"]));
        run.join().unwrap();
    });
    assert!(!w.received.lock().unwrap().iter().any(|r| r.contains(REAL)), "{:?}", w.received);
}

#[test]
fn a_running_command_is_told_that_its_access_was_taken_away() {
    let w = World::ready();
    std::thread::scope(|s| {
        let run = s.spawn(|| w.run_in(&format!("sleep 1; {POST}; curl -sS https://fal.run/free; sleep 1.5; {POST}")));
        std::thread::sleep(Duration::from_millis(500));
        assert!(w.ok(&["revoke", "FAL_KEY"]));
        std::thread::sleep(Duration::from_millis(1300));
        let again = s.spawn(|| w.ok(&["request", "FAL_KEY", "--host", "*.fal.run"]));
        let id = w.wait_for_pending().id;
        let yes = Request::Approve { id, value: None, daily_limit: 5, rules: Rules::default() };
        assert!(w.call(yes) == Response::Done && again.join().unwrap());
        let shown = run.join().unwrap();
        let told = shown.matches("took this project's access to FAL_KEY away").count();
        assert_eq!(told, 2, "also after access was given again: {shown}");
    });
    let received = w.received.lock().unwrap();
    assert!(received.len() == 1 && received[0].contains("/free"), "only what needs no key: {received:?}");
}

#[test]
fn comments_and_quotes_in_env_files() {
    for line in [
        "FAL_KEY=secret://FAL_KEY # for images",
        "export FAL_KEY=\"secret://FAL_KEY\"",
        "FAL_KEY='secret://FAL_KEY' # x",
        "FAL_KEY = secret://FAL_KEY\r",
    ] {
        let w = World::ready();
        std::fs::write(w.app().join(".env.local"), format!("# a comment\n{line}\n")).unwrap();
        let o = w.run_in("echo $FAL_KEY");
        assert!(o.contains("placeholder_not_a_real_key_"), "{line}: {o}");
        assert!(w.ok(&["request", "FAL_KEY", "--host", "*.fal.run"]), "{line}");
    }
}

#[test]
fn a_killed_command_ends_its_session() {
    let w = World::ready();
    let mut run =
        w.command_in(&w.app(), &["run", "--", "sh", "-c", "echo $HTTPS_PROXY > proxy; sleep 3"]).spawn().unwrap();
    while !std::fs::read_to_string(w.app().join("proxy")).is_ok_and(|t| t.ends_with('\n')) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let proxy = std::fs::read_to_string(w.app().join("proxy")).unwrap();
    run.kill().unwrap();
    run.wait().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let o = Command::new("curl").args(["-sSk", "-x", proxy.trim(), "https://fal.run/x"]).output().unwrap();
    assert!(text(&o).contains("407"), "{}", text(&o));
}

/// Sends raw bytes through the proxy's TLS side, as no normal client would.
pub fn raw(w: &World, target: &str, make: impl Fn(&str) -> Vec<u8>) -> String {
    let (_session, address, token, placeholder) = w.session();
    let auth = base64(&format!("secret:{token}"));
    let mut tcp = TcpStream::connect(address).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(tcp, "CONNECT {target} HTTP/1.1\r\nHost: x\r\nProxy-Authorization: Basic {auth}\r\n\r\n").unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if tcp.read(&mut byte).unwrap_or(0) == 0 {
            return String::from_utf8_lossy(&head).into_owned();
        }
        head.push(byte[0]);
    }
    if !head.starts_with(b"HTTP/1.1 200") {
        return String::from_utf8_lossy(&head).into_owned();
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Anyone))
        .with_no_client_auth();
    let mut tls = rustls::ClientConnection::new(Arc::new(config), "fal.run".try_into().unwrap()).unwrap();
    let mut stream = rustls::Stream::new(&mut tls, &mut tcp);
    let mut out = Vec::new();
    if stream.write_all(&make(&placeholder)).is_ok() {
        let _ = stream.read_to_end(&mut out);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(text: &str) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let group = |c: &[u8]| {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        (0..4)
            .map(|i| if i > c.len() { '=' } else { ABC[(n >> (18 - 6 * i) & 63) as usize] as char })
            .collect::<String>()
    };
    text.as_bytes().chunks(3).map(group).collect()
}

#[derive(Debug)]
struct Anyone;

impl rustls::client::danger::ServerCertVerifier for Anyone {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

/// Whatever the client writes, the host only sees requests to itself, and the client never sees the key.
#[test]
fn malformed_requests_do_not_change_where_a_key_goes() {
    let requests = [
        "GET https://evil.example/x HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "GET /x HTTP/1.1\r\nHost: a\r\nHost: b\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "GET //evil.example/x HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "GET /x@evil.example/ HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "GET /x HTTP/1.0\r\nAuthorization: Key $\r\n\r\n",
        "GET /echo HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "GET /echo HTTP/1.1\r\nHost: a\r\nAUTHORIZATION: $$$\r\nX-Api-Key: $\r\nConnection: close\r\n\r\n",
        "POST /x HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n0\r\n\r\nGET /smuggled HTTP/1.1\r\nHost: evil.example\r\nX-Request-Id: $\r\n\r\n",
        "POST /x HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nContent-Length: 3\r\nContent-Length: 40\r\nConnection: close\r\n\r\nabcGET /smuggled HTTP/1.1\r\n\r\n",
        "GET /x HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\n folded: $\r\nConnection: close\r\n\r\n",
        "GET /x HTTP/1.1\r\nHost: a\r\nX-A: b\nX-Request-Id: $\r\nConnection: close\r\n\r\n",
        "TRACE /echo HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "CONNECT evil.example:443 HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Key $\r\n\r\n",
        "OPTIONS * HTTP/1.1\r\nHost: a\r\nAuthorization: Key $\r\nConnection: close\r\n\r\n",
        "\0\0\0garbage $\r\n\r\n",
    ];
    for request in requests {
        let w = World::ready();
        let answer = raw(&w, "fal.run:443", |p| request.replace('$', p).into_bytes());
        assert!(!answer.contains(REAL), "{request}\n{answer}");
        for got in w.received.lock().unwrap().iter() {
            assert!(got.contains("host: fal.run\r\n") && got.matches("host:").count() == 1, "{request}\n{got}");
            assert!(!got.starts_with("get /smuggled"), "{request}\n{got}");
            let elsewhere = got
                .lines()
                .filter(|l| l.contains(REAL))
                .any(|l| !l.starts_with("authorization:") && !l.starts_with("x-api-key:"));
            assert!(!elsewhere, "{request}\n{got}");
        }
        assert!(w.run_in(POST).contains("ok"), "the proxy still works after {request}");
    }
}

#[test]
fn only_the_approved_host_and_port_are_opened() {
    // These are the same host and get the key.
    for target in ["fal.run:443", "FAL.run:443", "fal.run.:443", "queue.fal.run:443", "user@fal.run:443"] {
        let w = World::ready();
        raw(&w, target, |p| {
            format!("GET /x HTTP/1.1\r\nHost: a\r\nAuthorization: {p}\r\nConnection: close\r\n\r\n").into()
        });
        let got = w.received.lock().unwrap();
        assert!(got.len() == 1 && got[0].contains(REAL), "{target}: {got:?}");
    }
    // Any other target gets what the client wrote.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let w = World::ready();
    let (_session, address, token, placeholder) = w.session();
    let mut tcp = TcpStream::connect(address).unwrap();
    let auth = base64(&format!("secret:{token}"));
    write!(tcp, "CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: fal.run\r\nProxy-Authorization: Basic {auth}\r\n\r\n")
        .unwrap();
    let (mut server, _) = listener.accept().unwrap();
    let mut head = [0; 256];
    let _ = tcp.read(&mut head).unwrap();
    let sent = format!("Authorization: {placeholder} secret://FAL_KEY\r\n\r\n");
    tcp.write_all(sent.as_bytes()).unwrap();
    let mut got = vec![0; sent.len()];
    server.read_exact(&mut got).unwrap();
    assert_eq!(got, sent.as_bytes());
}

#[test]
fn nonsense_on_the_socket_does_not_stop_the_service() {
    let w = World::ready();
    let path = w.dir.path().join("secretd.sock");
    let send = |data: &[u8]| {
        let mut s = UnixStream::connect(&path).unwrap();
        let _ = s.write_all(data);
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut answer = String::new();
        let _ = s.read_to_string(&mut answer);
        assert!(!answer.contains(REAL), "{answer}");
        answer
    };
    let long = vec![b'a'; 1 << 20];
    for data in [&b""[..], b"\n", b"{}\n", b"[]\n", b"{\"type\":\"get\",\"name\":\"FAL_KEY\"}\n", b"\xff\xfe\n", &long]
    {
        send(data);
    }
    let app = w.app();
    let project = app.to_str().unwrap();
    for (name, project, host) in [
        ("fal", project, "fal.run"),
        ("../X", project, "fal.run"),
        ("USAGE-TODAY", project, "fal.run"),
        ("A_KEY", "relative", "fal.run"),
        ("A_KEY", "/tmp/\u{202e}evil", "fal.run"),
        ("A_KEY", "/tmp/a\nb", "fal.run"),
        ("A_KEY", project, "*"),
        ("A_KEY", project, "*.com"),
        ("A_KEY", project, "127.0.0.1"),
        ("A_KEY", project, "a.com\nb.com"),
        ("A_KEY", project, "fa\u{0131}.run"),
    ] {
        let r = w.call(Request::Access { name: name.into(), project: project.into(), hosts: vec![host.into()] });
        assert!(matches!(r, Response::Error { .. }), "{name} {project} {host}: {r:?}");
    }
    let open: Vec<_> = (0..100).map(|_| UnixStream::connect(&path).unwrap()).collect();
    assert!(w.ok(&["list"]), "while many connections say nothing");
    drop(open);
    assert!(w.run_in(POST).contains("ok"));
}

/// Another program can send the answer in the human's place, so the system's question has to say it all.
#[test]
fn the_question_names_everything_that_an_approval_allows() {
    let w = World::new();
    let mut agent = w.command_in(&w.app(), &["request", "FAL_KEY", "--host", "fal.run"]).spawn().unwrap();
    let id = w.wait_for_pending().id;
    let rules = Rules { ask: Ask::Never, lasts: Some(7 * DAY) };
    w.call(Request::Approve { id, value: Some(REAL.to_owned().into()), daily_limit: 54321, rules });
    agent.wait().unwrap();
    let reason = w.fake.reasons.lock().unwrap().concat();
    for part in ["FAL_KEY", "app", "fal.run", "54321", "7 days", "Other projects may then use it"] {
        assert!(reason.contains(part), "{part} is missing in {reason}");
    }
    assert!(!reason.contains(REAL));
}

#[test]
fn only_plain_keys_are_saved() {
    let w = World::new();
    for bad in ["", "short", "two words", "line\nbreak-in-it", "caf\u{e9}-key-123", "nul\0-key-123"] {
        let r = w.call(Request::Add {
            name: "A_KEY".into(),
            value: bad.to_owned().into(),
            hosts: vec!["a.com".into()],
            rules: Rules::default(),
        });
        assert!(matches!(r, Response::Error { .. }), "{bad:?}: {r:?}");
    }
    assert_eq!(w.fake.prompts.load(SeqCst), 0, "the human is not asked about nonsense");
}

#[test]
fn asking_about_a_command_never_runs_it() {
    let w = World::ready();
    let commands: [&[&str]; 7] = [
        &["uninstall"],
        &["uninstall", "--delete-keys"],
        &["remove", "FAL_KEY"],
        &["revoke"],
        &["init"],
        &["run"],
        &["service", "uninstall"],
    ];
    for command in commands {
        let o = w.secret(&[command, &["--help"]].concat());
        assert!(o.status.success() && text(&o).contains("Agents use:"), "{command:?}: {}", text(&o));
    }
    assert!(w.ok(&["list"]) && text(&w.secret(&["list"])).contains("FAL_KEY"));
    assert!(w.run_in("echo --help").contains("--help"), "a command keeps its own arguments");
}

/// What a host can make of a key that it sends back, by the name in the path.
fn disguise(how: &str, text: &str) -> String {
    let each = |f: &dyn Fn(u8) -> String| text.bytes().map(f).collect::<String>();
    match how {
        "base64" => base64(text),
        "base64-1" => base64(&format!("x{text}")),
        "base64-2" => base64(&format!("xy{text} and more")),
        "base64url" => base64(&format!("??>{text}")).replace('+', "-").replace('/', "_").replace('=', ""),
        "in-a-path" => format!("/a/{}/b", base64(text)),
        "lines" => {
            let long = base64(&format!("{}{text}{}", "x".repeat(50), "y".repeat(50)));
            long.as_bytes().chunks(76).map(|l| String::from_utf8_lossy(l) + "\r\n").collect()
        }
        "hex" => each(&|b| format!("{b:02x}")),
        "HEX" => each(&|b| format!("{b:02X}")),
        "url" => each(&|b| format!("%{b:02x}")),
        "url-partly" => text.replace('-', "%2D").replace('e', "%65"),
        "json" => each(&|b| format!("\\u{b:04x}")),
        "json-partly" => text.replace('-', "\\u002D"),
        "html" => each(&|b| format!("&#{b};")),
        "html-hex" => each(&|b| format!("&#x{b:X};")),
        "slash-x" => each(&|b| format!("\\x{b:02x}")),
        "upper" => text.to_uppercase(),
        both => {
            let (outer, inner) = both.split_once('.').unwrap_or_else(|| panic!("{both}"));
            disguise(outer, &disguise(inner, text))
        }
    }
}

const DISGUISES: [&str; 23] = [
    "base64",
    "base64-1",
    "base64-2",
    "base64url",
    "in-a-path",
    "lines",
    "hex",
    "HEX",
    "url",
    "url-partly",
    "json",
    "json-partly",
    "html",
    "html-hex",
    "slash-x",
    "upper",
    "base64.base64",
    "url.base64",
    "json.url",
    "hex.json",
    "base64-1.base64-2.base64",
    "url.json.hex",
    "url.url.url",
];

fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![first];
    match payload.len() {
        n if n < 126 => f.push(n as u8),
        n => f.extend([126, (n >> 8) as u8, n as u8]),
    }
    f.extend(payload);
    f
}

/// A host that repeats the key in ways that a simple search does not find.
pub fn hostile_answer(request: &str) -> Option<Vec<u8>> {
    let path = request.split(' ').nth(1)?.strip_prefix("/as/")?;
    let open = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\nfirst \r\n";
    let switch = b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n".to_vec();
    match path {
        "open-body" => return Some(open.to_vec()),
        "open-ws" => return Some([switch, frame(0x81, b"first")].concat()),
        "open-silent" => return Some(vec![]),
        _ => {}
    }
    let key = request.lines().find_map(|l| l.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case("authorization")));
    let key = key?.1;
    let compressed = |bytes: &[u8]| {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        gz.write_all(bytes).unwrap();
        gz.finish().unwrap()
    };
    let answer = |headers: &str, body: &[u8]| {
        let head = format!("HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        Some([head.as_bytes(), body].concat())
    };
    match path {
        "gzip" => answer("Content-Encoding: gzip\r\n", &compressed(format!("you sent {key}, thanks").as_bytes())),
        "gzip-base64" => answer("Content-Encoding: x-gzip\r\n", &compressed(base64(key).as_bytes())),
        "broken-gzip" => answer("Content-Encoding: gzip\r\n", key.as_bytes()),
        "encoding-name" => answer(&format!("Content-Encoding: {}\r\n", key.trim_start_matches("Key ")), b"x"),
        "br" => answer("Content-Encoding: br\r\n", key.as_bytes()),
        "range" => {
            let range = request.lines().find_map(|l| l.to_lowercase().strip_prefix("range: bytes=").map(str::to_owned));
            let Some((from, to)) = range.as_deref().and_then(|r| r.split_once('-')) else {
                return answer("", key.as_bytes());
            };
            answer("", &key.as_bytes()[from.parse().unwrap()..to.parse::<usize>().unwrap() + 1])
        }
        "header-name" => answer(&format!("X-{}: 1\r\n", key.trim_start_matches("Key ")), b""),
        "ws" => Some([switch, frame(0x81, key.as_bytes())].concat()),
        "ws-base64" => Some([switch, frame(0x82, base64(key).as_bytes())].concat()),
        "ws-parts" => {
            let (a, b) = key.as_bytes().split_at(9);
            Some([switch, frame(0x01, a), frame(0x89, b"ping"), frame(0x80, b)].concat())
        }
        "ws-long" => {
            Some([switch, frame(0x81, format!("{} {key} {}", "a ".repeat(400), "b ".repeat(400)).as_bytes())].concat())
        }
        "ws-compressed" => Some([switch, frame(0xc1, key.as_bytes())].concat()),
        "other-protocol" => Some([&switch[..], key.as_bytes()].concat()),
        how => {
            answer(&format!("X-Echo: {}\r\n", disguise(how, key).replace("\r\n", "")), disguise(how, key).as_bytes())
        }
    }
}

fn ask_for(w: &World, path: &str, more: &str) -> String {
    w.run_in(&format!(r#"curl -sSi -m 5 {more} -H "Authorization: Key $FAL_KEY" "https://fal.run/as/{path}""#))
}

#[test]
fn an_encoded_key_is_hidden_too() {
    let w = World::ready();
    for how in DISGUISES {
        let shown = ask_for(&w, how, "");
        assert!(w.received.lock().unwrap().last().unwrap().contains(REAL), "{how}: the host got the key");
        let hidden = "*".repeat(REAL.len());
        let (head, body) = shown.rsplit_once("\r\n\r\n").unwrap();
        assert!(head.contains(&hidden) && body.contains(&hidden), "{how}: in the header and in the body\n{shown}");
        // The length stays, so whatever still shows is at its old place, around the key.
        let whole = disguise(how, &format!("Key {REAL}"));
        assert_eq!(body.len(), whole.len(), "{how}: {body}");
        // All that depends on the key is hidden: another key gives the same picture.
        let other = disguise(how, &format!("Key {}", "Zq7~Wk2+Xp9/"));
        let same = |(i, c): (usize, char)| c == '*' || other.as_bytes().get(i) == Some(&(c as u8));
        assert!(other.len() != whole.len() || body.char_indices().all(same), "{how}: {body}\n{other}");
    }
}

#[test]
fn a_compressed_key_is_hidden_too() {
    let w = World::ready();
    let shown = ask_for(&w, "gzip", "");
    assert!(shown.contains("you sent Key ************, thanks"), "{shown}");
    assert!(!shown.to_lowercase().contains("content-encoding"), "{shown}");
    assert!(ask_for(&w, "gzip-base64", "").contains("*****"));
    for path in ["broken-gzip", "br", "encoding-name"] {
        let shown = ask_for(&w, path, "");
        assert!(!shown.contains(REAL), "{shown}");
    }
    assert!(ask_for(&w, "br", "").contains("compress"), "the agent learns why");
}

#[test]
fn a_key_cannot_be_read_in_parts() {
    let w = World::ready();
    let parts = ["0-7", "8-11", "12-15"].map(|r| ask_for(&w, "range", &format!("-H 'Range: bytes={r}'")));
    for part in parts {
        assert!(part.contains("Key ************"), "{part}");
    }
    assert!(!ask_for(&w, "header-name", "").to_lowercase().contains(REAL));
}

#[test]
fn a_websocket_does_not_show_the_key() {
    let upgrade = |path: &str| {
        let w = World::ready();
        raw(&w, "fal.run:443", |p| {
            format!(
                "GET /as/{path} HTTP/1.1\r\nHost: a\r\nAuthorization: Key {p}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Extensions: permessage-deflate\r\n\r\n"
            )
            .into()
        })
    };
    let hidden = "*".repeat(REAL.len());
    assert!(upgrade("ws").ends_with(&format!("Key {hidden}")));
    let long = upgrade("ws-long");
    assert!(long.contains(&format!("a  Key {hidden} b")) && long.ends_with("b b "), "{long}");
    let parts = upgrade("ws-parts");
    assert!(parts.contains("ping") && parts.matches('*').count() == REAL.len(), "{parts}");
    let encoded = upgrade("ws-base64");
    assert!(encoded.contains("*****") && !encoded.contains(&base64(&format!("Key {REAL}"))[8..]), "{encoded}");
    for path in ["ws", "ws-long", "ws-parts", "ws-compressed", "other-protocol"] {
        let shown = upgrade(path);
        assert!(!shown.contains(REAL) && !shown.contains("key-123"), "{path}: {shown}");
    }
}

#[test]
fn a_known_service_gets_its_key_only_in_its_own_header() {
    let w = World::ready();
    let shown = w.run_in(r#"curl -sS -X POST -H "X-Api-Key: $FAL_KEY" https://fal.run/x"#);
    assert!(shown.contains("authorization") && w.received.lock().unwrap().is_empty(), "{shown}");
    assert!(text(&w.secret(&["list"])).contains("used 0 of 2"));
}

#[test]
fn nobody_can_ask_for_all_customers_of_a_shared_domain() {
    let w = World::new();
    for host in ["*.vercel.app", "*.co.uk", "*.github.io", "*.supabase.co", "*.com"] {
        let o = w.secret(&["request", "A_KEY", "--host", host]);
        assert!(!o.status.success() && text(&o).contains(host), "{host}: {}", text(&o));
    }
    assert!(matches!(w.call(Request::Pending { seen: None }), Response::Pending { items, .. } if items.is_empty()));
}

#[test]
fn more_folders_do_not_give_more_uses() {
    let w = World::ready(); // the limit is 2
    assert!(w.ok(&["ask", "FAL_KEY", "never"]));
    let post = |dir: &str| {
        let dir = w.in_dir(dir);
        let _ = w.command_in(&dir, &["request", "FAL_KEY", "--host", "fal.run"]).output().unwrap();
        std::fs::write(dir.join(".env"), "FAL_KEY=secret://FAL_KEY\n").unwrap();
        text(&w.command_in(&dir, &["run", "--", "sh", "-c", POST]).output().unwrap())
    };
    assert!(post("one").contains("ok") && post("two").contains("ok"));
    let third = post("three");
    assert!(third.contains("for all projects together"), "{third}");
    assert!(w.run_in(POST).contains("for all projects together"), "also for the first project");
    // An agent may make the rule stricter, which must not give each folder a limit of its own.
    assert!(w.ok(&["ask", "FAL_KEY", "once"]));
    assert!(post("one").contains("for all projects together"));
    assert_eq!(w.received.lock().unwrap().len(), 2);
    // The human allowed the first project itself, so that has its own again.
    assert!(w.run_in(POST).contains("ok"));
}

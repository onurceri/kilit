//! A different key per file for the same variable, with `--env-file` and `request --as`.

use super::*;
use kilit_protocol::history::{Filter, Happened};

const STAGING: &str = "staging-key-456";
const SEND: &str = r#"curl -sSf -H "Authorization: Key $FAL_KEY" https://fal.run/x"#;

fn write(w: &World, file: &str, text: &str) {
    std::fs::write(w.app().join(file), text).unwrap();
}

fn read(w: &World, file: &str) -> String {
    std::fs::read_to_string(w.app().join(file)).unwrap()
}

/// Saves another key that the project may use.
fn put(w: &World, name: &str, value: &str) {
    let project = w.app().canonicalize().unwrap().to_str().unwrap().to_owned();
    let mut entry = Entry::new(value.to_owned().into(), Default::default());
    entry.grant(&project, &["*.fal.run".into(), "fal.run".into()], 20);
    w.fake.put(name, &entry).unwrap();
}

/// `.env.local` names FAL_KEY, and `.env.staging` another key for the same variable.
fn two_keys() -> World {
    let w = World::ready_for("fal.run");
    put(&w, "FAL_STAGING", STAGING);
    write(&w, ".env.staging", "FAL_KEY=secret://FAL_STAGING\n");
    w
}

/// Runs the command and tells which key the server got.
fn sent(w: &World, flags: &[&str]) -> String {
    let o = w.secret(&[&["run"], flags, &["--", "sh", "-c", SEND]].concat());
    assert!(o.status.success(), "{}", text(&o));
    let got = w.received.lock().unwrap().pop().unwrap();
    let key = got.split("authorization: key ").nth(1).unwrap().split('\r').next().unwrap();
    key.to_owned()
}

/// What the command sees of the variable.
fn seen(w: &World, flags: &[&str]) -> String {
    let script = r#"echo "${FAL_KEY:-unset}""#;
    let mut c = w.command_in(&w.app(), &[&["run"], flags, &["--", "sh", "-c", script]].concat());
    let o = c.env_remove("FAL_KEY").output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    text(&o).trim().to_owned()
}

#[test]
fn each_file_can_name_another_key_for_a_variable() {
    let w = two_keys();
    assert_eq!(sent(&w, &[]), REAL);
    assert_eq!(sent(&w, &["--env-file", ".env.staging"]), STAGING);
    assert_eq!(sent(&w, &["--env-file=.env.staging"]), STAGING);
}

#[test]
fn only_the_named_files_are_read_and_a_later_one_wins() {
    let w = two_keys();
    write(&w, ".env", "FAL_KEY=secret://FAL_KEY\n");
    write(&w, "other", "PORT=1\n");
    write(&w, "plain", "FAL_KEY=plain\n");
    assert_eq!(seen(&w, &["--env-file", "other"]), "unset", "the default files are not read");
    assert_eq!(sent(&w, &["--env-file", ".env.local", "--env-file", ".env.staging"]), STAGING);
    assert_eq!(sent(&w, &["--env-file", ".env.staging", "--env-file", ".env.local"]), REAL);
    assert_eq!(seen(&w, &["--env-file", ".env.staging", "--env-file", "plain"]), "unset", "a value cancels");
}

#[test]
fn a_named_file_must_exist() {
    let w = World::ready();
    for args in [
        &["run", "--env-file", ".env.local", "--env-file", "nothing", "--", "touch", "started"][..],
        &["list", "--env-file", "nothing"],
    ] {
        let o = w.secret(args);
        assert!(!o.status.success() && text(&o).contains("nothing:"), "{}", text(&o));
    }
    assert!(!w.app().join("started").exists());
    // The default files may be missing.
    std::fs::remove_file(w.app().join(".env.local")).unwrap();
    assert!(w.secret(&["run", "--", "true"]).status.success());
}

#[test]
fn flags_after_the_command_are_its_own() {
    let w = World::ready();
    let echo = ["sh", "-c", r#"echo "$@""#, "x", "--env-file=none", "--env-file", "none", "--help", "--"];
    for flags in [&["run"][..], &["run", "--"], &["run", "--env-file", ".env.local"]] {
        let o = w.secret(&[flags, &echo].concat());
        assert_eq!(text(&o), "--env-file=none --env-file none --help --\n");
    }
    assert!(text(&w.secret(&["run", "--env-file", ".env.local", "--help"])).contains("run a command"));
    for (args, say) in [
        (&["run", "--env-file"][..], "--env-file needs a value"),
        (&["run", "--env-file=", "true"], "--env-file needs a value"),
        (&["run", "--env-file", "--", "true"], "--env-file needs a value"),
        (&["run", "--env", "x", "true"], "unknown option --env"),
        (&["list", "--env-file"], "--env-file needs a value"),
        (&["request", "FAL_KEY", "--host", "fal.run", "--as"], "--as needs a value"),
        (&["request", "FAL_KEY", "--hots", "fal.run"], "unknown argument --hots"),
        (&["request", "FAL_KEY", "--host", "fal.run", "--env-file", "a", "--env-file", "b"], "usage:"),
    ] {
        let o = w.secret(args);
        assert!(!o.status.success() && text(&o).contains(say), "{args:?}: {}", text(&o));
    }
}

#[test]
fn request_writes_the_variable_into_the_named_file() {
    let w = two_keys();
    let o = w.secret(&["request", "FAL_STAGING", "--as", "fal_key", "--env-file=my env", "--host", "fal.run"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        read(&w, "my env"),
        format!(
            "# secret:// values only work through: {COMMAND} run --env-file 'my env' -- YOUR_COMMAND\n\
             fal_key=secret://FAL_STAGING\n"
        )
    );
    let told = format!(
        "FAL_STAGING is ready and referenced as fal_key in my env. Start the app with: \
         {COMMAND} run --env-file 'my env' -- <command>\n"
    );
    assert_eq!(String::from_utf8_lossy(&o.stdout), told);
    // Asking again changes nothing.
    assert!(
        w.secret(&["request", "FAL_STAGING", "--env-file", "my env", "--as=fal_key", "--host=fal.run"])
            .status
            .success()
    );
    assert_eq!(read(&w, "my env").lines().count(), 2);
    // Without --env-file it is .env.local.
    let o = w.secret(&["request", "FAL_STAGING", "--as", "OTHER", "--host", "fal.run"]);
    assert!(text(&o).contains(&format!("in .env.local. Start the app with: {COMMAND} run -- ")), "{}", text(&o));
    assert!(read(&w, ".env.local").ends_with("OTHER=secret://FAL_STAGING\n"));
}

#[test]
fn request_does_not_overwrite_and_does_not_ask_first() {
    let w = World::new(); // every request would have to ask
    write(&w, ".env.staging", "FAL_KEY=secret://FAL_KEY\nFAL_KEY=sk-a-real-one\n");
    let ask = |rest: &[&str]| w.secret(&[&["request", "FAL_STAGING", "--host", "fal.run"], rest].concat());
    let o = ask(&["--as", "FAL_KEY", "--env-file", ".env.staging"]);
    assert!(!o.status.success() && text(&o).contains("replace that line with FAL_KEY=secret://FAL_STAGING"));
    assert!(!text(&o).contains("sk-a-real-one"), "{}", text(&o));
    assert!(read(&w, ".env.staging").ends_with("sk-a-real-one\n"));
    for (rest, say) in [
        (&["--as", "A B"][..], "invalid variable name"),
        (&["--as", "A=B"], "invalid variable name"),
        (&["--as", "A\nB"], "invalid variable name"),
        (&["--env-file", "no/such/.env"], "no such folder"),
    ] {
        let o = ask(rest);
        assert!(!o.status.success() && text(&o).contains(say), "{rest:?}: {}", text(&o));
    }
    let Response::Pending { items, .. } = w.call(Request::Pending { seen: None }) else { panic!() };
    assert!(items.is_empty() && w.fake.prompts.load(SeqCst) == 0);
}

#[test]
fn missing_access_names_the_command_that_fits_the_files() {
    let w = World::ready();
    write(&w, ".env.staging", "FAL_KEY=secret://FAL_STAGING\n");
    write(&w, "my env", "OTHER_KEY=secret://OTHER_KEY\n");
    let flags = ["--env-file", ".env.staging", "--env-file", "my env"];
    let staging = format!("{COMMAND} request FAL_STAGING --as FAL_KEY --env-file .env.staging --host HOST");
    let other = format!("{COMMAND} request OTHER_KEY --env-file 'my env' --host HOST");

    let o = w.secret(&[&["list"][..], &flags].concat());
    let list = text(&o);
    assert!(list.contains(&format!("FAL_STAGING  no access  run: {staging}\n")), "{list}");
    assert!(list.contains(&format!("OTHER_KEY  no access  run: {other}\n")), "{list}");

    let o = w.secret(&[&["run"][..], &flags, &["--", "true"]].concat());
    let want = format!("this project has no access to \"FAL_STAGING\"; run: {staging}");
    assert!(!o.status.success() && text(&o).contains(&want), "{}", text(&o));
    let Response::History(found) = w.call(Request::History { filter: Filter::default(), limit: 10 }) else { panic!() };
    assert!(found.events.iter().any(|e| e.what == Happened::Blocked && e.name == "FAL_STAGING"));

    // Another variable than the name, in a default file.
    write(&w, ".env", "STAGING=secret://FAL_STAGING\n");
    std::fs::remove_file(w.app().join(".env.local")).unwrap();
    let o = w.secret(&["run", "--", "true"]);
    let want = format!("run: {COMMAND} request FAL_STAGING --as STAGING --host HOST");
    assert!(text(&o).contains(&want), "{}", text(&o));
}

#[test]
fn a_reference_to_a_key_that_is_not_selected_is_refused() {
    let w = two_keys();
    // As an app does that reads .env.local although the run selected another file.
    for value in ["secret://FAL_KEY", "$FAL_KEY secret://FAL_KEY"] {
        let script = format!(r#"curl -sSi -H "Authorization: Key {value}" https://fal.run/x"#);
        let o = w.secret(&["run", "--env-file", ".env.staging", "--", "sh", "-c", &script]);
        let out = text(&o);
        assert!(out.contains("403") && out.contains("FAL_KEY is not selected in this run"), "{out}");
        assert!(!out.contains(REAL) && !out.contains(STAGING), "{out}");
    }
    assert!(w.received.lock().unwrap().is_empty());
    // Other headers get no key, so there is nothing to refuse.
    let script = r#"curl -sSf -H "User-Agent: secret://FAL_KEY" https://fal.run/x"#;
    assert!(w.secret(&["run", "--env-file", ".env.staging", "--", "sh", "-c", script]).status.success());
    assert!(w.received.lock().unwrap()[0].contains("user-agent: secret://fal_key"));
}

#[test]
fn access_that_expires_during_a_run_leads_to_the_command_that_fits_the_files() {
    let w = two_keys();
    let mut entry = w.fake.get("FAL_STAGING").unwrap().unwrap();
    entry.grants.values_mut().next().unwrap().expires = Some(now() + 3);
    w.fake.put("FAL_STAGING", &entry).unwrap();

    let script = r#"c() { curl -sS -X POST -H "Authorization: Key $FAL_KEY" https://fal.run/x; }; c; sleep 3.2; c"#;
    let flags = ["--env-file", ".env.staging"];
    let o = w.secret(&[&["run"][..], &flags, &["--", "sh", "-c", script]].concat());
    let out = text(&o);
    assert!(out.contains("ok") && out.contains("access to FAL_STAGING expired"), "{out}");
    assert!(out.contains(&format!("`{COMMAND} list`")) && out.contains("HOST is fal.run"), "{out}");
    // Following a plain request would make ordinary runs select this key too.
    assert!(!out.contains(&format!("{COMMAND} request")), "{out}");
    assert_eq!(w.received.lock().unwrap().len(), 1);

    let list = text(&w.secret(&[&["list"][..], &flags].concat()));
    let want = format!("run: {COMMAND} request FAL_STAGING --as FAL_KEY --env-file .env.staging --host HOST\n");
    assert!(list.contains(&want), "{list}");
}

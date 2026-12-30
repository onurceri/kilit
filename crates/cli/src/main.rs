//! `kilit` lets coding agents use API keys without seeing them. It is a thin
//! client: every decision is made by `secretd`.

mod add;
mod approve;
mod clipboard;
mod envfile;
mod history;
mod hook;
mod run;
mod service;
mod setup;
mod uninstall;

use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::{Ask, OverviewItem, Request, Response, Rules, left, parse_lasts, span};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// `$` stands for the command.
const USAGE: &str = r#"$ lets coding agents use API keys without seeing them.

Agents use:
  $ list                              show what this project can use
  $ request NAME --host HOST[,HOST]   ask the human for access to a key
  $ request NAME --replace            ask the human for a new key when the saved one fails
  $ run -- COMMAND [ARGS]             run a command that can use this project's keys

For another key per environment or project, under the same variable:
  $ request NAME --as VARIABLE --env-file FILE --host HOST
                                      write VARIABLE=secret://NAME to FILE
  $ run --env-file FILE -- COMMAND    read only FILE; may be repeated, a later one wins
  $ list --env-file FILE              show what such a run would use

You use:
  $ setup                             teach the agents on this computer to use it
  $ approve                           answer waiting requests in this terminal
  $ add PROVIDER                      save a key before an agent asks, for example: add fal
  $ add NAME --host HOST[,HOST]       the same for a service that is not known
  $ keys                              show every saved key and who may use it
  $ history                           show when keys were used, and by what; also on, off, clear
  $ limit NAME NUMBER                 change this project's daily limit
  $ ask NAME once|every-run|never     when to ask you; even never asks about new hosts
  $ expire NAME 8h|7d|never           how long your approval of a key lasts
  $ revoke NAME                       take this project's access to a key away
  $ remove NAME                       delete a saved key
  $ init                              add the instructions to this repository
  $ service install                   start the background service, also after a restart
  $ uninstall                         remove everything; asks before deleting saved keys

No command prints a key. Example:
  $ request FAL_KEY --host "*.fal.run"
  $ run -- npm run dev
  $ request FAL_STAGING --as FAL_KEY --env-file .env.staging --host fal.run
  $ run --env-file .env.staging -- npm run dev
"#;

const HELP: [&str; 2] = ["-h", "--help"];

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    // Before anything else, so that asking about a command never runs it.
    let help = match args.as_slice() {
        ["run", rest @ ..] => env_files(rest).is_ok_and(|(_, c)| c.first().is_some_and(|a| HELP.contains(a))),
        all => all.iter().any(|a| HELP.contains(a)),
    };
    if help || args == ["help"] {
        print!("{}", USAGE.replace('$', COMMAND));
        return ExitCode::SUCCESS;
    }
    let result = match args.as_slice() {
        ["list", rest @ ..] => list(rest),
        // Agents like to repeat the hosts, which stay the same anyway.
        ["request", name, rest @ ..] if rest.contains(&"--replace") => replace(name),
        ["request", name, rest @ ..] => request(name, rest),
        ["run", rest @ ..] => run(rest),
        ["setup"] => setup::setup(),
        ["init"] => setup::init(),
        ["add", what, rest @ ..] => add::add(what, rest),
        ["keys"] => keys(),
        ["history", rest @ ..] => history::history(rest),
        ["limit", name, number] => limit(name, number),
        ["ask", name, when] => ask(name, when),
        ["expire", name, after] => expire(name, after),
        ["revoke", name] => revoke(name),
        ["remove", name] => remove(name),
        ["approve"] => approve::approve(),
        // Called by the Claude Code plugin, so not in the usage.
        ["hook"] => hook::hook(),
        ["service", "install"] => service::install(),
        ["uninstall"] => uninstall::uninstall(None),
        ["uninstall", "--delete-keys"] => uninstall::uninstall(Some(true)),
        ["uninstall", "--keep-keys"] => uninstall::uninstall(Some(false)),
        // The part of `uninstall` that needs root on macOS and Linux.
        #[cfg(unix)]
        ["service", "uninstall", keys @ ("--delete-keys" | "--keep-keys")] => {
            service::uninstall(*keys == "--delete-keys")
        }
        ["-V" | "--version"] => {
            println!("{NAME} {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        _ => print_usage(),
    };
    result.unwrap_or_else(|message| {
        eprintln!("{COMMAND}: {message}");
        ExitCode::FAILURE
    })
}

fn print_usage() -> Result<ExitCode> {
    eprint!("{}", USAGE.replace('$', COMMAND));
    Ok(ExitCode::from(2))
}

/// Takes `FLAG VALUE` or `FLAG=VALUE` off the front of the arguments, if it is there.
fn option<'a>(args: &mut &[&'a str], flag: &str) -> Result<Option<&'a str>> {
    let Some((&first, mut rest)) = args.split_first() else { return Ok(None) };
    let value = if first == flag {
        match rest.split_first() {
            // Another flag is not a value.
            Some((&value, after)) if !value.starts_with('-') => {
                rest = after;
                value
            }
            _ => "",
        }
    } else {
        match first.strip_prefix(flag).and_then(|v| v.strip_prefix('=')) {
            Some(value) => value,
            None => return Ok(None),
        }
    };
    if value.is_empty() {
        return Err(format!("{flag} needs a value"));
    }
    *args = rest;
    Ok(Some(value))
}

/// Takes the leading `--env-file` flags off. What follows is not ours.
fn env_files<'a, 'b>(mut args: &'b [&'a str]) -> Result<(Vec<&'a str>, &'b [&'a str])> {
    let mut files = Vec::new();
    while let Some(file) = option(&mut args, "--env-file")? {
        files.push(file);
    }
    Ok((files, args))
}

fn run(args: &[&str]) -> Result<ExitCode> {
    let (files, rest) = env_files(args)?;
    let command = match rest {
        ["--", command @ ..] => command,
        [first, ..] if first.starts_with('-') => {
            return Err(format!("unknown option {first}; put -- before the command"));
        }
        command => command,
    };
    if command.is_empty() {
        return print_usage();
    }
    run::run(&files, command)
}

fn request(name: &str, mut rest: &[&str]) -> Result<ExitCode> {
    let usage = || {
        format!(
            "usage: {COMMAND} request NAME [--as VARIABLE] [--env-file FILE] --host HOST, for example \
             --host \"*.fal.run\", or {COMMAND} request NAME --replace for a new key at the same hosts"
        )
    };
    let (mut hosts, mut variable, mut file) = (None, None, None);
    while let Some(&next) = rest.first() {
        let again = if let Some(value) = option(&mut rest, "--host")? {
            hosts.replace(value).is_some()
        } else if let Some(value) = option(&mut rest, "--as")? {
            variable.replace(value).is_some()
        } else if let Some(value) = option(&mut rest, "--env-file")? {
            file.replace(value).is_some()
        } else {
            return Err(format!("unknown argument {next}; {}", usage()));
        };
        if again {
            return Err(usage());
        }
    }
    let hosts = split_hosts(hosts.unwrap_or_default());
    if hosts.is_empty() || name.starts_with('-') {
        return Err(usage());
    }
    if let Some(v) = variable.filter(|v| !envfile::valid_variable(v)) {
        return Err(format!("invalid variable name {v:?}; use letters, digits and _, not starting with a digit"));
    }
    let variable = variable.unwrap_or(name);
    let target = file.unwrap_or(envfile::DEFAULT);
    let access = Request::Access { name: name.into(), project: project_root()?, hosts };
    // Find problems with the file before bothering the human.
    envfile::check(target, variable, name)?;
    ask_human(&access, || {
        envfile::add(target, variable, name)?;
        let under = if variable == name { String::new() } else { format!(" as {variable}") };
        let flag = file.map_or(String::new(), |f| format!(" --env-file {}", envfile::quoted(f)));
        println!(
            "{name} is ready and referenced{under} in {target}. Start the app with: {COMMAND} run{flag} -- <command>"
        );
        Ok(())
    })
}

/// Asks for a new value. The project keeps its access.
fn replace(name: &str) -> Result<ExitCode> {
    ask_human(&Request::Replace { name: name.into(), project: project_root()? }, || {
        println!(
            "The human entered a new key for {name}. It goes to the same hosts as before. \
             Commands that already run use it too, so just try again."
        );
        Ok(())
    })
}

fn ask_human(request: &Request, ready: impl FnOnce() -> Result<()>) -> Result<ExitCode> {
    // Without the service there is nobody to wait for.
    if kilit_client::is_running() {
        eprintln!(
            "Waiting for the human, who answers in the {NAME} window or with `{COMMAND} approve` in another terminal."
        );
    }
    match kilit_client::call(request)? {
        Response::Ready => ready().map(|_| ExitCode::SUCCESS),
        Response::Waiting => {
            println!(
                "Still waiting. Ask the human to answer the {NAME} window, or `{COMMAND} approve` in another terminal, \
                 then run the same `{COMMAND} request` again."
            );
            Ok(ExitCode::from(75)) // EX_TEMPFAIL
        }
        Response::Denied => Err("the human declined; do not ask again without checking with them".into()),
        other => Err(kilit_client::unexpected(other)),
    }
}

/// What follows `--host`.
fn hosts(rest: &[&str]) -> Vec<String> {
    let hosts = match rest {
        ["--host", hosts] => *hosts,
        [flag] => flag.strip_prefix("--host=").unwrap_or_default(),
        _ => "",
    };
    split_hosts(hosts)
}

fn split_hosts(hosts: &str) -> Vec<String> {
    hosts.split(',').map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect()
}

fn list(args: &[&str]) -> Result<ExitCode> {
    let (files, rest) = env_files(args)?;
    if !rest.is_empty() {
        return print_usage();
    }
    // Before anything is printed, because a named file may be missing.
    let refs = envfile::refs(&files)?;
    let items = match kilit_client::call(&Request::List { project: project_root()? })? {
        Response::Granted { items } => items,
        other => return Err(kilit_client::unexpected(other)),
    };
    for i in &items {
        let mut line =
            format!("{}  ready  {}", i.name, usage(&i.hosts, i.used_today, i.used_by_all, i.daily_limit, i.expires));
        if i.rules.ask == Ask::EveryRun {
            line += "  asks the human before every run";
        }
        println!("{line}");
    }
    let missing = envfile::missing(&refs, &items, !files.is_empty());
    for (name, command) in &missing {
        println!("{name}  no access  run: {command} --host HOST");
    }
    if items.is_empty() && missing.is_empty() {
        println!("This project has no secrets yet. Ask for one with: {COMMAND} request NAME --host HOST");
    }
    Ok(ExitCode::SUCCESS)
}

fn usage(hosts: &[String], used: u32, by_all: Option<u32>, limit: u32, expires: Option<u64>) -> String {
    let ends = expires.map_or(String::new(), |at| format!("  expires in {}", left(at)));
    let used = match by_all {
        Some(all) => format!("used {all} of {limit} today in all projects, {used} here"),
        None => format!("used {used} of {limit} today"),
    };
    format!("{}  {used}{ends}", hosts.join(","))
}

fn describe(rules: &Rules) -> String {
    let ask = match rules.ask {
        Ask::EveryRun => "asks before every run",
        Ask::Once => "asks once per project",
        Ask::Never => "asks only about new hosts",
    };
    match rules.lasts {
        Some(s) => format!("{ask}, access lasts {}", span(s)),
        None => ask.into(),
    }
}

fn overview() -> Result<Vec<OverviewItem>> {
    let mut answer = kilit_client::call(&Request::Overview)?;
    if matches!(answer, Response::Overview { locked: true, .. }) {
        match kilit_client::call(&Request::Unlock)? {
            Response::Done => answer = kilit_client::call(&Request::Overview)?,
            other => return Err(kilit_client::unexpected(other)),
        }
    }
    match answer {
        Response::Overview { items, locked: false } => Ok(items),
        other => Err(kilit_client::unexpected(other)),
    }
}

fn keys() -> Result<ExitCode> {
    let items = overview()?;
    if items.is_empty() {
        println!("No keys are saved yet. Agents ask for them with: {COMMAND} request NAME --host HOST");
    }
    for item in items {
        println!("{}  {}", item.name, describe(&item.rules));
        if item.projects.is_empty() {
            println!("  no project may use it");
        }
        for p in item.projects {
            println!("  {}  {}", p.project, usage(&p.hosts, p.used_today, p.used_by_all, p.daily_limit, p.expires));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn limit(name: &str, number: &str) -> Result<ExitCode> {
    let daily_limit = number.parse().map_err(|_| "the limit must be a whole number")?;
    let done = format!("{name} can now be used {daily_limit}× a day in this project.");
    change(&Request::Limit { name: name.into(), project: project_root()?, daily_limit }, &done)
}

fn ask(name: &str, when: &str) -> Result<ExitCode> {
    let ask = match when {
        "every-run" => Ask::EveryRun,
        "once" => Ask::Once,
        "never" => Ask::Never,
        _ => return Err("choose once, every-run or never".into()),
    };
    change_rules(name, |rules| rules.ask = ask)
}

fn expire(name: &str, after: &str) -> Result<ExitCode> {
    let lasts = parse_lasts(after).ok_or("give a time from 1h to 365d, such as 8h or 7d, or never")?;
    change_rules(name, |rules| rules.lasts = lasts)
}

fn rules_of(name: &str) -> Result<Rules> {
    let item = overview()?.into_iter().find(|i| i.name == name);
    item.map(|i| i.rules).ok_or_else(|| format!("{name} is not saved"))
}

fn change_rules(name: &str, edit: impl FnOnce(&mut Rules)) -> Result<ExitCode> {
    let mut rules = rules_of(name)?;
    edit(&mut rules);
    change(&Request::Rules { name: name.into(), rules }, &format!("{name} now {}.", describe(&rules)))
}

fn revoke(name: &str) -> Result<ExitCode> {
    let mut done = format!("This project can no longer use {name}.");
    if rules_of(name)?.ask == Ask::Never {
        done += " It asks once per project again.";
    }
    change(&Request::Revoke { name: name.into(), project: project_root()? }, &done)
}

fn remove(name: &str) -> Result<ExitCode> {
    change(&Request::Remove { name: name.into() }, &format!("{name} was deleted."))
}

fn change(request: &Request, done: &str) -> Result<ExitCode> {
    match kilit_client::with_terminal_prompt(|| kilit_client::call(request))? {
        Response::Done => {
            println!("{done}");
            Ok(ExitCode::SUCCESS)
        }
        Response::Denied => Err("the human did not approve".into()),
        other => Err(kilit_client::unexpected(other)),
    }
}

/// The enclosing git repository, or the current directory.
fn project_root() -> Result<String> {
    project_of(Path::new("."))
}

/// The project that a folder belongs to.
fn project_of(folder: &Path) -> Result<String> {
    let cwd = folder.canonicalize().map_err(|e| e.to_string())?;
    let root: PathBuf = cwd.ancestors().find(|d| d.join(".git").exists()).unwrap_or(&cwd).into();
    let root = root.into_os_string().into_string().map_err(|_| "the project path is not valid UTF-8")?;
    // Windows adds this prefix when it resolves a path.
    Ok(root.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(root))
}

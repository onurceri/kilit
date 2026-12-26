//! `history`: when keys were asked for and used.

use crate::{Result, change, project_of};
use kilit_client::time;
use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::history::{Event, Filter, Happened, History, Project, TOOLS};
use kilit_protocol::{Request, Response, now, parse_lasts};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "[--key NAME] [--project FOLDER] [--tool TOOL] [--day today|yesterday|2026-12-25] [--since 8h|7d] \
                     [--only used|blocked|requested|approved|declined|revoked] [--last NUMBER]";

/// What is written down and how to stop it.
pub fn about() -> String {
    format!(
        "{NAME} keeps a history on this computer only: when a key was asked for, allowed, used or blocked, for which \
         project folder, by which agent and for which host. No keys, addresses of pages or contents. It ends after 30 \
         days or 10000 events. See it with: {COMMAND} history. Stop it with: {COMMAND} history off"
    )
}

pub fn history(args: &[&str]) -> Result<ExitCode> {
    match args {
        ["off"] => {
            return change(
                &Request::KeepHistory { on: false },
                &format!(
                    "Nothing new is written down. What is there is still deleted after 30 days. Delete it now with: \
                     {COMMAND} history clear"
                ),
            );
        }
        ["on"] => return change(&Request::KeepHistory { on: true }, "The history goes on from now."),
        ["clear"] => {
            return change(&Request::ClearHistory, "The history was deleted. Keys, access and today's counts stay.");
        }
        _ => {}
    }
    let (filter, limit) = parse(args)?;
    match kilit_client::call(&Request::History { filter: filter.clone(), limit })? {
        Response::History(found) => print!("{}", show(&found, filter != Filter::default())),
        other => return Err(kilit_client::unexpected(other)),
    }
    Ok(ExitCode::SUCCESS)
}

fn parse(args: &[&str]) -> Result<(Filter, u32)> {
    let usage = || format!("usage: {COMMAND} history {USAGE}\n       {COMMAND} history on|off|clear");
    let (mut filter, mut limit) = (Filter::default(), 50);
    for pair in args.chunks(2) {
        let [option, value] = pair else { return Err(usage()) };
        let text = || Some((*value).to_owned());
        match *option {
            "--key" => filter.name = text(),
            "--project" => filter.project = Some(project(value)),
            "--tool" => filter.tool = Some(tool(value)?),
            "--day" => {
                let (from, until) = time::day(value).ok_or("give today, yesterday or a date like 2026-12-25")?;
                (filter.from, filter.until) = (Some(filter.from.unwrap_or(0).max(from)), Some(until));
            }
            "--since" => {
                let ago = parse_lasts(value).flatten().ok_or("give a time from 1h to 365d, such as 8h or 7d")?;
                filter.from = Some(filter.from.unwrap_or(0).max(now().saturating_sub(ago)));
            }
            "--only" => {
                let what = Happened::ALL.iter().find(|(_, word)| word == value);
                filter.what = Some(what.ok_or_else(usage)?.0);
            }
            "--last" => limit = value.parse().map_err(|_| usage())?,
            _ => return Err(usage()),
        }
    }
    Ok((filter, limit))
}

/// A folder that exists stands for the project that it belongs to, as when a key is asked
/// for. Anything else is a label or an id.
fn project(text: &str) -> String {
    let is_path = text.contains(['/', '\\']) || text == "." || text == "..";
    match project_of(Path::new(text)) {
        Ok(path) if is_path => Project::of(&path).id,
        _ => text.into(),
    }
}

fn tool(text: &str) -> Result<String> {
    if text.eq_ignore_ascii_case("unknown") {
        return Ok(String::new());
    }
    let known = TOOLS.iter().find(|(short, name)| short.eq_ignore_ascii_case(text) || name.eq_ignore_ascii_case(text));
    known.map(|(_, name)| (*name).to_owned()).ok_or_else(|| {
        let names: Vec<_> = TOOLS.iter().map(|(short, _)| *short).collect();
        format!("choose one of these tools: {}, unknown", names.join(", "))
    })
}

fn show(found: &History, filtered: bool) -> String {
    let labels: BTreeSet<_> = found.events.iter().map(|e| &e.project).collect();
    let line = |e: &Event| {
        // The id only where the name alone would not say which folder it is.
        let twice = labels.iter().filter(|p| p.label == e.project.label).count() > 1;
        let project = if twice { format!("{} ({})", e.project.label, e.project.id) } else { e.project.label.clone() };
        let why = e.reason.map_or(String::new(), |r| format!("  {}", r.words()));
        let hosts = if e.hosts.is_empty() { "-".into() } else { e.hosts.join(",") };
        let tool = e.tool.as_deref().unwrap_or("Unknown");
        format!("{}  {:<9}  {}  {project}  {tool}  {hosts}{why}\n", time::local(e.time), e.what.word(), e.name)
    };
    let mut text: String = found.events.iter().map(line).collect();
    if found.kept == 0 {
        text += "Nothing has happened yet that the history could show.\n";
    } else if found.events.is_empty() && filtered && found.counts.is_empty() {
        text += "Nothing matches. Leave an option out to see more.\n";
    } else {
        let total: u32 = found.counts.values().sum();
        if (found.events.len() as u32) < total {
            text += &format!("The latest {} of {total}. See more with: --last {total}\n", found.events.len());
        }
        let count = |what| found.counts.get(&what).copied().unwrap_or(0);
        let others = Happened::ALL.iter().filter(|(what, _)| *what != Happened::Used && count(*what) > 0);
        let others: Vec<_> = others.map(|(what, word)| format!("{} {word}", count(*what))).collect();
        text += &format!("\nUsed {}", times(count(Happened::Used)));
        text +=
            &if others.is_empty() { ".\n".into() } else { format!(". Not counted as use: {}.\n", others.join(", ")) };
    }
    text += &format!(
        "Known since {}. The tool is a guess, and a program reports its own project.\n",
        time::local(found.since)
    );
    if let Some(pause) = found.pause {
        text += &match pause.until {
            Some(until) => format!("It was off from {} to {}.\n", time::local(pause.from), time::local(until)),
            None => format!("It is off since {}. Turn it on with: {COMMAND} history on\n", time::local(pause.from)),
        };
    }
    if found.incomplete {
        text += "Some events may be missing, because the history could not be written or read completely.\n";
    }
    text
}

fn times(n: u32) -> String {
    if n == 1 { "once".into() } else { format!("{n} times") }
}

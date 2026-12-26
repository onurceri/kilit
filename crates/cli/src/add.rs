//! `add`: the human saves a key in a terminal.

use crate::approve::room;
use crate::clipboard::{Pasted, forgotten};
use crate::{Result, hosts};
use kilit_protocol::brand::COMMAND;
use kilit_protocol::{Request, Response, Rules};
use kilit_providers::{ALL, Hosts, Provider, concern};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use std::io::{IsTerminal, Write, stderr, stdin};
use std::process::ExitCode;
use zeroize::{Zeroize, Zeroizing};

pub fn add(what: &str, rest: &[&str]) -> Result<ExitCode> {
    let provider = Provider::by_id(&what.to_lowercase());
    let mut hosts = hosts(rest);
    if let (Some(Provider { hosts: Hosts::Shared(_, usual), .. }), true) = (provider, rest.is_empty()) {
        hosts = usual.iter().map(|h| h.to_string()).collect();
    }
    if hosts.is_empty() {
        return Err(match provider {
            Some(Provider { id, hosts: Hosts::Own(_, example), .. }) => {
                format!("give the address of your own: {COMMAND} add {id} --host {example}")
            }
            _ => {
                let known: Vec<_> = ALL.iter().map(|p| p.id).collect();
                format!("usage: {COMMAND} add NAME --host HOST, or {COMMAND} add with one of: {}", known.join(", "))
            }
        });
    }
    if !stdin().is_terminal() || !stderr().is_terminal() {
        return Err(format!("`{COMMAND} add` is for the human, in their own terminal"));
    }
    let name = provider.map_or(what, |p| p.key).to_owned();
    if let Some(p) = provider {
        eprintln!("Get a key at {}", p.page);
    }
    kilit_client::protect_memory();
    let (value, pasted) = hidden(&format!("Paste the key for {} (hidden): ", hosts.join(", ")))?;
    if let Some(concern) = concern(&value, &hosts) {
        eprintln!("{concern}");
    }
    eprintln!("Confirm that it is you.");
    let request = Request::Add { name: name.clone(), value: value.clone(), hosts, rules: Rules::default() };
    match kilit_client::with_terminal_prompt(|| kilit_client::call(&request))? {
        Response::Done => {
            let about = forgotten(pasted, &value);
            println!("{name} is saved. A project still has to ask before it can use it.{about}");
            Ok(ExitCode::SUCCESS)
        }
        Response::Denied => Err("not confirmed, so nothing was saved".into()),
        other => Err(kilit_client::unexpected(other)),
    }
}

/// Reads a line without showing it.
fn hidden(prompt: &str) -> Result<(Zeroizing<String>, Option<Pasted>)> {
    eprint!("{prompt}");
    let _ = stderr().flush();
    enable_raw_mode().map_err(|e| e.to_string())?;
    let _ = execute!(stderr(), EnableBracketedPaste);
    let line = read_line();
    let _ = execute!(stderr(), DisableBracketedPaste);
    let _ = disable_raw_mode();
    eprintln!();
    line
}

fn read_line() -> Result<(Zeroizing<String>, Option<Pasted>)> {
    let (mut line, mut pasted) = (room(), None);
    loop {
        let key = match event::read().map_err(|e| e.to_string())? {
            Event::Key(key) => key,
            Event::Paste(mut text) => {
                line.push_str(text.trim());
                pasted = Pasted::now();
                let ended = text.ends_with(['\n', '\r']);
                text.zeroize();
                if ended {
                    return Ok((line, pasted));
                }
                continue;
            }
            _ => continue,
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok((line, pasted)),
            KeyCode::Esc => return Err("nothing was saved".into()),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err("nothing was saved".into());
            }
            KeyCode::Char(c) => line.push(c),
            KeyCode::Backspace => drop(line.pop()),
            _ => {}
        }
    }
}

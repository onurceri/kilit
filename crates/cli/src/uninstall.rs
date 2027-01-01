//! Takes everything off the computer again. Only the saved keys need a decision.

use crate::{Result, overview, service, setup};
use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::{OverviewItem, Request, Response};
use std::io::{IsTerminal, Write, stdin, stdout};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::{env, fs};

/// The name of the Claude Code plugin and of its marketplace.
const PLUGIN: &str = "kilit";

pub fn uninstall(choice: Option<bool>) -> Result<ExitCode> {
    service::check_uninstall()?;
    // An instance for tests has no programs, and must not stop the real one.
    let installed = env::var_os("KILIT_DIR").is_none();
    // Their names are enough for the question, if the human or the chip does not unlock them.
    let keys = overview().or_else(|problem| match kilit_client::call(&Request::Overview)? {
        Response::Overview { items, .. } => {
            eprintln!("{problem}. So {NAME} cannot say which projects use them.");
            Ok(items)
        }
        other => Err(kilit_client::unexpected(other)),
    });
    let erase = match (&keys, choice) {
        (_, Some(choice)) => choice,
        (Ok(keys), None) => keys.is_empty() || ask(keys)?,
        (Err(_), None) => false,
    };
    // The first step that can fail or be declined, so that nothing is half removed.
    if erase && !installed {
        match kilit_client::with_terminal_prompt(|| kilit_client::call(&Request::Clear))? {
            Response::Done => {}
            Response::Denied => return Err("the human did not approve; nothing was removed".into()),
            other => return Err(kilit_client::unexpected(other)),
        }
    }
    if installed {
        service::remove_everything(erase)?;
    }

    let home = env::home_dir().ok_or("no home directory")?;
    setup::remove_skill(&home);
    remove_plugin(&home);
    if let Some(dir) = kilit_client::settings_dir() {
        let _ = fs::remove_file(dir.join(kilit_client::SETTINGS));
        // Only when nothing else is in it.
        let _ = fs::remove_dir(&dir);
    }

    println!("{NAME} was removed.");
    if !erase {
        println!("{}", service::KEPT);
        println!("The history of their use stays, too. It goes when you delete the keys.");
    }
    mention_projects(keys.as_deref().unwrap_or_default());
    Ok(ExitCode::SUCCESS)
}

fn ask(keys: &[OverviewItem]) -> Result<bool> {
    if !stdin().is_terminal() {
        return Ok(false);
    }
    let names: Vec<_> = keys.iter().map(|k| k.name.as_str()).collect();
    print!("Also delete the saved keys ({})? [y/N] ", names.join(", "));
    stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    // The end of the input is no answer, so it stops here.
    if stdin().read_line(&mut answer).map_err(|e| e.to_string())? == 0 {
        return Err("nothing was removed".into());
    }
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

fn remove_plugin(home: &Path) {
    let id = format!("{PLUGIN}@{PLUGIN}");
    let list = home.join(".claude/plugins/installed_plugins.json");
    if !fs::read_to_string(list).is_ok_and(|text| text.contains(&format!("\"{id}\""))) {
        return;
    }
    let run =
        |args: &[&str]| Command::new("claude").arg("plugin").args(args).output().is_ok_and(|o| o.status.success());
    if run(&["uninstall", &id]) {
        run(&["marketplace", "remove", PLUGIN]);
        println!("Removed the Claude Code plugin");
    } else {
        println!("Remove the Claude Code plugin with: claude plugin uninstall {id}");
    }
}

/// Files in projects are the human's, and may be shared with others.
fn mention_projects(keys: &[OverviewItem]) {
    let mut projects: Vec<&str> = keys.iter().flat_map(|k| &k.projects).map(|p| p.project.as_str()).collect();
    projects.sort();
    projects.dedup();
    let projects: Vec<_> = projects.into_iter().filter(|p| refers(Path::new(p))).collect();
    if !projects.is_empty() {
        println!(
            "These projects still have secret:// lines in their .env files, which need a real value without {COMMAND}:"
        );
        projects.iter().for_each(|p| println!("  {p}"));
    }
}

/// Whether a `.env` file of any kind in the folder has a reference.
fn refers(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else { return false };
    entries.flatten().any(|e| {
        // Only plain files: some tools make `.env` a pipe, and reading it would wait.
        e.file_name().to_string_lossy().starts_with(".env")
            && e.path().is_file()
            && fs::read_to_string(e.path()).is_ok_and(|t| t.contains("=secret://"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_references_in_every_env_file() {
        let folder = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| fs::write(folder.path().join(file), text).unwrap();
        write("notes.env", "A=secret://A");
        write(".env", "A=plain");
        assert!(!refers(folder.path()));
        write(".env.production", "A=secret://A");
        assert!(refers(folder.path()));
    }
}

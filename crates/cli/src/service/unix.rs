//! What the installers for macOS and Linux share.

use crate::Result;
use kilit_protocol::brand::COMMAND;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

pub fn run(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn is_root() -> Result<bool> {
    Ok(run("/usr/bin/id", &["-u"])?.trim() == "0")
}

/// Files in the home directory are removed as the user, not as root.
pub fn check_uninstall() -> Result<()> {
    if is_root()? && env::var_os("SUDO_USER").is_some() {
        return Err(format!("run it without sudo: {COMMAND} uninstall. It asks for your password when it needs it"));
    }
    Ok(())
}

/// Runs a part of this command as root, for which the system asks for a password.
pub fn as_root(args: &[&str]) -> Result<()> {
    let me = env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
    let done = if is_root()? {
        Command::new(me).args(args).status()
    } else {
        Command::new("/usr/bin/sudo").arg(me).args(args).status()
    };
    match done.map_err(|e| format!("sudo: {e}"))?.success() {
        true => Ok(()),
        false => Err("nothing more was changed, because the step that needs an administrator failed".into()),
    }
}

/// Everyone can read it, only root can change it.
pub fn write(file: &Path, text: &str) -> Result<()> {
    let problem = |e| format!("{}: {e}", file.display());
    fs::create_dir_all(file.parent().unwrap()).map_err(problem)?;
    fs::write(file, text).map_err(problem)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o644)).map_err(problem)
}

pub fn remove_keys(keys: &str) -> Result<()> {
    match fs::remove_dir_all(keys) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{keys}: {e}")),
        _ => println!("Removed {keys}"),
    }
    Ok(())
}

/// An agent that can become root can read the keys, so the human should know.
pub fn warn_about_easy_sudo() {
    let Ok(user) = env::var("SUDO_USER") else { return };
    if run("/usr/bin/sudo", &["-l", "-U", &user]).is_ok_and(|rules| rules.contains("NOPASSWD")) {
        warn_about_root(&user, "sudo without a password");
    }
}

pub fn warn_about_root(user: &str, why: &str) {
    eprintln!("Warning: {user} has {why}. An agent could use that to read saved keys.");
}

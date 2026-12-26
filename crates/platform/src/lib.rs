//! Operating system parts. Each system provides `run`, which runs the service
//! with that system's storage, authentication and connections.

use std::time::Duration;

/// Shorter than the two minutes coding agents usually allow a command.
const WAIT: Duration = Duration::from_secs(90);

/// Enough to notice that a second question appeared, and to lift the finger.
const PAUSE: Duration = Duration::from_millis(1500);

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{describe, run};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{describe, run};

#[cfg(unix)]
mod socket;
#[cfg(unix)]
pub use socket::Socket;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::run;

#[cfg(any(windows, test))]
mod webauthn;

/// Picks the agent among the names of a process's ancestors, nearest first, or
/// else the program that ran our command. Only a hint for the human: a hostile
/// process can pick any name.
fn requester(ancestors: impl Iterator<Item = String>) -> String {
    let mut fallback = None;
    for (depth, name) in ancestors.take(15).enumerate() {
        if kilit_protocol::history::tool(&name).is_some() {
            return name;
        }
        if depth == 1 {
            fallback = Some(name);
        }
    }
    fallback.unwrap_or_else(|| "unknown program".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_agent_or_the_caller() {
        let find = |names: &[&str]| super::requester(names.iter().map(|n| n.to_string()));
        assert_eq!(find(&["kilit", "zsh", "claude", "zsh", "Terminal"]), "claude");
        assert_eq!(find(&["kilit.exe", "cmd.exe", "Cursor.exe"]), "Cursor.exe");
        assert_eq!(find(&["kilit", "make", "launchd"]), "make");
        assert_eq!(find(&[]), "unknown program");
    }
}

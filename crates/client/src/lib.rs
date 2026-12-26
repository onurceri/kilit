//! A small blocking client for the background service.

pub mod time;
#[cfg(unix)]
pub mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

#[cfg(windows)]
pub use windows::{PIPE, enroll};

use kilit_protocol::brand::{COMMAND, ID};
use kilit_protocol::{MAX_LINE, Request, Response};
use std::env::{home_dir, var_os};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use zeroize::Zeroizing;

/// The file with the window's settings, in `settings_dir`.
pub const SETTINGS: &str = "window-settings";

/// Where the window keeps how the human likes it.
pub fn settings_dir() -> Option<PathBuf> {
    if let Some(dir) = var_os("KILIT_DIR") {
        return Some(dir.into());
    }
    let dir = if cfg!(windows) {
        var_os("APPDATA")?.into()
    } else if cfg!(target_os = "macos") {
        home_dir()?.join("Library/Application Support")
    } else {
        let config = var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty());
        config.map_or_else(|| home_dir().map(|h| h.join(".config")), |dir| Some(dir.into()))?
    };
    Some(dir.join(ID))
}

type Result<T> = std::result::Result<T, String>;

/// Keeps a proxy session alive until it is dropped.
pub struct Connection(#[allow(dead_code)] BufReader<system::Stream>);

/// How the human starts the background service.
pub fn start() -> String {
    format!("{}{COMMAND} service install", if cfg!(target_os = "linux") { "sudo " } else { "" })
}

pub fn is_running() -> bool {
    system::connect().is_ok()
}

pub fn call(request: &Request) -> Result<Response> {
    open(request).map(|(response, _)| response)
}

pub fn open(request: &Request) -> Result<(Response, Connection)> {
    let stream = system::connect().map_err(|e| unreachable(&e))?;
    let mut stream = BufReader::new(stream);
    let mut response = exchange(&mut stream, request)?;
    if let Response::Challenge { credential, challenge, reason } = &response {
        let proof = system::prove(credential, challenge, reason);
        response = exchange(&mut stream, &Request::Proof(proof))?;
    }
    Ok((response, Connection(stream)))
}

fn unreachable(e: &io::Error) -> String {
    match e.kind() {
        // Every user may connect to the socket, so something else is in the way.
        io::ErrorKind::PermissionDenied if cfg!(unix) => format!(
            "something blocks the way to the background service, probably the sandbox of a coding agent ({e}). Run the \
             same command outside the sandbox, which the human has to allow"
        ),
        io::ErrorKind::PermissionDenied => format!("cannot use the background service: {e}"),
        _ => format!("the background service is not running; the human can start it with: {}", start()),
    }
}

fn exchange(stream: &mut BufReader<system::Stream>, request: &Request) -> Result<Response> {
    // Large enough that it never moves, which would leave a copy of a key behind.
    let mut line = Zeroizing::new(Vec::with_capacity(MAX_LINE as usize));
    serde_json::to_writer(&mut *line, request).map_err(|e| e.to_string())?;
    line.push(b'\n');
    let broken = |_| "the connection to the background service broke".to_owned();
    stream.get_mut().write_all(&line).map_err(broken)?;
    let mut answer = String::new();
    // Bounded, but far above what a list of secrets can need.
    stream.by_ref().take(16 << 20).read_line(&mut answer).map_err(broken)?;
    serde_json::from_str(&answer).map_err(|_| "the background service gave no usable answer".into())
}

/// Call it before the human enters a key: keeps other programs of the same user from
/// reading this one's memory, and the system from writing it to disk after a crash.
pub fn protect_memory() {
    #[cfg(unix)]
    system::protect_memory();
}

/// Runs `f` in a way that lets the system ask for a password in this terminal,
/// where there is no graphical prompt.
pub fn with_terminal_prompt<T>(f: impl FnOnce() -> T) -> T {
    system::with_terminal_prompt(f)
}

pub fn unexpected(response: Response) -> String {
    match response {
        Response::Error { message } => message,
        _ => "unexpected answer; are all parts the same version?".into(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_sandbox_is_not_a_stopped_service() {
        // EPERM on macOS, EACCES from some sandboxes on Linux.
        for code in [libc::EPERM, libc::EACCES] {
            let text = unreachable(&io::Error::from_raw_os_error(code));
            assert!(text.contains("sandbox") && !text.contains("not running"), "{text}");
        }
        for code in [libc::ENOENT, libc::ECONNREFUSED] {
            assert!(unreachable(&io::Error::from_raw_os_error(code)).contains("not running"));
        }
    }
}

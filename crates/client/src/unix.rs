use kilit_protocol::Proof;
use kilit_protocol::brand::MAC_DIR;
use std::path::PathBuf;
use std::{env, io};

pub type Stream = std::os::unix::net::UnixStream;

/// `KILIT_DIR` overrides the directory, for tests.
pub fn socket_path() -> io::Result<PathBuf> {
    let dir = match env::var_os("KILIT_DIR") {
        Some(dir) => dir.into(),
        // Both are made by root, so no other program can take the service's place.
        None if cfg!(target_os = "macos") => PathBuf::from(MAC_DIR).join("run"),
        None => PathBuf::from("/run/secretd"),
    };
    Ok(dir.join("secretd.sock"))
}

pub fn connect() -> io::Result<Stream> {
    Stream::connect(socket_path()?)
}

/// Unix services ask the human themselves.
pub fn prove(_: &[u8], _: &[u8], _: &str) -> Proof {
    Proof::default()
}

/// On macOS, the hardened runtime that the programs are signed with keeps others out.
pub fn protect_memory() {
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only read their arguments.
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &none);
        // Programs that this one starts are not affected.
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
}

#[cfg(not(target_os = "linux"))]
pub fn with_terminal_prompt<T>(f: impl FnOnce() -> T) -> T {
    f()
}

/// Offers polkit a password prompt in this terminal, which it uses unless the
/// session has a graphical one.
#[cfg(target_os = "linux")]
pub fn with_terminal_prompt<T>(f: impl FnOnce() -> T) -> T {
    use std::io::{IsTerminal, Read};
    use std::process::{Command, Stdio};
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return f();
    }
    let desktop = env::var_os("DISPLAY").or(env::var_os("WAYLAND_DISPLAY")).is_some();
    let agent = Command::new("pkttyagent")
        .args(["--process", &std::process::id().to_string(), "--notify-fd", "1"])
        // Prefers a graphical prompt. Polkit ignores this option's agent where
        // there is no login session at all.
        .args(desktop.then_some("--fallback"))
        .stdout(Stdio::piped())
        .spawn();
    let Ok(mut agent) = agent else { return f() };
    // It closes this descriptor once it is ready.
    let _ = agent.stdout.take().map(|mut out| out.read(&mut [0]));
    let result = f();
    // SIGTERM lets it restore the terminal; SIGKILL could leave echo off.
    // Through the shell, because small systems have no program called kill.
    let _ = Command::new("sh").args(["-c", &format!("kill {}", agent.id())]).status();
    let _ = agent.wait();
    result
}

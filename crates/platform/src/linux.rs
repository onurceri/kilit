use crate::{PAUSE, Socket, WAIT, requester};
use kilit_core::{Approver, FileVault, Peer, Service, Upstream, serve};
use kilit_protocol::brand::ID;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::{env, fs, io};

/// Runs as its own system user, started by systemd, for every user of the computer.
#[tokio::main]
pub async fn run() -> io::Result<()> {
    let state = env::var_os("STATE_DIRECTORY").map(PathBuf::from);
    let state = state.ok_or_else(|| io::Error::other("start it with systemd"))?;
    let users = state.clone();
    let service = Service {
        history: Box::new(move |uid| users.join(uid).join("history")),
        open_vault: Box::new(move |uid| {
            let plain = |data: &[u8]| Ok(data.to_vec());
            Ok(Arc::new(FileVault::new(state.join(uid), plain, plain)?))
        }),
        approver: Arc::new(Polkit),
        upstream: Upstream::system(),
        wait: WAIT,
        pause: PAUSE,
    };
    serve(Socket::bind(&kilit_client::unix::socket_path()?, None, describe).await?, service).await;
    Ok(())
}

struct Polkit;

impl Approver for Polkit {
    /// The password prompt appears in the approving program's session or
    /// terminal, which the agent's program may not have.
    fn direct(&self) -> bool {
        false
    }

    fn authenticate(&self, peer: &Peer, reason: &str) -> Result<bool, String> {
        let pid = peer.pid.ok_or("cannot tell which program asks")?;
        // With the start time, a recycled process id does not match.
        let start = stat(pid).and_then(|s| s.get(19).cloned()).ok_or("the asking program is gone")?;
        let out = Command::new("pkcheck")
            .args(["--action-id", &format!("{ID}.approve"), "--allow-user-interaction"])
            .args(["--process", &format!("{pid},{start},{}", peer.user), "--detail", "reason", reason])
            .output()
            .map_err(|e| format!("cannot run pkcheck, which is part of polkit: {e}"))?;
        let error = String::from_utf8_lossy(&out.stderr);
        match out.status.code() {
            Some(0) => Ok(true),
            _ if error.contains("no agent") || error.contains("No session") => {
                Err("nothing here can ask for your password; run this in your own terminal".into())
            }
            Some(1..=3) => Ok(false),
            _ => Err(format!("polkit: {}", error.trim())),
        }
    }
}

/// The fields of `/proc/PID/stat` after the name, which may contain anything.
fn stat(pid: u32) -> Option<Vec<String>> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    Some(text.rsplit_once(')')?.1.split_whitespace().map(str::to_owned).collect())
}

/// The agent that started a process, or else the program that did.
pub fn describe(pid: u32) -> String {
    let mut next = Some(pid);
    requester(std::iter::from_fn(move || {
        let pid = next.take().filter(|p| *p > 1)?;
        next = stat(pid)?.get(1)?.parse().ok();
        let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim().to_owned();
        // Node programs show up as `node` or a thread name, so look at the script.
        let args = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let script = args.split(|b| *b == 0).nth(1).and_then(|a| std::str::from_utf8(a).ok()?.rsplit('/').next());
        Some(match script {
            Some(script) if name == "node" || name == "MainThread" => script.to_owned(),
            _ => name,
        })
    }))
}

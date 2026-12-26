mod approver;
mod file_key;
mod xpc;

use crate::{PAUSE, Socket, WAIT, requester};
use kilit_core::{FileVault, Service, Upstream, serve};
use kilit_protocol::brand::{COMMAND, ID, MAC_DIR};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::{env, fs, io};

/// Runs as its own system user, started by launchd, for every user of the computer. The
/// installer passes what the program that asks for Touch ID is signed with.
#[tokio::main]
pub async fn run() -> io::Result<()> {
    let requirement = env::args().nth(1);
    let requirement =
        requirement.ok_or_else(|| io::Error::other(format!("start it with: {COMMAND} service install")))?;
    let keys = Path::new(MAC_DIR).join("keys");
    let approvers = keys.join("touch-id");
    fs::create_dir_all(&approvers)?;
    let listener = xpc::Connection::listener(&format!("{ID}.approval"));
    let touch_id = Arc::new(approver::TouchId::new(&listener, requirement, approvers));
    let users = keys.clone();
    let service = Service {
        history: Box::new(move |uid| users.join(uid).join("history")),
        approver: touch_id.clone(),
        open_vault: Box::new(move |uid| {
            let (dir, user) = (keys.join(uid), uid.parse().map_err(io::Error::other)?);
            let key = file_key::FileKey::new(touch_id.clone(), user, dir.clone());
            Ok(Arc::new(FileVault::with(dir, Box::new(key))?))
        }),
        upstream: Upstream::system(),
        wait: WAIT,
        pause: PAUSE,
    };
    serve(Socket::bind(&kilit_client::unix::socket_path()?, None, describe).await?, service).await;
    Ok(())
}

/// The agent that started a process, or else the program that did.
pub fn describe(pid: u32) -> String {
    let mut next = Some(pid.to_string());
    requester(std::iter::from_fn(move || {
        let pid = next.take().filter(|p| p != "0" && p != "1")?;
        let out = Command::new("/bin/ps").args(["-o", "ppid=,comm=", "-p", &pid]).output().ok()?;
        let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let (parent, path) = line.split_once(char::is_whitespace)?;
        next = Some(parent.to_owned());
        Some(path.trim().rsplit('/').next()?.to_owned())
    }))
}

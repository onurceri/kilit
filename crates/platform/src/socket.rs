use kilit_core::{Listener, Peer};
use std::io::{self, ErrorKind};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use tokio::net::{UnixListener, UnixStream};

/// A Unix socket. The kernel says which user is at the other end.
pub struct Socket {
    listener: UnixListener,
    only: Option<u32>,
    describe: fn(u32) -> String,
}

impl Socket {
    /// With `only`, turns every other user away.
    pub async fn bind(path: &Path, only: Option<u32>, describe: fn(u32) -> String) -> io::Result<Self> {
        if UnixStream::connect(path).await.is_ok() {
            return Err(io::Error::new(ErrorKind::AddrInUse, "the service is already running"));
        }
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let listener = UnixListener::bind(path)?;
        let mode = if only.is_some() { 0o600 } else { 0o666 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
        Ok(Self { listener, only, describe })
    }
}

impl Listener for Socket {
    type Stream = UnixStream;

    async fn accept(&mut self) -> io::Result<(UnixStream, Peer)> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            let Ok(cred) = stream.peer_cred() else { continue };
            let (uid, pid) = (cred.uid(), cred.pid().and_then(|p| u32::try_from(p).ok()));
            if self.only.is_some_and(|only| only != uid) {
                continue;
            }
            let describe = self.describe;
            let description = tokio::task::spawn_blocking(move || pid.map(describe)).await.ok().flatten();
            let description = description.unwrap_or_else(|| "unknown program".into());
            return Ok((stream, Peer::new(uid.to_string(), pid, uid == 0, description)));
        }
    }
}

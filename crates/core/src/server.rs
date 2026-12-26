use crate::broker::blocking;
use crate::{Approver, Broker, Peer, Upstream, Vault};
use kilit_protocol::{MAX_LINE, Proof, Request, Response};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};
use zeroize::Zeroizing;

/// Accepts connections and says who is at the other end.
pub trait Listener {
    type Stream: AsyncRead + AsyncWrite + Send + 'static;
    fn accept(&mut self) -> impl Future<Output = io::Result<(Self::Stream, Peer)>>;
}

type OpenVault = dyn Fn(&str) -> io::Result<Arc<dyn Vault>> + Send + Sync;

/// Keeps one [`Broker`] per user of the computer.
pub struct Service {
    pub open_vault: Box<OpenVault>,
    /// The file for the history of a user. Opened after their vault.
    pub history: Box<dyn Fn(&str) -> PathBuf + Send + Sync>,
    pub approver: Arc<dyn Approver>,
    pub upstream: Upstream,
    pub wait: Duration,
    /// Between two prompts of the system.
    pub pause: Duration,
}

struct Shared {
    service: Service,
    brokers: Mutex<HashMap<String, Arc<Broker>>>,
}

impl Shared {
    async fn broker(&self, user: &str) -> io::Result<Arc<Broker>> {
        let mut brokers = self.brokers.lock().await;
        if let Some(b) = brokers.get(user) {
            return Ok(b.clone());
        }
        let s = &self.service;
        let (vault, history) = ((s.open_vault)(user)?, (s.history)(user));
        let broker = Broker::new(vault, history, s.approver.clone(), s.upstream.clone(), s.wait, s.pause).await?;
        brokers.insert(user.to_owned(), broker.clone());
        Ok(broker)
    }
}

pub async fn serve(mut listener: impl Listener, service: Service) {
    let shared = Arc::new(Shared { service, brokers: Default::default() });
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                let shared = shared.clone();
                tokio::spawn(async move {
                    let _ = client(stream, peer, shared).await;
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn client(stream: impl AsyncRead + AsyncWrite, mut peer: Peer, shared: Arc<Shared>) -> io::Result<()> {
    let (read, mut write) = tokio::io::split(stream);
    let mut read = BufReader::new(Box::pin(read));
    let Some(request) = receive(&mut read).await? else {
        return send(&mut write, &error("bad request".into())).await;
    };
    let broker = match shared.broker(&peer.user).await {
        Ok(b) => b,
        Err(e) => return send(&mut write, &error(format!("cannot open the store: {e}"))).await,
    };
    if let Request::Session { project, refs } = request {
        // It may wait for the human, but not for longer than the client does.
        let mut nothing = [0];
        let result = tokio::select! {
            result = async {
                if !refs.is_empty() {
                    broker.unlock().await?;
                }
                broker.session(&peer, &project, refs).await
            } => result,
            _ = read.read(&mut nothing) => return Ok(()),
        };
        let (response, _guard) = match result {
            Ok(session) => session,
            Err(e) => return send(&mut write, &error(e)).await,
        };
        send(&mut write, &response).await?;
        // The client says nothing more; reading ends when it exits.
        let _ = read.read(&mut [0]).await;
        return Ok(());
    }

    let (questions, mut asked) = mpsc::channel::<(Response, oneshot::Sender<Proof>)>(1);
    peer.questions = Some(questions);
    let answer = answer(request, peer, broker, &shared.service);
    tokio::pin!(answer);
    loop {
        tokio::select! {
            result = &mut answer => return send(&mut write, &result.unwrap_or_else(error)).await,
            Some((question, reply)) = asked.recv() => {
                send(&mut write, &question).await?;
                let Some(Request::Proof(proof)) = receive(&mut read).await? else { return Ok(()) };
                let _ = reply.send(proof);
            }
        }
    }
}

async fn answer(request: Request, peer: Peer, broker: Arc<Broker>, service: &Service) -> Result<Response, String> {
    use Request::{Clear, ClearHistory, Deny, Enroll, History, KeepHistory, Overview, Pending, Proof};
    // The rest needs what is saved.
    let without = matches!(
        request,
        Pending { .. }
            | Deny { .. }
            | Overview
            | Clear
            | Enroll { .. }
            | Proof(_)
            | History { .. }
            | KeepHistory { .. }
            | ClearHistory
    );
    if !without {
        broker.unlock().await?;
    }
    match request {
        Request::Unlock => Ok(Response::Done),
        Request::Access { name, project, hosts } => broker.access(peer, name, project, hosts).await,
        Request::Replace { name, project } => broker.replace(peer, name, project).await,
        Request::Pending { seen } => Ok(broker.pending(seen).await),
        Request::Approve { id, value, daily_limit, rules } => {
            let ok = broker.approve(&peer, id, value, daily_limit, rules).await?;
            Ok(if ok { Response::Done } else { Response::Denied })
        }
        Request::Deny { id } => {
            broker.deny(id);
            Ok(Response::Done)
        }
        Request::Add { name, value, hosts, rules } => broker.add(&peer, name, value, hosts, rules).await,
        Request::List { project } => broker.granted(&project).await,
        Request::Overview => broker.overview().await,
        Request::Limit { name, project, daily_limit } => broker.limit(&peer, &name, &project, daily_limit).await,
        Request::Rules { name, rules } => broker.rules(&peer, &name, rules).await,
        Request::Revoke { name, project } => broker.revoke(&peer, &name, &project).await,
        Request::Remove { name } => broker.remove(&peer, &name).await,
        Request::Clear => broker.clear(&peer).await,
        Request::History { filter, limit } => broker.history(filter, limit).await,
        Request::KeepHistory { on } => broker.keep_history(&peer, on).await,
        Request::ClearHistory => broker.clear_history(&peer).await,
        Request::Enroll { credential, public_key } => {
            let approver = service.approver.clone();
            blocking(move || approver.enroll(&peer, credential, public_key)).await??;
            Ok(Response::Done)
        }
        Request::Session { .. } | Request::Proof(_) => Err("unexpected request".into()),
    }
}

fn error(message: String) -> Response {
    Response::Error { message }
}

async fn receive(read: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<Option<Request>> {
    let mut line = Zeroizing::new(String::new());
    read.take(MAX_LINE).read_line(&mut line).await?;
    Ok(serde_json::from_str(&line).ok())
}

async fn send(write: &mut (impl AsyncWriteExt + Unpin), response: &Response) -> io::Result<()> {
    let mut line = serde_json::to_vec(response)?;
    line.push(b'\n');
    write.write_all(&line).await?;
    write.flush().await
}

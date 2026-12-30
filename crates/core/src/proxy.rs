//! An HTTPS proxy on loopback. For hosts a session's secrets are bound to, it
//! terminates TLS and swaps placeholders in authentication headers for real values.
//! The same happens to `secret://NAME`, which apps send that read `.env` files
//! themselves. Real values that come back in a response are masked.
//! Everything else is tunnelled without being decrypted.

use crate::history::Log;
use crate::mask::{Mask, Masked, Unknown, Unpack, relay_messages};
use crate::store::Store;
use crate::{Entry, Grant};
use base64::prelude::*;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Body as _, Bytes, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri, server::conn::http1, upgrade};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::{Client, connect::HttpConnector, connect::dns::Name};
use hyper_util::rt::{TokioExecutor, TokioIo};
use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::history::{Happened, Reason};
use kilit_protocol::{DAY, SCHEME, host_covers, now, valid_name};
use kilit_providers::Provider;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::{TlsAcceptor, rustls};
use zeroize::Zeroizing;

type Body = BoxBody<Bytes, crate::BoxError>;
type HttpClient = Client<HttpsConnector<HttpConnector<Resolver>>, Incoming>;

pub(crate) struct SessionSecret {
    pub name: String,
    pub placeholder: String,
    /// Nothing once the access was taken away. The rest stays, to say so instead of sending
    /// the placeholder to the host, whose answer would be about a wrong key.
    pub value: Option<Zeroizing<String>>,
    pub grant: Grant,
}

/// Puts the use of keys into the history when it is dropped, also if the client is gone
/// before the host answers.
struct Sent {
    shared: Arc<Shared>,
    session: Arc<Session>,
    host: String,
    names: Vec<String>,
}

impl Drop for Sent {
    fn drop(&mut self) {
        let hosts = [self.host.clone()];
        for name in &self.names {
            self.shared.log.add(Happened::Used, name, &self.session.project, self.session.tool, &hosts, None);
        }
    }
}

enum Refusal {
    /// The secret, and whose uses its limit counts.
    Limit(String, &'static str),
    Expired(String),
    /// The human took the access away while the command ran.
    Taken(String),
    /// The secret, the header it does not belong in, and those where it does.
    Header(String, String, String),
    /// The secret whose use could not be counted, and why.
    Broken(String, String),
    /// A `secret://` reference to a key that this run does not have.
    Unselected(String),
}

/// Whether a key for this host belongs in a header.
fn belongs(host: &str, header: &str) -> bool {
    Provider::of_hosts(&[host.into()]).map_or_else(|| authenticates(header), |p| p.headers.contains(&header))
}

/// Whether a header is for proving who you are. Servers repeat others, such as
/// `Access-Control-Request-Headers` or `X-Request-Id`, which would show the key.
fn authenticates(header: &str) -> bool {
    const ENDS: [&str; 5] = ["authorization", "key", "token", "secret", "auth"];
    const OTHERS: [&str; 6] = ["idempotency", "csrf", "xsrf", "websocket", "cache", "surrogate"];
    let last = header.rsplit(['-', '_']).next().unwrap_or_default();
    (ENDS.contains(&last) || last == "apikey") && !OTHERS.iter().any(|o| header.contains(o))
}

/// The names in the `secret://NAME` references of a text.
fn references(text: &str) -> impl Iterator<Item = &str> {
    let part = |c: char| !(c.is_ascii_alphanumeric() || c == '_');
    text.split(SCHEME).skip(1).filter_map(move |rest| rest.split(part).next()).filter(|name| valid_name(name))
}

/// One `run` command, with a certificate authority that only it trusts.
pub(crate) struct Session {
    pub ca_pem: String,
    project: String,
    /// The known program that started the command.
    tool: Option<&'static str>,
    secrets: RwLock<Vec<SessionSecret>>,
    /// Which refusals the history has already: the secret, the host, why and on which day.
    /// A program that tries again and again would push out everything else.
    refused: Mutex<HashSet<(String, String, Reason, u64)>>,
    ca: rcgen::Issuer<'static, rcgen::KeyPair>,
    leaves: Mutex<HashMap<String, Arc<rustls::ServerConfig>>>,
    /// Goes up whenever the secrets or their grants change.
    changed: watch::Sender<u64>,
}

impl Refusal {
    /// What the history says, if it has words for it.
    fn reason(&self) -> Option<(&str, Reason)> {
        Some(match self {
            Self::Limit(name, _) => (name, Reason::Limit),
            Self::Expired(name) => (name, Reason::Expired),
            Self::Taken(name) => (name, Reason::NoAccess),
            Self::Header(name, ..) => (name, Reason::Header),
            Self::Broken(name, _) => (name, Reason::Error),
            Self::Unselected(_) => return None,
        })
    }
}

impl Session {
    fn record(&self, refusal: &Refusal, host: &str, log: &Log) {
        let Some((name, reason)) = refusal.reason() else { return };
        if self.refused.lock().unwrap().insert((name.into(), host.into(), reason, now() / DAY)) {
            log.add(Happened::Blocked, name, &self.project, self.tool, &[host.to_owned()], Some(reason));
        }
    }

    pub fn new(project: String, tool: Option<&'static str>, secrets: Vec<SessionSecret>) -> Result<Self, rcgen::Error> {
        let key = rcgen::KeyPair::generate()?;
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new())?;
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        params.distinguished_name.push(rcgen::DnType::CommonName, format!("{NAME} (this run only)"));
        let ca_pem = params.self_signed(&key)?.pem();
        Ok(Self {
            ca_pem,
            project,
            tool,
            secrets: RwLock::new(secrets),
            refused: Default::default(),
            ca: rcgen::Issuer::new(params, key),
            leaves: Default::default(),
            changed: watch::channel(0).0,
        })
    }

    /// For changes to what the project may use, so that open connections notice.
    fn change(&self, f: impl FnOnce(&mut Vec<SessionSecret>)) {
        f(&mut self.secrets.write().unwrap());
        self.refused.lock().unwrap().clear();
        self.changed.send_modify(|n| *n += 1);
    }

    /// Resolves as soon as the project may no longer send one of these secrets to the host.
    async fn ended(self: Arc<Self>, host: String, names: Vec<String>) {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            let ends: Option<Vec<_>> = {
                let secrets = self.secrets.read().unwrap();
                let may = |s: &&SessionSecret| s.covers(&host) && s.live();
                let grant = |n: &String| secrets.iter().filter(may).find(|s| s.name == *n).map(|s| s.grant.expires);
                names.iter().map(grant).collect()
            };
            let Some(ends) = ends else { return };
            // The clock can also jump, as when the computer slept, so look again now and then.
            let next = ends.into_iter().flatten().min();
            let left = next.map_or(60, |at| at.saturating_sub(now()).clamp(1, 60));
            let _ = tokio::time::timeout(Duration::from_secs(left), changed.changed()).await;
        }
    }

    fn covers(&self, host: &str) -> bool {
        self.secrets.read().unwrap().iter().any(|s| s.covers(host))
    }

    fn tls_for(&self, host: &str) -> Result<Arc<rustls::ServerConfig>, Box<dyn std::error::Error>> {
        let mut leaves = self.leaves.lock().unwrap();
        if let Some(c) = leaves.get(host) {
            return Ok(c.clone());
        }
        let key = rcgen::KeyPair::generate()?;
        let mut params = rcgen::CertificateParams::new(vec![host.to_owned()])?;
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        params.use_authority_key_identifier_extension = true;
        let cert = params.signed_by(&key, &self.ca)?;
        let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der())?;
        let config = rustls::ServerConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)?;
        let config = Arc::new(config);
        leaves.insert(host.to_owned(), config.clone());
        Ok(config)
    }

    /// Replaces placeholders, unless the project may not use one of them now.
    /// Returns what the answer must not show, and the names of the secrets it filled in.
    /// Blocks while it counts.
    fn substitute(
        &self,
        host: &str,
        method: &Method,
        headers: &mut HeaderMap,
        store: &Store,
    ) -> Result<(Mask, Vec<String>), Refusal> {
        for (name, limit) in self.check(host, method, headers)? {
            match store.count(&name, &self.project, limit) {
                Ok(None) => {}
                Ok(Some(whose)) => return Err(Refusal::Limit(name, whose)),
                Err(e) => return Err(Refusal::Broken(name, e)),
            }
        }
        let secrets = self.secrets.read().unwrap();
        let mask = Mask::new(secrets.iter().filter(|s| s.covers(host)).filter_map(|s| s.value.clone()).collect());
        // Browsers send no keys with these, and the answer often repeats the request.
        if [Method::OPTIONS, Method::TRACE].contains(method) {
            return Ok((mask, vec![]));
        }
        let mut filled = Vec::new();
        // Read again: access can have ended while the use was counted.
        for value in headers.values_mut() {
            for s in secrets.iter().filter(|s| s.covers(host) && s.live()) {
                let Ok(text) = value.to_str() else { break };
                if let Some(Ok(mut v)) = s.fill(text).map(|real| HeaderValue::from_str(&real)) {
                    v.set_sensitive(true);
                    *value = v;
                    filled.push(s.name.clone());
                }
            }
        }
        if !filled.is_empty() {
            // A host that repeats the key could be asked for one part of it at a time.
            // Without these it sends everything, which clients have to expect.
            let parts = |h: &&HeaderName| h.as_str().rsplit('-').next() == Some("range");
            let parts: Vec<_> = headers.keys().filter(parts).cloned().collect();
            parts.iter().for_each(|h| drop(headers.remove(h)));
        }
        Ok((mask, filled))
    }

    /// The secrets that this request uses and has to count, with their limits.
    fn check(&self, host: &str, method: &Method, headers: &HeaderMap) -> Result<Vec<(String, u32)>, Refusal> {
        if [Method::OPTIONS, Method::TRACE].contains(method) {
            return Ok(vec![]);
        }
        let secrets = self.secrets.read().unwrap();
        for s in secrets.iter().filter(|s| s.covers(host)) {
            let wrong = |(h, v): &(&HeaderName, &HeaderValue)| {
                !belongs(host, h.as_str()) && v.to_str().is_ok_and(|t| s.fill(t).is_some())
            };
            // Without this, the host would answer that the key is wrong.
            if let Some((header, _)) = headers.iter().find(wrong) {
                let right = match Provider::of_hosts(&[host.into()]) {
                    Some(p) => p.headers.join(" or "),
                    None => "headers for authentication, such as Authorization or X-Api-Key".into(),
                };
                return Err(Refusal::Header(s.name.clone(), header.to_string(), right));
            }
        }
        // An app that reads an env file itself may name a key that was not selected. The
        // host would only answer that the key is wrong.
        let selected = |name: &str| secrets.iter().any(|s| s.name == name);
        let auth = headers.iter().filter(|(h, _)| authenticates(h.as_str()) || belongs(host, h.as_str()));
        let mut named = auth.filter_map(|(_, v)| v.to_str().ok()).flat_map(references);
        if let Some(name) = named.find(|name| !selected(name)) {
            return Err(Refusal::Unselected(name.to_owned()));
        }
        let used = |s: &&SessionSecret| {
            let mut texts = headers.values().filter_map(|v| v.to_str().ok());
            s.covers(host) && texts.any(|t| s.fill(t).is_some())
        };
        let mut used: Vec<_> = secrets.iter().filter(used).collect();
        // Two variables can refer to one secret, and `secret://NAME` then means both.
        used.sort_by_key(|s| &s.name);
        used.dedup_by_key(|s| &s.name);
        if let Some(s) = used.iter().find(|s| !s.live()) {
            let name = s.name.clone();
            return Err(if s.value.is_none() { Refusal::Taken(name) } else { Refusal::Expired(name) });
        }
        // These are a `GET` too, but can do as much as any other request.
        let more = ["upgrade", "x-http-method-override", "x-http-method", "x-method-override"];
        let reads = [Method::GET, Method::HEAD].contains(method) && !more.iter().any(|h| headers.contains_key(*h));
        Ok(if reads { vec![] } else { used.iter().map(|s| (s.name.clone(), s.grant.daily_limit)).collect() })
    }
}

impl SessionSecret {
    fn covers(&self, host: &str) -> bool {
        self.grant.hosts.iter().any(|p| host_covers(p, host))
    }

    fn live(&self) -> bool {
        self.value.is_some() && self.grant.live()
    }

    /// The text with the real value in it, if it has a place for it.
    fn fill(&self, text: &str) -> Option<Zeroizing<String>> {
        let value = self.value.as_ref().map_or("", |v| v);
        let reference = format!("{SCHEME}{}", self.name);
        let mut real = Zeroizing::new(text.replace(&self.placeholder, value));
        let mut from = 0;
        while let Some(at) = real[from..].find(&reference).map(|at| from + at) {
            let end = at + reference.len();
            // `secret://KEY` is not a part of `secret://KEY_2`.
            let longer = real[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            from = if longer {
                end
            } else {
                real.replace_range(at..end, value);
                at + value.len()
            };
        }
        (*real != text).then_some(real)
    }
}

fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

#[cfg(not(target_os = "macos"))]
fn system_certificates() -> Vec<rustls::pki_types::CertificateDer<'static>> {
    rustls_native_certs::load_native_certs().certs
}

/// Those that Apple or an administrator trusts. Not those of the user, which a program
/// of theirs could have added, nor those that `SSL_CERT_FILE` names.
#[cfg(target_os = "macos")]
fn system_certificates() -> Vec<rustls::pki_types::CertificateDer<'static>> {
    use security_framework::trust_settings::{Domain, TrustSettings, TrustSettingsForCertificate as Trust};
    let mut trust = HashMap::new();
    // What an earlier one says about a certificate counts more.
    for domain in [Domain::Admin, Domain::System] {
        let settings = TrustSettings::new(domain);
        for certificate in settings.iter().into_iter().flatten() {
            if let Ok(t) = settings.tls_trust_settings_for_certificate(&certificate) {
                trust.entry(certificate.to_der()).or_insert(t.unwrap_or(Trust::TrustRoot));
            }
        }
    }
    let trusted = trust.into_iter().filter(|(_, t)| matches!(t, Trust::TrustRoot | Trust::TrustAsRoot));
    trusted.map(|(der, _)| der.into()).collect()
}

/// How the proxy reaches the real servers.
#[derive(Clone)]
pub struct Upstream {
    roots: rustls::RootCertStore,
    address: Option<SocketAddr>,
}

impl Upstream {
    pub fn system() -> Self {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(system_certificates());
        Self { roots, address: None }
    }

    /// Sends intercepted traffic for every host to one server. For tests.
    pub fn fixed(address: SocketAddr, roots: rustls::RootCertStore) -> Self {
        Self { roots, address: Some(address) }
    }

    fn client(self) -> io::Result<HttpClient> {
        let tls = rustls::ClientConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(self.roots)
            .with_no_client_auth();
        let mut http = HttpConnector::new_with_resolver(Resolver(self.address));
        http.enforce_http(false);
        http.set_connect_timeout(Some(Duration::from_secs(15)));
        let https = HttpsConnectorBuilder::new().with_tls_config(tls).https_only().enable_http1().wrap_connector(http);
        Ok(Client::builder(TokioExecutor::new()).build(https))
    }
}

#[derive(Clone)]
struct Resolver(Option<SocketAddr>);

impl tower_service::Service<Name> for Resolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<Self::Response>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        let fixed = self.0;
        Box::pin(async move {
            Ok(match fixed {
                Some(a) => vec![a].into_iter(),
                None => tokio::net::lookup_host((name.as_str(), 0)).await?.collect::<Vec<_>>().into_iter(),
            })
        })
    }
}

struct Shared {
    client: HttpClient,
    store: Store,
    log: Arc<Log>,
    sessions: RwLock<HashMap<String, Arc<Session>>>,
}

pub(crate) struct Proxy {
    address: SocketAddr,
    shared: Arc<Shared>,
}

impl Proxy {
    pub async fn start(upstream: Upstream, store: Store, log: Arc<Log>) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let shared = Arc::new(Shared { client: upstream.client()?, store, log, sessions: Default::default() });
        let state = shared.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |req| connect(state.clone(), req));
                    let _ = http1::Builder::new().serve_connection(TokioIo::new(stream), service).with_upgrades().await;
                });
            }
        });
        Ok(Self { address, shared })
    }

    pub fn open(&self, token: String, session: Session) -> String {
        let url = format!("http://secret:{token}@{}", self.address);
        self.shared.sessions.write().unwrap().insert(token, Arc::new(session));
        url
    }

    /// Also ends connections with real values that outlive the session.
    pub fn close(&self, token: &str) {
        if let Some(s) = self.shared.sessions.write().unwrap().remove(token) {
            s.change(Vec::clear);
        }
    }

    /// Brings running sessions up to date with a changed entry. Access that was taken away
    /// does not come back to them: a new run asks whatever a run has to ask.
    pub fn update(&self, name: &str, entry: &Entry) {
        for s in self.shared.sessions.read().unwrap().values() {
            let Some(grant) = entry.grants.get(&s.project) else { continue };
            s.change(|secrets| {
                for secret in secrets.iter_mut().filter(|s| s.name == name && s.value.is_some()) {
                    secret.grant = grant.clone();
                    secret.value = Some(entry.value.clone());
                }
            });
        }
    }

    /// Takes a secret away from running sessions of one project, or of all.
    pub fn revoke(&self, name: &str, project: Option<&str>) {
        for s in self.shared.sessions.read().unwrap().values().filter(|s| project.is_none_or(|p| s.project == p)) {
            s.change(|secrets| secrets.iter_mut().filter(|s| s.name == name).for_each(|s| s.value = None));
        }
    }
}

fn reply(status: StatusCode, text: impl Into<Bytes>) -> Response<Body> {
    let mut r = Response::new(Full::new(text.into()).map_err(|e: Infallible| match e {}).boxed());
    *r.status_mut() = status;
    r
}

fn token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::PROXY_AUTHORIZATION)?.to_str().ok()?;
    let decoded = BASE64_STANDARD.decode(value.strip_prefix("Basic ")?).ok()?;
    Some(String::from_utf8(decoded).ok()?.split_once(':')?.1.to_owned())
}

async fn connect(shared: Arc<Shared>, req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    let session = token(req.headers()).and_then(|t| shared.sessions.read().unwrap().get(&t).cloned());
    let Some(session) = session else {
        let mut r = reply(StatusCode::PROXY_AUTHENTICATION_REQUIRED, format!("{NAME}: unknown session\n"));
        r.headers_mut().insert(header::PROXY_AUTHENTICATE, HeaderValue::from_static("Basic realm=\"proxy\""));
        return Ok(r);
    };
    if req.method() != Method::CONNECT {
        return Ok(reply(StatusCode::BAD_REQUEST, format!("{NAME} only proxies HTTPS\n")));
    }
    let Some((host, port)) = req.uri().authority().and_then(|a| Some((a.host().to_owned(), a.port_u16()?))) else {
        return Ok(reply(StatusCode::BAD_REQUEST, "bad CONNECT target\n"));
    };
    let name = host.trim_end_matches('.').to_ascii_lowercase();

    if port == 443 && session.covers(&name) {
        let Ok(tls) = session.tls_for(&name) else {
            return Ok(reply(StatusCode::INTERNAL_SERVER_ERROR, "cannot create a certificate\n"));
        };
        tokio::spawn(async move {
            let Ok(client) = upgrade::on(req).await else { return };
            let Ok(client) = TlsAcceptor::from(tls).accept(TokioIo::new(client)).await else { return };
            let service = service_fn(move |r| forward(shared.clone(), session.clone(), name.clone(), r));
            let _ = http1::Builder::new().serve_connection(TokioIo::new(client), service).with_upgrades().await;
        });
    } else {
        let target = (host.trim_matches(['[', ']']).to_owned(), port);
        let Ok(mut server) = TcpStream::connect(target).await else {
            return Ok(reply(StatusCode::BAD_GATEWAY, "cannot reach the host\n"));
        };
        tokio::spawn(async move {
            if let Ok(client) = upgrade::on(req).await {
                let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(client), &mut server).await;
            }
        });
    }
    Ok(reply(StatusCode::OK, ""))
}

async fn forward(
    shared: Arc<Shared>,
    session: Arc<Session>,
    host: String,
    mut req: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    // The approved host comes from CONNECT, never from the request itself.
    let path = req.uri().path_and_query().map_or("/", |p| p.as_str());
    let (Ok(uri), Ok(host_header)) = (format!("https://{host}{path}").parse::<Uri>(), HeaderValue::from_str(&host))
    else {
        return Ok(reply(StatusCode::BAD_REQUEST, "bad request target\n"));
    };
    let client_side = upgrade::on(&mut req);
    *req.uri_mut() = uri;
    let method = req.method().clone();
    let headers = req.headers_mut();
    headers.insert(header::HOST, host_header);
    for h in [header::PROXY_AUTHORIZATION, header::EXPECT] {
        headers.remove(h);
    }
    headers.remove("proxy-connection");
    // Compressed answers cannot be searched for the key.
    headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.remove(header::SEC_WEBSOCKET_EXTENSIONS);
    let substituted = tokio::task::block_in_place(|| session.substitute(&host, &method, headers, &shared.store));
    if let Err(refusal) = &substituted {
        session.record(refusal, &host, &shared.log);
    }
    let (mask, used) = match substituted {
        Ok(substituted) => substituted,
        Err(Refusal::Broken(name, why)) => {
            return Ok(reply(StatusCode::BAD_GATEWAY, format!("{NAME} could not count this use of {name}: {why}\n")));
        }
        Err(Refusal::Limit(name, whose)) => {
            let text = format!(
                "{NAME}: the daily limit of {name} {whose} is reached. Do not retry; tell the human, \
                 who can raise it with: {COMMAND} limit {name} NUMBER\n"
            );
            return Ok(reply(StatusCode::TOO_MANY_REQUESTS, text));
        }
        Err(Refusal::Expired(name)) => {
            // No command to copy: the service knows neither the variable nor the env file.
            let text = format!(
                "{NAME}: this project's access to {name} expired. `{COMMAND} list`, with the same --env-file \
                 options as this run, shows the command that asks the human again. Its HOST is {host}\n"
            );
            return Ok(reply(StatusCode::FORBIDDEN, text));
        }
        Err(Refusal::Taken(name)) => {
            let text = format!(
                "{NAME}: the human took this project's access to {name} away, or deleted the key. Do not ask for it again \
                 without checking with them. If they allow it, start this command again\n"
            );
            return Ok(reply(StatusCode::FORBIDDEN, text));
        }
        Err(Refusal::Unselected(name)) => {
            let text = format!(
                "{NAME}: {name} is not selected in this run, so it was not filled in. Check the env files that the \
                 app reads and those that `{COMMAND} run` was started with. The request was not sent\n"
            );
            return Ok(reply(StatusCode::FORBIDDEN, text));
        }
        Err(Refusal::Header(name, header, right)) => {
            let text = format!("{NAME}: {name} is only sent in {right}, not in {header}. The request was not sent\n");
            return Ok(reply(StatusCode::BAD_REQUEST, text));
        }
    };

    let mut names = used.clone();
    names.sort();
    names.dedup();
    let mut sent = Sent { shared: shared.clone(), session: session.clone(), host: host.clone(), names };
    let host_of_key = host.clone();
    let ended = move || -> Ended {
        // A connection without a key is not the human's concern.
        if used.is_empty() {
            Box::pin(std::future::pending())
        } else {
            Box::pin(session.clone().ended(host_of_key.clone(), used.clone()))
        }
    };
    let answer = tokio::select! {
        answer = shared.client.request(req) => answer,
        _ = ended() => {
            let text = format!("{NAME}: the access to the key ended while the request was open\n");
            return Ok(reply(StatusCode::FORBIDDEN, text));
        }
    };
    if answer.as_ref().is_err_and(|e| e.is_connect()) {
        sent.names.clear();
    }
    drop(sent);
    let Ok(mut res) = answer else {
        return Ok(reply(StatusCode::BAD_GATEWAY, format!("{NAME}: the request to the host failed\n")));
    };
    let hidden = |how: &str| {
        let text =
            format!("{NAME}: {host} answered with {how}, which cannot be searched for the key. The answer is lost\n");
        Ok(reply(StatusCode::BAD_GATEWAY, text))
    };
    let mask = Arc::new(mask);
    let mut unpack = None;
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let to = res.headers().get(header::UPGRADE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        if !to.eq_ignore_ascii_case("websocket") {
            return hidden("another protocol");
        }
        let (server_side, mask, ended) = (upgrade::on(&mut res), mask.clone(), ended());
        tokio::spawn(async move {
            if let (Ok(c), Ok(s)) = tokio::join!(client_side, server_side) {
                let (mut from_client, mut to_client) = tokio::io::split(TokioIo::new(c));
                let (mut from_host, mut to_host) = tokio::io::split(TokioIo::new(s));
                let up = async {
                    tokio::io::copy(&mut from_client, &mut to_host).await?;
                    to_host.shutdown().await
                };
                let down = async {
                    relay_messages(&mut from_host, &mut to_client, &mask).await?;
                    to_client.shutdown().await
                };
                tokio::select! {
                    _ = async { tokio::try_join!(up, down) } => {}
                    _ = ended => {}
                }
            }
        });
    } else if !res.body().is_end_stream() {
        unpack = match Unpack::of(res.headers()) {
            Ok(unpack) => unpack,
            Err(Unknown) => return hidden("another compression than gzip or deflate"),
        };
        if unpack.is_some() {
            for h in [header::CONTENT_ENCODING, header::CONTENT_LENGTH] {
                res.headers_mut().remove(h);
            }
        }
    }
    mask.headers(res.headers_mut());
    // The text after the status code, which a server can choose too.
    res.extensions_mut().remove::<hyper::ext::ReasonPhrase>();
    Ok(res.map(|b| Until { body: Masked::new(b, mask, unpack), ended: ended() }.boxed()))
}

type Ended = Pin<Box<dyn Future<Output = ()> + Send + Sync>>;

/// An answer that breaks off when the project loses its access.
struct Until<B> {
    body: B,
    ended: Ended,
}

impl<B: hyper::body::Body<Error = crate::BoxError> + Unpin> hyper::body::Body for Until<B> {
    type Data = B::Data;
    type Error = crate::BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<B::Data>, crate::BoxError>>> {
        if self.ended.as_mut().poll(cx).is_ready() {
            // It must not be polled again.
            self.ended = Box::pin(std::future::pending());
            return Poll::Ready(Some(Err("the access ended".into())));
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_placeholders_and_references() {
        let grant = Grant { hosts: vec![], daily_limit: 1, expires: None, shared: false };
        let (name, value) = ("A_KEY".to_owned(), Some("real".to_owned().into()));
        let secret = SessionSecret { name, placeholder: "placeholder_1".into(), value, grant };
        let fill = |text| secret.fill(text).map(|t| t.to_string());
        for text in ["Key placeholder_1", "Key secret://A_KEY"] {
            assert_eq!(fill(text).as_deref(), Some("Key real"), "{text}");
        }
        assert_eq!(fill("secret://A_KEY_2, secret://A_KEY:x").as_deref(), Some("secret://A_KEY_2, real:x"));
        for text in ["secret://A_KEY_2", "secret://A_KEY2", "secret://B_KEY", "A_KEY", ""] {
            assert_eq!(fill(text), None, "{text}");
        }
    }

    #[test]
    fn finds_the_names_of_references() {
        let names: Vec<_> =
            references("Key secret://A_KEY, secret://A_KEY_2:x secret://B secret://lower secret://").collect();
        assert_eq!(names, ["A_KEY", "A_KEY_2", "B"]);
        assert_eq!(references("secret://A_KEYx").count(), 0);
    }

    #[test]
    fn only_headers_for_authentication_get_a_key() {
        for ok in [
            "authorization",
            "x-api-key",
            "xi-api-key",
            "x-goog-api-key",
            "apikey",
            "api-key",
            "private-token",
            "x-shopify-access-token",
            "x-auth-key",
        ] {
            assert!(authenticates(ok), "{ok}");
        }
        for bad in [
            "access-control-request-headers",
            "access-control-request-method",
            "origin",
            "x-request-id",
            "user-agent",
            "cookie",
            "content-type",
            "idempotency-key",
            "sec-websocket-key",
            "sec-websocket-protocol",
            "x-csrf-token",
            "x-monkey",
        ] {
            assert!(!authenticates(bad), "{bad}");
        }
    }

    #[test]
    fn hosts() {
        for ok in ["fal.run", "queue.fal.run"] {
            assert!(host_covers("*.fal.run", ok), "{ok}");
        }
        for bad in ["evilfal.run", "fal.run.evil.com", "run"] {
            assert!(!host_covers("*.fal.run", bad), "{bad}");
        }
        assert!(!host_covers("fal.run", "queue.fal.run"));
    }
}

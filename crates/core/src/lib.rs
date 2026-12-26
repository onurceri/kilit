//! Policy, approvals and the proxy. Nothing here knows about an operating
//! system or a user interface; those arrive through [`Vault`] and [`Approver`].

mod broker;
mod files;
mod history;
mod mask;
mod proxy;
mod server;
mod store;
mod usage;

pub use broker::Broker;
pub use files::{FileVault, Seal, save_private};
pub use proxy::Upstream;
pub use server::{Listener, Service, serve};

use kilit_protocol::{Ask, DEFAULT_DAILY_LIMIT, Proof, Response, Rules, host_covers, now};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A stored secret and who may use it. Grants live beside the value rather than
/// in the project, where an agent could edit them.
#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub value: Zeroizing<String>,
    #[serde(default)]
    pub rules: Rules,
    /// Where the human said the key belongs. Empty for keys of old versions.
    #[serde(default)]
    hosts: Vec<String>,
    /// For a key that never asks: where any project may use it, because the
    /// human said so when they saved it.
    #[serde(default)]
    everyone: Option<Grant>,
    /// By project path.
    #[serde(default)]
    pub grants: BTreeMap<String, Grant>,
    /// Kept beside the value, because another program may be able to delete or
    /// forge what is stored elsewhere, but it cannot do without the key itself.
    #[serde(default)]
    pub usage: Usage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredGrant")]
pub struct Grant {
    pub hosts: Vec<String>,
    pub daily_limit: u32,
    /// In seconds since 1970.
    pub expires: Option<u64>,
    /// The project got it without asking. An agent can make up any number of projects, so
    /// all their uses count together, also after the key's rules changed.
    pub shared: bool,
}

/// Versions before 0.1.0 stored only the hosts.
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredGrant {
    Hosts(Vec<String>),
    Full {
        hosts: Vec<String>,
        daily_limit: u32,
        #[serde(default)]
        expires: Option<u64>,
        #[serde(default)]
        shared: bool,
    },
}

impl From<StoredGrant> for Grant {
    fn from(stored: StoredGrant) -> Self {
        match stored {
            StoredGrant::Hosts(hosts) => {
                Grant { hosts, daily_limit: DEFAULT_DAILY_LIMIT, expires: None, shared: false }
            }
            StoredGrant::Full { hosts, daily_limit, expires, shared } => Grant { hosts, daily_limit, expires, shared },
        }
    }
}

impl Grant {
    pub fn live(&self) -> bool {
        self.expires.is_none_or(|at| now() < at)
    }
}

impl Entry {
    pub fn new(value: Zeroizing<String>, rules: Rules) -> Self {
        Self { value, rules, hosts: vec![], everyone: None, grants: BTreeMap::new(), usage: Usage::default() }
    }

    pub fn belongs_to(mut self, hosts: Vec<String>) -> Self {
        self.hosts = hosts;
        self
    }

    /// Where the key belongs, as far as we know.
    pub fn hosts(&self) -> Vec<String> {
        if !self.hosts.is_empty() {
            return self.hosts.clone();
        }
        let used: BTreeSet<_> = self.grants.values().flat_map(|g| g.hosts.iter().cloned()).collect();
        used.into_iter().collect()
    }

    /// Those of the hosts where the key does not belong.
    pub fn unfamiliar(&self, hosts: &[String]) -> Vec<String> {
        let known = self.hosts();
        hosts.iter().filter(|h| !known.iter().any(|k| host_covers(k, h))).cloned().collect()
    }

    /// The access a project has now.
    pub fn live(&self, project: &str) -> Option<&Grant> {
        self.grants.get(project).filter(|g| g.live())
    }

    pub fn missing(&self, project: &str, hosts: &[String]) -> Vec<String> {
        let have = self.live(project);
        hosts.iter().filter(|h| !have.is_some_and(|g| g.hosts.contains(h))).cloned().collect()
    }

    /// Adds hosts, sets the limit and starts the time anew.
    pub fn grant(&mut self, project: &str, hosts: &[String], daily_limit: u32) {
        // Expired hosts must not come back with a new one.
        self.grants.retain(|_, g| g.live());
        let missing = self.missing(project, hosts);
        let mut all = self.grants.remove(project).map_or(Vec::new(), |g| g.hosts);
        all.extend(missing);
        self.grants
            .insert(project.into(), Grant { hosts: all, daily_limit, expires: self.rules.expires(), shared: false });
    }

    /// What counts towards a project's limit if that is not only its own use.
    pub fn used_by_all(&self, project: &str) -> Option<u32> {
        let shared = self.rules.ask == Ask::Never || self.grants.get(project).is_some_and(|g| g.shared);
        shared.then(|| self.usage.today_in_all())
    }

    /// The human's consent that covers these hosts, for a key that never asks:
    /// to another project, or to all of them. The one that lasts longest.
    pub fn covering(&self, hosts: &[String]) -> Option<Grant> {
        let covers = |g: &&Grant| g.live() && hosts.iter().all(|h| g.hosts.iter().any(|p| host_covers(p, h)));
        self.grants.values().chain(&self.everyone).filter(covers).max_by_key(|g| g.expires.unwrap_or(u64::MAX)).cloned()
    }
}

/// How often each project used a secret on one day.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Days since 1970, in UTC.
    pub day: u64,
    /// By project path.
    pub counts: BTreeMap<String, u32>,
}

/// Where secrets are kept. Calls may block.
pub trait Vault: Send + Sync + 'static {
    /// Names of all saved secrets.
    fn names(&self) -> Result<Vec<String>, String>;
    fn get(&self, name: &str) -> Result<Option<Entry>, String>;
    fn put(&self, name: &str, entry: &Entry) -> Result<(), String>;
    fn delete(&self, name: &str) -> Result<(), String>;
    /// Deletes all secrets, and what old versions stored beside them.
    fn clear(&self) -> Result<(), String> {
        self.names()?.iter().try_for_each(|name| self.delete(name))
    }
    /// Whether secrets cannot be read or saved before `unlock`. Their names can.
    fn locked(&self) -> bool {
        false
    }
    /// Asks the human, who may say no. Nothing else here waits for them.
    fn unlock(&self) -> Result<bool, String> {
        Ok(true)
    }
}

/// The program at the other end of a connection.
#[derive(Clone)]
pub struct Peer {
    /// Whose secrets it can reach. Verified by the operating system.
    pub user: String,
    pub pid: Option<u32>,
    /// Runs with administrator rights.
    pub admin: bool,
    /// A name to show. A hostile program can pick any.
    pub description: String,
    pub(crate) questions: Option<mpsc::Sender<(Response, oneshot::Sender<Proof>)>>,
}

impl Peer {
    pub fn new(user: String, pid: Option<u32>, admin: bool, description: String) -> Self {
        Self { user, pid, admin, description, questions: None }
    }

    /// Has the client sign a challenge. Blocks; for use in an [`Approver`].
    pub fn prove(&self, credential: Vec<u8>, challenge: Vec<u8>, reason: &str) -> Option<Proof> {
        let (tx, rx) = oneshot::channel();
        let question = Response::Challenge { credential, challenge, reason: reason.into() };
        self.questions.as_ref()?.blocking_send((question, tx)).ok()?;
        rx.blocking_recv().ok()
    }
}

/// Proves that the human agrees, in a way an agent cannot do itself. May block.
pub trait Approver: Send + Sync + 'static {
    /// Whether the system prompt explains itself and can appear at any moment.
    /// Otherwise the human first answers in the window or terminal.
    fn direct(&self) -> bool;

    fn authenticate(&self, peer: &Peer, reason: &str) -> Result<bool, String>;

    fn enroll(&self, _: &Peer, _credential: Vec<u8>, _public_key: Vec<u8>) -> Result<(), String> {
        Err("this system needs no enrollment".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_grants_from_version_0_1_0() {
        let old = r#"{"value":"v","grants":{"/app":["*.fal.run"]}}"#;
        let entry: Entry = serde_json::from_str(old).unwrap();
        let grant =
            Grant { hosts: vec!["*.fal.run".into()], daily_limit: DEFAULT_DAILY_LIMIT, expires: None, shared: false };
        assert_eq!(entry.grants["/app"], grant);
        let again: Entry = serde_json::from_str(&serde_json::to_string(&entry).unwrap()).unwrap();
        assert_eq!(again.grants["/app"], grant);
        assert_eq!(again.rules, Rules::default());
    }

    #[test]
    fn expired_hosts_do_not_come_back() {
        let hosts = |h: &str| vec![h.to_owned()];
        let mut entry = Entry::new("v".to_owned().into(), Rules::default());
        entry.grant("/app", &hosts("a.com"), 5);
        entry.grants.get_mut("/app").unwrap().expires = Some(now());
        assert!(entry.live("/app").is_none() && entry.covering(&hosts("a.com")).is_none());
        assert_eq!(entry.missing("/app", &hosts("a.com")), hosts("a.com"));
        entry.grant("/app", &hosts("b.com"), 5);
        assert_eq!(entry.live("/app").unwrap().hosts, hosts("b.com"));
    }
}

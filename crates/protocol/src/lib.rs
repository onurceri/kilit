//! Messages between the background service and its clients: one JSON line each
//! way over a local socket or named pipe.

pub mod brand;
pub mod history;
mod rules;

pub use rules::{Ask, DAY, HOUR, Rules, left, now, parse_lasts, span};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

pub const MAX_LINE: u64 = 64 * 1024;

/// Starts a reference to a secret in a `.env` file: `secret://FAL_KEY`.
pub const SCHEME: &str = "secret://";

/// Requests that change something (not GET or HEAD) a project may send per day with one secret.
pub const DEFAULT_DAILY_LIMIT: u32 = 100;
pub const MAX_DAILY_LIMIT: u32 = 1_000_000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Ask for a secret to be usable by a project on some hosts.
    Access {
        name: String,
        project: String,
        hosts: Vec<String>,
    },
    /// Ask for a new value of a secret that the project can use, because the saved
    /// one does not work. Who may use it, and where, stays the same.
    Replace {
        name: String,
        project: String,
    },
    /// List requests that wait for a human. With `seen`, blocks until something
    /// changed since that revision, or for some seconds.
    Pending {
        seen: Option<u64>,
    },
    /// Allow a waiting request. `value` is needed unless the secret is already
    /// saved, and for a replacement. The service still authenticates the human.
    Approve {
        id: u64,
        value: Option<Zeroizing<String>>,
        daily_limit: u32,
        /// For a new key. A saved or replaced one keeps its own.
        #[serde(default)]
        rules: Rules,
    },
    Deny {
        id: u64,
    },
    /// Save a key before any agent asks for it. No project may use it yet.
    Add {
        name: String,
        value: Zeroizing<String>,
        /// Where the key belongs. Others need a warning.
        hosts: Vec<String>,
        rules: Rules,
    },
    /// List what a project may use.
    List {
        project: String,
    },
    /// List every saved secret and who may use it, for the human.
    Overview,
    /// Have the human unlock the saved keys. Every request that needs them does that, too,
    /// but not `Overview`.
    Unlock,
    /// Change a project's daily limit. Raising it needs the human.
    Limit {
        name: String,
        project: String,
        daily_limit: u32,
    },
    /// Change when the human is asked about a key and when access expires.
    /// Loosening either needs the human.
    Rules {
        name: String,
        rules: Rules,
    },
    /// Take a project's access away.
    Revoke {
        name: String,
        project: String,
    },
    Remove {
        name: String,
    },
    /// Delete every saved secret, and the history.
    Clear,
    /// What happened with the keys, at most `limit` events of it.
    History {
        filter: history::Filter,
        limit: u32,
    },
    /// Go on or stop writing the history. Stopping needs the human.
    KeepHistory {
        on: bool,
    },
    /// Delete the history and nothing else. Needs the human.
    ClearHistory,
    /// Start a proxy session that lives as long as this connection. `refs` maps
    /// variable names to secret names.
    Session {
        project: String,
        refs: BTreeMap<String, String>,
    },
    /// Answers `Response::Challenge`.
    Proof(Proof),
    /// Register the credential that signs challenges. Only for the installer.
    Enroll {
        credential: Vec<u8>,
        public_key: Vec<u8>,
    },
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ready,
    /// Nobody decided yet. Sending the same request again resumes the wait.
    Waiting,
    Denied,
    Done,
    Pending {
        revision: u64,
        items: Vec<PendingItem>,
    },
    Granted {
        items: Vec<GrantedItem>,
    },
    Overview {
        items: Vec<OverviewItem>,
        /// Only the names are right, until `Request::Unlock`.
        #[serde(default)]
        locked: bool,
    },
    Session {
        proxy: String,
        ca_pem: String,
        env: BTreeMap<String, String>,
    },
    History(history::History),
    /// Where the service cannot ask the human itself, the client signs this
    /// with the credential, sends `Request::Proof`, and gets the real answer.
    Challenge {
        credential: Vec<u8>,
        challenge: Vec<u8>,
        reason: String,
    },
    Error {
        message: String,
    },
}

/// A WebAuthn assertion.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Proof {
    pub authenticator_data: Vec<u8>,
    pub client_data: Vec<u8>,
    pub signature: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PendingItem {
    pub id: u64,
    pub name: String,
    pub project: String,
    pub hosts: Vec<String>,
    /// The program that asked, as far as we can tell.
    pub requester: String,
    /// The value is already stored, so only consent is missing.
    pub saved: bool,
    /// The project's limit so far, or the usual one.
    pub daily_limit: u32,
    /// Only for one `run`, by a project that already has access.
    pub run: bool,
    /// A new value for a saved key. Nothing else about it changes, and `hosts` are
    /// all those where any project may use it.
    #[serde(default)]
    pub replace: bool,
    /// Where a saved key belongs so far.
    pub known: Vec<String>,
    /// Those of the requested hosts that are not among them.
    pub unfamiliar: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GrantedItem {
    pub name: String,
    pub rules: Rules,
    pub hosts: Vec<String>,
    /// In seconds since 1970.
    pub expires: Option<u64>,
    pub daily_limit: u32,
    pub used_today: u32,
    /// What counts towards the limit instead, if other projects share it.
    #[serde(default)]
    pub used_by_all: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OverviewItem {
    pub name: String,
    /// Where the key belongs.
    pub hosts: Vec<String>,
    pub rules: Rules,
    pub projects: Vec<ProjectAccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectAccess {
    pub project: String,
    pub hosts: Vec<String>,
    /// In seconds since 1970.
    pub expires: Option<u64>,
    pub daily_limit: u32,
    pub used_today: u32,
    /// What counts towards the limit instead, if other projects share it.
    #[serde(default)]
    pub used_by_all: Option<u32>,
}

impl ProjectAccess {
    /// The uses that count towards the limit.
    pub fn counted(&self) -> u32 {
        self.used_by_all.unwrap_or(self.used_today)
    }
}

/// Whether a permission for `pattern` includes `host`, which can be a pattern
/// itself. `*.fal.run` also covers `fal.run`.
pub fn host_covers(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(base) => {
            let host = host.strip_prefix("*.").unwrap_or(host);
            host.strip_suffix(base).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        }
        None => host == pattern,
    }
}

/// Names look like environment variables: `FAL_KEY`.
pub fn valid_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Accepts `api.example.com` and `*.example.com`, but not `*.com`.
pub fn valid_host(host: &str) -> bool {
    let labels: Vec<_> = host.strip_prefix("*.").unwrap_or(host).split('.').collect();
    labels.len() >= 2
        && labels
            .iter()
            .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
        && labels[labels.len() - 1].starts_with(|c: char| c.is_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        for ok in ["fal.run", "*.fal.run", "queue.fal.run"] {
            assert!(valid_host(ok), "{ok}");
        }
        for bad in
            ["", "*", "*.com", "localhost", "https://fal.run", "fal.run/x", "fal.run:443", "1.2.3.4", "a..b", "Fal.run"]
        {
            assert!(!valid_host(bad), "{bad}");
        }
    }

    #[test]
    fn hosts_cover_others() {
        for (pattern, host) in [("*.fal.run", "fal.run"), ("*.fal.run", "a.b.fal.run"), ("*.fal.run", "*.b.fal.run")] {
            assert!(host_covers(pattern, host), "{pattern} {host}");
        }
        for (pattern, host) in [("*.fal.run", "evilfal.run"), ("fal.run", "a.fal.run"), ("fal.run", "*.fal.run")] {
            assert!(!host_covers(pattern, host), "{pattern} {host}");
        }
    }

    #[test]
    fn names() {
        assert!(valid_name("FAL_KEY"));
        for bad in ["", "fal", "1KEY", "A B", "A\u{1b}[2J", "A=B"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }
}

use crate::{Entry, Vault};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::watch;

/// The vault, with one change at a time. Calls block.
#[derive(Clone)]
pub(crate) struct Store {
    pub vault: Arc<dyn Vault>,
    lock: Arc<Mutex<()>>,
    /// Goes up whenever something changes that a window shows.
    pub revision: watch::Sender<u64>,
}

impl Store {
    pub fn new(vault: Arc<dyn Vault>) -> Self {
        Self { vault, lock: Default::default(), revision: watch::channel(1).0 }
    }

    /// Nothing changes in the vault while this is held. Not for as long as a human needs.
    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap()
    }

    /// Saves everything but the usage, which may have gone up since the entry was read.
    pub fn save(&self, _: &MutexGuard<'_, ()>, name: &str, entry: &mut Entry) -> Result<(), String> {
        if let Some(now) = self.vault.get(name)? {
            entry.usage = now.usage;
        }
        self.vault.put(name, entry)
    }

    /// Counts one use before it happens, so that no crash can lose it. If the limit is
    /// reached, returns whose uses it counts.
    pub fn count(&self, name: &str, project: &str, limit: u32) -> Result<Option<&'static str>, String> {
        let _guard = self.lock();
        let mut entry = self.vault.get(name)?.ok_or("the key is gone")?;
        let all = entry.used_by_all(project);
        if all.unwrap_or_else(|| entry.usage.today(project)) >= limit {
            return Ok(Some(if all.is_some() { "for all projects together" } else { "for this project" }));
        }
        entry.usage.count(project);
        self.vault.put(name, &entry)?;
        self.revision.send_modify(|r| *r += 1);
        Ok(None)
    }
}

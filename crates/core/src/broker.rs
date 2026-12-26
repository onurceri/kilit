use crate::history::Log;
use crate::proxy::{Proxy, Session, SessionSecret, Upstream};
use crate::store::Store;
use crate::{Approver, Entry, Grant, Peer, Vault};
use kilit_protocol::brand::{COMMAND, NAME};
use kilit_protocol::history::{Filter, Happened, Reason, tool};
use kilit_protocol::{
    Ask, DEFAULT_DAILY_LIMIT, GrantedItem, MAX_DAILY_LIMIT, OverviewItem, PendingItem, ProjectAccess, Response, Rules,
    span, valid_host, valid_name,
};
use kilit_providers::covers_strangers;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zeroize::Zeroizing;

/// How long a refused request stays refused, so that an agent cannot nag.
const DENIAL: Duration = Duration::from_secs(60);

/// How often events that ended are taken out of the history's file.
const TIDY: Duration = Duration::from_secs(10 * 60);
/// After this many refusals nothing new is asked for a while, whatever it is about. The
/// project, the key and the hosts of a question do not matter, because an agent picks them.
const REFUSALS: usize = 3;
const QUIET: Duration = Duration::from_secs(10 * 60);

/// Secret, project, hosts, and whether it was for one run or for a new value.
type Key = (String, String, Vec<String>, bool, bool);

fn key(item: &PendingItem) -> Key {
    (item.name.clone(), item.project.clone(), item.hosts.clone(), item.run, item.replace)
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Open,
    Approved,
    Denied,
}

struct Pending {
    item: PendingItem,
    /// The system's own prompt asks, and no window has to.
    direct: bool,
    outcome: watch::Sender<Outcome>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
    denied: HashMap<Key, Instant>,
    /// When the human said no to the system's prompt, and in the window.
    prompts: Vec<Instant>,
    window: Vec<Instant>,
    /// When the system's last prompt closed.
    closed: Option<Instant>,
    /// How often the human did not want to unlock the saved keys.
    stayed_locked: u64,
}

/// An error while the human had enough of these refusals.
fn enough<'a>(refusals: impl Iterator<Item = &'a Instant>) -> Result<(), String> {
    let mut recent: Vec<_> = refusals.map(Instant::elapsed).filter(|ago| *ago < QUIET).collect();
    recent.sort();
    let Some(ago) = recent.get(REFUSALS - 1) else { return Ok(()) };
    let minutes = (QUIET - *ago).as_secs().div_ceil(60);
    Err(format!(
        "{REFUSALS} requests were declined, so {NAME} asks nothing more for {}. An agent must not retry, but check with \
         the human",
        if minutes == 1 { "a minute".into() } else { format!("{minutes} minutes") }
    ))
}

impl State {
    fn is_denied(&mut self, item: &PendingItem) -> bool {
        self.denied.retain(|_, at| at.elapsed() < DENIAL);
        self.denied.contains_key(&key(item))
    }

    fn add(&mut self, item: PendingItem, direct: bool) -> Result<(u64, watch::Receiver<Outcome>), String> {
        if self.pending.len() >= 20 {
            return Err("too many requests are waiting for the human".into());
        }
        self.next_id += 1;
        let id = self.next_id;
        let (tx, rx) = watch::channel(Outcome::Open);
        self.pending.insert(id, Pending { item: PendingItem { id, ..item }, direct, outcome: tx });
        Ok((id, rx))
    }
}

/// Everything that belongs to one user of the computer.
pub struct Broker {
    store: Store,
    approver: Arc<dyn Approver>,
    /// Serialises authentication prompts together with the change they allow.
    change: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    proxy: Proxy,
    log: Arc<Log>,
    wait: Duration,
    pause: Duration,
}

impl Broker {
    /// `wait` limits how long one access request blocks before it reports `Waiting`.
    /// `pause` is the least time between two prompts of the system.
    /// The history is kept in the file `history`.
    pub async fn new(
        vault: Arc<dyn Vault>,
        history: PathBuf,
        approver: Arc<dyn Approver>,
        upstream: Upstream,
        wait: Duration,
        pause: Duration,
    ) -> io::Result<Arc<Self>> {
        let store = Store::new(vault);
        let log = blocking(move || Arc::new(Log::open(history))).await.map_err(io::Error::other)?;
        // Events also end while nothing happens.
        let weak = Arc::downgrade(&log);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TIDY).await;
                let Some(log) = weak.upgrade() else { return };
                let _ = blocking(move || log.tidy()).await;
            }
        });
        Ok(Arc::new(Self {
            approver,
            change: Default::default(),
            state: Default::default(),
            proxy: Proxy::start(upstream, store.clone(), log.clone()).await?,
            store,
            log,
            wait,
            pause,
        }))
    }

    async fn load(&self, name: &str) -> Result<Option<Entry>, String> {
        let (vault, name) = (self.store.vault.clone(), name.to_owned());
        blocking(move || vault.get(&name)).await?
    }

    async fn save(self: &Arc<Self>, name: &str, mut entry: Entry) -> Result<(), String> {
        let (broker, name) = (self.clone(), name.to_owned());
        // Vault and running commands change together, or a command that starts now
        // could keep what was just taken away.
        blocking(move || {
            let guard = broker.store.lock();
            broker.store.save(&guard, &name, &mut entry)?;
            broker.proxy.update(&name, &entry);
            broker.touch();
            Ok(())
        })
        .await?
    }

    /// Requests that waited for a new key only need consent once it is saved, and
    /// need a value again once it is deleted.
    fn saved(&self, name: &str, entry: Option<&Entry>) {
        let mut pointless = Vec::new();
        for p in self.state.lock().unwrap().pending.values_mut().filter(|p| p.item.name == name) {
            if p.item.replace || p.item.run {
                pointless.extend(entry.is_none().then_some(p.item.id));
            } else {
                p.item.saved = entry.is_some();
                p.item.known = entry.map_or(vec![], Entry::hosts);
                p.item.unfamiliar = entry.map_or(vec![], |e| e.unfamiliar(&p.item.hosts));
            }
        }
        for id in pointless {
            self.finish(id, Outcome::Denied);
        }
        self.touch();
    }

    /// Every prompt of the system starts here, one at a time.
    async fn authenticate(&self, peer: &Peer, reason: String) -> Result<bool, String> {
        let (approver, peer) = (self.approver.clone(), peer.clone());
        self.prompt(move || approver.authenticate(&peer, &reason)).await
    }

    /// Has the human unlock the saved keys, if that is still needed.
    pub async fn unlock(self: &Arc<Self>) -> Result<(), String> {
        let broker = self.clone();
        // On its own, so that the next prompt waits for this one even if the program that
        // caused it is gone.
        let unlocked = tokio::spawn(async move { broker.unlock_now().await });
        match tokio::time::timeout(self.wait, unlocked).await {
            Ok(result) => result.map_err(|_| "internal error")?,
            Err(_) => Err("the saved keys are locked, and nobody answered. Tell the human, then try again".into()),
        }
    }

    async fn unlock_now(&self) -> Result<(), String> {
        const DECLINED: &str =
            "the saved keys are locked, and the human did not unlock them. Do not retry; check with them";
        let vault = self.store.vault.clone();
        if !vault.locked() {
            return Ok(());
        }
        let before = self.state.lock().unwrap().stayed_locked;
        let _guard = self.change.lock().await;
        // Another request may have asked meanwhile. Its answer counts for this one, too.
        if !vault.locked() {
            return Ok(());
        }
        if self.state.lock().unwrap().stayed_locked != before {
            return Err(DECLINED.into());
        }
        if !self.prompt(move || vault.unlock()).await? {
            self.state.lock().unwrap().stayed_locked += 1;
            return Err(DECLINED.into());
        }
        self.touch();
        Ok(())
    }

    /// Shows a prompt of the system. The caller holds `change`, so there is one at a time.
    async fn prompt(&self, ask: impl FnOnce() -> Result<bool, String> + Send + 'static) -> Result<bool, String> {
        // Not those in the window, where the human may be about to allow the next one.
        let closed = {
            let state = self.state.lock().unwrap();
            enough(state.prompts.iter())?;
            state.closed
        };
        // An agent can send an answer in the human's place, right after they gave another.
        // A touch that was meant for that one must not count for this one, too.
        if let Some(left) = closed.and_then(|at| self.pause.checked_sub(at.elapsed())) {
            tokio::time::sleep(left).await;
        }
        let answer = blocking(ask).await;
        let mut state = self.state.lock().unwrap();
        state.closed = Some(Instant::now());
        let agreed = answer??;
        if agreed {
            state.prompts.clear();
            state.window.clear();
        } else {
            state.prompts.retain(|at| at.elapsed() < QUIET);
            state.prompts.push(Instant::now());
        }
        Ok(agreed)
    }

    fn touch(&self) {
        self.store.revision.send_modify(|r| *r += 1);
    }

    pub async fn access(
        self: &Arc<Self>,
        peer: Peer,
        name: String,
        project: String,
        mut hosts: Vec<String>,
    ) -> Result<Response, String> {
        check_name_and_hosts(&name, &mut hosts)?;
        // The human reads this path, so it must not be able to disguise itself.
        if !Path::new(&project).is_absolute() || project.len() > 1024 || !can_be_shown(&project) {
            return Err("unsupported project path; it is too long or has invisible characters".into());
        }

        let mut entry = self.load(&name).await?;
        if entry.as_ref().is_some_and(|e| e.rules.ask == Ask::Never && !e.missing(&project, &hosts).is_empty()) {
            entry = self.share(&peer, &name, &project, &hosts).await?;
        }
        let saved = entry.is_some();
        // An expired one still says which limit the human chose.
        let grant = entry.as_ref().and_then(|e| e.grants.get(&project));
        let daily_limit = grant.map_or(DEFAULT_DAILY_LIMIT, |g| g.daily_limit);
        if let Some(e) = &entry {
            hosts = e.missing(&project, &hosts);
            if hosts.is_empty() {
                return Ok(Response::Ready);
            }
        }
        let (known, unfamiliar) = entry.as_ref().map_or_else(Default::default, |e| (e.hosts(), e.unfamiliar(&hosts)));
        // The system's prompt has no room for a proper warning.
        let direct = saved && unfamiliar.is_empty() && self.approver.direct();

        let item = PendingItem {
            id: 0,
            name,
            project,
            hosts,
            requester: requester(&peer),
            saved,
            daily_limit,
            run: false,
            replace: false,
            known,
            unfamiliar,
        };
        self.ask(peer, item, direct).await
    }

    /// Asks the human for a new value of a key that the project can use. The old one
    /// stays until they enter it.
    pub async fn replace(self: &Arc<Self>, peer: Peer, name: String, project: String) -> Result<Response, String> {
        let entry = if valid_name(&name) { self.load(&name).await? } else { None };
        let Some((entry, daily_limit)) = entry.and_then(|e| e.live(&project).map(|g| g.daily_limit).map(|l| (e, l)))
        else {
            return Err(no_access(&name));
        };
        let item = PendingItem {
            id: 0,
            name,
            project,
            // The new value goes wherever the old one did, also for other projects.
            hosts: entry.hosts(),
            requester: requester(&peer),
            saved: false,
            daily_limit,
            run: false,
            replace: true,
            known: vec![],
            unfamiliar: vec![],
        };
        self.ask(peer, item, false).await
    }

    /// Waits for the human's answer, together with everyone who asks for the same.
    async fn ask(self: &Arc<Self>, peer: Peer, item: PendingItem, direct: bool) -> Result<Response, String> {
        let (daily_limit, asked) = (item.daily_limit, item.clone());
        let (mut outcome, new) = {
            let mut state = self.state.lock().unwrap();
            if state.is_denied(&item) {
                return Ok(Response::Denied);
            }
            if let Some(p) = state.pending.values().find(|p| key(&p.item) == key(&item)) {
                (p.outcome.subscribe(), None)
            } else {
                enough(state.prompts.iter().chain(&state.window))?;
                let (id, outcome) = state.add(item, direct)?;
                (outcome, Some(id))
            }
        };
        if let Some(id) = new {
            self.record(Happened::Requested, &asked);
            self.put_to_human(peer, id, direct, daily_limit);
        }
        let decided = tokio::time::timeout(self.wait, outcome.wait_for(|o| *o != Outcome::Open)).await;
        Ok(match decided {
            Ok(Ok(o)) if *o == Outcome::Approved => Response::Ready,
            Ok(_) => Response::Denied,
            Err(_) => Response::Waiting,
        })
    }

    /// Asks with the system's prompt if that explains itself, or else in the window.
    fn put_to_human(self: &Arc<Self>, peer: Peer, id: u64, direct: bool, daily_limit: u32) {
        if !direct {
            return self.touch();
        }
        let broker = self.clone();
        tokio::spawn(async move {
            let answer = broker.approve(&peer, id, None, daily_limit, Rules::default()).await;
            if answer != Ok(true)
                && let Some(item) = broker.finish(id, Outcome::Denied)
                && answer == Ok(false)
            {
                broker.record(Happened::Declined, &item);
            }
        });
    }

    /// Gives a project the access to a key that another project already has.
    /// Ends together with it, so that nobody can prolong access without the human.
    async fn share(
        self: &Arc<Self>,
        peer: &Peer,
        name: &str,
        project: &str,
        hosts: &[String],
    ) -> Result<Option<Entry>, String> {
        let _guard = self.change.lock().await;
        // Read again under the lock: the human may have just changed the rules.
        let Some(mut entry) = self.load(name).await? else { return Ok(None) };
        let source = entry.covering(hosts).filter(|_| entry.rules.ask == Ask::Never);
        if let Some(source) = source {
            let limit = entry.grants.get(project).map_or(source.daily_limit, |g| g.daily_limit);
            entry.grant(project, hosts, limit);
            let grant = entry.grants.get_mut(project).unwrap();
            (grant.expires, grant.shared) = (source.expires, true);
            self.save(name, entry.clone()).await?;
            let tool = tool(&peer.description);
            self.log.add(Happened::Approved, name, project, tool, hosts, Some(Reason::Rule));
        }
        Ok(Some(entry))
    }

    /// Waits until the human allows one run to use a key.
    async fn allow_run(self: &Arc<Self>, peer: &Peer, name: &str, project: &str) -> Result<(), String> {
        let entry = self.load(name).await?;
        let Some(grant) = entry.as_ref().filter(|e| e.rules.ask == Ask::EveryRun).and_then(|e| e.live(project)) else {
            return Ok(());
        };
        let daily_limit = grant.daily_limit;
        let item = PendingItem {
            id: 0,
            name: name.into(),
            project: project.into(),
            hosts: grant.hosts.clone(),
            requester: requester(peer),
            saved: true,
            daily_limit,
            run: true,
            replace: false,
            known: vec![],
            unfamiliar: vec![],
        };
        let direct = self.approver.direct();
        const DECLINED: &str = "the human declined this run; do not try again without checking with them";
        // Unlike requests for access, two runs never share one answer.
        let (id, mut outcome) = {
            let mut state = self.state.lock().unwrap();
            if state.is_denied(&item) {
                return Err(DECLINED.into());
            }
            enough(state.prompts.iter().chain(&state.window))?;
            state.add(item.clone(), direct)?
        };
        self.record(Happened::Requested, &item);
        let _withdraw = Withdraw { broker: self, id };
        self.put_to_human(peer.clone(), id, direct, daily_limit);
        match tokio::time::timeout(self.wait, outcome.wait_for(|o| *o != Outcome::Open)).await {
            Ok(Ok(o)) if *o == Outcome::Approved => Ok(()),
            Ok(_) => Err(DECLINED.into()),
            Err(_) => Err(format!(
                "{name} needs the human's approval for every run, and nobody answered. Tell the human, then run it again"
            )),
        }
    }

    /// Requests that a window or terminal has to answer.
    pub async fn pending(&self, seen: Option<u64>) -> Response {
        let mut revision = self.store.revision.subscribe();
        let changed = revision.wait_for(|r| Some(*r) != seen);
        let _ = tokio::time::timeout(Duration::from_secs(25), changed).await;
        let state = self.state.lock().unwrap();
        let items = state.pending.values().filter(|p| !p.direct).map(|p| p.item.clone()).collect();
        // Read while the state is locked, so that it is not newer than the items.
        Response::Pending { revision: *self.store.revision.borrow(), items }
    }

    /// Returns false when the human did not authenticate; the request then stays open.
    pub async fn approve(
        self: &Arc<Self>,
        peer: &Peer,
        id: u64,
        value: Option<Zeroizing<String>>,
        daily_limit: u32,
        rules: Rules,
    ) -> Result<bool, String> {
        check_limit(daily_limit)?;
        check_rules(&rules)?;
        let _guard = self.change.lock().await;
        let item = {
            let state = self.state.lock().unwrap();
            state.pending.get(&id).map(|p| p.item.clone()).ok_or("this request is no longer open")?
        };
        if item.run {
            let reason = format!("use {} for one run. {}", item.name, shown(&item.project));
            // The run itself may have ended meanwhile, and its request with it.
            let agreed = self.authenticate(peer, reason).await? && self.finish(id, Outcome::Approved).is_some();
            if agreed {
                self.record(Happened::Approved, &item);
            }
            return Ok(agreed);
        }
        if item.replace {
            let value = check_value(&value.ok_or("a value is needed")?)?;
            // Read under the lock, so that no other change gets lost.
            let entry = self.load(&item.name).await?;
            let mut entry = entry.ok_or_else(|| format!("{} was deleted meanwhile", item.name))?;
            entry.value = value;
            let others = entry.grants.iter().filter(|(p, g)| g.live() && **p != item.project).count();
            let also = match others {
                0 => String::new(),
                1 => ". 1 other project uses it, too".into(),
                n => format!(". {n} other projects use it, too"),
            };
            let (name, hosts) = (&item.name, entry.hosts().join(", "));
            let reason = format!("replace {name}. It is sent only to {hosts}{also}. {}", shown(&item.project));
            if !self.authenticate(peer, reason).await? {
                return Ok(false);
            }
            self.save(name, entry).await?;
            self.record(Happened::Approved, &item);
            return Ok(self.finish(id, Outcome::Approved).is_some());
        }
        // Read again under the lock: another approval may have changed the entry.
        let (new, mut entry) = match (self.load(&item.name).await?, value) {
            (Some(entry), None) => (false, entry),
            (Some(_), Some(_)) => return Err(format!("{} is already saved", item.name)),
            (None, Some(value)) => (true, Entry::new(check_value(&value)?, rules).belongs_to(item.hosts.clone())),
            (None, None) => return Err("a value is needed".into()),
        };
        let unfamiliar = entry.unfamiliar(&item.hosts);
        entry.hosts = [entry.hosts(), unfamiliar.clone()].concat();
        entry.grant(&item.project, &item.hosts, daily_limit);
        let (name, hosts) = (&item.name, item.hosts.join(", "));
        let start = if new { format!("save {name} for a project") } else { format!("let a project use {name}") };
        // The system adds the final period.
        let lasts = entry.rules.lasts.map_or(String::new(), |s| format!(", for {}", span(s)));
        let mut reason = format!("{start}. It is sent only to {hosts}, at most {daily_limit} times a day{lasts}");
        if !unfamiliar.is_empty() {
            reason += &format!(". This key was not used at {} before", unfamiliar.join(", "));
        }
        if entry.rules.ask == Ask::Never {
            reason += ". Other projects may then use it there without asking";
        }
        reason += &format!(". {}", shown(&item.project));
        if !self.authenticate(peer, reason).await? {
            return Ok(false);
        }
        self.save(name, entry.clone()).await?;
        self.record(Happened::Approved, &item);
        self.finish(id, Outcome::Approved);
        if new {
            self.saved(name, Some(&entry));
        }
        Ok(true)
    }

    /// Saves a key that no project may use yet.
    pub async fn add(
        self: &Arc<Self>,
        peer: &Peer,
        name: String,
        value: Zeroizing<String>,
        mut hosts: Vec<String>,
        rules: Rules,
    ) -> Result<Response, String> {
        check_name_and_hosts(&name, &mut hosts)?;
        check_rules(&rules)?;
        let value = check_value(&value)?;
        let _guard = self.change.lock().await;
        if self.load(&name).await?.is_some() {
            return Err(format!("{name} is already saved"));
        }
        let then = match rules.ask {
            Ask::Never => "Every project may use it there without asking",
            _ => "Projects have to ask before they use it",
        };
        let reason = format!("save {name}. It is sent only to {}. {then}", hosts.join(", "));
        if !self.authenticate(peer, reason).await? {
            return Ok(Response::Denied);
        }
        let mut entry = Entry::new(value, rules).belongs_to(hosts.clone());
        entry.everyone =
            Some(Grant { hosts, daily_limit: DEFAULT_DAILY_LIMIT, expires: rules.expires(), shared: true });
        self.save(&name, entry.clone()).await?;
        self.saved(&name, Some(&entry));
        Ok(Response::Done)
    }

    pub fn deny(&self, id: u64) {
        if let Some(item) = self.finish(id, Outcome::Denied) {
            self.record(Happened::Declined, &item);
            let window = &mut self.state.lock().unwrap().window;
            window.retain(|at| at.elapsed() < QUIET);
            window.push(Instant::now());
        }
    }

    fn record(&self, what: Happened, item: &PendingItem) {
        let reason = match item {
            i if i.run => Some(Reason::Run),
            i if i.replace => Some(Reason::NewValue),
            _ => None,
        };
        self.log.add(what, &item.name, &item.project, tool(&item.requester), &item.hosts, reason);
    }

    /// Returns nothing when the request is no longer open.
    fn finish(&self, id: u64, outcome: Outcome) -> Option<PendingItem> {
        let mut state = self.state.lock().unwrap();
        let p = state.pending.remove(&id)?;
        if outcome == Outcome::Denied {
            state.denied.insert(key(&p.item), Instant::now());
        }
        p.outcome.send_replace(outcome);
        self.touch();
        Some(p.item)
    }

    async fn entries(&self) -> Result<Vec<(String, Entry)>, String> {
        let vault = self.store.vault.clone();
        let mut names = blocking(move || vault.names()).await??;
        names.sort();
        let mut entries = Vec::new();
        for name in names {
            if let Some(entry) = self.load(&name).await? {
                entries.push((name, entry));
            }
        }
        Ok(entries)
    }

    pub async fn granted(&self, project: &str) -> Result<Response, String> {
        let mut items = Vec::new();
        for (name, mut entry) in self.entries().await? {
            let used_by_all = entry.used_by_all(project);
            if let Some(g) = entry.grants.remove(project).filter(Grant::live) {
                let used_today = entry.usage.today(project);
                let (rules, Grant { hosts, daily_limit, expires, .. }) = (entry.rules, g);
                items.push(GrantedItem { name, rules, hosts, expires, daily_limit, used_today, used_by_all });
            }
        }
        Ok(Response::Granted { items })
    }

    /// Never asks, because the window calls it on its own.
    pub async fn overview(&self) -> Result<Response, String> {
        if self.store.vault.locked() {
            let vault = self.store.vault.clone();
            let mut names = blocking(move || vault.names()).await??;
            names.sort();
            let named = |name| OverviewItem { name, hosts: vec![], rules: Rules::default(), projects: vec![] };
            return Ok(Response::Overview { items: names.into_iter().map(named).collect(), locked: true });
        }
        let mut items = Vec::new();
        for (name, entry) in self.entries().await? {
            let hosts = entry.hosts();
            let access = |(project, g): (&String, &Grant)| ProjectAccess {
                used_today: entry.usage.today(project),
                used_by_all: entry.used_by_all(project),
                project: project.clone(),
                hosts: g.hosts.clone(),
                expires: g.expires,
                daily_limit: g.daily_limit,
            };
            let projects = entry.grants.iter().filter(|(_, g)| g.live()).map(access).collect();
            items.push(OverviewItem { name, hosts, rules: entry.rules, projects });
        }
        Ok(Response::Overview { items, locked: false })
    }

    pub async fn limit(
        self: &Arc<Self>,
        peer: &Peer,
        name: &str,
        project: &str,
        daily_limit: u32,
    ) -> Result<Response, String> {
        check_limit(daily_limit)?;
        let _guard = self.change.lock().await;
        let mut entry = self.granted_entry(name, project).await?;
        let grant = entry.grants.get_mut(project).unwrap();
        let from = std::mem::replace(&mut grant.daily_limit, daily_limit);
        let reason = format!("raise the daily limit of {name} from {from} to {daily_limit}. {}", shown(project));
        // Lowering it only takes something away.
        if daily_limit > from && !self.authenticate(peer, reason).await? {
            return Ok(Response::Denied);
        }
        self.save(name, entry).await?;
        Ok(Response::Done)
    }

    /// Applies to the access that projects already have, too.
    pub async fn rules(self: &Arc<Self>, peer: &Peer, name: &str, rules: Rules) -> Result<Response, String> {
        check_rules(&rules)?;
        let _guard = self.change.lock().await;
        let entry = if valid_name(name) { self.load(name).await? } else { None };
        let mut entry = entry.ok_or_else(|| format!("{name:?} is not saved"))?;
        let looser = rules.looser_than(&entry.rules);
        if looser {
            let ask = match rules.ask {
                Ask::EveryRun => "before every run",
                Ask::Once => "once for each project",
                Ask::Never => "only about new hosts",
            };
            let lasts = rules.lasts.map_or("does not expire".into(), |s| format!("lasts {}", span(s)));
            if !self.authenticate(peer, format!("change {name}: it asks {ask}, and access {lasts}")).await? {
                return Ok(Response::Denied);
            }
        }
        let expires = rules.expires();
        let longer = rules.lasts.unwrap_or(u64::MAX) > entry.rules.lasts.unwrap_or(u64::MAX);
        entry.grants.retain(|_, g| g.live());
        entry.everyone.take_if(|g| !g.live());
        for grant in entry.grants.values_mut().chain(&mut entry.everyone) {
            // Only the human's consent may move the end further away.
            if longer || expires.unwrap_or(u64::MAX) < grant.expires.unwrap_or(u64::MAX) {
                grant.expires = expires;
            }
        }
        entry.rules = rules;
        self.save(name, entry).await?;
        Ok(Response::Done)
    }

    pub async fn revoke(self: &Arc<Self>, peer: &Peer, name: &str, project: &str) -> Result<Response, String> {
        let _guard = self.change.lock().await;
        let mut entry = self.granted_entry(name, project).await?;
        let hosts = entry.grants.remove(project).map_or(vec![], |g| g.hosts);
        if entry.rules.ask == Ask::Never {
            // Otherwise the project would get it back without asking.
            entry.rules.ask = Ask::Once;
        }
        self.save(name, entry).await?;
        self.proxy.revoke(name, Some(project));
        self.log.add(Happened::Revoked, name, project, tool(&peer.description), &hosts, None);
        Ok(Response::Done)
    }

    async fn granted_entry(&self, name: &str, project: &str) -> Result<Entry, String> {
        let entry = if valid_name(name) { self.load(name).await? } else { None };
        entry.filter(|e| e.live(project).is_some()).ok_or_else(|| format!("this project has no access to {name:?}"))
    }

    pub async fn remove(self: &Arc<Self>, peer: &Peer, name: &str) -> Result<Response, String> {
        let _guard = self.change.lock().await;
        let entry = if valid_name(name) { self.load(name).await? } else { None };
        let entry = entry.ok_or_else(|| format!("{name:?} is not saved"))?;
        if !self.authenticate(peer, format!("delete {name}")).await? {
            return Ok(Response::Denied);
        }
        let (broker, n) = (self.clone(), name.to_owned());
        let delete = move || {
            let _guard = broker.store.lock();
            broker.store.vault.delete(&n)?;
            broker.proxy.revoke(&n, None);
            Ok::<_, String>(())
        };
        blocking(delete).await??;
        for (project, g) in entry.grants.iter().filter(|(_, g)| g.live()) {
            let tool = tool(&peer.description);
            self.log.add(Happened::Revoked, name, project, tool, &g.hosts, Some(Reason::Deleted));
        }
        self.saved(name, None);
        Ok(Response::Done)
    }

    pub async fn clear(self: &Arc<Self>, peer: &Peer) -> Result<Response, String> {
        let _guard = self.change.lock().await;
        let vault = self.store.vault.clone();
        let names = blocking(move || vault.names()).await??;
        if !names.is_empty() && !self.authenticate(peer, format!("delete all {} saved keys", names.len())).await? {
            return Ok(Response::Denied);
        }
        let (broker, all) = (self.clone(), names.clone());
        let clear = move || {
            let _guard = broker.store.lock();
            all.iter().for_each(|name| broker.proxy.revoke(name, None));
            broker.store.vault.clear()?;
            broker.log.remove()
        };
        blocking(clear).await??;
        names.iter().for_each(|name| self.saved(name, None));
        self.touch();
        Ok(Response::Done)
    }

    pub async fn history(&self, filter: Filter, limit: u32) -> Result<Response, String> {
        let log = self.log.clone();
        blocking(move || Response::History(log.find(&filter, limit as usize))).await
    }

    /// Stopping needs the human, because an agent could do it before it uses a key.
    pub async fn keep_history(&self, peer: &Peer, on: bool) -> Result<Response, String> {
        let _guard = self.change.lock().await;
        if !on && !self.authenticate(peer, "stop the history of which keys are used".into()).await? {
            return Ok(Response::Denied);
        }
        self.change_history(move |log| log.keep(on)).await
    }

    pub async fn clear_history(&self, peer: &Peer) -> Result<Response, String> {
        let _guard = self.change.lock().await;
        let reason = "delete the history of which keys were used. Keys and access stay";
        if !self.authenticate(peer, reason.into()).await? {
            return Ok(Response::Denied);
        }
        self.change_history(Log::clear).await
    }

    async fn change_history(
        &self,
        change: impl FnOnce(&Log) -> Result<(), String> + Send + 'static,
    ) -> Result<Response, String> {
        let log = self.log.clone();
        blocking(move || change(&log)).await??;
        self.touch();
        Ok(Response::Done)
    }

    /// Opens a proxy session. It ends when the returned guard is dropped.
    pub async fn session(
        self: &Arc<Self>,
        peer: &Peer,
        project: &str,
        refs: BTreeMap<String, String>,
    ) -> Result<(Response, SessionGuard), String> {
        // Before anything is read, because the human can change it while we wait.
        for name in refs.values().filter(|n| valid_name(n)).collect::<BTreeSet<_>>() {
            self.allow_run(peer, name, project).await?;
        }
        let (broker, project, tool) = (self.clone(), project.to_owned(), tool(&peer.description));
        blocking(move || broker.open(project, tool, refs)).await?
    }

    fn open(
        self: Arc<Self>,
        project: String,
        tool: Option<&'static str>,
        refs: BTreeMap<String, String>,
    ) -> Result<(Response, SessionGuard), String> {
        // Until the proxy knows the session, nobody can take its access away.
        let _guard = self.store.lock();
        let mut env = BTreeMap::new();
        let mut secrets = Vec::new();
        for (variable, name) in refs {
            let entry = if valid_name(&name) { self.store.vault.get(&name)? } else { None };
            let expired = entry.as_ref().and_then(|e| e.grants.get(&project)).is_some_and(|g| !g.live());
            let granted = entry.and_then(|mut e| Some((e.grants.remove(&project).filter(Grant::live)?, e.value)));
            let Some((grant, value)) = granted else {
                if valid_name(&name) {
                    let reason = if expired { Reason::Expired } else { Reason::NoAccess };
                    self.log.add(Happened::Blocked, &name, &project, tool, &[], Some(reason));
                }
                return Err(no_access(&name));
            };
            let placeholder = format!("placeholder_not_a_real_key_{}", random_token());
            env.insert(variable, placeholder.clone());
            secrets.push(SessionSecret { name, placeholder, value: Some(value), grant });
        }
        let token = random_token();
        let session = Session::new(project, tool, secrets).map_err(|e| e.to_string())?;
        let ca_pem = session.ca_pem.clone();
        let proxy = self.proxy.open(token.clone(), session);
        Ok((Response::Session { proxy, ca_pem, env }, SessionGuard { broker: self.clone(), token }))
    }
}

/// Takes a run's question back when the run no longer waits.
struct Withdraw<'a> {
    broker: &'a Broker,
    id: u64,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        if self.broker.state.lock().unwrap().pending.remove(&self.id).is_some() {
            self.broker.touch();
        }
    }
}

pub struct SessionGuard {
    broker: Arc<Broker>,
    token: String,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.broker.proxy.close(&self.token);
    }
}

fn no_access(name: &str) -> String {
    format!("this project has no access to {name:?}; run: {COMMAND} request {name} --host HOST")
}

fn check_name_and_hosts(name: &str, hosts: &mut Vec<String>) -> Result<(), String> {
    hosts.sort();
    hosts.dedup();
    if !valid_name(name) {
        return Err("invalid name; use one like FAL_KEY".into());
    }
    if hosts.is_empty() || hosts.len() > 8 {
        return Err("give between 1 and 8 hosts".into());
    }
    match hosts.iter().find(|h| !valid_host(h)) {
        Some(h) => Err(format!("invalid host {h:?}; use api.example.com or *.example.com")),
        // The system's prompt shows them all, and may cut a long text.
        None if hosts.iter().map(String::len).sum::<usize>() > 400 => Err("these hosts are too long".into()),
        None => match hosts.iter().find(|h| covers_strangers(h)) {
            Some(h) => Err(format!("anyone can have a host under {h}; name the exact host")),
            None => Ok(()),
        },
    }
}

fn check_value(value: &str) -> Result<Zeroizing<String>, String> {
    let value = Zeroizing::new(value.trim().to_owned());
    match value.len() >= 8 && value.bytes().all(|b| b.is_ascii_graphic()) {
        true => Ok(value),
        false => Err("that does not look like a key".into()),
    }
}

fn check_rules(rules: &Rules) -> Result<(), String> {
    if rules.valid() { Ok(()) } else { Err("access must last from 1 hour to 365 days, or not expire".into()) }
}

fn requester(peer: &Peer) -> String {
    peer.description.chars().filter(|c| !unsafe_to_show(*c)).take(60).collect()
}

fn check_limit(daily_limit: u32) -> Result<(), String> {
    match daily_limit {
        1..=MAX_DAILY_LIMIT => Ok(()),
        _ => Err(format!("the daily limit must be from 1 to {MAX_DAILY_LIMIT}")),
    }
}

/// The project for a question of the system. It comes last there, so that a name like
/// `x. It is sent only to api.openai.com` cannot pass for a part of the question.
fn shown(project: &str) -> String {
    const LONGEST: usize = 120;
    let path: Vec<char> = short(project).replace(['\u{201c}', '\u{201d}', '"'], "'").chars().collect();
    let text = |part: &[char]| part.iter().collect::<String>();
    let path = match path.len() {
        n if n > LONGEST => format!("{}\u{2026}{}", text(&path[..LONGEST / 3]), text(&path[n - LONGEST / 3 * 2..])),
        _ => text(&path),
    };
    format!("Project: \u{201c}{path}\u{201d}")
}

/// The full path, because a folder's name alone could be copied by another project.
fn short(project: &str) -> String {
    let home = std::env::home_dir().and_then(|h| h.into_os_string().into_string().ok());
    match home.and_then(|h| project.strip_prefix(&format!("{h}/")).map(str::to_owned)) {
        Some(rest) => format!("~/{rest}"),
        None => project.into(),
    }
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|_| "internal error".into())
}

fn random_token() -> String {
    rand::random::<[u8; 16]>().iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether a text looks like what it is. Letters of all languages are fine.
fn can_be_shown(text: &str) -> bool {
    let mut marks = 0;
    text.chars().all(|c| {
        // More than one or two on a letter would cover the lines around it.
        marks = if matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}')
        {
            marks + 1
        } else {
            0
        };
        marks < 4 && !unsafe_to_show(c)
    })
}

/// Control characters and invisible or direction-changing Unicode. Not U+FE0F, which many
/// emoji have.
fn unsafe_to_show(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0e}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

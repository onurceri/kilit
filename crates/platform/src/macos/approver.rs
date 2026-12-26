//! Asks the human through `packaging/macos/approver.swift`, which runs in their session.

use super::xpc::{Connection, Message};
use aws_lc_rs::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::rand::SystemRandom;
use kilit_core::{Approver, Peer, save_private};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use zeroize::Zeroizing;

pub type Secret = Zeroizing<Vec<u8>>;

/// After a login or an update, the program needs a moment.
const START: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Sessions {
    by_user: Mutex<HashMap<u32, Connection>>,
    changed: Condvar,
}

pub struct TouchId {
    sessions: Arc<Sessions>,
    /// One file per user, with the key that their Secure Enclave made.
    dir: PathBuf,
}

/// Only the Secure Enclave can use `key`, and only after the human agreed.
#[derive(Serialize, Deserialize)]
pub struct ChipKey {
    pub key: Vec<u8>,
    pub public: Vec<u8>,
}

impl TouchId {
    /// `requirement` describes the only program that is believed.
    pub fn new(listener: &Connection, requirement: String, dir: PathBuf) -> Self {
        let sessions = Arc::new(Sessions::default());
        let known = sessions.clone();
        listener.accept(move |connection| {
            let (sessions, this) = (known.clone(), connection.clone());
            let received = connection.receive(&requirement, move |message| {
                let mut by_user = sessions.by_user.lock().unwrap();
                let user = this.user();
                if message.is_some() {
                    by_user.insert(user, this.clone());
                    sessions.changed.notify_all();
                } else if by_user.get(&user) == Some(&this) {
                    by_user.remove(&user);
                }
            });
            if let Err(e) = received {
                eprintln!("{e}");
            }
        });
        Self { sessions, dir }
    }

    fn session(&self, user: u32) -> Result<Connection, String> {
        let by_user = self.sessions.by_user.lock().unwrap();
        let missing = |sessions: &mut HashMap<u32, Connection>| !sessions.contains_key(&user);
        let (by_user, _) = self.sessions.changed.wait_timeout_while(by_user, START, missing).unwrap();
        by_user.get(&user).cloned().ok_or_else(|| "nothing can ask for Touch ID; log in on this Mac's screen".into())
    }

    fn file(&self, user: u32) -> PathBuf {
        self.dir.join(user.to_string())
    }

    fn enrolled(&self, user: u32) -> Result<Option<ChipKey>, String> {
        match fs::read(self.file(user)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read the Touch ID key: {e}")),
            // A damaged one is made again.
            Ok(data) => Ok(serde_json::from_slice(&data).ok()),
        }
    }

    /// Nothing on a Mac without a Secure Enclave. Does not ask the human.
    pub fn new_key(&self, user: u32) -> Result<Option<ChipKey>, String> {
        let answer = ask(&self.session(user)?, Message::new())?;
        if answer.is_set(c"no_chip") {
            return Ok(None);
        }
        let (Some(key), Some(public)) = (answer.get_data(c"key"), answer.get_data(c"public")) else {
            return Err(problem(&answer));
        };
        Ok(Some(ChipKey { key, public }))
    }

    /// The number that only the Secure Enclave can compute, from its key and a point, after
    /// the human agreed. The inner nothing means a no, the outer one that this Mac cannot
    /// use the key.
    pub fn compute(&self, user: u32, reason: &str, key: &[u8], point: &[u8]) -> Result<Option<Option<Secret>>, String> {
        let question = Message::new().text(c"reason", reason).data(c"key", key).data(c"point", point);
        let answer = ask(&self.session(user)?, question)?;
        if answer.is_set(c"unknown_key") {
            return Ok(None);
        }
        match answer.get_data(c"secret") {
            Some(secret) => Ok(Some(Some(Zeroizing::new(secret)))),
            None => declined(&answer).map(|_| Some(None)),
        }
    }

    fn enroll(&self, user: u32) -> Result<Option<ChipKey>, String> {
        let Some(new) = self.new_key(user)? else { return Ok(None) };
        let data = serde_json::to_vec(&new).map_err(|e| e.to_string())?;
        save_private(&self.file(user), &data).map_err(|e| format!("cannot save the Touch ID key: {e}"))?;
        Ok(Some(new))
    }
}

impl Approver for TouchId {
    fn direct(&self) -> bool {
        true
    }

    fn authenticate(&self, peer: &Peer, reason: &str) -> Result<bool, String> {
        let user = peer.user.parse().map_err(|_| "not a user of this Mac")?;
        let mut key = match self.enrolled(user)? {
            Some(key) => Some(key),
            None => self.enroll(user)?,
        };
        // The second time with a new key, if this Mac cannot use the old one.
        for _ in 0..2 {
            let Some(enrolled) = &key else {
                let answer = ask(&self.session(user)?, Message::new().text(c"reason", reason))?;
                return if answer.is_set(c"agreed") { Ok(true) } else { declined(&answer) };
            };
            let failed = |_| "cannot make a random number".to_owned();
            let mine = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).map_err(failed)?;
            let point = mine.compute_public_key().map_err(failed)?;
            let Some(answer) = self.compute(user, reason, &enrolled.key, point.as_ref())? else {
                // Nothing depends on this one, unlike the key of the files.
                key = self.enroll(user)?;
                continue;
            };
            let Some(secret) = answer else { return Ok(false) };
            let theirs = UnparsedPublicKey::new(&ECDH_P256, &enrolled.public);
            return agree_ephemeral(mine, theirs, (), |expected| {
                verify_slices_are_equal(expected, &secret).map_err(|_| ())
            })
            .map(|()| true)
            .map_err(|()| "the answer of the Secure Enclave is wrong".into());
        }
        Err("the Secure Enclave does not know its own key".into())
    }
}

fn ask(session: &Connection, message: Message) -> Result<Message, String> {
    session.ask(message).ok_or_else(|| "the program that asks for Touch ID stopped; try again".into())
}

fn declined(answer: &Message) -> Result<bool, String> {
    if answer.is_set(c"declined") { Ok(false) } else { Err(problem(answer)) }
}

fn problem(answer: &Message) -> String {
    format!("Touch ID: {}", answer.get_text(c"error").unwrap_or_else(|| "no answer".into()))
}

#[cfg(test)]
pub mod tests {
    use super::super::xpc::test::{anonymous, client, close};
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// What `codesign` says about this test program.
    pub fn myself() -> String {
        let out = Command::new("codesign").args(["-d", "-r-"]).arg(std::env::current_exe().unwrap()).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        text.split_once("designated => ").unwrap().1.trim().to_owned()
    }

    pub struct Setup {
        pub listener: Connection,
        pub touch_id: Arc<TouchId>,
        pub peer: Peer,
        pub dir: PathBuf,
    }

    pub fn setup(name: &str, requirement: String) -> Setup {
        let dir = std::env::temp_dir().join(format!("touch-id-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let listener = anonymous();
        let touch_id = Arc::new(TouchId::new(&listener, requirement, dir.clone()));
        // SAFETY: it cannot fail.
        let peer = Peer::new(unsafe { getuid() }.to_string(), None, false, "test".into());
        Setup { listener, touch_id, peer, dir }
    }

    unsafe extern "C" {
        fn getuid() -> u32;
    }

    /// Plays the chip, with a new key every time. It computes the right number unless told not to.
    pub fn chip(right: bool) -> impl Fn(&Message, Message) -> Message {
        use aws_lc_rs::agreement::{PrivateKey, agree};
        use aws_lc_rs::encoding::{AsBigEndian, EcPrivateKeyBin};
        move |message, reply| {
            if message.get_text(c"reason").is_none() {
                let key = PrivateKey::generate(&ECDH_P256).unwrap();
                let private: EcPrivateKeyBin = key.as_be_bytes().unwrap();
                return reply
                    .data(c"key", private.as_ref())
                    .data(c"public", key.compute_public_key().unwrap().as_ref());
            }
            let saved = message.get_data(c"key").unwrap();
            let Ok(key) = PrivateKey::from_private_key(&ECDH_P256, &saved) else { return reply.flag(c"unknown_key") };
            let point = UnparsedPublicKey::new(&ECDH_P256, message.get_data(c"point").unwrap());
            let mut secret = agree(&key, point, (), |s| Ok(s.to_vec())).unwrap();
            secret[0] ^= u8::from(!right);
            reply.data(c"secret", &secret)
        }
    }

    #[test]
    fn believes_only_the_right_number() {
        let s = setup("right", myself());
        let mac = client(&s.listener, chip(true));
        assert_eq!(s.touch_id.authenticate(&s.peer, "use FAL_KEY"), Ok(true));
        let key = fs::read(s.dir.join(&s.peer.user)).unwrap();
        assert_eq!(s.touch_id.authenticate(&s.peer, "use FAL_KEY"), Ok(true));
        assert_eq!(fs::read(s.dir.join(&s.peer.user)).unwrap(), key, "the same key again");
        // After a repair, the Secure Enclave is another one.
        let other = serde_json::to_vec(&ChipKey { key: vec![0; 3], public: vec![] }).unwrap();
        fs::write(s.dir.join(&s.peer.user), other).unwrap();
        assert_eq!(s.touch_id.authenticate(&s.peer, "use FAL_KEY"), Ok(true));
        close(&mac);

        let _fake = client(&s.listener, chip(false));
        std::thread::sleep(Duration::from_millis(300));
        assert!(s.touch_id.authenticate(&s.peer, "use FAL_KEY").is_err());
        fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn a_plain_yes_counts_only_without_the_chip() {
        let s = setup("plain", myself());
        let asked = AtomicU32::new(0);
        let _mac = client(&s.listener, move |message, reply| match message.get_text(c"reason") {
            None => reply.flag(c"no_chip"),
            Some(_) if asked.fetch_add(1, Ordering::Relaxed) == 0 => reply.flag(c"agreed"),
            Some(_) => reply.flag(c"declined"),
        });
        assert_eq!(s.touch_id.authenticate(&s.peer, "x"), Ok(true));
        assert_eq!(s.touch_id.authenticate(&s.peer, "x"), Ok(false));
        fs::remove_dir_all(&s.dir).unwrap();

        let s = setup("yes", myself());
        let _mac = client(&s.listener, |message, reply| match message.get_text(c"reason") {
            None => chip(true)(message, reply),
            Some(_) => reply.flag(c"agreed"),
        });
        assert!(s.touch_id.authenticate(&s.peer, "use FAL_KEY").is_err());
        fs::remove_dir_all(s.dir).unwrap();
    }

    #[test]
    fn other_programs_and_other_users_cannot_answer() {
        let s = setup("other", "cdhash H\"0000000000000000000000000000000000000000\"".into());
        let _other = client(&s.listener, |_, reply| reply.flag(c"agreed"));
        assert!(s.touch_id.authenticate(&s.peer, "x").unwrap_err().contains("log in"));
        fs::remove_dir_all(s.dir).unwrap();

        let s = setup("user", myself());
        let _mac = client(&s.listener, chip(true));
        let peer = Peer::new("4294967000".into(), None, false, "test".into());
        assert!(s.touch_id.authenticate(&peer, "use FAL_KEY").unwrap_err().contains("log in"));
        fs::remove_dir_all(s.dir).unwrap();
    }
}

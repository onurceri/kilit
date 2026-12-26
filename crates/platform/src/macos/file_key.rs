//! Encrypts the saved keys of one user with a random key. On disk that key exists only in a
//! form that the Secure Enclave of this Mac opens again, after the human agreed.

use super::approver::{ChipKey, TouchId};
use aws_lc_rs::aead::{AES_256_GCM, Aad, Nonce, RandomizedNonceKey};
use aws_lc_rs::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Salt};
use aws_lc_rs::rand::{SystemRandom, fill};
use kilit_core::{Seal, save_private};
use kilit_protocol::brand::COMMAND;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

/// First byte of an encrypted file. The others are JSON.
const VERSION: u8 = 1;
const NONCE: usize = 12;
const REASON: &str = "unlock your saved keys. It asks once after each start of this Mac or of the service";

/// The random key, encrypted for a key of the Secure Enclave. A recovery password could
/// protect a second copy.
#[derive(Serialize, Deserialize)]
struct Wrapped {
    chip: ChipKey,
    /// Public half of the pair that was thrown away after encrypting.
    point: Vec<u8>,
    sealed: Vec<u8>,
}

pub struct FileKey {
    touch_id: Arc<TouchId>,
    user: u32,
    dir: PathBuf,
    /// Known since a human agreed, until the service stops.
    open: Mutex<Option<Arc<RandomizedNonceKey>>>,
}

impl FileKey {
    /// `dir` is where the user's files are.
    pub fn new(touch_id: Arc<TouchId>, user: u32, dir: PathBuf) -> Self {
        Self { touch_id, user, dir, open: Mutex::default() }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("file-key")
    }

    /// The first time. The human just agreed to save something, and the chip encrypts
    /// without asking again. Nothing on a Mac without a Secure Enclave.
    fn make(&self) -> Result<Option<Arc<RandomizedNonceKey>>, String> {
        if has_sealed_files(&self.dir)? {
            return Err("the file that unlocks the saved keys is missing".into());
        }
        let Some(chip) = self.touch_id.new_key(self.user)? else { return Ok(None) };
        let failed = |_| "cannot encrypt the saved keys".to_owned();
        let mut key = Zeroizing::new([0; 32]);
        fill(&mut *key).map_err(failed)?;
        let mine = EphemeralPrivateKey::generate(&ECDH_P256, &SystemRandom::new()).map_err(failed)?;
        let point = mine.compute_public_key().map_err(failed)?.as_ref().to_vec();
        let theirs = UnparsedPublicKey::new(&ECDH_P256, &chip.public);
        let secret = agree_ephemeral(mine, theirs, (), |s| Ok(Zeroizing::new(s.to_vec())))
            .map_err(|()| "the Secure Enclave made a wrong key".to_owned())?;
        let sealed = seal(&wrapping_key(&secret, &point, &chip.public)?, "file key", &*key)?;
        let data = serde_json::to_vec(&Wrapped { chip, point, sealed }).map_err(|e| e.to_string())?;
        save_private(&self.file(), &data).map_err(|e| format!("cannot save the key of the files: {e}"))?;
        Ok(Some(Arc::new(aes(&*key)?)))
    }

    fn known(&self) -> Option<Arc<RandomizedNonceKey>> {
        self.open.lock().unwrap().clone()
    }
}

impl Seal for FileKey {
    fn seal(&self, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut open = self.open.lock().unwrap();
        if open.is_none() {
            if self.file().exists() {
                return Err(LOCKED.into());
            }
            *open = self.make()?;
        }
        match &*open {
            Some(key) => seal(key, name, data),
            None => Ok(data.to_vec()),
        }
    }

    fn open(&self, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        match self.known() {
            Some(key) => unseal(&key, name, data).ok_or_else(|| format!("the file for {name} is damaged")),
            None if self.file().exists() || data.first() == Some(&VERSION) => Err(LOCKED.into()),
            // From a Mac without a Secure Enclave.
            None => Ok(data.to_vec()),
        }
    }

    fn locked(&self) -> bool {
        self.known().is_none() && self.file().exists()
    }

    fn unlock(&self) -> Result<bool, String> {
        let damaged = || lost("the file that unlocks the saved keys is damaged");
        let data = fs::read(self.file()).map_err(|e| format!("cannot read the key of the files: {e}"))?;
        let Wrapped { chip, point, sealed } = serde_json::from_slice(&data).map_err(|_| damaged())?;
        // Never a new key here: the old one is the only way to the files.
        let secret = match self.touch_id.compute(self.user, REASON, &chip.key, &point)? {
            None => return Err(lost("the Secure Enclave cannot unlock the saved keys now")),
            Some(None) => return Ok(false),
            Some(Some(secret)) => secret,
        };
        let key = unseal(&wrapping_key(&secret, &point, &chip.public)?, "file key", &sealed).ok_or_else(damaged)?;
        *self.open.lock().unwrap() = Some(Arc::new(aes(&Zeroizing::new(key))?));
        Ok(true)
    }

    fn forget(&self) -> Result<(), String> {
        let mut open = self.open.lock().unwrap();
        match fs::remove_file(self.file()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("cannot delete the key: {e}")),
            _ => {
                *open = None;
                Ok(())
            }
        }
    }
}

const LOCKED: &str = "the saved keys are locked";
fn lost(problem: &str) -> String {
    format!(
        "{problem}. Unlock this Mac's screen and try again. If that does not help, for example after a \
         repair, the saved keys are lost. Then run: {COMMAND} uninstall --delete-keys"
    )
}

fn has_sealed_files(dir: &Path) -> Result<bool, String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|e| e == "json")
            && fs::read(&path).map_err(|e| e.to_string())?.first() == Some(&VERSION)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn aes(key: &[u8]) -> Result<RandomizedNonceKey, String> {
    RandomizedNonceKey::new(&AES_256_GCM, key).map_err(|_| "cannot use the key of the files".into())
}

struct Length;

impl KeyType for Length {
    fn len(&self) -> usize {
        32
    }
}

fn wrapping_key(secret: &[u8], point: &[u8], public: &[u8]) -> Result<RandomizedNonceKey, String> {
    let mut key = Zeroizing::new([0; 32]);
    Salt::new(HKDF_SHA256, b"file key 1")
        .extract(secret)
        .expand(&[point, public], Length)
        .and_then(|okm| okm.fill(&mut *key))
        .map_err(|_| "cannot make the key of the files".to_owned())?;
    aes(&*key)
}

/// The name is part of the check, so that nobody can swap two files.
fn seal(key: &RandomizedNonceKey, name: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    // Room for the tag, so that no unencrypted copy stays behind in memory.
    let mut text = Vec::with_capacity(data.len() + AES_256_GCM.tag_len());
    text.extend_from_slice(data);
    let nonce = key.seal_in_place_append_tag(Aad::from(name.as_bytes()), &mut text);
    let nonce = nonce.map_err(|_| format!("cannot encrypt {name}"))?;
    Ok([&[VERSION], nonce.as_ref().as_slice(), &text].concat())
}

fn unseal(key: &RandomizedNonceKey, name: &str, data: &[u8]) -> Option<Vec<u8>> {
    let data = data.strip_prefix(&[VERSION])?;
    let (nonce, text) = data.split_at_checked(NONCE)?;
    let mut text = text.to_vec();
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let length = key.open_in_place(nonce, Aad::from(name.as_bytes()), &mut text).ok()?.len();
    text.truncate(length);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::super::approver::tests::{Setup, chip, myself, setup};
    use super::super::xpc::test::{client, close};
    use super::super::xpc::{Connection, Message};
    use super::*;
    use kilit_core::{Entry, FileVault, Vault};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// What the service has after a start.
    fn started(s: &Setup) -> FileVault {
        let dir = s.dir.join("files");
        let key = FileKey::new(s.touch_id.clone(), s.peer.user.parse().unwrap(), dir.clone());
        FileVault::with(dir, Box::new(key)).unwrap()
    }

    fn entry(value: &str) -> Entry {
        Entry::new(value.to_owned().into(), Default::default())
    }

    fn value(vault: &FileVault, name: &str) -> String {
        vault.get(name).unwrap().unwrap().value.to_string()
    }

    /// Replaces the program that asks, and waits until the service knows the new one.
    fn replace(s: &Setup, old: &Connection, new: impl Fn(&Message, Message) -> Message + 'static) -> Connection {
        close(old);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let new = client(&s.listener, new);
        std::thread::sleep(std::time::Duration::from_millis(300));
        new
    }

    #[test]
    fn keys_are_encrypted_and_need_the_human_once_after_a_start() {
        let s = setup("files", myself());
        let asked = Arc::new(AtomicU32::new(0));
        let (count, right) = (asked.clone(), chip(true));
        let mac = client(&s.listener, move |message, reply| {
            count.fetch_add(message.get_text(c"reason").is_some().into(), Ordering::Relaxed);
            right(message, reply)
        });
        let vault = started(&s);
        assert!(!vault.locked() && vault.get("A").unwrap().is_none(), "nothing is saved yet");
        vault.put("A", &entry("secret-a")).unwrap();
        vault.put("B", &entry("secret-b")).unwrap();
        assert_eq!((value(&vault, "A"), asked.load(Ordering::Relaxed)), ("secret-a".into(), 0));
        let file = |name: &str| s.dir.join("files").join(name);
        for name in ["A.json", "B.json", "file-key"] {
            assert!(!fs::read(file(name)).unwrap().windows(6).any(|w| w == b"secret"), "{name}");
        }

        let vault = started(&s);
        assert!(vault.locked() && vault.get("A").is_err() && vault.put("C", &entry("c")).is_err());
        assert_eq!((vault.names().unwrap().len(), asked.load(Ordering::Relaxed)), (2, 0));
        assert_eq!(vault.unlock(), Ok(true));
        assert!(!vault.locked());
        assert_eq!((value(&vault, "A"), value(&vault, "B")), ("secret-a".into(), "secret-b".into()));
        assert_eq!(asked.load(Ordering::Relaxed), 1);

        // Someone who can write to the disk cannot pass one key off as another, or change it.
        fs::copy(file("A.json"), file("B.json")).unwrap();
        assert!(vault.get("B").is_err());
        let mut data = fs::read(file("A.json")).unwrap();
        *data.last_mut().unwrap() ^= 1;
        fs::write(file("A.json"), data).unwrap();
        assert!(vault.get("A").is_err());
        fs::write(file("A.json"), serde_json::to_vec(&entry("forged")).unwrap()).unwrap();
        assert!(vault.get("A").is_err());
        close(&mac);
        fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn no_answer_destroys_the_key_of_the_files() {
        let s = setup("answers", myself());
        let mac = client(&s.listener, chip(true));
        started(&s).put("A", &entry("secret-a")).unwrap();
        let saved = || fs::read(s.dir.join("files/file-key")).unwrap();
        let before = saved();

        let vault = started(&s);
        let mac = replace(&s, &mac, |_, reply| reply.flag(c"declined"));
        assert_eq!(vault.unlock(), Ok(false));
        let mac = replace(&s, &mac, |_, reply| reply.flag(c"unknown_key"));
        assert!(vault.unlock().unwrap_err().contains("cannot unlock"));
        let mac = replace(&s, &mac, |_, reply| reply.flag(c"no_chip"));
        assert!(vault.unlock().is_err());
        let mac = replace(&s, &mac, |_, reply| reply.flag(c"agreed"));
        assert!(vault.unlock().is_err());
        let mac = replace(&s, &mac, chip(false));
        assert!(vault.unlock().is_err());
        assert!(vault.locked() && vault.put("B", &entry("b")).is_err() && saved() == before);
        let mac = replace(&s, &mac, chip(true));
        assert_eq!(vault.unlock(), Ok(true));
        assert_eq!(value(&vault, "A"), "secret-a");

        // Without the key of the files there is no way back, but no new key hides that either.
        fs::remove_file(s.dir.join("files/file-key")).unwrap();
        let vault = started(&s);
        assert!(vault.get("A").is_err() && vault.put("B", &entry("b")).unwrap_err().contains("missing"));
        // Deleting everything needs no unlocking, and starts anew.
        vault.clear().unwrap();
        vault.put("B", &entry("secret-b")).unwrap();
        assert_eq!(value(&vault, "B"), "secret-b");
        let vault = started(&s);
        assert!(vault.locked());
        vault.clear().unwrap();
        assert!(!vault.locked() && vault.names().unwrap().is_empty());
        close(&mac);
        fs::remove_dir_all(&s.dir).unwrap();
    }

    #[test]
    fn a_mac_without_the_chip_still_works() {
        let s = setup("no-chip", myself());
        let mac = client(&s.listener, |_, reply| reply.flag(c"no_chip"));
        started(&s).put("A", &entry("secret-a")).unwrap();
        let vault = started(&s);
        assert!(!vault.locked());
        assert_eq!(value(&vault, "A"), "secret-a");
        close(&mac);
        fs::remove_dir_all(&s.dir).unwrap();
    }
}

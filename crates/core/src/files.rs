use crate::{Entry, Vault};
use serde::de::DeserializeOwned;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// Where old versions counted. Not a valid name of a secret.
const USAGE: &str = "usage-today";

type Transform = fn(&[u8]) -> Result<Vec<u8>, String>;

/// Encrypts files. Only `unlock` may wait for a human: the others run while the store is locked.
pub trait Seal: Send + Sync + 'static {
    fn seal(&self, name: &str, data: &[u8]) -> Result<Vec<u8>, String>;
    fn open(&self, name: &str, data: &[u8]) -> Result<Vec<u8>, String>;
    /// Whether `open` needs `unlock` first.
    fn locked(&self) -> bool {
        false
    }
    /// Returns false when the human said no.
    fn unlock(&self) -> Result<bool, String> {
        Ok(true)
    }
    /// All files are gone.
    fn forget(&self) -> Result<(), String> {
        Ok(())
    }
}

/// For encryption by the system, or none.
struct Always {
    seal: Transform,
    open: Transform,
}

impl Seal for Always {
    fn seal(&self, _: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        (self.seal)(data)
    }
    fn open(&self, _: &str, data: &[u8]) -> Result<Vec<u8>, String> {
        (self.open)(data)
    }
}

/// One file per secret in a directory that only the service's account can read.
/// That account is the first protection; `seal` can add encryption.
pub struct FileVault {
    dir: PathBuf,
    seal: Box<dyn Seal>,
}

impl FileVault {
    pub fn new(dir: PathBuf, seal: Transform, open: Transform) -> io::Result<Self> {
        Self::with(dir, Box::new(Always { seal, open }))
    }

    pub fn with(dir: PathBuf, seal: Box<dyn Seal>) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(&dir)?;
        Ok(Self { dir, seal })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>, String> {
        let data = match fs::read(self.path(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            other => other.map_err(|e| format!("cannot read {name}: {e}"))?,
        };
        let data = Zeroizing::new(self.seal.open(name, &data)?);
        serde_json::from_slice(&data).map(Some).map_err(|_| format!("the file for {name} is damaged"))
    }

    fn write(&self, name: &str, data: Vec<u8>) -> Result<(), String> {
        let data = Zeroizing::new(data);
        let sealed = self.seal.seal(name, &data)?;
        save_private(&self.path(name), &sealed).map_err(|e| format!("cannot save {name}: {e}"))
    }
}

/// Replaces the file in one step, so a crash never leaves half of it.
pub fn save_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut file = create_private(&new)?;
    file.write_all(data)?;
    file.sync_all()?;
    fs::rename(&new, path)
}

pub(crate) fn create_private(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::File::options();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.write(true).create(true).truncate(true).open(path)
}

impl Vault for FileVault {
    fn names(&self) -> Result<Vec<String>, String> {
        let entries = fs::read_dir(&self.dir).map_err(|e| e.to_string())?;
        let names = entries.flatten().filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_owned()));
        Ok(names.filter(|n| n != USAGE).collect())
    }

    fn get(&self, name: &str) -> Result<Option<Entry>, String> {
        self.read(name)
    }

    fn put(&self, name: &str, entry: &Entry) -> Result<(), String> {
        self.write(name, serde_json::to_vec(entry).map_err(|e| e.to_string())?)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        fs::remove_file(self.path(name)).map_err(|e| format!("cannot delete {name}: {e}"))
    }

    fn clear(&self) -> Result<(), String> {
        self.names()?.iter().try_for_each(|name| self.delete(name))?;
        match fs::remove_file(self.path(USAGE)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot delete {USAGE}: {e}")),
            _ => self.seal.forget(),
        }
    }

    fn locked(&self) -> bool {
        self.seal.locked()
    }

    fn unlock(&self) -> Result<bool, String> {
        self.seal.unlock()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flip(data: &[u8]) -> Result<Vec<u8>, String> {
        Ok(data.iter().map(|b| !b).collect())
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("file-vault-{}", std::process::id()));
        let vault = FileVault::new(dir.clone(), flip, flip).unwrap();
        let entry = Entry::new("secret-value".to_owned().into(), Default::default());
        vault.put("A_KEY", &entry).unwrap();
        fs::write(dir.join("usage-today.json"), "{}").unwrap();
        assert_eq!(vault.names().unwrap(), ["A_KEY"]);
        assert_eq!(vault.get("A_KEY").unwrap().unwrap().value.as_str(), "secret-value");
        let raw = fs::read(dir.join("A_KEY.json")).unwrap();
        assert!(!raw.windows(6).any(|w| w == b"secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&dir.join("A_KEY.json"))), (0o700, 0o600));
        }
        vault.delete("A_KEY").unwrap();
        assert!(vault.get("A_KEY").unwrap().is_none());
        vault.clear().unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}

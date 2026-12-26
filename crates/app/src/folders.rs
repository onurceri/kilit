//! How the human arranged the saved keys. Only the names of keys are here, and a
//! key that is in no folder of theirs is in the last one, which has no name.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub name: String,
    pub closed: bool,
    /// In the human's own order.
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Folders(Vec<Folder>);

/// Where a dragged key would land.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// At the end of a folder.
    Into(String),
    Beside {
        key: String,
        after: bool,
    },
}

impl Default for Folders {
    fn default() -> Self {
        Self(vec![Folder::default()])
    }
}

impl Folders {
    pub fn all(&self) -> &[Folder] {
        &self.0
    }

    /// Whether there are folders apart from the one without a name.
    pub fn any(&self) -> bool {
        self.0.len() > 1
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Folder> {
        self.0.iter_mut().find(|f| f.name == name)
    }

    /// The position of the folder that a key is in, and of the key in it.
    pub fn position(&self, key: &str) -> (usize, usize) {
        let place = |(i, f): (usize, &Folder)| f.keys.iter().position(|k| k == key).map(|at| (i, at));
        self.0.iter().enumerate().find_map(place).unwrap_or((self.0.len() - 1, usize::MAX))
    }

    pub fn folder_of(&self, key: &str) -> &Folder {
        &self.0[self.position(key).0]
    }

    pub fn place(&mut self, key: &str, place: &Place) {
        let (folder, at) = match place {
            Place::Into(name) => match self.0.iter().position(|f| f.name == *name) {
                Some(folder) => (folder, usize::MAX),
                None => return,
            },
            Place::Beside { key: other, .. } if other == key => return,
            Place::Beside { key: other, after } => {
                let (folder, at) = self.position(other);
                (folder, at.saturating_add(usize::from(*after)))
            }
        };
        let (from, was) = self.position(key);
        self.0[from].keys.retain(|k| k != key);
        // Taking the key out moved the ones after it.
        let at = if from == folder && was < at { at - 1 } else { at };
        let keys = &mut self.0[folder].keys;
        keys.insert(at.min(keys.len()), key.to_owned());
    }

    /// One step up or down, also into the next folder, which then opens.
    pub fn nudge(&mut self, key: &str, up: bool) {
        let (folder, at) = self.position(key);
        let last = self.0[folder].keys.len().saturating_sub(1);
        if up && at > 0 && at <= last {
            self.0[folder].keys.swap(at, at - 1);
        } else if !up && at < last {
            self.0[folder].keys.swap(at, at + 1);
        } else if let Some(next) = if up { folder.checked_sub(1) } else { Some(folder + 1) }
            && next < self.0.len()
        {
            self.0[folder].keys.retain(|k| k != key);
            let next = &mut self.0[next];
            next.closed = false;
            next.keys.insert(if up { next.keys.len() } else { 0 }, key.to_owned());
        }
    }

    /// Moves a folder before or after another one. The one without a name stays last.
    pub fn move_folder(&mut self, name: &str, other: &str, after: bool) {
        if name == other || name.is_empty() {
            return;
        }
        let Some(from) = self.0.iter().position(|f| f.name == name) else { return };
        let folder = self.0.remove(from);
        let last = self.0.len() - 1;
        let to = self.0.iter().position(|f| f.name == other).map_or(last, |at| at + usize::from(after));
        self.0.insert(to.min(last), folder);
    }

    /// Makes a folder at the top, or gives the folder `old` another name.
    pub fn name(&mut self, old: &str, new: &str) -> Result<(), &'static str> {
        let new = new.trim();
        if new.is_empty() {
            return Err("Type a name first.");
        }
        if new.chars().count() > 40 {
            return Err("Use up to 40 characters.");
        }
        if new != old && self.0.iter().any(|f| f.name.to_lowercase() == new.to_lowercase() && f.name != old) {
            return Err("There is already a folder with this name.");
        }
        let new = new.replace(char::is_control, " ");
        match self.get_mut(old).filter(|f| !f.name.is_empty()) {
            Some(folder) => folder.name = new,
            None => self.0.insert(0, Folder { name: new, ..Default::default() }),
        }
        Ok(())
    }

    /// The keys of the folder go to the ones without a folder.
    pub fn remove(&mut self, name: &str) {
        if let Some(at) = self.0.iter().position(|f| f.name == name && !name.is_empty()) {
            let keys = self.0.remove(at).keys;
            self.0.last_mut().expect("the folder without a name stays").keys.extend(keys);
        }
    }

    /// One line per folder and key, for the settings.
    pub fn write(&self) -> String {
        let folder = |f: &Folder| {
            let head = if f.closed { "closed" } else { "folder" };
            let keys: String = f.keys.iter().map(|k| format!("key={k}\n")).collect();
            format!("{head}={}\n{keys}", f.name)
        };
        self.0.iter().map(folder).collect()
    }

    /// Reads what `write` made, and skips other lines.
    pub fn read(text: &str) -> Self {
        let mut folders = Self::default();
        let mut now = 0;
        for (kind, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let last = folders.0.len() - 1;
            match kind {
                "folder" | "closed" => {
                    now = folders.0.iter().position(|f| f.name == value).unwrap_or(last);
                    if folders.0[now].name != value {
                        folders.0.insert(now, Folder { name: value.into(), ..Default::default() });
                    }
                    folders.0[now].closed = kind == "closed";
                }
                "key" if folders.position(value).1 == usize::MAX => folders.0[now].keys.push(value.into()),
                _ => {}
            }
        }
        folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Folders {
        let folder = |name: &str, keys: &[&str]| Folder {
            name: name.into(),
            closed: false,
            keys: keys.iter().map(|k| k.to_string()).collect(),
        };
        Folders(vec![folder("Media", &["A", "B", "C"]), folder("Work", &["D"]), folder("", &["E", "F"])])
    }

    fn shown(f: &Folders) -> String {
        f.0.iter().map(|f| f.keys.concat()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn keys_move() {
        let beside = |key: &str, after| Place::Beside { key: key.into(), after };
        for (key, place, expected) in [
            ("A", beside("C", true), "BCA|D|EF"),
            ("A", beside("C", false), "BAC|D|EF"),
            ("C", beside("A", false), "CAB|D|EF"),
            ("B", beside("B", true), "ABC|D|EF"),
            ("E", beside("D", false), "ABC|ED|F"),
            ("A", Place::Into("Work".into()), "BC|DA|EF"),
            ("D", Place::Into(String::new()), "ABC||EFD"),
            ("A", Place::Into("Gone".into()), "ABC|D|EF"),
            ("NEW", beside("E", true), "ABC|D|ENEWF"),
        ] {
            let mut f = folders();
            f.place(key, &place);
            assert_eq!(shown(&f), expected, "{key} {place:?}");
        }
    }

    #[test]
    fn keys_step_through_the_folders() {
        for (key, up, expected) in [
            ("B", true, "BAC|D|EF"),
            ("B", false, "ACB|D|EF"),
            ("A", true, "ABC|D|EF"),
            ("C", false, "AB|CD|EF"),
            ("D", true, "ABCD||EF"),
            ("F", false, "ABC|D|EF"),
        ] {
            let mut f = folders();
            f.nudge(key, up);
            assert_eq!(shown(&f), expected, "{key} {up}");
        }
    }

    #[test]
    fn survives_a_file() {
        let mut f = folders();
        f.get_mut("Work").unwrap().closed = true;
        f.get_mut("").unwrap().closed = true;
        assert_eq!(Folders::read(&f.write()), f);
        assert_eq!(Folders::read("nonsense\nkey=A\nfolder=X\nkey=A\n").write(), "folder=X\nfolder=\nkey=A\n");
    }

    #[test]
    fn folders_change() {
        let names = |f: &Folders| f.0.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join("|");
        let mut f = folders();
        f.move_folder("Media", "Work", true);
        assert_eq!(names(&f), "Work|Media|");
        f.move_folder("Work", "", true);
        assert_eq!(names(&f), "Media|Work|", "the one without a name stays last");
        assert!(f.name("", " New ").is_ok() && f.name("Work", "Job").is_ok() && f.name("Job", "job").is_ok());
        assert_eq!(names(&f), "New|Media|job|");
        assert!(f.name("", "media").is_err() && f.name("job", "New").is_err() && f.name("", " ").is_err());
        assert!(f.name("", &"x".repeat(41)).is_err());
        f.remove("Media");
        f.remove("");
        assert_eq!((names(&f).as_str(), shown(&f).as_str()), ("New|job|", "|D|EFABC"));
    }
}

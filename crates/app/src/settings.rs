//! How the human likes the window. A matter of taste, so it is a plain file and
//! not kept by the service.

use crate::folders::Folders;
use rune::ColorScheme;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

pub const THEMES: [(Theme, &str); 3] = [(Theme::System, "System"), (Theme::Light, "Light"), (Theme::Dark, "Dark")];

impl Theme {
    pub fn dark(self, system: bool) -> bool {
        match self {
            Theme::System => system,
            Theme::Light => false,
            Theme::Dark => true,
        }
    }

    /// For the parts of the window that the system draws.
    pub fn scheme(self) -> ColorScheme {
        match self {
            Theme::System => ColorScheme::System,
            Theme::Light => ColorScheme::Light,
            Theme::Dark => ColorScheme::Dark,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Name,
    Used,
    Urgent,
    /// As the human dragged them.
    Manual,
}

pub const SORTS: [(Sort, &str); 4] =
    [(Sort::Name, "Name"), (Sort::Used, "Usage"), (Sort::Urgent, "Urgent"), (Sort::Manual, "Manual")];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    pub sort: Sort,
    pub folders: Folders,
}

fn name_of<T: PartialEq>(all: &[(T, &'static str)], value: T) -> &'static str {
    all.iter().find(|(v, _)| *v == value).map_or("", |(_, name)| name)
}

fn by_name<T: Copy + Default>(all: &[(T, &str)], name: &str) -> T {
    all.iter().find(|(_, n)| *n == name).map_or(T::default(), |(v, _)| *v)
}

impl Settings {
    pub fn load() -> Self {
        file().map_or(Self::default(), |file| Self::read(&file))
    }

    fn read(file: &Path) -> Self {
        let text = fs::read_to_string(file).unwrap_or_default();
        let mut settings = Self { folders: Folders::read(&text), ..Default::default() };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("theme", name)) => settings.theme = by_name(&THEMES, name),
                Some(("sort", name)) => settings.sort = by_name(&SORTS, name),
                _ => {}
            }
        }
        settings
    }

    /// Best effort: without the file, a choice lasts until the app ends.
    pub fn save(&self) {
        // Tests press these buttons too.
        if let Some(file) = file().filter(|_| !cfg!(test)) {
            self.write(&file);
        }
    }

    fn write(&self, file: &Path) {
        let (theme, sort) = (name_of(&THEMES, self.theme), name_of(&SORTS, self.sort));
        let text = format!("theme={theme}\nsort={sort}\n{}", self.folders.write());
        let _ = file.parent().map(fs::create_dir_all);
        let _ = fs::write(file, text);
    }
}

fn file() -> Option<PathBuf> {
    Some(kilit_client::settings_dir()?.join(kilit_client::SETTINGS))
}

#[test]
fn remembers_the_choices() {
    let dir = std::env::temp_dir().join(format!("settings-{}", std::process::id()));
    let file = dir.join("new").join("settings");
    assert_eq!(Settings::read(&file), Settings::default());
    let folders = Folders::read("closed=a=b\nkey=FAL_KEY\nfolder=\n");
    let chosen = Settings { theme: Theme::Light, sort: Sort::Manual, folders };
    chosen.write(&file);
    assert_eq!(Settings::read(&file), chosen);
    fs::write(&file, "theme=purple\nsort\n").unwrap();
    assert_eq!(Settings::read(&file), Settings::default());
    fs::remove_dir_all(dir).unwrap();
}

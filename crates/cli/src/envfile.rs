//! Secret references in `.env` files: `FAL_KEY=secret://FAL_KEY`.

use crate::Result;
use kilit_protocol::brand::COMMAND;
use kilit_protocol::{GrantedItem, SCHEME};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Read when no file is named, and may be missing.
const FILES: [&str; 2] = [".env", ".env.local"];
/// Where `request` writes when no file is named.
pub const DEFAULT: &str = ".env.local";

fn read(file: &str) -> Result<String> {
    match fs::read_to_string(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        other => other.map_err(|e| format!("{file}: {e}")),
    }
}

fn parse(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, value) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
    // As in dotenv tools, a comment starts after a space.
    let value = value.split(" #").next().unwrap_or_default();
    Some((key.trim(), value.trim().trim_matches(['"', '\''])))
}

/// The secret that a variable refers to, and the file that says so.
pub struct Ref<'a> {
    pub name: String,
    pub file: &'a str,
}

/// Variables that refer to a secret, in the files that were named or else the default ones.
/// A later file wins, as in dotenv tools.
pub fn refs<'a>(named: &[&'a str]) -> Result<BTreeMap<String, Ref<'a>>> {
    let mut refs = BTreeMap::new();
    let files: &[&'a str] = if named.is_empty() { &FILES } else { named };
    for &file in files {
        // A named file that is missing is most likely a mistake.
        let text = match named {
            [] => read(file)?,
            _ => fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?,
        };
        for (key, value) in text.lines().filter_map(parse) {
            match value.strip_prefix(SCHEME) {
                Some(name) => refs.insert(key.to_owned(), Ref { name: name.to_owned(), file }),
                None => refs.remove(key),
            };
        }
    }
    Ok(refs)
}

/// For each secret that the project has no access to, the command that asks for it in a
/// way that fits the reference. It still needs `--host`.
pub fn missing(refs: &BTreeMap<String, Ref>, items: &[GrantedItem], named: bool) -> BTreeMap<String, String> {
    let mut missing = BTreeMap::new();
    for (variable, r) in refs.iter().filter(|(_, r)| !items.iter().any(|i| i.name == r.name)) {
        // One command for each secret, the plain one if there is one.
        if *variable == r.name || !missing.contains_key(&r.name) {
            missing.insert(r.name.clone(), request_command(variable, r, named));
        }
    }
    missing
}

fn request_command(variable: &str, r: &Ref, named: bool) -> String {
    let mut command = format!("{COMMAND} request {}", quoted(&r.name));
    if variable != r.name {
        command += &format!(" --as {}", quoted(variable));
    }
    // Not for a default file that was not named: `run --env-file` would then skip the other.
    if named && r.file != DEFAULT {
        command += &format!(" --env-file {}", quoted(r.file));
    }
    command
}

/// The word as a shell takes it for one argument.
pub fn quoted(word: &str) -> Cow<'_, str> {
    let plain = |c: char| c.is_alphanumeric() || "_-./:".contains(c) || cfg!(windows) && c == '\\';
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else if cfg!(windows) {
        format!("\"{word}\"").into()
    } else {
        format!("'{}'", word.replace('\'', r"'\''")).into()
    }
}

pub fn valid_variable(variable: &str) -> bool {
    variable.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && variable.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Whether the reference is already there. A different value is an error, which does not
/// repeat that value, because it may be a real key.
pub fn check(file: &str, variable: &str, name: &str) -> Result<bool> {
    // Found here and not only when writing, which is after the human answered.
    let folder = Path::new(file).parent().filter(|f| !f.as_os_str().is_empty());
    if folder.is_some_and(|f| !f.is_dir()) {
        return Err(format!("{file}: there is no such folder"));
    }
    match read(file)?.lines().filter_map(parse).rfind(|(key, _)| *key == variable) {
        None => Ok(false),
        Some((_, value)) if value.strip_prefix(SCHEME) == Some(name) => Ok(true),
        Some(_) => Err(format!("{file} already sets {variable}; replace that line with {variable}={SCHEME}{name}")),
    }
}

pub fn add(file: &str, variable: &str, name: &str) -> Result<()> {
    if check(file, variable, name)? {
        return Ok(());
    }
    let mut text = read(file)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.contains(SCHEME) {
        let flag = match FILES.contains(&file) {
            true => String::new(),
            false => format!(" --env-file {}", quoted(file)),
        };
        text.push_str(&format!("# {SCHEME} values only work through: {COMMAND} run{flag} -- YOUR_COMMAND\n"));
    }
    text.push_str(&format!("{variable}={SCHEME}{name}\n"));
    fs::write(file, text).map_err(|e| format!("{file}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_have_sane_names() {
        for ok in ["FAL_KEY", "fal_key", "_X", "A1"] {
            assert!(valid_variable(ok), "{ok}");
        }
        for bad in ["", "1A", "A B", "A=B", "A\nB", "A-B", "A.B"] {
            assert!(!valid_variable(bad), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn quotes_what_a_shell_would_split() {
        assert_eq!(quoted("config/.env.production"), "config/.env.production");
        assert_eq!(quoted("my env"), "'my env'");
        assert_eq!(quoted("it's;$(x)"), r"'it'\''s;$(x)'");
    }
}

//! Secret references in `.env` files: `FAL_KEY=secret://FAL_KEY`.

use crate::Result;
use kilit_protocol::SCHEME;
use kilit_protocol::brand::COMMAND;
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;

pub const FILES: [&str; 2] = [".env", ".env.local"];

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

/// Variables that refer to a secret. A later file wins, as in dotenv tools.
pub fn refs(files: &[&str]) -> Result<BTreeMap<String, String>> {
    let mut refs = BTreeMap::new();
    for file in files {
        for (key, value) in read(file)?.lines().filter_map(parse) {
            match value.strip_prefix(SCHEME) {
                Some(name) => refs.insert(key.to_owned(), name.to_owned()),
                None => refs.remove(key),
            };
        }
    }
    Ok(refs)
}

/// Whether the reference is already there. A different value is an error.
pub fn check(file: &str, name: &str) -> Result<bool> {
    match read(file)?.lines().filter_map(parse).find(|(key, _)| *key == name) {
        None => Ok(false),
        Some((_, value)) if value.strip_prefix(SCHEME) == Some(name) => Ok(true),
        Some(_) => Err(format!("{file} already sets {name}; replace that line with {name}={SCHEME}{name}")),
    }
}

pub fn add(file: &str, name: &str) -> Result<()> {
    if check(file, name)? {
        return Ok(());
    }
    let mut text = read(file)?;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.contains(SCHEME) {
        text.push_str(&format!("# {SCHEME} values only work through: {COMMAND} run -- YOUR_COMMAND\n"));
    }
    text.push_str(&format!("{name}={SCHEME}{name}\n"));
    fs::write(file, text).map_err(|e| format!("{file}: {e}"))
}

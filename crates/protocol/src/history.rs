//! What is remembered about the use of keys, and how to ask for it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Happened {
    /// A request sent the key to a host. It says nothing about the host's answer.
    Used,
    /// A request was stopped, or a command that wanted the key did not start.
    Blocked,
    /// The human was asked.
    Requested,
    Approved,
    Declined,
    /// Access was taken away.
    Revoked,
}

impl Happened {
    pub const ALL: [(Self, &str); 6] = [
        (Self::Used, "used"),
        (Self::Blocked, "blocked"),
        (Self::Requested, "requested"),
        (Self::Approved, "approved"),
        (Self::Declined, "declined"),
        (Self::Revoked, "revoked"),
    ];

    pub fn word(self) -> &'static str {
        Self::ALL.iter().find(|(h, _)| *h == self).map_or("", |(_, word)| word)
    }
}

/// Why it happened. A fixed list, so that no other text gets into the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Expired,
    NoAccess,
    Limit,
    /// The key was in a header that does not get keys.
    Header,
    /// The use could not be counted.
    Error,
    /// For one run only.
    Run,
    /// For a new value of the key.
    NewValue,
    /// Without asking, because the human chose that for the key.
    Rule,
    /// The key was deleted.
    Deleted,
}

impl Reason {
    pub fn words(self) -> &'static str {
        match self {
            Self::Expired => "the access had expired",
            Self::NoAccess => "the project had no access",
            Self::Limit => "the daily limit was reached",
            Self::Header => "the key was in a header that does not get keys",
            Self::Error => "the use could not be counted",
            Self::Run => "for one run",
            Self::NewValue => "for a new value",
            Self::Rule => "without asking, as you chose",
            Self::Deleted => "the key was deleted",
        }
    }
}

/// A folder's name, and a short id that tells apart folders with the same name. The
/// history does not keep the path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Project {
    pub label: String,
    pub id: String,
}

impl Project {
    pub fn of(path: &str) -> Self {
        // FNV-1a, because the id must stay the same in all versions.
        let hash =
            path.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
        let label = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
        Self { label: label.chars().filter(|c| !c.is_control()).take(60).collect(), id: format!("{:08x}", hash >> 32) }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// In seconds since 1970, in UTC.
    pub time: u64,
    pub what: Happened,
    /// The key's name.
    pub name: String,
    pub project: Project,
    /// The program that started it, guessed from its name. Any program can pick any name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Where the key went, or was to go.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

/// Every given part has to match.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub name: Option<String>,
    /// A project's label or id.
    pub project: Option<String>,
    /// Empty for programs that nobody knows.
    pub tool: Option<String>,
    /// From this time on, and before that one.
    pub from: Option<u64>,
    pub until: Option<u64>,
    pub what: Option<Happened>,
}

impl Filter {
    pub fn matches(&self, e: &Event) -> bool {
        let is = |wanted: &Option<String>, texts: &[&str]| {
            wanted.as_ref().is_none_or(|w| texts.iter().any(|t| t.eq_ignore_ascii_case(w)))
        };
        is(&self.name, &[&e.name])
            && is(&self.project, &[&e.project.label, &e.project.id])
            && is(&self.tool, &[e.tool.as_deref().unwrap_or_default()])
            && self.from.is_none_or(|t| e.time >= t)
            && self.until.is_none_or(|t| e.time < t)
            && self.what.is_none_or(|w| e.what == w)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pause {
    pub from: u64,
    pub until: Option<u64>,
}

/// What matched, with numbers for all of it but only the latest events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub on: bool,
    /// Nothing before this time is known.
    pub since: u64,
    /// The last time it was off, if that is not before `since`.
    pub pause: Option<Pause>,
    /// Something could not be written or read, so events may be missing.
    pub incomplete: bool,
    /// All events that are kept, whether they match or not.
    pub kept: u32,
    pub counts: BTreeMap<Happened, u32>,
    /// The newest first.
    pub events: Vec<Event>,
}

/// The programs that are known, by the first word of their name.
pub const TOOLS: [(&str, &str); 13] = [
    ("claude", "Claude Code"),
    ("codex", "Codex"),
    ("cursor", "Cursor"),
    ("opencode", "OpenCode"),
    ("gemini", "Gemini CLI"),
    ("copilot", "Copilot"),
    ("amp", "Amp"),
    ("windsurf", "Windsurf"),
    ("zed", "Zed"),
    ("code", "VS Code"),
    ("pi", "pi"),
    ("qwen", "Qwen Code"),
    ("grok", "Grok Build"),
];

/// The usual name of a known tool, or nothing. Never the name of the process itself.
pub fn tool(process: &str) -> Option<&'static str> {
    let first = process.split([' ', '.', '-']).next().unwrap_or_default().to_lowercase();
    TOOLS.iter().find(|(name, _)| *name == first).map(|(_, tool)| *tool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_with_the_same_folder_name_differ() {
        let (a, b) = (Project::of("/Users/me/work/shop"), Project::of("/Users/me/old/shop"));
        assert!(a.label == "shop" && b.label == "shop" && a.id != b.id && a.id.len() == 8);
        assert_eq!(a, Project::of("/Users/me/work/shop"));
        assert_eq!(Project::of(r"C:\work\shop").label, "shop");
        assert_eq!(Project::of("/").label, "");
    }

    #[test]
    fn only_known_tools_get_a_name() {
        assert_eq!(
            (tool("claude"), tool("Cursor.exe"), tool("Cursor Helper")),
            (Some("Claude Code"), Some("Cursor"), Some("Cursor"))
        );
        assert_eq!((tool("my-secret-script"), tool("")), (None, None));
    }
}

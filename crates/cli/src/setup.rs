//! Tells coding agents about the command: through a skill for the whole
//! computer (`setup`) or through a repository's instruction files (`init`).

use crate::{Result, project_root};
use kilit_protocol::brand::{COMMAND, NAME};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::ExitCode;

const SKILL: &str = include_str!("../../../plugin/skills/api-keys-and-secrets/SKILL.md");
/// Says what it is for, because some agents, such as Codex, show the model only the
/// names of skills. It used to be the command's name.
const SKILL_NAME: &str = "api-keys-and-secrets";
/// In every version of the skill, and hardly in one by someone else.
const OURS: &str = "=secret://NAME";
/// The command that the skill is written with.
const WRITTEN_FOR: &str = "kilit";
/// Not branded, so that a new name does not add a second copy.
const MARK: &str = "<!-- secret:// -->";

/// The first is read by Codex, Cursor, OpenCode, pi and Gemini CLI, among others.
const SKILL_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];

fn skill() -> String {
    SKILL.replace(WRITTEN_FOR, COMMAND)
}

/// The skill without its header, for files that are always loaded.
fn instructions() -> String {
    let skill = skill();
    let body = skill.splitn(3, "---\n").nth(2).unwrap_or_default().trim_start();
    format!("{MARK}\n{}", body.replacen("# ", "## ", 1))
}

pub fn setup() -> Result<ExitCode> {
    let home = std::env::home_dir().ok_or("no home directory")?;
    install_skill(&home)?;
    println!("Agents on this computer now know {NAME}. Restart the ones that are open.");
    Ok(ExitCode::SUCCESS)
}

fn install_skill(home: &Path) -> Result<()> {
    for dir in SKILL_DIRS {
        let dir = home.join(dir).join(SKILL_NAME);
        let file = dir.join("SKILL.md");
        if fs::read_to_string(&file).is_ok_and(|old| !old.contains(OURS)) {
            return Err(format!("{} is a different skill; move it away first", file.display()));
        }
        let write = fs::create_dir_all(&dir).and_then(|_| fs::write(&file, skill()));
        write.map_err(|e| format!("{}: {e}", file.display()))?;
        println!("Wrote {}", file.display());
    }
    remove_skill_named(COMMAND, home);
    Ok(())
}

/// The counterpart of `install_skill`. Leaves other skills and extra files alone.
pub fn remove_skill(home: &Path) {
    for name in [SKILL_NAME, COMMAND] {
        remove_skill_named(name, home);
    }
}

fn remove_skill_named(name: &str, home: &Path) {
    for dir in SKILL_DIRS {
        let dir = home.join(dir).join(name);
        let file = dir.join("SKILL.md");
        if fs::read_to_string(&file).is_ok_and(|text| text.contains(OURS)) && fs::remove_file(&file).is_ok() {
            let _ = fs::remove_dir(&dir);
            println!("Removed {}", file.display());
        }
    }
}

pub fn init() -> Result<ExitCode> {
    init_in(Path::new(&project_root()?))?;
    Ok(ExitCode::SUCCESS)
}

fn init_in(root: &Path) -> Result<()> {
    // AGENTS.md first: when CLAUDE.md links to it or imports it, one copy is enough.
    for name in ["AGENTS.md", "CLAUDE.md"] {
        let file = root.join(name);
        let old = match fs::read_to_string(&file) {
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            other => other.map_err(|e| format!("{name}: {e}"))?,
        };
        if old.contains(MARK) || (name == "CLAUDE.md" && old.lines().any(|l| l.trim() == "@AGENTS.md")) {
            println!("{name} already has the instructions.");
            continue;
        }
        let gap = match old.as_str() {
            "" => "",
            s if s.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        fs::write(&file, format!("{old}{gap}{}", instructions())).map_err(|e| format!("{name}: {e}"))?;
        println!("{name} now tells agents how to use {COMMAND}.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skill_has_a_header_and_uses_the_command() {
        assert!(SKILL.starts_with(&format!("---\nname: {SKILL_NAME}\n")) && SKILL.contains(OURS));
        assert!(skill().contains(&format!("`{COMMAND} request NAME")));
        assert!(instructions().starts_with("<!-- secret:// -->\n## ") && !instructions().contains("description:"));
    }

    #[test]
    fn installs_the_skill_but_never_over_another_one() {
        let home = tempfile::tempdir().unwrap();
        install_skill(home.path()).unwrap();
        install_skill(home.path()).unwrap();
        let file = home.path().join(".claude/skills").join(SKILL_NAME).join("SKILL.md");
        assert_eq!(fs::read_to_string(&file).unwrap(), skill());
        remove_skill(home.path());
        assert!(!file.parent().unwrap().exists() && home.path().join(".claude/skills").exists());
        install_skill(home.path()).unwrap();
        fs::write(&file, "mine").unwrap();
        remove_skill(home.path());
        assert!(install_skill(home.path()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    }

    #[test]
    fn replaces_the_skill_with_the_old_name() {
        let home = tempfile::tempdir().unwrap();
        let [ours, other] = SKILL_DIRS.map(|dir| home.path().join(dir).join(COMMAND));
        for (dir, text) in [(&ours, "Adds `NAME=secret://NAME`."), (&other, "mine")] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("SKILL.md"), text).unwrap();
        }
        install_skill(home.path()).unwrap();
        assert!(!ours.exists() && other.exists(), "a skill by someone else stays");
        assert!(SKILL_DIRS.iter().all(|dir| home.path().join(dir).join(SKILL_NAME).join("SKILL.md").exists()));
        fs::create_dir_all(&ours).unwrap();
        fs::write(ours.join("SKILL.md"), SKILL).unwrap();
        remove_skill(home.path());
        assert!(!ours.exists() && other.exists());
    }

    #[test]
    fn keeps_existing_text_and_adds_one_copy() {
        let dir = tempfile::tempdir().unwrap();
        let read = |n: &str| fs::read_to_string(dir.path().join(n)).unwrap();
        fs::write(dir.path().join("CLAUDE.md"), "# Mine").unwrap();
        init_in(dir.path()).unwrap();
        init_in(dir.path()).unwrap();
        assert_eq!(read("AGENTS.md"), instructions());
        assert_eq!(read("CLAUDE.md"), format!("# Mine\n\n{}", instructions()));
    }

    #[test]
    fn an_importing_claude_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        init_in(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_claude_file_gets_one_copy() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("AGENTS.md", dir.path().join("CLAUDE.md")).unwrap();
        init_in(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap(), instructions());
    }
}

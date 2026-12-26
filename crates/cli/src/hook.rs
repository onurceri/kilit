//! A Claude Code hook that stops keys on their way into a chat or a file.
//! Reads the event from standard input: https://code.claude.com/docs/en/hooks

use crate::Result;
use kilit_protocol::brand::COMMAND;
use serde_json::{Value, json};
use std::process::ExitCode;

pub fn hook() -> Result<ExitCode> {
    let event = serde_json::from_reader(std::io::stdin()).map_err(|e| format!("not a hook event: {e}"))?;
    if let Some(answer) = answer(&event) {
        println!("{answer}");
    }
    Ok(ExitCode::SUCCESS)
}

fn answer(event: &Value) -> Option<Value> {
    if event["hook_event_name"] == "UserPromptSubmit" {
        let kind = find_key(event["prompt"].as_str()?)?;
        let reason = format!(
            "This message contains what looks like {kind}, so it was not sent. Leave the key out and just say which \
             service you want to use. The agent then asks for the key with `{COMMAND} request`, and you enter it in a \
             separate window."
        );
        return Some(json!({ "decision": "block", "reason": reason }));
    }
    let input = &event["tool_input"];
    let kind = ["content", "new_string"].iter().find_map(|field| find_key(input[field].as_str()?))?;
    let reason = format!(
        "This writes what looks like {kind} to a file. Use `{COMMAND} request NAME --host HOST` and read the \
         environment variable instead."
    );
    Some(json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
    }}))
}

/// Only formats that are hard to mistake: a wrong match would block a message.
fn find_key(text: &str) -> Option<&'static str> {
    const PREFIXES: [(&str, usize, &str); 13] = [
        ("sk-ant-", 40, "an Anthropic key"),
        ("sk-proj-", 40, "an OpenAI key"),
        ("sk-svcacct-", 40, "an OpenAI key"),
        ("sk-or-v1-", 40, "an OpenRouter key"),
        ("sk_live_", 24, "a Stripe key"),
        ("rk_live_", 24, "a Stripe key"),
        ("ghp_", 36, "a GitHub token"),
        ("gho_", 36, "a GitHub token"),
        ("github_pat_", 50, "a GitHub token"),
        ("glpat-", 20, "a GitLab token"),
        ("xoxb-", 40, "a Slack token"),
        ("AIza", 39, "a Google key"),
        ("hf_", 34, "a Hugging Face token"),
    ];
    let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':')));
    words.filter(|w| varied(w)).find_map(|word| {
        // `KEY:value` without a space is one word, and so is a fal key.
        let parts = word.split(':').filter(|p| varied(p));
        let prefix = |w: &str| PREFIXES.iter().find(|(p, n, _)| w.starts_with(p) && w.len() >= *n).map(|p| p.2);
        parts.clone().find_map(prefix).or_else(|| is_fal_key(word).then_some("a fal key"))
    })
}

/// Examples in documentation repeat a character: `sk-ant-xxxxxxxx`.
fn varied(word: &str) -> bool {
    let mut seen: Vec<char> = word.chars().collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len() >= 12
}

/// A UUID, a colon and 32 hexadecimal digits.
fn is_fal_key(word: &str) -> bool {
    let hex = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    word.split_once(':').is_some_and(|(id, key)| {
        let groups: Vec<_> = id.split('-').collect();
        hex(key, 32) && groups.len() == 5 && groups.iter().zip([8, 4, 4, 4, 12]).all(|(g, n)| hex(g, n))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Put together here, so that scanners do not report this file.
    fn github() -> String {
        ["gh", "p_", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8"].concat()
    }

    #[test]
    fn stops_a_pasted_key_without_repeating_it() {
        let event = json!({ "hook_event_name": "UserPromptSubmit", "prompt": format!("use this: {}.", github()) });
        let answer = answer(&event).unwrap();
        assert_eq!(answer["decision"], "block");
        assert!(answer["reason"].as_str().unwrap().contains("GitHub") && !answer.to_string().contains(&github()));
    }

    #[test]
    fn stops_a_key_written_to_a_file() {
        let fal = "0a1b2c3d-4e5f-6789-abcd-ef0123456789:0123456789abcdef0123456789abcdef";
        for text in [format!("FAL_KEY={fal}"), format!("TOKEN:{}", github()), format!("\"{}\"", github())] {
            let event = json!({ "hook_event_name": "PreToolUse", "tool_input": { "content": text } });
            assert_eq!(answer(&event).unwrap()["hookSpecificOutput"]["permissionDecision"], "deny", "{text}");
        }
    }

    #[test]
    fn leaves_everything_else_alone() {
        let hash = "FAL_KEY=secret://FAL_KEY 0a1b2c3d-4e5f-6789-abcd-ef0123456789 9f86d081884c7d659a2feaa0c55ad015";
        for prompt in ["add a sk-ant- check", hash, "ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx", ""] {
            assert!(answer(&json!({ "hook_event_name": "UserPromptSubmit", "prompt": prompt })).is_none(), "{prompt}");
        }
        assert!(answer(&json!({ "hook_event_name": "PreToolUse", "tool_input": { "command": "ls" } })).is_none());
        assert!(answer(&json!([])).is_none());
    }
}

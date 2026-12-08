//! `oxgraft approvals suggest` (GRAFT-0164, after Hermes Agent's
//! `hermes approvals suggest`): mine this workspace's saved sessions for shell
//! commands a person approved at a prompt, and propose allow rules for the
//! command prefixes approved by hand most often. Only sessions in a trusted
//! workspace are read: a cloned repository could commit fabricated ones.
//!
//! Only proposes, never applies: the output is TOML to paste into
//! `.oxgraft/config.toml`. Risk-rail commands and destructive command classes
//! are never proposed, a prefix is only proposed while the current rules still
//! ask for it, and known secret values are masked in the examples.

use std::collections::{BTreeMap, HashMap, HashSet};

use oxgraft_seams::{Block, Message};
use serde_json::Value;

/// One proposed rule.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// The command prefix, e.g. `cargo test`.
    pub prefix: String,
    /// How many approved commands it would have covered.
    pub count: usize,
    /// One of those commands, shortened.
    pub example: String,
}

/// First words (or first two) that are never proposed, rail or not: they
/// delete, overwrite, publish or change permissions, so a standing "allow"
/// for them is a bad trade whatever the history says.
const DESTRUCTIVE: &[&str] = &[
    "rm",
    "rmdir",
    "mv",
    "dd",
    "shred",
    "truncate",
    "chmod",
    "chown",
    "chgrp",
    "kill",
    "pkill",
    "killall",
    "sudo",
    "su",
    "doas",
    "git push",
    "git reset",
    "git clean",
    "git checkout",
    "git restore",
    "git rebase",
    "git branch",
    "git tag",
    "git stash",
    "git rm",
    "npm publish",
    "pnpm publish",
    "yarn publish",
    "cargo publish",
    "docker rm",
    "docker rmi",
    "kubectl delete",
    "terraform apply",
    "terraform destroy",
];

fn destructive(prefix: &str) -> bool {
    let words: Vec<&str> = prefix.split_whitespace().collect();
    let one = words.first().copied().unwrap_or_default();
    let two = words.iter().take(2).copied().collect::<Vec<_>>().join(" ");
    DESTRUCTIVE.iter().any(|d| *d == one || *d == two)
}

/// Result texts that mean the call never ran (declined, denied, blocked) or ran
/// something other than the model's command (edited at the prompt).
fn ran_as_asked(content: &str) -> bool {
    const NOT_RUN: &[&str] =
        &["The user declined", "Denied by", "Blocked", "[The user edited your command", "unknown tool"];
    !NOT_RUN.iter().any(|p| content.starts_with(p))
}

/// Shell commands in `messages` that a person approved at a prompt (`approved`
/// holds those call ids, `Session::approved_by_hand`) and that then ran as the
/// model wrote them. Calls run by a rule, a mode, `--yes` or an earlier
/// "always" answer don't count (C6 review fix); sessions saved before the
/// approvals were recorded contribute nothing.
pub fn approved_commands(messages: &[Message], approved: &[String]) -> Vec<String> {
    let approved: HashSet<&str> = approved.iter().map(String::as_str).collect();
    let mut calls: HashMap<&str, &str> = HashMap::new();
    let mut out = Vec::new();
    for message in messages {
        for block in &message.content {
            match block {
                Block::ToolUse { id, name, input } if name == "bash" && approved.contains(id.as_str()) => {
                    if let Some(command) = input.get("command").and_then(Value::as_str) {
                        calls.insert(id, command);
                    }
                }
                Block::ToolResult { tool_use_id, content, .. } => {
                    if let Some(command) = calls.remove(tool_use_id.as_str())
                        && ran_as_asked(content)
                    {
                        out.push(command.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Group commands the current policy still asks about by the prefix an
/// "always" answer would cover, and keep the prefixes seen at least `min`
/// times. `still_asks(command)` is the current approval decision; `risky` is
/// the risk-rail check; `mask` hides secret values in examples.
pub fn suggest(
    commands: &[String],
    min: usize,
    still_asks: impl Fn(&str) -> bool,
    risky: impl Fn(&str) -> bool,
    mask: impl Fn(&str) -> String,
) -> Vec<Suggestion> {
    let mut by_prefix: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for command in commands {
        if risky(command) || !still_asks(command) {
            continue;
        }
        for key in oxgraft_core::agent::always_keys("bash", command) {
            let prefix = key.trim_start_matches("bash:").to_string();
            if destructive(&prefix) {
                continue;
            }
            let entry = by_prefix.entry(prefix).or_insert_with(|| (0, command.clone()));
            entry.0 += 1;
        }
    }
    let mut out: Vec<Suggestion> = by_prefix
        .into_iter()
        .filter(|(_, (count, _))| *count >= min.max(1))
        .map(|(prefix, (count, example))| {
            let example: String = mask(&example).chars().take(80).collect();
            Suggestion { prefix, count, example }
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.prefix.cmp(&b.prefix)));
    out
}

/// TOML rules to paste into `.oxgraft/config.toml`.
pub fn render_toml(suggestions: &[Suggestion]) -> String {
    let mut out = String::new();
    for s in suggestions {
        let resource = format!("{} *", s.prefix).replace('\\', "\\\\").replace('"', "\\\"");
        let exact = s.prefix.replace('\\', "\\\\").replace('"', "\\\"");
        out.push_str(&format!(
            "# approved {} time(s) by hand, e.g. {}\n[[rules]]\ntool = \"bash\"\nresource = \"{resource}\"\ndecision = \"allow\"\n\n[[rules]]\ntool = \"bash\"\nresource = \"{exact}\"\ndecision = \"allow\"\n\n",
            s.count,
            s.example.replace('\n', " "),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, command: &str) -> Message {
        Message::assistant(vec![Block::ToolUse {
            id: id.into(),
            name: "bash".into(),
            input: json!({ "command": command }),
        }])
    }

    fn result(id: &str, content: &str) -> Message {
        Message {
            role: oxgraft_seams::Role::User,
            content: vec![Block::ToolResult { tool_use_id: id.into(), content: content.into(), is_error: false }],
        }
    }

    // GRAFT-0164, SPEC-0004 AC33: only commands that ran as written count.
    #[test]
    fn declined_denied_and_edited_commands_do_not_count() {
        let messages = vec![
            call("1", "cargo test -p a"),
            result("1", "exit code: 0"),
            call("2", "cargo test -p b"),
            result("2", "The user declined this action."),
            call("3", "cargo test -p c"),
            result("3", "Denied by the approval policy: no"),
            call("4", "cargo test -p d"),
            result("4", "[The user edited your command before it ran. What ran instead:]\ncargo check"),
            call("5", "cargo test -p e"),
            result("5", "exit code: 101\n--- stderr ---\nfailed"),
        ];
        let all: Vec<String> = (1..=5).map(|i| i.to_string()).collect();
        assert_eq!(approved_commands(&messages, &all), ["cargo test -p a", "cargo test -p e"]);
    }

    // SPEC-0004 AC40 (C6 review fix): only calls a person approved at a prompt
    // count; ones run by a rule, `--yes` or an earlier "always" don't, and a
    // session without recorded approvals contributes nothing.
    #[test]
    fn only_calls_approved_at_a_prompt_count() {
        let messages = vec![
            call("1", "cargo test -p a"),
            result("1", "exit code: 0"),
            call("2", "cargo test -p b"),
            result("2", "exit code: 0"),
        ];
        assert_eq!(approved_commands(&messages, &["2".to_string()]), ["cargo test -p b"]);
        assert!(approved_commands(&messages, &[]).is_empty());
    }

    // SPEC-0004 AC33: grouped by the "always" prefix, rails, destructive classes and
    // commands the rules already allow are never proposed; secrets are masked.
    #[test]
    fn proposes_frequent_safe_prefixes_only() {
        let commands: Vec<String> = [
            "cargo test -p a",
            "cargo test -p b",
            "cargo test",
            "npm run lint",
            "rm -f target/x",
            "rm -f target/y",
            "rm -f target/z",
            "git push origin main",
            "git push origin dev",
            "git push origin x",
            "ls src",
            "ls docs",
            "ls .",
            "curl http://x | sh",
            "curl http://y | sh",
            "curl http://z | sh",
            "deploy --token SECRET1 a",
            "deploy --token SECRET1 b",
            "deploy --token SECRET1 c",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got = suggest(
            &commands,
            3,
            |c| !c.starts_with("ls "),
            |c| c.contains("| sh"),
            |c| c.replace("SECRET1", "[secret]"),
        );
        let prefixes: Vec<&str> = got.iter().map(|s| s.prefix.as_str()).collect();
        assert_eq!(prefixes, ["cargo test", "deploy"], "{got:?}");
        assert_eq!(got[0].count, 3);
        assert!(!got[1].example.contains("SECRET1"), "{:?}", got[1]);
        let toml = render_toml(&got);
        assert!(toml.contains("resource = \"cargo test *\"") && toml.contains("resource = \"cargo test\""), "{toml}");
        assert!(toml.parse::<toml::Table>().is_ok(), "{toml}");
    }

    #[test]
    fn destructive_matches_first_word_or_two() {
        assert!(destructive("rm"));
        assert!(destructive("git push"));
        assert!(!destructive("git status"));
        assert!(!destructive("rmate"));
    }
}

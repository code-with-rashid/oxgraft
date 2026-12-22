//! `inert_reads`: ordered rules, plus auto-allow for shell commands that can only
//! read (GRAFT-0047). Clean-room from Crush's documented behaviour (FSL-1.1-MIT:
//! no source consulted): a command runs without asking only when the whole line is
//! one simple, known read-only command with no redirection, substitution,
//! pipeline, chaining, assignment or mutating argument.
//!
//! `git` is deliberately not included: even `git status` runs whatever the
//! repository's own `.git/config` says (fsmonitor, external diff, textconv), so a
//! repository that ships its `.git` could run code without a prompt.

use oxgraft_seams::{Action, ApprovalPolicy, Decision, Origin, Provenance, Seam, Strategy, StrategyInfo};

use super::OrderedRules;

/// Characters that make a command line more than one inert simple command.
const META: &[char] = &['>', '<', '|', ';', '&', '$', '`', '(', ')', '{', '}', '\n', '\r', '\\', '*', '?'];

/// Read-only commands whose arguments can't make them write, run code or reach the network.
const READERS: &[&str] = &[
    "ls", "pwd", "cat", "head", "tail", "wc", "grep", "rg", "tree", "file", "stat", "which", "du", "basename",
    "dirname", "realpath", "whoami", "uname", "echo", "diff", "cut", "sort", "nl",
];

/// Whether `command` is a single inert read-only command (see the module docs).
pub fn is_inert(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() || command.contains(META) {
        return false;
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    let (name, args) = (words[0], &words[1..]);
    // Reads stay inside the workspace, like the read tool: no absolute, home or parent paths.
    let outside = |a: &&str| {
        let a = a.trim_matches(['"', '\'']);
        let path = a.split_once('=').map_or(a, |(_, v)| v);
        // Attached option values too: `grep -f/etc/passwd`.
        let attached = if a.starts_with('-') && !a.starts_with("--") { a.get(2..).unwrap_or("") } else { "" };
        [path, attached]
            .iter()
            .any(|p| p.starts_with('/') || p.starts_with('~') || p.contains("..") || p.get(1..2) == Some(":"))
    };
    if args.iter().any(outside) {
        return false;
    }
    // Assignments (`FOO=1 ls`) and option-looking or quoted command names.
    if name.contains('=') || name.starts_with('-') || name.contains(['"', '\'']) {
        return false;
    }
    // Quotes are removed before an option is read: `sort '-o' f` is `sort -o
    // f` (review fix, iteration 943).
    let unquoted: Vec<String> = args.iter().map(|a| a.replace(['"', '\''], "")).collect();
    let args: Vec<&str> = unquoted.iter().map(String::as_str).collect();
    // A long option GNU getopt accepts abbreviated: `--out=f` and `--o f` are
    // `--output` (review fix, iteration 943).
    let abbreviates = |a: &str, full: &str, min: usize| {
        let name = a.split('=').next().unwrap_or(a);
        name.starts_with("--") && name.len() >= min && full.starts_with(name)
    };
    // A cluster of short options: `-uo f` holds `-o f` (review fix, iteration 943).
    let cluster_has = |a: &str, flags: &[char]| a.starts_with('-') && !a.starts_with("--") && a[1..].contains(flags);
    let mutating = |a: &&str| {
        a.starts_with("--output")
            || abbreviates(a, "--output", 3)
            || a.starts_with("--exec")
            || a.starts_with("--pre")
            || (a.starts_with("-o") && !a.starts_with("--"))
            || matches!(*a, "--in-place" | "-i" | "--delete" | "-delete")
    };
    match name {
        "find" => !args.iter().any(|a| {
            matches!(
                *a,
                "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"
            )
        }),
        // `sort -o file` writes; `rg --pre cmd` runs code; `sort --compress-program` runs code.
        // `sort -uo f`; `sort --co=prog` is `--compress-program=prog`.
        "sort" => !args.iter().any(|a| {
            mutating(a)
                || cluster_has(a, &['o'])
                || a.starts_with("--compress")
                || abbreviates(a, "--compress-program", 4)
        }),
        // `tree -no f` writes `f`; `tree -RH .` writes `00Tree.html` into every directory.
        "tree" => !args.iter().any(|a| mutating(a) || cluster_has(a, &['o', 'R'])),
        _ => READERS.contains(&name) && !args.iter().any(mutating),
    }
}

/// Ordered rules, with inert read-only shell commands allowed instead of asked.
#[derive(Debug, Clone)]
pub struct InertReads {
    rules: OrderedRules,
}

impl InertReads {
    pub fn new(rules: OrderedRules) -> Self {
        Self { rules }
    }
}

impl Default for InertReads {
    fn default() -> Self {
        Self::new(OrderedRules::default())
    }
}

static INERT_READS: StrategyInfo = StrategyInfo {
    id: "inert_reads",
    seam: Seam::Approval,
    summary: "ordered_rules, plus auto-allow for single read-only shell commands (ls, cat, grep…; never git) with nothing that could write or run code.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("crush"),
        license: Some("FSL-1.1-MIT"),
        graft: Some("GRAFT-0047"),
        notes: "Behaviour from Crush's README only; FSL license, so no source was consulted.",
    },
};

impl Strategy for InertReads {
    fn info(&self) -> &StrategyInfo {
        &INERT_READS
    }
}

impl ApprovalPolicy for InertReads {
    fn decide(&self, action: &Action) -> Decision {
        let decision = self.rules.decide(action);
        // A risk rail (e.g. a network fetcher, GRAFT-0150) is never auto-allowed here,
        // even if a reader ever learned to reach the network.
        if action.tool == "bash"
            && decision == Decision::Ask
            && is_inert(&action.resource)
            && self.rules.shell_risk(&action.resource).is_none()
        {
            // Arguments the rules would deny reading (e.g. `cat .env`) still ask.
            let words: Vec<&str> = action.resource.split_whitespace().skip(1).collect();
            let denied = words.iter().any(|w| {
                let word = w.trim_matches(['"', '\'']);
                // Option values too: `--file=.env.local`, `-f.env.local` (GRAFT-0128).
                let value = word.split_once('=').map(|(_, v)| v);
                let attached = (word.starts_with('-') && !word.starts_with("--")).then(|| word.get(2..)).flatten();
                [Some(word), value, attached].into_iter().flatten().filter(|p| !p.is_empty()).any(|path| {
                    self.rules.decide(&Action { tool: "read".into(), resource: path.into() }) == Decision::Deny
                })
            });
            if !denied {
                return Decision::Allow;
            }
        }
        decision
    }

    fn explain(&self, action: &Action) -> Option<String> {
        self.rules.explain(action)
    }

    fn needs_fresh_yes(&self, action: &Action) -> Option<String> {
        self.rules.needs_fresh_yes(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::Rule;

    fn bash(c: &str) -> Action {
        Action { tool: "bash".into(), resource: c.into() }
    }

    #[test]
    fn recognises_inert_commands() {
        for c in [
            "ls -la src",
            "grep -rn TODO src",
            "cat README.md",
            "find . -name Cargo.toml",
            "wc -l src/main.rs",
            "rg fn crates",
            // Still inert after review fix 943 (SPEC-0002 AC139).
            "sort -u in.txt",
            "sort -rn in.txt",
            "tree -L 2 src",
        ] {
            assert!(is_inert(c), "{c} should be inert");
        }
        for c in [
            "ls > out.txt",
            "cat a | sh",
            "ls; rm x",
            "git status && git push",
            "git status",
            "git diff HEAD~1",
            "uniq in.txt out.txt",
            "grep -f/etc/passwd x",
            "sort -oout.txt in.txt",
            "echo $(id)",
            "echo `id`",
            "FOO=1 ls",
            "git commit -m x",
            "git -c core.pager=evil log",
            "git diff --output=x",
            "git diff --ext-diff",
            "find . -delete",
            "find . -exec rm {} ;",
            "sort -o out.txt in.txt",
            // SPEC-0002 AC139: clusters, abbreviations and quotes (review fix, iteration 943).
            "sort -uo out.txt in.txt",
            "sort --out=out.txt in.txt",
            "sort --o out.txt in.txt",
            "sort --co=sh in.txt",
            "sort '-o' out.txt in.txt",
            "sort -\"o\" out.txt in.txt",
            "tree -no out.txt",
            "tree -RH . src",
            "grep --outp=x y",
            "rg --pre ./evil x",
            "cargo test",
            "rm -rf x",
            "python3 -c 1",
            "cat ~/.ssh/id_rsa",
            "ls *",
            "cat /etc/passwd",
            "cat ../secret",
            "head C:/Users/x",
            "",
        ] {
            assert!(!is_inert(c), "{c} should not be inert");
        }
    }

    #[test]
    fn inert_commands_are_allowed_but_rules_still_win() {
        // SPEC-0002 AC8
        let p = InertReads::new(OrderedRules::with_extra(vec![Rule::new("bash", "cat secret*", Decision::Deny)]));
        assert_eq!(p.decide(&bash("ls -la src")), Decision::Allow);
        assert_eq!(p.decide(&bash("cargo test")), Decision::Ask);
        assert_eq!(p.decide(&bash("cat secret.txt")), Decision::Deny, "a deny rule beats inert auto-allow");
        assert_ne!(p.decide(&bash("cat .env")), Decision::Allow, "paths the rules deny reading are not auto-allowed");
        // SPEC-0006 AC94: `.env` is a file argument here, so the `*.env` deny applies.
        assert_eq!(p.decide(&bash("cat .env README.md")), Decision::Deny);
        assert_eq!(p.decide(&Action { tool: "edit".into(), resource: "a.rs".into() }), Decision::Ask);
    }

    #[test]
    fn env_readers_are_never_auto_allowed() {
        // GRAFT-0128: commands that print secrets from .env files or the environment.
        let p = InertReads::default();
        for c in [
            "cat .env.local",
            "cat config/.env.production",
            "head -n 5 .env.development",
            "grep -r KEY .env.prod",
            "grep -f.env.local x",
            "diff .env.example .env.local",
            "tail apps/web/.env.local",
            "git show HEAD:.env",
            "git show HEAD:config/.env.local",
            "git diff -- .env",
            "git log -p .env.local",
            "printenv",
            "printenv AWS_SECRET_ACCESS_KEY",
            "env",
            "env -0",
            "set",
            "export -p",
            "declare -x",
            "cat /proc/self/environ",
        ] {
            assert_ne!(p.decide(&bash(c)), Decision::Allow, "{c}");
        }
        // Templates stay readable without asking.
        for c in ["cat .env.example", "head config/.env.sample", "grep KEY .env.template"] {
            assert_eq!(p.decide(&bash(c)), Decision::Allow, "{c}");
        }
    }

    #[test]
    fn wrapped_commands_are_never_inert() {
        // GRAFT-0117: a wrapper in front of a reader (or of anything) is not auto-allowed.
        let p = InertReads::default();
        for c in [
            "env rm -rf x",
            "env cat README.md",
            "timeout 5 sh -c 'rm x'",
            "timeout 5 cat README.md",
            "nice cat README.md",
            "command cat README.md",
            "xargs cat",
            "sh -c 'ls'",
            "bash -c ls",
            "eval ls",
            "cmd /c dir",
            "pwsh -c ls",
            "sudo ls",
            "X=1 ls",
        ] {
            assert!(!is_inert(c), "{c} should not be inert");
            assert_ne!(p.decide(&bash(c)), Decision::Allow, "{c}");
        }
        // A deny behind a wrapper still wins under inert_reads.
        let p = InertReads::new(OrderedRules::with_extra(vec![Rule::new("bash", "cat secret*", Decision::Deny)]));
        assert_eq!(p.decide(&bash("timeout 5 cat secret.txt")), Decision::Deny);
    }
}

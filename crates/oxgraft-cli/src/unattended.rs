//! Unattended shell commands need a sandbox (ADR 0020, option B; SPEC-0006
//! AC435). The risk rails are best-effort questions; when nobody approves
//! each shell command, only an OS sandbox (or an outer one the profile
//! declares) contains them. This release warns; with
//! `unattended_requires_sandbox = true` shell commands are refused instead.

use oxgraft_core::Toolkit;
use oxgraft_seams::{Action, ApprovalPolicy, Confinement, Decision, Strategy, StrategyInfo};
use oxgraft_strategies::approval::Rule;

/// How a run (or one chat mode) approves shell commands.
pub struct Approvals<'a> {
    /// The approval mode (`suggest`, `full-auto`, …).
    pub mode: &'a str,
    /// Every rule the toolkit's policy was built with: the mode's, the
    /// config's and the flags'.
    pub rules: &'a [Rule],
    /// `--yes`: what would ask is approved.
    pub yes: bool,
    /// `--yes-risky`: risk-rail commands are approved too.
    pub yes_risky: bool,
}

/// What the check found: the stderr line (without the `oxgraft:` prefix)
/// and whether shell commands are refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub line: String,
    pub refuse: bool,
    /// What a refused command tells the model.
    pub why: String,
}

/// Why shell commands run with nobody approving each one, if they do.
/// `None` also when the policy denies every shell command.
pub fn cause(toolkit: &Toolkit, approvals: &Approvals) -> Option<String> {
    let harmless = Action { tool: "bash".into(), resource: "true".into() };
    if toolkit.approval.decide(&harmless) == Decision::Deny {
        return None;
    }
    if toolkit.approval.info().id == oxgraft_strategies::approval::AllowAll.info().id {
        return Some(format!("profile `{}` approves every action (`allow_all`)", toolkit.profile.name));
    }
    if approvals.mode == "full-auto" {
        return Some("`full-auto` mode runs shell commands without asking".into());
    }
    if let Some(rule) = approvals.rules.iter().find(|r| r.decision == Decision::Allow && covers_bash(r)) {
        return Some(format!("an allow rule runs `{}:{}` without asking", rule.tool, rule.resource));
    }
    if approvals.yes_risky {
        return Some("`--yes-risky` approves every shell command".into());
    }
    if approvals.yes {
        return Some("`--yes` approves shell commands without asking".into());
    }
    None
}

/// Whether `rule` names the `bash` tool (any command pattern). Custom shell
/// tools are judged as `bash` too.
fn covers_bash(rule: &Rule) -> bool {
    Rule { resource: "*".into(), unless: Vec::new(), ..rule.clone() }.matches("bash", "*")
}

/// Whether the toolkit's sandbox confines shell commands. A confining
/// sandbox that can't work on this machine refuses every command (AC1), so
/// nothing runs unconfined either way.
pub fn confined(toolkit: &Toolkit) -> bool {
    let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![String::new()] };
    matches!(toolkit.sandbox.confinement(&probe), Confinement::Restricted { .. })
}

/// The check for one toolkit: `None` when shell commands are attended,
/// confined by an OS sandbox, or the profile declares an outer sandbox.
pub fn check(toolkit: &Toolkit, approvals: &Approvals, refuse: bool) -> Option<Finding> {
    if confined(toolkit) || toolkit.profile.outer_sandbox {
        return None;
    }
    let cause = cause(toolkit, approvals)?;
    Some(finding(&cause, &toolkit.profile.name, toolkit.sandbox.info().id, refuse, cfg!(windows)))
}

/// The line and the model's reason, for `windows` or elsewhere.
fn finding(cause: &str, profile: &str, sandbox: &str, refuse: bool, windows: bool) -> Finding {
    let fix = if windows {
        "Windows has no OS sandbox: run Oxgraft in WSL with `--profile sandboxed`, or in a container with a profile \
         that sets `outer_sandbox = true`"
    } else {
        "Use `--profile sandboxed`, or a profile that sets `outer_sandbox = true` if a container or VM already \
         confines this run"
    };
    let line = if refuse {
        format!(
            "shell commands are refused in this run (`unattended_requires_sandbox = true`): {cause}, and profile \
             `{profile}` has sandbox `{sandbox}`. {fix}"
        )
    } else {
        format!(
            "unattended shell commands without an OS sandbox: {cause}, and profile `{profile}` has sandbox \
             `{sandbox}`. {fix}; a later release will refuse them (`unattended_requires_sandbox = true` refuses \
             them now)"
        )
    };
    let why = format!(
        "nobody approves shell commands in this run ({cause}) and no OS sandbox confines them, so \
         `unattended_requires_sandbox` refuses them; do not retry: finish without the shell, or tell the user to \
         rerun with the `sandboxed` profile or inside a container"
    );
    Finding { line, refuse, why }
}

/// Print the finding's one stderr line.
pub fn print(finding: &Finding) {
    if finding.refuse {
        eprintln!("oxgraft: {}", crate::render::escape_lines(&finding.line));
    } else {
        crate::render::warn(&finding.line);
    }
}

/// With `refuse`, wrap the toolkit's policy so every shell command is
/// denied with the finding's reason; otherwise leave it as it is.
pub fn apply(toolkit: &mut Toolkit, finding: &Finding) {
    if !finding.refuse {
        return;
    }
    let inner = std::mem::replace(&mut toolkit.approval, Box::new(oxgraft_strategies::approval::AllowAll));
    toolkit.approval = Box::new(RefuseShell { inner, why: finding.why.clone() });
}

/// Denies `bash` (and custom shell tools, judged as `bash`); everything else
/// is the inner policy's. Keeps the inner policy's id, so the strategy in
/// force is still reported as it was chosen.
struct RefuseShell {
    inner: Box<dyn ApprovalPolicy>,
    why: String,
}

impl Strategy for RefuseShell {
    fn info(&self) -> &StrategyInfo {
        self.inner.info()
    }
}

impl ApprovalPolicy for RefuseShell {
    fn decide(&self, action: &Action) -> Decision {
        if action.tool == "bash" { Decision::Deny } else { self.inner.decide(action) }
    }

    fn explain(&self, action: &Action) -> Option<String> {
        if action.tool == "bash" { Some(self.why.clone()) } else { self.inner.explain(action) }
    }

    fn needs_fresh_yes(&self, action: &Action) -> Option<String> {
        self.inner.needs_fresh_yes(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_core::{Available, Profile};
    use oxgraft_strategies::approval::{AllowAll, OrderedRules};

    fn toolkit(approval: &str, sandbox: &str, rules: &[Rule], extra: &str) -> Toolkit {
        let text = format!(
            "name = \"p\"\n{extra}\n[strategies]\nedit_format = \"search_replace\"\ncontext = \
             \"pinned_then_in_order\"\napproval = \"{approval}\"\nsandbox = \"{sandbox}\"\n"
        );
        let available = Available {
            edit_formats: oxgraft_strategies::edit_formats(),
            contexts: oxgraft_strategies::contexts(),
            approvals: vec![Box::new(OrderedRules::with_extra(rules.to_vec())), Box::new(AllowAll)],
            sandboxes: oxgraft_strategies::sandboxes(),
        };
        Toolkit::assemble(Profile::from_toml(&text).unwrap(), available).unwrap()
    }

    fn approvals<'a>(mode: &'a str, rules: &'a [Rule], yes: bool) -> Approvals<'a> {
        Approvals { mode, rules, yes, yes_risky: false }
    }

    fn mode_rules(mode: &str) -> Vec<Rule> {
        match mode {
            "full-auto" => vec![Rule::new("bash", "*", Decision::Allow)],
            "read-only" => vec![Rule::new("bash", "*", Decision::Deny)],
            _ => Vec::new(),
        }
    }

    // SPEC-0006 AC435: each unattended way of running shell commands is
    // named when nothing confines them.
    #[test]
    fn names_each_unattended_cause_without_a_sandbox() {
        let none: &[Rule] = &[];
        let full = mode_rules("full-auto");
        let narrow = vec![Rule::new("bash", "cargo *", Decision::Allow)];
        let cases: Vec<(Toolkit, Approvals, &str)> = vec![
            (toolkit("ordered_rules", "none", &full, ""), approvals("full-auto", &full, false), "`full-auto` mode"),
            (toolkit("ordered_rules", "none", &narrow, ""), approvals("suggest", &narrow, false), "`bash:cargo *`"),
            (toolkit("ordered_rules", "none", none, ""), approvals("suggest", none, true), "`--yes` approves"),
            (
                toolkit("ordered_rules", "none", none, ""),
                Approvals { mode: "suggest", rules: none, yes: true, yes_risky: true },
                "`--yes-risky` approves",
            ),
            (toolkit("allow_all", "none", none, ""), approvals("suggest", none, false), "(`allow_all`)"),
        ];
        for (kit, a, want) in cases {
            let f = check(&kit, &a, false).unwrap_or_else(|| panic!("no finding for {want}"));
            assert!(f.line.contains(want), "{want}: {}", f.line);
            assert!(f.line.starts_with("unattended shell commands without an OS sandbox"), "{}", f.line);
            assert!(f.line.contains("profile `p` has sandbox `none`"), "{}", f.line);
            assert!(!f.refuse);
        }
    }

    // SPEC-0006 AC435: silent with a confining sandbox, a declared outer
    // sandbox, an attended mode, or a policy that denies every command.
    #[test]
    fn silent_when_attended_confined_declared_or_denied() {
        let none: &[Rule] = &[];
        let full = mode_rules("full-auto");
        let sandboxed = toolkit("ordered_rules", "workspace_write", &full, "");
        assert!(check(&sandboxed, &approvals("full-auto", &full, true), true).is_none());
        let outer = toolkit("allow_all", "none", none, "outer_sandbox = true");
        assert!(check(&outer, &approvals("suggest", none, true), true).is_none());
        let plain = toolkit("ordered_rules", "none", none, "");
        for mode in ["suggest", "auto-edit"] {
            assert!(check(&plain, &approvals(mode, none, false), true).is_none(), "{mode}");
        }
        let ro = mode_rules("read-only");
        let read_only = toolkit("ordered_rules", "none", &ro, "");
        assert!(check(&read_only, &approvals("read-only", &ro, true), true).is_none());
        // An ask or deny rule for bash is not an allow.
        let asks = vec![Rule::new("bash", "*", Decision::Ask), Rule::new("bash", "rm *", Decision::Deny)];
        assert!(
            check(&toolkit("ordered_rules", "none", &asks, ""), &approvals("suggest", &asks, false), true).is_none()
        );
    }

    // SPEC-0006 AC435: with the opt-in, shell commands (and only they) are
    // refused, with the cause given to the model; the policy keeps its id.
    #[test]
    fn refusal_denies_shell_commands_only() {
        let full = mode_rules("full-auto");
        let mut kit = toolkit("ordered_rules", "none", &full, "");
        let f = check(&kit, &approvals("full-auto", &full, false), true).unwrap();
        assert!(f.refuse && f.line.starts_with("shell commands are refused in this run"), "{}", f.line);
        apply(&mut kit, &f);
        let bash = Action { tool: "bash".into(), resource: "cargo test".into() };
        assert_eq!(kit.approval.decide(&bash), Decision::Deny);
        let why = kit.approval.explain(&bash).unwrap();
        assert!(why.contains("`full-auto` mode") && why.contains("sandboxed"), "{why}");
        let read = Action { tool: "read".into(), resource: "src/lib.rs".into() };
        assert_eq!(kit.approval.decide(&read), Decision::Allow);
        assert_eq!(kit.approval.info().id, "ordered_rules");
        // Without the opt-in the policy is left alone.
        let mut kit = toolkit("ordered_rules", "none", &full, "");
        let f = check(&kit, &approvals("full-auto", &full, false), false).unwrap();
        apply(&mut kit, &f);
        assert_eq!(kit.approval.decide(&bash), Decision::Allow);
    }

    // SPEC-0006 AC435: on Windows, which has no OS sandbox, the fix names
    // WSL or a container; elsewhere the `sandboxed` profile.
    #[test]
    fn the_fix_names_wsl_or_a_container_on_windows() {
        let win = finding("c", "default", "none", false, true);
        assert!(win.line.contains("WSL") && win.line.contains("container"), "{}", win.line);
        let unix = finding("c", "default", "none", false, false);
        assert!(unix.line.contains("Use `--profile sandboxed`") && !unix.line.contains("WSL"), "{}", unix.line);
        assert!(unix.line.contains("`unattended_requires_sandbox = true` refuses them now"), "{}", unix.line);
        assert!(!unix.line.contains('\n') && !win.line.contains('\n'));
    }
}

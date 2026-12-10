//! A resumed or forked session keeps the restrictions it was started with
//! (GRAFT-0139, after Pi's session arguments): approval mode, plan mode,
//! `--deny-tool` / `--allow-tool` and an explicit profile. New flags combine
//! with them so nothing is widened silently: deny rules are unioned and the
//! stricter mode wins. An explicit flag on the resume command may widen, and
//! each widening is reported.

use oxgraft_core::Restrictions;

use crate::MODES;

/// How strict the approval setting is: 0 = plan (strictest), then MODES in order.
/// `None` when no mode was given.
fn rank(r: &Restrictions) -> Option<usize> {
    if r.plan {
        return Some(0);
    }
    // An unknown mode ranks as strictest; setup rejects it later (fail closed).
    r.mode.as_deref().map(|m| MODES.iter().position(|x| *x == m).map_or(0, |i| i + 1))
}

fn mode_label(r: &Restrictions) -> String {
    if r.plan { "plan".into() } else { r.mode.clone().unwrap_or_else(|| "default".into()) }
}

/// A tool rule with the tool name normalised as `flag_rules` does.
fn norm(spec: &str) -> String {
    let (tool, pattern) = spec.split_once(':').unwrap_or((spec, "*"));
    format!("{}:{}", tool.trim().to_ascii_lowercase(), pattern.trim())
}

/// Combine the restrictions a session was saved with and the flags given now.
/// Returns the restrictions to apply and what the new flags widened.
pub fn merge(stored: &Restrictions, new: &Restrictions) -> (Restrictions, Vec<String>) {
    let mut widened = Vec::new();
    let mut out = Restrictions::default();
    match (rank(stored), rank(new)) {
        (_, None) => (out.mode, out.plan) = (stored.mode.clone(), stored.plan),
        (s, Some(n)) => {
            if s.is_some_and(|s| n > s) {
                widened.push(format!("approval mode {} -> {}", mode_label(stored), mode_label(new)));
            }
            (out.mode, out.plan) = (new.mode.clone(), new.plan);
        }
    }
    // A stored deny is lifted only by an `--allow-tool` naming the same rule.
    let new_allows: Vec<String> = new.allow_tools.iter().map(|a| norm(a)).collect();
    for d in &stored.deny_tools {
        if new_allows.contains(&norm(d)) {
            widened.push(format!("--deny-tool {d} lifted by --allow-tool"));
        } else {
            out.deny_tools.push(d.clone());
        }
    }
    for d in &new.deny_tools {
        if !out.deny_tools.iter().any(|x| norm(x) == norm(d)) {
            out.deny_tools.push(d.clone());
        }
    }
    out.allow_tools = stored.allow_tools.clone();
    for a in &new.allow_tools {
        if !out.allow_tools.iter().any(|x| norm(x) == norm(a)) {
            if !stored.deny_tools.iter().any(|d| norm(d) == norm(a)) {
                widened.push(format!("--allow-tool {a}"));
            }
            out.allow_tools.push(a.clone());
        }
    }
    out.profile = match (&stored.profile, &new.profile) {
        (Some(s), Some(n)) if s != n => {
            widened.push(format!("profile {s} -> {n}"));
            Some(n.clone())
        }
        (s, n) => n.clone().or_else(|| s.clone()),
    };
    (out, widened)
}

/// The part of a session's saved restrictions an untrusted workspace keeps
/// (review fix, SPEC-0004 AC49). A session file in a cloned repository is
/// the repository's, not the user's, so only what can't widen a fresh run
/// is kept: deny rules, plan mode, an approval mode no wider than
/// `current_mode` (what this invocation would use without the session) and
/// a profile equal to `current_profile`. Allow rules are always dropped. The
/// second value names what was dropped.
pub fn untrusted(
    stored: &Restrictions,
    current_mode: &str,
    current_profile: &str,
) -> (Restrictions, Vec<&'static str>) {
    let mut dropped = Vec::new();
    let mut kept = Restrictions { plan: stored.plan, deny_tools: stored.deny_tools.clone(), ..Restrictions::default() };
    if !stored.plan && stored.mode.is_some() {
        let current = Restrictions { mode: Some(current_mode.to_string()), ..Restrictions::default() };
        if rank(stored) <= rank(&current) {
            kept.mode = stored.mode.clone();
        } else {
            dropped.push("approval mode");
        }
    }
    match &stored.profile {
        Some(p) if p == current_profile => kept.profile = Some(p.clone()),
        Some(_) => dropped.push("profile"),
        None => {}
    }
    if !stored.allow_tools.is_empty() {
        dropped.push("--allow-tool rules");
    }
    (kept, dropped)
}

/// For chat `/resume`, which takes no flags: the stricter of the chat's current
/// restrictions and the session's. Deny rules are unioned; the chat's allow
/// rules and profile stay (they were given explicitly when the chat started).
pub fn stricter(current: &Restrictions, session: &Restrictions) -> Restrictions {
    let mut out = current.clone();
    if rank(session).is_some_and(|s| rank(current).is_none_or(|c| s < c)) {
        (out.mode, out.plan) = (session.mode.clone(), session.plan);
    }
    for d in &session.deny_tools {
        if !out.deny_tools.iter().any(|x| norm(x) == norm(d)) {
            out.deny_tools.push(d.clone());
        }
    }
    out
}

/// The flags that reproduce these restrictions, for the resume hint.
pub fn flags(r: &Restrictions) -> String {
    let mut out = String::new();
    let mut push = |flag: &str, value: Option<&str>| {
        out.push(' ');
        out.push_str(flag);
        if let Some(v) = value {
            out.push(' ');
            out.push_str(&quote(v));
        }
    };
    if let Some(p) = &r.profile {
        push("--profile", Some(p));
    }
    if r.plan {
        push("--plan", None);
    } else if let Some(m) = &r.mode {
        push("--mode", Some(m));
    }
    for a in &r.allow_tools {
        push("--allow-tool", Some(a));
    }
    for d in &r.deny_tools {
        push("--deny-tool", Some(d));
    }
    out
}

/// Quote a value for a POSIX shell when it needs it.
fn quote(v: &str) -> String {
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@".contains(c)) {
        v.to_string()
    } else {
        format!("'{}'", v.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(mode: Option<&str>, plan: bool, allow: &[&str], deny: &[&str], profile: Option<&str>) -> Restrictions {
        Restrictions {
            mode: mode.map(Into::into),
            plan,
            allow_tools: allow.iter().map(|s| s.to_string()).collect(),
            deny_tools: deny.iter().map(|s| s.to_string()).collect(),
            profile: profile.map(Into::into),
        }
    }

    // GRAFT-0139: no flags on resume keeps everything the session started with.
    #[test]
    fn resume_without_flags_keeps_the_restrictions() {
        let stored = r(Some("read-only"), false, &["bash:cargo *"], &["bash"], Some("sandboxed"));
        let (got, widened) = merge(&stored, &Restrictions::default());
        assert_eq!(got, stored);
        assert!(widened.is_empty());
        let (got, _) = merge(&r(None, true, &[], &[], None), &Restrictions::default());
        assert!(got.plan);
    }

    // GRAFT-0139: deny lists are unioned; a stricter mode wins silently.
    #[test]
    fn deny_lists_are_unioned_and_stricter_modes_apply() {
        let (got, widened) = merge(
            &r(Some("auto-edit"), false, &[], &["bash"], None),
            &r(Some("read-only"), false, &[], &["Write"], None),
        );
        assert_eq!(got.mode.as_deref(), Some("read-only"));
        assert_eq!(got.deny_tools, vec!["bash", "Write"]);
        assert!(widened.is_empty(), "{widened:?}");
        let (got, _) = merge(&r(None, false, &[], &["bash"], None), &r(None, false, &[], &["BASH"], None));
        assert_eq!(got.deny_tools, vec!["bash"]);
    }

    // GRAFT-0139: widening needs an explicit flag, and every widening is named.
    #[test]
    fn explicit_flags_widen_and_are_reported() {
        let stored = r(None, true, &[], &["bash", "web_fetch"], Some("sandboxed"));
        let new = r(Some("suggest"), false, &["bash", "bash:ls *"], &[], Some("default"));
        let (got, widened) = merge(&stored, &new);
        assert_eq!((got.mode.as_deref(), got.plan), (Some("suggest"), false));
        assert_eq!(got.deny_tools, vec!["web_fetch"]);
        assert_eq!(got.profile.as_deref(), Some("default"));
        assert_eq!(
            widened,
            vec![
                "approval mode plan -> suggest",
                "--deny-tool bash lifted by --allow-tool",
                "--allow-tool bash:ls *",
                "profile sandboxed -> default"
            ]
        );
        // An unknown stored mode never ranks as wider than anything.
        let (_, widened) =
            merge(&r(Some("bogus"), false, &[], &[], None), &r(Some("full-auto"), false, &[], &[], None));
        assert_eq!(widened.len(), 1);
    }

    // SPEC-0004 AC49: in an untrusted workspace a saved session keeps only
    // what can't widen a fresh run there.
    #[test]
    fn untrusted_sessions_keep_only_what_narrows() {
        let planted = r(Some("full-auto"), false, &["bash"], &["web_fetch"], Some("ci"));
        let (kept, dropped) = untrusted(&planted, "suggest", "default");
        assert_eq!(kept, r(None, false, &[], &["web_fetch"], None));
        assert_eq!(dropped, vec!["approval mode", "profile", "--allow-tool rules"]);
        // Narrower or equal settings stay, silently.
        let own = r(Some("read-only"), false, &[], &["bash"], Some("default"));
        assert_eq!(untrusted(&own, "suggest", "default"), (own.clone(), vec![]));
        assert_eq!(untrusted(&r(Some("auto-edit"), false, &[], &[], None), "auto-edit", "default").1.len(), 0);
        let (kept, dropped) = untrusted(&r(Some("x"), true, &[], &[], None), "full-auto", "default");
        assert!(kept.plan && kept.mode.is_none() && dropped.is_empty());
    }

    // GRAFT-0139: chat `/resume` (no flags) takes the stricter of both.
    #[test]
    fn chat_resume_takes_the_stricter() {
        let current = r(Some("full-auto"), false, &["bash"], &["web_fetch"], None);
        let got = stricter(&current, &r(Some("read-only"), false, &[], &["write"], None));
        assert_eq!(got.mode.as_deref(), Some("read-only"));
        assert_eq!(got.deny_tools, vec!["web_fetch", "write"]);
        let got = stricter(&r(Some("read-only"), false, &[], &[], None), &r(Some("full-auto"), false, &[], &[], None));
        assert_eq!(got.mode.as_deref(), Some("read-only"));
        assert!(stricter(&Restrictions::default(), &r(None, true, &[], &[], None)).plan);
    }

    // GRAFT-0139: the resume hint repeats the restriction flags.
    #[test]
    fn flags_reproduce_the_restrictions() {
        let got = flags(&r(Some("read-only"), false, &["bash:cargo *"], &["bash"], Some("ci")));
        assert_eq!(got, " --profile ci --mode read-only --allow-tool 'bash:cargo *' --deny-tool bash");
        assert_eq!(flags(&r(Some("x"), true, &[], &[], None)), " --plan");
        assert_eq!(flags(&Restrictions::default()), "");
        assert_eq!(quote("it's"), "'it'\\''s'");
    }
}

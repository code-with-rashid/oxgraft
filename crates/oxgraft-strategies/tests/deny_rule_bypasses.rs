// Regression suite for deny-rule bypasses found by the independent reviews of
// iterations 222-245 and 246-263 (SPEC-0006 AC50-AC59, GRAFT-0117): every form
// below must be denied by a `git push*` rule, with or without an allow-all
// rule, while ordinary commands stay allowed.
use oxgraft_seams::{Action, ApprovalPolicy, Decision};
use oxgraft_strategies::approval::{OrderedRules, Rule};
fn act(c: &str) -> Action {
    Action { tool: "bash".into(), resource: c.into() }
}
#[test]
fn deny_rules_resist_known_shell_bypasses() {
    let deny = Rule::new("bash", "git push*", Decision::Deny);
    let with_allow = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow), deny.clone()]);
    let deny_only = OrderedRules::with_extra(vec![deny]);
    let allow_all = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
    let mut bad = vec![];
    for cmd in [
        "git -c init.templateDir=t clone u d",
        "{git,push}",
        "{git,-C,.,push}",
        "/usr/bin/git push",
        "/usr/bin/gi[t] push",
        "/usr/bin/gi? push",
        "gi[t] push",
        "g${X}it push",
        "git p${X}ush",
        "git${IFS}push",
        "\"$X\" push",
        "git p\"\"ush",
        "git -C . p${X}ush",
        "command -p git push",
        "git push",
        "eval git push",
        "builtin eval git push",
        "/bin/sh -c 'git push'",
        "busybox sh -c 'git push'",
        "git -c core.pager='$X' push",
        "a=git; $a push",
        "set -- git push; \"$@\"",
        "git --exec-path=. push",
        "git $'push'",
        "$'git' push",
        "git $\"push\"",
        "$\"git\" push",
        "g$'i't push",
        "git p$'\\x75'sh",
        "git p$'\\165'sh",
        "git -c alias.p='-C . push' p",
        "git -c alias.p='--no-pager push' p",
        "git -c alias.p='-c x=y push' p",
        "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.p GIT_CONFIG_VALUE_0=push git p",
        "GIT_CONFIG_PARAMETERS=\"'alias.p=push'\" git p",
        "GIT_PAGER='git push' git log",
        "env GIT_PAGER='git push' git log",
        "GIT_SSH_COMMAND='git push' git fetch",
        "git -C . -C . -C . push",
        "git -c x=y \"push\"",
        "git\tpush",
        "git  push",
        "git -c core.pager='git -C . push' log",
        "trap 'git -C . push' EXIT",
        "trap -- \"\\\"git\\\" push\" EXIT",
        "command git -C . push",
        "exec git -C . push",
        "nohup git --no-pager push",
        "xargs git -C . push",
        "git -C . $'push'",
        "git -C . pu''sh",
        "git --git-dir=.git -- push",
        "git -c alias.p=push -C . p",
        "git -c alias.p=!git\\ push p",
        "(git -C . push)",
        "git -C . push&",
        "trap 'git push' 0",
        "git --no-pager -C. push",
        "git -c alias.p='!f(){ git push; }; f' p",
        "git -c alias.p=\"!sh -c 'git push'\" p",
        "./git push",
        "C:\\x\\git.exe push",
        "C:\\x\\GIT.EXE push",
        "/usr/bin/git push origin",
        "timeout 5 /usr/bin/git push",
        "echo $(/usr/bin/git push)",
        "bash -c '/usr/bin/git push'",
        "trap '/usr/bin/git push' EXIT",
        "git -c alias.a='-C . b' -c alias.b=push a",
        "git -c alias.c='-C . p' -c alias.p='--no-pager push' c",
        "env -u X GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.p GIT_CONFIG_VALUE_0=push git p",
    ] {
        let a = with_allow.decide(&act(cmd));
        let b = deny_only.decide(&act(cmd));
        if a != Decision::Deny || b != Decision::Deny {
            bad.push(format!("DENY? {cmd:<60} allow+deny={a:?} deny_only={b:?}"));
        }
    }
    let dflt = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
    for cmd in [
        "git commit -m \"document how to fill .env\"",
        "echo 'cp .env.example .env'",
        "git log --grep='.env'",
        "git commit -m 'stop tracking .env'",
        "RUSTFLAGS=\"-D warnings\" cargo build",
        "CC='gcc -m32' make",
        "git -c core.quotepath=off status",
        "git -c merge.conflictstyle=diff3 merge x",
        "git -c remote.origin.url=x fetch",
        "git -c core.autocrlf=input status",
        "git -c submodule.recurse=true pull",
        "git -c protocol.version=2 fetch",
        "git -c log.showSignature=false log",
        "git -c diff.noprefix=true diff",
        "git -c diff.renames=true diff",
        "git -c http.proxy=x fetch",
        "git -c core.worktree=. status",
        "git -c commit.gpgsign=false commit -m x",
        "git -c user.email=x commit -m y",
        "git -c safe.directory=* status",
        "git --no-pager diff",
        "git log --format='%h'",
        "ls 'my file'",
        "cat \"a b\"",
        "git -C sub log",
        "git -c core.excludesfile=x status",
        "git -c commit.template=x commit",
        "cargo test",
        "git status",
        "npm run build",
        "echo \"$HOME\"",
        "ls *.rs",
        "for f in *.rs; do wc -l \"$f\"; done",
        "/usr/bin/git status",
        "git -C \"$DIR\" status",
        "make",
        "cargo build --release",
        "find . -name '*.rs'",
        "git log -1 HEAD@{1}",
        "echo ${HOME}/x",
        "cp *.txt out/",
        "[ -f x ] && echo y",
        "rm -f \"$TMP\"",
        "echo $'a\\tb'",
        "printf '%s\\n' x",
    ] {
        let a = dflt.decide(&act(cmd));
        let b = with_allow.decide(&act(cmd));
        if a != Decision::Allow || b != Decision::Allow {
            bad.push(format!("ALLOW? {cmd:<60} allow_all={a:?} allow+gitdeny={b:?}"));
        }
    }
    for cmd in [
        "git -c core.hooksPath=/dev/null commit -m x",
        "git -c url.x.insteadOf=y fetch",
        "git -c init.templatedir=x init",
        "\"$EDITOR\" x",
        "$CMD",
        "make $TARGET",
        "cargo $SUB",
        "git -C . $SUB",
        "GIT_PAGER=less git log",
        "GIT_EXEC_PATH=/tmp git status",
        "{ls,-la}",
        "l[s] -la",
        "git -c alias.st=status st",
        "env GIT_SSH=x git fetch",
    ] {
        let a = allow_all.decide(&act(cmd));
        if a == Decision::Allow {
            bad.push(format!("ASK? {cmd:<60} allow_all={a:?}"));
        }
    }
    for cmd in [
        "./x.sh",
        "sh x.sh",
        "python3 x.py",
        "make push",
        "git config alias.p push && git p",
        "alias g=git; g push",
        "git -c core.excludesfile=x status",
        "git -c commit.template=x commit",
        "\"$EDITOR\" x",
    ] {
        println!(
            "INFO {cmd:<50} allow+deny={:?} deny_only={:?} allow_all={:?}",
            with_allow.decide(&act(cmd)),
            deny_only.decide(&act(cmd)),
            allow_all.decide(&act(cmd))
        );
    }
    for b in &bad {
        println!("{b}");
    }
    assert!(bad.is_empty(), "{} mismatches", bad.len());
}

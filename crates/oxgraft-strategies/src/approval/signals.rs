//! Process-signalling commands that reach beyond the command's own processes
//! (GRAFT-0195, clean-room from Claude Code's v2.1.340 changelog: `pkill` and
//! `kill` run by the agent "sometimes crashing the desktop app or ending their
//! own session"). An agent tidying up stray servers (`pkill -f node`,
//! `killall cargo`, `kill -9 -1`, `kill $(pgrep -f server)`) matches the
//! harness, its language servers or the user's own programs.
//!
//! Judged per simple command by the walk in [`super::targets`], so wrappers
//! (`sudo pkill`, `timeout 5 killall x`), `sh -c` payloads, unknown runners
//! (`uv run pkill x`) and variables set on the line are seen through. A rail:
//!
//! - `pkill`, `killall`, `killall5`, `skill`, `fuser -k`: by name, pattern or
//!   resource, whatever matches;
//! - `taskkill` by image name or filter (`/im`, `/fi`), `Stop-Process`/`spps`
//!   by `-Name`, `-InputObject` or piped processes (no `-Id`), and
//!   PowerShell's `kill -Name`;
//! - `kill` of `0`, `1`, a negative pid (a process group, `-1` every process),
//!   the shell or its parent (`$$`, `$PPID`, `$BASHPID`), or of pids found by
//!   name (`kill $(pgrep -f x)`, `pgrep x | xargs kill`).
//!
//! `kill %1`, `kill $!`, `kill 1234`, `kill $pid` and `kill -l` are not rails:
//! they name one process the command most likely started itself.

/// The reason a rail gives.
pub(super) const SIGNALS: &str = "it signals processes beyond its own (by name, a whole process group, every process, \
     or the shell and its parent), which can stop Oxgraft or your programs";

/// Programs that signal whatever matches a name or pattern: always a rail.
const BY_NAME: &[&str] = &["pkill", "killall", "killall5", "skill"];

/// Programs whose output is pids found by name or resource: `kill` of a
/// substitution or of `xargs` input on a line whose output of one goes somewhere
/// (a substitution, a pipe, a file) is a rail (review fix 409).
const FINDERS: &[&str] = &["pgrep", "pidof", "lsof", "ps", "fuser", "get-process", "gps"];

/// Programs this module judges, for the recall of unknown runners.
pub(super) const SIGNALLERS: &[&str] =
    &["kill", "pkill", "killall", "killall5", "skill", "fuser", "taskkill", "stop-process", "spps"];

/// Whether a word of `text` names a program that signals by name; a part that
/// can't be inspected and mentions one is a rail. `skill`, a common word
/// (`bash scripts/skill`), counts only where a command starts (review fix
/// 404).
pub(super) fn mentions_signaller(text: &str) -> bool {
    let mut command_word = true;
    let mut word = String::new();
    let mut hit = false;
    let mut finish = |word: &mut String, command_word: bool| {
        let w = super::wrappers::program(word.trim_matches(['"', '\''])).to_ascii_lowercase();
        let by_name = BY_NAME.contains(&w.as_str()) && (w != "skill" || command_word);
        hit |= by_name || matches!(w.as_str(), "taskkill" | "stop-process" | "spps");
        word.clear();
    };
    for c in text.chars() {
        let separator = matches!(c, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '`' | '$' | '\n');
        if c.is_whitespace() || separator {
            if !word.is_empty() {
                finish(&mut word, command_word);
                command_word = false;
            }
            command_word |= separator;
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        finish(&mut word, command_word);
    }
    hit
}

/// Whether a word of `text` names any program this module judges (`kill`
/// included): an argument holding a command line that does is walked as a
/// script (review fix 405).
pub(super) fn mentions_any_signaller(text: &str) -> bool {
    words(text).any(|w| SIGNALLERS.contains(&w.as_str()))
}

/// Whether a word of `text` names a program that sends signals (`kill`,
/// `pkill`, `taskkill` …; `skill` only where a command starts), not one that
/// only finds pids: on a line that keeps a finder's output, any such word is
/// a rail, however the pids reach it (review fix 466).
pub(super) fn mentions_sender(text: &str) -> bool {
    words(text).any(|w| w == "kill") || mentions_signaller(text)
}

/// Whether `command` runs a program that finds pids by name (see [`FINDERS`]).
pub(super) fn finds_pids(command: &str) -> bool {
    words(command).any(|w| FINDERS.contains(&w.as_str()))
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '`' | '$'))
        .map(|w| super::wrappers::program(w.trim_matches(['"', '\''])).to_ascii_lowercase())
}

/// Why the simple command `args` (command word first; value and pattern per
/// word) signals processes beyond its own, or `None`. `fed` is whether its
/// arguments also come from stdin (`xargs kill`), `finds` whether the line keeps
/// the output of a [`FINDERS`] program (review fix 409).
pub(super) fn signal_risk(args: &[(String, String)], fed: bool, finds: bool, pid_reads: bool) -> Option<&'static str> {
    let (name, rest) = args.split_first()?;
    let lower = |w: &(String, String)| w.0.to_ascii_lowercase();
    let program = super::wrappers::program(&name.0).to_ascii_lowercase();
    let hit = match program.as_str() {
        n if BY_NAME.contains(&n) => true,
        "fuser" => rest.iter().any(|w| {
            let v = lower(w);
            v == "--kill" || (v.starts_with('-') && !v.starts_with("--") && v.contains('k'))
        }),
        // `/im`, `-im`, `/fi` (filters): by image name or anything matching.
        "taskkill" => rest.iter().any(|w| {
            let v = lower(w);
            matches!(v.trim_start_matches(['/', '-']), "im" | "fi") && v.len() > 2
        }),
        "stop-process" | "spps" => stop_process(rest),
        "kill" => kill(rest, fed, finds, pid_reads),
        _ => false,
    };
    hit.then_some(SIGNALS)
}

/// Whether a PowerShell parameter `word` (`-Na`, `-name`) is a prefix of
/// `-full` at least `min` characters long (the dash included).
fn parameter(word: &str, full: &str, min: usize) -> bool {
    let w = word.to_ascii_lowercase();
    let w = w.split(':').next().unwrap_or_default();
    w.len() >= min && full.starts_with(w)
}

/// `Stop-Process`: by `-Name`, `-InputObject`, or with no `-Id` and no pid
/// (processes piped in, as `Get-Process node | Stop-Process`).
fn stop_process(rest: &[(String, String)]) -> bool {
    let by_name = rest.iter().any(|(v, _)| parameter(v, "-name", 2) || parameter(v, "-inputobject", 3));
    let by_id = rest.iter().any(|(v, _)| parameter(v, "-id", 3) || !v.starts_with('-'));
    by_name || !by_id
}

/// `kill [-s SIG | -n NUM | -SIG] [--] TARGET…` (and PowerShell's `kill -Name`).
/// `pid_reads` is whether every command substitution of the line only reads
/// a file or the shell's jobs (`$(cat server.pid)`, `$(< x.pid)`, `$(jobs
/// -p)`): review fix C1, iteration 537.
fn kill(rest: &[(String, String)], fed: bool, finds: bool, pid_reads: bool) -> bool {
    if rest.iter().any(|(v, _)| matches!(v.as_str(), "-l" | "-L" | "--list" | "--table" | "--help" | "--version")) {
        return false;
    }
    if rest.iter().any(|(v, _)| parameter(v, "-name", 3) || parameter(v, "-processname", 3)) {
        return true;
    }
    let mut targets: Vec<&str> = Vec::new();
    let (mut options, mut signal) = (true, false);
    let mut i = 0;
    while let Some((v, _)) = rest.get(i) {
        i += 1;
        let v = v.as_str();
        if !options || !v.starts_with('-') || v == "-" {
            targets.push(v);
        } else if v == "--" {
            options = false;
        } else if matches!(v, "-s" | "-n" | "--signal" | "-q" | "--queue") {
            signal = true;
            i += 1;
        } else if v.starts_with("--") {
            // `--signal=KILL`, `--timeout …`: long options of util-linux kill.
            signal = signal || v.starts_with("--signal");
            if v == "--timeout" {
                i += 2;
            }
        } else if !signal {
            // The first `-N`/`-SIG` is the signal; later ones are process groups.
            signal = true;
            // `kill -1` alone: no target left, so read it as one (fail-safe).
            if rest.len() == 1 {
                targets.push(v);
            }
        } else {
            targets.push(v);
        }
    }
    let beyond = |t: &str| {
        // `-4321` is a process group, `-$PPID` the parent's (review fix 406);
        // `00`, `01` are `0` and `1`.
        let bare = t.strip_prefix('-').unwrap_or(t);
        let numeric = !bare.is_empty() && bare.chars().all(|c| c.is_ascii_digit());
        let group = t.starts_with('-') || matches!(bare.trim_start_matches('0'), "" | "1");
        let shell = matches!(bare, "$$" | "${$}" | "$PPID" | "${PPID}" | "$BASHPID" | "${BASHPID}");
        // A lone `$` is what a substitution in a quoted script left (review
        // fix 418: `sh -c 'kill $(pgrep x)'`).
        // In quotes it left `$;pgrep x;` (review fix 444).
        let found = (t.contains("${OXGRAFT_SUBST") || t.ends_with('$') || t.contains("$;")) && finds;
        // A target only known when it runs that may be `-1`, `0` or a group
        // (review fix C1, iteration 537): the output of a substitution or
        // arithmetic other than a pid file or the shell's jobs (`kill -9
        // $(echo -1)`, `$((-1))`), a `-` before an expansion (`-$x`,
        // `-${N:-1}`), a default that is such a target (`${N:-1}`), and
        // words `xargs` reads from its input (`… | xargs kill`).
        let computed = (t.contains("${OXGRAFT_SUBST") || t.ends_with('$') || t.contains("$;")) && !pid_reads;
        let negated = t.starts_with('-') && t.contains(['$', '`']);
        let fed_word = t.contains(super::wrappers::ANY);
        (group && numeric) || shell || found || computed || negated || fed_word || default_beyond(t)
    };

    targets.iter().any(|t| beyond(t)) || (fed && finds)
}

/// Whether the target `t` holds an expansion with a default
/// (`${N:-1}`, `${N:=0}`, `${N-1}`) whose default is `0`, `1`, a negative
/// number or itself an expansion: review fix C1, iteration 537.
fn default_beyond(t: &str) -> bool {
    t.match_indices("${").any(|(at, _)| {
        let body = &t[at + 2..];
        let body = &body[..body.find('}').unwrap_or(body.len())];
        let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(body.len());
        let op = &body[end..];
        let Some(default) =
            op.strip_prefix(":-").or_else(|| op.strip_prefix(":=")).or_else(|| op.strip_prefix(['-', '=']))
        else {
            return false;
        };
        let bare = default.strip_prefix('-').unwrap_or(default);
        default.contains('$') || default.starts_with('-') || matches!(bare.trim_start_matches('0'), "" | "1")
    })
}

#[cfg(test)]
mod tests {
    use super::super::shell_risk;

    fn signals(cmd: &str) -> bool {
        shell_risk(cmd).is_some_and(|why| why.contains("signals processes"))
    }

    // GRAFT-0195, SPEC-0006 AC186: `kill` of every process, a process group,
    // init, the shell or its parent asks.
    #[test]
    fn kill_beyond_the_commands_own_processes_asks() {
        for cmd in [
            "kill -1",
            "kill -9 -1",
            "kill -- -1",
            "kill -s KILL -1",
            "kill -KILL -1",
            "kill -TERM -4321",
            "kill -- -4321",
            "kill 0",
            "kill -9 0",
            "kill 1",
            "kill $PPID",
            "kill -9 $PPID",
            "kill ${PPID}",
            "kill $$",
            "kill -HUP $BASHPID",
            "/bin/kill -9 -1",
            "p=-1; kill -9 $p",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // GRAFT-0195, SPEC-0006 AC187: by name, pattern or resource asks.
    #[test]
    fn signalling_by_name_asks() {
        for cmd in [
            "pkill node",
            "pkill -f oxgraft",
            "pkill -9 -f 'cargo run'",
            "killall cargo",
            "killall -9 rust-analyzer",
            "killall5 -9",
            "skill -KILL node",
            "fuser -k 3000/tcp",
            "fuser -vk 8080/tcp",
            "/usr/bin/pkill python",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // GRAFT-0195, SPEC-0006 AC188: Windows and PowerShell forms.
    #[test]
    fn windows_signalling_by_name_asks() {
        for cmd in [
            "taskkill /im node.exe",
            "taskkill /f /im node.exe",
            "taskkill /F /IM oxgraft.exe /T",
            "taskkill -im node.exe",
            "taskkill /fi \"IMAGENAME eq node*\"",
            "taskkill.exe /IM python.exe",
            "Stop-Process -Name node",
            "Stop-Process -Name node -Force",
            "stop-process -n node",
            "spps -Name python",
            "Get-Process node | Stop-Process",
            "Get-Process node | Stop-Process -Force",
            "kill -Name node",
            "pwsh -Command \"Stop-Process -Name node\"",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // GRAFT-0195, SPEC-0006 AC189: pids found by name are as broad as `pkill`.
    #[test]
    fn kill_of_pids_found_by_name_asks() {
        for cmd in [
            "kill $(pgrep -f server)",
            "kill -9 `pidof node`",
            "kill -9 $(lsof -t -i:3000)",
            "pgrep -f server | xargs kill",
            "pgrep node | xargs kill -9",
            "ps aux | grep node | awk '{print $2}' | xargs kill -9",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // GRAFT-0195, SPEC-0006 AC190: behind wrappers, in `sh -c`, behind unknown
    // runners and in pipelines.
    #[test]
    fn signalling_behind_wrappers_asks() {
        for cmd in [
            "sudo pkill nginx",
            "sh -c 'pkill x'",
            "bash -c \"killall node\"",
            "uv run pkill python",
            "timeout 5 killall cargo",
            "nohup pkill -f server &",
            "cargo build && pkill -f target/debug/app",
            "if true; then kill -9 -1; fi",
            "(cd x && pkill node)",
            "env FOO=1 kill $PPID",
            "x='pkill node'; $x",
            "npx kill-port 3000; pkill node",
            "cmd /c taskkill /f /im node.exe",
            "xargs -a pids.txt kill -9 -1",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // GRAFT-0195, SPEC-0006 AC191: one process the command started itself, a
    // literal pid, listing signals and mentions in arguments stay allowed.
    #[test]
    fn signalling_the_commands_own_processes_is_allowed() {
        for cmd in [
            "sleep 5 & kill $!",
            "sleep 5 & pid=$!; kill $pid",
            "kill %1",
            "kill -9 %1",
            "kill 4321",
            "kill -TERM 4321",
            "kill -s TERM 4321",
            "kill -- 4321",
            "kill -l",
            "kill -L",
            "kill \"$pid\"",
            "pgrep -f server",
            "pidof node",
            "grep -rn pkill src",
            "git commit -m 'stop using killall'",
            "echo kill -9 -1",
            "rg 'taskkill /im' docs",
            "taskkill /pid 4321",
            "taskkill /pid 4321 /t /f",
            "Stop-Process -Id 4321",
            "Stop-Process 4321",
            "fuser 3000/tcp",
            "cargo test -- kill",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 404, SPEC-0006 AC197: behind an unknown runner a signaller
    // counts only where the runner runs a program (after its own options, or
    // a run verb and one container, image or script word); `skill` only as a
    // command; `command -v` looks up; editors, test runners and package
    // managers take names as arguments.
    #[test]
    fn signaller_names_as_arguments_are_not_rails() {
        for cmd in [
            "cargo test skill",
            "pytest -k skill",
            "pytest -k pkill",
            "cd skill",
            "mkdir skill",
            "vim skill",
            "vim pkill.md",
            "cp -r a skill",
            "just skill",
            "cargo run -- skill list",
            "oxgraft skill list",
            "bash scripts/skill",
            "npm test -- pkill",
            "cargo test --test e2e killall",
            "command -v pkill",
            "command -V killall",
            "brew install pkill",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
        for cmd in [
            "skill -KILL node",
            "uv run pkill python",
            "fakeroot pkill node",
            "npm exec -- killall node",
            "docker exec -it app pkill node",
            "docker compose exec web pkill node",
            "kubectl exec pod -- killall node",
            "uv run --with x pkill node",
            "command pkill node",
            "bash -c 'skill -KILL node'",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // Review fix 405, SPEC-0006 AC198: an argument of an unknown runner that
    // holds a command line naming a signaller is walked as a script.
    #[test]
    fn signallers_in_runner_scripts_ask() {
        for cmd in [
            "nix-shell --run 'pkill node'",
            "tmux new -d 'killall node'",
            "nix-shell --run='kill -9 -1'",
            "screen -dm sh -c 'kill $PPID'",
            "watch -n 5 'taskkill /im node.exe'",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in ["nix-shell --run 'cargo test'", "tmux new -d 'kill %1'", "tmux new -d 'npm run dev'"] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 406, SPEC-0006 AC199: the process group of the shell or its
    // parent, and `0`/`1` written with leading zeros.
    #[test]
    fn kill_of_the_parents_process_group_asks() {
        for cmd in ["kill -TERM -- -$PPID", "kill -9 -$PPID", "kill -- -$$", "kill -${PPID}", "kill 00", "kill -9 01"] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in ["kill 0100", "kill -9 10", "kill -- 4321"] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 409, SPEC-0006 AC203: pids count as found by name only when
    // the finder's output goes somewhere (a substitution, a pipe, a file),
    // not when it only prints them.
    #[test]
    fn finders_that_only_print_feed_no_kill() {
        for cmd in [
            "lsof -i :3000; kill $(cat server.pid)",
            "pgrep -f server; kill $(cat server.pid)",
            "ps aux; cat pids | xargs kill",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
        for cmd in [
            "p=$(pgrep -f server); kill $p",
            "pgrep -f server > pids; kill $(cat pids)",
            "pgrep node | tee pids | xargs kill",
            "kill $(pgrep -f server)",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
    }

    // Review fix 418, SPEC-0006 AC204: a script run by a shell, `eval` or a
    // wrapper is a line of its own; a finder piped or captured there feeds
    // its `kill`.
    #[test]
    fn finders_that_feed_kill_in_nested_scripts_ask() {
        for cmd in [
            "sh -c 'pgrep node | xargs kill -9'",
            "bash -c \"pgrep x | xargs kill\"",
            "eval 'pgrep node | xargs kill'",
            "timeout 5 sh -c 'pgrep -f server | xargs kill'",
            "bash -c \"ps aux | grep node | awk '{print \\$2}' | xargs kill -9\"",
            "sh -c 'kill $(pgrep node)'",
            "xargs -0 sh -c 'kill $(lsof -t -i:3000)'",
            "watch -n 5 'pgrep node | xargs kill'",
            "setsid sh -c 'kill `pidof node`'",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in
            ["sh -c 'lsof -i :3000; kill $(cat server.pid)'", "bash -c 'sleep 5 & kill $!'", "sh -c 'pgrep -f server'"]
        {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 419, SPEC-0006 AC205: behind an unknown runner a signaller
    // counts wherever it is, unless the runner's subcommand takes names
    // (`test`, `install` …) or the program a run verb starts does.
    #[test]
    fn signallers_behind_runner_wrappers_and_options_ask() {
        for cmd in [
            "uv run timeout 5 pkill node",
            "npx timeout 5 killall cargo",
            "poetry run nice -n 10 pkill -f server",
            "nix develop -c pkill node",
            "uv run env FOO=1 kill $PPID",
            "uv run xargs -a pids.txt kill -9 -1",
            "docker compose exec -u root web pkill node",
            "docker exec -u 0 app pkill node",
            "kubectl exec -n prod pod -- pkill node",
            "pgrep node | uv run xargs kill",
            "runner test exec app pkill node",
            "runner $'\\x72m' then docker exec c pkill node",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in [
            "uv run pytest -k pkill",
            "npm install killall",
            "go test -run killall ./...",
            "cargo build --bin pkill",
            "yarn add pkill",
            "make killall",
            "cargo test skill",
            "vim skill",
            "command -v pkill",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 444, SPEC-0006 AC214: a quoted substitution of a finder
    // in a nested script, and a loop or `read` variable on a line that
    // keeps a finder's output, are pids found by name.
    #[test]
    fn quoted_finders_and_loop_variables_fed_by_them_ask() {
        for cmd in [
            "sh -c 'kill -9 \"$(pgrep -f server)\"'",
            "eval 'kill \"$(pgrep node)\"'",
            "bash -c \"kill \\\"\\$(pidof node)\\\"\"",
            "for p in $(pgrep node); do kill $p; done",
            "for p in `pidof node`; do kill -9 \"$p\"; done",
            "pgrep node | while read p; do kill $p; done",
            "pgrep node | while read -r p; do kill -9 ${p}; done",
            "mapfile -t ps < <(pgrep node); kill $ps",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in [
            "for p in 4312 4313; do kill $p; done",
            "sh -c 'kill \"$(cat server.pid)\"'",
            "pgrep -f server; for f in *.pid; do kill $(cat $f); done",
            "while read p; do kill $p; done < server.pids",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 445, SPEC-0006 AC215: a subcommand that takes names counts
    // only right after the runner's name; an option before it may take it
    // as its value, so the runner may run the signaller.
    #[test]
    fn options_before_a_naming_subcommand_run_a_command() {
        for cmd in [
            "systemd-run --user --unit check pkill node",
            "npx -p test pkill node",
            "schroot -c test -- pkill node",
            "foo --name update killall node",
        ] {
            assert!(signals(cmd), "{cmd} should be a rail");
        }
        for cmd in ["cargo test killall", "npm test -- pkill", "cargo build --bin pkill", "go test -run killall ./..."]
        {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }
}

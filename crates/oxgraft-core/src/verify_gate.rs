//! Verify gate (GRAFT-0162, after VT Code's anti-blind-editing): after `limit`
//! file-changing tool calls with no test or build run in between, the model is
//! told to verify, and further changes are refused until it does.
//!
//! A verification is a completed `bash` call that runs a test, build, type or
//! lint check (or the configured `verify_command` / `finish_check`). Whether it
//! passed does not matter: the point is fresh evidence after the edits, and a
//! failing check must not stop the model from fixing what it found.
//!
//! `verify_command` already runs after every turn that edited or wrote a file,
//! and that run counts as a verification. So the gate does not refuse a change
//! the automatic check will cover at the end of the turn; it bites only where
//! that check doesn't reach: when there is none, once it has given up after its
//! failure rounds, and in turns whose only changes are shell commands.

use serde_json::Value;

/// What a tool call means to the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Changes files: `edit`, `write`, `apply_patch`, or a shell command not known to be read-only.
    Mutation,
    /// Runs tests, a build, or a type/lint check.
    Verification,
    /// Neither (reads, searches, read-only shell commands, other tools).
    Neutral,
    /// A tool whose effects are unknown (an MCP call): counted as a change
    /// (fail closed), but named as such when the gate refuses (review fix 276).
    External,
}

const FILE_TOOLS: &[&str] = &["edit", "write", "apply_patch", "multi_edit"];

/// Classify a call. `known` are commands that count as verification when run
/// verbatim (the configured verify command and finish check).
pub(crate) fn classify(tool: &str, input: &Value, known: &[&str]) -> Kind {
    if FILE_TOOLS.contains(&tool) {
        return Kind::Mutation;
    }
    if tool != "bash" {
        return Kind::Neutral;
    }
    if input["background"].as_bool() == Some(true) {
        // A background command has no result yet, so it can't verify; judge it as a change only.
        return if read_only(input["command"].as_str().unwrap_or("")) { Kind::Neutral } else { Kind::Mutation };
    }
    let command = input["command"].as_str().unwrap_or("").trim();
    if command.is_empty() {
        return Kind::Neutral;
    }
    if known.iter().any(|k| k.trim() == command) {
        return Kind::Verification;
    }
    if let Some(kind) = check_kind(command) {
        return kind;
    }
    if read_only(command) { Kind::Neutral } else { Kind::Mutation }
}

/// For a command line that runs a check: `Verification` if the check is sure
/// to be reached and nothing after it may change files, `Mutation` if
/// something after it may (review fix 253). `None` when no reachable check runs.
/// `false && cargo test`, `true || cargo test` and `exit; cargo test` never run
/// the check; a `;` or newline starts a fresh chain (an `exit` doesn't). An
/// `exit` guarded by `||` (`cd sub || exit 1; cargo test`) only runs on
/// failure, and one in a pipeline runs in a subshell, so neither stops a later
/// check from counting (review fix 274). Any other `exit` may end the command,
/// including one after `&&` (`test -d sub && exit 0; cargo test`) or inside
/// `then`/`else`/`do`: the check after it is not sure to run (review fix 285).
fn check_kind(command: &str) -> Option<Kind> {
    let parts = segments_with_ops(command);
    let (mut skipped, mut exited, mut last_check) = (false, false, None);
    for (i, (op, s)) in parts.iter().enumerate() {
        match *op {
            ";" => skipped = false,
            "||" => skipped = true,
            _ => {}
        }
        let w = words(s);
        let first = w.first().copied().unwrap_or("");
        // `{ exit 1; }` is a group in this shell: its `exit` ends the command
        // too, and so may one in the body of an `if` or a loop.
        let word = if matches!(first, "{" | "then" | "else" | "do") { w.get(1).copied().unwrap_or("") } else { first };
        let in_pipeline = *op == "|" || matches!(parts.get(i + 1), Some((next, _)) if *next == "|");
        let may_exit = *op != "||" && !in_pipeline;
        if !skipped && may_exit && matches!(word, "exit" | "return") {
            exited = true;
        }
        if !skipped && !exited && is_check(&w) {
            last_check = Some(i);
        }
        // `false && x`: what follows the `&&` is skipped.
        if matches!(first, "false" | "!") && parts.get(i + 1).is_some_and(|(op, _)| *op == "&&") {
            skipped = true;
        }
    }
    let last = last_check?;
    let after_is_read_only = parts[last + 1..].iter().all(|(_, s)| read_only(s));
    Some(if after_is_read_only { Kind::Verification } else { Kind::Mutation })
}

/// Split a command line at `&&`, `||`, `;`, `|`, a lone `&` and newlines (not
/// the `&` of `2>&1`, `<&3` or `&>f`), each part with the operator before it
/// (`;` for the first part and after `;`, `&` or a newline).
fn segments_with_ops(command: &str) -> Vec<(&'static str, &str)> {
    let b = command.as_bytes();
    let (mut out, mut start, mut op, mut i) = (Vec::new(), 0, ";", 0);
    while i < b.len() {
        let (next, width) = match b[i] {
            b'&' if b.get(i + 1) == Some(&b'&') => ("&&", 2),
            b'|' if b.get(i + 1) == Some(&b'|') => ("||", 2),
            b'&' if (i > 0 && matches!(b[i - 1], b'>' | b'<')) || b.get(i + 1) == Some(&b'>') => ("", 0),
            b';' | b'\n' | b'&' => (";", 1),
            b'|' => ("|", 1),
            _ => ("", 0),
        };
        if width > 0 {
            let s = command[start..i].trim();
            if !s.is_empty() {
                out.push((op, s));
            }
            op = next;
            i += width;
            start = i;
        } else {
            i += 1;
        }
    }
    let s = command[start..].trim();
    if !s.is_empty() {
        out.push((op, s));
    }
    out
}

/// Split a command line at `&&`, `||`, `;`, `|` and newlines.
fn segments(command: &str) -> impl Iterator<Item = &str> {
    command.split(['&', '|', ';', '\n']).map(str::trim).filter(|s| !s.is_empty())
}

/// The words of one segment, without leading `VAR=value` assignments or an
/// `env` before them: `env rm -rf src` is `rm -rf src` (review fix 253).
fn words(segment: &str) -> Vec<&str> {
    let mut w: Vec<&str> = segment.split_whitespace().collect();
    loop {
        let skip = w.iter().take_while(|t| t.contains('=') && !t.starts_with('-')).count();
        w.drain(..skip);
        if w.first().is_some_and(|t| *t == "env" || t.ends_with("/env")) {
            w.remove(0);
            continue;
        }
        return w;
    }
}

/// Whether a segment runs tests, a build, or a type/lint check.
fn is_check(w: &[&str]) -> bool {
    let Some(&first) = w.first() else { return false };
    let first = first.rsplit('/').next().unwrap_or(first);
    let sub = w.get(1).copied().unwrap_or("");
    let script = |i: usize| w.get(i).is_some_and(|s| CHECK_WORDS.iter().any(|c| s.starts_with(c)));
    match first {
        "cargo" => matches!(sub, "test" | "check" | "build" | "clippy" | "nextest" | "t" | "c" | "b"),
        "npm" | "pnpm" | "yarn" | "bun" => script(1) || (matches!(sub, "run" | "run-script") && script(2)),
        "npx" | "pnpx" | "bunx" => w.get(1).is_some_and(|t| TOOLS.contains(t)),
        "go" => matches!(sub, "test" | "build" | "vet"),
        "python" | "python3" | "uv" | "poetry" => {
            w.windows(2).any(|p| p[0] == "-m" && matches!(p[1], "pytest" | "unittest" | "mypy" | "compileall"))
                || w.iter().any(|t| TOOLS.contains(t))
        }
        "make" | "just" => sub.is_empty() || script(1) || sub.starts_with('-'),
        "mvn" | "./mvnw" | "mvnw" => w[1..].iter().any(|t| matches!(*t, "test" | "verify" | "compile" | "package")),
        "gradle" | "gradlew" => w[1..].iter().any(|t| matches!(*t, "test" | "build" | "check" | "assemble")),
        "dotnet" | "swift" | "zig" | "deno" => matches!(sub, "test" | "build" | "check"),
        "bundle" => w.contains(&"rspec") || w.contains(&"rake"),
        "ruff" => sub == "check",
        _ => TOOLS.contains(&first),
    }
}

/// Script names that count as a check (`npm test`, `pnpm run typecheck`, `make check`).
const CHECK_WORDS: &[&str] = &["test", "build", "check", "typecheck", "lint", "verify"];

/// Commands that are checks on their own.
const TOOLS: &[&str] = &[
    "pytest",
    "tsc",
    "jest",
    "vitest",
    "mypy",
    "pyright",
    "eslint",
    "ctest",
    "rspec",
    "phpunit",
    "tox",
    "nox",
    "mocha",
    "ava",
    "playwright",
    "rake",
];

/// Commands that only read. Anything else counts as a possible change.
const READ_ONLY: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "grep", "rg", "ag", "pwd", "echo", "printf", "tree", "file", "stat", "which",
    "type", "du", "df", "sort", "uniq", "cut", "diff", "jq", "less", "more", "true", "cd", "date", "whoami", "uname",
    "basename", "dirname", "realpath", "readlink", "nl", "tr", "column", "fd", "find", "sed", "awk", "test", "[", "[[",
    "exit", "return",
];

const GIT_READ: &[&str] =
    &["status", "diff", "log", "show", "blame", "grep", "ls-files", "rev-parse", "branch", "describe", "shortlog"];

/// Whether every segment of `command` is known not to change files.
fn read_only(command: &str) -> bool {
    // Output redirection writes a file (`2>&1` and `>/dev/null` don't).
    let cleaned = command.replace("2>&1", "").replace(">/dev/null", "").replace("> /dev/null", "");
    if cleaned.contains('>') {
        return false;
    }
    // A command or process substitution runs a command of its own (review fix 253).
    if cleaned.contains("$(") || cleaned.contains('`') || cleaned.contains("<(") {
        return false;
    }
    segments(&cleaned).all(|s| {
        let w = words(s);
        let Some(&first) = w.first() else { return true };
        let short = |t: &str, letter: char| t.starts_with('-') && !t.starts_with("--") && t.contains(letter);
        match first {
            "git" => w.get(1).is_some_and(|sub| GIT_READ.contains(sub)),
            "sed" => !w.iter().any(|t| t.starts_with("-i") || *t == "--in-place"),
            "find" => !w.iter().any(|t| {
                matches!(*t, "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir")
                    || t.starts_with("-fprint")
                    || *t == "-fls"
            }),
            // `sort -o f`, `tree -o f` write their output to a file.
            "sort" => !w[1..].iter().any(|t| short(t, 'o') || t.starts_with("--output")),
            "tree" => !w[1..].contains(&"-o"),
            // `uniq in out` writes `out`.
            "uniq" => w[1..].iter().filter(|t| !t.starts_with('-')).count() < 2,
            "awk" => !s.contains("system("),
            _ => READ_ONLY.contains(&first),
        }
    })
}

/// Counts unverified changes in one run.
#[derive(Debug)]
pub(crate) struct VerifyGate {
    limit: Option<u32>,
    unverified: u32,
    /// How many of `unverified` are [`Kind::External`] calls.
    external: u32,
    nudged: bool,
    /// The configured check, named in the refusal (review fix 276).
    command: Option<String>,
}

impl VerifyGate {
    pub(crate) fn new(limit: Option<u32>) -> Self {
        Self { limit: limit.filter(|l| *l > 0), unverified: 0, external: 0, nudged: false, command: None }
    }

    /// Name `command` (the configured verify command or finish check) as the way
    /// to clear the count.
    pub(crate) fn with_command(mut self, command: Option<&str>) -> Self {
        self.command = command.map(str::to_string);
        self
    }

    /// What to run to clear the count (`now`: " now", for the nudge).
    fn how(&self, now: &str) -> String {
        match &self.command {
            Some(c) => format!("Run `{c}` (or the tests or build){now} with bash"),
            None => format!("Run the tests or build{now} (with bash)"),
        }
    }

    /// What has been counted: "3 file changes", or, when MCP calls are among
    /// them, "3 possible changes (2 of them MCP tool calls)".
    fn counted(&self) -> String {
        match self.external {
            0 => format!("{} file changes", self.unverified),
            e => format!("{} possible changes ({e} of them MCP tool calls)", self.unverified),
        }
    }

    fn reached(&self) -> bool {
        self.limit.is_some_and(|l| self.unverified >= l)
    }

    /// The refusal for a call, if the gate is closed. `covered`: the automatic
    /// `verify_command` will run after this turn and check this change.
    pub(crate) fn refusal(&self, kind: Kind, covered: bool) -> Option<String> {
        if !matches!(kind, Kind::Mutation | Kind::External) || covered || !self.reached() {
            return None;
        }
        let (counted, how) = (self.counted(), self.how(""));
        Some(if kind == Kind::External || self.external > 0 {
            // MCP calls count as changes because their effects are unknown: say
            // so, rather than claim files changed (review fix 276).
            format!(
                "Not executed: {counted} since the last test or build run. MCP tool calls count as possible \
                 changes, since Oxgraft can't tell whether they change anything, and this call is refused until \
                 a check runs. {how} to clear the count, then retry this call."
            )
        } else {
            format!(
                "Not executed: {counted} since the last test or build run. {how} to check your changes, then \
                 continue editing."
            )
        })
    }

    /// Record a call's result. Failed changes don't count; a verification that
    /// ran to completion (pass or fail: `bash` reports an exit code) clears the
    /// count. One moved to the background at its timeout has not finished.
    pub(crate) fn record(&mut self, kind: Kind, is_error: bool, output: &str) {
        match kind {
            Kind::Mutation if !is_error && self.limit.is_some() => self.unverified += 1,
            Kind::External if !is_error && self.limit.is_some() => {
                self.unverified += 1;
                self.external += 1;
            }
            Kind::Verification if !is_error && output.contains("exit code:") => self.verified(),
            _ => {}
        }
    }

    /// The automatic `verify_command` ran.
    pub(crate) fn verified(&mut self) {
        self.unverified = 0;
        self.external = 0;
        self.nudged = false;
    }

    /// The note added to the tool results the first time the limit is reached
    /// (after the automatic check, which clears the count when it runs).
    pub(crate) fn nudge(&mut self) -> Option<String> {
        if self.nudged || !self.reached() {
            return None;
        }
        self.nudged = true;
        let (counted, how) = (self.counted(), self.how(" now"));
        Some(format!("[{counted} since the last test or build run. {how}; further changes are refused until you do.]"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(c: &str) -> Kind {
        classify("bash", &json!({ "command": c }), &["./scripts/check.sh"])
    }

    // SPEC-0003 AC24 (GRAFT-0162): what counts as a change and as a verification.
    #[test]
    fn classifies_changes_and_checks() {
        assert_eq!(classify("edit", &json!({}), &[]), Kind::Mutation);
        assert_eq!(classify("write", &json!({}), &[]), Kind::Mutation);
        assert_eq!(classify("apply_patch", &json!({}), &[]), Kind::Mutation);
        assert_eq!(classify("read", &json!({}), &[]), Kind::Neutral);
        assert_eq!(classify("mcp__x__y", &json!({}), &[]), Kind::Neutral);
        for check in [
            "cargo test --workspace",
            "cd crates && cargo clippy -- -D warnings",
            "RUST_LOG=1 cargo check",
            "pnpm run typecheck",
            "npm test",
            "yarn build",
            "npx tsc --noEmit",
            "python -m pytest -q",
            "pytest tests/",
            "go test ./...",
            "make",
            "make check",
            "./gradlew build",
            "cargo fmt && cargo test 2>&1 | tail -20",
            "./scripts/check.sh",
        ] {
            assert_eq!(bash(check), Kind::Verification, "{check}");
        }
        for read in [
            "ls -la",
            "git status && git diff",
            "grep -rn foo src | head",
            "cat a > /dev/null",
            "cat a 2>&1 | head",
            "find . -name x",
        ] {
            assert_eq!(bash(read), Kind::Neutral, "{read}");
        }
        for change in [
            "sed -i s/a/b/ f.rs",
            "echo hi > f.txt",
            "rm -rf build",
            "mv a b",
            "git commit -am x",
            "find . -name '*.o' -delete",
            "python fix.py",
            "npm install",
            "npm ci",
        ] {
            assert_eq!(bash(change), Kind::Mutation, "{change}");
        }
        assert_eq!(classify("bash", &json!({"command": "cargo test", "background": true}), &[]), Kind::Mutation);
    }

    // Review fix 253, SPEC-0003 AC35: wrappers, substitutions and output options
    // don't pass for read-only; a check that can't run, or that is followed by a
    // change, is not a verification.
    #[test]
    fn hidden_changes_and_checks_that_do_not_run() {
        for change in [
            "env rm -rf src",
            "env X=1 python fix.py",
            "echo $(rm x)",
            "echo `rm x`",
            "cat <(rm x)",
            "sort -o f.txt f.txt",
            "sort --output=f.txt f.txt",
            "find . -fprint0 out",
            "find . -fprintf out %p",
            "find . -fls out",
            "tree -o out.txt",
            "uniq a.txt b.txt",
            "cargo build && rm -rf src",
            "cargo test; python fix.py",
        ] {
            assert_eq!(bash(change), Kind::Mutation, "{change}");
        }
        for not_a_check in [
            "false && cargo test",
            "exit 0; cargo test",
            "true || cargo test",
            "ls && false && npm test",
            "{ exit 1; }; cargo test",
            "true || true; exit; cargo test",
            // SPEC-0003 AC70 (review fix 285): an `exit` after `&&` or in the
            // body of an `if` or a loop may end the command before the check.
            "test -d sub && exit 0; cargo test",
            "[ -d sub ] && exit 0\ncargo test",
            "if [ -d sub ]; then exit 0; fi; cargo test",
            "if x; then :; else exit 0; fi; cargo test",
            "for f in a; do exit 0; done; cargo test",
        ] {
            assert_ne!(bash(not_a_check), Kind::Verification, "{not_a_check}");
        }
        for check in [
            "env RUST_LOG=1 cargo test",
            "cargo test 2>&1 | tail -20",
            "false; cargo test",
            "a || b; cargo test",
            "cargo test || true",
            "cargo fmt && cargo test && git status",
            // SPEC-0003 AC52 (review fix 274): an `exit` that may not run
            // doesn't stop the check after it.
            "cd sub || exit 1; cargo test",
            "[ -f Cargo.toml ] || exit 1; cargo test",
            "false || exit 1\ncargo test",
            "echo x | exit 3; cargo test",
            "true || exit 1; cargo test",
        ] {
            assert_eq!(bash(check), Kind::Verification, "{check}");
        }
        // SPEC-0003 AC70: a guarded `exit` is not a change by itself.
        for read in [
            "test -d sub && exit 0",
            "[ -f x ] || exit 1",
            "env",
            "env | grep PATH",
            "sort -u f.txt",
            "uniq f.txt",
            "find . -name x -print0",
        ] {
            assert_eq!(bash(read), Kind::Neutral, "{read}");
        }
    }

    // SPEC-0003 AC24 (GRAFT-0162): nudge at the limit, refuse past it, clear on a check.
    #[test]
    fn gate_nudges_refuses_and_clears() {
        let mut off = VerifyGate::new(None);
        for _ in 0..10 {
            off.record(Kind::Mutation, false, "");
        }
        assert!(off.refusal(Kind::Mutation, false).is_none() && off.nudge().is_none(), "off by default");

        let mut gate = VerifyGate::new(Some(2));
        gate.record(Kind::Mutation, false, "");
        gate.record(Kind::Mutation, true, ""); // a failed change doesn't count
        assert!(gate.refusal(Kind::Mutation, false).is_none());
        gate.record(Kind::Mutation, false, "");
        assert!(gate.nudge().unwrap().contains("2 file changes"));
        assert!(gate.nudge().is_none(), "nudged once");
        assert!(gate.refusal(Kind::Mutation, false).unwrap().starts_with("Not executed"));
        assert!(gate.refusal(Kind::Neutral, false).is_none(), "reads still run");
        assert!(gate.refusal(Kind::Verification, false).is_none(), "checks still run");
        assert!(gate.refusal(Kind::Mutation, true).is_none(), "verify_command is active");
        gate.record(Kind::Verification, true, ""); // refused or failed to start: not a verification
        gate.record(Kind::Verification, false, "moved to the background"); // still running
        assert!(gate.refusal(Kind::Mutation, false).is_some());
        gate.record(Kind::Verification, false, "exit code: 101\nerror: could not compile");
        assert!(gate.refusal(Kind::Mutation, false).is_none(), "a completed check clears the count");
        gate.record(Kind::Mutation, false, "");
        gate.record(Kind::Mutation, false, "");
        gate.verified();
        assert!(gate.refusal(Kind::Mutation, false).is_none(), "the automatic check counts too");
    }

    // SPEC-0003 AC53 (review fix 276): MCP calls still count as changes, but the
    // refusal says so and names the check to run instead of "file changes".
    #[test]
    fn mcp_calls_are_named_in_the_refusal() {
        let mut gate = VerifyGate::new(Some(1)).with_command(Some("./check.sh"));
        gate.record(Kind::External, false, "");
        let why = gate.refusal(Kind::External, false).unwrap();
        assert!(why.starts_with("Not executed: 1 possible changes (1 of them MCP tool calls)"), "{why}");
        assert!(why.contains("MCP tool calls count as possible changes") && why.contains("Run `./check.sh`"), "{why}");
        assert!(!why.contains("file changes"), "{why}");
        assert!(gate.nudge().unwrap().contains("MCP tool calls"));
        assert!(gate.refusal(Kind::Mutation, false).unwrap().contains("MCP tool calls"));
        assert!(gate.refusal(Kind::Neutral, false).is_none());
        gate.verified();
        gate.record(Kind::Mutation, false, "");
        let why = gate.refusal(Kind::External, false).unwrap();
        assert!(why.starts_with("Not executed: 1 file changes") && why.contains("MCP tool calls count"), "{why}");
        let plain = gate.refusal(Kind::Mutation, false).unwrap();
        assert!(!plain.contains("MCP") && plain.contains("Run `./check.sh`"), "{plain}");
    }
}

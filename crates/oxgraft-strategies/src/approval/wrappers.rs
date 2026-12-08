//! Seeing through shell wrappers (GRAFT-0117, extends GRAFT-0036). Clean-room from
//! the behaviour of gemini-cli's policy engine, Crush's block list and OpenCode's
//! command scanner: rules are applied to the command a wrapper runs, not only to
//! the wrapper, so a deny on `git push*` also covers `timeout 60 git push`,
//! `env X=1 git push`, `bash -c "git push"`, `cmd /c git push` and so on.
//!
//! [`unwrap`] looks at one simple command and says whether it runs another command
//! line (the payload), runs something that can't be inspected (an encoded
//! PowerShell command, a variable, a substitution, a broken quote), or is plain.

/// What a simple command runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwrapped {
    /// Not a wrapper (or a wrapper with nothing to run, like a bare `env`).
    Plain,
    /// It runs this command line, which must pass the rules too.
    Payload(String),
    /// It evaluates this string as shell code (`bash -c`, `eval`, `cmd /c`,
    /// `pwsh -Command`): checked like a payload, and any expansion in it (`$x`,
    /// `$(…)`, backticks) makes it uninspectable.
    Script(String),
    /// It runs something that can't be inspected.
    Opaque,
}

/// One shell word: its byte offset in the source and its value with quotes removed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    start: usize,
    value: String,
    /// Whether quote removal or a backslash escape changed the word.
    quoted: bool,
}

/// Split `s` into shell words honouring quotes and backslashes. `None` when a quote
/// is left open (a parse failure: the command can't be inspected reliably).
fn tokens(s: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut value = String::new();
        let mut quoted = false;
        while let Some(&(_, c)) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            chars.next();
            quoted |= matches!(c, '\'' | '"' | '\\');
            match c {
                '\'' => loop {
                    match chars.next() {
                        Some((_, '\'')) => break,
                        Some((_, ch)) => value.push(ch),
                        None => return None,
                    }
                },
                '"' => loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => match chars.next() {
                            Some((_, ch)) if matches!(ch, '"' | '\\' | '$' | '`') => value.push(ch),
                            Some((_, ch)) => {
                                value.push('\\');
                                value.push(ch);
                            }
                            None => return None,
                        },
                        Some((_, ch)) => value.push(ch),
                        None => return None,
                    }
                },
                '\\' => match chars.next() {
                    // A backslash-newline joins lines (`git pu\<newline>sh` is `git push`).
                    Some((_, '\n')) => {}
                    Some((_, ch)) => value.push(ch),
                    None => value.push('\\'),
                },
                _ => value.push(c),
            }
        }
        out.push(Token { start, value, quoted });
    }
    Some(out)
}

/// The simple command `part` as the shell reads it: its words with quotes and
/// escapes removed, joined by single spaces (`"git" push`, `gi't' push`,
/// `\git push`, `git pu\sh` → `git push`), and whether its command word needed
/// quote removal (review fix 251). `None` when a quote is left open. The command
/// word is the first word after leading assignments and redirections
/// (`RUSTFLAGS="-D warnings" cargo build` has the plain command word `cargo`,
/// review fix 269).
pub(super) fn dequote(part: &str) -> Option<(String, bool)> {
    let toks = tokens(part)?;
    let quoted = toks.get(command_word(part, &toks)).is_some_and(|t| t.quoted);
    Some((toks.iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" "), quoted))
}

/// The program names the command word at `toks[i]` may stand for: its base name
/// read with POSIX escapes (`/usr/bin/git` → `git`) and as a literal Windows path
/// (`C:\x\git.exe` → `git`).
fn command_names(part: &str, toks: &[Token], i: usize) -> Vec<String> {
    let Some(t) = toks.get(i) else { return Vec::new() };
    let mut names = vec![program(&t.value)];
    let literal = program(&literal_first(&part[t.start..]));
    if !names.contains(&literal) {
        names.push(literal);
    }
    names
}

/// `part` with its command word replaced by its program name, when that differs
/// (`/usr/bin/git push` → `git push`, `./node_modules/.bin/x` → `x`,
/// `C:\x\git.exe push` → `git push`), so rules written for the bare name match
/// a path-qualified call too (review fix 266). Quotes are removed, as in [`dequote`].
pub(super) fn basename_views(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let i = command_word(part, &toks);
    let Some(word) = toks.get(i) else { return Vec::new() };
    let rest: Vec<&str> = toks[i + 1..].iter().map(|t| t.value.as_str()).collect();
    command_names(part, &toks, i)
        .into_iter()
        .filter(|name| *name != word.value && !name.is_empty())
        .map(|name| if rest.is_empty() { name } else { format!("{name} {}", rest.join(" ")) })
        .collect()
}

/// A `git` call read past its global options (review fix 263).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct GitCall {
    /// `git SUBCOMMAND ARGS…` without the global options (`git -C d push` → `git push`),
    /// or `None` when no global option was given.
    pub plain: Option<String>,
    /// After an unknown leading option, `git W…` for every later start word: any
    /// of them could be the subcommand.
    pub unknown: Vec<String>,
    /// Program-running config (`-c core.pager=…`, `-c alias.x=…`): its value as a
    /// shell script, or `None` when it can't be read (`--config-env`, no value).
    pub programs: Vec<Option<String>>,
    /// `-c alias.x=push`: a non-`!` alias runs `git VALUE`.
    pub aliases: Vec<String>,
}

/// Global options that take a value (`-C dir`, `--git-dir=d`, `--git-dir d`).
const GIT_VALUE_OPTIONS: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
    "--config-env",
    "--super-prefix",
    "--list-cmds",
    "--attr-source",
];
/// Global options that are flags.
const GIT_FLAGS: &[&str] = &[
    "-p",
    "-P",
    "--paginate",
    "--no-pager",
    "--bare",
    "--no-replace-objects",
    "--no-lazy-fetch",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
    "--no-optional-locks",
    "--no-advice",
    "--html-path",
    "--man-path",
    "--info-path",
    "--version",
    "--help",
    "-v",
    "-h",
];

/// Config keys whose value names a program or command git runs, or a file or
/// directory that brings such config or hooks along (review fix 270: an explicit
/// list, not broad prefixes, so `core.quotepath` or `diff.renames` don't ask).
/// Lowercase `*` patterns: `*` stands for a subsection such as a remote or driver name.
const GIT_PROGRAM_KEYS: &[&str] = &[
    "alias.*",
    "include.path",
    "includeif.*.path",
    "core.pager",
    "pager.*",
    "core.editor",
    "sequence.editor",
    "core.sshcommand",
    "core.fsmonitor",
    "core.hookspath",
    "core.askpass",
    "core.gitproxy",
    "core.alternaterefscommand",
    "init.templatedir",
    "diff.external",
    "diff.*.textconv",
    "diff.*.command",
    "difftool.*.cmd",
    "difftool.*.path",
    "mergetool.*.cmd",
    "mergetool.*.path",
    "merge.*.driver",
    "filter.*.clean",
    "filter.*.smudge",
    "filter.*.process",
    "credential.helper",
    "credential.*.helper",
    "gpg.program",
    "gpg.*.program",
    "gpg.ssh.defaultkeycommand",
    "uploadpack.packobjectshook",
    "remote.*.uploadpack",
    "remote.*.receivepack",
    "remote.*.vcs",
    "url.*.insteadof",
    "url.*.pushinsteadof",
    "sendemail.*",
    "instaweb.*",
    "browser.*.cmd",
    "browser.*.path",
    "web.browser",
    "help.browser",
    "man.viewer",
    "man.*.cmd",
    "man.*.path",
    "guitool.*.cmd",
    "interactive.difffilter",
    "hook.*.command",
    "trailer.*.command",
    "trailer.*.cmd",
];

/// Whether `-c KEY=VALUE` (or `--config-env KEY=…`, `value` unknown) makes git
/// run a program (SPEC-0006 AC59). Keys match case-insensitively, as git reads
/// them. `protocol.*.allow` counts when it may enable a transport such as
/// `ext::` (`always`, or a value that isn't known); `submodule.*.update` when it
/// is a `!command`.
pub(super) fn git_key_runs_programs(key: &str, value: Option<&str>) -> bool {
    let k = key.to_ascii_lowercase();
    if GIT_PROGRAM_KEYS.iter().any(|p| super::wildcard(p, &k)) {
        return true;
    }
    let v = value.map(|v| v.trim().to_ascii_lowercase());
    if k == "protocol.allow" || super::wildcard("protocol.*.allow", &k) {
        return v.is_none_or(|v| v == "always");
    }
    if super::wildcard("submodule.*.update", &k) {
        return v.is_none_or(|v| v.starts_with('!'));
    }
    false
}

/// Read `part` as a `git` call past its global options (`git -c k=v -C dir
/// --no-pager push`): `None` when its command word isn't `git` or the quotes don't
/// close. Leading assignments, redirections and wrappers are seen through by the
/// caller ([`unwrap`]), which re-reads their payload.
pub(super) fn git_call(part: &str) -> Option<GitCall> {
    let toks = tokens(part)?;
    if !command_names(part, &toks, 0).iter().any(|n| n == "git") {
        return None;
    }
    let words: Vec<&str> = toks.iter().map(|t| t.value.as_str()).collect();
    let mut call = GitCall::default();
    let config = |key_value: &str, from_env: bool, call: &mut GitCall| {
        let (key, value) = match key_value.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (key_value, None),
        };
        let value = if from_env { None } else { value };
        if !git_key_runs_programs(key, value) {
            return;
        }
        if key.to_ascii_lowercase().starts_with("alias.")
            && let Some(v) = value
            && !v.starts_with('!')
        {
            call.aliases.push(format!("git {v}"));
        }
        // A hooks or template directory, or an included config file, brings code
        // that can't be read from the command line (review fix 270).
        let lower = key.to_ascii_lowercase();
        let code_dir = ["include.path", "includeif.*.path", "core.hookspath", "init.templatedir"]
            .iter()
            .any(|p| super::wildcard(p, &lower));
        if code_dir && !value.is_some_and(|v| v.is_empty() || v == "/dev/null") {
            call.programs.push(None);
            return;
        }
        call.programs.push(value.map(|v| v.strip_prefix('!').unwrap_or(v).to_string()));
    };
    let mut i = 1;
    while let Some(&w) = words.get(i) {
        if !w.starts_with('-') || w == "-" {
            break;
        }
        if w == "--" {
            i += 1;
            break;
        }
        let (name, attached) = match w.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (w, None),
        };
        // `--exec-path`, `--super-prefix` and `--list-cmds` take a value only after `=`.
        let eq_only = matches!(name, "--exec-path" | "--super-prefix" | "--list-cmds");
        if eq_only && attached.is_none() {
            i += 1;
        } else if GIT_VALUE_OPTIONS.contains(&name) {
            let value = match attached {
                Some(v) => v,
                None => {
                    i += 1;
                    words.get(i).copied().unwrap_or("")
                }
            };
            match name {
                "-c" => config(value, false, &mut call),
                // `--config-env=key=ENVVAR`: the value is only known when it runs.
                "--config-env" => config(value, true, &mut call),
                // Subcommands are looked up in this directory.
                "--exec-path" => call.programs.push(None),
                _ => {}
            }
            i += 1;
        } else if GIT_FLAGS.contains(&name) && attached.is_none() {
            i += 1;
        } else {
            // Unknown: it may take a value, so any later word may be the subcommand.
            call.unknown = (i + 1..=words.len()).map(|k| once_git(&words[k..])).collect();
            break;
        }
    }
    if i > 1 {
        call.plain = Some(once_git(&words[i.min(words.len())..]));
    }
    Some(call)
}

fn once_git(rest: &[&str]) -> String {
    if rest.is_empty() { "git".to_string() } else { format!("git {}", rest.join(" ")) }
}

/// Split a command line into simple commands on `;`, newlines, `&&`, `||`, `|` and a
/// lone `&` (not the `&` of `2>&1`, `<&3` or `&> f`), honouring quotes (unlike [`super::split_command`], which splits more eagerly).
pub fn split_quoted(command: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut single, mut double, mut escaped) = (false, false, false);
    let mut start = 0;
    let bytes = command.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
        } else if b == b'\\' && !single {
            escaped = true;
        } else if b == b'\'' && !double {
            single = !single;
        } else if b == b'"' && !single {
            double = !double;
        } else if !single && !double {
            let width = match b {
                b';' | b'\n' => 1,
                b'&' if bytes.get(i + 1) == Some(&b'&') => 2,
                // `2>&1`, `<&3`, `&> f` redirect; `a & b` runs `a` in the background.
                b'&' if i > 0 && matches!(bytes[i - 1], b'>' | b'<') => 0,
                b'&' if bytes.get(i + 1) == Some(&b'>') => 0,
                b'&' => 1,
                b'|' if bytes.get(i + 1) == Some(&b'|') => 2,
                b'|' => 1,
                _ => 0,
            };
            if width > 0 {
                parts.push(command[start..i].trim());
                i += width;
                start = i;
                continue;
            }
        }
        i += 1;
    }
    parts.push(command[start..].trim());
    parts.retain(|p| !p.is_empty());
    parts
}

/// The first word of `s` with quotes removed but backslashes kept, the way
/// PowerShell and cmd read a path (`'C:\Program Files\curl\curl.exe'`), unlike
/// [`tokens`], which reads `\` as a POSIX escape (review fix 233).
pub(super) fn literal_first(s: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    for c in s.trim_start().chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => out.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => break,
            None => out.push(c),
        }
    }
    out
}

/// `/usr/bin/env` → `env`; `CMD.EXE` → `cmd`; `C:\x\pwsh.exe` → `pwsh`;
/// `Microsoft.PowerShell.Utility\Invoke-WebRequest` → `invoke-webrequest`.
pub(super) fn program(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
    base.strip_suffix(".exe").map(str::to_string).unwrap_or(base)
}

fn is_assignment(word: &str) -> bool {
    match word.split_once('=') {
        Some((name, _)) => {
            !name.is_empty()
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
        }
        None => false,
    }
}

/// Index of the command word of `part`: the first token after leading
/// assignments (`X=1`, `CC='gcc -m32'`) and redirections (`2>/dev/null`).
fn command_word(part: &str, toks: &[Token]) -> usize {
    let mut i = 0;
    loop {
        if toks.get(i).is_some_and(|t| is_assignment(&t.value)) {
            i += 1;
            continue;
        }
        let rest = toks.get(i..).unwrap_or_default();
        let n = leading_redirections(part, rest);
        if n == 0 {
            return i;
        }
        i += n;
    }
}

/// The source from token `i` on, or `Plain` when there is none.
fn rest(part: &str, toks: &[Token], i: usize) -> Unwrapped {
    match toks.get(i) {
        None => Unwrapped::Plain,
        // A lone quoted word (`cmd /c "git push"`) is the command line itself.
        Some(t) if i + 1 == toks.len() => Unwrapped::Payload(t.value.clone()),
        Some(t) => Unwrapped::Payload(part[t.start..].to_string()),
    }
}

/// The options a wrapper accepts, so its command can be found without guessing.
struct Spec {
    /// Short options that take a value: the rest of the cluster, else the next word.
    value: &'static str,
    /// Short options whose value can only be attached (`-i{}`, `-hhost`).
    optional: &'static str,
    /// Short options without a value.
    flags: &'static str,
    /// Long options that take a value (`--signal KILL`, `--signal=KILL`).
    long_value: &'static [&'static str],
    /// Long options without a value, or whose value can only follow `=`.
    long_flags: &'static [&'static str],
}

const NO_OPTIONS: Spec = Spec { value: "", optional: "", flags: "", long_value: &[], long_flags: &["help", "version"] };

/// One option seen while skipping: its letter or long name, and its value if it took one.
type Seen = (String, Option<String>);

/// Skip the options from word `i` (GRAFT-0117, review fix 207): `--` ends them,
/// short clusters are read letter by letter (`-iu HOME`, `-0n 1`, `-oL`). `None`
/// when an option is unknown or lacks its value: the command can't be found
/// reliably, so the caller treats it as opaque rather than guess.
fn parse_options(toks: &[Token], mut i: usize, spec: &Spec) -> Option<(usize, Vec<Seen>)> {
    let mut seen = Vec::new();
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if v == "--" {
            return Some((i + 1, seen));
        }
        if !v.starts_with('-') || v == "-" {
            break;
        }
        if let Some(long) = v.strip_prefix("--") {
            match long.split_once('=') {
                Some((name, value)) => {
                    if !spec.long_value.contains(&name) && !spec.long_flags.contains(&name) {
                        return None;
                    }
                    seen.push((name.to_string(), Some(value.to_string())));
                    i += 1;
                }
                None if spec.long_value.contains(&long) => {
                    seen.push((long.to_string(), Some(toks.get(i + 1)?.value.clone())));
                    i += 2;
                }
                None if spec.long_flags.contains(&long) => {
                    seen.push((long.to_string(), None));
                    i += 1;
                }
                None => return None,
            }
            continue;
        }
        let cluster = &v[1..];
        let mut next = i + 1;
        for (at, c) in cluster.char_indices() {
            let tail = &cluster[at + c.len_utf8()..];
            if spec.value.contains(c) {
                let value = if tail.is_empty() {
                    next = i + 2;
                    toks.get(i + 1)?.value.clone()
                } else {
                    tail.to_string()
                };
                seen.push((c.to_string(), Some(value)));
                break;
            }
            if spec.optional.contains(c) {
                seen.push((c.to_string(), (!tail.is_empty()).then(|| tail.to_string())));
                break;
            }
            if !spec.flags.contains(c) {
                return None;
            }
            seen.push((c.to_string(), None));
        }
        i = next;
    }
    Some((i, seen))
}

fn saw(seen: &[Seen], names: &[&str]) -> bool {
    seen.iter().any(|(n, _)| names.contains(&n.as_str()))
}

/// Prefix utilities that run the rest of their arguments as a command:
/// (name, options, positional words before the command).
const PREFIXES: &[(&str, Spec, usize)] = &[
    (
        "nice",
        // `nice -10` is an old spelling of `-n 10`.
        Spec {
            value: "n",
            optional: "",
            flags: "0123456789",
            long_value: &["adjustment"],
            long_flags: &["help", "version"],
        },
        0,
    ),
    (
        "timeout",
        Spec {
            value: "sk",
            optional: "",
            flags: "v",
            long_value: &["signal", "kill-after"],
            long_flags: &["foreground", "preserve-status", "verbose", "help", "version"],
        },
        1,
    ),
    ("nohup", NO_OPTIONS, 0),
    (
        "setsid",
        Spec {
            value: "",
            optional: "",
            flags: "cfw",
            long_value: &[],
            long_flags: &["ctty", "fork", "wait", "help", "version"],
        },
        0,
    ),
    (
        "stdbuf",
        Spec {
            value: "ioe",
            optional: "",
            flags: "",
            long_value: &["input", "output", "error"],
            long_flags: &["help", "version"],
        },
        0,
    ),
    (
        "xargs",
        Spec {
            value: "adEILnPsJRS",
            optional: "eil",
            flags: "0oprtx",
            long_value: &["arg-file", "delimiter", "max-args", "max-procs", "max-chars", "process-slot-var"],
            long_flags: &[
                "null",
                "interactive",
                "no-run-if-empty",
                "open-tty",
                "verbose",
                "exit",
                "show-limits",
                "max-lines",
                "replace",
                "eof",
                "help",
                "version",
            ],
        },
        0,
    ),
    (
        "time",
        Spec {
            value: "fo",
            optional: "",
            flags: "pavq",
            long_value: &["format", "output"],
            long_flags: &["append", "verbose", "quiet", "portability", "help", "version"],
        },
        0,
    ),
    ("command", Spec { value: "", optional: "", flags: "pvV", long_value: &[], long_flags: &[] }, 0),
    ("exec", Spec { value: "a", optional: "", flags: "cl", long_value: &[], long_flags: &[] }, 0),
    ("builtin", Spec { value: "", optional: "", flags: "", long_value: &[], long_flags: &[] }, 0),
    (
        "taskset",
        Spec {
            value: "",
            optional: "",
            flags: "acp",
            long_value: &[],
            long_flags: &["all-tasks", "cpu-list", "pid", "help", "version"],
        },
        1,
    ),
    (
        "chrt",
        Spec {
            value: "TPD",
            optional: "",
            flags: "abdfiormpRvhV",
            long_value: &["sched-runtime", "sched-period", "sched-deadline"],
            long_flags: &[
                "all-tasks",
                "batch",
                "deadline",
                "fifo",
                "idle",
                "other",
                "rr",
                "max",
                "pid",
                "reset-on-fork",
                "verbose",
                "help",
                "version",
            ],
        },
        1,
    ),
    (
        "ionice",
        Spec {
            value: "cnpPu",
            optional: "",
            flags: "t",
            long_value: &["class", "classdata", "pid", "pgid", "uid"],
            long_flags: &["ignore", "help", "version"],
        },
        0,
    ),
    (
        "sudo",
        Spec {
            value: "uagcCDprtUTR",
            // `-h` alone is help; a host must be attached (`-hhost`, `--host=host`).
            optional: "h",
            flags: "AbBEeHiKklnNPSsvV",
            long_value: &[
                "user",
                "auth-type",
                "group",
                "login-class",
                "close-from",
                "chdir",
                "prompt",
                "role",
                "type",
                "other-user",
                "command-timeout",
                "chroot",
            ],
            long_flags: &[
                "host",
                "askpass",
                "background",
                "bell",
                "preserve-env",
                "edit",
                "set-home",
                "login",
                "remove-timestamp",
                "reset-timestamp",
                "list",
                "non-interactive",
                "preserve-groups",
                "stdin",
                "shell",
                "validate",
                "help",
                "version",
            ],
        },
        0,
    ),
    ("doas", Spec { value: "uC", optional: "", flags: "nsL", long_value: &[], long_flags: &[] }, 0),
    (
        "watch",
        Spec {
            value: "nqs",
            optional: "d",
            flags: "gtbecCxpwrhv",
            long_value: &["interval", "equexit", "shotsfile"],
            long_flags: &[
                "differences",
                "chgexit",
                "no-title",
                "beep",
                "errexit",
                "color",
                "no-color",
                "exec",
                "precise",
                "no-wrap",
                "no-rerun",
                "help",
                "version",
            ],
        },
        0,
    ),
];

const ENV: Spec = Spec {
    value: "uCSP",
    optional: "",
    flags: "i0v",
    long_value: &["unset", "chdir", "split-string"],
    long_flags: &[
        "ignore-environment",
        "null",
        "debug",
        "default-signal",
        "ignore-signal",
        "block-signal",
        "list-signal-handling",
        "help",
        "version",
    ],
};

const FLOCK: Spec = Spec {
    value: "wE",
    optional: "",
    flags: "sexnouFvhV",
    long_value: &["timeout", "wait", "conflict-exit-code"],
    long_flags: &["shared", "exclusive", "nonblock", "nb", "close", "unlock", "no-fork", "verbose", "help", "version"],
};

const SCRIPT: Spec = Spec {
    // util-linux and BSD `script`; `-t` takes a value on BSD, so it is read as one.
    value: "cEIOBTmoFt",
    optional: "",
    flags: "aefqhVdkpr",
    long_value: &["command", "echo", "log-in", "log-out", "log-io", "log-timing", "logging-format", "output-limit"],
    long_flags: &["append", "return", "flush", "force", "quiet", "help", "version"],
};

/// Shell keywords and operators that start a part but run what follows.
const KEYWORDS: &[&str] = &["!", "{", "(", "then", "do", "else", "elif", "if", "while", "until", "&"];

const SHELLS: &[&str] = &[
    "sh", "bash", "rbash", "zsh", "dash", "ksh", "mksh", "oksh", "loksh", "ash", "yash", "posh", "csh", "tcsh", "fish",
    "elvish", "nu", "xonsh",
];

/// What the simple command `part` runs (see [`Unwrapped`]).
pub fn unwrap(part: &str) -> Unwrapped {
    let Some(toks) = tokens(part) else {
        return Unwrapped::Opaque;
    };
    let Some(first) = toks.first() else {
        return Unwrapped::Plain;
    };
    // Leading redirections (`2>/dev/null git push`, `>f curl x`, `</dev/null wget x`)
    // come before the command word: what follows is the command (review fix 231).
    let redirections = leading_redirections(part, &toks);
    if redirections > 0 {
        return rest_source(part, &toks, redirections);
    }
    // Function definitions run their body when called (review fix 231):
    // `function f { git push; }`, `function f() …`, `f() { git push; }`, `f () …`.
    if first.value == "function" && !part[first.start..].starts_with(['\'', '"']) {
        return function_body(part, &toks, 2);
    }
    if first.value.len() > 2 && first.value.ends_with("()") {
        return rest_source(part, &toks, 1);
    }
    if toks.get(1).is_some_and(|t| t.value == "()")
        || (toks.get(1).is_some_and(|t| t.value == "(") && toks.get(2).is_some_and(|t| t.value == ")"))
    {
        return function_body(part, &toks, 1);
    }
    // `X=1 git push`
    let assignments = toks.iter().take_while(|t| is_assignment(&t.value)).count();
    if assignments > 0 {
        return rest(part, &toks, assignments);
    }
    if KEYWORDS.contains(&first.value.as_str()) {
        return rest(part, &toks, 1);
    }
    // `(git push)`, `{git push;}` glued to the word.
    if let Some(stripped) = first.value.strip_prefix(['(', '{'])
        && !stripped.is_empty()
    {
        return Unwrapped::Payload(part[first.start + 1..].trim_end_matches([')', '}']).to_string());
    }
    // `case x in x) git push`: an arm's commands follow its pattern (review fix 232).
    if first.value == "case" {
        return match toks.iter().position(|t| t.value == "in").and_then(|k| toks.get(k + 1)) {
            Some(t) => after_paren(part, t.start),
            None => Unwrapped::Plain,
        };
    }
    // A later arm (`b) git push` after `;;`, a newline or a `|` alternative).
    if !first.value.starts_with(['(', '$']) && first.value.contains(')') {
        return after_paren(part, first.start);
    }
    // `C:\Windows\System32\cmd.exe /c …`: `tokens` reads `\` as an escape, which
    // hides a Windows path's program name; take it from the literal word when that
    // names a wrapper (review fix 233).
    let name = match program(&first.value) {
        n if is_wrapper(&n) => n,
        n => Some(program(&literal_first(&part[first.start..]))).filter(|l| is_wrapper(l)).unwrap_or(n),
    };
    if let Some((_, spec, positionals)) = PREFIXES.iter().find(|(n, _, _)| *n == name) {
        let Some((mut i, seen)) = parse_options(&toks, 1, spec) else {
            return Unwrapped::Opaque;
        };
        for _ in 0..*positionals {
            // `chrt -m` has no priority: only skip a number there.
            if name == "chrt" && !toks.get(i).is_some_and(|t| t.value.parse::<i64>().is_ok()) {
                break;
            }
            i += 1;
        }
        if name == "sudo" {
            i += toks.iter().skip(i).take_while(|t| is_assignment(&t.value)).count();
        }
        let run = rest(part, &toks, i);
        // `sudo -s`, `sudo -i`, `doas -s` with no command start a shell that reads stdin.
        let shell = match name.as_str() {
            "sudo" => saw(&seen, &["s", "i", "shell", "login"]),
            "doas" => saw(&seen, &["s"]),
            _ => false,
        };
        if shell && run == Unwrapped::Plain {
            return Unwrapped::Opaque;
        }
        // `watch` hands its words to `sh -c`.
        return if name == "watch" { script(run) } else { run };
    }
    match name.as_str() {
        "env" => unwrap_env(part, &toks),
        "trap" => unwrap_trap(&toks),
        "eval" => {
            let words: Vec<&str> = toks[1..].iter().map(|t| t.value.as_str()).collect();
            if words.is_empty() { Unwrapped::Plain } else { Unwrapped::Script(words.join(" ")) }
        }
        // `busybox sh -c …`, `toybox env …`: the applet is the command.
        "busybox" | "toybox" => rest(part, &toks, 1),
        "coproc" => unwrap_coproc(part, &toks),
        "flock" => unwrap_flock(part, &toks),
        "script" => unwrap_script(part, &toks),
        "su" => code_options(&toks, &["c", "C"], &["command", "session-command"]),
        "cmd" => script(unwrap_cmd(part, &toks)),
        "pwsh" | "powershell" => script(unwrap_powershell(&toks)),
        "fish" => code_options(&toks, &["c", "C"], &["command", "init-command"]),
        n if SHELLS.contains(&n) => script(unwrap_shell(&toks)),
        _ => Unwrapped::Plain,
    }
}

/// The source from token `i` on (quotes kept), or `Plain` when there is none.
fn rest_source(part: &str, toks: &[Token], i: usize) -> Unwrapped {
    match toks.get(i) {
        Some(t) => Unwrapped::Payload(part[t.start..].to_string()),
        None => Unwrapped::Plain,
    }
}

/// The body of a function definition whose name ends before token `i`: an
/// optional `()` (or `( )`) is skipped, the rest is the payload.
fn function_body(part: &str, toks: &[Token], mut i: usize) -> Unwrapped {
    match toks.get(i).map(|t| t.value.as_str()) {
        Some("()") => i += 1,
        Some("(") if toks.get(i + 1).is_some_and(|t| t.value == ")") => i += 2,
        _ => {}
    }
    rest_source(part, toks, i)
}

/// What follows the first `)` at or after byte `from` (a `case` pattern's end).
fn after_paren(part: &str, from: usize) -> Unwrapped {
    match part[from..].find(')') {
        Some(p) => {
            let body = part[from + p + 1..].trim();
            if body.is_empty() { Unwrapped::Plain } else { Unwrapped::Payload(body.to_string()) }
        }
        None => Unwrapped::Plain,
    }
}

/// Length in bytes of the redirection operator `raw` starts with (`>`, `2>>`,
/// `&>`, `<&`, `>|`, `<<<`, `{fd}>` …), or 0. Process substitution (`<(`, `>(`)
/// is not a redirection.
fn redirection_op(raw: &str) -> usize {
    let b = raw.as_bytes();
    let mut i = 0;
    if b.first() == Some(&b'{') {
        // `{fd}>file`: bash allocates a descriptor named fd.
        let Some(close) = raw.find('}') else { return 0 };
        let name = &raw[1..close];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return 0;
        }
        i = close + 1;
    } else if b.first() == Some(&b'&') {
        // `&>f`, `&>>f`
        if b.get(1) != Some(&b'>') {
            return 0;
        }
        i = if b.get(2) == Some(&b'>') { 3 } else { 2 };
        return if b.get(i) == Some(&b'(') { 0 } else { i };
    } else {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    let Some(&op) = b.get(i).filter(|c| matches!(c, b'<' | b'>')) else {
        return 0;
    };
    i += 1;
    match (op, b.get(i)) {
        (b'>', Some(b'>' | b'|' | b'&')) => i += 1,
        (b'<', Some(b'<')) => {
            i += 1;
            if matches!(b.get(i), Some(b'<' | b'-')) {
                i += 1;
            }
        }
        (b'<', Some(b'&' | b'>')) => i += 1,
        _ => {}
    }
    if b.get(i) == Some(&b'(') { 0 } else { i }
}

/// How many tokens at the start of `part` are redirections and their targets.
fn leading_redirections(part: &str, toks: &[Token]) -> usize {
    let mut i = 0;
    while let Some(t) = toks.get(i) {
        let raw = &part[t.start..];
        let n = redirection_op(raw);
        if n == 0 {
            break;
        }
        // `2>/dev/null` carries its target; `2> /dev/null` takes the next word.
        let attached = raw[n..].starts_with(|c: char| !c.is_whitespace());
        i += if attached { 1 } else { 2 };
    }
    i.min(toks.len())
}

/// Whether [`unwrap`] reads `name` as a command that runs another command.
fn is_wrapper(name: &str) -> bool {
    PREFIXES.iter().any(|(n, _, _)| *n == name)
        || SHELLS.contains(&name)
        || ["env", "eval", "trap", "busybox", "toybox", "coproc", "flock", "script", "su", "cmd", "pwsh", "powershell"]
            .contains(&name)
}

/// `trap 'git push' EXIT` evaluates its first operand like `eval` when the signal
/// arrives (review fix 251). `trap`, `trap -l`/`-p`, `trap - INT`, `trap INT` and
/// `trap 0 1` (all conditions) run nothing; an unknown option is opaque.
fn unwrap_trap(toks: &[Token]) -> Unwrapped {
    let mut i = 1;
    match toks.get(i).map(|t| t.value.as_str()) {
        Some("--") => i += 1,
        Some("-l" | "-p" | "-lp" | "-pl") => return Unwrapped::Plain,
        Some(v) if v.len() > 1 && v.starts_with('-') => return Unwrapped::Opaque,
        _ => {}
    }
    match toks.get(i) {
        Some(t) if t.value == "-" || i + 1 == toks.len() || t.value.chars().all(|c| c.is_ascii_digit()) => {
            Unwrapped::Plain
        }
        Some(t) => Unwrapped::Script(t.value.clone()),
        None => Unwrapped::Plain,
    }
}

/// A code-evaluating wrapper's payload is a script.
fn script(u: Unwrapped) -> Unwrapped {
    match u {
        Unwrapped::Payload(p) => Unwrapped::Script(p),
        other => other,
    }
}

fn unwrap_env(part: &str, toks: &[Token]) -> Unwrapped {
    let Some((mut i, seen)) = parse_options(toks, 1, &ENV) else {
        return Unwrapped::Opaque;
    };
    // `env -S 'git push'`: the string is itself a command line.
    if let Some((_, Some(cmd))) = seen.iter().find(|(n, _)| n == "S" || n == "split-string") {
        return match rest(part, toks, i) {
            Unwrapped::Payload(tail) => Unwrapped::Payload(format!("{cmd} {tail}")),
            _ => Unwrapped::Payload(cmd.clone()),
        };
    }
    if toks.get(i).is_some_and(|t| t.value == "-") {
        i += 1;
    }
    i += toks.iter().skip(i).take_while(|t| is_assignment(&t.value)).count();
    rest(part, toks, i)
}

/// `coproc git push`, `coproc NAME { git push; }`.
fn unwrap_coproc(part: &str, toks: &[Token]) -> Unwrapped {
    let compound =
        |t: &Token| KEYWORDS.contains(&t.value.as_str()) || t.value.starts_with(['{', '(']) || t.value == "for";
    let named = toks.get(1).is_some_and(|t| !compound(t)) && toks.get(2).is_some_and(compound);
    rest(part, toks, if named { 2 } else { 1 })
}

/// `flock FILE CMD…`, `flock FILE -c CMD`; `flock FD` runs nothing.
fn unwrap_flock(part: &str, toks: &[Token]) -> Unwrapped {
    let Some((i, seen)) = parse_options(toks, 1, &FLOCK) else {
        return Unwrapped::Opaque;
    };
    if saw(&seen, &["c", "command"]) {
        // `-c` before the lock file: not a form we read reliably.
        return Unwrapped::Opaque;
    }
    match toks.get(i + 1).map(|t| t.value.as_str()) {
        Some("-c" | "--command") => match toks.get(i + 2) {
            Some(t) => Unwrapped::Script(t.value.clone()),
            None => Unwrapped::Opaque,
        },
        Some(v) if v.starts_with("--command=") => Unwrapped::Script(v["--command=".len()..].to_string()),
        _ => rest(part, toks, i + 1),
    }
}

/// `script -c CMD` (util-linux) or `script FILE CMD…` (BSD); without a command it
/// starts an interactive shell, which reads its commands from stdin.
fn unwrap_script(part: &str, toks: &[Token]) -> Unwrapped {
    let Some((i, seen)) = parse_options(toks, 1, &SCRIPT) else {
        return Unwrapped::Opaque;
    };
    if let Some((_, Some(cmd))) = seen.iter().find(|(n, _)| n == "c" || n == "command") {
        return Unwrapped::Script(cmd.clone());
    }
    match rest(part, toks, i + 1) {
        Unwrapped::Plain => Unwrapped::Opaque,
        run => run,
    }
}

/// Shells whose options may come in any order (`fish`, `su`): every value of a
/// code option anywhere in the line is a script; without one, the shell reads a
/// script file or stdin and is opaque.
fn code_options(toks: &[Token], short: &[&str], long: &[&str]) -> Unwrapped {
    if toks.len() == 2 && matches!(toks[1].value.as_str(), "--help" | "--version" | "-h" | "-v" | "-V") {
        return Unwrapped::Plain;
    }
    let mut code = Vec::new();
    let mut i = 1;
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        i += 1;
        if let Some(l) = v.strip_prefix("--") {
            match l.split_once('=') {
                Some((name, value)) if long.contains(&name) => code.push(value.to_string()),
                None if long.contains(&l) => match toks.get(i) {
                    Some(next) => code.push(next.value.clone()),
                    None => return Unwrapped::Opaque,
                },
                _ => {}
            }
        } else if let Some(cluster) = v.strip_prefix('-') {
            // A code letter anywhere in a cluster: its value is the rest, else the next word.
            if let Some(at) = cluster.find(|c: char| short.iter().any(|s| s.starts_with(c))) {
                let tail = &cluster[at + 1..];
                if !tail.is_empty() {
                    code.push(tail.to_string());
                } else {
                    match toks.get(i) {
                        Some(next) => code.push(next.value.clone()),
                        None => return Unwrapped::Opaque,
                    }
                }
            }
        }
    }
    if code.is_empty() { Unwrapped::Opaque } else { Unwrapped::Script(code.join("\n")) }
}

/// `sh -c CMD`. Without `-c` a shell runs a script file or reads stdin (`echo … | sh`,
/// `sh <<< …`, a here-doc): code we can't see, so opaque (review fix 206). A script
/// file is opaque too, even though `./script.sh` (run directly) is not.
fn unwrap_shell(toks: &[Token]) -> Unwrapped {
    let mut i = 1;
    let mut command = false;
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if v == "--" || v == "-" {
            i += 1;
            break;
        }
        if let Some(cmd) = v.strip_prefix("--command=") {
            return Unwrapped::Payload(cmd.to_string());
        }
        if matches!(v, "--version" | "--help") && toks.len() == 2 {
            return Unwrapped::Plain;
        }
        if v == "--command" {
            command = true;
        } else if v.starts_with("--") {
            if matches!(v, "--rcfile" | "--init-file") {
                i += 1;
            }
        } else if let Some(cluster) = v.strip_prefix(['-', '+']) {
            // `-o NAME` / `-O NAME` take a word each, also inside a cluster (`-euo pipefail`).
            i += cluster.chars().filter(|c| matches!(c, 'o' | 'O')).count();
            if v.starts_with('-') && cluster.contains('c') {
                command = true;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !command {
        return Unwrapped::Opaque;
    }
    match toks.get(i) {
        Some(t) => Unwrapped::Payload(t.value.clone()),
        None => Unwrapped::Opaque,
    }
}

/// `cmd /c …`; without `/c`, `/k` or `/r` cmd reads its commands from stdin.
fn unwrap_cmd(part: &str, toks: &[Token]) -> Unwrapped {
    for (i, t) in toks.iter().enumerate().skip(1) {
        let v = t.value.to_ascii_lowercase();
        if v == "/?" {
            return Unwrapped::Plain;
        }
        if !v.starts_with('/') {
            return Unwrapped::Opaque;
        }
        if matches!(v.as_str(), "/c" | "/k" | "/r") {
            return rest(part, toks, i + 1);
        }
        if v.starts_with("/c") || v.starts_with("/k") || v.starts_with("/r") {
            // `/cgit push`: cmd takes the rest of the line.
            let tail = part[t.start + 2..].trim();
            return Unwrapped::Payload(tail.trim_matches('"').to_string());
        }
    }
    Unwrapped::Opaque
}

fn unwrap_powershell(toks: &[Token]) -> Unwrapped {
    // PowerShell accepts any unambiguous prefix of a parameter name.
    let prefix_of = |n: &str, full: &str, min: usize| n.len() >= min && full.starts_with(n);
    const WITH_VALUE: &[(&str, &[&str])] = &[
        ("executionpolicy", &["ep", "ex"]),
        ("windowstyle", &["w"]),
        ("workingdirectory", &["wd"]),
        ("configurationname", &["config"]),
        ("configurationfile", &[]),
        ("outputformat", &["o", "of"]),
        ("inputformat", &["if", "in"]),
        ("version", &["v"]),
        ("psconsolefile", &[]),
        ("settingsfile", &["settings"]),
        ("custompipename", &[]),
    ];
    let mut i = 1;
    let mut command = false;
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if !(v.starts_with('-') || v.starts_with('/')) || v == "-" {
            break;
        }
        let n = v.trim_start_matches(['-', '/']).to_ascii_lowercase();
        let n = n.split(':').next().unwrap_or("").to_string();
        if n == "e" || n == "ec" || prefix_of(&n, "encodedcommand", 2) || prefix_of(&n, "encodedarguments", 8) {
            return Unwrapped::Opaque;
        }
        if n == "c" || n == "cwa" || prefix_of(&n, "commandwithargs", 2) {
            command = true;
            i += 1;
            break;
        }
        if n == "f" || prefix_of(&n, "file", 2) {
            // A script file (or `-File -`, stdin): code we can't see (review fix 206).
            return Unwrapped::Opaque;
        }
        if toks.len() == 2 && matches!(n.as_str(), "?" | "h" | "help" | "v" | "version") {
            return Unwrapped::Plain;
        }
        let takes_value =
            WITH_VALUE.iter().any(|(full, aliases)| aliases.contains(&n.as_str()) || prefix_of(&n, full, 3));
        i += if takes_value { 2 } else { 1 };
    }
    let words: Vec<&str> = toks.iter().skip(i).map(|t| t.value.as_str()).collect();
    if !command || words.is_empty() || words == ["-"] {
        // Commands from stdin (`… | pwsh`, `-Command -`), or a script file run by
        // position (`pwsh x.ps1`): code we can't see (review fix 206).
        return Unwrapped::Opaque;
    }
    // Script blocks and the call operator: `& { git push }` → `& ; git push ;`.
    Unwrapped::Payload(words.join(" ").replace(['{', '}'], ";"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(s: &str) -> Unwrapped {
        Unwrapped::Payload(s.into())
    }

    fn script(s: &str) -> Unwrapped {
        Unwrapped::Script(s.into())
    }

    #[test]
    fn unwraps_payloads() {
        // GRAFT-0117
        for (cmd, want) in [
            ("timeout 60 git push", payload("git push")),
            ("timeout -s KILL 60 git push", payload("git push")),
            ("env X=1 git push", payload("git push")),
            ("env -i -u HOME X=1 git push", payload("git push")),
            ("env -S 'git push'", payload("git push")),
            ("X=1 Y=2 git push", payload("git push")),
            ("nice -n 5 git push", payload("git push")),
            ("stdbuf -o L git push", payload("git push")),
            ("sudo -u bob git push", payload("git push")),
            ("xargs -I {} git push {}", payload("git push {}")),
            ("bash -c \"git push\"", script("git push")),
            ("bash -lc 'a && b'", script("a && b")),
            ("eval git push", script("git push")),
            ("cmd /c git push", script("git push")),
            ("cmd.exe /S /C \"git push\"", script("git push")),
            ("pwsh -NoProfile -ExecutionPolicy Bypass -Command git push", script("git push")),
            ("pwsh -c \"& { git push }\"", script("& ; git push ;")),
            ("chrt -r 10 git push", payload("git push")),
            ("chrt -m", Unwrapped::Plain),
            ("then git push", payload("git push")),
            ("(git push)", payload("git push")),
            // Review fix 231: leading redirections and function definitions.
            ("2>/dev/null git push", payload("git push")),
            (">/tmp/x git push", payload("git push")),
            ("2> /dev/null git push", payload("git push")),
            ("</dev/null 2>&1 git push", payload("git push")),
            ("&>>log git push", payload("git push")),
            ("<<<x git push", payload("git push")),
            ("{fd}>log git push", payload("git push")),
            ("function f { git push", payload("{ git push")),
            ("function f() { git push", payload("{ git push")),
            ("f() { git push", payload("{ git push")),
            ("f ( ) { git push", payload("{ git push")),
            // Review fix 232: `case` arms.
            ("case x in x) git push", payload("git push")),
            ("case \"$v\" in a|x) git push", payload("git push")),
            ("b) git push", payload("git push")),
            ("x)git push", payload("git push")),
            ("case x in", Unwrapped::Plain),
            // Review fix 233: a Windows path to the wrapper.
            ("C:\\Windows\\System32\\cmd.exe /c git push", script("git push")),
        ] {
            assert_eq!(unwrap(cmd), want, "{cmd}");
        }
        for cmd in ["git push", "env", "xargs", "sudo -v", "bash --version", "pwsh -?", "cmd /?", "flock 9", "busybox"]
        {
            assert_eq!(unwrap(cmd), Unwrapped::Plain, "{cmd}");
        }
        for cmd in ["pwsh -EncodedCommand ZwBpAHQA", "powershell -enc ZwBp", "bash -c", "sh -c 'unterminated"] {
            assert_eq!(unwrap(cmd), Unwrapped::Opaque, "{cmd}");
        }
    }

    #[test]
    fn shells_without_a_command_string_are_opaque() {
        // Review fix 206 (GRAFT-0117): stdin or a script file is code we can't see.
        for cmd in [
            "sh",
            "bash -s",
            "sh <<< 'git push'",
            "bash -euo pipefail",
            "bash script.sh",
            "zsh -f x.zsh",
            "fish",
            "fish x.fish",
            "pwsh",
            "pwsh x.ps1",
            "pwsh -File x.ps1",
            "pwsh -Command -",
            "powershell -NoProfile",
            "cmd",
            "cmd /q",
            "sudo -i",
            "sudo -s",
            "doas -s",
            "su",
            "su - root",
            "script -q /dev/null",
        ] {
            assert_eq!(unwrap(cmd), Unwrapped::Opaque, "{cmd}");
        }
        assert_eq!(unwrap("bash -euo pipefail -c 'git push'"), script("git push"));
        assert_eq!(unwrap("sudo -s git push"), payload("git push"));
    }

    #[test]
    fn more_wrappers_are_unwrapped() {
        // Review fix 206 (GRAFT-0117)
        for (cmd, want) in [
            ("busybox sh -c 'git push'", payload("sh -c 'git push'")),
            ("toybox env git push", payload("env git push")),
            ("script -qc 'git push' /dev/null", script("git push")),
            ("script --command='git push'", script("git push")),
            ("script -q /dev/null git push", payload("git push")),
            ("flock /tmp/l git push", payload("git push")),
            ("flock -w 5 /tmp/l -c 'git push'", script("git push")),
            ("watch git push", script("git push")),
            ("watch -n1 -d 'git push'", script("git push")),
            ("coproc git push", payload("git push")),
            ("coproc P { git push; }", payload("{ git push; }")),
            ("su -c 'git push'", script("git push")),
            ("su root -c 'git push'", script("git push")),
            ("fish -C 'git push' -c 'echo'", script("git push\necho")),
        ] {
            assert_eq!(unwrap(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn option_clusters_are_read_letter_by_letter() {
        // Review fix 207 (GRAFT-0117)
        for (cmd, want) in [
            ("env -iu HOME git push", payload("git push")),
            ("env -iS 'git push'", payload("git push")),
            ("xargs -0n 1 git push", payload("git push")),
            ("xargs -0n1 git push", payload("git push")),
            ("xargs -i git push {}", payload("git push {}")),
            ("sudo -nu root git push", payload("git push")),
            ("sudo -nuroot git push", payload("git push")),
            ("sudo -n git status", payload("git status")),
            ("timeout -sKILL 5 git push", payload("git push")),
            ("timeout -vk 1 5 git push", payload("git push")),
            ("stdbuf -oL -eL git push", payload("git push")),
            ("nice -n5 git push", payload("git push")),
            ("ionice -c3 git push", payload("git push")),
            ("env --chdir=/ git push", payload("git push")),
            ("doas -nu root git push", payload("git push")),
        ] {
            assert_eq!(unwrap(cmd), want, "{cmd}");
        }
        // Unknown options: where the command starts is a guess, so don't guess.
        for cmd in ["env -Z git push", "sudo -Q git push", "xargs -y git push", "timeout --bogus 5 git push", "nice -n"]
        {
            assert_eq!(unwrap(cmd), Unwrapped::Opaque, "{cmd}");
        }
    }

    #[test]
    fn git_calls_are_read_past_global_options() {
        // Review fix 263, SPEC-0006 AC51-AC53.
        let plain = |s: &str| git_call(s).and_then(|c| c.plain);
        assert_eq!(plain("git -c a=b -C 'my dir' --no-pager push -f").as_deref(), Some("git push -f"));
        assert_eq!(plain("git --git-dir=.git --work-tree . status").as_deref(), Some("git status"));
        assert_eq!(plain("git --exec-path push").as_deref(), Some("git push"), "bare --exec-path takes no value");
        assert_eq!(plain("git -C").as_deref(), Some("git"));
        assert_eq!(plain("git push"), None, "no global options");
        assert!(git_call("gitk -C . push").is_none());
        assert!(git_call("echo git -C . push").is_none());
        let c = git_call("git --frob x push").unwrap();
        assert_eq!(c.unknown, vec!["git x push", "git push", "git"]);
        let c = git_call("git -c alias.p=push -c alias.q='!sh x' --config-env=core.pager=P -c user.name=n p").unwrap();
        assert_eq!(c.aliases, vec!["git push"]);
        assert_eq!(c.programs, vec![Some("push".to_string()), Some("sh x".to_string()), None]);
        for key in [
            "alias.x",
            "core.pager",
            "pager.log",
            "core.sshCommand",
            "diff.x.textconv",
            "filter.a.clean",
            "gpg.program",
            // Review fix 270, SPEC-0006 AC59.
            "init.templateDir",
            "core.gitProxy",
            "uploadpack.packObjectsHook",
            "remote.origin.uploadpack",
            "remote.origin.receivepack",
            "url.ext::sh.insteadOf",
            "merge.x.driver",
            "diff.external",
            "diff.x.command",
            "difftool.x.cmd",
            "mergetool.x.cmd",
            "core.askPass",
            "sendemail.smtpServer",
            "includeIf.gitdir:x.path",
        ] {
            assert!(git_key_runs_programs(key, Some("x")), "{key}");
        }
        assert!(git_key_runs_programs("protocol.ext.allow", Some("always")));
        assert!(git_key_runs_programs("protocol.allow", None));
        assert!(!git_key_runs_programs("protocol.ext.allow", Some("never")));
        assert!(git_key_runs_programs("submodule.x.update", Some("!sh x")));
        assert!(!git_key_runs_programs("submodule.x.update", Some("rebase")));
        for key in [
            "user.name",
            "color.ui",
            "core.autocrlf",
            "init.defaultBranch",
            // Review fix 270: harmless keys the old prefixes caught.
            "core.quotepath",
            "diff.renames",
            "diff.noprefix",
            "protocol.version",
            "remote.origin.url",
            "merge.conflictstyle",
            "submodule.recurse",
            "http.proxy",
            "core.excludesFile",
            "commit.template",
        ] {
            assert!(!git_key_runs_programs(key, Some("x")), "{key}");
        }
    }

    #[test]
    fn splits_outside_quotes_only() {
        assert_eq!(split_quoted("a 'b;c' && d | e"), vec!["a 'b;c'", "d", "e"]);
        assert_eq!(split_quoted("bash -c \"x; y\"; z"), vec!["bash -c \"x; y\"", "z"]);
        // Review fix 206: a lone `&` separates; redirections and quoted `&` don't.
        assert_eq!(split_quoted("true & git push &"), vec!["true", "git push"]);
        assert_eq!(split_quoted("a 2>&1 && b &> f |& c <&3 'x & y'"), vec!["a 2>&1", "b &> f", "c <&3 'x & y'"]);
    }
}

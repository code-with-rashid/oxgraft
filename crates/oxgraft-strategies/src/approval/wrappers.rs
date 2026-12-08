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
        while let Some(&(_, c)) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            chars.next();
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
                    Some((_, ch)) => value.push(ch),
                    None => value.push('\\'),
                },
                _ => value.push(c),
            }
        }
        out.push(Token { start, value });
    }
    Some(out)
}

/// Split a command line into simple commands on `;`, newlines, `&&`, `||` and `|`,
/// honouring quotes (unlike [`super::split_command`], which splits more eagerly).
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

/// `/usr/bin/env` → `env`; `CMD.EXE` → `cmd`; `C:\x\pwsh.exe` → `pwsh`.
fn program(word: &str) -> String {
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

/// The source from token `i` on, or `Plain` when there is none.
fn rest(part: &str, toks: &[Token], i: usize) -> Unwrapped {
    match toks.get(i) {
        None => Unwrapped::Plain,
        // A lone quoted word (`cmd /c "git push"`) is the command line itself.
        Some(t) if i + 1 == toks.len() => Unwrapped::Payload(t.value.clone()),
        Some(t) => Unwrapped::Payload(part[t.start..].to_string()),
    }
}

/// Skip options from `i`: `--` ends them; words in `with_value` take the next word.
fn skip_options(toks: &[Token], mut i: usize, with_value: &[&str]) -> usize {
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if v == "--" {
            return i + 1;
        }
        if !v.starts_with('-') || v == "-" {
            break;
        }
        i += if with_value.contains(&v) { 2 } else { 1 };
    }
    i
}

/// Prefix utilities that run the rest of their arguments as a command:
/// (name, options that take a separate value, positional words before the command).
const PREFIXES: &[(&str, &[&str], usize)] = &[
    ("nice", &["-n", "--adjustment"], 0),
    ("timeout", &["-s", "--signal", "-k", "--kill-after"], 1),
    ("nohup", &[], 0),
    ("setsid", &[], 0),
    ("stdbuf", &["-i", "-o", "-e", "--input", "--output", "--error"], 0),
    (
        "xargs",
        &[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "-I",
            "-L",
            "-n",
            "--max-args",
            "-P",
            "--max-procs",
            "-s",
            "--max-chars",
            "--process-slot-var",
        ],
        0,
    ),
    ("time", &["-f", "--format", "-o", "--output"], 0),
    ("command", &[], 0),
    ("exec", &["-a"], 0),
    ("builtin", &[], 0),
    ("taskset", &[], 1),
    ("chrt", &["-T", "--sched-runtime", "-P", "--sched-period", "-D", "--sched-deadline"], 1),
    ("ionice", &["-c", "--class", "-n", "--classdata", "-p", "--pid", "-P", "--pgid", "-u", "--uid"], 0),
    (
        "sudo",
        &[
            "-u",
            "--user",
            "-g",
            "--group",
            "-C",
            "--close-from",
            "-D",
            "--chdir",
            "-p",
            "--prompt",
            "-r",
            "--role",
            "-t",
            "--type",
            "-U",
            "--other-user",
            "-T",
            "--command-timeout",
            "-R",
            "--chroot",
            "-h",
            "--host",
        ],
        0,
    ),
    ("doas", &["-u", "-C"], 0),
];

/// Shell keywords and operators that start a part but run what follows.
const KEYWORDS: &[&str] = &["!", "{", "(", "then", "do", "else", "elif", "if", "while", "until", "&"];

const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish"];

/// What the simple command `part` runs (see [`Unwrapped`]).
pub fn unwrap(part: &str) -> Unwrapped {
    let Some(toks) = tokens(part) else {
        return Unwrapped::Opaque;
    };
    let Some(first) = toks.first() else {
        return Unwrapped::Plain;
    };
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
    let name = program(&first.value);
    if let Some((_, with_value, positionals)) = PREFIXES.iter().find(|(n, _, _)| *n == name) {
        let mut i = skip_options(&toks, 1, with_value);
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
        return rest(part, &toks, i);
    }
    match name.as_str() {
        "env" => unwrap_env(part, &toks),
        "eval" => {
            let words: Vec<&str> = toks[1..].iter().map(|t| t.value.as_str()).collect();
            if words.is_empty() { Unwrapped::Plain } else { Unwrapped::Script(words.join(" ")) }
        }
        "cmd" => script(unwrap_cmd(part, &toks)),
        "pwsh" | "powershell" => script(unwrap_powershell(&toks)),
        n if SHELLS.contains(&n) => script(unwrap_shell(&toks)),
        _ => Unwrapped::Plain,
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
    let mut i = 1;
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if v == "--" {
            i += 1;
            break;
        }
        // `env -S 'git push'`: the string is itself a command line.
        let split = match v {
            "-S" | "--split-string" => Some(toks.get(i + 1).map(|t| (t.value.clone(), i + 2))),
            _ if v.starts_with("--split-string=") => Some(Some((v["--split-string=".len()..].to_string(), i + 1))),
            _ if v.starts_with("-S") => Some(Some((v[2..].to_string(), i + 1))),
            _ => None,
        };
        if let Some(found) = split {
            let Some((cmd, next)) = found else { return Unwrapped::Opaque };
            return match rest(part, toks, next) {
                Unwrapped::Payload(tail) => Unwrapped::Payload(format!("{cmd} {tail}")),
                _ => Unwrapped::Payload(cmd),
            };
        }
        if !v.starts_with('-') || v == "-" {
            break;
        }
        i += if matches!(v, "-u" | "--unset" | "-C" | "--chdir") { 2 } else { 1 };
    }
    if toks.get(i).is_some_and(|t| t.value == "-") {
        i += 1;
    }
    i += toks.iter().skip(i).take_while(|t| is_assignment(&t.value)).count();
    rest(part, toks, i)
}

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
        if v == "--command" {
            command = true;
        } else if v.starts_with("--") {
            if matches!(v, "--rcfile" | "--init-file") {
                i += 1;
            }
        } else if v.starts_with('-') || v.starts_with('+') {
            if matches!(v, "-o" | "+o" | "-O" | "+O") {
                i += 1;
            } else if v.starts_with('-') && v.contains('c') {
                command = true;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !command {
        // `bash script.sh` runs a file, like any other program.
        return Unwrapped::Plain;
    }
    match toks.get(i) {
        Some(t) => Unwrapped::Payload(t.value.clone()),
        None => Unwrapped::Opaque,
    }
}

fn unwrap_cmd(part: &str, toks: &[Token]) -> Unwrapped {
    for (i, t) in toks.iter().enumerate().skip(1) {
        let v = t.value.to_ascii_lowercase();
        if !v.starts_with('/') {
            return Unwrapped::Plain;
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
    Unwrapped::Plain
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
            // A script file runs like any other program.
            return Unwrapped::Plain;
        }
        let takes_value =
            WITH_VALUE.iter().any(|(full, aliases)| aliases.contains(&n.as_str()) || prefix_of(&n, full, 3));
        i += if takes_value { 2 } else { 1 };
    }
    let words: Vec<&str> = toks.iter().skip(i).map(|t| t.value.as_str()).collect();
    if words.is_empty() || words == ["-"] {
        // Nothing, or the script comes from stdin.
        return if command { Unwrapped::Opaque } else { Unwrapped::Plain };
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
        ] {
            assert_eq!(unwrap(cmd), want, "{cmd}");
        }
        for cmd in ["git push", "env", "xargs", "bash script.sh", "pwsh -File x.ps1", "cmd", "sudo -i"] {
            assert_eq!(unwrap(cmd), Unwrapped::Plain, "{cmd}");
        }
        for cmd in ["pwsh -EncodedCommand ZwBpAHQA", "powershell -enc ZwBp", "bash -c", "sh -c 'unterminated"] {
            assert_eq!(unwrap(cmd), Unwrapped::Opaque, "{cmd}");
        }
    }

    #[test]
    fn splits_outside_quotes_only() {
        assert_eq!(split_quoted("a 'b;c' && d | e"), vec!["a 'b;c'", "d", "e"]);
        assert_eq!(split_quoted("bash -c \"x; y\"; z"), vec!["bash -c \"x; y\"", "z"]);
    }
}

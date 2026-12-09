//! What a hook command runs, read from its text (SPEC-0005 AC113,
//! AC120-AC122): the files [`crate::hooks::Pins`] records so that a script
//! the sandboxed model rewrote is not run outside the sandbox.
//!
//! The command is split into shell words as `sh` does (quotes, escapes,
//! `$VAR` and `${VAR}` with the values the hook will see, `~`, comments,
//! here-documents), then read command by command: reserved words (`if`,
//! `then`, `do`, `{`, `!`, …), `VAR=value` words, wrapper programs and their
//! options (`env`, `exec`, `command`, `nohup`, `nice`, `time`, `timeout`,
//! `xargs`, `sudo`, `stdbuf`, …), a leading `cd <dir>`, the program (a path,
//! or a bare name looked up on `PATH`) and, for an interpreter, its options
//! and the script it runs (or the file or here-document fed to it on stdin,
//! or the command string of `sh -c`, read the same way). What can't be read
//! for sure where the hook could run a file (a command substitution, a
//! variable the command sets in a way that can't be followed, a glob, an
//! unknown `cd`, a script on stdin that is not a file, a process
//! substitution) is reported as unreadable instead of guessed. `trap`, `find
//! -exec`, `coproc` and `function` bodies are commands too; variables that
//! make a program load a file (`BASH_ENV`, `LD_PRELOAD`, `NODE_OPTIONS`, …)
//! are read as such; and the paths given to a program the scan doesn't know
//! are kept apart, for strict hooks (SPEC-0005 AC128-AC132).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What the scan needs to know about how the hook will run.
pub struct ScanEnv<'a> {
    /// Where the hook starts.
    pub start: &'a Path,
    /// The value of `OXGRAFT_WORKSPACE` the hook gets.
    pub workspace: &'a Path,
    /// The `PATH` the hook gets; `None` when it has none (the shell's
    /// default then, outside any workspace). On Windows it is in Windows
    /// form (`C:\bin;D:\x`), as the process environment holds it; the scan
    /// reads it as Git Bash shows it to the hook (`/c/bin:/d/x`).
    pub path: Option<String>,
    /// Another variable the hook inherits: `Some(None)` when unset (it then
    /// expands to nothing), `None` when its value at run time can't be known
    /// now (a secret-looking variable a writing subagent's hooks don't get).
    pub lookup: &'a dyn Fn(&str) -> Option<Option<String>>,
}

impl std::fmt::Debug for ScanEnv<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScanEnv")
            .field("start", &self.start)
            .field("workspace", &self.workspace)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// The files a hook command runs, and what could not be read.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HookFiles {
    /// Files the command runs, as the shell would open them (not resolved).
    /// A bare program adds every `PATH` place it could be found in, up to
    /// the first that holds it, so a program added earlier on `PATH` counts.
    pub files: Vec<PathBuf>,
    /// Why some file it could run can't be named.
    pub unreadable: Vec<String>,
    /// Paths given to a program the scan doesn't know (`uv run ./x.py`,
    /// `npx ./x.js`), with the program: it may run them. Where hooks are
    /// strict, one the agent can write makes the hook unreadable
    /// (SPEC-0005 AC132).
    pub args: Vec<Given>,
    /// Why a path given to such a program can't be named: unreadable only
    /// where hooks are strict (AC132).
    pub strict_unreadable: Vec<String>,
}

/// A path given to a program the scan doesn't know (SPEC-0005 AC132).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    /// The path, as the program would open it.
    pub path: PathBuf,
    /// The program, as the command names it.
    pub program: String,
    /// The program's own file when the command names it by path (`./x.sh`),
    /// from each place it may run: a pinned script decides what it does
    /// with its arguments, as an interpreter's script does.
    pub program_files: Vec<PathBuf>,
}

/// Variables Oxgraft sets for every hook that never name a file the
/// workspace holds (the `_FILE` ones are Oxgraft's private temporary files).
const OPAQUE_VARS: &[&str] = &[
    "OXGRAFT_HOOK_EVENT",
    "OXGRAFT_TOOL",
    "OXGRAFT_TOOL_INPUT",
    "OXGRAFT_TOOL_OUTPUT",
    "OXGRAFT_PROMPT",
    "OXGRAFT_FINAL_MESSAGE",
    "OXGRAFT_TOOL_INPUT_FILE",
    "OXGRAFT_TOOL_OUTPUT_FILE",
    "OXGRAFT_PROMPT_FILE",
    "OXGRAFT_FINAL_MESSAGE_FILE",
];

/// Read `command` (see the module documentation).
pub fn scan(command: &str, env: &ScanEnv<'_>) -> HookFiles {
    let mut s = Scanner {
        env,
        out: HookFiles::default(),
        vars: HashMap::new(),
        tainted: false,
        path: match &env.path {
            None => Search::Unset,
            Some(p) if cfg!(windows) => windows_path_to_msys(p).map_or(Search::Unknown, Search::Known),
            Some(p) => Search::Known(p.clone()),
        },
        depth: 0,
        traps: Vec::new(),
    };
    s.run(command, Some(vec![env.start.to_path_buf()]));
    let mut out = s.out;
    let mut seen = Vec::new();
    out.files.retain(|f| {
        let new = !seen.contains(f);
        seen.push(f.clone());
        new
    });
    out.unreadable.dedup();
    out.strict_unreadable.dedup();
    let mut seen = Vec::new();
    out.args.retain(|a| {
        let new = !seen.contains(a);
        seen.push(a.clone());
        new
    });
    out
}

// ------------------------------------------------------------------- lexing

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Lit(String),
    Var(String),
    /// `~` or `~/…` at the start of a word: `$HOME`.
    Home,
    /// A command substitution: its text is a command too.
    Sub(String),
    /// A process substitution, `<(…)` or `>(…)`: its text is a command too,
    /// and its value a descriptor path that can't be pinned (AC129).
    Proc(String),
    /// `find -exec`'s `{}`: a file `find` finds (AC128).
    Found,
    Unknown(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Word {
    parts: Vec<Part>,
    /// Some of it was quoted or escaped: never a reserved word.
    quoted: bool,
    /// An unquoted glob character: the shell may replace it with file names.
    glob: bool,
    bracket: bool,
    /// `NAME=…` with an unquoted name: `parts` is the value.
    assign: Option<String>,
}

impl Word {
    fn lit(&mut self, c: char) {
        if let Some(Part::Lit(s)) = self.parts.last_mut() {
            s.push(c);
        } else {
            self.parts.push(Part::Lit(c.to_string()));
        }
    }

    fn is(&self, text: &str) -> bool {
        !self.quoted && self.assign.is_none() && self.parts == [Part::Lit(text.to_string())]
    }

    /// The literal text, quotes removed, of a word without expansions.
    fn literal(&self) -> String {
        let mut out = String::new();
        if let Some(name) = &self.assign {
            out.push_str(name);
            out.push('=');
        }
        for p in &self.parts {
            if let Part::Lit(s) = p {
                out.push_str(s);
            }
        }
        out
    }

    /// The literal text before the first expansion: enough to tell an option.
    fn prefix(&self) -> String {
        let mut out = String::new();
        if let Some(name) = &self.assign {
            out.push_str(name);
            out.push('=');
        }
        for p in &self.parts {
            match p {
                Part::Lit(s) => out.push_str(s),
                _ => break,
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(Word),
    Op(&'static str),
}

const OPS: &[&str] = &[
    "&&", "||", ";;", "|&", "&>>", "&>", ">>", ">|", ">&", "<&", "<<<", "<<-", "<<", "<>", ";", "&", "|", "<", ">",
    "(", ")",
];

struct Lexed {
    toks: Vec<Tok>,
    /// Here-document bodies, by the token index of their delimiter word.
    bodies: HashMap<usize, String>,
    error: Option<String>,
}

fn valid_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The index just past the `)` that closes the `$(` whose body starts at `i`.
fn close_paren(chars: &[char], mut i: usize) -> Option<usize> {
    let mut depth = 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '\'' => {
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
            }
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Read a `$…` at `chars[*i]` into `w`; `quoted` inside double quotes.
fn dollar(chars: &[char], i: &mut usize, w: &mut Word, quoted: bool, error: &mut Option<String>) {
    let next = chars.get(*i + 1).copied();
    match next {
        Some('{') => {
            let end = chars[*i + 2..].iter().position(|&c| c == '}').map(|p| *i + 2 + p);
            let Some(end) = end else {
                *error = Some("an unclosed `${`".into());
                *i = chars.len();
                return;
            };
            let inner: String = chars[*i + 2..end].iter().collect();
            w.parts.push(if valid_name(&inner) {
                Part::Var(inner)
            } else {
                Part::Unknown(format!("the expansion `${{{inner}}}`"))
            });
            *i = end + 1;
        }
        Some('(') if chars.get(*i + 2) == Some(&'(') => {
            let end = close_paren(chars, *i + 2).unwrap_or(chars.len());
            w.parts.push(Part::Unknown("an arithmetic expansion".into()));
            *i = end;
        }
        Some('(') => match close_paren(chars, *i + 2) {
            Some(end) => {
                w.parts.push(Part::Sub(chars[*i + 2..end - 1].iter().collect()));
                *i = end;
            }
            None => {
                *error = Some("an unclosed `$(`".into());
                *i = chars.len();
            }
        },
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = *i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            w.parts.push(Part::Var(chars[*i + 1..j].iter().collect()));
            *i = j;
        }
        Some(c) if c.is_ascii_digit() || "@*#?$!-".contains(c) => {
            w.parts.push(Part::Unknown(format!("`${c}`")));
            *i += 2;
        }
        Some('\'') if !quoted => {
            let end = chars[*i + 2..].iter().position(|&c| c == '\'').map(|p| *i + 2 + p);
            let Some(end) = end else {
                *error = Some("an unclosed `$'`".into());
                *i = chars.len();
                return;
            };
            let inner: String = chars[*i + 2..end].iter().collect();
            w.quoted = true;
            if inner.contains('\\') {
                w.parts.push(Part::Unknown("a `$'…'` string with escapes".into()));
            } else {
                w.parts.push(Part::Lit(inner));
            }
            *i = end + 1;
        }
        Some('"') if !quoted => *i += 1,
        _ => {
            w.lit('$');
            *i += 1;
        }
    }
}

fn backtick(chars: &[char], i: &mut usize, w: &mut Word, error: &mut Option<String>) {
    let mut j = *i + 1;
    let mut inner = String::new();
    while j < chars.len() && chars[j] != '`' {
        if chars[j] == '\\' && j + 1 < chars.len() {
            j += 1;
        }
        inner.push(chars[j]);
        j += 1;
    }
    if j >= chars.len() {
        *error = Some("an unclosed backquote".into());
    }
    w.parts.push(Part::Sub(inner));
    *i = j + 1;
}

fn lex(src: &str) -> Lexed {
    let chars: Vec<char> = src.chars().collect();
    let mut toks: Vec<Tok> = Vec::new();
    let mut bodies = HashMap::new();
    let mut error = None;
    let mut cur: Option<Word> = None;
    // Here-documents waiting for the end of the line: (delimiter token, delimiter, strip tabs).
    let mut heredocs: Vec<(usize, String, bool)> = Vec::new();
    let mut want_delim: Option<bool> = None;
    let mut i = 0;
    let end_word = |cur: &mut Option<Word>,
                    toks: &mut Vec<Tok>,
                    want: &mut Option<bool>,
                    heredocs: &mut Vec<(usize, String, bool)>| {
        if let Some(w) = cur.take() {
            if let Some(strip) = want.take() {
                heredocs.push((toks.len(), w.literal(), strip));
            }
            toks.push(Tok::Word(w));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\r' => {
                end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
                i += 1;
            }
            '\n' => {
                end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
                toks.push(Tok::Op(";"));
                i += 1;
                for (at, delim, strip) in heredocs.drain(..) {
                    let mut body = String::new();
                    loop {
                        if i >= chars.len() {
                            break;
                        }
                        let end = chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p);
                        let line: String = chars[i..end].iter().collect();
                        i = (end + 1).min(chars.len());
                        let check = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                        if check == delim {
                            break;
                        }
                        body.push_str(check);
                        body.push('\n');
                    }
                    bodies.insert(at, body);
                }
            }
            '#' if cur.is_none() => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '\'' => {
                let w = cur.get_or_insert_with(Word::default);
                w.quoted = true;
                let end = chars[i + 1..].iter().position(|&c| c == '\'').map(|p| i + 1 + p);
                let end = end.unwrap_or_else(|| {
                    error = Some("an unclosed quote".into());
                    chars.len()
                });
                w.parts.push(Part::Lit(chars[i + 1..end].iter().collect()));
                i = end + 1;
            }
            '"' => {
                let w = cur.get_or_insert_with(Word::default);
                w.quoted = true;
                w.parts.push(Part::Lit(String::new()));
                i += 1;
                loop {
                    let Some(&d) = chars.get(i) else {
                        error = Some("an unclosed quote".into());
                        break;
                    };
                    match d {
                        '"' => {
                            i += 1;
                            break;
                        }
                        '\\' => match chars.get(i + 1) {
                            Some('\n') => i += 2,
                            Some(&e) if "$`\"\\".contains(e) => {
                                w.lit(e);
                                i += 2;
                            }
                            _ => {
                                w.lit('\\');
                                i += 1;
                            }
                        },
                        '$' => dollar(&chars, &mut i, w, true, &mut error),
                        '`' => backtick(&chars, &mut i, w, &mut error),
                        _ => {
                            w.lit(d);
                            i += 1;
                        }
                    }
                }
            }
            '\\' => {
                match chars.get(i + 1) {
                    Some('\n') => {}
                    Some(&e) => {
                        let w = cur.get_or_insert_with(Word::default);
                        w.quoted = true;
                        w.lit(e);
                    }
                    None => {}
                }
                i += 2;
            }
            '$' => {
                let w = cur.get_or_insert_with(Word::default);
                dollar(&chars, &mut i, w, false, &mut error);
            }
            '`' => {
                let w = cur.get_or_insert_with(Word::default);
                backtick(&chars, &mut i, w, &mut error);
            }
            '~' if cur.is_none() => {
                let w = cur.get_or_insert_with(Word::default);
                let next = chars.get(i + 1).copied();
                if next.is_none_or(|n| n == '/' || n.is_whitespace() || ";&|<>()".contains(n)) {
                    w.parts.push(Part::Home);
                } else {
                    w.parts.push(Part::Unknown("a `~user` path".into()));
                    while i + 1 < chars.len() && (chars[i + 1].is_ascii_alphanumeric() || "_-.".contains(chars[i + 1]))
                    {
                        i += 1;
                    }
                }
                i += 1;
            }
            '<' | '>' if chars.get(i + 1) == Some(&'(') => {
                // A process substitution: a word of its own (AC129).
                let Some(end) = close_paren(&chars, i + 2) else {
                    error = Some("an unclosed process substitution".into());
                    break;
                };
                cur.get_or_insert_with(Word::default).parts.push(Part::Proc(chars[i + 2..end - 1].iter().collect()));
                i = end;
            }
            ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                let fd = (c == '<' || c == '>')
                    && cur.as_ref().is_some_and(|w| {
                        !w.quoted
                            && w.assign.is_none()
                            && matches!(w.parts.as_slice(), [Part::Lit(s)] if s.chars().all(|c| c.is_ascii_digit()))
                    });
                if fd {
                    // `3< file`: another descriptor, not stdin (AC129).
                    if c == '<'
                        && let Some(Word { parts, .. }) = &cur
                        && parts.first() != Some(&Part::Lit("0".into()))
                    {
                        toks.push(Tok::Op("fd"));
                    }
                    cur = None;
                } else {
                    end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
                }
                let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
                let op = OPS.iter().find(|op| rest.starts_with(**op)).copied().unwrap_or(";");
                if op == "<<" || op == "<<-" {
                    want_delim = Some(op == "<<-");
                }
                toks.push(Tok::Op(op));
                i += op.chars().count();
            }
            '=' => {
                let w = cur.get_or_insert_with(Word::default);
                let name = match w.parts.as_slice() {
                    [Part::Lit(name)] if !w.quoted && w.assign.is_none() && valid_name(name) => Some(name.clone()),
                    _ => None,
                };
                if let Some(name) = name {
                    w.assign = Some(name);
                    w.parts.clear();
                } else {
                    w.lit('=');
                }
                i += 1;
            }
            '*' | '?' | '[' | ']' => {
                let w = cur.get_or_insert_with(Word::default);
                match c {
                    '[' => w.bracket = true,
                    ']' if w.bracket => w.glob = true,
                    ']' => {}
                    _ => w.glob = true,
                }
                w.lit(c);
                i += 1;
            }
            _ => {
                cur.get_or_insert_with(Word::default).lit(c);
                i += 1;
            }
        }
    }
    end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
    for (at, _, _) in heredocs {
        bodies.insert(at, String::new());
    }
    Lexed { toks, bodies, error }
}

// ------------------------------------------------------------------ reading

/// A word's value.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Known(String),
    /// Set by Oxgraft to something that is never a workspace file.
    Opaque,
    Unknown(String),
}

/// Where a command reads its standard input from.
#[derive(Debug, Clone)]
enum Stdin {
    File(Word),
    Text(Word),
    Here(String),
    /// `<&N`: another descriptor, whatever it was opened on (AC129).
    Dup,
}

#[derive(Debug, Default)]
struct Cmd {
    words: Vec<Word>,
    stdin: Option<Stdin>,
}

/// The `PATH` a command is looked up on.
#[derive(Debug, Clone, PartialEq)]
enum Search {
    /// No `PATH`: the shell's default, outside any workspace.
    Unset,
    Known(String),
    Unknown,
}

impl Search {
    fn from(v: Option<String>) -> Self {
        v.map_or(Search::Unknown, Search::Known)
    }
}

/// The directories the next command may run in; `None` when unknown.
type Cwds = Option<Vec<PathBuf>>;

/// Where a path word points, as the hook's shell opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// An absolute path, named the way this OS names it.
    Absolute(PathBuf),
    /// Relative to where the command runs.
    Relative,
    /// Can't be named for sure; why.
    Unknown(&'static str),
}

/// Where `word` points when `sh` opens it; with `windows`, as Git Bash
/// (MSYS2) does (SPEC-0005 AC124). A pure function of its arguments, so
/// every platform tests the Windows reading; the scan passes `cfg!(windows)`.
fn place(word: &str, windows: bool) -> Place {
    if !windows {
        return if word.starts_with('/') { Place::Absolute(PathBuf::from(word)) } else { Place::Relative };
    }
    if let Some(p) = msys_to_windows(word) {
        return Place::Absolute(p);
    }
    if let Some(p) = windows_absolute(word) {
        return Place::Absolute(PathBuf::from(p));
    }
    if word.starts_with("//") || word.starts_with(r"\\") {
        return Place::Unknown("a path starting with `//` that names no network share (`//server/share`)");
    }
    if word.starts_with(['/', '\\']) {
        return Place::Unknown(
            "Git Bash puts a root such as `/usr`, `/tmp` or `/opt` under its own install directory, which Oxgraft \
             does not guess",
        );
    }
    let b = word.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Place::Unknown("a path after a bare drive letter is relative to that drive's current directory");
    }
    Place::Relative
}

/// `s` when it is an absolute Windows path, as Windows names it: `X:\rest`
/// or `\\server\share\rest`, with `\` separators and no verbatim `\\?\`
/// prefix (a canonical workspace has one, and `$OXGRAFT_WORKSPACE/x.sh`
/// then mixes separators, which a verbatim path does not allow); `None` for
/// anything else, device paths (`\\.\`) included (SPEC-0005 AC124).
fn windows_absolute(s: &str) -> Option<String> {
    let s = s.replace('/', "\\");
    let s = match (s.strip_prefix(r"\\?\UNC\"), s.strip_prefix(r"\\?\")) {
        (Some(unc), _) => format!(r"\\{unc}"),
        (None, Some(rest)) => rest.to_string(),
        (None, None) => s,
    };
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' {
        return Some(format!("{}{}", s[..1].to_ascii_uppercase(), &s[1..]));
    }
    let mut parts = s.strip_prefix(r"\\")?.splitn(3, '\\');
    let (server, share) = (parts.next()?, parts.next()?);
    (!server.is_empty() && !share.is_empty() && server != "?" && server != ".").then_some(s)
}

/// Git Bash's drive form, `/c` or `/c/rest`, as the Windows path it names
/// (`C:\rest`); `None` for anything else (SPEC-0005 AC124).
fn msys_to_windows(s: &str) -> Option<PathBuf> {
    let rest = s.strip_prefix('/')?;
    let mut chars = rest.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if !(tail.is_empty() || tail.starts_with('/')) {
        return None;
    }
    let tail = tail.trim_start_matches('/').replace('/', "\\");
    Some(PathBuf::from(format!("{}:\\{tail}", drive.to_ascii_uppercase())))
}

/// A Windows `PATH` (`;`-separated with `"` quoting, as `split_paths` reads
/// it there) as Git Bash shows it to a hook: `:`-separated, `C:\x` as `/c/x`
/// (SPEC-0005 AC125). `None` when an entry holds a `:` that is not a drive's
/// (`sh` would split it), so that `PATH` counts as unknown.
fn windows_path_to_msys(path: &str) -> Option<String> {
    let mut entries = vec![String::new()];
    let mut quoted = false;
    for c in path.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => entries.push(String::new()),
            c => entries.last_mut().expect("starts with one entry").push(c),
        }
    }
    let mut out = Vec::new();
    for e in entries.iter().filter(|e| !e.is_empty()) {
        let e = match windows_absolute(e) {
            Some(w) if w.as_bytes()[1] == b':' => {
                format!("/{}/{}", w[..1].to_ascii_lowercase(), w[3..].replace('\\', "/"))
            }
            Some(unc) => unc.replace('\\', "/"),
            None => e.replace('\\', "/"),
        };
        if e.contains(':') {
            return None;
        }
        out.push(e);
    }
    Some(out.join(":"))
}

/// The entries of a `PATH` or `CDPATH` value, split on `:` as `sh` splits
/// them (Git Bash too).
fn search_entries(path: &str) -> std::str::Split<'_, char> {
    path.split(':')
}

fn union(a: &Cwds, b: &Cwds) -> Cwds {
    match (a, b) {
        (Some(a), Some(b)) => {
            let mut all = a.clone();
            all.extend(b.iter().filter(|d| !a.contains(d)).cloned());
            Some(all)
        }
        _ => None,
    }
}

#[derive(Clone)]
struct State {
    cwds: Cwds,
    /// Directories a `cd … &&` left behind: the command after the `&&` chain
    /// may run there too, if the `cd` failed.
    pending: Cwds,
    vars: HashMap<String, Option<String>>,
    tainted: bool,
    path: Search,
}

struct Scanner<'a> {
    env: &'a ScanEnv<'a>,
    out: HookFiles,
    vars: HashMap<String, Option<String>>,
    /// A command may have changed any variable in a way that can't be followed.
    tainted: bool,
    /// The `PATH` commands are looked up on.
    path: Search,
    depth: usize,
    /// `trap` code set and not read yet, with where it was set (AC128).
    traps: Vec<(String, Cwds)>,
}

/// Reserved words that may come before a command (`then ./x`).
const RESERVED: &[&str] = &["!", "{", "}", "if", "then", "else", "elif", "fi", "do", "done", "while", "until"];

/// Builtins and reserved words: no file to look up on `PATH`.
const BUILTINS: &[&str] = &[
    "cd",
    "pushd",
    "popd",
    "dirs",
    "echo",
    "printf",
    "test",
    "[",
    "true",
    "false",
    ":",
    "export",
    "unset",
    "set",
    "shift",
    "read",
    "readonly",
    "local",
    "declare",
    "typeset",
    "let",
    "return",
    "exit",
    "break",
    "continue",
    "trap",
    "wait",
    "jobs",
    "fg",
    "bg",
    "kill",
    "umask",
    "ulimit",
    "alias",
    "unalias",
    "type",
    "hash",
    "getopts",
    "times",
    "pwd",
    "shopt",
    "enable",
    "help",
    "history",
    "logout",
    "mapfile",
    "readarray",
    "caller",
    "compgen",
    "complete",
    "eval",
    "source",
    ".",
    "exec",
    "command",
    "builtin",
];

/// Commands after which any variable may hold something the scan can't know.
const TAINTS: &[&str] =
    &["read", "mapfile", "readarray", "getopts", "eval", "source", ".", "set", "unset", "shift", "let"];

/// A wrapper program: the options that take a value, those that take none,
/// and how many plain words it takes before the command. An option not
/// listed makes the command unreadable (it might take the next word).
struct Wrapper {
    names: &'static [&'static str],
    value: &'static [&'static str],
    flags: &'static [&'static str],
    positional: usize,
    /// Options whose value is shell code it runs (`flock -c`, `script -c`).
    code: &'static [&'static str],
    /// Options whose value is a file it loads or runs (`fakeroot -l`).
    file: &'static [&'static str],
    /// Options after which it runs no command (`chrt -p`, `taskset -p`).
    stop: &'static [&'static str],
}

const W: Wrapper = Wrapper { names: NO, value: NO, flags: NO, positional: 0, code: NO, file: NO, stop: NO };

const WRAPPERS: &[Wrapper] = &[
    Wrapper {
        names: &["env"],
        value: &["-u", "--unset", "-C", "--chdir", "-S", "--split-string"],
        flags: &["-i", "--ignore-environment", "-0", "--null", "-v", "--debug"],
        positional: 0,
        ..W
    },
    Wrapper { names: &["exec"], value: &["-a"], flags: &["-c", "-l"], positional: 0, ..W },
    Wrapper { names: &["command", "builtin"], value: &[], flags: &["-p"], positional: 0, ..W },
    Wrapper { names: &["nohup", "chronic", "unbuffer"], value: &[], flags: &[], positional: 0, ..W },
    Wrapper {
        names: &["setsid"],
        value: &[],
        flags: &["-c", "--ctty", "-f", "--fork", "-w", "--wait"],
        positional: 0,
        ..W
    },
    Wrapper { names: &["nice"], value: &["-n", "--adjustment"], flags: &[], positional: 0, ..W },
    Wrapper {
        names: &["time"],
        value: &["-f", "--format", "-o", "--output"],
        flags: &["-p", "--portability", "-v", "--verbose", "-a", "--append", "-q", "--quiet"],
        positional: 0,
        ..W
    },
    Wrapper {
        names: &["timeout"],
        value: &["-s", "--signal", "-k", "--kill-after"],
        flags: &["--foreground", "--preserve-status", "-v", "--verbose"],
        positional: 1,
        ..W
    },
    Wrapper {
        names: &["xargs"],
        value: &[
            "-a",
            "--arg-file",
            "-d",
            "--delimiter",
            "-E",
            "-I",
            "-L",
            "--max-lines",
            "-n",
            "--max-args",
            "-P",
            "--max-procs",
            "-s",
            "--max-chars",
            "--process-slot-var",
        ],
        flags: &[
            "-0",
            "--null",
            "-r",
            "--no-run-if-empty",
            "-t",
            "--verbose",
            "-p",
            "--interactive",
            "-x",
            "--exit",
            "-o",
            "--open-tty",
        ],
        positional: 0,
        ..W
    },
    Wrapper {
        names: &["sudo", "doas"],
        value: &[
            "-u", "--user", "-g", "--group", "-C", "-D", "--chdir", "-h", "-p", "--prompt", "-r", "-t", "-T", "-U",
        ],
        flags: &[
            "-E",
            "--preserve-env",
            "-H",
            "--set-home",
            "-n",
            "--non-interactive",
            "-S",
            "--stdin",
            "-b",
            "-k",
            "-A",
        ],
        positional: 0,
        ..W
    },
    Wrapper {
        names: &["stdbuf"],
        value: &["-i", "-o", "-e", "--input", "--output", "--error"],
        flags: &[],
        positional: 0,
        ..W
    },
    Wrapper {
        names: &["ionice"],
        value: &["-c", "--class", "-n", "--classdata", "-p", "-P", "-u"],
        flags: &["-t", "--ignore"],
        positional: 0,
        ..W
    },
    Wrapper {
        names: &["flock"],
        value: &["-w", "--timeout", "-E", "--conflict-exit-code"],
        flags: &[
            "-s",
            "--shared",
            "-x",
            "-e",
            "--exclusive",
            "-u",
            "--unlock",
            "-n",
            "--nb",
            "--nonblock",
            "-o",
            "--close",
            "-F",
            "--no-fork",
            "--verbose",
            "--fcntl",
        ],
        positional: 1,
        code: &["-c", "--command"],
        ..W
    },
    Wrapper {
        names: &["strace", "ltrace"],
        value: &[
            "-o",
            "--output",
            "-e",
            "-s",
            "--string-limit",
            "-u",
            "--user",
            "-E",
            "--env",
            "-P",
            "--trace-path",
            "-I",
            "-b",
            "-X",
            "-a",
            "-S",
            "-O",
            "-U",
            "-p",
            "--attach",
        ],
        flags: &[
            "-f",
            "--follow-forks",
            "-c",
            "-C",
            "-t",
            "-T",
            "-v",
            "-V",
            "-x",
            "-y",
            "-q",
            "-r",
            "-z",
            "-Z",
            "-k",
            "-w",
            "-d",
            "-D",
            "-n",
            "-i",
            "-h",
            "-F",
            "--seccomp-bpf",
            "-l",
        ],
        ..W
    },
    Wrapper {
        names: &["chrt"],
        value: &["-T", "--sched-runtime", "-P", "--sched-period", "-D", "--sched-deadline"],
        flags: &[
            "-a",
            "--all-tasks",
            "-b",
            "--batch",
            "-d",
            "--deadline",
            "-f",
            "--fifo",
            "-i",
            "--idle",
            "-o",
            "--other",
            "-r",
            "--rr",
            "-R",
            "--reset-on-fork",
            "-v",
            "--verbose",
        ],
        positional: 1,
        stop: &["-p", "--pid", "-m", "--max"],
        ..W
    },
    Wrapper {
        names: &["taskset"],
        flags: &["-a", "--all-tasks", "-c", "--cpu-list"],
        positional: 1,
        stop: &["-p", "--pid"],
        ..W
    },
    Wrapper {
        names: &["fakeroot"],
        value: &["-s", "-i", "-b"],
        flags: &["-u", "--unknown-is-real"],
        file: &["-l", "--lib", "--faked"],
        ..W
    },
    Wrapper { names: &["caffeinate"], value: &["-t", "-w"], flags: &["-d", "-i", "-m", "-s", "-u"], ..W },
    Wrapper {
        names: &["arch"],
        value: &["-e", "-d"],
        flags: &["-x86_64", "-arm64", "-arm64e", "-i386", "-32", "-64", "-c"],
        ..W
    },
    Wrapper {
        names: &["script"],
        value: &[
            "-T",
            "--log-timing",
            "-I",
            "--log-in",
            "-O",
            "--log-out",
            "-B",
            "--log-io",
            "-E",
            "--echo",
            "-m",
            "--logging-format",
            "-o",
            "--output-limit",
            "-F",
        ],
        flags: &[
            "-a", "--append", "-e", "--return", "-f", "--flush", "-q", "--quiet", "--force", "-k", "-d", "-p", "-r",
        ],
        positional: 1,
        code: &["-c", "--command"],
        ..W
    },
    Wrapper { names: &["busybox"], ..W },
    Wrapper {
        names: &["watch"],
        value: &["-n", "--interval", "-q", "--equexit"],
        flags: &[
            "-b",
            "--beep",
            "-c",
            "--color",
            "-C",
            "--no-color",
            "-d",
            "--differences",
            "-e",
            "--errexit",
            "-g",
            "--chgexit",
            "-p",
            "--precise",
            "-t",
            "--no-title",
            "-w",
            "--no-wrap",
            "-x",
            "--exec",
            "-r",
            "--no-rerun",
        ],
        ..W
    },
    Wrapper {
        names: &["systemd-run"],
        value: &[
            "-u",
            "--unit",
            "-p",
            "--property",
            "-E",
            "--setenv",
            "--description",
            "--slice",
            "-M",
            "--machine",
            "--uid",
            "--gid",
            "--nice",
            "-H",
            "--host",
            "--service-type",
            "--working-directory",
            "--on-active",
            "--on-boot",
            "--on-startup",
            "--on-unit-active",
            "--on-unit-inactive",
            "--on-calendar",
            "--timer-property",
        ],
        flags: &[
            "--user",
            "--system",
            "--scope",
            "-t",
            "--pty",
            "-P",
            "--pipe",
            "-q",
            "--quiet",
            "--wait",
            "-G",
            "--collect",
            "-d",
            "--same-dir",
            "--no-block",
            "--no-ask-password",
            "-r",
            "--remain-after-exit",
            "--send-sighup",
        ],
        stop: &["-S", "--shell"],
        ..W
    },
];

/// Programs whose arguments are data: files they read, write or format,
/// never a script or a program they run (AC132). A formatter or linter may
/// still load a configuration file by itself; AC113 leaves that uncovered.
const DATA: &[&str] = &[
    // Files and text.
    "cat",
    "tac",
    "head",
    "tail",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "ls",
    "tree",
    "mkdir",
    "rmdir",
    "touch",
    "rm",
    "cp",
    "mv",
    "ln",
    "chmod",
    "chown",
    "tee",
    "sort",
    "uniq",
    "diff",
    "cmp",
    "comm",
    "cut",
    "paste",
    "tr",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "stat",
    "file",
    "du",
    "df",
    "date",
    "sleep",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "shasum",
    "base64",
    "xxd",
    "od",
    "hexdump",
    "gzip",
    "gunzip",
    "zip",
    "unzip",
    "git",
    // Formatters and linters.
    "rustfmt",
    "gofmt",
    "goimports",
    "prettier",
    "biome",
    "dprint",
    "black",
    "isort",
    "ruff",
    "flake8",
    "pylint",
    "mypy",
    "pyright",
    "shfmt",
    "shellcheck",
    "clang-format",
    "taplo",
    "stylua",
    "eslint",
    "markdownlint",
    "markdownlint-cli2",
    "yamllint",
    "hadolint",
    "tsc",
    "rubocop",
    "swiftformat",
    "ktlint",
    "buf",
    "actionlint",
    "typos",
    "codespell",
    "cspell",
    "vale",
];

/// Extensions of scripts and libraries a program may run or load: a bare
/// word with one counts as a path (AC132).
const SCRIPT_EXTENSIONS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "ksh", "py", "pyw", "js", "mjs", "cjs", "ts", "mts", "cts", "tsx", "jsx", "rb", "pl",
    "pm", "php", "lua", "awk", "sed", "tcl", "r", "ps1", "psm1", "bat", "cmd", "exe", "so", "dylib", "dll", "jar",
];

/// Variables whose value names a file a program loads (AC130): pinned.
const LOAD_FILE_VARS: &[&str] =
    &["BASH_ENV", "ENV", "PYTHONSTARTUP", "LD_PRELOAD", "LD_AUDIT", "DYLD_INSERT_LIBRARIES"];

/// Variables that make a program load code from places or options the scan
/// can't name (AC130): unreadable unless empty.
const LOAD_OTHER_VARS: &[&str] = &[
    "NODE_OPTIONS",
    "NODE_PATH",
    "PERL5OPT",
    "PERL5LIB",
    "PERLLIB",
    "RUBYOPT",
    "RUBYLIB",
    "PYTHONPATH",
    "PYTHONHOME",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "PROMPT_COMMAND",
    "ZDOTDIR",
    "GCONV_PATH",
];

/// Whether `t`, given to a program the scan doesn't know, names a path it
/// may run (AC132): a word with a path separator or a leading `./`, `../`
/// or `.name`, a bare name with a script's extension, or one naming a file
/// where the command runs. A bare `.`, a Go-style `./...` pattern, a URL
/// and a scoped package name (`@org/pkg`) are data.
fn path_like(t: &str, cwds: &Cwds) -> bool {
    if t.is_empty() || t.contains("://") || t.starts_with('@') {
        return false;
    }
    if matches!(t, "." | ".." | "./" | "../" | "...") || t.ends_with("/...") {
        return false;
    }
    let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
    if t.contains(sep) || t.strip_prefix('.').is_some_and(|r| r.starts_with(|c: char| c.is_alphabetic() || c == '.')) {
        return true;
    }
    if t.rsplit_once('.').is_some_and(|(_, ext)| SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())) {
        return true;
    }
    cwds.as_ref().is_some_and(|dirs| dirs.iter().any(|d| d.join(t).is_file()))
}

/// The file a program named by path is, from each of `cwds`.
fn files_of(program: &str, cwds: &Cwds) -> Vec<PathBuf> {
    match place(program, cfg!(windows)) {
        Place::Absolute(p) => vec![p],
        Place::Relative => cwds.iter().flatten().map(|d| d.join(program)).collect(),
        Place::Unknown(_) => Vec::new(),
    }
}

/// An interpreter kind, with how its options are read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Shell,
    Fish,
    Python,
    Node,
    Deno,
    Ruby,
    Perl,
    Php,
    Lua,
    Tcl,
    R,
    Pwsh,
    Source,
}

fn file_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
    base.strip_suffix(".exe").map(str::to_string).unwrap_or(base)
}

fn interpreter(word: &str) -> Option<Kind> {
    let name = file_name(word);
    if name == "." || name == "source" {
        return Some(Kind::Source);
    }
    // `python3.12`, `ksh93`, `lua5.4`.
    let base = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    Some(match base {
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "mksh" | "ash" | "yash" | "posh" => Kind::Shell,
        "fish" => Kind::Fish,
        "python" | "pypy" => Kind::Python,
        "node" | "nodejs" | "tsx" | "ts-node" => Kind::Node,
        "deno" | "bun" => Kind::Deno,
        "ruby" => Kind::Ruby,
        "perl" => Kind::Perl,
        "php" => Kind::Php,
        "lua" | "luajit" => Kind::Lua,
        "tclsh" | "wish" => Kind::Tcl,
        "rscript" => Kind::R,
        "pwsh" | "powershell" => Kind::Pwsh,
        _ => return None,
    })
}

/// How an interpreter reads its options (single letters for clustered ones).
struct Opts {
    clustered: bool,
    /// The option's value (or, for a shell's `c`, its first plain word) is code.
    code: &'static [&'static str],
    /// The value is a file it runs or loads.
    file: &'static [&'static str],
    /// The value is something else.
    value: &'static [&'static str],
    /// The value is a module to run (`python -m`).
    module: &'static [&'static str],
    /// The value is a directory it changes to.
    chdir: &'static [&'static str],
    /// Options taking no value, for interpreters that are not clustered.
    flags: &'static [&'static str],
    /// The letter takes the rest of its word only (`perl -i.bak`).
    attached: &'static [&'static str],
    /// The script is read from stdin whatever follows (`sh -s`).
    stdin: &'static [&'static str],
    /// An option it doesn't know may take the next word as its value.
    unknown_takes_value: bool,
}

const NO: &[&str] = &[];

fn opts(kind: Kind) -> Opts {
    let base = Opts {
        clustered: false,
        code: NO,
        file: NO,
        value: NO,
        module: NO,
        chdir: NO,
        flags: NO,
        attached: NO,
        stdin: NO,
        unknown_takes_value: true,
    };
    match kind {
        Kind::Shell => Opts {
            clustered: true,
            code: &["c"],
            file: &["--rcfile", "--init-file"],
            value: &["o", "O"],
            flags: &[
                "--norc",
                "--noprofile",
                "--posix",
                "--login",
                "--restricted",
                "--verbose",
                "--debugger",
                "--dump-strings",
                "--dump-po-strings",
                "--help",
                "--version",
                "--noediting",
                "--pretty-print",
            ],
            stdin: &["s"],
            ..base
        },
        Kind::Fish => Opts {
            clustered: true,
            code: &["c", "C", "--command", "--init-command"],
            value: &["d", "o", "f", "--debug", "--debug-output", "--features", "--profile"],
            ..base
        },
        Kind::Python => Opts {
            clustered: true,
            code: &["c"],
            module: &["m"],
            value: &["W", "X", "--check-hash-based-pycs"],
            flags: &["--help", "--version", "--help-env", "--help-xoptions", "--help-all"],
            ..base
        },
        Kind::Node => Opts {
            code: &["-e", "--eval", "-p", "--print"],
            file: &["-r", "--require", "--import", "--loader", "--experimental-loader", "--env-file"],
            value: &["--input-type", "-C", "--conditions", "--inspect-port", "--title", "--watch-path"],
            flags: &["--", "--no-warnings", "--enable-source-maps", "--trace-warnings", "--test", "--watch", "-c"],
            ..base
        },
        Kind::Deno => Opts {
            code: &["-e", "--eval", "-p", "--print"],
            file: &["-c", "--config", "--import-map", "--env-file", "-r", "--require", "--preload"],
            value: &["--cwd", "--lock", "--cert", "--location", "--seed", "--v8-flags"],
            ..base
        },
        Kind::Ruby => Opts {
            clustered: true,
            code: &["e"],
            file: &["r"],
            value: &["I", "E", "F", "K", "T", "--encoding", "--external-encoding", "--internal-encoding"],
            chdir: &["C"],
            attached: &["x", "0", "i", "W"],
            ..base
        },
        Kind::Perl => Opts {
            clustered: true,
            code: &["e", "E"],
            value: &["I", "M", "m", "C"],
            attached: &["x", "0", "i", "l", "d", "D"],
            ..base
        },
        Kind::Php => Opts {
            code: &["-r", "-B", "-R", "-E"],
            file: &["-f", "-F"],
            value: &["-c", "-d", "-z", "-t", "-S"],
            flags: &["-n", "-q", "-h", "-v", "-i", "-l", "-m", "-s", "-H", "-a", "-e"],
            ..base
        },
        Kind::Lua => Opts { code: &["-e"], value: &["-l"], flags: &["-i", "-v", "-E", "-W"], ..base },
        Kind::Tcl => Opts { value: &["-encoding"], ..base },
        Kind::R => Opts { code: &["-e"], unknown_takes_value: false, ..base },
        Kind::Pwsh => Opts {
            code: &["-command", "-c", "-encodedcommand", "-ec", "-e", "-commandwithargs", "-cwa"],
            file: &["-file", "-f"],
            value: &[
                "-executionpolicy",
                "-ep",
                "-ex",
                "-configurationname",
                "-config",
                "-outputformat",
                "-of",
                "-o",
                "-inputformat",
                "-inf",
                "-if",
                "-windowstyle",
                "-w",
                "-version",
                "-v",
                "-psconsolefile",
                "-settingsfile",
                "-settings",
                "-custompipename",
                "-configurationfile",
            ],
            chdir: &["-workingdirectory", "-wd"],
            flags: &[
                "-nologo",
                "-noprofile",
                "-nop",
                "-noninteractive",
                "-noni",
                "-noexit",
                "-noe",
                "-mta",
                "-sta",
                "-login",
                "-l",
                "-interactive",
                "-i",
                "-help",
                "-?",
            ],
            ..base
        },
        Kind::Source => base,
    }
}

/// What an interpreter runs.
enum Script {
    /// The word at this index names its script.
    File(usize),
    /// The word at this index is shell code.
    ShellCode(usize),
    /// The text of this option is shell code.
    ShellText(Val),
    /// Code that is not shell, given inline: no file.
    Code,
    /// A module, by name (`python -m`).
    Module(Val),
    /// Its script comes on stdin.
    Stdin,
}

impl<'a> Scanner<'a> {
    fn unreadable(&mut self, why: String) {
        self.out.unreadable.push(why);
    }

    fn save(&self, cwds: &Cwds, pending: &Cwds) -> State {
        State {
            cwds: cwds.clone(),
            pending: pending.clone(),
            vars: self.vars.clone(),
            tainted: self.tainted,
            path: self.path.clone(),
        }
    }

    /// Read `command` starting in `cwds`; the directories it may end in.
    fn run(&mut self, command: &str, cwds: Cwds) -> Cwds {
        self.depth += 1;
        if self.depth > 8 {
            self.unreadable("commands are nested too deep to read".into());
            self.depth -= 1;
            return cwds;
        }
        let lexed = lex(command);
        if let Some(e) = &lexed.error {
            self.unreadable(format!("the command has {e}"));
        }
        let mut cwds = cwds;
        let mut pending: Cwds = Some(Vec::new());
        let mut stack: Vec<State> = Vec::new();
        let mut cmd = Cmd::default();
        let mut prev_pipe = false;
        let mut pipeline: Vec<Vec<Word>> = Vec::new();
        // `case` statements open, and whether a pattern (up to its `)`) is next.
        let mut cases = 0usize;
        let mut in_pattern = false;
        // The next redirection is for a descriptor other than stdin.
        let mut other_fd = false;
        let traps = self.traps.len();
        let toks = &lexed.toks;
        let mut i = 0;
        while i <= toks.len() {
            let tok = toks.get(i);
            // Only reserved words so far: a new command starts here.
            let starting = cmd.stdin.is_none() && cmd.words.iter().all(|w| RESERVED.iter().any(|r| w.is(r)));
            if cases > 0 && starting && matches!(tok, Some(Tok::Word(w)) if w.is("esac")) {
                cases -= 1;
                in_pattern = false;
                i += 1;
                continue;
            }
            if in_pattern {
                // `pattern | pattern)`: words, not commands.
                if let Some(Tok::Word(w)) = tok {
                    self.subs(w, &cwds);
                }
                in_pattern = !matches!(tok, Some(Tok::Op(")")) | None);
                i += 1;
                continue;
            }
            if starting && matches!(tok, Some(Tok::Word(w)) if w.is("case")) {
                // `case WORD in`, then patterns and the commands each runs.
                i += 1;
                while let Some(Tok::Word(w)) = toks.get(i) {
                    self.subs(w, &cwds);
                    i += 1;
                    if w.is("in") {
                        break;
                    }
                }
                cases += 1;
                in_pattern = true;
                continue;
            }
            match tok {
                Some(Tok::Word(w)) => {
                    if starting && w.is("[[") {
                        // A test: `<`, `>`, `&&` inside are not the shell's.
                        while i < toks.len() && !matches!(&toks[i], Tok::Word(w) if w.is("]]")) {
                            if let Tok::Word(w) = &toks[i] {
                                self.subs(w, &cwds);
                            }
                            i += 1;
                        }
                    } else {
                        cmd.words.push(w.clone());
                    }
                }
                Some(Tok::Op("fd")) => other_fd = true,
                Some(Tok::Op(
                    op @ ("<" | "<>" | ">" | ">>" | ">|" | "&>" | "&>>" | "<&" | ">&" | "<<" | "<<-" | "<<<"),
                )) => {
                    if let Some(Tok::Word(target)) = toks.get(i + 1) {
                        self.subs(target, &cwds);
                        match *op {
                            _ if other_fd => {}
                            "<" | "<>" => cmd.stdin = Some(Stdin::File(target.clone())),
                            "<<<" => cmd.stdin = Some(Stdin::Text(target.clone())),
                            "<<" | "<<-" => {
                                let body = lexed.bodies.get(&(i + 1)).cloned().unwrap_or_default();
                                cmd.stdin = Some(Stdin::Here(body));
                            }
                            "<&" if !target.is("0") && !target.is("-") => cmd.stdin = Some(Stdin::Dup),
                            _ => {}
                        }
                        i += 1;
                    }
                    other_fd = false;
                }
                _ => {
                    let sep = match tok {
                        Some(Tok::Op(op)) => *op,
                        _ => ";",
                    };
                    let done = std::mem::take(&mut cmd);
                    if !done.words.is_empty() || done.stdin.is_some() {
                        let words = done.words.clone();
                        let next_pipe = matches!(sep, "|" | "|&");
                        let before = if prev_pipe { pipeline.clone() } else { Vec::new() };
                        let target = self.command(done, &cwds, &before);
                        if let Some(target) = target
                            && !next_pipe
                            && !prev_pipe
                            && sep != "&"
                        {
                            if sep == "&&" {
                                pending = union(&pending, &cwds);
                                cwds = target;
                            } else {
                                cwds = union(&target, &cwds);
                            }
                        }
                        if next_pipe {
                            if !prev_pipe {
                                pipeline.clear();
                            }
                            pipeline.push(words);
                        }
                    }
                    if sep == ";;" && cases > 0 {
                        in_pattern = true;
                    }
                    prev_pipe = matches!(sep, "|" | "|&");
                    if !prev_pipe {
                        pipeline.clear();
                    }
                    if matches!(sep, ";" | ";;" | "||" | "&") || tok.is_none() {
                        cwds = union(&cwds, &pending);
                        pending = Some(Vec::new());
                    }
                    match sep {
                        "(" => stack.push(self.save(&cwds, &pending)),
                        ")" => {
                            if let Some(state) = stack.pop() {
                                cwds = state.cwds;
                                pending = state.pending;
                                self.vars = state.vars;
                                self.tainted = state.tainted;
                                self.path = state.path;
                            }
                        }
                        _ => {}
                    }
                }
            }
            i += 1;
        }
        let end = union(&cwds, &pending);
        // `trap` code runs when this shell ends (or on a signal): from where
        // it was set or where the shell may be then (AC128).
        let set: Vec<(String, Cwds)> = self.traps.drain(traps..).collect();
        for (code, at) in set {
            self.run(&code, union(&end, &at));
        }
        self.depth -= 1;
        end
    }

    /// Read the command substitutions in `w`: they are commands too.
    fn subs(&mut self, w: &Word, cwds: &Cwds) {
        for p in &w.parts {
            if let Part::Sub(text) | Part::Proc(text) = p {
                let text = text.clone();
                let saved = self.save(cwds, &None);
                self.run(&text, cwds.clone());
                // A substitution runs in a subshell: nothing it sets stays.
                self.vars = saved.vars;
                self.tainted = saved.tainted;
                self.path = saved.path;
            }
        }
    }

    fn var(&self, name: &str, cwds: &Cwds) -> Val {
        if self.tainted {
            return Val::Unknown(format!("`${name}` after a command that can change variables"));
        }
        if let Some(v) = self.vars.get(name) {
            return v.clone().map_or_else(|| Val::Unknown(format!("`${name}`, set by the command")), Val::Known);
        }
        match name {
            "OXGRAFT_WORKSPACE" => return Val::Known(self.env.workspace.to_string_lossy().into_owned()),
            "PATH" => {
                return match &self.path {
                    Search::Known(p) => Val::Known(p.clone()),
                    Search::Unset => Val::Known(String::new()),
                    Search::Unknown => Val::Unknown("`$PATH`".into()),
                };
            }
            "PWD" => {
                return match cwds.as_deref() {
                    Some([one]) => Val::Known(one.to_string_lossy().into_owned()),
                    _ => Val::Unknown("`$PWD`".into()),
                };
            }
            n if OPAQUE_VARS.contains(&n) => return Val::Opaque,
            _ => {}
        }
        match (self.env.lookup)(name) {
            Some(v) => Val::Known(v.unwrap_or_default()),
            None => Val::Unknown(format!("`${name}`, which the hook may not get")),
        }
    }

    /// The value of `w`, with an assignment's name when it is one.
    fn value(&self, w: &Word, cwds: &Cwds) -> Val {
        let mut out = String::new();
        let mut opaque = false;
        if let Some(name) = &w.assign {
            out.push_str(name);
            out.push('=');
        }
        for p in &w.parts {
            match p {
                Part::Lit(s) => out.push_str(s),
                Part::Var(name) => match self.var(name, cwds) {
                    Val::Known(v) => out.push_str(&v),
                    Val::Opaque => opaque = true,
                    unknown => return unknown,
                },
                Part::Home => match self.var("HOME", cwds) {
                    Val::Known(v) => out.push_str(&v),
                    _ => return Val::Unknown("`~`".into()),
                },
                Part::Sub(_) => return Val::Unknown("a command substitution".into()),
                Part::Proc(_) => return Val::Unknown("a process substitution `<(…)`".into()),
                Part::Found => return Val::Unknown("a file `find` finds".into()),
                Part::Unknown(why) => return Val::Unknown(why.clone()),
            }
        }
        if w.glob {
            return Val::Unknown(format!("the glob `{out}`"));
        }
        if opaque { Val::Opaque } else { Val::Known(out) }
    }

    /// The value of an assignment word, without its name.
    fn assigned(&self, w: &Word, cwds: &Cwds) -> Option<String> {
        let bare = Word { assign: None, glob: false, ..w.clone() };
        match self.value(&bare, cwds) {
            Val::Known(v) => Some(v),
            _ => None,
        }
    }

    /// Add the file `val` names, from each of `cwds`.
    fn file(&mut self, val: &Val, cwds: &Cwds, what: &str) {
        match val {
            Val::Known(text) if text.is_empty() => {}
            Val::Known(text) => match place(text, cfg!(windows)) {
                Place::Absolute(p) => self.out.files.push(p),
                Place::Relative => match cwds {
                    Some(dirs) => {
                        for d in dirs {
                            self.out.files.push(d.join(text));
                        }
                    }
                    None => self.unreadable(format!("{what} `{text}` is relative to a directory that can't be read")),
                },
                Place::Unknown(why) => self.unreadable(format!("{what} `{text}` can't be located: {why}")),
            },
            Val::Opaque => {}
            Val::Unknown(why) => self.unreadable(format!("{what} can't be read: {why}")),
        }
    }

    /// Add each place `name` could be found on `path`, up to the first that holds it.
    fn lookup(&mut self, name: &str, path: &Search, cwds: &Cwds) {
        let path = match path {
            Search::Unset => return,
            Search::Known(p) => p.clone(),
            Search::Unknown => {
                self.unreadable(format!("`{name}` is looked up on a `PATH` that can't be read"));
                return;
            }
        };
        let names: Vec<String> =
            if cfg!(windows) { vec![name.to_string(), format!("{name}.exe")] } else { vec![name.to_string()] };
        for dir in search_entries(&path) {
            let dirs: Vec<PathBuf> = match place(dir, cfg!(windows)) {
                Place::Absolute(d) => vec![d],
                Place::Relative => match cwds {
                    Some(c) => c.iter().map(|c| c.join(dir)).collect(),
                    None => {
                        self.unreadable(format!("`{name}` is looked up in a relative `PATH` entry"));
                        return;
                    }
                },
                Place::Unknown(why) => {
                    self.unreadable(format!(
                        "`{name}` is looked up in the `PATH` entry `{dir}`, which can't be located: {why}"
                    ));
                    return;
                }
            };
            let mut found = false;
            for d in dirs {
                for n in &names {
                    let p = d.join(n);
                    found |= p.is_file();
                    self.out.files.push(p);
                }
            }
            if found {
                return;
            }
        }
    }

    /// Read one simple command; `before` are the commands piped into it. The
    /// directories it changes to, if it is a `cd`.
    fn command(&mut self, cmd: Cmd, cwds: &Cwds, before: &[Vec<Word>]) -> Option<Cwds> {
        for w in &cmd.words {
            self.subs(w, cwds);
        }
        let words = cmd.words;
        let mut k = 0;
        while k < words.len() {
            let w = &words[k];
            if RESERVED.iter().any(|r| w.is(r)) {
                k += 1;
                continue;
            }
            if w.is("for") || w.is("select") {
                self.tainted = true;
                return None;
            }
            if w.is("function") {
                // `function NAME { …; }`: the body is a command (AC128).
                k = (k + 2).min(words.len());
                continue;
            }
            if w.is("coproc") {
                // `coproc CMD`, or `coproc NAME { …; }` (AC128).
                k += 1;
                if words.get(k + 1).is_some_and(|n| n.is("{")) {
                    k += 1;
                }
                continue;
            }
            break;
        }
        // `VAR=value` words: kept when nothing follows, else for this command only.
        let mut local_path = None;
        let start = k;
        while k < words.len() && words[k].assign.is_some() {
            self.loads(&words[k], cwds);
            k += 1;
        }
        if k == words.len() {
            for w in &words[start..] {
                let name = w.assign.clone().unwrap_or_default();
                let value = self.assigned(w, cwds);
                if name == "PATH" {
                    self.path = Search::from(value.clone());
                }
                self.vars.insert(name, value);
            }
            return None;
        }
        for w in &words[start..k] {
            if w.assign.as_deref() == Some("PATH") {
                local_path = Some(Search::from(self.assigned(w, cwds)));
            }
        }
        let mut here = cwds.clone();
        let mut from_input = false;
        // Wrappers and their options.
        loop {
            let w = words.get(k)?;
            let Val::Known(text) = self.value(w, cwds) else { break };
            let name = file_name(&text);
            let Some(wrapper) = WRAPPERS.iter().find(|wr| wr.names.contains(&name.as_str())) else { break };
            if text.contains(['/', '\\']) {
                self.file(&Val::Known(text.clone()), cwds, "the program");
            }
            k += 1;
            let mut positional = wrapper.positional;
            // `systemd-run` starts its command in `/` or `~` unless told
            // otherwise (`-d`, `--working-directory`).
            if name == "systemd-run" {
                here = None;
            }
            let takes_value =
                |o: &str| wrapper.value.contains(&o) || wrapper.code.contains(&o) || wrapper.file.contains(&o);
            let is_flag = |o: &str| wrapper.flags.contains(&o) || wrapper.stop.contains(&o);
            let mut exec = false;
            while let Some(w) = words.get(k) {
                let text = match self.value(w, cwds) {
                    Val::Known(t) => t,
                    _ if w.prefix().starts_with('-') => w.prefix(),
                    _ if positional > 0 => {
                        positional -= 1;
                        k += 1;
                        continue;
                    }
                    _ => break,
                };
                if text == "--" {
                    k += 1;
                    break;
                }
                if (name == "command" || name == "builtin") && (text == "-v" || text == "-V") {
                    return None;
                }
                if name == "env" && w.assign.is_some() {
                    self.loads(w, cwds);
                    if w.assign.as_deref() == Some("PATH") {
                        local_path = Some(Search::from(self.assigned(w, cwds)));
                    }
                    k += 1;
                    continue;
                }
                if name == "env" && text == "-" {
                    k += 1;
                    continue;
                }
                if text.starts_with('-') && text.len() > 1 {
                    // (option, its value: `None` when it takes none).
                    let mut taken: Option<(String, Option<Val>)> = None;
                    if is_flag(&text) {
                        // A whole word first: `arch -x86_64`.
                        taken = Some((text.clone(), None));
                    } else if takes_value(&text) {
                        k += 1;
                        taken = Some((
                            text.clone(),
                            Some(words.get(k).map_or(Val::Known(String::new()), |w| self.value(w, cwds))),
                        ));
                    } else if let Some(long) = text.strip_prefix("--") {
                        let (o, attached) = match long.split_once('=') {
                            Some((o, v)) => (format!("--{o}"), Some(v.to_string())),
                            None => (text.clone(), None),
                        };
                        if takes_value(&o) {
                            let v = match attached {
                                Some(a) => Val::Known(a),
                                None => {
                                    k += 1;
                                    words.get(k).map_or(Val::Known(String::new()), |w| self.value(w, cwds))
                                }
                            };
                            taken = Some((o, Some(v)));
                        } else if is_flag(&o) {
                            taken = Some((o, None));
                        }
                    } else {
                        let letters: Vec<char> = text[1..].chars().collect();
                        for (n, l) in letters.iter().enumerate() {
                            let o = format!("-{l}");
                            if takes_value(&o) {
                                let rest: String = letters[n + 1..].iter().collect();
                                let v = if rest.is_empty() {
                                    k += 1;
                                    words.get(k).map_or(Val::Known(String::new()), |w| self.value(w, cwds))
                                } else {
                                    Val::Known(rest)
                                };
                                taken = Some((o, Some(v)));
                                break;
                            }
                            if is_flag(&o) || (name == "nice" && l.is_ascii_digit()) {
                                if wrapper.stop.contains(&o.as_str()) {
                                    return None;
                                }
                                taken = Some((o, None));
                                continue;
                            }
                            taken = None;
                            break;
                        }
                    }
                    let Some((opt, value)) = taken else {
                        self.unreadable(format!("`{name}` is given an option this check doesn't know, `{text}`"));
                        return None;
                    };
                    if name == "env" && matches!(opt.as_str(), "-S" | "--split-string") {
                        self.unreadable("`env -S` splits its argument into a command".into());
                        return None;
                    }
                    if (name == "env" || name == "sudo") && matches!(opt.as_str(), "-C" | "--chdir" | "-D") {
                        // `sudo -C N` closes descriptors; only its `-D` changes directory.
                        if !(name == "sudo" && opt == "-C") && !(name == "env" && opt == "-D") {
                            here = self.cd_target(value.as_ref(), &here);
                        }
                    }
                    if wrapper.stop.contains(&opt.as_str()) {
                        return None;
                    }
                    if wrapper.code.contains(&opt.as_str()) {
                        // `flock F -c CMD`, `script -c CMD`: the command is shell code.
                        match value {
                            Some(Val::Known(code)) => {
                                self.run(&code, here.clone());
                            }
                            Some(Val::Unknown(why)) => {
                                self.unreadable(format!("`{name} {opt}` runs text that can't be read: {why}"))
                            }
                            _ => {}
                        }
                        return None;
                    }
                    if wrapper.file.contains(&opt.as_str())
                        && let Some(v) = &value
                    {
                        self.file(v, &here, &format!("a file `{name}` loads"));
                    }
                    match (name.as_str(), opt.as_str()) {
                        ("systemd-run", "-d" | "--same-dir") => here = cwds.clone(),
                        ("systemd-run", "--working-directory") => here = self.cd_target(value.as_ref(), cwds),
                        ("watch", "-x" | "--exec") => exec = true,
                        _ => {}
                    }
                    k += 1;
                    continue;
                }
                if positional > 0 {
                    positional -= 1;
                    k += 1;
                    continue;
                }
                break;
            }
            if name == "xargs" {
                from_input = true;
            }
            if name == "watch" && !exec {
                // `watch CMD…` hands its words, joined, to `sh -c`.
                let mut code = String::new();
                for w in &words[k..] {
                    match self.value(w, &here) {
                        Val::Known(t) => {
                            code.push_str(&t);
                            code.push(' ');
                        }
                        Val::Opaque => {}
                        Val::Unknown(why) => {
                            self.unreadable(format!("`watch` runs text that can't be read: {why}"));
                            return None;
                        }
                    }
                }
                self.run(&code, here);
                return None;
            }
        }
        let prog = words.get(k)?;
        let text = match self.value(prog, &here) {
            Val::Known(t) => t,
            Val::Opaque => return None,
            Val::Unknown(why) => {
                self.unreadable(format!("the program it runs can't be read: {why}"));
                return None;
            }
        };
        if text.is_empty() {
            return None;
        }
        let args = &words[k + 1..];
        let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
        let kind = interpreter(&text);
        if text.contains(sep) {
            self.file(&Val::Known(text.clone()), &here, "the program");
        } else if matches!(text.as_str(), "cd" | "pushd") {
            return Some(self.cd(args, &here));
        } else if text == "popd" {
            return Some(None);
        } else if text == "eval" {
            let mut code = String::new();
            for w in args {
                match self.value(w, &here) {
                    Val::Known(t) => {
                        code.push_str(&t);
                        code.push(' ');
                    }
                    Val::Opaque => {}
                    Val::Unknown(why) => {
                        self.unreadable(format!("`eval` runs text that can't be read: {why}"));
                        self.tainted = true;
                        return None;
                    }
                }
            }
            let end = self.run(&code, here.clone());
            self.tainted = true;
            return if end == here { None } else { Some(end) };
        } else if matches!(text.as_str(), "export" | "readonly" | "local" | "declare" | "typeset") {
            for w in args {
                if let Some(name) = &w.assign {
                    self.loads(w, &here);
                    let v = self.assigned(w, &here);
                    if name == "PATH" {
                        self.path = Search::from(v.clone());
                    }
                    self.vars.insert(name.clone(), v);
                } else if !matches!(self.value(w, &here), Val::Known(_)) {
                    self.tainted = true;
                }
            }
            return None;
        } else if kind != Some(Kind::Source) && !BUILTINS.contains(&text.as_str()) {
            let path = local_path.clone().unwrap_or_else(|| self.path.clone());
            self.lookup(&text, &path, &here);
        }
        if TAINTS.contains(&text.as_str()) {
            self.tainted = true;
        }
        let name = file_name(&text);
        if text == "trap" {
            self.trap(args, &here);
            return None;
        }
        if name == "find" {
            self.find(args, &here);
            return None;
        }
        if matches!(name.as_str(), "awk" | "gawk" | "mawk" | "nawk" | "sed" | "gsed" | "jq") {
            self.script_options(&name, args, &here);
            return None;
        }
        let Some(kind) = kind else {
            if !BUILTINS.contains(&text.as_str()) && !DATA.contains(&name.as_str()) {
                let program = if text.contains(sep) { files_of(&text, &here) } else { Vec::new() };
                self.unknown_args(&text, &program, args, &cmd.stdin, &here);
            }
            return None;
        };
        self.interpreter(kind, args, &cmd.stdin, &here, local_path, from_input, before);
        if kind == Kind::Source {
            self.tainted = true;
        }
        None
    }

    /// Where `cd ARGS` goes from `cwds`.
    fn cd(&mut self, args: &[Word], cwds: &Cwds) -> Cwds {
        let mut target = None;
        for w in args {
            let prefix = w.prefix();
            if target.is_none() && prefix.starts_with('-') && prefix.len() > 1 && prefix != "--" {
                continue;
            }
            if prefix == "--" && target.is_none() {
                continue;
            }
            target = Some(self.value(w, cwds));
            break;
        }
        let target = match target {
            None => self.var("HOME", cwds),
            Some(Val::Known(t)) if t == "-" => Val::Unknown("`cd -`".into()),
            Some(t) => t,
        };
        let out = self.cd_target(Some(&target), cwds);
        if out.is_none()
            && let Val::Unknown(why) = &target
        {
            self.unreadable(format!("a `cd` to a directory that can't be read: {why}"));
        }
        out
    }

    fn cd_target(&mut self, target: Option<&Val>, cwds: &Cwds) -> Cwds {
        let Some(Val::Known(t)) = target else { return None };
        match place(t, cfg!(windows)) {
            Place::Absolute(p) => return Some(vec![p]),
            // A directory that can't be located: relative paths after the
            // `cd` are then reported as unreadable.
            Place::Unknown(_) => return None,
            Place::Relative => {}
        }
        let p = Path::new(t);
        let cwds = cwds.as_ref()?;
        let mut out: Vec<PathBuf> = cwds.iter().map(|c| c.join(p)).collect();
        // CDPATH: a relative name may be found in another directory.
        if !t.starts_with("./") && !t.starts_with("../") && t != "." && t != ".." {
            match self.var("CDPATH", &Some(cwds.clone())) {
                Val::Known(cdpath) if !cdpath.is_empty() => {
                    for dir in search_entries(&cdpath) {
                        match place(dir, cfg!(windows)) {
                            Place::Absolute(d) => out.push(d.join(p)),
                            Place::Relative => out.extend(cwds.iter().map(|c| c.join(dir).join(p))),
                            Place::Unknown(_) => return None,
                        }
                    }
                }
                Val::Known(_) => {}
                _ => return None,
            }
        }
        Some(out)
    }

    /// A script piped into an interpreter (`cat ./x.sh | sh`): the files the
    /// `cat` right before it names, recorded present or absent (AC113,
    /// AC127). Any other command's output (`echo`, `printf`, `git show`, a
    /// here-document through `cat`) is a script that can't be pinned
    /// (AC129).
    fn piped(&mut self, before: &[Vec<Word>], cwds: &Cwds) {
        let Some(words) = before.last() else { return };
        let program = words.first().map(|w| self.value(w, cwds));
        let Some(Val::Known(program)) = program else {
            self.unreadable("the script piped into it comes from a program that can't be read".into());
            return;
        };
        if file_name(&program) != "cat" {
            self.unreadable(format!(
                "its script is the output of `{program}`, which can't be pinned; name the file (`sh ./x.sh`)"
            ));
            return;
        }
        let mut named = false;
        for w in words.iter().skip(1) {
            match self.value(w, cwds) {
                Val::Known(t) if t == "-" => {
                    self.unreadable("the script piped into it is `cat`'s own input".into());
                    return;
                }
                Val::Known(t) if t.starts_with('-') && t.len() > 1 => {}
                v => {
                    named = true;
                    self.file(&v, cwds, "a file piped into it");
                }
            }
        }
        if !named {
            self.unreadable("the script piped into it is `cat`'s own input (a here-document or a pipe)".into());
        }
    }

    /// An assignment `w` to a variable that makes a program load a file:
    /// its files are recorded, or it is unreadable (AC130).
    fn loads(&mut self, w: &Word, cwds: &Cwds) {
        let Some(name) = w.assign.clone() else { return };
        let file = LOAD_FILE_VARS.contains(&name.as_str());
        if !file && !LOAD_OTHER_VARS.contains(&name.as_str()) {
            return;
        }
        let bare = Word { assign: None, glob: false, ..w.clone() };
        match self.value(&bare, cwds) {
            Val::Known(v) if v.trim().is_empty() => {}
            Val::Known(v) if file => {
                // A list for the loader's variables; one path for the others.
                let list = matches!(name.as_str(), "LD_PRELOAD" | "LD_AUDIT" | "DYLD_INSERT_LIBRARIES");
                let parts: Vec<String> = if !list {
                    vec![v]
                } else if cfg!(windows) {
                    v.split_whitespace().map(str::to_string).collect()
                } else {
                    v.split([':', ' ', '\t']).filter(|p| !p.is_empty()).map(str::to_string).collect()
                };
                for p in parts {
                    self.file(&Val::Known(p), cwds, &format!("a file `{name}` loads"));
                }
            }
            Val::Known(v) => {
                self.unreadable(format!("`{name}={v}` makes a program load code from places Oxgraft can't name"))
            }
            Val::Opaque => {}
            Val::Unknown(why) => {
                self.unreadable(format!("`{name}`, which makes a program load code, can't be read: {why}"))
            }
        }
    }

    /// `trap CODE SIGNAL…`: the code runs later, as a command (AC128).
    fn trap(&mut self, args: &[Word], cwds: &Cwds) {
        let mut rest = args.iter();
        let mut first = rest.next();
        if first.is_some_and(|w| w.is("--")) {
            first = rest.next();
        }
        let Some(w) = first else { return };
        match self.value(w, cwds) {
            // `-p`, `-l`, `-` (reset), or a signal number (reset them all).
            Val::Known(t) if t.starts_with('-') || t.is_empty() || t.chars().all(|c| c.is_ascii_digit()) => {}
            Val::Known(code) => self.traps.push((code, cwds.clone())),
            Val::Opaque => {}
            Val::Unknown(why) => self.unreadable(format!("`trap` runs text that can't be read: {why}")),
        }
    }

    /// `find … -exec CMD … ;` (`-execdir`, `-ok`, `-okdir`): each CMD is a
    /// command, with `{}` a file `find` finds; `-execdir` runs it in that
    /// file's directory (AC128).
    fn find(&mut self, args: &[Word], cwds: &Cwds) {
        let mut i = 0;
        while i < args.len() {
            let Val::Known(t) = self.value(&args[i], cwds) else {
                i += 1;
                continue;
            };
            if !matches!(t.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                i += 1;
                continue;
            }
            let mut words: Vec<Word> = Vec::new();
            let mut j = i + 1;
            while let Some(w) = args.get(j) {
                let last_found = words.last().is_some_and(|l: &Word| l.parts == [Part::Found]);
                if w.literal() == ";" || (w.literal() == "+" && last_found) {
                    break;
                }
                words.push(if w.literal().contains("{}") {
                    Word { parts: vec![Part::Found], ..Word::default() }
                } else {
                    w.clone()
                });
                j += 1;
            }
            let here = if t.ends_with("dir") { None } else { cwds.clone() };
            self.command(Cmd { words, stdin: None }, &here, &[]);
            i = j + 1;
        }
    }

    /// `awk`, `sed` and `jq`: the program text is inline, but `-f FILE` runs
    /// a file, and a library directory (`jq -L`, `gawk -l`) can't be named
    /// (AC131). Other words are data.
    fn script_options(&mut self, name: &str, args: &[Word], cwds: &Cwds) {
        let awk = name.ends_with("awk");
        let files: &[&str] = if awk {
            &["-f", "--file", "-i", "--include", "-E", "--exec"]
        } else if name == "jq" {
            &["-f", "--from-file"]
        } else {
            &["-f", "--file"]
        };
        let dirs: &[&str] = if awk {
            &["-l", "--load"]
        } else if name == "jq" {
            &["-L", "--library-path"]
        } else {
            NO
        };
        for (i, w) in args.iter().enumerate() {
            let Val::Known(t) = self.value(w, cwds) else { continue };
            if t == "--" {
                break;
            }
            let (opt, attached) = match t.split_once('=') {
                Some((o, v)) if t.starts_with("--") => (o.to_string(), Some(v.to_string())),
                _ if !t.starts_with("--") && t.len() > 2 && t.starts_with('-') && t.is_char_boundary(2) => {
                    (t[..2].to_string(), Some(t[2..].to_string()))
                }
                _ => (t.clone(), None),
            };
            if dirs.contains(&opt.as_str()) {
                self.unreadable(format!("`{name} {opt}` loads code from a directory Oxgraft can't pin"));
            } else if files.contains(&opt.as_str()) {
                let v = match attached {
                    Some(a) => Val::Known(a),
                    None => args.get(i + 1).map_or(Val::Known(String::new()), |w| self.value(w, cwds)),
                };
                self.file(&v, cwds, &format!("the script `{name}` runs"));
            }
        }
    }

    /// The words given to a program the scan doesn't know: a path among them
    /// is kept apart for strict hooks; a known interpreter among them runs as
    /// one (`uv run python x.py`); a known data program ends them (`npx
    /// prettier …`); `find`'s `{}` is unreadable (AC128, AC132).
    fn unknown_args(&mut self, program: &str, files: &[PathBuf], args: &[Word], stdin: &Option<Stdin>, cwds: &Cwds) {
        let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
        for (i, w) in args.iter().enumerate() {
            if w.parts.contains(&Part::Found) {
                self.unreadable(format!(
                    "`{program}` is given a file `find` finds, and Oxgraft doesn't know whether it runs it"
                ));
                return;
            }
            let bare = Word { assign: None, glob: if w.assign.is_some() { false } else { w.glob }, ..w.clone() };
            let Val::Known(text) = self.value(&bare, cwds) else { continue };
            let mut t = text.as_str();
            if t.starts_with('-') {
                match t.split_once('=') {
                    Some((_, v)) => t = v,
                    None => continue,
                }
            }
            if w.assign.is_none() && !t.contains(sep) {
                if interpreter(t).is_some_and(|k| k != Kind::Source) {
                    self.command(Cmd { words: args[i..].to_vec(), stdin: stdin.clone() }, cwds, &[]);
                    return;
                }
                if DATA.contains(&file_name(t).as_str()) {
                    return;
                }
            }
            if !path_like(t, cwds) {
                continue;
            }
            let given = |path: PathBuf| Given { path, program: program.to_string(), program_files: files.to_vec() };
            match place(t, cfg!(windows)) {
                Place::Absolute(p) => self.out.args.push(given(p)),
                Place::Relative => match cwds {
                    Some(dirs) => {
                        for d in dirs {
                            self.out.args.push(given(d.join(t)));
                        }
                    }
                    None => self
                        .out
                        .strict_unreadable
                        .push(format!("`{program}` is given `{t}`, relative to a directory that can't be read")),
                },
                Place::Unknown(why) => self
                    .out
                    .strict_unreadable
                    .push(format!("`{program}` is given `{t}`, which can't be located: {why}")),
            }
        }
    }

    /// Read an interpreter's options: what it runs.
    #[allow(clippy::too_many_arguments)]
    fn interpreter(
        &mut self,
        kind: Kind,
        args: &[Word],
        stdin: &Option<Stdin>,
        cwds: &Cwds,
        local_path: Option<Search>,
        from_input: bool,
        before: &[Vec<Word>],
    ) {
        let o = opts(kind);
        let mut here = cwds.clone();
        let mut code_next = false;
        let mut stdin_flag = false;
        let mut first_positional = true;
        let mut uncertain = false;
        let mut script = None;
        let mut i = 0;
        let eq = |list: &[&str], s: &str| {
            if kind == Kind::Pwsh { list.iter().any(|l| l.eq_ignore_ascii_case(s)) } else { list.contains(&s) }
        };
        while i < args.len() {
            let w = &args[i];
            let val = self.value(w, &here);
            let text = match &val {
                Val::Known(t) => t.clone(),
                _ if w.prefix().starts_with('-') && kind != Kind::Source => w.prefix(),
                _ => {
                    script = Some(if code_next { Script::ShellCode(i) } else { Script::File(i) });
                    break;
                }
            };
            if kind == Kind::Source {
                script = Some(Script::File(i));
                break;
            }
            if text == "--" || (text == "-" && matches!(kind, Kind::Shell | Kind::Fish)) {
                i += 1;
                if i < args.len() {
                    script = Some(if code_next { Script::ShellCode(i) } else { Script::File(i) });
                }
                break;
            }
            if text == "-" {
                script = Some(Script::Stdin);
                break;
            }
            let option = (text.starts_with('-') || (kind == Kind::Shell && text.starts_with('+'))) && text.len() > 1;
            if !option && uncertain {
                // The word taken for the script may have been an unknown
                // option's value: the next one may be the script.
                if let Some(w) = args.get(i + 1) {
                    let v = self.value(w, &here);
                    if matches!(&v, Val::Known(t) if !t.starts_with('-')) {
                        self.file(&v, &here, "a word after an unknown option");
                    }
                }
            }
            if !option {
                if kind == Kind::Deno && first_positional {
                    first_positional = false;
                    match text.as_str() {
                        "run" | "test" | "bench" | "x" | "exec" => {
                            i += 1;
                            continue;
                        }
                        "eval" => {
                            script = Some(Script::Code);
                            break;
                        }
                        _ => {}
                    }
                }
                script = Some(if code_next {
                    Script::ShellCode(i)
                } else if stdin_flag {
                    Script::Stdin
                } else {
                    Script::File(i)
                });
                break;
            }
            let long = text.starts_with("--");
            if o.clustered && !long {
                let letters: Vec<char> = text[1..].chars().collect();
                let mut stop = None;
                for (n, ch) in letters.iter().enumerate() {
                    let c = ch.to_string();
                    let rest: String = letters[n + 1..].iter().collect();
                    let take = |s: &mut Self, i: &mut usize| -> Val {
                        if rest.is_empty() {
                            *i += 1;
                            args.get(*i).map_or(Val::Known(String::new()), |w| s.value(w, &here))
                        } else {
                            Val::Known(rest.clone())
                        }
                    };
                    if o.code.contains(&c.as_str()) {
                        if kind == Kind::Shell {
                            code_next = true;
                            continue;
                        }
                        let v = take(self, &mut i);
                        stop = Some(if kind == Kind::Fish { Script::ShellText(v) } else { Script::Code });
                        break;
                    }
                    if o.module.contains(&c.as_str()) {
                        stop = Some(Script::Module(take(self, &mut i)));
                        break;
                    }
                    if o.file.contains(&c.as_str()) {
                        let v = take(self, &mut i);
                        self.file(&v, &here, "a file it loads");
                        break;
                    }
                    if o.chdir.contains(&c.as_str()) {
                        let v = take(self, &mut i);
                        here = self.cd_target(Some(&v), &here);
                        break;
                    }
                    if o.value.contains(&c.as_str()) {
                        let _ = take(self, &mut i);
                        break;
                    }
                    if o.attached.contains(&c.as_str()) {
                        break;
                    }
                    if o.stdin.contains(&c.as_str()) {
                        stdin_flag = true;
                    }
                }
                if let Some(s) = stop {
                    script = Some(s);
                    break;
                }
                i += 1;
                continue;
            }
            let (name, attached) = match text.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (text.clone(), None),
            };
            let take = |s: &mut Self, i: &mut usize| -> Val {
                match &attached {
                    Some(a) => Val::Known(a.clone()),
                    None => {
                        *i += 1;
                        args.get(*i).map_or(Val::Known(String::new()), |w| s.value(w, &here))
                    }
                }
            };
            if eq(o.code, &name) {
                let v = take(self, &mut i);
                script = Some(if kind == Kind::Fish { Script::ShellText(v) } else { Script::Code });
                break;
            }
            if eq(o.file, &name) {
                let v = take(self, &mut i);
                if kind == Kind::Pwsh {
                    self.file(&v, &here, "the script");
                    return;
                }
                self.file(&v, &here, "a file it loads");
            } else if eq(o.chdir, &name) {
                let v = take(self, &mut i);
                here = self.cd_target(Some(&v), &here);
            } else if eq(o.value, &name) {
                let _ = take(self, &mut i);
            } else if eq(o.flags, &name) || attached.is_some() || !o.unknown_takes_value {
            } else {
                // An option this scan doesn't know may take the next word as
                // its value: the word after the script is recorded too.
                uncertain = true;
            }
            i += 1;
        }
        let mut script = script.unwrap_or(if code_next { Script::Code } else { Script::Stdin });
        // A script named by a descriptor path: stdin's is stdin; another
        // descriptor can't be named (AC129).
        if let Script::File(at) = script
            && let Val::Known(t) = self.value(&args[at], &here)
        {
            if matches!(t.as_str(), "/dev/stdin" | "/dev/fd/0" | "/proc/self/fd/0") && kind != Kind::Source {
                script = Script::Stdin;
            } else if t.starts_with("/dev/fd/") || t.starts_with("/proc/") || t == "/dev/stdin" {
                self.unreadable(format!("the script `{t}` is a descriptor, which can't be pinned"));
                return;
            }
        }
        match script {
            Script::File(at) => {
                let val = self.value(&args[at], &here);
                self.file(&val, &here, "the script");
                // `sh x.sh` and `. x.sh` also look for a bare name on `PATH`.
                if let Val::Known(t) = &val
                    && matches!(kind, Kind::Shell | Kind::Source)
                    && !t.contains('/')
                {
                    let path = local_path.clone().unwrap_or_else(|| self.path.clone());
                    self.lookup(t, &path, &here);
                }
            }
            Script::ShellCode(at) => match self.value(&args[at], &here) {
                Val::Known(code) => {
                    self.run(&code, here);
                }
                Val::Opaque => {}
                Val::Unknown(why) => self.unreadable(format!("the command string can't be read: {why}")),
            },
            Script::ShellText(v) => match v {
                Val::Known(code) => {
                    self.run(&code, here);
                }
                Val::Opaque => {}
                Val::Unknown(why) => self.unreadable(format!("the command string can't be read: {why}")),
            },
            Script::Code => {}
            Script::Module(v) => match v {
                Val::Known(module) if !module.is_empty() => {
                    let rel = module.replace('.', "/");
                    let parts: Vec<&str> = module.split('.').collect();
                    for n in 1..parts.len() {
                        let pkg = parts[..n].join("/");
                        self.file(&Val::Known(format!("{pkg}/__init__.py")), &here, "the module");
                    }
                    for f in [format!("{rel}.py"), format!("{rel}/__init__.py"), format!("{rel}/__main__.py")] {
                        self.file(&Val::Known(f), &here, "the module");
                    }
                }
                Val::Known(_) | Val::Opaque => {}
                Val::Unknown(why) => self.unreadable(format!("the module it runs can't be read: {why}")),
            },
            Script::Stdin if kind == Kind::Source => {}
            Script::Stdin => {
                if from_input {
                    self.unreadable("its script comes from `xargs` input".into());
                    return;
                }
                match stdin {
                    Some(Stdin::File(w)) => {
                        let v = self.value(w, &here);
                        self.file(&v, &here, "the script it reads on stdin");
                    }
                    Some(Stdin::Text(w)) if matches!(kind, Kind::Shell | Kind::Fish) => match self.value(w, &here) {
                        Val::Known(code) => {
                            self.run(&code, here);
                        }
                        Val::Opaque => {}
                        Val::Unknown(why) => self.unreadable(format!("the script on stdin can't be read: {why}")),
                    },
                    Some(Stdin::Here(body)) if matches!(kind, Kind::Shell | Kind::Fish) => {
                        let body = body.clone();
                        self.run(&body, here);
                    }
                    Some(Stdin::Dup) => {
                        self.unreadable("its script comes from another file descriptor (`<&N`)".into());
                    }
                    Some(_) => {}
                    None if !before.is_empty() => self.piped(before, &here),
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the test directories start with: a drive on Windows, where a
    /// path needs one to be absolute (a driveless `/s` is unreadable there,
    /// SPEC-0005 AC124).
    const ROOT: &str = if cfg!(windows) { "C:" } else { "" };

    fn env_lookup(name: &str) -> Option<Option<String>> {
        match name {
            "HOME" => Some(Some(format!("{ROOT}/home/u"))),
            "TOOLS" => Some(Some(format!("{ROOT}/opt/tools"))),
            "SECRET_TOKEN" => None,
            _ => Some(None),
        }
    }

    fn scan_in(command: &str, path: Option<&str>) -> HookFiles {
        let (start, workspace) = (PathBuf::from(format!("{ROOT}/s")), PathBuf::from(format!("{ROOT}/w")));
        let env = ScanEnv { start: &start, workspace: &workspace, path: path.map(str::to_string), lookup: &env_lookup };
        scan(command, &env)
    }

    /// The files `command` runs, started in `/s` with workspace `/w` and no
    /// `PATH` (so bare programs add nothing); `/` separated, without `ROOT`.
    fn files(command: &str) -> Vec<String> {
        let out = scan_in(command, None);
        assert!(out.unreadable.is_empty(), "{command}: {:?}", out.unreadable);
        out.files
            .iter()
            .map(|p| {
                let p = p.to_string_lossy().replace('\\', "/");
                p.strip_prefix(ROOT).unwrap_or(&p).to_string()
            })
            .collect()
    }

    fn unreadable(command: &str) -> Vec<String> {
        scan_in(command, None).unreadable
    }

    // SPEC-0005 AC113: the forms read before still are.
    #[test]
    fn simple_forms() {
        assert_eq!(files("sh ./hook.sh"), ["/s/./hook.sh"]);
        assert_eq!(files("./scripts/lint.sh --fix"), ["/s/./scripts/lint.sh"]);
        assert_eq!(files("python3 -u tools/check.py arg"), ["/s/tools/check.py"]);
        assert_eq!(files("FOO=1 env BAR=2 bash hook.sh && node x/y.js"), ["/s/hook.sh", "/s/x/y.js"]);
        assert_eq!(files(". ./env.sh; cargo fmt --all"), ["/s/./env.sh"]);
        assert!(files("cargo fmt --all").is_empty());
        assert!(files("sh -c 'echo hi'").is_empty() && files("echo done >> log.txt").is_empty());
    }

    // SPEC-0005 AC120 (review fix, iteration 730): each form the review found.
    #[test]
    fn forms_the_review_found() {
        // Oxgraft's own variables, in both spellings, quoted or not.
        assert_eq!(files(r#"sh "$OXGRAFT_WORKSPACE/hook.sh""#), ["/w/hook.sh"]);
        assert_eq!(files("sh ${OXGRAFT_WORKSPACE}/hook.sh"), ["/w/hook.sh"]);
        // A leading `cd`.
        assert_eq!(files(r#"cd "$OXGRAFT_WORKSPACE" && ./x.sh"#), ["/w/./x.sh"]);
        assert_eq!(files("cd scripts && sh fmt.sh"), ["/s/scripts/fmt.sh"]);
        // `;` after a `cd`: the next command runs there, or where it was if `cd` failed.
        assert_eq!(files("cd scripts; sh fmt.sh"), ["/s/scripts/fmt.sh", "/s/fmt.sh"]);
        assert_eq!(files("cd scripts && sh a.sh; sh b.sh"), ["/s/scripts/a.sh", "/s/scripts/b.sh", "/s/b.sh"]);
        assert_eq!(files("(cd scripts && sh a.sh); sh b.sh"), ["/s/scripts/a.sh", "/s/b.sh"]);
        // Shell options, with and without values.
        assert_eq!(files("sh -e ./x"), ["/s/./x"]);
        assert_eq!(files("bash -o pipefail ./x"), ["/s/./x"]);
        assert_eq!(files("bash -eo pipefail ./x"), ["/s/./x"]);
        assert_eq!(files("bash --norc --rcfile ./rc ./x"), ["/s/./rc", "/s/./x"]);
        // Quoting.
        assert_eq!(files(r#"sh "./my hook.sh""#), ["/s/./my hook.sh"]);
        assert_eq!(files(r"sh ./my\ hook.sh"), ["/s/./my hook.sh"]);
        // Wrappers and their options.
        assert_eq!(files("timeout 10 ./x"), ["/s/./x"]);
        assert_eq!(files("timeout -k 5 -s KILL 10s sh ./x"), ["/s/./x"]);
        assert_eq!(files("nice -n 5 ./x"), ["/s/./x"]);
        assert_eq!(files("time -p ./x"), ["/s/./x"]);
        assert_eq!(files("env -i ./x"), ["/s/./x"]);
        assert_eq!(files("env -C sub ./x"), ["/s/sub/./x"]);
        assert_eq!(files("xargs sh ./x"), ["/s/./x"]);
        assert_eq!(files("nohup stdbuf -o0 ./x"), ["/s/./x"]);
        assert_eq!(files("nice -5 xargs -0r -n 1 sh ./x"), ["/s/./x"]);
        assert_eq!(files("env - PATH=/bin ./x"), ["/s/./x"]);
        // An unknown interpreter option: the word after it is recorded too.
        assert_eq!(files("node --unknown v x.js arg"), ["/s/x.js", "/s/v"]);
        // Reserved words start a command.
        assert_eq!(files("if true; then sh ./x; fi"), ["/s/./x"]);
        assert_eq!(files("while false; do ./y; done; { ./z; }"), ["/s/./y", "/s/./z"]);
        assert_eq!(files("! ./x"), ["/s/./x"]);
        // `case`: patterns are not commands; what each runs is.
        assert_eq!(
            files("case \"$OXGRAFT_TOOL_INPUT\" in *deploy*) echo '{}';; (a|b) ./x;;\n *) sh y.sh ;; esac; ./z"),
            ["/s/./x", "/s/y.sh", "/s/./z"]
        );
        // A script on stdin.
        assert_eq!(files("sh < ./x"), ["/s/./x"]);
        assert_eq!(files("bash -s arg < ./x"), ["/s/./x"]);
        assert!(files("jq . < data.json").is_empty(), "a data file is not a script");
        // Interpreter options that take a value.
        assert_eq!(files("python3 -W ignore x.py"), ["/s/x.py"]);
        assert_eq!(files("python3 -Wignore -X dev x.py"), ["/s/x.py"]);
        assert_eq!(files("ruby -I lib -C sub x.rb"), ["/s/sub/x.rb"]);
        assert_eq!(files("perl -I lib -Mstrict x.pl"), ["/s/x.pl"]);
        assert_eq!(files("node --require ./setup.js x.js"), ["/s/./setup.js", "/s/x.js"]);
        assert_eq!(files("deno run -A x.ts"), ["/s/x.ts"]);
        assert_eq!(files("pwsh -NoProfile -File ./x.ps1"), ["/s/./x.ps1"]);
    }

    // SPEC-0005 AC120: code given inline runs no file, but a shell's command
    // string is read as a command too; so are here-documents and `eval`.
    #[test]
    fn inline_code() {
        assert!(files("python3 -c 'print(1)'").is_empty() && files("node -e 'x()'").is_empty());
        assert!(files("perl -e 'print 1'").is_empty() && files("ruby -e 'p 1'").is_empty());
        assert_eq!(files("sh -c './x.sh --fix'"), ["/s/./x.sh"]);
        assert_eq!(files("bash -ec 'cd sub && ./x'"), ["/s/sub/./x"]);
        assert_eq!(files("sh <<'EOF'\n./x.sh\nEOF\n"), ["/s/./x.sh"]);
        assert_eq!(files("sh <<< './x.sh'"), ["/s/./x.sh"]);
        assert_eq!(files("eval ./x.sh"), ["/s/./x.sh"]);
        assert_eq!(files("echo $(./gen.sh)"), ["/s/./gen.sh"]);
        assert_eq!(files("echo `./gen.sh`"), ["/s/./gen.sh"]);
        // A module: the files it may be, relative to where it starts.
        assert_eq!(
            files("python3 -m tools.check"),
            ["/s/tools/__init__.py", "/s/tools/check.py", "/s/tools/check/__init__.py", "/s/tools/check/__main__.py"]
        );
    }

    // SPEC-0005 AC120: variables, `~`, assignments.
    #[test]
    fn variables() {
        assert_eq!(files("sh $TOOLS/x.sh"), ["/opt/tools/x.sh"]);
        assert_eq!(files("sh ~/x.sh"), ["/home/u/x.sh"]);
        assert_eq!(files("D=sub; sh $D/x.sh"), ["/s/sub/x.sh"]);
        assert_eq!(files("export D=sub; sh \"$D/x.sh\""), ["/s/sub/x.sh"]);
        // An unset variable is empty, as in `sh` (on Windows `/x.sh` is
        // under Git Bash's own root: unreadable, SPEC-0005 AC124).
        if cfg!(windows) {
            assert!(!unreadable("sh $NOPE/x.sh").is_empty());
        } else {
            assert_eq!(files("sh $NOPE/x.sh"), ["/x.sh"]);
        }
        // What Oxgraft sets for each call never names a workspace file.
        assert!(files(r#"jq . < "$OXGRAFT_TOOL_INPUT_FILE""#).is_empty());
        assert!(files(r#"echo "$OXGRAFT_TOOL" "$1" >> log"#).is_empty());
    }

    // SPEC-0005 AC121: what can't be read where a file could run is reported.
    #[test]
    fn unreadable_forms() {
        for command in [
            "sh $(git rev-parse --show-toplevel)/x.sh",
            "sh \"$1\"",
            "sh $SECRET_TOKEN/x.sh",
            "X=$(pwd); sh $X/x.sh",
            "read d; sh $d/x.sh",
            ". ./env.sh; sh $HOME/x.sh",
            "sh ./scripts/*.sh",
            "cd \"$1\" && ./x.sh",
            "cd - && ./x.sh",
            "echo ./x | xargs sh",
            "env -S 'sh ./x'",
            "xargs -J % sh ./x",
            "timeout --frobnicate 5 ./x",
            "sh ~bob/x.sh",
            "cat \"$1\" | sh",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        // An absolute path after an unknown `cd` is still known. On Windows
        // `/opt/x.sh` has no drive (Git Bash maps it under its own root), so
        // it stays unknown there: reported, never guessed.
        let out = scan_in("cd \"$1\" && /opt/x.sh", None);
        if cfg!(windows) {
            assert!(out.files.is_empty() && !out.unreadable.is_empty(), "{out:?}");
        } else {
            assert_eq!(out.files, [PathBuf::from("/opt/x.sh")]);
        }
    }

    // SPEC-0005 AC124 (iteration 740): on Windows a path word is read as
    // Git Bash reads it. The mapping is tested here on every platform.
    #[test]
    fn git_bash_paths_map_to_windows_paths() {
        assert_eq!(msys_to_windows("/c/Users/me/ws/hook.sh"), Some(PathBuf::from(r"C:\Users\me\ws\hook.sh")));
        assert_eq!(msys_to_windows("/d"), Some(PathBuf::from(r"D:\")));
        assert_eq!(msys_to_windows("/c//x/"), Some(PathBuf::from(r"C:\x\")));
        for s in ["/opt/x.sh", "/usr", "/cd/x", "c/x", "//c/x", "/", "", "/1/x", "/é/x", r"/c\x"] {
            assert_eq!(msys_to_windows(s), None, "{s}");
        }
        let abs = |s: &str| Place::Absolute(PathBuf::from(s));
        assert_eq!(place("/c/ws/x.sh", true), abs(r"C:\ws\x.sh"));
        assert_eq!(place(r"C:\ws/x.sh", true), abs(r"C:\ws\x.sh"));
        assert_eq!(place("c:/ws/x.sh", true), abs(r"C:\ws\x.sh"));
        // A canonical workspace is verbatim; `$OXGRAFT_WORKSPACE/x.sh` adds a `/`.
        assert_eq!(place(r"\\?\C:\ws/x.sh", true), abs(r"C:\ws\x.sh"));
        assert_eq!(place(r"\\?\UNC\srv\share\x.sh", true), abs(r"\\srv\share\x.sh"));
        assert_eq!(place("//srv/share/x.sh", true), abs(r"\\srv\share\x.sh"));
        assert_eq!(place(r"\\srv\share", true), abs(r"\\srv\share"));
        for s in [
            "/opt/x.sh",
            "/tmp",
            "/home/u/x",
            "/usr/bin/env",
            "/",
            r"\x.sh",
            "//srv",
            "//",
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\x",
            "C:x.sh",
            "C:",
        ] {
            assert!(matches!(place(s, true), Place::Unknown(_)), "{s}");
        }
        for s in ["x.sh", "./x.sh", r"scripts\x.sh", "ab:c", ""] {
            assert_eq!(place(s, true), Place::Relative, "{s}");
        }
        // Elsewhere only a leading `/` makes a path absolute, as before.
        assert_eq!(place("/opt/x.sh", false), abs("/opt/x.sh"));
        assert_eq!(place("/c/x", false), abs("/c/x"));
        assert_eq!(place("C:/x", false), Place::Relative);
        // The scan uses it for programs, scripts, redirections and `cd`.
        // (`files` drops the `C:` the Windows test directories start with.)
        let got = [files("sh /c/ws/hook.sh"), files("cd /c/ws && ./x.sh"), files("sh < /c/ws/x.sh")];
        if cfg!(windows) {
            assert_eq!(got, [["/ws/hook.sh"], ["/ws/./x.sh"], ["/ws/x.sh"]]);
            assert!(!unreadable("cd /opt && ./x.sh").is_empty());
            assert!(!unreadable("/usr/bin/env sh ./x.sh").is_empty());
        } else {
            assert_eq!(got, [["/c/ws/hook.sh"], ["/c/ws/./x.sh"], ["/c/ws/x.sh"]]);
        }
    }

    // SPEC-0005 AC125 (iteration 741): the Windows `PATH` a hook gets is read
    // as Git Bash shows it (`:`-separated, `/c/...`), so `PATH=/c/bin:$PATH`
    // in the command splits the way `sh` splits it.
    #[test]
    fn windows_path_lists_read_as_git_bash_shows_them() {
        assert_eq!(
            windows_path_to_msys(r"C:\Windows\system32;d:\tools;bin;;C:\Program Files\Git\cmd").as_deref(),
            Some("/c/Windows/system32:/d/tools:bin:/c/Program Files/Git/cmd")
        );
        assert_eq!(
            windows_path_to_msys(r#""C:\a;b";\\?\C:\x;\\srv\share\bin"#).as_deref(),
            Some("/c/a;b:/c/x://srv/share/bin")
        );
        assert_eq!(windows_path_to_msys("").as_deref(), Some(""));
        // A `:` that isn't a drive's would split differently: unknown.
        assert_eq!(windows_path_to_msys(r"C:x;D:\y"), None);
        assert_eq!(windows_path_to_msys("/bin:bin:"), None);
        // Each entry then maps back as a word does.
        let entries: Vec<Place> = search_entries("/c/Windows:/opt/bin:bin").map(|e| place(e, true)).collect();
        assert_eq!(entries[0], Place::Absolute(PathBuf::from(r"C:\Windows")));
        assert!(matches!(entries[1], Place::Unknown(_)));
        assert_eq!(entries[2], Place::Relative);
        if cfg!(windows) {
            // A program looked up past an entry that can't be located is unreadable.
            assert!(!scan_in("lint", Some("C:\\nope-oxgraft-1;\\\\.\\pipe\\x")).unreadable.is_empty());
        }
    }

    /// The paths given to programs the scan doesn't know, `/`-separated,
    /// without `ROOT`; and why some can't be named.
    fn args(command: &str) -> (Vec<String>, Vec<String>) {
        let out = scan_in(command, None);
        assert!(out.unreadable.is_empty(), "{command}: {:?}", out.unreadable);
        let args = out
            .args
            .iter()
            .map(|g| {
                let p = &g.path;
                let p = p.to_string_lossy().replace('\\', "/");
                p.strip_prefix(ROOT).unwrap_or(&p).to_string()
            })
            .collect();
        (args, out.strict_unreadable)
    }

    // SPEC-0005 AC127 (review-regress5, iteration 742): a script piped in
    // that is absent is recorded too, so it is pinned as absent.
    #[test]
    fn absent_piped_scripts_are_recorded() {
        assert_eq!(files("cat ./absent-oxgraft.sh | sh"), ["/s/./absent-oxgraft.sh"]);
        assert_eq!(files("cat a.sh b.sh | bash -s"), ["/s/a.sh", "/s/b.sh"]);
    }

    // SPEC-0005 AC128 (iteration 742): `trap`, `find -exec`, `coproc` and
    // `function` bodies are commands.
    #[test]
    fn trap_find_coproc_and_function_bodies_are_commands() {
        assert_eq!(files("trap ./x EXIT; true"), ["/s/./x"]);
        assert_eq!(files("trap 'sh ./x' EXIT INT"), ["/s/./x"]);
        assert_eq!(files("trap -- 'rm -f t' EXIT; ./y"), ["/s/./y"]);
        assert!(files("trap - EXIT").is_empty() && files("trap -p").is_empty() && files("trap 1 2").is_empty());
        // A trap runs when the shell ends: where it may be then counts too.
        assert_eq!(files("trap ./x EXIT; cd sub"), ["/s/sub/./x", "/s/./x"]);
        assert_eq!(files(r"find . -name '*.rs' -exec ./fmt.sh \;"), ["/s/./fmt.sh"]);
        assert_eq!(files(r"find . -exec rustfmt {} +"), Vec::<String>::new());
        assert_eq!(files(r#"find src -type f -execdir "$OXGRAFT_WORKSPACE/x" \; -print"#), ["/w/x"]);
        assert_eq!(files(r#"find . -exec sh -c 'prettier --write "$1"' _ {} \;"#), Vec::<String>::new());
        assert_eq!(files("coproc ./x"), ["/s/./x"]);
        assert_eq!(files("coproc fmt { ./x; }"), ["/s/./x"]);
        assert_eq!(files("function f { ./x.sh; }; f"), ["/s/./x.sh"]);
        assert_eq!(files("function f() { ./x.sh; }; f"), ["/s/./x.sh"]);
        assert_eq!(files("f() { ./x.sh; }; f"), ["/s/./x.sh"]);
        for command in [
            r"find . -name x -exec sh {} \;",
            r"find . -exec {} \;",
            r"find . -exec ./run-all {} +",
            r"find . -ok bash {} \;",
            "trap \"$1\" EXIT",
            "trap \"$(cat t)\" EXIT",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
    }

    // SPEC-0005 AC129 (iteration 742): a script on stdin that is not a file
    // (a pipe from anything but `cat FILE`, a here-document or text piped
    // through `cat`, another descriptor) and a process substitution used as
    // a script are unreadable; `/dev/stdin` is stdin.
    #[test]
    fn stdin_that_is_not_a_file_is_unreadable() {
        for command in [
            "cat <<EOF | sh\n./x\nEOF\n",
            "echo ./x | sh",
            "printf './x' | sh",
            "printf './x' | python3",
            "git show HEAD:x.sh | bash",
            "curl -fsS https://example.com/x | sh",
            "cat x.sh | tee log | sh",
            "bash <(cat ./x)",
            "source <(cat ./x)",
            ". <(./gen)",
            "exec 3< ./x; sh <&3",
            "sh <&3",
            "sh /dev/fd/3",
            "sh /proc/self/fd/3",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        // The command inside a process substitution is a command too.
        assert!(scan_in("diff <(./gen a) b.txt", None).files.iter().any(|f| f.ends_with("gen")));
        assert!(files("diff <(sort a) <(sort b)").is_empty(), "process substitutions as data");
        assert_eq!(files("sh /dev/stdin < ./x"), ["/s/./x"]);
        assert_eq!(files("bash /dev/fd/0 < ./x"), ["/s/./x"]);
        // A descriptor other than 0 opened on a file is not stdin.
        assert!(files("sh 3< ./x").is_empty());
        assert_eq!(files("sh 0< ./x"), ["/s/./x"]);
    }

    // SPEC-0005 AC130 (iteration 742): variables that make a program load a
    // file: pinned when the value names files, unreadable when it can't.
    #[test]
    fn variables_that_load_files() {
        assert_eq!(files("BASH_ENV=./rc bash -c true"), ["/s/./rc"]);
        assert_eq!(files("ENV=./rc sh -i"), ["/s/./rc"]);
        assert_eq!(files("LD_PRELOAD=./x.so true"), ["/s/./x.so"]);
        assert_eq!(files("LD_PRELOAD='./a.so ./b.so' true"), ["/s/./a.so", "/s/./b.so"]);
        assert_eq!(files("export PYTHONSTARTUP=./s.py; python3"), ["/s/./s.py"]);
        assert_eq!(files("env DYLD_INSERT_LIBRARIES=./x.dylib ls"), ["/s/./x.dylib"]);
        for command in [
            "NODE_OPTIONS='--require ./x.js' node -e 1",
            "PERL5OPT=-Mx perl -e 1",
            "RUBYOPT=-r./x ruby -e 1",
            "PYTHONPATH=. python3 -c 'import x'",
            "export LD_LIBRARY_PATH=./lib; true",
            "env PROMPT_COMMAND=./x bash -i",
            "BASH_ENV=\"$1\" bash -c true",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        assert!(files("NODE_OPTIONS= node x.js") == ["/s/x.js"], "an empty value loads nothing");
    }

    // SPEC-0005 AC131 (iteration 742): more wrappers, read with their options.
    #[test]
    fn more_wrappers() {
        assert_eq!(files("flock /tmp/l ./x"), ["/s/./x"]);
        assert_eq!(files("flock -n -w 5 /tmp/l sh ./x"), ["/s/./x"]);
        assert_eq!(files("flock /tmp/l -c './x --fix'"), ["/s/./x"]);
        assert_eq!(files("strace -f -o /tmp/t ./x"), ["/s/./x"]);
        assert_eq!(files("chrt -f 10 ./x"), ["/s/./x"]);
        assert!(files("chrt -p 10 123").is_empty());
        assert_eq!(files("taskset -c 0-3 ./x"), ["/s/./x"]);
        assert_eq!(files("taskset 0x1 ./x"), ["/s/./x"]);
        assert_eq!(files("fakeroot -- ./x"), ["/s/./x"]);
        assert_eq!(files("fakeroot -l ./lib.so ./x"), ["/s/./lib.so", "/s/./x"]);
        assert_eq!(files("caffeinate -i ./x"), ["/s/./x"]);
        assert_eq!(files("arch -x86_64 ./x"), ["/s/./x"]);
        assert_eq!(files("arch -arm64 -e A=1 sh ./x"), ["/s/./x"]);
        assert_eq!(files("script -qc ./x /dev/null"), ["/s/./x"]);
        assert_eq!(files("script -q -c 'sh ./x' log"), ["/s/./x"]);
        assert_eq!(files("script -q /dev/null ./x"), ["/s/./x"], "BSD: the command after the file");
        assert_eq!(files("busybox sh ./x"), ["/s/./x"]);
        assert_eq!(files("watch -n 5 ./x"), ["/s/./x"]);
        assert_eq!(files("watch 'sh ./x | head'"), ["/s/./x"]);
        assert_eq!(files("watch -x sh ./x"), ["/s/./x"]);
        assert_eq!(files("systemd-run --user -d ./x"), ["/s/./x"]);
        assert_eq!(files("awk -f ./x.awk data.txt"), ["/s/./x.awk"]);
        assert_eq!(files("gawk --file=./x.awk -v a=1 data"), ["/s/./x.awk"]);
        assert_eq!(files("sed -f ./x.sed -i data"), ["/s/./x.sed"]);
        assert_eq!(files("jq -f ./q.jq data.json"), ["/s/./q.jq"]);
        assert!(files("awk '{print $1}' data/x.txt").is_empty() && files("sed -i 's/a/b/' src/x.rs").is_empty());
        for command in ["systemd-run --user ./x", "jq -L ./lib -n 'import \"m\" as m; 1'", "strace --frob ./x"] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
    }

    // SPEC-0005 AC132 (iteration 742): what a program the scan doesn't know
    // is given that names a path is kept apart (strict hooks refuse one the
    // agent can write); a bare `.`, a glob, a directory pattern, a URL or a
    // package name is data, and so is what a known formatter or a data
    // program is given. An interpreter named among the words runs as one.
    #[test]
    fn paths_given_to_unknown_programs_are_kept_apart() {
        let (a, _) = args("uv run ./x.py");
        assert_eq!(a, ["/s/./x.py"]);
        assert_eq!(args("npx ./x.js").0, ["/s/./x.js"]);
        assert_eq!(args("uv run x.py").0, ["/s/x.py"], "a script's extension");
        assert_eq!(args("mytool --config=./c.toml run").0, ["/s/./c.toml"]);
        assert_eq!(args(r#"mytool "$OXGRAFT_WORKSPACE/x""#).0, ["/w/x"]);
        assert_eq!(args("./hook.sh ./other.sh").0, ["/s/./other.sh"]);
        for data in [
            "cargo fmt --all",
            "prettier --write .",
            "npx prettier --write src/a.ts",
            "ruff check .",
            "ruff check src/x.py",
            "uv run ruff format src/",
            "cargo clippy -- -D warnings",
            "go vet ./...",
            "mytool *.rs",
            "mytool https://example.com/a/b",
            "pnpm add @org/pkg",
            "git add src/x.rs",
            "cat ./x",
            "grep -r foo src/",
            "rustfmt src/main.rs",
            "mytool \"$OXGRAFT_TOOL_INPUT_FILE\"",
        ] {
            assert!(args(data).0.is_empty(), "{data}: {:?}", args(data));
        }
        // An interpreter among the words runs as one.
        assert_eq!(files("uv run python -m tools.check").len(), 4);
        assert_eq!(files("npx tsx ./x.ts"), ["/s/./x.ts"]);
        assert_eq!(files("poetry run python x.py"), ["/s/x.py"]);
    }

    // Malformed and truncated commands are read without panicking.
    #[test]
    fn odd_commands_do_not_panic() {
        let odd = [
            "",
            "'",
            "\"",
            "$",
            "${",
            "${}",
            "$(",
            "$((",
            "`",
            "\\",
            "<<",
            "<<'",
            "cd",
            "case",
            "case x",
            "case x in",
            "((",
            "))",
            "(",
            ")",
            "~",
            "~x",
            "a=",
            "=a",
            "$'",
            "$'\\x'",
            "<<EOF",
            "sh -",
            "sh --",
            "sh -c",
            "sh -o",
            "python -m",
            "python -c",
            "python3 -W",
            "node -r",
            "node --x",
            "env -u",
            "env -C",
            "timeout",
            "xargs -n",
            "sudo -u",
            "pwsh -File",
            "deno",
            "deno run",
            "ruby -C",
            "perl -i.bak",
            "[[ a < b ]] && ./x",
            "[[",
            "eval",
            "eval $(x)",
            "f() { ./x; }; f",
            "a | | b",
            ";;",
            "&&",
            "é ü",
            "sh é",
            "-",
            "--",
            "x 2>&1 >/dev/null <&3",
            "cat <<< ",
            "sh <<-EOF\n\t./x\n\tEOF",
            "sh <<EOF",
            "esac",
            "then",
            "if",
            "{ }",
            "<(",
            "sh <(",
            "sh >(x)",
            "trap",
            "trap --",
            "find -exec",
            "find . -exec {}",
            "watch",
            "watch -x",
            "flock",
            "flock -c",
            "script -c",
            "awk -f",
            "awk -éx",
            "mytool -é=./x",
            "jq -L",
            "sed -f",
            "BASH_ENV=",
            "LD_PRELOAD=: true",
            "function",
            "function f",
            "coproc",
            "coproc x {",
            "3<",
            "sh <&",
            "cat | sh",
            "| sh",
            "uv run python",
            "systemd-run -d",
            "chrt -p",
        ];
        for command in odd {
            let _ = scan_in(command, Some("/bin:bin:"));
        }
        let deep = "eval ".repeat(20) + "./x";
        assert!(scan_in(&deep, None).unreadable.iter().any(|u| u.contains("too deep")));
    }

    // SPEC-0005 AC122: a bare program adds each `PATH` place it could be in,
    // up to the first that holds it.
    #[cfg(unix)]
    #[test]
    fn bare_programs_on_path() {
        let dir = std::env::temp_dir().join(format!("oxgraft-scan-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        std::fs::write(dir.join("b/lint"), "").unwrap();
        let path = format!("{}:{}:{}", dir.join("a").display(), dir.join("b").display(), dir.join("c").display());
        let out = scan_in("lint --fix && cd x && sh helper.sh", Some(&path));
        let got: Vec<PathBuf> = out.files;
        assert_eq!(got[..2], [dir.join("a/lint"), dir.join("b/lint")]);
        assert!(!got.contains(&dir.join("c/lint")));
        // `sh helper.sh` also looks the name up on PATH.
        assert!(got.contains(&PathBuf::from("/s/x/helper.sh")) && got.contains(&dir.join("a/helper.sh")));
        // A relative PATH entry is relative to where the command runs.
        let out = scan_in("cd sub && lint", Some("bin"));
        assert_eq!(out.files, [PathBuf::from("/s/sub/bin/lint")]);
        // `PATH=… cmd` changes the lookup for that command.
        let out = scan_in("PATH=./tools lint", None);
        assert_eq!(out.files, [PathBuf::from("/s/./tools/lint")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

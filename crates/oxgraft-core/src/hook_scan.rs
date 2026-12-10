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
use std::rc::Rc;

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
    /// Bare words given to such a program that name no file where it runs
    /// (`make lint`, `mytool hook`): where hooks are strict, one the agent
    /// can write is pinned as not a file, so a file put there later is
    /// refused (SPEC-0005 AC157).
    pub names: Vec<Given>,
    /// Those of `names` the command declares as what the program writes:
    /// the value of an output option (`-o`, `--output`) or a `make` target.
    /// One that becomes a file while the hook runs is taken as its output;
    /// any other that does is refused (SPEC-0005 AC182).
    pub outputs: Vec<PathBuf>,
    /// The directories `git` runs in: a `.git` there is the repository it
    /// uses, and only the one at a writable root's top is protected
    /// (SPEC-0005 AC155).
    pub git_dirs: Vec<PathBuf>,
    /// The `PATH` directories `git` looks programs up in (`gpg`, `ssh`, a
    /// credential helper, what its configuration names): where hooks are
    /// strict, one the agent can write makes the hook unreadable
    /// (SPEC-0005 AC165).
    pub git_path: Vec<PathBuf>,
}

/// A path given to a program the scan doesn't know (SPEC-0005 AC132).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
        vars: Rc::default(),
        tainted: false,
        path: match &env.path {
            None => Search::Unset,
            Some(p) if cfg!(windows) => windows_path_to_msys(p).map_or(Search::Unknown, Search::Known),
            Some(p) => Search::Known(p.clone()),
        },
        depth: 0,
        traps: Vec::new(),
        noglob: false,
        ifs_set: false,
        ints: Vec::new(),
        passes: 0,
        sourced: false,
        var_cap: false,
        undeclared: Vec::new(),
        undeclared_globs: Vec::new(),
        undeclared_unknown: false,
    };
    s.run(command, Some(vec![env.start.to_path_buf()]));
    let mut out = s.out;
    // A name is the hook's output only when every program the hook gives
    // it to declares it so: `make out; mytool out` or `slow -o out; mytool
    // out` may run a file the agent put there meanwhile (SPEC-0005 AC187).
    let elsewhere: std::collections::HashSet<&Path> = s
        .undeclared
        .iter()
        .map(PathBuf::as_path)
        .chain(out.args.iter().map(|g| g.path.as_path()))
        .chain(out.files.iter().map(PathBuf::as_path))
        .collect();
    // So is a glob that could match it (`mytool o*`), or a word that can't
    // be read (SPEC-0005 AC193).
    let outputs = std::mem::take(&mut out.outputs);
    if !s.undeclared_unknown {
        out.outputs = outputs
            .into_iter()
            .filter(|p| !elsewhere.contains(p.as_path()) && !s.undeclared_globs.iter().any(|g| glob_may_match(g, p)))
            .collect();
    }
    // Kept in order, each once; a set, so a long hook is read in linear
    // time (SPEC-0005 AC180).
    dedupe(&mut out.files);
    dedupe(&mut out.unreadable);
    dedupe(&mut out.strict_unreadable);
    dedupe(&mut out.args);
    dedupe(&mut out.names);
    dedupe(&mut out.outputs);
    dedupe(&mut out.git_dirs);
    dedupe(&mut out.git_path);
    out
}

/// Whether the glob `pattern` (a path whose last components may hold `*`,
/// `?` or `[…]`) could match `path` (SPEC-0005 AC193). Read generously: a
/// bracket matches any one letter, `*` also a leading `.`, and a pattern
/// with `..`, a `**` component or an extended glob (`@(…)`) matches anything.
fn glob_may_match(pattern: &Path, path: &Path) -> bool {
    use std::path::Component;
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| {
                let s = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) { s.to_lowercase() } else { s }
            })
            .collect()
    };
    let (pattern, path) = (parts(pattern), parts(path));
    if pattern.iter().any(|c| c == ".." || c.contains("**") || c.contains('(')) {
        return true;
    }
    pattern.len() == path.len() && pattern.iter().zip(&path).all(|(g, t)| glob_component(g, t))
}

/// Whether one component of a glob could match `text` (see [`glob_may_match`]).
fn glob_component(glob: &str, text: &str) -> bool {
    // Each item of the glob: a letter, `?`/`[…]` (any one letter) or `*`.
    enum Item {
        Char(char),
        One,
        Any,
    }
    let chars: Vec<char> = glob.chars().collect();
    let mut items = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => items.push(Item::Any),
            '?' => items.push(Item::One),
            '[' => match chars[i + 1..].iter().skip(1).position(|&c| c == ']') {
                // `[]…]` holds a `]` first; the class ends at the next one.
                Some(end) => {
                    items.push(Item::One);
                    i += end + 2;
                }
                None => items.push(Item::Char('[')),
            },
            '\\' if i + 1 < chars.len() => {
                i += 1;
                items.push(Item::Char(chars[i]));
            }
            c => items.push(Item::Char(c)),
        }
        i += 1;
    }
    let text: Vec<char> = text.chars().collect();
    // Linear-space matching with the last `*` to fall back to.
    let (mut g, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        match items.get(g) {
            Some(Item::Any) => {
                star = Some((g, t));
                g += 1;
            }
            Some(Item::One) => {
                g += 1;
                t += 1;
            }
            Some(Item::Char(c)) if *c == text[t] => {
                g += 1;
                t += 1;
            }
            _ => match star {
                Some((sg, st)) => {
                    g = sg + 1;
                    t = st + 1;
                    star = Some((sg, st + 1));
                }
                None => return false,
            },
        }
    }
    items[g..].iter().all(|item| matches!(item, Item::Any))
}

/// `list` with each item kept only where it first appears.
fn dedupe<T: std::hash::Hash + Eq + Clone>(list: &mut Vec<T>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|item| seen.insert(item.clone()));
}

// ------------------------------------------------------------------- lexing

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Lit(String),
    /// `$NAME` or `${NAME}`; whether it was inside double quotes (an
    /// unquoted one is split into words and globbed, AC136).
    Var(String, bool),
    /// `~` or `~/…` at the start of a word: `$HOME`.
    Home,
    /// A command substitution: its text is a command too.
    Sub(String),
    /// A process substitution, `<(…)` or `>(…)`: its text is a command too,
    /// and its value a descriptor path that can't be pinned (AC129).
    Proc(String),
    /// `find -exec`'s `{}`: a file `find` finds (AC128).
    Found,
    /// `${NAME…}` with an operator (`${x:-y}`, `${x#y}`): its value is not
    /// followed.
    Param(String, String),
    /// `$#`, `$?`, `$$`, `$!`, `$1`, `$@`, …
    Special(char),
    /// A value Oxgraft sets per call (`$OXGRAFT_TOOL_INPUT`, …), by name.
    Opaque(String),
    /// A value that can't be read, which a command or a file the agent can
    /// write may have chosen (a variable `read` or a substitution set).
    Output(String),
    Unknown(String),
    /// A variable known to hold a number whose value is not followed
    /// (`pid=$!`), once expanded (SPEC-0005 AC168).
    Number(String),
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
    /// Commands run while the word expands that are not its value: inside
    /// `${…}`, `$((…))` and unquoted here-documents (AC137).
    inner: Vec<Part>,
    /// Variables its expansion assigns (`${x:=…}`, AC138).
    sets: Vec<String>,
    /// Arithmetic its expansion evaluates (`$((…))`, `${x:N}`, AC140).
    arith: Vec<String>,
    /// Constructs in it the scan does not model (AC136).
    unmodelled: Vec<String>,
    /// Its unquoted `{`, `}`, `,` and `.`: brace expansion (AC136).
    raw: String,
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

    /// Merge what expanding `other` does besides its value into `self`.
    fn absorb(&mut self, other: Word) {
        for p in other.parts {
            if matches!(p, Part::Sub(_) | Part::Proc(_)) {
                self.inner.push(p);
            }
        }
        self.inner.extend(other.inner);
        self.sets.extend(other.sets);
        self.arith.extend(other.arith);
        self.unmodelled.extend(other.unmodelled);
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(Word),
    Op(&'static str),
    /// `(( … ))`, with its text and what expanding it does.
    Arith(String, Word),
    /// bash's `{NAME}` before a redirection (AC151).
    FdVar(String),
}

const OPS: &[&str] = &[
    "&&", "||", ";;", "|&", "&>>", "&>", ">>", ">|", ">&", "<&", "<<<", "<<-", "<<", "<>", ";", "&", "|", "<", ">",
    "(", ")",
];

struct Lexed {
    toks: Vec<Tok>,
    /// Here-document bodies, by the token index of their delimiter word,
    /// with what expanding an unquoted one does.
    bodies: HashMap<usize, (String, Word)>,
    error: Option<String>,
}

fn valid_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The index just past the `)` that closes the `$(` whose body starts at
/// `i`. With `odd`, whether the body holds what this simple matching does
/// not model (a comment, a here-document, `case`, a substitution inside
/// double quotes), where the shell may end the substitution elsewhere.
fn close_paren(chars: &[char], mut i: usize, odd: &mut bool) -> Option<usize> {
    let mut depth = 1;
    let start = i;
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
                    } else if chars[i] == '`' || (chars[i] == '$' && chars.get(i + 1) == Some(&'(')) {
                        *odd = true;
                    }
                    i += 1;
                }
            }
            '#' if i == start || chars[i - 1].is_whitespace() || ";&|(".contains(chars[i - 1]) => *odd = true,
            '<' if chars.get(i + 1) == Some(&'<') => *odd = true,
            'c' if chars[i..].starts_with(&['c', 'a', 's', 'e'])
                && (i == start || !chars[i - 1].is_alphanumeric())
                && chars.get(i + 4).is_none_or(|c| !c.is_alphanumeric() && *c != '_') =>
            {
                *odd = true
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

/// The index of the `}` that closes the `${` whose body starts at `i`,
/// nested `${…}`, `$(…)`, backquotes and quotes skipped (AC137). With
/// `quoted` (the `${` is inside double quotes), a `'` sets `odd`: bash
/// skips a quoted string there, dash and `bash --posix` read the `'` as
/// text and may close the `${` earlier (AC149).
fn close_brace(chars: &[char], mut i: usize, quoted: bool, odd: &mut bool) -> Option<usize> {
    let mut depth = 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '\'' | '"' | '`' => {
                *odd |= quoted && chars[i] == '\'';
                let q = chars[i];
                i += 1;
                while i < chars.len() && chars[i] != q {
                    if chars[i] == '\\' && q != '\'' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let mut odd = false;
                i = close_paren(chars, i + 2, &mut odd)?;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                depth += 1;
                i += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// What expanding `text` runs, assigns and evaluates (the inside of
/// `${…}`, `$((…))` or an unquoted here-document), into `w`. Quotes are not
/// skipped: a substitution in single quotes is read too (in a here-document
/// they don't quote), which reads more than runs, never less (AC137).
/// `quoted` when `text` is inside double quotes (or a here-document);
/// `depth` counts the expansions it is nested in, and past
/// [`MAX_NESTING`] the rest is not read but not modelled (AC153).
fn scan_text(text: &str, w: &mut Word, quoted: bool, depth: usize, error: &mut Option<String>) {
    if depth >= MAX_NESTING {
        w.unmodelled.push(NESTED.into());
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut scratch = Word::default();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '$' => dollar(&chars, &mut i, &mut scratch, quoted, depth + 1, error),
            '`' => backtick(&chars, &mut i, &mut scratch, error, true),
            '<' | '>' if chars.get(i + 1) == Some(&'(') => {
                let mut odd = false;
                match close_paren(&chars, i + 2, &mut odd) {
                    Some(end) => {
                        scratch.parts.push(Part::Proc(chars[i + 2..end - 1].iter().collect()));
                        if odd {
                            scratch.unmodelled.push(ODD_SUB.into());
                        }
                        i = end;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    w.absorb(scratch);
}

/// How deep `${…}` and `$((…))` may nest before the rest is not read
/// (AC153): the scan reads them recursively, and a deeper hook would
/// overflow its stack.
const MAX_NESTING: usize = 32;

const NESTED: &str = "expansions nested too deep to read";

/// `$'…'` (AC149): bash reads a quoted string with escapes, dash a `$`
/// followed by a quoted string.
const DOLLAR_QUOTE: &str = "a `$'…'` string, which bash reads as a quoted string and dash as `$` followed by one";

const ODD_SUB: &str = "a substitution holding a comment, a here-document, `case` or a nested substitution in quotes, \
                       whose end the shell may find elsewhere";

/// `${inner}` into `w` (AC137, AC138, AC140): a plain `${NAME}` is a
/// variable; the operators the scan models keep their word's substitutions
/// and assignments; any other form is not modelled.
fn param(inner: &str, w: &mut Word, quoted: bool, depth: usize, error: &mut Option<String>) {
    let unknown = format!("the expansion `${{{inner}}}`");
    let (len, body) = match inner.strip_prefix('#') {
        Some(rest) if !rest.is_empty() => (true, rest),
        _ => (false, inner),
    };
    let name_len = if body.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        body.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(body.len())
    } else if body.starts_with(|c: char| c.is_ascii_digit()) {
        body.find(|c: char| !c.is_ascii_digit()).unwrap_or(body.len())
    } else if body.starts_with(|c: char| "@*#?$!-".contains(c)) {
        1
    } else {
        0
    };
    let (name, rest) = body.split_at(name_len);
    if name.is_empty() {
        w.unmodelled.push(format!("{unknown}, a form Oxgraft does not model"));
        w.parts.push(Part::Unknown(unknown));
        return;
    }
    if len {
        if !rest.is_empty() {
            w.unmodelled.push(format!("{unknown}, a form Oxgraft does not model"));
        }
        w.parts.push(Part::Param(name.into(), unknown));
        return;
    }
    if rest.is_empty() {
        w.parts.push(if valid_name(name) {
            Part::Var(name.into(), quoted)
        } else {
            Part::Special(name.chars().next().unwrap_or('?'))
        });
        return;
    }
    let ops =
        [":-", ":=", ":?", ":+", "-", "=", "?", "+", "##", "#", "%%", "%", "//", "/#", "/%", "/", "^^", "^", ",,", ","];
    if let Some(op) = ops.iter().find(|op| rest.starts_with(**op)) {
        let word = &rest[op.len()..];
        if op.ends_with('=') {
            if valid_name(name) {
                w.sets.push(name.into());
            } else {
                w.unmodelled.push(format!("{unknown}, which assigns a special parameter"));
            }
        }
        scan_text(word, w, quoted, depth, error);
    } else if let Some(op) = rest.strip_prefix('@') {
        if !matches!(op, "Q" | "E" | "A" | "a" | "K" | "k" | "U" | "u" | "L") {
            w.unmodelled.push(format!("{unknown}: `@{op}` may run code the value holds (`@P` expands a prompt)"));
        }
    } else if let Some(range) = rest.strip_prefix(':') {
        // `${x:offset:length}`: both are arithmetic.
        for part in range.splitn(2, ':') {
            w.arith.push(part.to_string());
            scan_text(part, w, quoted, depth, error);
        }
    } else {
        // `${a[…]}` (an arithmetic subscript), and anything else.
        scan_text(rest, w, quoted, depth, error);
        w.unmodelled.push(format!("{unknown}, a form Oxgraft does not model"));
    }
    w.parts.push(Part::Param(name.into(), unknown));
}

/// Read a `$…` at `chars[*i]` into `w`; `quoted` inside double quotes;
/// `depth` the expansions it is nested in (AC153).
fn dollar(chars: &[char], i: &mut usize, w: &mut Word, quoted: bool, depth: usize, error: &mut Option<String>) {
    let next = chars.get(*i + 1).copied();
    match next {
        Some('{') => {
            let mut odd = false;
            let Some(end) = close_brace(chars, *i + 2, quoted, &mut odd) else {
                *error = Some("an unclosed `${`".into());
                *i = chars.len();
                return;
            };
            if odd {
                w.unmodelled.push(
                    "a `'` inside a double-quoted `${…}`, which bash reads as a quote and dash and `bash --posix` \
                     as text, so they may end the expansion in different places"
                        .into(),
                );
            }
            let inner: String = chars[*i + 2..end].iter().collect();
            param(&inner, w, quoted, depth, error);
            *i = end + 1;
        }
        Some('(') => {
            let mut odd = false;
            let Some(end) = close_paren(chars, *i + 2, &mut odd) else {
                *error = Some("an unclosed `$(`".into());
                *i = chars.len();
                return;
            };
            if chars.get(*i + 2) == Some(&'(') && end >= *i + 5 && chars[end - 2] == ')' {
                // `$((…))`: arithmetic; its text may hold substitutions (AC137, AC140).
                let text: String = chars[*i + 3..end - 2].iter().collect();
                scan_text(&text, w, quoted, depth, error);
                w.arith.push(text);
                w.parts.push(Part::Unknown("an arithmetic expansion".into()));
            } else {
                w.parts.push(Part::Sub(chars[*i + 2..end - 1].iter().collect()));
                if odd {
                    w.unmodelled.push(ODD_SUB.into());
                }
            }
            *i = end;
        }
        Some('[') => {
            // bash's old `$[…]` arithmetic (dash reads `$` and a glob).
            let end = chars[*i + 2..].iter().position(|&c| c == ']').map_or(chars.len(), |p| *i + 2 + p);
            let text: String = chars[(*i + 2).min(end)..end].iter().collect();
            scan_text(&text, w, quoted, depth, error);
            w.arith.push(text);
            w.unmodelled.push("`$[…]`, which bash reads as arithmetic and dash as text".into());
            w.parts.push(Part::Unknown("an arithmetic expansion".into()));
            *i = (end + 1).min(chars.len());
        }
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = *i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            w.parts.push(Part::Var(chars[*i + 1..j].iter().collect(), quoted));
            *i = j;
        }
        Some(c) if c.is_ascii_digit() || "@*#?$!-".contains(c) => {
            w.parts.push(Part::Special(c));
            *i += 2;
        }
        Some('\'') if !quoted => {
            // bash's `$'…'`; dash reads `$` and a quoted string. They split
            // words alike unless an escaped quote is inside.
            let mut j = *i + 2;
            let mut escaped_quote = false;
            while j < chars.len() && chars[j] != '\'' {
                if chars[j] == '\\' {
                    escaped_quote |= chars.get(j + 1) == Some(&'\'');
                    j += 1;
                }
                j += 1;
            }
            if j >= chars.len() {
                *error = Some("an unclosed `$'`".into());
                *i = chars.len();
                return;
            }
            if escaped_quote {
                *error = Some("a `$'…'` string with an escaped quote, which shells split differently".into());
            }
            let inner: String = chars[*i + 2..j].iter().collect();
            w.quoted = true;
            w.unmodelled.push(DOLLAR_QUOTE.into());
            if inner.contains('\\') {
                w.parts.push(Part::Unknown("a `$'…'` string with escapes".into()));
            } else {
                w.parts.push(Part::Lit(inner));
            }
            *i = j + 1;
        }
        Some('"') if !quoted => {
            // bash's `$"…"` (a translated string); dash reads `$` and a
            // quoted string (AC149).
            w.unmodelled
                .push("a `$\"…\"` string, which bash reads as a quoted string and dash as `$` followed by one".into());
            *i += 1;
        }
        _ => {
            w.lit('$');
            *i += 1;
        }
    }
}

/// A backquoted substitution; `quoted` inside double quotes, where `\"`
/// is an escape too.
fn backtick(chars: &[char], i: &mut usize, w: &mut Word, error: &mut Option<String>, quoted: bool) {
    let mut j = *i + 1;
    let mut inner = String::new();
    while j < chars.len() && chars[j] != '`' {
        if chars[j] == '\\' && j + 1 < chars.len() {
            let e = chars[j + 1];
            if "$`\\".contains(e) || (quoted && e == '"') {
                j += 1;
            } else if e == '\n' {
                j += 2;
                continue;
            }
        }
        inner.push(chars[j]);
        j += 1;
    }
    if j >= chars.len() {
        *error = Some("an unclosed backquote".into());
    }
    if inner.contains(['`', '#']) || inner.contains("<<") || inner.contains("case") {
        w.unmodelled.push(ODD_SUB.into());
    }
    w.parts.push(Part::Sub(inner));
    *i = j + 1;
}

/// Whether the unquoted text of a word holds a brace expansion
/// (`{a,b}`, `{1..3}`), which bash (also as `sh` on macOS) performs.
fn braces(raw: &str) -> bool {
    let Some(open) = raw.find('{') else { return false };
    let Some(close) = raw.rfind('}') else { return false };
    close > open && (raw[open..close].contains(',') || raw[open..close].contains(".."))
}

fn lex(src: &str) -> Lexed {
    let chars: Vec<char> = src.chars().collect();
    let mut toks: Vec<Tok> = Vec::new();
    let mut bodies = HashMap::new();
    let mut error = None;
    let mut cur: Option<Word> = None;
    // Here-documents waiting for the end of the line: (delimiter token, delimiter, strip tabs, quoted).
    let mut heredocs: Vec<(usize, String, bool, bool)> = Vec::new();
    let mut want_delim: Option<bool> = None;
    let mut i = 0;
    let end_word = |cur: &mut Option<Word>,
                    toks: &mut Vec<Tok>,
                    want: &mut Option<bool>,
                    heredocs: &mut Vec<(usize, String, bool, bool)>| {
        if let Some(mut w) = cur.take() {
            if let Some(strip) = want.take() {
                heredocs.push((toks.len(), w.literal(), strip, w.quoted));
            } else if braces(&w.raw) {
                w.unmodelled.push(format!(
                    "the brace expansion in `{}`, which bash performs (also as `sh` on macOS) and dash does not",
                    w.literal()
                ));
            }
            toks.push(Tok::Word(w));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            // `\r` is a character of the word to `sh`, not a blank.
            ' ' | '\t' => {
                end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
                i += 1;
            }
            '\n' => {
                end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
                toks.push(Tok::Op(";"));
                i += 1;
                for (at, delim, strip, quoted) in heredocs.drain(..) {
                    let mut body = String::new();
                    let mut effects = Word::default();
                    loop {
                        if i >= chars.len() {
                            break;
                        }
                        let end = chars[i..].iter().position(|&c| c == '\n').map_or(chars.len(), |p| i + p);
                        let line: String = chars[i..end].iter().collect();
                        i = (end + 1).min(chars.len());
                        let check = if strip { line.trim_start_matches('\t') } else { line.as_str() };
                        if !quoted && check.ends_with('\\') && effects.unmodelled.is_empty() {
                            // bash joins `\`-newline in an unquoted body before
                            // it looks for the delimiter (AC151).
                            effects.unmodelled.push(
                                "a here-document line ending in `\\`, which bash joins with the next line before \
                                 it looks for the delimiter"
                                    .into(),
                            );
                        }
                        if check == delim {
                            break;
                        }
                        body.push_str(check);
                        body.push('\n');
                    }
                    // An unquoted delimiter: the body is expanded (AC137).
                    if !quoted {
                        scan_text(&body, &mut effects, true, 0, &mut error);
                    }
                    bodies.insert(at, (body, effects));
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
                        '$' => dollar(&chars, &mut i, w, true, 0, &mut error),
                        '`' => backtick(&chars, &mut i, w, &mut error, true),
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
                dollar(&chars, &mut i, w, false, 0, &mut error);
            }
            '`' => {
                let w = cur.get_or_insert_with(Word::default);
                backtick(&chars, &mut i, w, &mut error, false);
            }
            '~' if cur.as_ref().is_none_or(|w| {
                // After `NAME=` or a `:` in an assignment's value, too.
                w.assign.is_some()
                    && (w.parts.is_empty() || matches!(w.parts.last(), Some(Part::Lit(s)) if s.ends_with(':')))
            }) =>
            {
                let assign = cur.is_some();
                let w = cur.get_or_insert_with(Word::default);
                let next = chars.get(i + 1).copied();
                if next.is_none_or(|n| n == '/' || n.is_whitespace() || ";&|<>()".contains(n) || (assign && n == ':')) {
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
                let mut odd = false;
                let Some(end) = close_paren(&chars, i + 2, &mut odd) else {
                    error = Some("an unclosed process substitution".into());
                    break;
                };
                let w = cur.get_or_insert_with(Word::default);
                w.parts.push(Part::Proc(chars[i + 2..end - 1].iter().collect()));
                if odd {
                    w.unmodelled.push(ODD_SUB.into());
                }
                i = end;
            }
            '(' if cur.is_none() && chars.get(i + 1) == Some(&'(') => {
                // `(( … ))`: an arithmetic command (AC140); else two subshells.
                let mut odd = false;
                match close_paren(&chars, i + 1, &mut odd) {
                    Some(end) if end >= i + 4 && chars[end - 2] == ')' => {
                        let text: String = chars[i + 2..end - 2].iter().collect();
                        let mut effects = Word::default();
                        scan_text(&text, &mut effects, false, 0, &mut error);
                        toks.push(Tok::Arith(text, effects));
                        i = end;
                    }
                    _ => {
                        toks.push(Tok::Op("("));
                        i += 1;
                    }
                }
            }
            ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                let fd = (c == '<' || c == '>')
                    && cur.as_ref().is_some_and(|w| {
                        !w.quoted
                            && w.assign.is_none()
                            && matches!(w.parts.as_slice(), [Part::Lit(s)] if s.chars().all(|c| c.is_ascii_digit()))
                    });
                // bash's `{NAME}<file`: opens a descriptor and stores its
                // number in `NAME`; dash runs a program `{NAME}` (AC151).
                let fd_var = (c == '<' || c == '>')
                    && cur.as_ref().is_some_and(|w| {
                        !w.quoted
                            && w.assign.is_none()
                            && matches!(w.parts.as_slice(), [Part::Lit(s)]
                                if s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).is_some_and(valid_name))
                    });
                if fd_var {
                    let name = cur.take().map(|w| w.literal()).unwrap_or_default();
                    toks.push(Tok::FdVar(name[1..name.len() - 1].to_string()));
                    if c == '<' {
                        toks.push(Tok::Op("fd"));
                    }
                } else if fd {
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
                    [Part::Lit(name)] if !w.quoted && w.assign.is_none() => {
                        if valid_name(name) {
                            Some((name.clone(), false))
                        } else {
                            name.strip_suffix('+').filter(|n| valid_name(n)).map(|n| (n.to_string(), true))
                        }
                    }
                    _ => None,
                };
                if let Some((name, append)) = name {
                    // `NAME+=value` is `NAME=${NAME}value` to bash; dash runs
                    // it as a program (a path, with its `/`).
                    if append {
                        w.unmodelled
                            .push(format!("`{name}+=…`, which bash reads as appending and dash as a command to run"));
                    }
                    w.parts = if append { vec![Part::Var(name.clone(), true)] } else { Vec::new() };
                    w.assign = Some(name);
                } else {
                    if !w.quoted
                        && w.assign.is_none()
                        && matches!(w.parts.as_slice(), [Part::Lit(s)] if s.contains('[') && s.ends_with(']') || s.ends_with("]+"))
                    {
                        // `a[i]=v`: an array element, its subscript arithmetic.
                        w.unmodelled.push(format!("the array assignment `{}=…`", w.literal()));
                    }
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
                let w = cur.get_or_insert_with(Word::default);
                if "{},.".contains(c) {
                    w.raw.push(c);
                }
                w.lit(c);
                i += 1;
            }
        }
    }
    end_word(&mut cur, &mut toks, &mut want_delim, &mut heredocs);
    for (at, _, _, _) in heredocs {
        bodies.insert(at, (String::new(), Word::default()));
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
    /// In a pipeline or the background: run in a subshell.
    apart: bool,
}

/// The `PATH` a command is looked up on.
#[derive(Debug, Clone, PartialEq)]
enum Search {
    /// No `PATH`: the shell's default, outside any workspace.
    Unset,
    Known(String),
    /// One of these, depending on which way the command went (AC168).
    Either(Vec<Search>),
    Unknown,
    /// After `.` or `source`: the file it ran may have set any `PATH`
    /// (SPEC-0005 AC176).
    Sourced,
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

/// The most directories a command is followed in, or `PATH` values a
/// lookup is made on: beyond it they count as unknown (SPEC-0005 AC173).
const MAX_PLACES: usize = 16;

/// The longest value a variable is followed with; a longer one counts as
/// unknown (SPEC-0005 AC173).
const MAX_VALUE: usize = 64 * 1024;

/// `cwds`, or unknown when there are more than [`MAX_PLACES`] (AC173).
fn capped(cwds: Cwds) -> Cwds {
    cwds.filter(|c| c.len() <= MAX_PLACES)
}

fn union(a: &Cwds, b: &Cwds) -> Cwds {
    match (a, b) {
        (Some(a), Some(b)) => {
            let mut all = a.clone();
            for d in b {
                if all.len() > MAX_PLACES {
                    return None;
                }
                if !all.contains(d) {
                    all.push(d.clone());
                }
            }
            capped(Some(all))
        }
        _ => None,
    }
}

/// The `PATH` searches either of two ways through the command may leave
/// (SPEC-0005 AC168).
fn either(a: &Search, b: &Search) -> Search {
    if a == b {
        return a.clone();
    }
    let mut all = Vec::new();
    for s in [a, b] {
        match s {
            Search::Unknown => return Search::Unknown,
            Search::Either(list) => all.extend(list.iter().cloned()),
            s => all.push(s.clone()),
        }
    }
    let mut seen: Vec<Search> = Vec::new();
    for s in all {
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    if seen.len() > MAX_PLACES { Search::Unknown } else { Search::Either(seen) }
}

/// `a` and `b` as one state: either way through the command (SPEC-0005
/// AC168). A variable whose value differs between the two, or that only
/// one sets, can't be known; `PATH` may be either.
fn merged(a: &mut State, b: &State) {
    if !Rc::ptr_eq(&a.vars, &b.vars) {
        let mut names: Vec<String> = b.vars.keys().filter(|n| a.vars.get(*n) != b.vars.get(*n)).cloned().collect();
        names.extend(a.vars.keys().filter(|n| !b.vars.contains_key(*n)).cloned());
        if !names.is_empty() {
            let vars = Rc::make_mut(&mut a.vars);
            for name in names {
                vars.insert(name, None);
            }
        }
    }
    a.tainted |= b.tainted;
    a.path = either(&a.path, &b.path);
    // Globbing is off only when it is off both ways.
    a.noglob &= b.noglob;
    a.ifs_set |= b.ifs_set;
    a.sourced |= b.sourced;
    if a.ints != b.ints {
        let theirs: std::collections::HashSet<&String> = b.ints.iter().collect();
        a.ints.retain(|n| theirs.contains(n));
    }
}

/// `a` (when there is one) and `b` as one state.
fn joined(a: Option<Box<State>>, b: Box<State>) -> Box<State> {
    match a {
        Some(mut a) => {
            merged(&mut a, &b);
            a
        }
        None => b,
    }
}

/// A compound command being read (SPEC-0005 AC168): where it started and,
/// for those that branch, the state each way through it may leave.
struct Frame {
    kind: FrameKind,
    /// The lists inside it.
    level: Level,
}

enum FrameKind {
    /// `{ …; }`
    Brace,
    /// `coproc [NAME] { …; }`: run in a subshell, so what it sets is put
    /// back when it ends (SPEC-0005 AC177).
    Coproc(Box<State>),
    /// `( … )`: a subshell; what it sets is put back when it ends.
    Sub(Box<State>),
    /// `if`: the state after the condition that led to the branch being
    /// read, and the states the branches read so far (and none) may leave.
    If { branch: Option<Box<State>>, ways: Option<Box<State>> },
    /// `case`: the state the patterns are matched in, and the ways so far.
    Case { branch: Box<State>, ways: Box<State> },
    /// `while`, `until`, `for`, `select`: its body may run any number of
    /// times, so it is read again from the merged state until that holds
    /// still (at most [`MAX_PASSES`] times in a command).
    Loop { at: usize, start: Box<State> },
}

/// The most variables a hook's command is followed with; one more leaves
/// every variable unknown (SPEC-0005 AC180).
const MAX_VARS: usize = 1024;

/// The most times loop bodies are read again in one scan (AC168).
const MAX_PASSES: usize = 256;

/// An and-or list being read (SPEC-0005 AC168), and the pipeline in it.
#[derive(Default)]
struct Level {
    /// The state where the current pipeline started (when it has a `|`).
    pipe_start: Option<Box<State>>,
    /// The state where the current and-or list started (when it may end in `&`).
    list_start: Option<Box<State>>,
    piped: bool,
    /// States that skip ahead to the next `||` (a command failed) or `&&`
    /// (one succeeded).
    skip_fail: Option<Box<State>>,
    skip_ok: Option<Box<State>>,
}

#[derive(Clone)]
struct State {
    cwds: Cwds,
    /// Directories a `cd … &&` left behind: the command after the `&&` chain
    /// may run there too, if the `cd` failed.
    pending: Cwds,
    vars: Rc<HashMap<String, Option<String>>>,
    tainted: bool,
    path: Search,
    noglob: bool,
    ifs_set: bool,
    ints: Vec<String>,
    sourced: bool,
}

struct Scanner<'a> {
    env: &'a ScanEnv<'a>,
    out: HookFiles,
    vars: Rc<HashMap<String, Option<String>>>,
    /// A command may have changed any variable in a way that can't be followed.
    tainted: bool,
    /// The `PATH` commands are looked up on.
    path: Search,
    depth: usize,
    /// `trap` code set and not read yet, with where it was set (AC128).
    traps: Vec<(String, Cwds)>,
    /// `set -f`: words are not globbed.
    noglob: bool,
    /// `IFS` was assigned: unquoted expansions split in ways not followed (AC136).
    ifs_set: bool,
    /// Variables arithmetic assigned: they hold a number (AC140).
    ints: Vec<String>,
    /// How many times loop bodies were read again (AC168).
    passes: usize,
    /// This shell ran a file with `.` or `source` (or a `BASH_ENV`/`ENV`
    /// file as it started): it may have defined functions, changed
    /// directory, set traps or exported variables that load code, so no
    /// command after it is modelled (SPEC-0005 AC185).
    sourced: bool,
    /// The variable cap was reached and said so (SPEC-0005 AC188).
    var_cap: bool,
    /// Names given to a program that does not declare them as its output
    /// (SPEC-0005 AC187).
    undeclared: Vec<PathBuf>,
    /// Globs given to such a program, from where it runs: one that could
    /// match a name keeps it from being an output (SPEC-0005 AC193).
    undeclared_globs: Vec<PathBuf>,
    /// Such a program was given a word that can't be read (or `xargs`
    /// input), which may be any name: no name is an output (AC193).
    undeclared_unknown: bool,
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
    "fc",
    "complete",
    "eval",
    "source",
    ".",
    "exec",
    "command",
    "builtin",
];

/// Builtins and reserved words bash has and dash (Debian's `/bin/sh`) does
/// not (`dash -c 'type pushd'`: not found): dash looks them up on `PATH`
/// and runs what it finds there, so they are looked up as programs too
/// (SPEC-0005 AC186). `mapfile`, `readarray` and `coproc` are missing
/// from bash 3.2 (macOS `/bin/sh`) as well. Checked against `dash -c 'type
/// NAME'` word by word, reserved words included (SPEC-0005 AC191).
const BASH_ONLY: &[&str] = &[
    "select",
    "function",
    "compopt",
    "disown",
    "suspend",
    "bind",
    "pushd",
    "popd",
    "dirs",
    "declare",
    "typeset",
    "let",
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
    "fc",
    "source",
    "builtin",
    "[[",
    "coproc",
];

/// Builtins that change the shell's own state (variables, options,
/// directory, functions, traps, what a name runs): bash runs them in the
/// shell after its reserved word `time`, dash runs a `time` program that
/// changes nothing in the shell, and neither is followed there (SPEC-0005
/// AC184). `builtin` and `command` are among them, as they may run one.
const STATE_BUILTINS: &[&str] = &[
    "export",
    "readonly",
    "unset",
    "set",
    "cd",
    "eval",
    ".",
    "source",
    "shift",
    "hash",
    "umask",
    "read",
    "getopts",
    "exec",
    "alias",
    "unalias",
    "trap",
    "local",
    "declare",
    "typeset",
    "pushd",
    "popd",
    "shopt",
    "let",
    "mapfile",
    "readarray",
    "enable",
    "wait",
    "ulimit",
    "command",
    "builtin",
];

/// Commands after which any variable may hold something the scan can't know.
const TAINTS: &[&str] = &["read", "mapfile", "readarray", "getopts", "eval", "source", ".", "unset"];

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

/// Options of data programs whose value is code they run or load, or a
/// configuration that can name some (AC139).
const DATA_CODE: &[(&str, &[&str])] = &[
    ("rg", &["--pre", "--hostname-bin"]),
    ("ag", &["--pager"]),
    ("sort", &["--compress-program"]),
    ("zip", &["-TT", "--unzip-command"]),
    ("prettier", &["--plugin", "--config", "--plugin-search-dir"]),
    ("eslint", &["-c", "--config", "--rulesdir", "--plugin", "--resolve-plugins-relative-to", "-f", "--format"]),
    ("rubocop", &["-r", "--require", "-c", "--config"]),
    ("pylint", &["--load-plugins", "--rcfile", "--init-hook"]),
    ("flake8", &["--config", "--append-config"]),
    ("mypy", &["--config-file"]),
    ("markdownlint", &["-r", "--rules", "-c", "--config"]),
    ("markdownlint-cli2", &["--config"]),
    ("cspell", &["-c", "--config"]),
    ("dprint", &["-c", "--config", "--plugins"]),
    ("ktlint", &["-R", "--ruleset", "--reporter"]),
    ("vale", &["--config"]),
    ("actionlint", &["-shellcheck", "-pyflakes", "-config-file"]),
    ("buf", &["--template"]),
];

/// eslint's own formatters: no code from the workspace.
const ESLINT_FORMATS: &[&str] =
    &["stylish", "json", "json-with-metadata", "compact", "unix", "tap", "junit", "checkstyle", "html", "visualstudio"];

/// `git -c` keys that change only output or identity (AC139); `*` ends a prefix.
const SAFE_GIT_KEYS: &[&str] = &[
    "color.*",
    "user.name",
    "user.email",
    "advice.*",
    "init.defaultbranch",
    "safe.directory",
    "log.*",
    "status.*",
    "commit.gpgsign",
    "tag.gpgsign",
    "push.default",
    "pull.rebase",
    "fetch.prune",
    "diff.noprefix",
    "diff.renames",
    "diff.mnemonicprefix",
    "column.ui",
    "i18n.*",
    "core.quotepath",
    "core.autocrlf",
];

/// `GIT_*` variables that change only identity, dates or output: any other
/// set by the hook makes `git` unmodelled (SPEC-0005 AC155).
const SAFE_GIT_VARS: &[&str] = &[
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
    "GIT_TERMINAL_PROMPT",
    "GIT_OPTIONAL_LOCKS",
    "GIT_MERGE_AUTOEDIT",
    "GIT_FLUSH",
    "GIT_ADVICE",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_REFLOG_ACTION",
];

/// `git`'s own options before the subcommand that take no value and run
/// nothing (SPEC-0005 AC155); `--namespace` and `--attr-source` take one.
const GIT_FLAGS: &[&str] = &[
    "-p",
    "--paginate",
    "-P",
    "--no-pager",
    "--no-replace-objects",
    "--no-lazy-fetch",
    "--no-optional-locks",
    "--no-advice",
    "--literal-pathspecs",
    "--glob-pathspecs",
    "--noglob-pathspecs",
    "--icase-pathspecs",
    "--version",
    "-v",
    "--help",
    "-h",
];

/// `git` subcommands that are modelled (SPEC-0005 AC155): built in, and
/// running nothing but what the repository's protected configuration and
/// hooks name, apart from the options [`GIT_RUNS`] lists. Any other
/// subcommand (`difftool`, `bisect`, `submodule`, `daemon`, an extension
/// such as `git lfs` that runs `git-lfs` from `PATH`) is not modelled.
const GIT_SUBCOMMANDS: &[&str] = &[
    "add",
    "am",
    "annotate",
    "apply",
    "archive",
    "blame",
    "branch",
    "bundle",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "checkout",
    "checkout-index",
    "cherry",
    "cherry-pick",
    "clean",
    "clone",
    "column",
    "commit",
    "commit-graph",
    "commit-tree",
    "config",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "fetch",
    "for-each-ref",
    "format-patch",
    "fsck",
    "gc",
    "grep",
    "hash-object",
    "init",
    "interpret-trailers",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge",
    "merge-base",
    "merge-file",
    "merge-tree",
    "mktag",
    "mktree",
    "mv",
    "name-rev",
    "notes",
    "prune",
    "pull",
    "push",
    "range-diff",
    "read-tree",
    "rebase",
    "reflog",
    "remote",
    "repack",
    "replace",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "shortlog",
    "show",
    "show-branch",
    "show-ref",
    "sparse-checkout",
    "stash",
    "status",
    "stripspace",
    "switch",
    "symbolic-ref",
    "tag",
    "update-index",
    "update-ref",
    "var",
    "verify-commit",
    "verify-tag",
    "version",
    "whatchanged",
    "worktree",
    "write-tree",
];

/// Long options of `git` subcommands whose value is a command or program it
/// runs, or a template of hooks (SPEC-0005 AC155). git takes any unique
/// prefix of a long option (`--upload=./x`), so a prefix of one counts as
/// it (AC163); the value may follow `=` or be the next word. Short ones
/// are read from a cluster of letters by [`GIT_SHORT`]. After these
/// subcommands a word that can't be read is not modelled either.
const GIT_RUNS: &[(&str, &[&str])] = &[
    ("grep", &["--open-files-in-pager"]),
    ("ls-remote", &["--upload-pack"]),
    ("fetch", &["--upload-pack"]),
    ("pull", &["--upload-pack"]),
    ("clone", &["--upload-pack", "--template"]),
    ("init", &["--template"]),
    ("push", &["--receive-pack", "--exec"]),
    ("archive", &["--exec", "--remote"]),
    ("rebase", &["--exec"]),
    ("merge", &[]),
    ("cherry-pick", &[]),
    ("revert", &[]),
];

/// Short options of `git` subcommands, read in a cluster (`-qnu./x`,
/// SPEC-0005 AC163): the letters that take a value (the rest of the word,
/// or the next word when nothing follows), and those of them that run a
/// program, set a key (`clone -c`) or name a merge strategy (`-s`). `grep
/// -O` takes its value only glued on. `fetch -u` is `--update-head-ok`, a
/// flag, and `pull` and `ls-remote` have no `-u`.
const GIT_SHORT: &[(&str, &str, &str)] = &[
    ("clone", "obucj", "uc"),
    ("grep", "efABCmO", "O"),
    ("rebase", "CsXxS", "sx"),
    ("merge", "mFsXS", "s"),
    ("pull", "sXSoj", "s"),
];

/// `git` subcommands that reach a remote: a URL may name a remote helper.
/// `remote` fetches (`update`, `add -f`) and asks a remote (`show`) (AC165).
const GIT_REMOTE: &[&str] = &["ls-remote", "fetch", "pull", "clone", "push", "archive", "remote"];

/// URL schemes git handles without a remote helper from `PATH`.
const GIT_SCHEMES: &[&str] = &["http", "https", "ftp", "ftps", "ssh", "git", "file", "git+ssh", "ssh+git"];

/// Merge strategies git has built in; another runs `git-merge-<name>`.
const GIT_STRATEGIES: &[&str] = &["ort", "recursive", "resolve", "octopus", "ours", "subtree"];

/// A program that runs another (`npx`, `uv run`): the first plain word
/// after its subcommand and options is that program (AC139).
struct Runner {
    names: &'static [&'static str],
    /// Subcommands after which the program comes; empty: right away.
    subs: &'static [&'static str],
    /// A program may also come without a subcommand (`pnpm eslint`).
    direct: bool,
    value: &'static [&'static str],
    flags: &'static [&'static str],
    /// Options whose value is shell code.
    code: &'static [&'static str],
}

const R: Runner = Runner { names: NO, subs: NO, direct: false, value: NO, flags: NO, code: NO };

const RUNNERS: &[Runner] = &[
    Runner {
        names: &["npx", "pnpx", "bunx"],
        direct: true,
        value: &["-p", "--package", "-w", "--workspace"],
        flags: &["-y", "--yes", "--no", "-q", "--quiet", "--no-install", "--ignore-existing", "--prefer-offline"],
        code: &["-c", "--call"],
        ..R
    },
    Runner {
        names: &["npm"],
        subs: &["exec", "x"],
        value: &["-p", "--package", "-w", "--workspace"],
        flags: &["-y", "--yes", "--no", "-q", "--quiet", "--ws", "--workspaces"],
        code: &["-c", "--call"],
        ..R
    },
    Runner {
        names: &["pnpm"],
        subs: &["exec", "dlx"],
        direct: true,
        value: &["--filter", "-F"],
        flags: &["-r", "--recursive", "--silent", "-s", "--parallel"],
        code: &["-c", "--shell-mode"],
    },
    Runner { names: &["yarn"], subs: &["exec", "dlx", "run"], direct: true, value: &["-p", "--package"], ..R },
    Runner {
        names: &["uv"],
        subs: &["run"],
        value: &[
            "--with",
            "--with-editable",
            "--with-requirements",
            "--python",
            "-p",
            "--project",
            "--directory",
            "--package",
            "--extra",
            "--group",
            "--only-group",
            "--env-file",
            "--index",
            "--default-index",
            "--index-url",
            "--extra-index-url",
            "--find-links",
            "-f",
            "--from",
        ],
        flags: &[
            "--frozen",
            "--locked",
            "--no-sync",
            "--offline",
            "-q",
            "--quiet",
            "-v",
            "--verbose",
            "--isolated",
            "--no-project",
            "--all-extras",
            "--all-packages",
            "--dev",
            "--no-dev",
            "--active",
            "--no-env-file",
            "--exact",
            "--refresh",
        ],
        ..R
    },
    Runner {
        names: &["uvx"],
        direct: true,
        value: &["--from", "--with", "--python", "-p", "--with-requirements", "--index-url"],
        flags: &["-q", "--quiet", "--isolated", "--offline", "--refresh"],
        ..R
    },
    Runner {
        names: &["poetry", "pdm", "hatch", "pipenv", "rye", "pixi", "conda", "mamba", "micromamba"],
        subs: &["run"],
        ..R
    },
    Runner { names: &["pipx"], subs: &["run"], value: &["--spec", "--python"], ..R },
    Runner { names: &["bundle"], subs: &["exec"], ..R },
    Runner { names: &["mise"], subs: &["exec", "x"], ..R },
];

/// The program a package name runs: `@biomejs/biome@1.9` is `biome`.
fn package_name(t: &str) -> String {
    let t = match t.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').map_or(scoped, |(_, name)| name),
        None => t,
    };
    file_name(t.split('@').next().unwrap_or(t))
}

/// Bash's special builtins: assignments before one are kept after it by
/// dash and `sh`, not by bash, so their value is unknown after (AC138).
const SPECIAL: &[&str] = &[
    ":", ".", "break", "continue", "eval", "exec", "exit", "export", "readonly", "return", "set", "shift", "times",
    "trap", "unset", "source",
];

/// What a function definition makes the scan miss (AC136).
const FUNCTION: &str = "a function, whose body runs where, and with the variables, it is called; call a script \
                        file instead";

/// Variables a shell reads code (prompts, expanded under `set -x`) or
/// options from (AC136).
const SHELL_CODE_VARS: &[&str] = &["PS0", "PS1", "PS2", "PS3", "PS4", "SHELLOPTS", "BASHOPTS"];

/// Variables the shell sets itself (AC150): their value is not the one
/// Oxgraft's environment holds, and shells set them differently (`$_` is
/// the last argument, `$OLDPWD` the directory before a `cd`, `$REPLY` what
/// `read` read), so they are not modelled. Names starting with `BASH`,
/// `EPOCH`, `COMP_`, `READLINE_` or `HIST` count too.
const SHELL_VARS: &[&str] = &[
    "_",
    "OLDPWD",
    "LINENO",
    "PPID",
    "SECONDS",
    "RANDOM",
    "SRANDOM",
    "UID",
    "EUID",
    "GROUPS",
    "HOSTNAME",
    "HOSTTYPE",
    "OSTYPE",
    "MACHTYPE",
    "SHLVL",
    "SHELL",
    "REPLY",
    "OPTARG",
    "OPTIND",
    "OPTERR",
    "MAPFILE",
    "COPROC",
    "COPROC_PID",
    "DIRSTACK",
    "FUNCNAME",
    "PIPESTATUS",
    "COLUMNS",
    "LINES",
    "SHELLOPTS",
    "POSIXLY_CORRECT",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
];

/// Whether the shell sets `name` itself (AC150).
fn shell_var(name: &str) -> bool {
    SHELL_VARS.contains(&name) || ["BASH", "EPOCH", "COMP_", "READLINE_", "HIST"].iter().any(|p| name.starts_with(p))
}

/// `shopt` options that change nothing the scan reads (AC136).
const SAFE_SHOPT: &[&str] = &[
    "inherit_errexit",
    "nullglob",
    "failglob",
    "globstar",
    "dotglob",
    "nocaseglob",
    "nocasematch",
    "extquote",
    "checkwinsize",
    "cmdhist",
    "sourcepath",
];

/// `set -o` options that change nothing the scan reads (AC136).
const SAFE_SET_O: &[&str] = &[
    "errexit",
    "nounset",
    "xtrace",
    "verbose",
    "noclobber",
    "pipefail",
    "errtrace",
    "functrace",
    "hashall",
    "monitor",
    "noexec",
    "notify",
    "physical",
    "braceexpand",
    "histexpand",
    "history",
    "ignoreeof",
    "privileged",
    "onecmd",
    "emacs",
    "vi",
    "interactive-comments",
    "nolog",
];

/// Whether Oxgraft's per-call variable `name` holds text the agent chose
/// (not a path Oxgraft made).
fn agent_text(name: &str) -> bool {
    OPAQUE_VARS.contains(&name) && !name.ends_with("_FILE") && name != "OXGRAFT_HOOK_EVENT"
}

/// The files Git Bash may run for a program named by path (AC142): with
/// `windows`, `tool` is run as `tool.exe` (or `.com`, `.bat`, `.cmd`) when
/// `tool` itself is absent. A pure function, tested on every platform.
fn exe_variants(name: &str, windows: bool) -> Vec<String> {
    let mut out = vec![name.to_string()];
    let lower = name.to_ascii_lowercase();
    if windows && ![".exe", ".com", ".bat", ".cmd"].iter().any(|e| lower.ends_with(e)) {
        out.extend([".exe", ".com", ".bat", ".cmd"].iter().map(|e| format!("{name}{e}")));
    }
    out
}

/// Whether a sed script runs no command (AC139): GNU sed's `e` command and
/// the `e` flag of `s` run one. A small reader of sed's syntax; anything it
/// doesn't follow counts as running one.
fn sed_safe(script: &str) -> bool {
    let c: Vec<char> = script.chars().collect();
    let mut i = 0;
    // Skip a delimited part (`/re/`, an `s` pattern) starting after its delimiter.
    let delimited = |i: &mut usize, d: char| -> bool {
        while *i < c.len() && c[*i] != d {
            if c[*i] == '\\' {
                *i += 1;
            } else if c[*i] == '\n' {
                return false;
            }
            *i += 1;
        }
        *i += 1;
        *i <= c.len()
    };
    let to_line_end = |i: &mut usize| {
        while *i < c.len() && c[*i] != '\n' {
            *i += 1;
        }
    };
    loop {
        while i < c.len() && (c[i].is_whitespace() || c[i] == ';') {
            i += 1;
        }
        if i >= c.len() {
            return true;
        }
        // Addresses: `N`, `$`, `/re/`, `\cREc`, `first~step`, `addr1,addr2`, `!`.
        for _ in 0..2 {
            if i >= c.len() {
                return false;
            }
            if c[i] == '/' {
                i += 1;
                if !delimited(&mut i, '/') {
                    return false;
                }
                while i < c.len() && matches!(c[i], 'I' | 'M') {
                    i += 1;
                }
            } else if c[i] == '\\' && i + 1 < c.len() {
                let d = c[i + 1];
                i += 2;
                if !delimited(&mut i, d) {
                    return false;
                }
            } else {
                while i < c.len() && (c[i].is_ascii_digit() || matches!(c[i], '$' | '~' | '+')) {
                    i += 1;
                }
            }
            if i < c.len() && c[i] == ',' {
                i += 1;
                continue;
            }
            break;
        }
        while i < c.len() && (c[i] == '!' || c[i] == ' ') {
            i += 1;
        }
        let Some(&cmd) = c.get(i) else { return false };
        i += 1;
        match cmd {
            '{' | '}' | '=' | 'd' | 'D' | 'g' | 'G' | 'h' | 'H' | 'n' | 'N' | 'p' | 'P' | 'x' | 'z' | 'F' => {}
            'l' | 'q' | 'Q' | 'L' => {
                while i < c.len() && (c[i].is_ascii_digit() || c[i] == ' ') {
                    i += 1;
                }
            }
            's' | 'y' => {
                let Some(&d) = c.get(i) else { return false };
                if d == '\n' || d == '\\' {
                    return false;
                }
                i += 1;
                if !delimited(&mut i, d) || !delimited(&mut i, d) {
                    return false;
                }
                if cmd == 's' {
                    while i < c.len() && !matches!(c[i], ';' | '\n' | '}') {
                        match c[i] {
                            'e' => return false,
                            'w' => {
                                to_line_end(&mut i);
                                break;
                            }
                            'g' | 'p' | 'i' | 'I' | 'm' | 'M' | ' ' => i += 1,
                            d if d.is_ascii_digit() => i += 1,
                            _ => return false,
                        }
                    }
                }
            }
            'a' | 'i' | 'c' | 'r' | 'R' | 'w' | 'W' | 'b' | 't' | 'T' | ':' | '#' | 'v' => to_line_end(&mut i),
            _ => return false,
        }
    }
}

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
    // Python imports `usercustomize.py` and `.pth` files below these, and
    // the module `PYTHONBREAKPOINT` names (SPEC-0005 AC178).
    "PYTHONUSERBASE",
    "PYTHONPLATLIBDIR",
    "PYTHONBREAKPOINT",
    "PERL5DB",
    "LUA_PATH",
    "LUA_CPATH",
    "LUA_INIT",
    "TCLLIBPATH",
    "CLASSPATH",
    "R_PROFILE",
    "R_PROFILE_USER",
    "R_LIBS",
    "R_LIBS_USER",
    "R_ENVIRON",
    "R_ENVIRON_USER",
    "PHPRC",
    "PHP_INI_SCAN_DIR",
    "JULIA_LOAD_PATH",
    "JULIA_DEPOT_PATH",
    "ERL_LIBS",
    "GEM_HOME",
    "GEM_PATH",
    "GIT_EXEC_PATH",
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
    if t.starts_with('@') {
        return false;
    }
    written_path(t) || names_file(t, cwds)
}

/// Whether `t` is written as a path (AC132, AC157): it holds a path
/// separator, starts with `./`, `../` or `.name`, or ends in a script's
/// extension; whatever is there now.
fn written_path(t: &str) -> bool {
    if t.is_empty() || t.contains("://") {
        return false;
    }
    if here_or_above(t).is_some() {
        return false;
    }
    let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
    if t.contains(sep) || t.strip_prefix('.').is_some_and(|r| r.starts_with(|c: char| c.is_alphabetic() || c == '.')) {
        return true;
    }
    t.rsplit_once('.').is_some_and(|(_, ext)| SCRIPT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// The directory `t` names when it is `.`, `..`, `./`, `../`, or Go's
/// `...` pattern (`...`, `./...`, `dir/...`): the directory the pattern
/// starts in (SPEC-0005 AC171).
fn here_or_above(t: &str) -> Option<&str> {
    match t {
        "." | "./" | "..." => Some("."),
        ".." | "../" => Some(".."),
        _ => t.strip_suffix("/...").map(|d| if d.is_empty() { "/" } else { d }),
    }
}

/// Options of known programs whose value names packages or test specs, not
/// a path the program runs from (SPEC-0005 AC170): `pnpm --filter web`,
/// `npm -w web`, `cargo test -p api`. Options that change where scripts
/// come from (`--prefix`, `--cwd`, `--dir`, `-C`) are not among them.
const PACKAGE_OPTIONS: &[(&str, &[&str])] = &[
    ("pnpm", &["--filter", "-F"]),
    ("turbo", &["--filter", "-F"]),
    ("npm", &["-w", "--workspace"]),
    ("cargo", &["-p", "--package"]),
    ("cypress", &["--spec"]),
];

/// Programs known to write the file an option's value names (`go build -o
/// app`, `cc -o a.out`, `curl --output=x`), with those options: a name
/// given so that becomes a file while the hook runs is its output
/// (SPEC-0005 AC182). For any other program `-o` may name a file it reads
/// or runs, so its value is no output (AC187).
const OUTPUT_OPTIONS: &[(&str, &[&str])] = &[
    ("go", &["-o"]),
    ("cc", &["-o"]),
    ("c++", &["-o"]),
    ("gcc", &["-o"]),
    ("g++", &["-o"]),
    ("clang", &["-o"]),
    ("clang++", &["-o"]),
    ("rustc", &["-o"]),
    ("swiftc", &["-o"]),
    ("ld", &["-o"]),
    ("curl", &["-o", "--output"]),
    ("wget", &["-O", "--output-document"]),
    ("esbuild", &["--outfile"]),
    ("pandoc", &["-o", "--output"]),
];

/// Whether `option` of `program` names the file it writes (AC187).
fn output_option(program: &str, option: &str) -> bool {
    OUTPUT_OPTIONS.iter().any(|(p, opts)| *p == program && opts.contains(&option))
}

/// Whether `option` of `program` names packages (AC170).
fn package_option(program: &str, option: &str) -> bool {
    PACKAGE_OPTIONS.iter().any(|(p, opts)| *p == program && opts.contains(&option))
}

/// Whether `t` names a file in one of `cwds` now.
fn names_file(t: &str, cwds: &Cwds) -> bool {
    !t.is_empty() && cwds.as_ref().is_some_and(|dirs| dirs.iter().any(|d| d.join(t).is_file()))
}

/// Programs whose directory arguments are where they collect the tests or
/// sources they would run anyway (`pytest tests/`, `go test ./pkg`), with
/// the subcommands that do so (empty: any): a directory given to them is
/// data (SPEC-0005 AC156). Any other program given a directory the agent
/// can write is not modelled where hooks are strict (`run-parts ./hooks`,
/// `go run ./cmd`, `npx ./pkg`).
const DIR_COLLECTORS: &[(&str, &[&str])] = &[
    ("pytest", &[]),
    ("py.test", &[]),
    ("jest", &[]),
    ("vitest", &[]),
    ("mocha", &[]),
    ("go", &["test", "vet", "build", "list", "fmt"]),
    // Go analyzers: they load and check packages, and run none of their
    // code (SPEC-0005 AC179).
    ("golangci-lint", &["run"]),
    ("staticcheck", &[]),
    ("govulncheck", &[]),
];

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

/// Which start-up variables a shell the command starts reads before its
/// code (SPEC-0005 AC192), as `dash`, `bash` and `bash --posix` do: bash
/// runs `BASH_ENV` when not interactive and not in POSIX mode (`--posix`,
/// or started as `sh`; `-o posix` is not modelled at all); `ENV` is read
/// only by an interactive shell (`-i`), and by bash only in POSIX mode.
/// Any other shell may read either. `POSIXLY_CORRECT` and `SHELLOPTS` in
/// the environment, which also stop bash reading `BASH_ENV`, are ignored.
#[derive(Clone, Copy)]
struct Startup {
    bash_env: bool,
    env: bool,
}

impl Startup {
    const ANY: Self = Self { bash_env: true, env: true };

    fn of(program: &str, interactive: bool, posix: bool) -> Self {
        let name = file_name(program);
        match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
            "bash" => Self { bash_env: !interactive && !posix, env: interactive && posix },
            // `sh` is dash, or bash (macOS, Git Bash) in POSIX mode.
            "sh" | "dash" | "ash" | "posh" => Self { bash_env: false, env: interactive },
            _ => Self::ANY,
        }
    }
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

    /// The choke point of strict mode's allowlist (SPEC-0005 AC136): a
    /// construct the scan does not model completely. Where hooks are strict
    /// the hook is not run; elsewhere it is only named.
    fn unmodelled(&mut self, why: impl Into<String>) {
        self.out.strict_unreadable.push(why.into());
    }

    fn save(&self, cwds: &Cwds, pending: &Cwds) -> State {
        State {
            cwds: cwds.clone(),
            pending: pending.clone(),
            vars: self.vars.clone(),
            tainted: self.tainted,
            path: self.path.clone(),
            noglob: self.noglob,
            ifs_set: self.ifs_set,
            ints: self.ints.clone(),
            sourced: self.sourced,
        }
    }

    /// Back to `state`'s variables and options (a subshell ended).
    fn restore(&mut self, state: State) {
        self.vars = state.vars;
        self.tainted = state.tainted;
        self.path = state.path;
        self.noglob = state.noglob;
        self.ifs_set = state.ifs_set;
        self.ints = state.ints;
        self.sourced = state.sourced;
    }

    /// The variables and options now, without the directories.
    fn snapshot(&self) -> Box<State> {
        Box::new(self.save(&None, &None))
    }

    /// The variables and options either way through the command may leave
    /// (SPEC-0005 AC168): see [`merged`].
    fn merge(&mut self, other: &State) {
        let mut now = self.save(&None, &None);
        merged(&mut now, other);
        self.restore(now);
    }

    /// Whether the variables and options are as in `other`.
    fn same(&self, other: &State) -> bool {
        (Rc::ptr_eq(&self.vars, &other.vars) || self.vars == other.vars)
            && self.tainted == other.tainted
            && self.path == other.path
            && self.noglob == other.noglob
            && self.ifs_set == other.ifs_set
            && self.sourced == other.sourced
            && self.ints == other.ints
    }

    /// A list starting now, inside a compound command or after a separator:
    /// where it starts is kept only when the command has a `|` or `&`.
    fn level(&self, pipes: bool, background: bool) -> Level {
        Level {
            pipe_start: pipes.then(|| self.snapshot()),
            list_start: background.then(|| self.snapshot()),
            ..Level::default()
        }
    }

    /// After a command ending in `sep` (SPEC-0005 AC168): a pipeline's
    /// members and a list run in the background run in subshells, whose
    /// assignments may or may not take effect (bash's `lastpipe`); after
    /// `&&` and `||` the next command may be skipped, and what skips it
    /// joins the command after.
    fn separated(&mut self, level: &mut Level, sep: &str, pipes: bool, background: bool) {
        if matches!(sep, "|" | "|&") {
            level.piped = true;
            return;
        }
        if std::mem::take(&mut level.piped)
            && let Some(start) = &level.pipe_start
        {
            self.merge(start);
        }
        match sep {
            "&&" => {
                // Failing, the next command is skipped up to a `||`;
                // what succeeded and skipped here runs it.
                level.skip_fail = Some(joined(level.skip_fail.take(), self.snapshot()));
                if let Some(ok) = level.skip_ok.take() {
                    self.merge(&ok);
                }
            }
            "||" => {
                level.skip_ok = Some(joined(level.skip_ok.take(), self.snapshot()));
                if let Some(fail) = level.skip_fail.take() {
                    self.merge(&fail);
                }
            }
            _ => {
                for skipped in [level.skip_ok.take(), level.skip_fail.take()].into_iter().flatten() {
                    self.merge(&skipped);
                }
                if sep == "&"
                    && let Some(start) = &level.list_start
                {
                    self.merge(start);
                }
                level.list_start = background.then(|| self.snapshot());
            }
        }
        level.pipe_start = pipes.then(|| self.snapshot());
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
        let mut cmd = Cmd::default();
        // Every word of `cmd` so far is a reserved word.
        let mut reserved_only = true;
        // After `time` (1) or `time -p` (2), which `-p` and `--` may follow.
        let mut timed = 0u8;
        // The command is a `coproc`'s, run in a subshell (AC177).
        let mut coproc = false;
        let mut prev_pipe = false;
        let mut pipeline: Vec<Vec<Word>> = Vec::new();
        // `case` statements open, and whether a pattern (up to its `)`) is next.
        let mut cases = 0usize;
        let mut in_pattern = false;
        // The next redirection is for a descriptor other than stdin.
        let mut other_fd = false;
        let traps = self.traps.len();
        let toks = &lexed.toks;
        // Compound commands open, and the lists around them (AC168).
        let pipes = toks.iter().any(|t| matches!(t, Tok::Op("|" | "|&")));
        let background = toks.iter().any(|t| matches!(t, Tok::Op("&")));
        let mut frames: Vec<Frame> = Vec::new();
        let mut top = self.level(pipes, background);
        let mut i = 0;
        while i <= toks.len() {
            let tok = toks.get(i);
            // Only reserved words so far: a new command starts here.
            let starting = cmd.stdin.is_none() && reserved_only;
            if cases > 0 && starting && matches!(tok, Some(Tok::Word(w)) if w.is("esac")) {
                cases -= 1;
                in_pattern = false;
                if let Some(at) = frames.iter().rposition(|f| matches!(f.kind, FrameKind::Case { .. }))
                    && let Some(Frame { kind: FrameKind::Case { ways, .. }, .. }) = frames.drain(at..).next()
                {
                    self.merge(&ways);
                }
                i += 1;
                continue;
            }
            if starting && !in_pattern && matches!(tok, Some(Tok::Word(w)) if w.is("coproc")) {
                // bash runs a coprocess in a subshell: what it sets and the
                // directory it changes to stay there (SPEC-0005 AC177).
                let word = |n: usize| match toks.get(n) {
                    Some(Tok::Word(w)) => Some(w),
                    _ => None,
                };
                let mut at = i + 1;
                let opens = |n: usize| word(n).is_some_and(|w| w.is("{")) || matches!(toks.get(n), Some(Tok::Op("(")));
                // `coproc NAME { …; }`: `NAME` and `NAME_PID` hold
                // descriptors and a process id (AC150); else `COPROC`.
                let name = match word(at) {
                    Some(w) if !opens(at) && opens(at + 1) => {
                        at += 1;
                        w.literal()
                    }
                    _ => "COPROC".to_string(),
                };
                self.set_var(&name, None);
                self.set_var(&format!("{name}_PID"), None);
                // dash (and bash 3.2) has no `coproc` and runs one from
                // `PATH` (SPEC-0005 AC186).
                let path = self.path.clone();
                self.lookup("coproc", &path, &cwds);
                match toks.get(at) {
                    Some(Tok::Word(w)) if w.is("{") => {
                        frames.push(Frame {
                            kind: FrameKind::Coproc(Box::new(self.save(&cwds, &pending))),
                            level: self.level(pipes, background),
                        });
                        i = at + 1;
                    }
                    // `( … )` is a subshell already; `coproc()` defines a
                    // function in dash (SPEC-0005 AC183).
                    Some(Tok::Op("(")) => {
                        if matches!(toks.get(at + 1), Some(Tok::Op(")"))) {
                            self.unmodelled(FUNCTION);
                        }
                        i = at;
                    }
                    Some(Tok::Word(w))
                        if ["if", "while", "until", "for", "select", "case", "[["].iter().any(|r| w.is(r)) =>
                    {
                        self.unmodelled(format!(
                            "`coproc` running `{}`: only a simple command, `{{ …; }}` or `( … )` is modelled",
                            w.literal()
                        ));
                        i = at;
                    }
                    _ => {
                        coproc = true;
                        i = at;
                    }
                }
                continue;
            }
            if starting
                && let Some(Tok::Word(w)) = tok
                && let Some(again) = self.keyword(w, i, &mut frames, &mut cwds, &mut pending, pipes, background)
            {
                // A loop's body is read again from where it starts.
                i = again;
                cmd = Cmd::default();
                reserved_only = true;
                prev_pipe = false;
                pipeline.clear();
                other_fd = false;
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
                frames.push(Frame {
                    kind: FrameKind::Case { branch: self.snapshot(), ways: self.snapshot() },
                    level: self.level(pipes, background),
                });
                continue;
            }
            match tok {
                Some(Tok::Word(w)) => {
                    if starting && w.is("[[") {
                        // dash has no `[[` and runs one from `PATH` (SPEC-0005 AC186).
                        let path = self.path.clone();
                        self.lookup("[[", &path, &cwds);
                        // A test: `<`, `>`, `&&` inside are not the shell's.
                        let mut test = Vec::new();
                        i += 1;
                        while i < toks.len() && !matches!(&toks[i], Tok::Word(w) if w.is("]]")) {
                            if let Tok::Word(w) = &toks[i] {
                                self.subs(w, &cwds);
                                test.push(w.clone());
                            }
                            i += 1;
                        }
                        self.double_bracket(&test, &cwds);
                    } else {
                        // bash's `time [-p] [--]` comes before a command as `!`
                        // does (SPEC-0005 AC175).
                        let prefix = starting
                            && (w.is("time")
                                || (timed == 1 && (w.is("-p") || w.is("--")))
                                || (timed == 2 && w.is("--")));
                        timed = match timed {
                            _ if starting && w.is("time") => 1,
                            1 if w.is("-p") => 2,
                            _ => 0,
                        };
                        reserved_only &= prefix || RESERVED.iter().any(|r| w.is(r));
                        cmd.words.push(w.clone());
                    }
                }
                Some(Tok::Arith(text, effects)) => {
                    self.subs(effects, &cwds);
                    self.arith(text, &cwds);
                }
                Some(Tok::Op("fd")) => other_fd = true,
                Some(Tok::FdVar(name)) => {
                    self.set_var(name, None);
                    self.unmodelled(format!(
                        "`{{{name}}}` before a redirection, which bash reads as storing a descriptor in `{name}` and \
                         dash as a word of the command"
                    ));
                }
                Some(Tok::Op(
                    op @ ("<" | "<>" | ">" | ">>" | ">|" | "&>" | "&>>" | "<&" | ">&" | "<<" | "<<-" | "<<<"),
                )) => {
                    if let Some(Tok::Word(target)) = toks.get(i + 1) {
                        self.subs(target, &cwds);
                        match *op {
                            "<<" | "<<-" => {
                                let (body, effects) = lexed.bodies.get(&(i + 1)).cloned().unwrap_or_default();
                                // An unquoted here-document's substitutions run
                                // whatever reads it (AC137).
                                self.subs(&effects, &cwds);
                                if !other_fd {
                                    cmd.stdin = Some(Stdin::Here(body));
                                }
                            }
                            _ if other_fd => {}
                            "<" | "<>" => cmd.stdin = Some(Stdin::File(target.clone())),
                            "<<<" => cmd.stdin = Some(Stdin::Text(target.clone())),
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
                    let mut done = std::mem::take(&mut cmd);
                    // `! (…)`, `time (…)`: a subshell, not a function's name.
                    let only_reserved = std::mem::replace(&mut reserved_only, true);
                    timed = 0;
                    let in_coproc = std::mem::take(&mut coproc);
                    if sep == "(" && !done.words.is_empty() && !only_reserved {
                        // `NAME=(…)` or `NAME() …`.
                        if done.words.last().is_some_and(|w| w.assign.is_some()) {
                            self.unmodelled("an array assignment `NAME=(…)`, which Oxgraft does not model");
                        } else {
                            self.unmodelled(FUNCTION);
                        }
                    } else if sep == "("
                        && done.words.last().is_some_and(|w| w.is("time"))
                        && matches!(toks.get(i + 1), Some(Tok::Op(")")))
                    {
                        // `time()`, `time ( )`: dash has no reserved word
                        // `time` and defines a function by that name, which
                        // a later `time` runs (SPEC-0005 AC183).
                        self.unmodelled(FUNCTION);
                    }
                    if !done.words.is_empty() || done.stdin.is_some() {
                        let words = done.words.clone();
                        let next_pipe = matches!(sep, "|" | "|&");
                        let before = if prev_pipe { pipeline.clone() } else { Vec::new() };
                        done.apart = next_pipe || prev_pipe || sep == "&" || in_coproc;
                        let saved = in_coproc.then(|| self.save(&cwds, &pending));
                        let target = self.command(done, &cwds, &before);
                        if let Some(saved) = saved {
                            self.restore(saved);
                        }
                        if let Some(target) = target
                            && !in_coproc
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
                    // What the command's place in its lists means for what it set (AC168).
                    if sep != "(" {
                        let level = match frames.last_mut() {
                            Some(f) => &mut f.level,
                            None => &mut top,
                        };
                        let end = if sep == ")" { ";" } else { sep };
                        self.separated(level, end, pipes, background);
                    }
                    if sep == ";;" && cases > 0 {
                        in_pattern = true;
                        // The next pattern's commands start where the patterns are matched.
                        if let Some(Frame { kind: FrameKind::Case { branch, ways }, level }) = frames.last_mut() {
                            merged(ways, &self.snapshot());
                            self.restore((**branch).clone());
                            *level = self.level(pipes, background);
                        }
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
                        "(" => frames.push(Frame {
                            kind: FrameKind::Sub(Box::new(self.save(&cwds, &pending))),
                            level: self.level(pipes, background),
                        }),
                        ")" => {
                            if let Some(at) = frames.iter().rposition(|f| matches!(f.kind, FrameKind::Sub(_)))
                                && let Some(Frame { kind: FrameKind::Sub(state), .. }) = frames.drain(at..).next()
                            {
                                cwds = state.cwds.clone();
                                pending = state.pending.clone();
                                self.restore(*state);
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

    /// A reserved word that opens, divides or closes a compound command
    /// (SPEC-0005 AC168): the branches' states are kept apart and joined
    /// where the command ends. `Some(index)` when a loop's body is to be
    /// read again from that token, as what it set may change what it runs
    /// the next time round.
    #[allow(clippy::too_many_arguments)]
    fn keyword(
        &mut self,
        w: &Word,
        i: usize,
        frames: &mut Vec<Frame>,
        cwds: &mut Cwds,
        pending: &mut Cwds,
        pipes: bool,
        background: bool,
    ) -> Option<usize> {
        let word = if w.quoted { String::new() } else { w.literal() };
        match word.as_str() {
            "{" => frames.push(Frame { kind: FrameKind::Brace, level: self.level(pipes, background) }),
            "if" => frames
                .push(Frame { kind: FrameKind::If { branch: None, ways: None }, level: self.level(pipes, background) }),
            "while" | "until" | "for" | "select" => frames.push(Frame {
                kind: FrameKind::Loop { at: i, start: Box::new(self.save(cwds, &None)) },
                level: self.level(pipes, background),
            }),
            "then" => {
                if let Some(Frame { kind: FrameKind::If { branch, ways }, .. }) = frames.last_mut() {
                    // The condition failed (and there is no `else`): no branch runs.
                    let now = self.snapshot();
                    *ways = Some(joined(ways.take(), now.clone()));
                    *branch = Some(now);
                }
            }
            "elif" | "else" => {
                if let Some(Frame { kind: FrameKind::If { branch: Some(branch), ways }, level }) = frames.last_mut() {
                    *ways = Some(joined(ways.take(), self.snapshot()));
                    self.restore((**branch).clone());
                    *level = self.level(pipes, background);
                }
            }
            "fi" => {
                if let Some(Frame { kind: FrameKind::If { .. }, .. }) = frames.last()
                    && let Some(Frame { kind: FrameKind::If { ways: Some(ways), .. }, .. }) = frames.pop()
                {
                    self.merge(&ways);
                }
            }
            "}" => match frames.last() {
                Some(Frame { kind: FrameKind::Brace, .. }) => {
                    frames.pop();
                }
                Some(Frame { kind: FrameKind::Coproc(_), .. }) => {
                    // A coprocess ended: back to the state it started in (AC177).
                    if let Some(Frame { kind: FrameKind::Coproc(state), .. }) = frames.pop() {
                        *cwds = state.cwds.clone();
                        *pending = state.pending.clone();
                        self.restore(*state);
                    }
                }
                _ => {}
            },
            "done" => {
                let Some(Frame { kind: FrameKind::Loop { at, start }, level }) = frames.last_mut() else {
                    return None;
                };
                self.merge(start);
                let places = union(&start.cwds, cwds);
                if self.same(start) && places == start.cwds {
                    frames.pop();
                    *cwds = places;
                    return None;
                }
                if self.passes < MAX_PASSES {
                    self.passes += 1;
                    let again = *at + 1;
                    **start = self.save(&places, &None);
                    *cwds = places;
                    *level = self.level(pipes, background);
                    return Some(again);
                }
                frames.pop();
                self.unmodelled("loops whose variables or directories change more times than Oxgraft follows");
                self.tainted = true;
                self.path = Search::Unknown;
                *cwds = None;
            }
            _ => {}
        }
        None
    }

    /// What expanding `w` does besides giving its value: the command and
    /// process substitutions in it and inside its `${…}` and `$((…))` run
    /// (AC137), `${x:=…}` assigns (AC138), arithmetic is evaluated (AC140),
    /// and what it holds that the scan does not model is named (AC136).
    fn subs(&mut self, w: &Word, cwds: &Cwds) {
        for p in w.parts.iter().chain(&w.inner) {
            if let Part::Sub(text) | Part::Proc(text) = p {
                let text = text.clone();
                let saved = self.save(cwds, &None);
                self.run(&text, cwds.clone());
                // A substitution runs in a subshell: nothing it sets stays.
                self.restore(saved);
            }
        }
        for name in &w.sets {
            self.set_var(name, None);
        }
        for text in &w.arith {
            self.arith(text, cwds);
        }
        for why in &w.unmodelled {
            self.unmodelled(why.clone());
        }
        for p in &w.parts {
            if let Part::Var(name, _) | Part::Param(name, _) = p
                && shell_var(name)
            {
                self.unmodelled(format!("`${name}`, which the shell sets itself and Oxgraft does not follow"));
            }
        }
    }

    /// Set a variable the command assigns; `None` when its value can't be known.
    fn set_var(&mut self, name: &str, value: Option<String>) {
        // Programs read their configuration and start-up code below `HOME`
        // and the XDG directories (git's `~/.gitconfig` and its
        // `core.fsmonitor`, Python's `usercustomize.py`): one the hook
        // moves is not followed (SPEC-0005 AC169).
        if (name == "HOME" || name.starts_with("XDG_"))
            && !matches!((self.env.lookup)(name), Some(Some(v)) if value.as_ref() == Some(&v))
        {
            self.unmodelled(format!(
                "`{name}` set by the hook to another value: programs read their configuration and start-up code \
                 from there (git's `.gitconfig`, Python's `usercustomize.py`), which Oxgraft does not follow"
            ));
        }
        // A shell expands `BASH_ENV` and `ENV` (parameters, command
        // substitution, arithmetic) before it runs the file: a value with
        // `$` or a backtick, or one that can't be read, names no file the
        // scan can pin (SPEC-0005 AC190).
        if matches!(name, "BASH_ENV" | "ENV") {
            match &value {
                Some(v) if v.contains(['$', '`']) => self.unmodelled(format!(
                    "`{name}` set to `{v}`, which a shell expands (running what a `$(…)` in it names) before it \
                     runs the file"
                )),
                Some(_) => {}
                None => self.unmodelled(format!(
                    "`{name}` set to a value that can't be read, which names a file a shell runs as it starts"
                )),
            }
        }
        match name {
            "PATH" => self.path = Search::from(value.clone()),
            "IFS" => self.ifs_set = true,
            _ => {}
        }
        self.ints.retain(|n| n != name);
        // Every join compares the variables either way holds: past
        // [`MAX_VARS`] of them none is followed (SPEC-0005 AC180).
        if !self.vars.contains_key(name) && self.vars.len() >= MAX_VARS {
            // Said even when a command already tainted the variables, which
            // alone is no refusal (SPEC-0005 AC188).
            if !self.var_cap {
                self.var_cap = true;
                self.unmodelled(format!("more than {MAX_VARS} variables, more than Oxgraft follows"));
            }
            self.tainted = true;
            return;
        }
        Rc::make_mut(&mut self.vars).insert(name.to_string(), value);
    }

    /// Arithmetic `text` (`$((…))`, `((…))`, `let`, `${x:N}`): bash
    /// evaluates the value of a variable named in it as arithmetic too, and
    /// `a[$(cmd)]` there runs `cmd`. Modelled only when every operand is a
    /// number or a variable known to hold one (AC140).
    fn arith(&mut self, text: &str, cwds: &Cwds) {
        let chars: Vec<char> = text.chars().collect();
        let mut ok = true;
        let mut assigned = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_digit() {
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '#' || chars[i] == '_') {
                    i += 1;
                }
                continue;
            }
            let dollar = c == '$';
            let start = if dollar { i + 1 + usize::from(chars.get(i + 1) == Some(&'{')) } else { i };
            if dollar && chars.get(start).is_some_and(|c| "#?$!".contains(*c)) {
                i = start + 1 + usize::from(start > i + 1);
                continue;
            }
            if chars.get(start).is_some_and(|c| c.is_ascii_alphabetic() || *c == '_') {
                let mut j = start;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let name: String = chars[start..j].iter().collect();
                if start > i + 1 {
                    if chars.get(j) != Some(&'}') {
                        ok = false;
                        break;
                    }
                    j += 1;
                }
                match self.var(&name, cwds) {
                    Val::Known(v) if v.trim().is_empty() || v.trim().parse::<i64>().is_ok() => {}
                    _ if !self.tainted && self.ints.contains(&name) => {}
                    _ => ok = false,
                }
                let after: String = chars[j..].iter().collect::<String>();
                let after = after.trim_start();
                let before: String = chars[..i].iter().collect::<String>();
                let assigns = (after.starts_with('=') && !after.starts_with("=="))
                    || ["+=", "-=", "*=", "/=", "%=", "<<=", ">>=", "&=", "^=", "|=", "++", "--"]
                        .iter()
                        .any(|op| after.starts_with(op))
                    || before.trim_end().ends_with("++")
                    || before.trim_end().ends_with("--");
                if assigns && !dollar {
                    assigned.push(name);
                }
                i = j;
                continue;
            }
            if !(c.is_whitespace() || "+-*/%<>=!&|^~?:,()".contains(c)) {
                ok = false;
                break;
            }
            i += 1;
        }
        if !ok {
            self.unmodelled(format!(
                "the arithmetic `{}`, where bash runs code a variable's value holds (`a[$(cmd)]`)",
                text.trim()
            ));
        }
        for name in assigned {
            self.set_var(&name, None);
            if ok && self.vars.contains_key(&name) {
                self.ints.push(name);
            }
        }
    }

    /// `[[ … ]]` (AC140): `-eq` and the other arithmetic comparisons
    /// evaluate their operands as arithmetic, and `-v` a subscript; other
    /// tests (`-f x`, `==`, `=~`) run nothing.
    fn double_bracket(&mut self, words: &[Word], cwds: &Cwds) {
        for (n, w) in words.iter().enumerate() {
            if w.quoted {
                continue;
            }
            let op = w.literal();
            if matches!(op.as_str(), "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge") {
                for side in [n.checked_sub(1).and_then(|p| words.get(p)), words.get(n + 1)] {
                    self.number(side, cwds, "`[[ … ]]`");
                }
            } else if op == "-v" {
                self.name_arg(words.get(n + 1), cwds, "`[[ -v`");
            }
        }
    }

    /// An operand bash evaluates as arithmetic: modelled when its value is
    /// a number, or `$#`, `$?`, `$$`, `$!` (AC140).
    fn number(&mut self, w: Option<&Word>, cwds: &Cwds, what: &str) {
        let Some(w) = w else { return };
        match self.value(w, cwds) {
            Val::Known(v) => self.arith(&v, cwds),
            _ if matches!(w.parts.as_slice(), [Part::Special('#' | '?' | '$' | '!')])
                || matches!(w.parts.as_slice(), [Part::Lit(s), Part::Special('#' | '?' | '$' | '!')] if s.is_empty()) =>
                {}
            _ => self.unmodelled(format!("{what} compares a value that can't be read as arithmetic")),
        }
    }

    /// A word a builtin takes as a variable's name: anything but a plain
    /// name (`a[$(cmd)]`, a value that can't be read) is not modelled (AC140).
    fn name_arg(&mut self, w: Option<&Word>, cwds: &Cwds, what: &str) {
        let Some(w) = w else { return };
        match self.value(w, cwds) {
            Val::Known(n) if valid_name(&n) => {}
            Val::Known(n) => self.unmodelled(format!("{what} `{n}`: a name with a subscript is arithmetic")),
            _ => self.unmodelled(format!("{what} is given a name that can't be read")),
        }
    }

    /// Whether `name`'s value, when it can't be read, may have come from a
    /// command or a file (a variable `read`, a substitution or `.` set).
    fn controlled_var(&self, name: &str) -> bool {
        self.tainted || self.vars.get(name) == Some(&None) || shell_var(name)
    }

    /// Whether `w`, once expanded, may hold text the agent chose: a
    /// command's output, a variable set from one, a file `find` finds, or a
    /// value Oxgraft sets from the agent's call.
    fn controlled(w: &Word) -> bool {
        w.parts.iter().any(|p| match p {
            Part::Sub(_) | Part::Proc(_) | Part::Found | Part::Output(_) => true,
            Part::Opaque(name) => agent_text(name),
            _ => false,
        })
    }

    fn var(&self, name: &str, cwds: &Cwds) -> Val {
        if self.tainted {
            return Val::Unknown(format!("`${name}` after a command that can change variables"));
        }
        if shell_var(name) {
            return Val::Unknown(format!("`${name}`, which the shell sets itself"));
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
                    Search::Unknown | Search::Sourced | Search::Either(_) => Val::Unknown("`$PATH`".into()),
                };
            }
            "PWD" => {
                return match cwds.as_deref() {
                    Some([one]) => Val::Known(one.to_string_lossy().into_owned()),
                    _ => Val::Unknown("`$PWD`".into()),
                };
            }
            // The shell sets `IFS` itself, whatever it inherits.
            "IFS" => return Val::Known(" \t\n".into()),
            n if OPAQUE_VARS.contains(&n) => return Val::Opaque,
            _ => {}
        }
        match (self.env.lookup)(name) {
            Some(v) => Val::Known(v.unwrap_or_default()),
            None => Val::Unknown(format!("`${name}`, which the hook may not get")),
        }
    }

    /// The words a command's words expand to, as `sh` makes them (AC136):
    /// variables are replaced by their values (once, before the command's
    /// own assignments take effect), and an unquoted one is split on blanks
    /// into words and globbed. A split that can't be known (an `IFS` the
    /// command sets) leaves a value that can't be read. With `decl` (the
    /// arguments of `export`, `local`, …) assignments are not split.
    fn expand(&mut self, words: &[Word], cwds: &Cwds, decl: bool) -> Vec<Word> {
        let mut out = Vec::new();
        for (n, w) in words.iter().enumerate() {
            let keep_assign = decl && w.assign.is_some();
            let mut base = Word {
                quoted: w.quoted,
                glob: w.glob,
                bracket: w.bracket,
                assign: if keep_assign { w.assign.clone() } else { None },
                ..Word::default()
            };
            let mut parts = w.parts.clone();
            if !keep_assign && let Some(name) = &w.assign {
                parts.insert(0, Part::Lit(format!("{name}=")));
            }
            let split = !keep_assign;
            let mut fields: Vec<Word> = Vec::new();
            let mut cur: Option<Word> = keep_assign.then(|| base.clone());
            for p in parts {
                let into = |cur: &mut Option<Word>, base: &Word| -> usize {
                    if cur.is_none() {
                        *cur = Some(base.clone());
                    }
                    0
                };
                match p {
                    Part::Var(name, quoted) => match self.var(&name, cwds) {
                        Val::Known(v) if quoted || !split => {
                            into(&mut cur, &base);
                            let c = cur.as_mut().expect("just set");
                            for ch in v.chars() {
                                c.lit(ch);
                            }
                            if !quoted && v.contains(['*', '?', '[']) && !self.noglob && !keep_assign {
                                c.glob = true;
                            }
                        }
                        Val::Known(_) if self.ifs_set => {
                            into(&mut cur, &base);
                            cur.as_mut().expect("just set").parts.push(Part::Output(format!(
                                "`${name}`, split into words on an `IFS` the command sets"
                            )));
                        }
                        Val::Known(v) => {
                            base.quoted = true;
                            for (k, piece) in v.split([' ', '\t', '\n']).enumerate() {
                                if k > 0
                                    && let Some(f) = cur.take()
                                {
                                    fields.push(f);
                                }
                                if !piece.is_empty() {
                                    into(&mut cur, &base);
                                    let c = cur.as_mut().expect("just set");
                                    c.quoted = true;
                                    for ch in piece.chars() {
                                        c.lit(ch);
                                    }
                                    if piece.contains(['*', '?', '[']) && !self.noglob {
                                        c.glob = true;
                                    }
                                }
                            }
                        }
                        Val::Opaque => {
                            into(&mut cur, &base);
                            cur.as_mut().expect("just set").parts.push(Part::Opaque(name));
                        }
                        Val::Unknown(why) => {
                            into(&mut cur, &base);
                            let part = if !self.tainted && self.ints.contains(&name) {
                                Part::Number(name)
                            } else if self.controlled_var(&name) {
                                Part::Output(why)
                            } else {
                                Part::Unknown(why)
                            };
                            cur.as_mut().expect("just set").parts.push(part);
                        }
                    },
                    Part::Home => {
                        into(&mut cur, &base);
                        let part = match self.var("HOME", cwds) {
                            Val::Known(v) => Part::Lit(v),
                            _ => Part::Unknown("`~`".into()),
                        };
                        let c = cur.as_mut().expect("just set");
                        match (part, c.parts.last_mut()) {
                            (Part::Lit(v), Some(Part::Lit(s))) => s.push_str(&v),
                            (part, _) => c.parts.push(part),
                        }
                    }
                    Part::Param(name, why) => {
                        into(&mut cur, &base);
                        let controlled = self.controlled_var(&name) || !w.inner.is_empty();
                        cur.as_mut().expect("just set").parts.push(if controlled {
                            Part::Output(why)
                        } else {
                            Part::Param(name, why)
                        });
                    }
                    Part::Lit(s) => {
                        into(&mut cur, &base);
                        let c = cur.as_mut().expect("just set");
                        match c.parts.last_mut() {
                            Some(Part::Lit(t)) => t.push_str(&s),
                            _ => c.parts.push(Part::Lit(s)),
                        }
                    }
                    other => {
                        into(&mut cur, &base);
                        cur.as_mut().expect("just set").parts.push(other);
                    }
                }
            }
            if let Some(f) = cur {
                fields.push(f);
            }
            if fields.is_empty() && n == 0 && !w.parts.is_empty() {
                self.unmodelled(
                    "the word naming the program expands to nothing, so the next word is run instead; name the \
                     program directly",
                );
            }
            out.extend(fields);
        }
        out
    }

    /// The value of `w`, with an assignment's name when it is one.
    fn value(&self, w: &Word, cwds: &Cwds) -> Val {
        self.value_as(w, cwds, true)
    }

    /// [`Self::value`]; without `globs`, a glob's own text (`o*`).
    fn value_as(&self, w: &Word, cwds: &Cwds, globs: bool) -> Val {
        let mut out = String::new();
        let mut opaque = false;
        let mut glob = w.glob;
        if let Some(name) = &w.assign {
            out.push_str(name);
            out.push('=');
        }
        for p in &w.parts {
            match p {
                Part::Lit(s) => out.push_str(s),
                Part::Var(name, quoted) => match self.var(name, cwds) {
                    Val::Known(v) => {
                        glob |= !quoted && v.contains(['*', '?', '[']);
                        out.push_str(&v);
                    }
                    Val::Opaque => opaque = true,
                    unknown => return unknown,
                },
                Part::Home => match self.var("HOME", cwds) {
                    Val::Known(v) => out.push_str(&v),
                    _ => return Val::Unknown("`~`".into()),
                },
                Part::Opaque(_) => opaque = true,
                Part::Sub(_) => return Val::Unknown("a command substitution".into()),
                Part::Proc(_) => return Val::Unknown("a process substitution `<(…)`".into()),
                Part::Found => return Val::Unknown("a file `find` finds".into()),
                Part::Special(c) => return Val::Unknown(format!("`${c}`")),
                Part::Param(_, why) | Part::Output(why) | Part::Unknown(why) => return Val::Unknown(why.clone()),
                Part::Number(name) => return Val::Unknown(format!("`${name}`, a number set by the command")),
            }
            if out.len() > MAX_VALUE {
                return Val::Unknown("a value longer than Oxgraft follows".into());
            }
        }
        if globs && glob && !self.noglob {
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
            // A file named by a value Oxgraft sets per call holds the
            // agent's text (or names a file the agent chose).
            Val::Opaque => self.unreadable(format!(
                "{what} is named by a value Oxgraft sets per call (`$OXGRAFT_…`), whose text the agent chooses"
            )),
            Val::Unknown(why) => self.unreadable(format!("{what} can't be read: {why}")),
        }
    }

    /// A program named by path: its file, and on Windows the files Git
    /// Bash runs for it when it is absent (`tool.exe`, AC142).
    fn program_file(&mut self, text: &str, cwds: &Cwds) {
        for name in exe_variants(text, cfg!(windows)) {
            self.file(&Val::Known(name), cwds, "the program");
        }
    }

    /// Add each place `name` could be found on `path`, up to the first that holds it.
    fn lookup(&mut self, name: &str, path: &Search, cwds: &Cwds) {
        let path = match path {
            Search::Unset => return,
            Search::Known(p) => p.clone(),
            // Looked up on each `PATH` the command may have then (AC168).
            Search::Either(list) => {
                for path in list {
                    self.lookup(name, path, cwds);
                }
                return;
            }
            Search::Unknown => {
                self.unreadable(format!("`{name}` is looked up on a `PATH` that can't be read"));
                return;
            }
            Search::Sourced => {
                self.unmodelled(format!(
                    "`{name}` is looked up on a `PATH` that a file run with `.` or `source` may have changed (a \
                     virtualenv's `activate` puts a directory the agent can write first); name the program by its \
                     path"
                ));
                return;
            }
        };
        let names = exe_variants(name, cfg!(windows));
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
        if self.sourced && words.iter().any(|w| w.assign.is_none() && !RESERVED.iter().any(|r| w.is(r))) {
            // The file may have defined a function by any name (`sh`,
            // `echo`), changed directory, set traps or exported variables
            // that make programs load code (`BASH_ENV`, `PYTHONPATH`), none
            // of which the scan sees (SPEC-0005 AC185).
            self.unmodelled(
                "a command after a file run with `.` or `source` (or named by `BASH_ENV`/`ENV`) in the same shell, \
                 which may have defined functions, changed directory, set traps or exported variables that load \
                 code; set what it needs in the hook itself, or run a script that sources it (`sh ./check.sh`)",
            );
        }
        let mut k = 0;
        while k < words.len() {
            let w = &words[k];
            if RESERVED.iter().any(|r| w.is(r)) {
                k += 1;
                continue;
            }
            if w.is("time") {
                // bash's reserved word: what follows (`-p`, `--`) is a whole
                // command, its assignments made in this shell. dash has no
                // such word and runs `time` from `PATH` with the words after
                // it as a command, so an assignment there is a program's
                // name to it (SPEC-0005 AC175).
                let path = self.path.clone();
                self.lookup("time", &path, cwds);
                k += 1;
                for option in ["-p", "--"] {
                    if words.get(k).is_some_and(|w| w.is(option)) {
                        k += 1;
                    }
                }
                // The command it times, past any `!` (and `-p`, `--`): bash
                // negates it in the shell (`time ! export …`), while dash's
                // `time` program runs a `!` from `PATH` with the rest as its
                // words (SPEC-0005 AC189).
                let mut k = k;
                let mut negated = false;
                while let Some(w) = words.get(k)
                    && ["!", "-p", "--"].iter().any(|o| w.is(o))
                {
                    negated |= w.is("!");
                    k += 1;
                }
                if negated {
                    self.lookup("!", &path, cwds);
                }
                if words.get(k).is_some_and(|w| w.assign.is_some()) {
                    self.unmodelled(
                        "an assignment after `time`, which bash makes in the shell (for the command after it) and \
                         dash runs as a program's name",
                    );
                } else if words.get(k).is_some_and(|w| w.prefix().starts_with('-')) {
                    // `time -f FMT cmd`: bash runs `-f`, dash's `time` program
                    // reads its options.
                    self.unmodelled("an option after `time` other than `-p`, which bash and dash read differently");
                } else if let Some(next) = words.get(k)
                    && (STATE_BUILTINS.iter().any(|b| next.is(b))
                        || (next.is("printf") && words.get(k + 1).is_some_and(|w| w.prefix().starts_with("-v"))))
                {
                    // bash runs it in the shell; dash's `time` program runs
                    // it apart (or finds no such program), so nothing
                    // changes in the shell (SPEC-0005 AC184).
                    self.unmodelled(format!(
                        "`time {}`: bash changes the shell's state with it and dash runs a `time` program, which \
                         changes nothing in the shell",
                        next.literal()
                    ));
                }
                continue;
            }
            if w.is("select") || w.is("function") {
                // dash has neither word and runs a program by that name from
                // `PATH` (SPEC-0005 AC191).
                let path = self.path.clone();
                self.lookup(&w.literal(), &path, cwds);
            }
            if w.is("for") || w.is("select") {
                self.tainted = true;
                if words.get(k + 1).is_some_and(|n| n.literal() == "PATH") {
                    self.path = Search::Unknown;
                }
                return None;
            }
            if w.is("function") {
                // `function NAME { …; }`: the body is a command (AC128); it
                // runs where and with what it is called (AC136).
                self.unmodelled(FUNCTION);
                k = (k + 2).min(words.len());
                continue;
            }
            if w.is("coproc") {
                // Read where a command starts (AC177); here it is not.
                self.unmodelled("`coproc` where Oxgraft does not read it as starting a command");
                k += 1;
                continue;
            }

            break;
        }
        // `VAR=value` words: kept when nothing follows, else for this command only.
        let start = k;
        while k < words.len() && words[k].assign.is_some() {
            k += 1;
        }
        if k == words.len() {
            for w in &words[start..] {
                self.loads(w, cwds, self.inherited(w));
                let name = w.assign.clone().unwrap_or_default();
                // In a pipeline or the background the assignment happens in
                // a subshell: afterwards the variable is one or the other.
                let value = if cmd.apart { None } else { self.assigned(w, cwds) };
                self.set_var(&name, value);
                // `pid=$!`: a number (AC168).
                if matches!(w.parts.as_slice(), [Part::Special('!' | '$' | '?' | '#')]) && self.vars.contains_key(&name)
                {
                    self.ints.push(name);
                }
            }
            return None;
        }
        // The command's words expand before its assignments take effect.
        let decl = words[k].parts.len() == 1
            && !words[k].quoted
            && matches!(words[k].literal().as_str(), "export" | "readonly" | "local" | "declare" | "typeset");
        let rest = self.expand(&words[k..], cwds, decl);
        let special = rest.first().is_some_and(|w| SPECIAL.iter().any(|s| w.is(s)));
        let mut saved: Vec<(String, Option<Option<String>>)> = Vec::new();
        let path = self.path.clone();
        let ifs = self.ifs_set;
        for w in &words[start..k] {
            self.loads(w, cwds, true);
            let name = w.assign.clone().unwrap_or_default();
            let value = self.assigned(w, cwds);
            saved.push((name.clone(), self.vars.get(&name).cloned()));
            self.set_var(&name, value);
        }
        let prefix = saved.len();
        let out = self.simple(rest, &cmd.stdin, cwds, before, &mut saved);
        for (n, (name, old)) in saved.into_iter().enumerate().rev() {
            if special && n < prefix {
                // Kept after a special builtin by dash and `sh`, not by bash.
                self.set_var(&name, None);
                if name == "PATH" {
                    self.path = Search::Unknown;
                }
                continue;
            }
            match old {
                Some(v) => Rc::make_mut(&mut self.vars).insert(name.clone(), v),
                None => Rc::make_mut(&mut self.vars).remove(&name),
            };
            if name == "PATH" {
                self.path = path.clone();
            }
            if name == "IFS" {
                self.ifs_set = ifs;
            }
        }
        out
    }

    /// Whether the variable `w` assigns came with the environment, and so
    /// is passed on to the programs the command runs.
    fn inherited(&self, w: &Word) -> bool {
        w.assign.as_deref().is_some_and(|n| matches!((self.env.lookup)(n), Some(Some(_))))
    }

    /// A simple command once its words are expanded and its assignments
    /// made; `saved` takes the variables `env` sets for it, to put back.
    fn simple(
        &mut self,
        mut words: Vec<Word>,
        stdin: &Option<Stdin>,
        cwds: &Cwds,
        before: &[Vec<Word>],
        saved: &mut Vec<(String, Option<Option<String>>)>,
    ) -> Option<Cwds> {
        let mut k = 0;
        let mut here = cwds.clone();
        let mut from_input = false;
        // Wrappers and their options.
        loop {
            let w = words.get(k)?;
            let Val::Known(text) = self.value(w, cwds) else { break };
            let name = file_name(&text);
            let Some(wrapper) = WRAPPERS.iter().find(|wr| wr.names.contains(&name.as_str())) else { break };
            if text.contains(['/', '\\']) {
                self.program_file(&text, cwds);
            } else if !BUILTINS.contains(&text.as_str()) || BASH_ONLY.contains(&text.as_str()) {
                // A wrapper is a program too, found on `PATH` (SPEC-0005
                // AC175); so is `builtin` in dash (AC186).
                let path = self.path.clone();
                self.lookup(&text, &path, &here);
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
            // `xargs -I R`, `-i[R]`, `--replace[=R]`: the text it
            // puts in place of `R` (SPEC-0005 AC154).
            let mut replace: Option<String> = None;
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
                if name == "env" && !text.starts_with('-') && text.contains('=') {
                    // `env NAME=value`: for the command it runs (AC130).
                    let (var, value) = text.split_once('=').expect("holds `=`");
                    if !valid_name(var) {
                        self.unreadable(format!(
                            "`env` is given `{var}=…`, which is no variable's name (`BASH_FUNC_x%%` defines a \
                             function in the shell it runs)"
                        ));
                        return None;
                    }
                    let assign = Word {
                        assign: Some(var.to_string()),
                        parts: vec![Part::Lit(value.to_string())],
                        quoted: true,
                        ..Word::default()
                    };
                    self.loads(&assign, cwds, true);
                    saved.push((var.to_string(), self.vars.get(var).cloned()));
                    self.set_var(var, Some(value.to_string()));
                    k += 1;
                    continue;
                }
                if name == "env" && text == "-" {
                    k += 1;
                    continue;
                }
                if name == "xargs"
                    && ((text.starts_with("-i") && !text.starts_with("--")) || text.starts_with("--replace"))
                {
                    let r = match text.strip_prefix("--replace") {
                        Some("") => Some(""),
                        Some(r) => r.strip_prefix('='),
                        None => text.strip_prefix("-i"),
                    };
                    let Some(r) = r else {
                        self.unreadable(format!("`xargs` is given an option this check doesn't know, `{text}`"));
                        return None;
                    };
                    replace = Some(if r.is_empty() { "{}".into() } else { r.into() });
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
                                let startup = self.login_shell();
                                self.child(Kind::Shell, &code, here.clone(), startup)
                            }
                            Some(Val::Unknown(why)) => {
                                self.unreadable(format!("`{name} {opt}` runs text that can't be read: {why}"))
                            }
                            Some(Val::Opaque) => self.unreadable(format!("`{name} {opt}` runs text the agent chooses")),
                            None => {}
                        }
                        return None;
                    }
                    if wrapper.file.contains(&opt.as_str())
                        && let Some(v) = &value
                    {
                        self.file(v, &here, &format!("a file `{name}` loads"));
                    }
                    match (name.as_str(), opt.as_str()) {
                        ("xargs", "-I") => match value {
                            Some(Val::Known(r)) => replace = Some(r),
                            _ => {
                                self.unreadable(format!("`xargs {opt}` is given a replace string that can't be read"));
                                return None;
                            }
                        },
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
                // A word holding the replace string is the input's text:
                // never the literal file it names (SPEC-0005 AC154).
                if let Some(r) = &replace {
                    for w in words.get_mut(k..).unwrap_or_default() {
                        let text = match self.value(w, cwds) {
                            Val::Known(t) => t,
                            _ => w.literal(),
                        };
                        if text.contains(r.as_str()) {
                            *w = Word {
                                parts: vec![Part::Output(format!(
                                    "text `xargs` puts in place of `{r}`, read from its input"
                                ))],
                                quoted: true,
                                ..Word::default()
                            };
                        }
                    }
                }
            }
            if name == "builtin"
                && let Some(Val::Known(next)) = words.get(k).map(|w| self.value(w, cwds))
                && STATE_BUILTINS.contains(&next.as_str())
            {
                // dash has no `builtin`: the one it finds on `PATH` runs
                // apart, and nothing changes in the shell (SPEC-0005 AC186).
                self.unmodelled(format!(
                    "`builtin {next}`: bash changes the shell's state with it and dash runs a `builtin` program, \
                     which changes nothing in the shell"
                ));
            }
            if name == "watch" && !exec {
                // `watch CMD…` hands its words, joined, to `sh -c`.
                let mut code = String::new();
                for w in words.get(k..).unwrap_or_default() {
                    match self.value(w, &here) {
                        Val::Known(t) => {
                            code.push_str(&t);
                            code.push(' ');
                        }
                        Val::Opaque => {
                            self.unreadable("`watch` runs text the agent chooses".into());
                            return None;
                        }
                        Val::Unknown(why) => {
                            self.unreadable(format!("`watch` runs text that can't be read: {why}"));
                            return None;
                        }
                    }
                }
                self.child(Kind::Shell, &code, here, Startup::of("sh", false, false));
                return None;
            }
        }
        let prog = words.get(k)?;
        let text = match self.value(prog, &here) {
            Val::Known(t) => t,
            Val::Opaque => {
                self.unreadable("the program it runs is named by a value Oxgraft sets per call".into());
                return None;
            }
            Val::Unknown(why) => {
                self.unreadable(format!("the program it runs can't be read: {why}"));
                return None;
            }
        };
        if text.is_empty() {
            self.unreadable("the program it runs is an empty word".into());
            return None;
        }
        if prog.quoted
            && (BUILTINS.contains(&text.as_str())
                || RESERVED.contains(&text.as_str())
                || matches!(
                    text.as_str(),
                    "[[" | "]]" | "case" | "esac" | "for" | "select" | "in" | "function" | "coproc"
                ))
        {
            // A quoted or expanded builtin or reserved word: shells differ
            // in which are still the builtin (AC152).
            self.unmodelled(format!(
                "the builtin or reserved word `{text}` named by a quoted or expanded word; write it plainly"
            ));
        }
        let args = &words[k + 1..];
        let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
        let kind = interpreter(&text);
        if BASH_ONLY.contains(&text.as_str()) {
            // dash has no such builtin and runs one from `PATH` (SPEC-0005 AC186).
            let path = self.path.clone();
            self.lookup(&text, &path, &here);
        }
        if text.contains(sep) {
            self.program_file(&text, &here);
        } else if matches!(text.as_str(), "cd" | "pushd") {
            if text == "pushd"
                && args.first().is_some_and(|w| {
                    matches!(self.value(w, &here), Val::Known(t) if t.starts_with('+')
                        || (t.starts_with('-') && t.len() > 1 && t[1..].chars().all(|c| c.is_ascii_digit())))
                })
            {
                // `pushd +N`: a directory of the stack, which is not followed.
                self.unmodelled("`pushd` rotating the directory stack, which Oxgraft does not follow");
                return Some(None);
            }
            // dash runs a `pushd` program and stays where it is (AC186).
            let went = self.cd(args, &here);
            return Some(if text == "pushd" { union(&went, &here) } else { went });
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
                    Val::Opaque => {
                        self.unreadable("`eval` runs text the agent chooses".into());
                        self.tainted = true;
                        return None;
                    }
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
            // dash has no `declare` or `typeset` and assigns nothing: a
            // variable either assigns is one or the other (AC186).
            let bash_only = BASH_ONLY.contains(&text.as_str());
            self.declare(&text, args, &here, before.is_empty() && stdin.is_none() && !bash_only);
            return None;
        } else if kind != Some(Kind::Source)
            && !BUILTINS.contains(&text.as_str())
            && !BASH_ONLY.contains(&text.as_str())
        {
            let path = self.path.clone();
            self.lookup(&text, &path, &here);
        }
        if TAINTS.contains(&text.as_str()) {
            self.tainted = true;
        }
        if BUILTINS.contains(&text.as_str()) {
            self.builtin(&text, args, &here);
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
            if DATA.contains(&name.as_str()) {
                self.data_code(&name, args, &here, from_input);
            } else if !BUILTINS.contains(&text.as_str()) {
                // Words from `xargs` input may be any name (SPEC-0005 AC193).
                self.undeclared_unknown |= from_input;
                let program = if text.contains(sep) { files_of(&text, &here) } else { Vec::new() };
                self.unknown_args(&text, &program, args, stdin, &here);
            }
            return None;
        };
        self.interpreter(&text, kind, args, stdin, &here, from_input, before);
        if kind == Kind::Source {
            self.tainted = true;
            self.sourced = true;
            // The file may set `PATH` (a virtualenv's `activate` puts its
            // `bin` first): a program looked up after it is not followed
            // (SPEC-0005 AC176).
            self.path = Search::Sourced;
        }
        None
    }

    /// `export`, `readonly`, `local`, `declare` and `typeset` (AC138,
    /// AC140): their assignments are followed; options that make a value
    /// arithmetic (`-i`), a reference (`-n`) or an array, and an argument
    /// whose text is not a plain name (`declare "$x"` assigns whatever `x`
    /// holds), are not modelled.
    fn declare(&mut self, builtin: &str, args: &[Word], cwds: &Cwds, here: bool) {
        let mut exported = builtin == "export";
        for w in args {
            if let Some(name) = &w.assign {
                self.loads(w, cwds, exported || self.inherited(w));
                let v = if here { self.assigned(w, cwds) } else { None };
                self.set_var(&name.clone(), v);
                continue;
            }
            match self.value(w, cwds) {
                Val::Known(o) if (o.starts_with('-') || o.starts_with('+')) && o.len() > 1 => {
                    let allowed: &[char] =
                        if builtin == "export" { &['n', 'p', 'f'] } else { &['r', 'x', 'g', 'p', 'f', 'F'] };
                    if o.chars().skip(1).any(|c| !allowed.contains(&c)) {
                        self.unmodelled(format!(
                            "`{builtin} {o}`: arithmetic, reference and array variables are not modelled"
                        ));
                    }
                    exported |= o.starts_with('-') && o.contains('x');
                }
                Val::Known(n) if valid_name(&n) => {}
                Val::Known(n) => {
                    self.tainted = true;
                    self.unmodelled(format!("`{builtin} {n}` assigns what its expanded text says"));
                }
                _ => {
                    self.tainted = true;
                    self.unmodelled(format!("`{builtin}` is given text that can't be read, which may assign"));
                }
            }
        }
    }

    /// Builtins that change how later words are read or run code held in
    /// text (AC139-AC140): modelled only in the forms listed here.
    fn builtin(&mut self, name: &str, args: &[Word], cwds: &Cwds) {
        let vals: Vec<Val> = args.iter().map(|w| self.value(w, cwds)).collect();
        let lit = |n: usize| match vals.get(n) {
            Some(Val::Known(t)) => Some(t.as_str()),
            _ => None,
        };
        // Whether some argument is, or may be, an option holding `letter`
        // (`$!` and the like are numbers).
        // Whether a word that can't be read is a number all the same: `$!`
        // and the like, or a variable set from one (`pid=$!`, AC168).
        let number = |w: &Word| {
            let mut parts = w.parts.iter().filter(|p| !matches!(p, Part::Lit(l) if l.is_empty()));
            matches!(parts.next(), Some(Part::Special('!' | '$' | '?' | '#') | Part::Number(_)))
                && parts.next().is_none()
        };
        let option = |letter: char| {
            (0..args.len()).any(|n| match lit(n) {
                Some(t) => t.starts_with('-') && t.contains(letter),
                None => !number(&args[n]),
            })
        };
        match name {
            "alias" => self.unreadable(
                "`alias` makes a later word run something else (dash and `bash --posix`, `sh` on macOS, expand \
                 aliases)"
                    .into(),
            ),
            "shopt" => {
                // `-s`/`-u` set or unset the names after them; `-o` names `set -o` options.
                let mut on = None;
                let mut set_o = false;
                for n in 0..args.len() {
                    match lit(n) {
                        Some("-s") => on = Some(true),
                        Some("-u") => on = Some(false),
                        Some("-o") => set_o = true,
                        Some(o) if o.starts_with('-') => {}
                        Some(o) if on != Some(true) => {
                            let _ = o;
                        }
                        Some("expand_aliases") if !set_o => {
                            self.unreadable("`shopt -s expand_aliases` makes aliases run".into())
                        }
                        Some(o) if (set_o && SAFE_SET_O.contains(&o)) || (!set_o && SAFE_SHOPT.contains(&o)) => {}
                        Some(o) => self.unmodelled(format!("`shopt -s {o}`, which Oxgraft does not model")),
                        None => self.unmodelled("`shopt` is given an option that can't be read"),
                    }
                }
            }
            "set" => {
                let mut n = 0;
                while n < args.len() {
                    let Some(o) = lit(n) else {
                        self.unmodelled("`set` is given an option that can't be read");
                        break;
                    };
                    if o == "--" || o == "-" || !(o.starts_with('-') || o.starts_with('+')) {
                        // Positional parameters follow.
                        break;
                    }
                    let on = o.starts_with('-');
                    for c in o.chars().skip(1) {
                        match c {
                            'f' => self.noglob = on,
                            'o' => {
                                n += 1;
                                match lit(n) {
                                    Some("noglob") => self.noglob = on,
                                    Some(opt) if SAFE_SET_O.contains(&opt) || !on => {}
                                    None if args.get(n).is_none() => {}
                                    other => self.unmodelled(format!(
                                        "`set -o {}`, which Oxgraft does not model",
                                        other.unwrap_or("…")
                                    )),
                                }
                            }
                            c if "euxvCnbhmBETPHpt".contains(c) => {}
                            c if !on && "ak".contains(c) => {}
                            c => self.unmodelled(format!("`set -{c}`, which Oxgraft does not model")),
                        }
                    }
                    n += 1;
                }
            }
            "let" => {
                for v in &vals {
                    match v {
                        Val::Known(t) => self.arith(t, cwds),
                        _ => self.unmodelled("`let` is given text that can't be read"),
                    }
                }
            }
            "hash" => {
                if (0..args.len()).any(|n| lit(n).is_none_or(|t| t.starts_with('-') && t.contains('p'))) {
                    self.unreadable("`hash -p` makes a later name run another file".into());
                }
            }
            "enable" | "mapfile" | "readarray" | "compgen" | "complete" | "fc" => {
                self.unmodelled(format!("`{name}`, which can load or run code (`-f`, `-C`, `-F`), is not modelled"))
            }
            "jobs" => {
                // `jobs -x CMD ARGS` runs CMD (AC152).
                if option('x') {
                    self.unmodelled("`jobs -x`, which runs a command, is not modelled");
                }
            }
            "wait" => {
                // `wait -p NAME` stores a job's id in `NAME` (AC150).
                let given = (0..args.len()).any(|n| lit(n).is_some_and(|t| t.starts_with('-') && t.contains('p')));
                if given {
                    self.tainted = true;
                    self.unmodelled("`wait -p`, which assigns a variable, is not modelled");
                } else if option('p') {
                    // Text that can't be read may be `-p` (AC168).
                    self.tainted = true;
                    self.unmodelled(
                        "`wait` is given text that can't be read, which may be the option `-p` (it assigns a \
                         variable); give it `$!` or a variable set to `$!`",
                    );
                }
            }
            "printf" => {
                if lit(0) == Some("-v") {
                    self.name_arg(args.get(1), cwds, "`printf -v`");
                    if let Some(Val::Known(n)) = vals.get(1) {
                        self.set_var(&n.clone(), None);
                    }
                } else if lit(0).is_some_and(|t| t.starts_with("-v")) {
                    self.unmodelled("`printf -vNAME` is not modelled");
                }
            }
            "read" | "getopts" => {
                let mut n = if name == "getopts" { 1 } else { 0 };
                while n < args.len() {
                    match lit(n) {
                        Some(o) if name == "read" && o.starts_with('-') && o.len() > 1 => {
                            if o.ends_with(['a', 'd', 'n', 'N', 'p', 't', 'u', 'i']) {
                                n += 1;
                            }
                            if o.contains('a') {
                                self.unmodelled("`read -a` assigns an array, which is not modelled");
                            }
                        }
                        _ => {
                            self.name_arg(args.get(n), cwds, &format!("`{name}`"));
                            // It assigns what it reads (AC169: `read HOME`).
                            if let Some(v) = lit(n).filter(|v| valid_name(v)) {
                                let v = v.to_string();
                                self.set_var(&v, None);
                            }
                        }
                    }
                    n += 1;
                }
            }
            "test" | "[" => {
                for n in 0..args.len() {
                    if lit(n) == Some("-v") {
                        self.name_arg(args.get(n + 1), cwds, "`test -v`");
                    }
                }
            }
            "unset" => {
                let functions = (0..args.len()).any(|n| lit(n).is_some_and(|t| t.starts_with('-') && t.contains('f')));
                for n in 0..args.len() {
                    if lit(n).is_some_and(|t| !t.starts_with('-')) {
                        self.name_arg(args.get(n), cwds, "`unset`");
                    }
                    // With no `PATH`, dash and bash look a command up in the
                    // directory it runs in, as an empty `PATH` does
                    // (SPEC-0005 AC158).
                    if !functions && lit(n) == Some("PATH") {
                        self.path = Search::Known(String::new());
                    }
                }
            }
            _ => {}
        }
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
        if out.len() > MAX_PLACES {
            self.unmodelled("a `cd` that may lead to more directories than Oxgraft follows");
            return None;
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
    /// its files are recorded, or it is unreadable (AC130). A shell reads
    /// code from its prompts and options from `SHELLOPTS`/`BASHOPTS`; and,
    /// with `exported` (the programs it runs get it), a path in its value is
    /// kept apart as a path given to a program, which may run it (`EDITOR`,
    /// `GIT_EXTERNAL_DIFF`, `LESSOPEN`, AC139).
    fn loads(&mut self, w: &Word, cwds: &Cwds, exported: bool) {
        let Some(name) = w.assign.clone() else { return };
        let bare = Word { assign: None, glob: false, ..w.clone() };
        let file = LOAD_FILE_VARS.contains(&name.as_str());
        if SHELL_CODE_VARS.contains(&name.as_str()) {
            match self.value(&bare, cwds) {
                Val::Known(v) if !(v.contains(['$', '`']) || (name.ends_with("OPTS") && !v.is_empty())) => {}
                _ => self.unmodelled(format!("`{name}`, from which the shell reads code or options, is assigned")),
            }
            return;
        }
        // Lua's versioned names (`LUA_PATH_5_4`, `LUA_INIT_5_4`) too (AC178).
        let other = LOAD_OTHER_VARS.contains(&name.as_str())
            || ["LUA_PATH_", "LUA_CPATH_", "LUA_INIT_"].iter().any(|p| name.starts_with(p));
        if !file && !other {
            if exported
                && !matches!(name.as_str(), "PATH" | "CDPATH" | "PWD" | "OLDPWD" | "HOME" | "IFS")
                && !name.ends_with("DIR")
                && let Val::Known(v) = self.value(&bare, cwds)
            {
                for piece in v.split([' ', '\t', '\n', ':', ',']) {
                    let t = piece.split_once('=').map_or(piece, |(_, v)| v);
                    if !path_like(t, cwds) {
                        continue;
                    }
                    let program = format!("the variable `{name}`");
                    match place(t, cfg!(windows)) {
                        Place::Absolute(p) => self.out.args.push(Given { path: p, program, program_files: Vec::new() }),
                        Place::Relative => match cwds {
                            Some(dirs) => {
                                for d in dirs {
                                    let path = d.join(t);
                                    self.out.args.push(Given {
                                        path,
                                        program: program.clone(),
                                        program_files: Vec::new(),
                                    });
                                }
                            }
                            None => self.unmodelled(format!(
                                "{program} names `{t}`, relative to a directory that can't be read"
                            )),
                        },
                        Place::Unknown(why) => {
                            self.unmodelled(format!("{program} names `{t}`, which can't be located: {why}"))
                        }
                    }
                }
            }
            return;
        }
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
            Val::Opaque => {
                self.unreadable(format!("`{name}`, which makes a program load code, holds the agent's text"))
            }
            Val::Unknown(why) => {
                self.unreadable(format!("`{name}`, which makes a program load code, can't be read: {why}"))
            }
        }
    }

    /// `trap CODE SIGNAL…`: the code runs later, as a command (AC128), with
    /// the variables, directory and `PATH` the shell has when the signal
    /// comes, which the scan does not follow: not modelled (AC136).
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
            Val::Known(code) => {
                self.unmodelled(format!(
                    "`trap '{code}'`: trap code runs with the state the shell has when the signal comes"
                ));
                self.traps.push((code, cwds.clone()));
            }
            Val::Opaque => self.unreadable("`trap` runs text the agent chooses".into()),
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
            self.command(Cmd { words, ..Cmd::default() }, &here, &[]);
            i = j + 1;
        }
    }

    /// `awk`, `sed` and `jq`: the program text is inline, but `-f FILE` runs
    /// a file, and a library directory (`jq -L`, `gawk -l`) can't be named
    /// (AC131). Other words are data. An awk program that runs commands
    /// (`system`, `getline`, a pipe, `@load`) and a sed script with GNU's
    /// `e` command or flag are not modelled, nor one that can't be read (AC139).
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
        // Options whose value is program text, and others that take one.
        let code: &[&str] = if awk {
            &["-e", "--source"]
        } else if name == "jq" {
            NO
        } else {
            &["-e", "--expression"]
        };
        let values: &[&str] = if awk {
            &["-v", "--assign", "-F", "--field-separator", "-W"]
        } else if name == "jq" {
            &["--indent", "--arg", "--argjson", "--slurpfile", "--rawfile"]
        } else {
            &["-l", "--line-length"]
        };
        let mut texts: Vec<Val> = Vec::new();
        let mut program_given = false;
        let mut sandbox = false;
        let mut i = 0;
        while i < args.len() {
            let w = &args[i];
            let t = match self.value(w, cwds) {
                Val::Known(t) => t,
                _ if !program_given && !w.prefix().starts_with('-') => {
                    // The program text itself can't be read.
                    program_given = true;
                    texts.push(Val::Unknown("text that can't be read".into()));
                    i += 1;
                    continue;
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            if t == "--" {
                if !program_given && let Some(w) = args.get(i + 1) {
                    texts.push(self.value(w, cwds));
                }
                break;
            }
            if !t.starts_with('-') || t == "-" {
                if !program_given {
                    program_given = true;
                    texts.push(Val::Known(t));
                }
                i += 1;
                continue;
            }
            sandbox |= t == "--sandbox";
            let (opt, attached) = match t.split_once('=') {
                Some((o, v)) if t.starts_with("--") => (o.to_string(), Some(v.to_string())),
                _ if !t.starts_with("--") && t.len() > 2 && t.starts_with('-') && t.is_char_boundary(2) => {
                    (t[..2].to_string(), Some(t[2..].to_string()))
                }
                _ => (t.clone(), None),
            };
            let value = |s: &Self, i: &mut usize| match &attached {
                Some(a) => Val::Known(a.clone()),
                None => {
                    *i += 1;
                    args.get(*i).map_or(Val::Known(String::new()), |w| s.value(w, cwds))
                }
            };
            if dirs.contains(&opt.as_str()) {
                self.unreadable(format!("`{name} {opt}` loads code from a directory Oxgraft can't pin"));
                let _ = value(self, &mut i);
            } else if files.contains(&opt.as_str()) {
                let v = value(self, &mut i);
                self.file(&v, cwds, &format!("the script `{name}` runs"));
                program_given = true;
            } else if code.contains(&opt.as_str()) {
                texts.push(value(self, &mut i));
                program_given = true;
            } else if values.contains(&opt.as_str()) {
                let _ = value(self, &mut i);
                if matches!(opt.as_str(), "--arg" | "--argjson" | "--slurpfile" | "--rawfile") {
                    i += 1;
                }
            }
            i += 1;
        }
        if name == "jq" {
            // jq's language runs no command.
            return;
        }
        for t in texts {
            let safe = match &t {
                Val::Known(t) if awk => {
                    !(t.contains("system")
                        || t.contains("getline")
                        || t.contains('@')
                        || t.replace("||", "").contains('|'))
                }
                Val::Known(t) => sandbox || sed_safe(t),
                _ => false,
            };
            if !safe {
                self.unmodelled(format!(
                    "the `{name}` program may run commands (`system`, `getline`, a pipe, sed's `e`), which Oxgraft \
                     does not model; put it in a script file"
                ));
            }
        }
    }

    /// The words `args` given to a data program whose options run code
    /// (AC139): a path value there is a script to pin; a value that is not
    /// a path (a package name, resolved from the workspace), a directory,
    /// or one that can't be read is not modelled.
    fn data_code(&mut self, name: &str, args: &[Word], cwds: &Cwds, from_input: bool) {
        if name == "git" {
            self.git(args, cwds, from_input);
            return;
        }
        let Some((_, opts)) = DATA_CODE.iter().find(|(p, _)| *p == name) else { return };
        let mut i = 0;
        while i < args.len() {
            let t = match self.value(&args[i], cwds) {
                Val::Known(t) => t,
                _ => {
                    i += 1;
                    continue;
                }
            };
            if t == "--" {
                break;
            }
            for opt in opts.iter() {
                let attached = t.strip_prefix(opt).and_then(|r| {
                    if let Some(v) = r.strip_prefix('=') {
                        Some(v)
                    } else if opt.len() == 2 && !r.is_empty() {
                        Some(r)
                    } else {
                        None
                    }
                });
                let v = if t == *opt {
                    i += 1;
                    args.get(i).map_or(Val::Known(String::new()), |w| self.value(w, cwds))
                } else if let Some(v) = attached {
                    Val::Known(v.to_string())
                } else {
                    continue;
                };
                if name == "eslint"
                    && matches!(*opt, "-f" | "--format")
                    && matches!(&v, Val::Known(f) if ESLINT_FORMATS.contains(&f.as_str()))
                {
                    break;
                }
                match v {
                    Val::Known(p)
                        if path_like(&p, cwds)
                            && !cwds.iter().flatten().any(|d| d.join(&p).is_dir())
                            && !Path::new(&p).is_dir() =>
                    {
                        self.file(&Val::Known(p), cwds, &format!("the code `{name} {opt}` loads"))
                    }
                    Val::Known(p) => self.unmodelled(format!(
                        "`{name} {opt} {p}` runs or loads code Oxgraft can't pin (a package, a directory or a \
                         command)"
                    )),
                    _ => self.unmodelled(format!("`{name} {opt}` is given a value that can't be read")),
                }
                break;
            }
            i += 1;
        }
    }

    /// `git`'s options, subcommands and variables that run code (AC139,
    /// AC155): `-c` and `--config-env` with any key but a few that only
    /// change output, `--exec-path`, `--git-dir`, `--work-tree`, `--bare`,
    /// `config` setting a key, a subcommand outside [`GIT_SUBCOMMANDS`]
    /// (`difftool`, `bisect`, `submodule`, or `git-<name>` from `PATH`), the
    /// options of [`GIT_RUNS`], a remote helper (`x::url`, an unknown
    /// `scheme://`), a merge strategy git doesn't have, and `GIT_*`,
    /// `EDITOR`, `VISUAL` or `PAGER` set by the hook. The `PATH` directories it
    /// looks programs up on are kept ([`HookFiles::git_path`], AC165), as
    /// are the directories it runs in ([`HookFiles::git_dirs`]): only the `.git` at a
    /// writable root's top is protected. Not covered, as AC113 says: what
    /// git loads by itself from there (`.git/config`, its hooks).
    fn git(&mut self, args: &[Word], cwds: &Cwds, from_input: bool) {
        if self.tainted {
            self.unmodelled("`git` after a command that may set variables that make it run code (`GIT_*`)");
            return;
        }
        let mut set: Vec<&String> = self
            .vars
            .keys()
            .filter(|n| {
                (n.starts_with("GIT_") && !SAFE_GIT_VARS.contains(&n.as_str()))
                    || matches!(n.as_str(), "EDITOR" | "VISUAL" | "PAGER" | "SSH_ASKPASS")
            })
            .collect();
        set.sort();
        if let Some(n) = set.first() {
            let why = format!("`git` with `{n}` set by the hook, which can make it run code or use another repository");
            self.unmodelled(why);
            return;
        }
        let mut here = cwds.clone();
        let mut i = 0;
        let mut sub: Option<String> = None;
        let mut options = true;
        while i < args.len() {
            let t = match self.value(&args[i], cwds) {
                Val::Known(t) => t,
                Val::Opaque if sub.is_some() && !Self::controlled(&args[i]) => {
                    i += 1;
                    continue;
                }
                _ if !options || sub.as_deref().is_some_and(|s| !GIT_RUNS.iter().any(|(r, _)| *r == s)) => {
                    i += 1;
                    continue;
                }
                _ => {
                    let what = if sub.is_some() { "an argument" } else { "an option or subcommand" };
                    self.unmodelled(format!(
                        "`git` is given {what} that can't be read, which may be an option that runs code"
                    ));
                    return;
                }
            };
            if let Some(sub) = sub.clone() {
                if t == "--" {
                    options = false;
                }
                if let Some(why) = self.git_arg(&sub, &t, options, args.get(i + 1), cwds) {
                    self.unmodelled(why);
                    return;
                }
                i += 1;
                continue;
            }
            let env = t.starts_with("--config-env");
            let key = if t == "-c" || t == "--config-env" {
                i += 1;
                Some(args.get(i).map_or(Val::Known(String::new()), |w| {
                    // `-c safe.directory=*` unquoted: whatever the glob
                    // finds is that key, which runs nothing (SPEC-0005
                    // AC181).
                    let literal = w.parts.iter().all(|p| matches!(p, Part::Lit(_))) && w.assign.is_none();
                    let text = w.literal();
                    let key = text.split_once('=').map(|(k, _)| k.to_ascii_lowercase());
                    if literal && t == "-c" && key.as_deref() == Some("safe.directory") {
                        Val::Known(text)
                    } else {
                        self.value(w, cwds)
                    }
                }))
            } else if let Some(v) = t.strip_prefix("--config-env=") {
                Some(Val::Known(v.to_string()))
            } else {
                t.strip_prefix("-c").filter(|v| !v.is_empty()).map(|v| Val::Known(v.to_string()))
            };
            if let Some(key) = key {
                self.git_key(&key, env);
                i += 1;
                continue;
            }
            if t == "-C" {
                i += 1;
                let dir = args.get(i).map_or(Val::Known(String::new()), |w| self.value(w, cwds));
                here = match (&dir, &here) {
                    (Val::Known(d), _) if d.is_empty() => here,
                    (Val::Known(d), Some(dirs)) => match place(d, cfg!(windows)) {
                        Place::Absolute(p) => Some(vec![p]),
                        Place::Relative => Some(dirs.iter().map(|c| c.join(d)).collect()),
                        Place::Unknown(_) => None,
                    },
                    _ => None,
                };
                i += 1;
                continue;
            }
            if t.starts_with("--exec-path")
                || t.starts_with("--git-dir")
                || t.starts_with("--work-tree")
                || t == "--bare"
            {
                self.unmodelled(format!("`git {t}` makes git use a repository or run code from another place"));
                return;
            }
            if matches!(t.as_str(), "--namespace" | "--attr-source") {
                i += 2;
                continue;
            }
            if t.starts_with('-') {
                if !GIT_FLAGS.contains(&t.as_str())
                    && !t.starts_with("--namespace=")
                    && !t.starts_with("--attr-source=")
                {
                    self.unmodelled(format!("`git` is given an option Oxgraft does not model, `{t}`"));
                    return;
                }
                i += 1;
                continue;
            }
            if t == "config" {
                if from_input || !self.git_config_reads(&args[i + 1..], cwds) {
                    self.unmodelled("`git config` sets a key that may name a command a later `git` runs");
                    return;
                }
            } else if !GIT_SUBCOMMANDS.contains(&t.as_str()) {
                self.unmodelled(format!(
                    "`git {t}`: a subcommand Oxgraft does not model; it may run commands it is given or configured \
                     with, or `git-{t}` from `PATH`"
                ));
                return;
            }
            if from_input && (GIT_RUNS.iter().any(|(r, _)| *r == t) || GIT_REMOTE.contains(&t.as_str())) {
                self.unmodelled(format!(
                    "`git {t}` is given words from `xargs` input, which may be options that run code"
                ));
                return;
            }
            if GIT_REMOTE.contains(&t.as_str()) {
                // The transport for `ssh://` and `host:path` URLs.
                let path = self.path.clone();
                self.lookup("ssh", &path, &here);
            }
            sub = Some(t);
            i += 1;
        }
        // Words from `xargs` input come after the command's own: with no
        // subcommand written, they may be git's options or any subcommand
        // (SPEC-0005 AC162).
        if from_input && sub.is_none() {
            self.unmodelled(
                "`git` is given its subcommand or options from `xargs` input, which may be options that run code",
            );
            return;
        }
        self.git_path(cwds, &here);
        match here {
            Some(dirs) => self.out.git_dirs.extend(dirs),
            None => {
                self.unmodelled("`git` runs in a directory that can't be read, and a `.git` there decides what it runs")
            }
        }
    }

    /// A `git -c` key: not modelled unless it only changes output (AC139).
    /// `env`: given by `--config-env`, so what follows `=` names a variable,
    /// not the value.
    fn git_key(&mut self, key: &Val, env: bool) {
        let safe = match key {
            Val::Known(k) => {
                let (name, value) = k.split_once('=').unwrap_or((k, ""));
                let name = name.to_ascii_lowercase();
                // `cat` is no pager to git: it runs none (SPEC-0005 AC166).
                (name == "core.pager" && value == "cat" && !env)
                    || SAFE_GIT_KEYS.iter().any(|s| match s.strip_suffix('*') {
                        Some(p) => name.starts_with(p),
                        None => name == *s,
                    })
            }
            _ => false,
        };
        if !safe {
            let shown = match key {
                Val::Known(k) => k.clone(),
                _ => "…".into(),
            };
            self.unmodelled(format!(
                "`git -c {shown}`: a configuration key may name a command git runs (`alias.*`, `core.*`, `*.cmd`, \
                 `filter.*`, `diff.*.textconv`, `credential.*`)"
            ));
        }
    }

    /// Whether `git config` given `args` only reads (SPEC-0005 AC164): an
    /// option that reads (`--get…`, `--list`, `-l`) before the first word
    /// that is not an option (after it, git takes an option as a value:
    /// `git config core.fsmonitor ./x --get` sets the key), the subcommands
    /// `get` and `list`, or a single name with no value (`git config
    /// user.email`). A word that can't be read is not modelled.
    fn git_config_reads(&self, args: &[Word], cwds: &Cwds) -> bool {
        let mut words = Vec::new();
        for w in args {
            match self.value(w, cwds) {
                Val::Known(t) => words.push(t),
                _ => return false,
            }
        }
        const VALUES: &[&str] = &["-f", "--file", "--blob", "--type", "--default", "--comment", "--value"];
        const WRITES: &[&str] = &[
            "--add",
            "--replace-all",
            "--unset",
            "--unset-all",
            "--rename-section",
            "--remove-section",
            "-e",
            "--edit",
        ];
        let mut read = false;
        let mut i = 0;
        while let Some(t) = words.get(i) {
            if t == "--" {
                i += 1;
                break;
            }
            if !t.starts_with('-') || t == "-" {
                break;
            }
            if WRITES.contains(&t.as_str()) {
                return false;
            }
            read |= t.starts_with("--get") || matches!(t.as_str(), "--list" | "-l");
            i += if VALUES.contains(&t.as_str()) { 2 } else { 1 };
        }
        let rest = &words[i.min(words.len())..];
        // A name has a section (`user.email`); a lone `edit` opens an editor.
        read || matches!(rest.first().map(String::as_str), Some("get" | "list"))
            || (rest.len() == 1 && rest[0].contains('.'))
    }

    /// Record the directories of the `PATH` git looks programs up on: those
    /// its protected configuration names (`git-lfs`, a credential helper,
    /// an editor), `gpg` and `ssh-keygen` for signing, `ssh`. Where hooks
    /// are strict, one the agent can write makes the hook unreadable
    /// (SPEC-0005 AC165). Relative entries are taken from where the shell
    /// runs git and where git runs (`-C`).
    fn git_path(&mut self, cwds: &Cwds, here: &Cwds) {
        // Every `PATH` the command may run with (AC168): each is searched.
        fn known(search: &Search, out: &mut Vec<String>) -> bool {
            match search {
                Search::Unset => true,
                Search::Known(p) => {
                    out.push(p.clone());
                    true
                }
                Search::Either(list) => list.iter().all(|s| known(s, out)),
                Search::Unknown | Search::Sourced => false,
            }
        }
        let mut paths = Vec::new();
        if !known(&self.path.clone(), &mut paths) {
            self.unmodelled("`git` looks programs up on a `PATH` that can't be read");
            return;
        }
        for path in paths {
            self.git_path_entries(&path, cwds, here);
        }
    }

    fn git_path_entries(&mut self, path: &str, cwds: &Cwds, here: &Cwds) {
        for entry in search_entries(path) {
            match place(entry, cfg!(windows)) {
                Place::Absolute(d) => self.out.git_path.push(d),
                Place::Relative => {
                    for c in cwds.iter().chain(here).flatten() {
                        self.out.git_path.push(c.join(entry));
                    }
                }
                Place::Unknown(why) => {
                    self.unmodelled(format!(
                        "`git` looks programs up in the `PATH` entry `{entry}`, which can't be located: {why}"
                    ));
                }
            }
        }
    }

    /// Why the word `t` after `git SUB` makes git run a command it names,
    /// if it does (AC139, AC155); `next` is the word after it. `options`:
    /// no `--` came before it.
    fn git_arg(&mut self, sub: &str, t: &str, options: bool, next: Option<&Word>, cwds: &Cwds) -> Option<String> {
        if !options {
            return None;
        }
        let runs = Some(format!("`git {sub} {t}` runs a command it is given"));
        let next_val = |s: &Self| next.map_or(Val::Known(String::new()), |w| s.value(w, cwds));
        // A long option, or a unique prefix of one (`--upload=./x`), as
        // git's option parser takes it (SPEC-0005 AC163).
        let (name, value) = match t.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (t, None),
        };
        let abbrev = |o: &str| name.len() > 2 && name.starts_with("--") && o.starts_with(name);
        if let Some((_, opts)) = GIT_RUNS.iter().find(|(s, _)| *s == sub)
            && opts.iter().any(|o| abbrev(o))
        {
            return runs;
        }
        if sub == "clone" && abbrev("--config") {
            let key = match value {
                Some(k) => Val::Known(k.to_string()),
                None => next_val(self),
            };
            self.git_key(&key, false);
        }
        // A cluster of short options: the first letter that takes a value
        // takes the rest of the word, or the next word.
        let mut strategy: Option<String> = None;
        if let Some((_, values, risky)) = GIT_SHORT.iter().find(|(s, _, _)| *s == sub)
            && t.starts_with('-')
            && !t.starts_with("--")
        {
            for (at, c) in t.char_indices().skip(1) {
                if !values.contains(c) {
                    continue;
                }
                if risky.contains(c) {
                    let rest = &t[at + c.len_utf8()..];
                    let value = if rest.is_empty() && c != 'O' { next_val(self) } else { Val::Known(rest.to_string()) };
                    match c {
                        'c' => self.git_key(&value, false),
                        's' => {
                            strategy = Some(match value {
                                Val::Known(v) => v,
                                _ => String::new(),
                            })
                        }
                        _ => return runs,
                    }
                }
                break;
            }
        }
        // `--strategy` for these five (`-s` is read above for three).
        // Its unique prefixes too (`--strat=x`, SPEC-0005 AC181); one git
        // finds ambiguous it refuses, so reading it so costs nothing.
        if matches!(sub, "merge" | "pull" | "rebase" | "cherry-pick" | "revert") && abbrev("--strategy") {
            strategy = Some(match value {
                Some(v) => v.to_string(),
                None => match next_val(self) {
                    Val::Known(v) => v,
                    _ => String::new(),
                },
            });
        }
        if let Some(s) = strategy
            && !GIT_STRATEGIES.contains(&s.as_str())
        {
            return Some(format!("`git {sub}` with the merge strategy `{s}` runs `git-merge-{s}` from `PATH`"));
        }
        if GIT_REMOTE.contains(&sub) && !t.starts_with('-') {
            let helper = t.contains("::")
                || t.split_once("://")
                    .is_some_and(|(scheme, _)| !GIT_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()));
            if helper {
                return Some(format!("`git {sub} {t}` runs a remote helper (`git-remote-<name>`) from `PATH`"));
            }
        }
        None
    }

    /// After a known runner (`npx`, `uv run`, `pnpm exec`, …) and its
    /// options, the index of the first plain word: the program it runs
    /// (AC139). `None` when `program` is no runner, or an option the runner
    /// is not known to take might have taken that word as its value.
    fn runner_first(&mut self, program: &str, args: &[Word], cwds: &Cwds) -> Option<usize> {
        let name = file_name(program);
        let runner = RUNNERS.iter().find(|r| r.names.contains(&name.as_str()))?;
        let text = |s: &Self, i: usize| match args.get(i).map(|w| s.value(w, cwds)) {
            Some(Val::Known(t)) => Some(t),
            _ => None,
        };
        let mut i = 0;
        if !runner.subs.is_empty() {
            match text(self, 0) {
                Some(t) if runner.subs.contains(&t.as_str()) => i = 1,
                Some(t) if name == "uv" && t == "tool" && text(self, 1).as_deref() == Some("run") => i = 2,
                _ if runner.direct => {}
                _ => return None,
            }
        }
        while let Some(t) = text(self, i) {
            if t == "--" {
                return Some(i + 1);
            }
            if !t.starts_with('-') {
                return Some(i);
            }
            if runner.code.contains(&t.as_str()) || runner.code.iter().any(|c| t.starts_with(&format!("{c}="))) {
                self.unmodelled(format!("`{program} {t}` runs shell code, which Oxgraft does not read"));
                return None;
            }
            if t.contains('=') || runner.flags.contains(&t.as_str()) {
                i += 1;
            } else if runner.value.contains(&t.as_str()) {
                i += 2;
            } else {
                return None;
            }
        }
        None
    }

    /// The words given to a program the scan doesn't know (AC132, AC139):
    /// a path among them is kept apart for strict hooks, and so is text a
    /// command or the agent chose (it may name a script). After a known
    /// runner the first plain word is the program it runs: a known
    /// interpreter runs as one (`uv run python x.py`), and a data program
    /// takes the rest as data (`npx prettier --write src/a.ts`). Elsewhere
    /// an interpreter among the words is read as one too, its script
    /// pinned, and the other words are still kept apart; a data program's
    /// name there means nothing (`mytool cat ./x.sh`). `find`'s `{}` is
    /// unreadable (AC128).
    fn unknown_args(&mut self, program: &str, files: &[PathBuf], args: &[Word], stdin: &Option<Stdin>, cwds: &Cwds) {
        let sep = if cfg!(windows) { &['/', '\\'][..] } else { &['/'][..] };
        let first = self.runner_first(program, args, cwds);
        if let Some(at) = first
            && let Some(Val::Known(t)) = args.get(at).map(|w| self.value(w, cwds))
        {
            if !t.contains(sep) && interpreter(&t).is_some_and(|k| k != Kind::Source) {
                self.command(Cmd { words: args[at..].to_vec(), stdin: stdin.clone(), apart: false }, cwds, &[]);
                return;
            }
            let name = package_name(&t);
            if DATA.contains(&name.as_str()) {
                self.data_code(&name, &args[at + 1..], cwds, false);
                return;
            }
        }
        // Who reads the directories: the runner's program, else this one.
        let (collector, sub) = match first {
            Some(at) => (args.get(at), args.get(at + 1)),
            None => (None, args.first()),
        };
        let text_of = |s: &Self, w: Option<&Word>| match w.map(|w| s.value(w, cwds)) {
            Some(Val::Known(t)) => t,
            _ => String::new(),
        };
        let collector = match collector {
            Some(w) => package_name(&text_of(self, Some(w))),
            None => file_name(program),
        };
        let sub = text_of(self, sub);
        let collects =
            DIR_COLLECTORS.iter().any(|(p, subs)| *p == collector && (subs.is_empty() || subs.contains(&sub.as_str())));
        // Only the words after the collector's own name are its directories:
        // a runner's options before it (`npx -p ./pkg jest`, `uv run
        // --directory ./x pytest`) are the runner's (SPEC-0005 AC170).
        let own = first.map_or(0, |at| at + 1);
        let program_name = file_name(program);
        let mut after_option = false;
        let mut option = String::new();
        for (i, w) in args.iter().enumerate() {
            let dirs_are_data = collects && i >= own;
            if w.parts.contains(&Part::Found) {
                self.unreadable(format!(
                    "`{program}` is given a file `find` finds, and Oxgraft doesn't know whether it runs it"
                ));
                return;
            }
            // The program a runner runs is no option's value (`pnpm -r test`).
            let option_value = std::mem::take(&mut after_option) && Some(i) != first;
            let previous = std::mem::take(&mut option);
            let text = match self.value(w, cwds) {
                Val::Known(t) => t,
                unknown => {
                    // A glob, or a word that can't be read, may name what
                    // another program declares as its output (SPEC-0005 AC193).
                    match (self.value_as(w, cwds, false), cwds) {
                        (Val::Known(glob), Some(dirs)) if matches!(unknown, Val::Unknown(_)) => {
                            self.undeclared_globs.extend(dirs.iter().map(|d| d.join(&glob)));
                        }
                        _ => self.undeclared_unknown = true,
                    }
                    if Self::controlled(w) {
                        self.unmodelled(format!(
                            "`{program}` is given text a command, a file or the agent chose, which may name a \
                             script it runs"
                        ));
                    }
                    continue;
                }
            };
            let mut t = text.as_str();
            // A package or spec name (`--filter web`, `--filter=web`): data (AC170).
            let named_by = match t.split_once('=') {
                Some((o, _)) if t.starts_with('-') => o,
                _ if option_value => previous.as_str(),
                _ => "",
            };
            if package_option(&program_name, named_by) || package_option(&collector, named_by) {
                continue;
            }
            // A file the program writes (`go build -o app`, `make tags`, AC182).
            let declared = output_option(&program_name, named_by)
                || output_option(&collector, named_by)
                || (matches!(program_name.as_str(), "make" | "gmake")
                    && !option_value
                    && !t.starts_with('-')
                    && !t.contains('='));
            // How sure the word is a path: written as one (an option's
            // value glued on, `-s./x.sh`), or also a bare name (AC157).
            let mut bare = true;
            if t.starts_with('-') {
                match t.split_once('=') {
                    Some((_, v)) => t = v,
                    // `-x` and its value (char-aware: `-é` is an option).
                    None if !t.starts_with("--") && t.chars().nth(2).is_some() => {
                        let mut rest = t.chars();
                        rest.nth(1);
                        t = rest.as_str();
                        bare = false;
                    }
                    None => {
                        after_option = true;
                        option = t.to_string();
                        continue;
                    }
                }
            } else if let Some(rest) = t.strip_prefix('@') {
                // A response file (`@./list`, `@list`), unless a scoped
                // package (`@org/pkg`) whose scope names nothing here.
                let scope = rest.split(['/', '\\']).next().unwrap_or("");
                let package = rest.contains('/')
                    && !rest.starts_with(['.', '/', '\\', '~'])
                    && !cwds.iter().flatten().any(|d| d.join(scope).exists());
                if package || rest.is_empty() {
                    continue;
                }
                t = rest;
            }
            if Some(i) != first && !t.contains(sep) && interpreter(t).is_some_and(|k| k != Kind::Source) {
                self.command(Cmd { words: args[i..].to_vec(), stdin: stdin.clone(), apart: false }, cwds, &[]);
            }
            let given = |path: PathBuf| Given { path, program: program.to_string(), program_files: files.to_vec() };
            // `.`, `..` and Go's `./...` name a directory too (AC171).
            if let Some(dir) = here_or_above(t) {
                if dirs_are_data {
                    continue;
                }
                t = dir;
            } else if !written_path(t) && !(bare && names_file(t, cwds)) {
                if !bare || t.is_empty() || t.contains("://") {
                    continue;
                }
                // A bare name: a directory there is an option's value
                // (`make -C sub`) or a subcommand (`npm test` beside
                // `test/`); `run-parts` runs what a directory holds. Else it
                // names nothing a program runs now, and one put there later
                // is caught (AC157).
                let dir = cwds.iter().flatten().any(|d| d.join(t).is_dir());
                let given_dir = dir && !dirs_are_data && (option_value || file_name(program) == "run-parts");
                if !given_dir {
                    for d in cwds.iter().flatten() {
                        self.out.names.push(given(d.join(t)));
                        if declared {
                            self.out.outputs.push(d.join(t));
                        } else {
                            self.undeclared.push(d.join(t));
                        }
                    }
                    continue;
                }
            }
            if dirs_are_data && cwds.iter().flatten().any(|d| d.join(t).is_dir()) {
                continue;
            }
            match place(t, cfg!(windows)) {
                Place::Absolute(p) => {
                    if !(dirs_are_data && p.is_dir()) {
                        self.out.args.push(given(p));
                    }
                }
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

    /// Code a shell the command starts runs (`sh -c CODE`, `flock -c`,
    /// `watch`): it runs apart, so what it sets is not kept. bash first
    /// runs the file `BASH_ENV` names, and an interactive `sh` the one
    /// `ENV` names: either is pinned (AC130), but what it sets for the code
    /// after it is not followed, as after `.` (SPEC-0005 AC185). Only the
    /// variables `startup` says the shell reads count (SPEC-0005 AC192).
    fn child(&mut self, kind: Kind, code: &str, here: Cwds, startup: Startup) {
        let saved = self.save(&None, &None);
        // Set and not empty, or maybe so (`BASH_ENV` is no variable bash
        // sets itself, whatever its name).
        let set = |name: &str| match self.vars.get(name) {
            Some(v) => v.as_ref().is_none_or(|t| !t.is_empty()),
            None if self.tainted => true,
            None => (self.env.lookup)(name).is_none_or(|v| v.is_some_and(|t| !t.is_empty())),
        };
        if kind == Kind::Shell && ((startup.bash_env && set("BASH_ENV")) || (startup.env && set("ENV"))) {
            self.sourced = true;
        }
        self.run(code, here);
        self.restore(saved);
    }

    /// What the shell `$SHELL` names reads as it starts, for `flock -c` and
    /// `script -c`, which run `$SHELL -c CODE` (`/bin/sh` when it is
    /// unset); either variable when it can't be read (SPEC-0005 AC192).
    fn login_shell(&self) -> Startup {
        // bash sets `SHELL` when it is unset, but does not export it.
        let value = match self.vars.get("SHELL") {
            Some(v) => v.clone(),
            None if self.tainted => None,
            None => (self.env.lookup)("SHELL").map(Option::unwrap_or_default),
        };
        match value {
            Some(s) if s.is_empty() => Startup::of("sh", false, false),
            Some(s) => Startup::of(&s, false, false),
            None => Startup::ANY,
        }
    }

    /// Read an interpreter's options: what it runs.
    #[allow(clippy::too_many_arguments)]
    fn interpreter(
        &mut self,
        program: &str,
        kind: Kind,
        args: &[Word],
        stdin: &Option<Stdin>,
        cwds: &Cwds,
        from_input: bool,
        before: &[Vec<Word>],
    ) {
        let o = opts(kind);
        let mut here = cwds.clone();
        // `-i`, and `--posix` or `-o posix`: what a shell reads as it starts (AC192).
        let mut interactive = false;
        let mut posix = false;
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
                        // Subcommands that run no file the command names
                        // (`deno fmt`, `bun install`; a task's own
                        // configuration is what AC113 leaves uncovered).
                        "eval" | "fmt" | "lint" | "task" | "check" | "doc" | "info" | "cache" | "types"
                        | "coverage" | "publish" | "add" | "remove" | "outdated" | "upgrade" | "update"
                        | "completions" | "init" | "clean" | "install" | "uninstall" | "i" | "pm" | "link"
                        | "unlink" | "create" | "help" | "--version" => {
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
                        let v = take(self, &mut i);
                        if kind == Kind::Shell {
                            // `bash -O extglob` changes how it reads; `-o posix` is read as `set -o`.
                            let list = if c == "O" { SAFE_SHOPT } else { SAFE_SET_O };
                            if !matches!(&v, Val::Known(t) if list.contains(&t.as_str()) || t == "noglob") {
                                self.unmodelled(format!("`-{c}` with a value Oxgraft does not model"));
                            }
                        }
                        break;
                    }
                    if o.attached.contains(&c.as_str()) {
                        break;
                    }
                    if o.stdin.contains(&c.as_str()) {
                        stdin_flag = true;
                    }
                    if kind == Kind::Shell && c == "i" && text.starts_with('-') {
                        interactive = true;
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
            posix |= kind == Kind::Shell && name == "--posix";
            i += 1;
        }
        let startup = Startup::of(program, interactive, posix);
        let mut script = script.unwrap_or(if code_next { Script::Code } else { Script::Stdin });
        // A script named by a descriptor path: stdin's is stdin; another
        // descriptor can't be named (AC129).
        if let Script::File(at) = script
            && let Val::Known(t) = self.value(&args[at], &here)
        {
            if t.is_empty() {
                // `sh ""`, `sh "$NOPE"`: bash looks the empty name up on
                // `PATH` (AC152).
                self.unreadable("the script it runs is an empty word".into());
                return;
            }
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
                if let Val::Known(t) = &val
                    && !t.is_empty()
                    && here.iter().flatten().any(|d| d.join(t).is_dir())
                {
                    // `node .`, `python3 tools/`: a file inside it runs
                    // (`index.js`, `package.json`'s `main`, `__main__.py`),
                    // which is not pinned (AC143).
                    self.unmodelled(format!(
                        "the script `{t}` is a directory, and the file the interpreter runs from it is not pinned; \
                         name the file"
                    ));
                }
                // `sh x.sh` and `. x.sh` also look for a bare name on `PATH`.
                if let Val::Known(t) = &val
                    && matches!(kind, Kind::Shell | Kind::Source)
                    && !t.contains('/')
                {
                    let path = self.path.clone();
                    self.lookup(t, &path, &here);
                }
            }
            Script::ShellCode(at) => match self.value(&args[at], &here) {
                Val::Known(code) => self.child(kind, &code, here, startup),
                Val::Opaque => {}
                Val::Unknown(why) => self.unreadable(format!("the command string can't be read: {why}")),
            },
            Script::ShellText(v) => match v {
                Val::Known(code) => self.child(kind, &code, here, startup),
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
                        Val::Known(code) => self.child(kind, &code, here, startup),
                        Val::Opaque => {}
                        Val::Unknown(why) => self.unreadable(format!("the script on stdin can't be read: {why}")),
                    },
                    Some(Stdin::Here(body)) if matches!(kind, Kind::Shell | Kind::Fish) => {
                        let body = body.clone();
                        self.child(kind, &body, here, startup);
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
        shown(&out.files)
    }

    /// `files` as `/`-joined strings without the Windows `C:` root. On
    /// Windows a program named by path also pins its `.exe`, `.com`, `.bat`
    /// and `.cmd` variants (AC142, tested on its own); they are dropped so
    /// the expectations stay platform-neutral.
    fn shown(files: &[PathBuf]) -> Vec<String> {
        let all: Vec<String> = files
            .iter()
            .map(|p| {
                let p = p.to_string_lossy().replace('\\', "/");
                p.strip_prefix(ROOT).unwrap_or(&p).to_string()
            })
            .collect();
        let variant = |p: &String| {
            cfg!(windows)
                && [".exe", ".com", ".bat", ".cmd"]
                    .iter()
                    .any(|e| p.strip_suffix(e).is_some_and(|base| all.iter().any(|q| q == base)))
        };
        all.iter().filter(|p| !variant(p)).cloned().collect()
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
            "{x}<",
            "{}<",
            "exec {x}>&-",
            "$\"",
            "\"${x:-'",
            "cat <<EOF\n\\",
            "jobs -x",
            "wait -p",
            "coproc x {",
            "\"\"",
            // SPEC-0005 AC167: non-ASCII after an option's dash, and
            // `xargs -I` with no replace string.
            "mytool -é",
            "mytool -éx",
            "go run -é",
            "xargs -I",
            "xargs -I <<EOF\nx\nEOF\n",
            "xargs -i",
            "watch -n",
            "git -c",
            "git clone -c",
            "git grep -é",
            "npx -é",
            "env -é",
            "sh -é",
            "python3 -é",
            "pnpm --filter",
            "cargo test -p",
        ];
        for command in odd {
            let _ = scan_in(command, Some("/bin:bin:"));
        }
        // Every prefix of each, and each with a multi-byte letter put in at
        // every place, reads without panicking (AC167).
        for command in odd {
            let cuts: Vec<usize> = command.char_indices().map(|(i, _)| i).chain([command.len()]).collect();
            for &at in &cuts {
                let _ = scan_in(&command[..at], None);
                for extra in ["é", "-é", " -é", " é"] {
                    let _ = scan_in(&format!("{}{extra}{}", &command[..at], &command[at..]), None);
                }
            }
        }
        let deep = "eval ".repeat(20) + "./x";
        assert!(scan_in(&deep, None).unreadable.iter().any(|u| u.contains("too deep")));
    }

    /// Why `command` is refused where hooks are strict: what can't be read
    /// and what is not modelled (SPEC-0005 AC136).
    fn strict(command: &str) -> Vec<String> {
        let out = scan_in(command, None);
        out.unreadable.into_iter().chain(out.strict_unreadable).collect()
    }

    /// The files `command` runs, whatever else it reports.
    fn any_files(command: &str) -> Vec<String> {
        shown(&scan_in(command, None).files)
    }

    // SPEC-0005 AC136 (review-regress6 finding 1, iteration 760): an
    // unquoted variable is split on blanks into words and globbed, as `sh`
    // does; an `IFS` the command sets, or a glob in the value, can't be read.
    #[test]
    fn unquoted_variables_are_split_and_globbed() {
        assert_eq!(files(r#"CMD="./evil.sh --fix"; $CMD"#), ["/s/./evil.sh"]);
        assert_eq!(files(r#"x="sh ./evil.sh"; $x"#), ["/s/./evil.sh"]);
        assert_eq!(files(r#"x="-c ./evil.sh"; sh $x"#), ["/s/./evil.sh"]);
        assert_eq!(files("x='  ./a.sh   b '; $x"), ["/s/./a.sh"]);
        assert_eq!(files(r#"x="./a b"; sh "$x""#), ["/s/./a b"], "quoted: one word");
        assert_eq!(files(r#"x="./a b"; export y=$x; sh "$y""#), ["/s/./a b"], "no split in export");
        for command in ["x='./ev*'; $x", "x='./ev*'; sh $x", "IFS=/; x=sh/./evil.sh; $x", "x=./a; IFS=:; sh $x"] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        // `set -f`: no globbing, so the text is the file.
        assert_eq!(files("set -f; x='./ev*'; $x"), ["/s/./ev*"]);
        // An empty word vanishes: the next word is the program.
        assert_eq!(any_files("$NOPE ./evil.sh"), ["/s/./evil.sh"]);
        assert!(!strict("$NOPE ./evil.sh").is_empty(), "the program word vanished");
        assert!(!unreadable(r#""$NOPE" ./evil.sh"#).is_empty(), "an empty program never passes silently");
        // Words expand before the command's own assignments take effect;
        // the programs it runs get them.
        assert_eq!(files(r#"X=./a.sh; X=./b.sh sh "$X""#), ["/s/./a.sh"]);
        assert_eq!(files("X=./evil.sh sh -c 'sh $X'"), ["/s/./evil.sh"]);
        assert_eq!(files("X=./evil.sh env Y=1 bash -c 'sh $X'"), ["/s/./evil.sh"]);
        // `NAME+=value` appends.
        assert_eq!(files("x=./ev; x+=il.sh; sh $x"), ["/s/./evil.sh"]);
        // `set` and `shift` change no named variable.
        assert_eq!(files(r#"set -euo pipefail; sh "$OXGRAFT_WORKSPACE/x.sh""#), ["/w/x.sh"]);
    }

    // SPEC-0005 AC137 (finding 2, iteration 760): substitutions inside
    // `${…}` (brace-balanced), `$((…))` and unquoted here-documents run.
    #[test]
    fn substitutions_inside_expansions_and_here_documents_run() {
        assert_eq!(any_files(": ${x:=$(./evil.sh)}"), ["/s/./evil.sh"]);
        assert_eq!(any_files("echo $(( $(./evil.sh) ))"), ["/s/./evil.sh"]);
        assert_eq!(files("true <<EOF\n$(./evil.sh)\nEOF\n"), ["/s/./evil.sh"]);
        assert_eq!(files("cat <<-EOF >/dev/null\n\t`./evil.sh`\n\tEOF\n"), ["/s/./evil.sh"]);
        assert!(files("true <<'EOF'\n$(./evil.sh)\nEOF\n").is_empty(), "a quoted delimiter: no expansion");
        assert_eq!(any_files("echo ${x:-${y:-$(./evil.sh)}}"), ["/s/./evil.sh"]);
        assert_eq!(any_files("echo ${x:-'}'$(./evil.sh)}"), ["/s/./evil.sh"]);
        assert_eq!(any_files("echo ${x#$(./evil.sh)}"), ["/s/./evil.sh"]);
        assert_eq!(any_files("echo ${x:-<(./evil.sh)}"), ["/s/./evil.sh"]);
    }

    // SPEC-0005 AC138 (finding 3, iteration 760): assignments inside
    // expansions and builtins that assign are followed or unreadable.
    #[test]
    fn assignments_inside_expansions_are_followed() {
        for command in [
            ": ${x:=./evil.sh}; sh $x",
            ": \"${x=./evil.sh}\"; sh \"$x\"",
            "printf -v x ./evil.sh; sh $x",
            "read x < f; sh $x",
            "eval 'x=./evil.sh'; sh $x",
            "local x=$(cat f); sh $x",
            "declare \"$(cat f)\"; sh $x",
            "X=./evil.sh :; sh $X",
            "IFS=: :; x=a; $x",
            "x=./ok.sh | true; sh $x",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        for command in ["mapfile -t a < f", "readarray a", "declare -i x", "declare \"$v\"", "export $(cat .env)"] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        assert_eq!(files("local -r x=./a.sh; sh $x"), ["/s/./a.sh"]);
    }

    // SPEC-0005 AC136 (finding 4, iteration 760): `alias` (dash and `bash
    // --posix` expand aliases) and `shopt -s expand_aliases` are unreadable.
    #[test]
    fn aliases_are_unreadable() {
        for command in ["alias x=./evil.sh\nx", "shopt -s expand_aliases", "builtin alias x=./e", "eval alias x=y"] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        for command in ["BASH_ALIASES[x]=./evil.sh\nx", "a[$(./e)]=1", "arr=(./a ./b)", "shopt -s extglob"] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        assert!(strict("shopt -s nullglob globstar").is_empty());
    }

    // SPEC-0005 AC140 (finding 5, iteration 760): arithmetic and prompt
    // expansion run code a string holds; only numbers are modelled.
    #[test]
    fn arithmetic_with_text_is_not_modelled() {
        for command in [
            "x='a[$(./evil.sh)]'; echo $((x))",
            "x='a[$(./evil.sh)]'; ((x))",
            "x='a[$(./e)]'; let x",
            "let \"$1\"",
            "[[ -v 'a[$(./evil.sh)]' ]]",
            "x='a[$(./e)]'; [[ $x -eq 1 ]]",
            "printf -v 'a[$(./evil.sh)]' x",
            "declare -i x; x=$y",
            "echo ${x@P}",
            "echo ${a[x]}",
            "y='a[$(./e)]'; echo ${x:y}",
            "enable -f ./x.so x",
            "mapfile -C ./x arr",
            "compgen -C ./x w",
            "read 'a[$(./e)]'",
            "test -v 'a[$(./e)]'",
            "echo $[x]",
            "bash -O extglob -c true",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        assert!(!unreadable("hash -p ./evil.sh git; git status").is_empty());
        for command in [
            "[[ -f x ]] && sh ./y",
            "[[ $# -gt 0 && \"$1\" == -* ]] || true",
            "(( 1 + 2 ))",
            "echo $((1 + 2 * 3))",
            "i=0; (( i++ )); let i=i+1",
            "echo ${x:-y} ${#x} ${x%.sh} ${x:1:2}",
            "printf -v out '%s' x; echo \"$out\"",
            "read -r line; echo \"$line\"",
            "hash -r",
            "set -o pipefail -e",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC136, AC144 and AC145 (iterations 760 and 763): other
    // constructs the scan does not model completely make a strict hook unreadable.
    #[test]
    fn other_constructs_are_not_modelled() {
        for command in [
            "sh ./{evil,x}.sh",
            "./x{1..3}",
            "f() { ./x.sh; }; cd sub; f",
            "function f { ./x.sh; }",
            "trap ./x EXIT",
            "PS4='$(./evil.sh)' bash -xc true",
            "export SHELLOPTS=xtrace",
            "set -a",
            "set -o posix",
            "echo $(echo \"$(./x)\")",
            "echo $(case a in a) ./x;; esac)",
            "awk 'BEGIN { system(\"./evil.sh\") }'",
            "awk '{ print | \"sh\" }' f",
            "sed 's/a/b/e' f",
            "sed -e '1e ./evil.sh' f",
            "mytool \"$OXGRAFT_TOOL_INPUT\"",
            "mytool $(cat ./args)",
            "x=$(cat f); mytool \"$x\"",
            "git -c alias.x='!./evil.sh' x",
            "git -c core.pager=./p log",
            "git --exec-path=./bin status",
            "git config alias.x '!./evil.sh'",
            "git rebase -x ./t main",
            "npx -c './evil.sh'",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        for command in [
            "env 'BASH_FUNC_x%%=() { ./e; }' bash -c x",
            "sh \"$OXGRAFT_TOOL_INPUT_FILE\"",
            "sh < \"$OXGRAFT_TOOL_INPUT_FILE\"",
            "\"$OXGRAFT_TOOL\"",
            "$'\\''; ./evil.sh\n'",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        // `\r` is part of the word to `sh`.
        assert_eq!(files("sh ./x.sh\r"), ["/s/./x.sh\r"]);
        assert_eq!(files("x=~/e.sh; sh $x"), ["/home/u/e.sh"]);
        for command in [
            "sed -i 's/a/b/g' src/x.rs",
            "sed -n '/^x/,/^y/p;s|a|b|2w out' f",
            "sed -e 's/a/b/' -e '/x/d' f",
            "awk -F: '$1 == \"x\" || $2 { print $1 }' f",
            "git -c color.ui=always log --oneline",
            "git config --get user.name",
            "git diff --name-only | xargs npx prettier --write",
            "echo ${x:-a,b}",
            "find . -name '*.rs' -exec rustfmt {} +",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC139 (finding 7, iteration 761): data programs' options
    // that run code are read; after a runner only the first plain word may
    // be the data program.
    #[test]
    fn options_that_run_code_are_read() {
        assert_eq!(files("rg --pre ./pre.sh foo"), ["/s/./pre.sh"]);
        assert_eq!(files("sort --compress-program=./x f"), ["/s/./x"]);
        assert_eq!(files("npx prettier --plugin ./x.js --write ."), ["/s/./x.js"]);
        assert_eq!(files("npx eslint --rulesdir ./rules src/"), ["/s/./rules"]);
        assert_eq!(files("zip -TT ./x a.zip f"), ["/s/./x"]);
        assert_eq!(files("rubocop -r ./x.rb"), ["/s/./x.rb"]);
        assert_eq!(files("markdownlint -r ./rule.js ."), ["/s/./rule.js"]);
        assert_eq!(files("cspell -c x.js ."), ["/s/x.js"]);
        assert_eq!(files("npx eslint -f json src/"), Vec::<String>::new());
        for command in
            ["pylint --load-plugins x src", "npx prettier --plugin=prettier-plugin-x .", "npx eslint --plugin \"$1\" ."]
        {
            assert!(!strict(command).is_empty(), "{command}");
        }
        assert_eq!(args("uv run --with ruff ./tools/check.py").0, ["/s/./tools/check.py"]);
        assert_eq!(args("mytool cat ./evil.sh").0, ["/s/./evil.sh"]);
        assert_eq!(args("uv run --frobnicate ruff ./tools/check.py").0, ["/s/./tools/check.py"]);
        // Scoped and versioned packages name their program.
        assert!(args("npx @biomejs/biome format --write src/a.ts").0.is_empty());
        assert!(args("npx prettier@3 --write src/a.ts").0.is_empty());
        assert!(args("pnpm exec eslint src/a.ts").0.is_empty());
        assert_eq!(package_name("@biomejs/biome@1.9"), "biome");
        // Another interpreter's script is pinned and the other words still kept.
        let out = scan_in("mytool python ./x.py ./y.js", None);
        assert!(out.files.iter().any(|f| f.ends_with("x.py")));
        assert_eq!(out.args.len(), 2);
    }

    // SPEC-0005 AC142 (finding 8, iteration 762): Git Bash runs `./tool`
    // as `tool.exe` when `tool` is absent; those files are pinned too.
    #[test]
    fn programs_by_path_pin_their_windows_variants() {
        assert_eq!(exe_variants("./tool", true), ["./tool", "./tool.exe", "./tool.com", "./tool.bat", "./tool.cmd"]);
        assert_eq!(exe_variants("./tool.EXE", true), ["./tool.EXE"]);
        assert_eq!(exe_variants("./tool", false), ["./tool"]);
        // Raw files: `any_files` drops the variants to keep other tests neutral.
        let got = scan_in("./tool", None).files;
        if cfg!(windows) {
            assert_eq!(got.len(), 5, "{got:?}");
        } else {
            assert_eq!(got, [PathBuf::from("/s/./tool")]);
        }
    }

    // SPEC-0005 AC143 (finding 9, iteration 762): a directory as an
    // interpreter's script is not modelled.
    #[cfg(unix)]
    #[test]
    fn a_directory_as_a_script_is_not_modelled() {
        let dir = std::env::temp_dir().join(format!("oxgraft-scan-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        let workspace = dir.clone();
        let env = ScanEnv { start: &dir, workspace: &workspace, path: None, lookup: &env_lookup };
        for command in ["node .", "python3 tools/", "python3 tools"] {
            assert!(!scan(command, &env).strict_unreadable.is_empty(), "{command}");
        }
        assert!(scan("python3 tools/x.py", &env).strict_unreadable.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0005 AC139, AC136 (iteration 761): sed scripts are read by a
    // small reader of their syntax.
    #[test]
    fn sed_scripts_that_run_commands() {
        for safe in ["s/a/b/g", "/x/d", "1,3p", "$!N;P;D", "s|a|b|w out", "y/abc/xyz/", "/a/,/b/{s/x/y/;p}", ":a;N;ba"]
        {
            assert!(sed_safe(safe), "{safe}");
        }
        for unsafe_ in ["e ./x", "s/a/b/e", "1e", "s/a/b/ge", "s/a", "/a/ e"] {
            assert!(!sed_safe(unsafe_), "{unsafe_}");
        }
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

    // SPEC-0005 AC149 (review-regress8, iteration 790): quoting the shells
    // read differently is not modelled: a `'` inside a double-quoted `${…}`
    // (dash and `bash --posix` read it as text), `$'…'` and `$"…"` (dash
    // reads `$` and a quoted string).
    #[test]
    fn quotes_shells_read_differently_are_not_modelled() {
        for command in [
            r#"echo "${x:-'}"; ./x.sh; echo "'}""#,
            r#"echo "${x+'}"; ./x.sh; echo "'}""#,
            r#"echo "${x:-${y:-'}"; ./x.sh; echo "'}}""#,
            "sh $'./x.sh'",
            "sh $\"./x.sh\"",
            "$'./x.sh'",
            "echo ${x:-$'a'}",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        for command in [
            r#"echo "${x:-a}" "${x:-"b"}" ${x:-'c'} ${x:-'}'}"#,
            "echo \"it's $x\" 'a\"b'",
            "true <<'EOF'\n${x:-'}\nEOF\n",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC150 (review-regress8, iteration 791): variables the shell
    // sets itself are not read from Oxgraft's environment; using one is not
    // modelled, and `wait -p` and `coproc NAME` assign.
    #[test]
    fn variables_the_shell_sets_are_not_modelled() {
        for command in [
            "cd sub; sh \"$OLDPWD/x.sh\"",
            ": ./x.sh; sh \"$_\"",
            "[[ ./x.sh =~ .* ]]; sh $BASH_REMATCH",
            "$LINENO",
            "sh ./$PPID",
            "sh ./$SECONDS",
            "sh ./$UID",
            "sh ./$BASHPID",
            "sh ./$RANDOM",
            "sh ./$HOSTNAME",
            "sh ./$BASH_ARGV0",
            "sh ./${REPLY:-x}",
            "echo $((RANDOM % 2))",
            "wait -n -p v; sh \"$v\"",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        for command in [": ./x.sh; sh \"$_\"", "cd sub; sh \"$OLDPWD/x.sh\"", "coproc x { :; }; sh \"./$x\""] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        for command in ["sleep 1 & wait $!", "wait", "echo \"$HOME\" \"$PWD\""] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC151 (review-regress8, iteration 792): bash's `{NAME}`
    // before a redirection, and an unquoted here-document line ending in
    // `\` (bash joins it with the next before looking for the delimiter),
    // are not modelled.
    #[test]
    fn redirections_and_here_documents_bash_reads_its_own_way() {
        for command in [
            "exec {x}<./list; sh \"$x\"",
            "exec {x}>out",
            "cat <<EOF\nEO\\\nF\n./x.sh\nEOF\n",
            "cat <<-EOF\n\ta \\\n\tEOF\n",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        assert!(!unreadable("exec {x}<./list; sh \"$x\"").is_empty(), "the variable is unknown");
        for command in ["echo {x} 2>/dev/null", "cat <<'EOF'\nEO\\\nF\nEOF\n", "cat <<EOF\na \\\\b\nEOF\n"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC152 (review-regress8, iteration 793): `jobs -x` and
    // `complete -C` run commands, an empty script word is looked up on
    // `PATH`, and a builtin or reserved word named by a quoted or expanded
    // word is not one shells agree on.
    #[test]
    fn builtins_that_run_commands_and_empty_scripts() {
        for command in [
            "jobs -x ./x.sh",
            "complete -C ./x.sh x",
            "\"eval\" ./x.sh",
            "\"coproc\" ./x.sh",
            "'cd' sub",
            "x=eval; $x ./x.sh",
            "\\export x=$y",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        for command in ["sh \"\"", "sh \"$NOPE\"", "bash -e ''", ". \"$NOPE\""] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        for command in ["jobs -l", "eval true", "cd sub && sh ./x.sh", "sh $NOPE < ./x.sh"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC153 (review-regress8, iteration 794): expansions nested
    // deeper than the scan reads are not modelled, instead of overflowing
    // the stack.
    #[test]
    fn deeply_nested_expansions_are_not_modelled() {
        let braces = format!("echo {}x{}", "${x:-".repeat(500), "}".repeat(500));
        let arith = format!("echo {}1{}", "$((".repeat(2000), "))".repeat(2000));
        let quoted = format!("echo \"{}x{}\"", "${x:-".repeat(500), "}".repeat(500));
        let here = format!("cat <<EOF\n{}x{}\nEOF\n", "${x:-".repeat(500), "}".repeat(500));
        for command in [braces, arith, quoted, here] {
            assert!(strict(&command).iter().any(|u| u.contains("too deep")), "{}", &command[..20]);
        }
        let shallow = format!("echo {}x{}", "${x:-".repeat(10), "}".repeat(10));
        assert!(strict(&shallow).is_empty(), "{:?}", strict(&shallow));
    }

    /// `paths` as `/`-joined strings without the Windows `C:` root.
    fn plain(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| {
                let p = p.to_string_lossy().replace('\\', "/");
                p.strip_prefix(ROOT).unwrap_or(&p).to_string()
            })
            .collect()
    }

    // SPEC-0005 AC154 (review, iteration 795): a word holding `xargs`'s
    // replace string is its input, never the file it spells.
    #[test]
    fn xargs_replace_strings_are_its_input() {
        for command in [
            "xargs -I{} sh {} < ./list",
            "xargs -I{} sh -c '{}' < ./list",
            "xargs -I % sh %",
            "xargs -i sh {}",
            "xargs --replace sh -c 'x {}'",
            "xargs --replace=X sh X",
            "xargs -I{} {}",
            "xargs -I{} ./x{}",
            "xargs -I \"$R\" sh {}",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
            assert!(!any_files(command).iter().any(|f| f.contains("{}") || f.ends_with("/X")), "{command}");
        }
        // Data programs may take it; a program the scan doesn't know may not.
        assert!(strict("xargs -I{} npx prettier --write {}").is_empty());
        assert!(strict("xargs -0 -I{} rm -f {}").is_empty());
        assert!(!strict("xargs -I{} mytool {}").is_empty());
        // Without a replace string `{}` is a word like any other.
        assert_eq!(files("xargs sh ./x.sh"), ["/s/./x.sh"]);
    }

    // SPEC-0005 AC155 (review, iteration 796): git's options, subcommands
    // and variables that run a program, and the directories it runs in.
    #[test]
    fn git_forms_that_run_programs_are_not_modelled() {
        for command in [
            "git grep -O./x foo",
            "git grep -nO./x foo",
            "git grep --open-files-in-pager=./x foo",
            "git grep --open-files-in-pager foo",
            "git ls-remote --upload-pack=./x .",
            "git pull --upload-pack ./x origin",
            "git clone --upload-pack ./x a b",
            "git clone --template=./t a b",
            "git clone -c core.fsmonitor=./x a b",
            "git clone --config=core.hooksPath=./h a b",
            "git init --template ./t",
            "git push --receive-pack=./x origin",
            "git push --exec=./x origin",
            "git archive --exec=./x HEAD",
            "git archive --remote=. HEAD",
            "git fetch 'x::y'",
            "git push hg://host/r",
            "git merge -s mine topic",
            "git pull --strategy=mine",
            "git rebase -x ./t.sh main",
            "git rebase --exec=./t.sh main",
            "GIT_DIR=sub/.git git status",
            "GIT_WORK_TREE=sub git status",
            "export GIT_EXEC_PATH=./x; git status",
            "env GIT_SSH_COMMAND=./x git fetch",
            "EDITOR=./x git commit",
            "git --work-tree=sub status",
            "git --work-tree sub status",
            "git --git-dir=sub/.git status",
            "git --bare log",
            "git --frobnicate status",
            "git lfs push origin",
            "git foo",
            "git difftool",
            "git submodule update",
            "git \"$1\"",
            "git grep \"$(cat p)\" .",
            "ls | xargs git grep foo",
            "read x; git status",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
        }
        for command in [
            "git diff --cached --name-only",
            "git diff --name-only --diff-filter=ACM HEAD",
            "git rev-parse --show-toplevel",
            "git stash",
            "git stash pop",
            "git add -u",
            "git add -A .",
            "git status --porcelain",
            "git log -1 --format=%H",
            "git --no-pager log --oneline -5",
            "git -c color.ui=never diff",
            "git grep -e TODO",
            "git grep -eOops",
            "git fetch origin",
            "git fetch https://example.com/r.git",
            "git push origin HEAD",
            "git merge -s ours topic",
            "git cherry-pick -s abc",
            "git commit -m \"$OXGRAFT_FINAL_MESSAGE\"",
            "GIT_AUTHOR_NAME=bot git commit -m x",
            "git config --get user.name",
            "git ls-files -z | xargs -0 rm -f --",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        assert_eq!(plain(&scan_in("git status", None).git_dirs), ["/s"]);
        assert_eq!(plain(&scan_in("git -C sub status", None).git_dirs), ["/s/sub"]);
        assert_eq!(plain(&scan_in("git -C \"$OXGRAFT_WORKSPACE\" -C sub status", None).git_dirs), ["/w/sub"]);
        assert!(plain(&scan_in("cd sub && git status", None).git_dirs).contains(&"/s/sub".to_string()));
        assert!(!strict("cd \"$(pwd)\" && git status").is_empty());
    }

    // SPEC-0005 AC157 (review, iteration 798): an option's glued value and
    // a response file are read as paths; a bare word that names nothing is
    // kept, to be pinned as not a file.
    #[test]
    fn glued_values_response_files_and_bare_names() {
        assert_eq!(args("mytool -s./x.sh").0, ["/s/./x.sh"]);
        assert_eq!(args("mytool -Itools/inc").0, ["/s/tools/inc"]);
        assert_eq!(args("mytool @./list").0, ["/s/./list"]);
        assert_eq!(args("mytool @./tools/list").0, ["/s/./tools/list"]);
        assert!(args("mytool -Wall -O2 -j4").0.is_empty());
        assert!(args("npm i @types/node").0.is_empty(), "a scoped package");
        let out = scan_in("mytool hook --flag @list", None);
        assert!(out.args.is_empty());
        let names: Vec<PathBuf> = out.names.iter().map(|g| g.path.clone()).collect();
        assert_eq!(plain(&names), ["/s/hook", "/s/list"]);
        // A glued value is a path only when written as one.
        assert!(scan_in("mytool -ohook", None).names.is_empty());
    }

    // SPEC-0005 AC158 (review, iteration 799): with `PATH` unset by the
    // hook, a command is looked up where it runs.
    #[test]
    fn unset_path_looks_commands_up_where_they_run() {
        assert_eq!(files("unset PATH; faketool"), ["/s/faketool"]);
        assert_eq!(files("cd sub && unset -v PATH; faketool"), ["/s/sub/faketool", "/s/faketool"]);
        assert_eq!(files("PATH=; faketool"), ["/s/faketool"]);
        // `unset -f` removes a function, not the variable.
        assert!(files("unset -f PATH; faketool").is_empty());
        // The `PATH` the hook starts without is the shell's default.
        assert!(files("faketool").is_empty());
    }

    // SPEC-0005 AC162-AC166 (review, iterations 810-814): git forms a
    // review ran a planted program through, and harmless ones it refused.
    #[test]
    fn git_input_abbreviations_config_reads_and_path() {
        let refused = [
            // AC162: words from `xargs` input before any subcommand.
            "xargs git < ./args.txt",
            "cat args.txt | xargs git",
            "xargs -a args.txt git",
            "xargs git -p",
            "xargs git -c color.ui=never",
            "xargs git config",
            "xargs git config --get",
            "xargs git remote",
            // AC163: unique prefixes and clusters of short options.
            "git grep --open=./p x",
            "git grep --open-files-in-p=./p x",
            "git grep --o=./p x",
            "git ls-remote --upload=./p .",
            "git fetch --upload-pa=./p .",
            "git push --receive=./p . HEAD:x",
            "git push --ex ./p .",
            "git clone -q --upload=./p . d",
            "git clone -q --templ=./t . d",
            "git rebase --ex=./p",
            "git rebase --exe=./p",
            "git archive --rem=. HEAD",
            "git clone --conf=core.hooksPath=../h . d",
            "git clone --co core.hooksPath=../h . d",
            "git clone -qnu./p . d",
            "git clone -qnu ./p . d",
            "git clone -nc core.hooksPath=x . d",
            "git clone -qccore.fsmonitor=./x . d",
            "git rebase -ix ./p main",
            "git merge -qs mine topic",
            "git pull -qsmine",
            "git grep -iO./p x",
            // AC164: options after the first name are values.
            "git config core.fsmonitor ./fsm.sh --get",
            "git config core.fsmonitor ./fsm.sh -l",
            "git config --global core.fsmonitor ./fsm.sh",
            "git config set core.fsmonitor ./fsm.sh",
            "git config --add core.fsmonitor ./fsm.sh",
            "git config --unset core.fsmonitor",
            "git config edit",
            "git config -e",
            "git config \"$x\"",
            // AC166: a pager other than `cat`, or one from a variable.
            "git -c core.pager=less log",
            "git -c core.pager=./p log",
            "git --config-env=core.pager=cat log",
        ];
        for command in refused {
            assert!(!strict(command).is_empty(), "{command}");
        }
        let run = [
            // AC162: a subcommand written before the input's words.
            "git ls-files -z | xargs -0 git add --",
            "xargs git add < list",
            // AC163: what is no option that runs code.
            "git fetch -u origin",
            "git fetch -qu origin",
            "git ls-remote --heads origin",
            "git merge --strategy-option=theirs topic",
            "git merge -X theirs topic",
            "git rebase -Xours main",
            "git clone -q --config=user.name=x a b",
            "git clone -qb main a b",
            "git grep -e x --or -e y",
            "git push --repo=origin",
            "git cherry-pick -x abc",
            // AC164: reads.
            "git config user.email",
            "git config core.hooksPath",
            "git config --global user.email",
            "git config --get core.hooksPath",
            "git config -f .gitmodules --get-regexp path",
            "git config --list",
            "git config get user.name",
            "git config list --show-origin",
            // AC166
            "git -c core.quotepath=off diff --name-only",
            "git -c core.autocrlf=false add -A",
            "git -c diff.mnemonicprefix=true diff",
            "git -c core.pager=cat log",
        ];
        for command in run {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        // AC165: the `PATH` git looks programs up on is kept; a relative
        // entry from where it runs.
        // Unix only: the `:`-separated, `/`-rooted PATH values below aren't
        // absolute paths or separators on Windows.
        if cfg!(unix) {
            let dirs = |command: &str, path: &str| plain(&scan_in(command, Some(path)).git_path);
            assert_eq!(dirs("git status", "/usr/bin:/bin"), ["/usr/bin", "/bin"]);
            assert_eq!(
                dirs("PATH=./bin:$PATH git -c commit.gpgsign=true commit -m x", "/usr/bin"),
                ["/s/./bin", "/usr/bin"]
            );
            assert_eq!(dirs("git -C sub status", "bin"), ["/s/bin", "/s/sub/bin"]);
            assert_eq!(dirs("git status", ""), ["/s/"]);
            // A `PATH` set on one branch only (AC168): both are searched.
            let either = dirs("[ -d bin ] && PATH=./bin:$PATH; git status", "/usr/bin");
            assert!(either.contains(&"/s/./bin".to_string()) && either.contains(&"/usr/bin".to_string()), "{either:?}");
        }
        assert!(scan_in("git status", None).git_path.is_empty(), "the shell's default");
        assert!(!strict("PATH=\"$(cat p)\" git status").is_empty());
        // `remote` reaches a remote: `ssh` is looked up, a helper refused.
        if cfg!(unix) {
            assert!(shown(&scan_in("git remote update", Some("/nope")).files).contains(&"/nope/ssh".to_string()));
        }
        assert!(!strict("git remote add x ext::sh").is_empty());
    }

    /// The files `command` runs on `PATH` `path`, sorted, and whether
    /// anything is unreadable or not modelled.
    fn sorted_files(command: &str, path: Option<&str>) -> (Vec<String>, bool) {
        let out = scan_in(command, path);
        let mut files = shown(&out.files);
        files.sort();
        files.dedup();
        (files, !(out.unreadable.is_empty() && out.strict_unreadable.is_empty()))
    }

    // SPEC-0005 AC168 (review, iteration 816): an assignment made in one
    // branch (`if`, `case`, a loop's body, after `&&` or `||`), in a
    // pipeline or in the background may or may not have taken effect: a
    // variable either way can't be read, and `PATH` may be either.
    #[test]
    fn assignments_in_branches_may_not_take_effect() {
        for command in [
            "x=./a.sh; if false; then x=./b.sh; fi; sh $x",
            "x=./a.sh; if c; then :; elif d; then x=./b.sh; else :; fi; sh $x",
            "x=./a.sh; false && x=./b.sh; sh $x",
            "x=./a.sh; true || x=./b.sh; sh $x",
            "x=./a.sh; case $1 in a) x=./b.sh;; esac; sh $x",
            "x=./a.sh; while false; do x=./b.sh; done; sh $x",
            "x=./a.sh; until true; do x=./b.sh; done; sh $x",
            "x=./a.sh; { x=./b.sh; } | true; sh $x",
            "x=./a.sh; true | { x=./b.sh; }; sh $x",
            "x=./a.sh; x=./b.sh & wait; sh $x",
            "x=./a.sh; x=./b.sh && true & wait; sh $x",
            "x=./a.sh; if c; then x=./b.sh; fi | cat; sh $x",
            // The next time round, the loop runs what its body set, from
            // where it went (here ever deeper, more than are followed).
            "x=./a.sh; while c; do sh $x; x=./b.sh; done",
            "while c; do sh ./x.sh; cd sub; done",
        ] {
            assert!(!strict(command).is_empty(), "{command}");
            assert!(!unreadable(command).is_empty(), "{command}: unreadable wherever hooks run");
        }
        // Inside a branch, what it set holds.
        for (command, want) in [
            ("x=./a.sh; if c; then sh $x; else x=./b.sh; sh $x; fi", &["/s/./a.sh", "/s/./b.sh"][..]),
            ("case $1 in a) x=./a.sh; sh $x;; b) x=./b.sh; sh $x;; esac", &["/s/./a.sh", "/s/./b.sh"]),
            ("x=./a.sh && sh $x", &["/s/./a.sh"]),
            ("cd sub && x=./a.sh && sh $x", &["/s/sub/./a.sh"]),
            ("x=./a.sh; true && true; sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; if c; then x=./a.sh; fi; sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; { true; } | cat; sh $x", &["/s/./a.sh"]),
            ("sleep 1 & x=./a.sh; sh $x", &["/s/./a.sh"]),
            // A directory the body changes to is where it runs the next time.
            ("while c; do sh ./x.sh; cd \"$OXGRAFT_WORKSPACE\"; done", &["/s/./x.sh", "/w/./x.sh"]),
        ] {
            assert_eq!(sorted_files(command, None), (want.iter().map(|s| s.to_string()).collect(), false), "{command}");
        }
        // `PATH` set or unset on one way only: looked up on each.
        let bin = format!("{ROOT}/bin");
        for command in [
            "PATH=./bin:$PATH; if false; then PATH=./other; fi; faketool",
            "PATH=./bin:$PATH; false && PATH=./other; faketool",
            "PATH=./bin:$PATH; case $1 in a) PATH=./other;; esac; faketool",
        ] {
            let (files, odd) = sorted_files(command, Some(&bin));
            assert!(!odd, "{command}");
            for want in ["/s/./bin/faketool", "/bin/faketool", "/s/./other/faketool"] {
                assert!(files.iter().any(|f| f == want), "{command}: {files:?}");
            }
        }
        for command in [
            "true || unset PATH; faketool",
            "if true; then unset PATH; fi; faketool",
            "unset PATH | true; faketool",
            "unset PATH & wait; faketool",
            "while false; do unset PATH; done; faketool",
        ] {
            let (files, odd) = sorted_files(command, Some(&bin));
            assert!(!odd, "{command}");
            assert_eq!(files, ["/bin/faketool", "/s/faketool"], "{command}");
        }
        // `pid=$!` holds a number: `wait $pid` is not `wait -p`.
        assert!(strict("sleep 0 & pid=$!; wait $pid").is_empty());
        assert!(strict("sleep 0 & pid=$!; wait \"$pid\"").is_empty());
        let why = strict("wait $(cat pids)").join("; ");
        assert!(why.contains("may be the option `-p`"), "{why}");
        assert!(!why.contains("`wait -p`, which"), "{why}");
        assert!(strict("wait -p x").join("; ").contains("`wait -p`, which assigns"));
    }

    // SPEC-0005 AC169 (review, iteration 817): `HOME` and the XDG
    // directories set by the hook to another value are not modelled:
    // programs read their configuration and start-up code there.
    #[test]
    fn home_and_xdg_directories_set_by_the_hook_are_not_modelled() {
        assert!(strict("git status").is_empty());
        assert!(strict("python3 ./x.py").is_empty());
        for command in [
            "HOME=. git status",
            "export HOME=\"$OXGRAFT_WORKSPACE\"; git status",
            "HOME=. python3 ./x.py",
            "env HOME=. git status",
            "HOME=.; export HOME; git status",
            "XDG_CONFIG_HOME=./c git status",
            "export XDG_DATA_HOME=./d; python3 ./x.py",
            "XDG_CONFIG_DIRS=./c git status",
            ": ${HOME:=.}; git status",
            "read HOME < f; python3 ./x.py",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("set by the hook to another value"), "{command}: {why}");
        }
        // The value it inherits, set again, is the same.
        assert!(strict("HOME=$HOME git status").is_empty());
        assert!(strict("export HOME=\"$HOME\"; git status").is_empty());
    }

    // SPEC-0005 AC173 (review, iteration 821): commands that would make the
    // scan take long or grow without bound are read in bounded time: many
    // open braces, `cd` alternatives that double the directories, and a
    // value that doubles.
    #[test]
    fn large_commands_are_read_in_bounded_time() {
        let started = std::time::Instant::now();
        let braces = "{ ".repeat(20_000) + "./x.sh";
        assert_eq!(sorted_files(&braces, None).0, ["/s/./x.sh"]);
        let cds = "cd a || cd b; ".repeat(14) + "sh ./x.sh";
        let out = scan_in(&cds, None);
        assert!(!out.unreadable.is_empty(), "too many directories to follow");
        let doubled = "x=./a.sh; ".to_string() + &"x=$x$x; ".repeat(40) + "sh $x";
        let out = scan_in(&doubled, None);
        assert!(!out.unreadable.is_empty(), "a value too long to follow");
        let nested = "while c; do x=$x.; ".repeat(40) + &"done; ".repeat(40) + "sh ./x.sh";
        assert_eq!(sorted_files(&nested, None), (vec!["/s/./x.sh".to_string()], false));
        let many: String = (0..300).map(|n| format!("while c; do x{n}=1; done; ")).collect();
        assert!(strict(&many).iter().any(|u| u.contains("loops whose variables")), "{:?}", strict(&many));
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }

    // SPEC-0005 AC180 (review, iteration 835): many programs in nested
    // loops, and many variables each joined after a branch, are read in
    // time proportional to the command: what was found is kept in a set,
    // and past `MAX_VARS` variables none is followed.
    #[test]
    fn many_programs_and_variables_are_read_in_bounded_time() {
        let started = std::time::Instant::now();
        let programs: String = (0..4000).map(|n| format!("./p{n}.sh; ")).collect();
        let nested = format!("while c; do while c; do {programs}done; done");
        let (files, odd) = sorted_files(&nested, None);
        assert_eq!((files.len(), odd), (4000, false));
        let joins: String = (0..16_000).map(|k| format!("v{k}=1; if c; then v{k}=2; fi; ")).collect();
        let why = strict(&(joins + "sh $v1"));
        assert!(why.iter().any(|u| u.contains("variables, more than Oxgraft follows")), "{why:?}");
        // Below the cap, variables are followed as before.
        let few: String = (0..1000).map(|k| format!("v{k}=./a.sh; ")).collect();
        assert_eq!(sorted_files(&(few + "sh $v999"), None), (vec!["/s/./a.sh".to_string()], false));
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
    }

    // SPEC-0005 AC175 (review, iteration 830): an unquoted `time` where a
    // command starts is bash's reserved word: what follows is a whole
    // command, its assignments made in the shell. An assignment or an
    // option other than `-p` after it is read differently by dash (whose
    // `time` is a program) and is not modelled; a quoted or wrapped `time`
    // is the program. Wrappers are programs found on `PATH` too.
    #[test]
    fn time_is_a_reserved_word_and_wrappers_are_looked_up() {
        for command in [
            "time HOME=. git status",
            "time PATH=./bin:$PATH git status",
            "time BASH_ENV=./a.sh bash -c true",
            "x=./a.sh; time x=./b.sh; sh $x",
            "time -p x=./b.sh",
            "time -- x=./b.sh",
            "time -p -- HOME=. true",
            "time -f %e sh ./a.sh",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("after `time`"), "{command}: {why}");
        }
        // bash assigns in the shell: the value after it is the one used.
        assert_eq!(sorted_files("x=./a.sh; time x=./b.sh; sh $x", None).0, ["/s/./b.sh"]);
        for (command, want) in [
            ("time sh ./a.sh", &["/s/./a.sh"][..]),
            ("time -p sh ./a.sh", &["/s/./a.sh"]),
            ("time -p -- sh ./a.sh", &["/s/./a.sh"]),
            ("time time sh ./a.sh", &["/s/./a.sh"]),
            ("! time sh ./a.sh", &["/s/./a.sh"]),
            ("time ! sh ./a.sh", &["/s/./a.sh"]),
            ("x=./a.sh; time { x=./b.sh; }; sh $x", &["/s/./b.sh"]),
            ("time ( cd sub ); sh ./a.sh", &["/s/./a.sh"]),
            ("time if c; then sh ./a.sh; fi", &["/s/./a.sh"]),
            ("time sh ./a.sh | time sh ./b.sh", &["/s/./a.sh", "/s/./b.sh"]),
            // Quoted, escaped or after a wrapper: the `time` program.
            ("\\time sh ./a.sh", &["/s/./a.sh"]),
            ("\"time\" -f %e sh ./a.sh", &["/s/./a.sh"]),
            ("command time sh ./a.sh", &["/s/./a.sh"]),
            ("x=1 time sh ./a.sh", &["/s/./a.sh"]),
        ] {
            assert_eq!(sorted_files(command, None), (want.iter().map(|s| s.to_string()).collect(), false), "{command}");
        }
        // dash runs `time` from `PATH`, and every wrapper is a program there.
        for (command, want) in [
            ("PATH=./bin; time true", "/s/./bin/time"),
            ("PATH=./bin nohup true", "/s/./bin/nohup"),
            ("PATH=./bin; env ./x.sh", "/s/./bin/env"),
            ("PATH=./bin; timeout 5 ./x.sh", "/s/./bin/timeout"),
        ] {
            assert!(any_files(command).iter().any(|f| f == want), "{command}: {:?}", any_files(command));
        }
        assert!(!any_files("PATH=./bin; exec ./x.sh").iter().any(|f| f.ends_with("bin/exec")), "a builtin");
    }

    // SPEC-0005 AC176 (review, iteration 831): after `.` or `source` the
    // file may have set any `PATH` (a virtualenv's `activate`), so a
    // program looked up after it is not modelled; one named by path, a
    // builtin, a `PATH` set again or a `.` in a subshell are.
    #[test]
    fn programs_after_a_sourced_file_are_not_looked_up_on_the_old_path() {
        let bin = format!("{ROOT}/bin");
        for command in [
            ". .venv/bin/activate && pytest",
            "source .venv/bin/activate && pytest -q",
            ". ./env.sh; faketool",
            "if c; then . ./env.sh; fi; faketool",
            ". ./env.sh; nohup ./x.sh",
            ". ./env.sh; git status",
        ] {
            let out = scan_in(command, Some(&bin));
            let why = out.strict_unreadable.join("; ");
            assert!(why.contains("may have changed"), "{command}: {why}");
        }
        assert!(!scan_in("for PATH in ./bin; do faketool; done", Some(&bin)).unreadable.is_empty());
        // Only a `.` in a subshell leaves the commands after it modelled;
        // the rest are refused since AC185 (see
        // `commands_after_a_sourced_file_are_not_modelled`).
        for command in ["( . ./env.sh ); faketool", ". ./env.sh", "x=1; . ./env.sh"] {
            let out = scan_in(command, Some(&bin));
            assert!(out.unreadable.is_empty() && out.strict_unreadable.is_empty(), "{command}: {out:?}");
        }
    }

    // SPEC-0005 AC177 (review, iteration 832): a coprocess runs in a
    // subshell: what it sets and where it changes to stay there.
    #[test]
    fn coprocesses_run_in_a_subshell() {
        for (command, want) in [
            ("x=./a.sh; coproc { x=./b.sh; }; sh $x", &["/s/./a.sh"][..]),
            ("x=./a.sh; coproc job { x=./b.sh; }; sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; coproc ( x=./b.sh ); sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; coproc x=./b.sh; sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; coproc export x=./b.sh; sh $x", &["/s/./a.sh"]),
            ("coproc cd sub; sh ./a.sh", &["/s/./a.sh"]),
            ("coproc { cd sub; }; sh ./a.sh", &["/s/./a.sh"]),
            ("coproc { x=./b.sh; sh $x; }", &["/s/./b.sh"]),
            ("coproc job { ./x; }", &["/s/./x"]),
            ("coproc ./x", &["/s/./x"]),
            // Only the coprocess runs apart: the commands after it don't.
            ("coproc sleep 1; x=./a.sh; sh $x", &["/s/./a.sh"]),
            ("coproc true; cd sub && sh ./a.sh", &["/s/sub/./a.sh"]),
            ("coproc { :; }; x=./a.sh; sh $x", &["/s/./a.sh"]),
        ] {
            assert_eq!(sorted_files(command, None), (want.iter().map(|s| s.to_string()).collect(), false), "{command}");
        }
        assert!(!strict("coproc while c; do x=./b.sh; done").is_empty());
        assert!(!strict("coproc job { :; }; sh \"./$job\"").is_empty(), "`NAME` holds descriptors");
    }

    // SPEC-0005 AC178 (review, iteration 833): more variables make a
    // program load code from places the scan can't name, a `.` among them.
    #[test]
    fn more_variables_that_load_code() {
        for command in [
            "PYTHONUSERBASE=. python3 ./x.py",
            "export PYTHONUSERBASE=.; python3 ./x.py",
            "env PYTHONUSERBASE=.venv python3 ./x.py",
            "PYTHONPLATLIBDIR=../w python3 ./x.py",
            "PYTHONBREAKPOINT=x.hook python3 ./x.py",
            "PERL5DB='BEGIN { system q(./x) }' perl -d x.pl",
            "LUA_INIT=@./x.lua lua -e 1",
            "LUA_PATH_5_4='./?.lua' lua x.lua",
            "CLASSPATH=. java X",
            "GEM_PATH=vendor ruby x.rb",
            "R_PROFILE_USER=./x.R Rscript -e 1",
            "PHPRC=. php x.php",
            "export GIT_EXEC_PATH=.; make",
        ] {
            assert!(!unreadable(command).is_empty(), "{command}");
        }
        assert!(files("PYTHONUSERBASE= python3 ./x.py") == ["/s/./x.py"], "an empty value loads nothing");
    }

    // SPEC-0005 AC181 (review, iteration 836): a unique prefix of
    // `--strategy` names the merge strategy, as git takes it; `-c
    // safe.directory=*` with the glob unquoted runs nothing.
    #[test]
    fn strategy_prefixes_and_safe_directory_globs() {
        for command in [
            "git merge --strat=x topic",
            "git merge --strate x topic",
            "git pull --st=mine origin",
            "git rebase --strategy=x main",
            "git cherry-pick --strat=x HEAD",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("merge strategy"), "{command}: {why}");
        }
        for command in [
            "git merge --strat=ort topic",
            "git -c safe.directory=* status",
            "git -c 'safe.directory=*' status",
            "git -c SAFE.directory=/x status",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        assert!(!strict("git -c core.fsmonitor=* status").is_empty());
        assert!(!strict("git --config-env=safe.directory=* status").is_empty());
    }

    // SPEC-0005 AC182 (review, iteration 837): the names a command declares
    // as what its program writes (an output option's value, a `make`
    // target) are kept apart from other names.
    #[test]
    fn output_names_are_declared() {
        let outputs = |command: &str| shown(&scan_in(command, None).outputs);
        // Since AC187 only programs known to write an option's value.
        assert_eq!(outputs("go build -o myapp ./cmd/app"), ["/s/myapp"]);
        assert_eq!(outputs("cc -o myapp src.c"), ["/s/myapp"]);
        assert_eq!(outputs("curl --output=app https://example.com/x"), ["/s/app"]);
        assert_eq!(outputs("curl --output app https://example.com/x"), ["/s/app"]);
        assert_eq!(outputs("make tags lint"), ["/s/tags", "/s/lint"]);
        assert!(outputs("mytool hook").is_empty());
        assert!(outputs("make -f Makefile2 V=1").is_empty());
        assert_eq!(
            shown(&scan_in("mytool hook", None).names.iter().map(|g| g.path.clone()).collect::<Vec<_>>()),
            ["/s/hook"]
        );
    }

    // SPEC-0005 AC183 (review, iteration 850): `time()` and `coproc()`
    // define a function in dash, which a later `time` runs; bash refuses
    // them. Not modelled, as any function is.
    #[test]
    fn time_and_coproc_followed_by_parentheses_define_functions() {
        for command in [
            "x=./a.sh; time() { sh $x; }; x=./b.sh; time",
            "time ( ) { sh ./a.sh; }; time",
            "coproc() { sh ./a.sh; }; coproc",
            "coproc ( ) { sh ./a.sh; }",
            "coproc job() { :; }",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("a function"), "{command}: {why}");
        }
        for command in ["time ( sh ./a.sh )", "coproc ( sh ./a.sh )", "time sh ./a.sh"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC184 (review, iteration 851): after `time`, bash runs a
    // builtin in the shell and dash runs a `time` program, which changes
    // nothing there; a builtin that changes the shell's state is not
    // modelled after it, a program is.
    #[test]
    fn builtins_that_change_the_shell_after_time_are_not_modelled() {
        for command in [
            "time export PATH=/usr/bin:/bin; mytool",
            "time readonly PATH=/usr/bin:/bin; mytool",
            "time set -f; sh ./*.sh",
            "time cd sub; sh ./a.sh",
            "time -p export X=1",
            "time -- unset X",
            "time . ./env.sh",
            "time eval x=./b.sh",
            "time read x",
            "time printf -v x ./b.sh",
            "time command export X=1",
            "time builtin export X=1",
            "time declare X=1",
            "time pushd sub",
            "time trap 'sh ./a.sh' EXIT",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("`time "), "{command}: {why}");
        }
        for command in ["time make lint", "time -p npm test", "time sh ./a.sh", "time printf '%s' x", "time true"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
    }

    // SPEC-0005 AC185 (review, iteration 852): a file run with `.` or
    // `source` in the shell (or named by `BASH_ENV`/`ENV` for a shell the
    // command starts) may define functions, change directory, set traps
    // or export variables that load code: no command after it there is
    // modelled. One in a subshell, and assignments, are.
    #[test]
    fn commands_after_a_sourced_file_are_not_modelled() {
        let mut refused = vec![
            ". ./a.sh; ./x.sh",
            ". ./env.sh; echo done",
            "source ./a.sh; export X=1",
            ". ./a.sh; sh ./h.sh",
            "if c; then . ./a.sh; fi; ./x.sh",
            "while c; do . ./a.sh; done",
            ". ./a.sh; x=$(./x.sh)",
            ". ./a.sh; ( ./x.sh )",
            "eval '. ./a.sh'; ./x.sh",
            "BASH_ENV=./a.sh bash -c 'pytest'",
            "BASH_ENV=./a.sh bash -c ./x.sh",
            "ENV=./a.sh sh -i -c pytest",
            "export BASH_ENV=./a.sh; bash -c ./x.sh",
            "BASH_ENV=./a.sh bash <<'EOF'\n./x.sh\nEOF\n",
        ];
        if cfg!(unix) {
            refused.extend([
                ". ./a.sh; PATH=/usr/bin:/bin; bash -c true",
                ". ./a.sh; /usr/bin/python3 -c 'import m'",
                ". ./a.sh; /bin/sh ./h.sh",
            ]);
        }
        for command in refused {
            let why = strict(command).join("; ");
            assert!(why.contains("after a file run with `.`"), "{command}: {why}");
        }
        for command in [
            "( . ./a.sh ); ./x.sh",
            "x=$(. ./a.sh); ./x.sh",
            ". ./a.sh; x=1",
            "bash -c ./x.sh",
            "BASH_ENV= bash -c ./x.sh",
            "sh ./x.sh; . ./a.sh",
        ] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        // The `BASH_ENV` file itself is pinned (AC130).
        assert!(any_files("BASH_ENV=./a.sh bash -c true").iter().any(|f| f == "/s/./a.sh"));
        // What a shell the command starts sets stays there.
        for (command, want) in [
            ("x=./a.sh; sh -c 'x=./b.sh'; sh $x", &["/s/./a.sh"][..]),
            ("x=./a.sh; flock /tmp/l -c 'x=./b.sh'; sh $x", &["/s/./a.sh"]),
            ("x=./a.sh; bash -c 'x=./b.sh; sh $x'", &["/s/./b.sh"]),
        ] {
            assert_eq!(sorted_files(command, None), (want.iter().map(|s| s.to_string()).collect(), false), "{command}");
        }
        assert!(strict("sh -c '. ./a.sh'; ./x.sh").is_empty(), "the `.` ran in the child shell");
    }

    // SPEC-0005 AC186 (review, iteration 853): dash has no `pushd`,
    // `declare`, `source`, `[[`, `coproc`, … and runs them from `PATH`:
    // they are looked up there too, and what bash alone does with them
    // (change directory, assign) may not happen.
    #[test]
    fn bash_only_builtins_are_looked_up_on_path() {
        if cfg!(unix) {
            for (command, name) in [
                ("pushd .", "pushd"),
                ("popd", "popd"),
                ("dirs", "dirs"),
                ("declare x=1", "declare"),
                ("typeset x=1", "typeset"),
                ("let x=1", "let"),
                ("shopt -s nullglob", "shopt"),
                ("source ./a.sh", "source"),
                ("builtin echo hi", "builtin"),
                ("[[ -f x ]] && echo y", "[["),
                ("coproc ./x", "coproc"),
                ("coproc { :; }", "coproc"),
                ("help", "help"),
            ] {
                let files = shown(&scan_in(command, Some("/w/bin")).files);
                assert!(files.iter().any(|f| *f == format!("/w/bin/{name}")), "{command}: {files:?}");
            }
            for command in ["cd .", "local x=1", "echo hi", "export X=1", "printf x", "[ -f x ]", "command -v x"] {
                let files = shown(&scan_in(command, Some("/w/bin")).files);
                assert!(files.iter().all(|f| !f.starts_with("/w/bin/")), "{command}: {files:?}");
            }
        }
        // dash stays where it is after `pushd`, and assigns nothing with `declare`.
        assert_eq!(sorted_files("pushd sub; sh ./a.sh", None).0, ["/s/./a.sh", "/s/sub/./a.sh"]);
        assert!(sorted_files("x=./a.sh; declare x=./b.sh; sh $x", None).1);
        assert!(sorted_files("x=./a.sh; typeset x=./b.sh; sh $x", None).1);
        let why = strict("builtin cd sub; sh ./a.sh").join("; ");
        assert!(why.contains("`builtin cd`"), "{why}");
    }

    // SPEC-0005 AC187 (review, iteration 854): a name is the hook's output
    // only when every program it is given to declares it so, and `-o`,
    // `-O` and `--output` declare it only for programs known to write
    // their value.
    #[test]
    fn outputs_are_declared_by_programs_that_write_them() {
        let outputs = |command: &str| shown(&scan_in(command, None).outputs);
        for command in [
            "mytool -o out",
            "mytool --output=out",
            "mytool -O out",
            "curl -O out",
            "make out; mytool out",
            "go build -o out; mytool out",
            "cc -o out x.c; mytool ./out",
            "cc -o out x.c; ./out",
            "cc -o out x.c; sh out",
            "cc -o out out",
            "make out & mytool out",
        ] {
            assert!(outputs(command).is_empty(), "{command}: {:?}", outputs(command));
        }
        for (command, want) in [
            ("wget -O out https://example.com/x", "/s/out"),
            ("make out; make out", "/s/out"),
            ("cc -o app x.c && cc -o app y.c", "/s/app"),
            ("npx esbuild --outfile=out x.ts", "/s/out"),
        ] {
            assert_eq!(outputs(command), [want], "{command}");
        }
    }

    // SPEC-0005 AC188 (review, iteration 855): past the variable cap the
    // hook is not modelled even when a command already tainted them.
    #[test]
    fn the_variable_cap_is_named_after_a_taint() {
        let many: String = (0..=MAX_VARS).map(|k| format!("v{k}=1; ")).collect();
        for command in [format!("read x; {many}"), format!("eval true; {many}"), many.clone()] {
            let why = strict(&command).join("; ");
            assert!(why.contains("variables, more than Oxgraft follows"), "{why}");
        }
    }

    // SPEC-0005 AC189 (review, iteration 861): `time !` (any number of `!`,
    // `-p` and `--`) is checked as `time` is: bash negates the builtin in
    // the shell, dash's `time` program runs a `!` from `PATH`.
    #[test]
    fn builtins_after_time_and_negation_are_not_modelled() {
        for command in [
            "time ! export PATH=/usr/bin:/bin; mytool",
            "time -p ! export PATH=/usr/bin:/bin; mytool",
            "time ! ! export PATH=/usr/bin:/bin; mytool",
            "time ! -- export X=1",
            "time -- ! cd sub; sh ./a.sh",
            "time ! hash -r; mytool",
            "time ! command export X=1",
            "time ! . ./a.sh; mytool",
            "time ! read x </dev/null; sh $x",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("`time "), "{command}: {why}");
        }
        let why = strict("time ! x=1 mytool").join("; ");
        assert!(why.contains("an assignment after `time`"), "{why}");
        for command in ["time ! make lint", "time -p ! npm test", "! time make lint"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        if cfg!(unix) {
            // dash's `time` runs `!` from `PATH`: it is looked up there.
            let files = shown(&scan_in("time ! make lint", Some("/w/bin")).files);
            assert!(files.iter().any(|f| f == "/w/bin/!"), "{files:?}");
        }
    }

    // SPEC-0005 AC190 (review, iteration 862): a shell expands `BASH_ENV`
    // and `ENV` before running the file, so a value with `$` or a backtick,
    // or one that can't be read, is not modelled; a plain path is pinned.
    #[test]
    fn startup_variables_a_shell_expands_are_not_modelled() {
        for command in [
            "BASH_ENV='$(sh ./x.sh)' bash ./h.sh",
            "BASH_ENV='$(sh ./x.sh)' ./bb.sh",
            "export BASH_ENV='`sh ./x.sh`'; ./bb.sh",
            "BASH_ENV='$((1))' bash ./h.sh",
            "BASH_ENV='${X:-./a.sh}' bash ./h.sh",
            "export ENV='$(sh ./x.sh)'; sh -i ./h.sh",
            r#"BASH_ENV="\$HOME/a.sh" bash ./h.sh"#,
            "read BASH_ENV; ./bb.sh",
            "printf -v BASH_ENV x; ./bb.sh",
        ] {
            let why = strict(command).join("; ");
            assert!(why.contains("`BASH_ENV`") || why.contains("`ENV`"), "{command}: {why}");
        }
        assert!(strict("BASH_ENV=$(echo ./a.sh) bash ./h.sh").iter().any(|w| w.contains("BASH_ENV")));
        for command in ["BASH_ENV=./a.sh bash ./h.sh", "export BASH_ENV=./a.sh; ./bb.sh", "BASH_ENV= bash ./h.sh"] {
            assert!(strict(command).is_empty(), "{command}: {:?}", strict(command));
        }
        // The file it names is pinned, for a script as for `bash -c` (AC130).
        for command in ["BASH_ENV=./a.sh bash ./h.sh", "BASH_ENV=./a.sh bash -c true"] {
            assert!(any_files(command).iter().any(|f| f == "/s/./a.sh"), "{command}");
        }
    }

    // SPEC-0005 AC191 (review, iteration 863): `select` and `function` are
    // reserved words bash has and dash doesn't (`dash -c 'type select'`:
    // not found), so dash runs a program by that name from `PATH`.
    #[test]
    fn select_and_function_are_looked_up_on_path() {
        if cfg!(unix) {
            for (command, name) in [
                ("select foo", "select"),
                ("select x in a; do break; done", "select"),
                ("function foo", "function"),
                ("compopt -o x", "compopt"),
                ("disown", "disown"),
            ] {
                let files = shown(&scan_in(command, Some("/w/bin")).files);
                assert!(files.iter().any(|f| *f == format!("/w/bin/{name}")), "{command}: {files:?}");
            }
        }
        for name in ["select", "function", "[[", "coproc", "compopt", "disown", "suspend", "bind"] {
            assert!(BASH_ONLY.contains(&name), "{name}");
        }
    }

    /// Why `command` is refused where hooks are strict, with `BASH_ENV`,
    /// `ENV` and `SHELL` inherited as given.
    fn strict_inheriting(command: &str, bash_env: &str, env: &str, shell: Option<&str>) -> Vec<String> {
        let (start, workspace) = (PathBuf::from(format!("{ROOT}/s")), PathBuf::from(format!("{ROOT}/w")));
        let lookup = |name: &str| match name {
            "BASH_ENV" => Some(Some(bash_env.to_string())),
            "ENV" => Some(Some(env.to_string())),
            "SHELL" => Some(shell.map(str::to_string)),
            other => env_lookup(other),
        };
        let env = ScanEnv { start: &start, workspace: &workspace, path: None, lookup: &lookup };
        let out = scan(command, &env);
        out.unreadable.into_iter().chain(out.strict_unreadable).collect()
    }

    // SPEC-0005 AC192 (review, iteration 864): a shell the command starts
    // reads `BASH_ENV` only when it is bash, not interactive and not in
    // POSIX mode (`sh` never), and `ENV` only when interactive (bash only
    // in POSIX mode), as dash, bash and `bash --posix` do; `flock -c` and
    // `script -c` run `$SHELL`. An inherited `BASH_ENV` or `ENV` no longer
    // refuses every `sh -c` hook.
    #[test]
    fn startup_variables_count_only_for_shells_that_read_them() {
        let sourced = |command: &str, bash_env: &str, env: &str, shell: Option<&str>| {
            strict_inheriting(command, bash_env, env, shell).iter().any(|w| w.contains("after a file run with `.`"))
        };
        let rc = format!("{ROOT}/home/u/.rc");
        for command in [
            "sh -c 'npm test'",
            "dash -c 'npm test'",
            "sh <<'EOF'\nnpm test\nEOF\n",
            "bash --posix -c 'npm test'",
            "bash -i -c 'npm test'",
            "watch -g 'npm test'",
            "flock /tmp/l -c 'npm test'",
            "SHELL=/bin/dash flock /tmp/l -c 'npm test'",
        ] {
            assert!(!sourced(command, &rc, &rc, None), "{command}");
        }
        for command in [
            "bash -c 'npm test'",
            "bash <<'EOF'\nnpm test\nEOF\n",
            "SHELL=/bin/bash flock /tmp/l -c 'npm test'",
            "zsh -c 'npm test'",
        ] {
            assert!(sourced(command, &rc, "", None), "BASH_ENV, {command}");
        }
        for command in ["sh -i -c 'npm test'", "dash -ic 'npm test'", "bash --posix -i -c 'npm test'"] {
            assert!(sourced(command, "", &rc, None), "ENV, {command}");
            assert!(!sourced(command, &rc, "", None), "BASH_ENV, {command}");
        }
        assert!(!sourced("bash -c 'npm test'", "", &rc, None), "ENV is not read by bash -c");
        assert!(!sourced("bash -i -c 'npm test'", "", &rc, None), "nor by interactive bash out of POSIX mode");
        // `flock -c` and `script -c` run the inherited `$SHELL`.
        assert!(sourced("flock /tmp/l -c 'npm test'", &rc, "", Some("/bin/bash")));
        assert!(sourced("script -qc 'npm test' /dev/null", &rc, "", Some("/bin/bash")));
        assert!(!sourced("flock /tmp/l -c 'npm test'", &rc, "", Some("/bin/dash")));
        assert!(sourced("read SHELL; flock /tmp/l -c 'npm test'", &rc, "", None));
        // Set by the hook, as before.
        assert!(sourced("BASH_ENV=./a.sh bash -c true", "", "", None));
        assert!(!sourced("BASH_ENV=./a.sh sh -c true", "", "", None));
        assert!(sourced("ENV=./a.sh sh -i -c true", "", "", None));
    }

    // SPEC-0005 AC193 (review, iteration 865): a glob given to another
    // program that could match a declared output (`mytool o*`), or a word
    // that can't be read, keeps it from being the hook's output.
    #[test]
    fn globs_and_unread_words_cancel_declared_outputs() {
        let outputs = |command: &str| shown(&scan_in(command, None).outputs);
        for command in [
            "curl -o out https://example.com/x; mytool o*",
            "curl -o out https://example.com/x; mytool ./o?t",
            "curl -o out https://example.com/x; mytool [o]ut",
            "curl -o out https://example.com/x; mytool *",
            "curl -o out https://example.com/x; mytool sub/../o*",
            "curl -o out https://example.com/x; mytool \"$SECRET_TOKEN\"",
            "curl -o out https://example.com/x; mytool \"$OXGRAFT_TOOL_INPUT\"",
            "curl -o out https://example.com/x; ls | xargs mytool",
            "cd sub; curl -o out https://example.com/x; cd ..; mytool sub/o*",
        ] {
            assert!(outputs(command).is_empty(), "{command}: {:?}", outputs(command));
        }
        for command in [
            "curl -o out https://example.com/x; mytool src/*.js",
            "curl -o out https://example.com/x; mytool x*",
            "curl -o out https://example.com/x; mytool ou??",
            "curl -o out https://example.com/x; mytool */out",
        ] {
            assert_eq!(outputs(command), ["/s/out"], "{command}");
        }
        assert!(glob_component("o*t", "out") && glob_component("*", "out") && glob_component("[!x]ut", "out"));
        assert!(!glob_component("o*x", "out") && !glob_component("o?", "out") && !glob_component("[o", "out"));
        assert!(glob_component("[]o]ut", "out") && glob_component("\\out", "out") && glob_component("**", ""));
    }
}

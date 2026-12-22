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
    /// Byte offset just past the word in the source.
    end: usize,
    value: String,
    /// Whether quote removal or a backslash escape changed the word.
    quoted: bool,
    /// The word as a pattern of what it can become: every parameter expansion
    /// (`$X`, `${X}`, `$@`), substitution, unquoted glob (`*`, `?`, `[…]`) and
    /// brace list (`{a,b}`, `{1..3}`) is [`ANY`] (review fix 265).
    pattern: String,
    /// It holds an expansion outside double quotes, which the shell may
    /// split into more words (GRAFT-0215, review fix, iteration 900), or a
    /// [`list_expansion`] inside them (`"x$@"`, review fix, iteration 914).
    split: bool,
}

impl Token {
    /// Whether the word's text is only known when the shell runs it.
    fn dynamic(&self) -> bool {
        self.pattern.contains(ANY)
    }
}

/// Stands for any text in [`Token::pattern`] (a shell word can't contain NUL).
pub(super) const ANY: char = '\0';

/// How one character of a word was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seg {
    /// Quoted or escaped: literal.
    Quoted(char),
    /// Unquoted: globs and brace lists apply.
    Bare(char),
    /// An expansion or substitution: anything.
    Dynamic,
}

type Chars<'a> = std::iter::Peekable<std::str::CharIndices<'a>>;

/// After a `$` (already read): read a parameter expansion into `value`. Returns
/// whether there was one; otherwise the `$` is literal.
fn expansion(chars: &mut Chars, value: &mut String) -> bool {
    match chars.peek().map(|&(_, c)| c) {
        Some('{') => {
            let mut depth = 0;
            for (_, ch) in chars.by_ref() {
                value.push(ch);
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            true
        }
        // `$(…)`, `$((…))`: the substitution's text is read on as usual.
        Some('(') => true,
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            while let Some(&(_, ch)) = chars.peek() {
                if !(ch.is_ascii_alphanumeric() || ch == '_') {
                    break;
                }
                value.push(ch);
                chars.next();
            }
            true
        }
        Some(c) if c.is_ascii_digit() || "@*#?$!-".contains(c) => {
            value.push(c);
            chars.next();
            true
        }
        _ => false,
    }
}

/// Whether `expansion` (a parameter expansion as written, `$@`, `${A[@]}`)
/// may be several words, or text joined with `IFS`, even inside double
/// quotes: `$@`, `$*`, an array's `[@]` or `[*]` (also `${@:2}`, `${X:-$@}`)
/// or an indirect `${!…}` (whose target may be `@` or `A[@]`). A length
/// (`${#A[@]}`) is one number (GRAFT-0215, review fix, iteration 914).
fn list_expansion(expansion: &str) -> bool {
    if expansion.strip_prefix("${#").is_some_and(|rest| !rest.contains('$')) {
        return false;
    }
    ["$@", "$*", "${@", "${*", "${!", "[@]", "[*]"].iter().any(|l| expansion.contains(l))
}

/// The body of a `"…"` or `$"…"` (opening quote read). `None` when it isn't
/// closed; otherwise whether it holds a [`list_expansion`], which the shell
/// may still make several words.
fn double_quoted(chars: &mut Chars, value: &mut String, segs: &mut Vec<Seg>) -> Option<bool> {
    let mut list = false;
    loop {
        match chars.next()? {
            (_, '"') => return Some(list),
            (_, '\\') => match chars.next()? {
                (_, ch) if matches!(ch, '"' | '\\' | '$' | '`') => {
                    value.push(ch);
                    segs.push(Seg::Quoted(ch));
                }
                // A backslash-newline joins lines inside double quotes too.
                (_, '\n') => {}
                (_, ch) => {
                    value.push('\\');
                    value.push(ch);
                    segs.extend([Seg::Quoted('\\'), Seg::Quoted(ch)]);
                }
            },
            (_, '$') => {
                let from = value.len();
                value.push('$');
                let dynamic = expansion(chars, value);
                list |= dynamic && list_expansion(&value[from..]);
                segs.push(if dynamic { Seg::Dynamic } else { Seg::Quoted('$') });
            }
            (_, '`') => {
                value.push('`');
                segs.push(Seg::Dynamic);
            }
            (_, ch) => {
                value.push(ch);
                segs.push(Seg::Quoted(ch));
            }
        }
    }
}

/// Up to `max` digits in `radix`, appended to `n`; `None` when there are none.
fn digits(chars: &mut Chars, radix: u32, max: usize, mut n: u32) -> Option<u32> {
    let mut len = 0;
    while len < max
        && let Some(d) = chars.peek().and_then(|&(_, c)| c.to_digit(radix))
    {
        n = n.saturating_mul(radix).saturating_add(d);
        len += 1;
        chars.next();
    }
    (len > 0).then_some(n)
}

/// The body of a `$'…'` (opening `$'` read) with bash's backslash escapes
/// decoded (`$'\x75'`, `$'\165'` and `$'u'` are `u`). `None` when it isn't closed.
fn ansi_c_quoted(chars: &mut Chars, value: &mut String, segs: &mut Vec<Seg>) -> Option<()> {
    let mut push = |ch: char| {
        // bash ends the string at a NUL; nothing after it reaches the command.
        if ch != '\0' {
            value.push(ch);
            segs.push(Seg::Quoted(ch));
        }
    };
    loop {
        match chars.next()? {
            (_, '\'') => return Some(()),
            (_, '\\') => {
                let (_, e) = chars.next()?;
                let decoded = match e {
                    'a' => Some('\u{7}'),
                    'b' => Some('\u{8}'),
                    'e' | 'E' => Some('\u{1b}'),
                    'f' => Some('\u{c}'),
                    'n' => Some('\n'),
                    'r' => Some('\r'),
                    't' => Some('\t'),
                    'v' => Some('\u{b}'),
                    '\\' | '\'' | '"' | '?' => Some(e),
                    '0'..='7' => {
                        let first = e.to_digit(8).unwrap_or(0);
                        let n = digits(chars, 8, 2, first).unwrap_or(first);
                        char::from_u32(n & 0xff)
                    }
                    'x' => digits(chars, 16, 2, 0).and_then(char::from_u32),
                    'u' => digits(chars, 16, 4, 0).and_then(char::from_u32),
                    'U' => digits(chars, 16, 8, 0).and_then(char::from_u32),
                    'c' => chars.next().and_then(|(_, ch)| char::from_u32(ch as u32 & 0x1f)),
                    _ => {
                        push('\\');
                        Some(e)
                    }
                };
                if let Some(ch) = decoded {
                    push(ch);
                }
            }
            (_, ch) => push(ch),
        }
    }
}

/// Split `s` into shell words honouring quotes (`'…'`, `"…"`, `$'…'`, `$"…"`) and
/// backslashes. `None` when a quote is left open (a parse failure: the command
/// can't be inspected reliably).
fn tokens(s: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some(&(start, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut value = String::new();
        let mut segs = Vec::new();
        let mut quoted = false;
        let mut split = false;
        // A word that starts with a redirection operator (`>out`, `2>&1`,
        // `<<<x`, `>|f`) keeps the operator whole.
        for _ in 0..redirection_op(&s[start..]) {
            if let Some((_, ch)) = chars.next() {
                value.push(ch);
                segs.push(Seg::Bare(ch));
            }
        }
        // Unquoted parentheses open (`$(`, `$((`) so far.
        let mut depth = 0usize;
        while let Some(&(at, c)) = chars.peek() {
            if c.is_whitespace() {
                break;
            }
            // An unquoted redirection operator ends a word: bash runs
            // `git>out push` and `git<<<x push` as `git push` (review fix 297).
            // (`a<(…)` is a process substitution inside the word; `git2>x`
            // is the word `git2`.)
            if !segs.is_empty() && depth == 0 && !matches!(c, '{' | '0'..='9') && redirection_op(&s[at..]) > 0 {
                break;
            }
            chars.next();
            let next = chars.peek().map(|&(_, n)| n);
            match c {
                '\'' => {
                    quoted = true;
                    loop {
                        match chars.next()? {
                            (_, '\'') => break,
                            (_, ch) => {
                                value.push(ch);
                                segs.push(Seg::Quoted(ch));
                            }
                        }
                    }
                }
                '"' => {
                    quoted = true;
                    // `"x$@"`, `"feature/${A[@]}"`: still several words.
                    split |= double_quoted(&mut chars, &mut value, &mut segs)?;
                }
                '\\' => {
                    quoted = true;
                    match chars.next() {
                        // A backslash-newline joins lines (`git pu\<newline>sh` is `git push`).
                        Some((_, '\n')) => {}
                        Some((_, ch)) => {
                            value.push(ch);
                            segs.push(Seg::Quoted(ch));
                        }
                        None => {
                            value.push('\\');
                            segs.push(Seg::Quoted('\\'));
                        }
                    }
                }
                // ANSI-C (`$'\x75'`) and locale (`$"…"`) quoting (review fix 265).
                '$' if next == Some('\'') => {
                    chars.next();
                    quoted = true;
                    ansi_c_quoted(&mut chars, &mut value, &mut segs)?;
                }
                '$' if next == Some('"') => {
                    chars.next();
                    quoted = true;
                    split |= double_quoted(&mut chars, &mut value, &mut segs)?;
                }
                '$' => {
                    value.push('$');
                    let dynamic = expansion(&mut chars, &mut value);
                    split |= dynamic;
                    segs.push(if dynamic { Seg::Dynamic } else { Seg::Bare('$') });
                }
                '`' => {
                    value.push('`');
                    split = true;
                    segs.push(Seg::Dynamic);
                }
                _ => {
                    match c {
                        '(' => depth += 1,
                        ')' => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                    value.push(c);
                    segs.push(Seg::Bare(c));
                }
            }
        }
        let end = chars.peek().map_or(s.len(), |&(at, _)| at);
        out.push(Token { start, end, value, quoted, pattern: pattern(&segs), split });
    }
    Some(out)
}

/// A word's [`Token::pattern`]: expansions, unquoted globs and brace lists become [`ANY`].
fn pattern(segs: &[Seg]) -> String {
    let mut out = String::new();
    let any = |out: &mut String| {
        if !out.ends_with(ANY) {
            out.push(ANY);
        }
    };
    let closes = Closes::of(segs);
    let mut k = 0;
    while k < segs.len() {
        let close = match segs[k] {
            Seg::Bare('[') => closes.bracket[k + 1].map(|c| c - k),
            Seg::Bare('{') => closes.brace[k].filter(|&(_, list)| list).map(|(c, _)| c - k),
            // An extglob (`!(x)`, `@(a|b)`): review fix 394.
            Seg::Bare('?' | '*' | '+' | '@' | '!') if segs.get(k + 1) == Some(&Seg::Bare('(')) => {
                closes.paren[k + 1].map(|c| c - k)
            }
            _ => None,
        };
        match (segs[k], close) {
            (_, Some(close)) => {
                any(&mut out);
                k += close;
            }
            (Seg::Dynamic | Seg::Bare('*' | '?'), _) => any(&mut out),
            (Seg::Bare(c) | Seg::Quoted(c), _) => out.push(c),
        }
        k += 1;
    }
    out
}

/// Where the brackets of a word's segments close, found in one pass each, so
/// a word of many unclosed `{`, `[` or `(` costs no scan per bracket (review
/// fix 401: `rm -r` + `[a`×20000 took a second).
struct Closes {
    /// The first unquoted `]` at or after each index.
    bracket: Vec<Option<usize>>,
    /// The `}` that closes the unquoted `{` at an index, and whether it is a
    /// brace list (`{a,b}`, `{1..3}`: a `,` or `..` at its top level).
    brace: Vec<Option<(usize, bool)>>,
    /// The `)` that closes the unquoted `(` at an index.
    paren: Vec<Option<usize>>,
}

impl Closes {
    fn of(segs: &[Seg]) -> Self {
        let n = segs.len();
        let mut bracket = vec![None; n + 1];
        for k in (0..n).rev() {
            bracket[k] = if segs[k] == Seg::Bare(']') { Some(k) } else { bracket[k + 1] };
        }
        let (mut brace, mut paren) = (vec![None; n], vec![None; n]);
        let (mut braces, mut parens): (Vec<(usize, bool)>, Vec<usize>) = (Vec::new(), Vec::new());
        for (k, s) in segs.iter().enumerate() {
            match s {
                Seg::Bare('{') => braces.push((k, false)),
                Seg::Bare('}') => {
                    if let Some((open, list)) = braces.pop() {
                        brace[open] = Some((k, list));
                    }
                }
                Seg::Bare(',') => {
                    if let Some(top) = braces.last_mut() {
                        top.1 = true;
                    }
                }
                Seg::Bare('.') if segs.get(k + 1) == Some(&Seg::Bare('.')) => {
                    if let Some(top) = braces.last_mut() {
                        top.1 = true;
                    }
                }
                Seg::Bare('(') => parens.push(k),
                Seg::Bare(')') => {
                    if let Some(open) = parens.pop() {
                        paren[open] = Some(k);
                    }
                }
                _ => {}
            }
        }
        Closes { bracket, brace, paren }
    }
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

/// Tools whose first argument picks a subcommand (`git push`, `cargo publish`):
/// that word is read like the command word.
const SUBCOMMAND_TOOLS: &[&str] = &[
    "git",
    "cargo",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "npx",
    "go",
    "docker",
    "kubectl",
    "uv",
    "poetry",
    "pip",
    "pip3",
    "dotnet",
    "gradle",
    "mvn",
    "make",
    "rustup",
    "brew",
    "apt",
    "gh",
    "terraform",
    "helm",
];

/// How shell rules also read one simple command, beyond its raw text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct PartViews {
    /// Views a deny rule is matched against:
    /// - the words as the shell reads them, quotes and escapes removed (`"git" push`,
    ///   `gi't' push`, `git $'push'` → `git push`; review fixes 251, 265);
    /// - the command word replaced by its program name (`/usr/bin/git push`,
    ///   `C:\x\git.exe push` → `git push`; review fix 266);
    /// - when a word has an expansion, glob or brace list, the words as patterns
    ///   with [`ANY`] for each (`git p${X}ush` → `git p␀ush`), also with the program
    ///   name and past git's global options (review fix 265).
    pub views: Vec<String>,
    /// Whether the command word (after assignments and redirections) or, for a
    /// subcommand tool, its subcommand is quoted, escaped or not literal: an allow
    /// rule was written for the plain spelling, so it is never auto-allowed.
    pub not_literal: bool,
}

/// [`PartViews`] for `part`; `None` when a quote is left open.
pub(super) fn part_views(part: &str) -> Option<PartViews> {
    let toks = tokens(part)?;
    let i = command_word(part, &toks);
    let words = |f: fn(&Token) -> &str| toks.iter().map(f).collect::<Vec<_>>();
    let values = words(|t| t.value.as_str());
    let mut views = vec![values.join(" ")];
    let renamed = |names: Vec<String>, words: &[&str]| -> Vec<String> {
        let Some(word) = words.get(i) else { return Vec::new() };
        names
            .into_iter()
            .filter(|name| name != word && !name.is_empty())
            .map(|name| {
                std::iter::once(name.as_str()).chain(words[i + 1..].iter().copied()).collect::<Vec<_>>().join(" ")
            })
            .collect()
    };
    views.extend(renamed(command_names(part, &toks, i), &values));
    let as_patterns: Vec<Token> = toks.iter().map(|t| Token { value: t.pattern.clone(), ..t.clone() }).collect();
    if toks.iter().any(Token::dynamic) {
        let patterns = words(|t| t.pattern.as_str());
        views.push(patterns.join(" "));
        if let Some(word) = toks.get(i) {
            views.extend(renamed(vec![program(&word.pattern)], &patterns));
        }
        if let Some(call) = as_patterns.get(i..).and_then(|rest| git_call_toks(part, rest)) {
            views.extend(call.plain.into_iter().chain(call.unknown).chain(call.aliases));
        }
    }
    let mut not_literal = toks.get(i).is_some_and(|t| t.quoted || t.dynamic());
    if !not_literal && toks.get(i).is_some() {
        let names = command_names(part, &toks, i);
        if names.iter().any(|n| n == "git") {
            if let Some(call) = git_call_toks(part, &as_patterns[i..])
                && call.unknown.is_empty()
                && let Some(sub) = call.sub
            {
                not_literal = as_patterns[i + sub].dynamic();
            }
        } else if names.iter().any(|n| SUBCOMMAND_TOOLS.contains(&n.as_str()))
            && let Some(sub) = toks.get(i + 1)
        {
            not_literal = sub.dynamic() && !sub.pattern.starts_with('-');
        }
    }
    views.dedup();
    Some(PartViews { views, not_literal })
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
    /// What non-`!` aliases run, as full git calls (review fix 267): `git VALUE`
    /// for every alias defined with `-c alias.x=VALUE`, and `git VALUE ARGS…` along
    /// the chain of aliases the subcommand names (`git -c alias.p='-C . push' p`
    /// runs `git -C . push`). Each is checked as a command line of its own.
    pub aliases: Vec<String>,
    /// The index of the subcommand word, when the options were all known.
    pub sub: Option<usize>,
    /// An alias defined through the environment (`GIT_CONFIG_KEY_n=alias.x`,
    /// `GIT_CONFIG_PARAMETERS`), whose expansion isn't read.
    pub env_alias: bool,
}

/// How many aliases deep a chain is followed (git refuses loops itself).
const MAX_ALIAS_CHAIN: usize = 8;

/// Environment variables that make git run a program (review fix 267): the value
/// is a command or program, checked as a script.
const GIT_PROGRAM_ENV: &[&str] = &[
    "GIT_SSH_COMMAND",
    "GIT_SSH",
    "GIT_PAGER",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_ASKPASS",
    "GIT_EXTERNAL_DIFF",
    "GIT_PROXY_COMMAND",
];
/// Environment variables that point git at code that can't be read from the
/// command line (a directory of programs or hooks, or config in git's own quoting).
const GIT_OPAQUE_ENV: &[&str] = &["GIT_EXEC_PATH", "GIT_TEMPLATE_DIR", "GIT_CONFIG_PARAMETERS"];

/// Global options that take a value (`-C dir`, `--git-dir=d`, `--git-dir d`).
pub(super) const GIT_VALUE_OPTIONS: &[&str] = &[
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
pub(super) const GIT_FLAGS: &[&str] = &[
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
/// close. Wrappers are seen through by the caller ([`unwrap`]), which re-reads
/// their payload; leading assignments and `env` are read here too, for git's
/// config and program variables (`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`/
/// `GIT_CONFIG_VALUE_n`, `GIT_CONFIG_PARAMETERS`, `GIT_PAGER`,
/// `GIT_SSH_COMMAND`, `GIT_EXEC_PATH` …, review fix 267).
pub(super) fn git_call(part: &str) -> Option<GitCall> {
    let toks = tokens(part)?;
    let mut env = Vec::new();
    let mut i = 0;
    loop {
        while let Some(t) = toks.get(i).filter(|t| is_assignment(&t.value)) {
            env.push(t.value.clone());
            i += 1;
        }
        let redirections = leading_redirections(part, toks.get(i..).unwrap_or_default());
        if redirections > 0 {
            i += redirections;
            continue;
        }
        if toks.get(i).is_some_and(|t| program(&t.value) == "env") {
            i = parse_options(&toks, i + 1, &ENV)?.0;
            if toks.get(i).is_some_and(|t| t.value == "-") {
                i += 1;
            }
            continue;
        }
        break;
    }
    let mut call = git_call_toks(part, toks.get(i..)?)?;
    git_env(&mut call, &env);
    Some(call)
}

/// Fold git's config and program variables set for the call into `call`.
fn git_env(call: &mut GitCall, env: &[String]) {
    let mut keys = Vec::new();
    let mut values = Vec::new();
    for assignment in env {
        let (name, value) = assignment.split_once('=').unwrap_or((assignment, ""));
        if let Some(n) = name.strip_prefix("GIT_CONFIG_KEY_") {
            keys.push((n, value));
        } else if let Some(n) = name.strip_prefix("GIT_CONFIG_VALUE_") {
            values.push((n, value));
        } else if GIT_PROGRAM_ENV.contains(&name) {
            call.programs.push(Some(value.to_string()));
        } else if GIT_OPAQUE_ENV.contains(&name) {
            call.programs.push(None);
            call.env_alias |= name == "GIT_CONFIG_PARAMETERS" && value.to_ascii_lowercase().contains("alias.");
        }
    }
    for (n, key) in keys {
        let value = values.iter().find(|(m, _)| *m == n).map(|(_, v)| *v);
        if !git_key_runs_programs(key, value) {
            continue;
        }
        call.env_alias |= key.to_ascii_lowercase().starts_with("alias.");
        call.programs.push(value.map(|v| v.strip_prefix('!').unwrap_or(v).to_string()));
    }
}

/// `arg` quoted for the shell when it needs it, so an alias expansion's
/// arguments read back as the same words.
fn shell_word(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "_./=:,@%+-".contains(c)) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// [`git_call`] on the words `toks` of `part`, the first being the command word.
fn git_call_toks(part: &str, toks: &[Token]) -> Option<GitCall> {
    if !command_names(part, toks, 0).iter().any(|n| n == "git") {
        return None;
    }
    let words: Vec<&str> = toks.iter().map(|t| t.value.as_str()).collect();
    let mut call = GitCall::default();
    // Non-`!` aliases: (name, value).
    let mut defs: Vec<(String, String)> = Vec::new();
    let mut config = |key_value: &str, from_env: bool, call: &mut GitCall| {
        let (key, value) = match key_value.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (key_value, None),
        };
        let value = if from_env { None } else { value };
        if !git_key_runs_programs(key, value) {
            return;
        }
        if let Some(name) = key.to_ascii_lowercase().strip_prefix("alias.")
            && let Some(v) = value
            && !v.starts_with('!')
        {
            call.aliases.push(format!("git {v}"));
            defs.push((name.to_string(), v.to_string()));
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
    if call.unknown.is_empty() && i < words.len() {
        call.sub = Some(i);
    }
    // Follow the subcommand through aliases: git reads each expansion as a full
    // call, global options included (review fix 267).
    let mut sub = call
        .sub
        .map(|s| (words[s].to_ascii_lowercase(), words[s + 1..].iter().map(|a| shell_word(a)).collect::<Vec<_>>()));
    for _ in 0..MAX_ALIAS_CHAIN {
        let Some((name, args)) = sub.take() else { break };
        let Some((_, value)) = defs.iter().find(|(n, _)| *n == name) else { break };
        let expansion = std::iter::once(format!("git {value}")).chain(args).collect::<Vec<_>>().join(" ");
        if let Some(next) = tokens(&expansion).and_then(|toks| {
            let inner = git_call_toks(&expansion, &toks)?;
            let s = inner.sub?;
            Some((toks[s].value.to_ascii_lowercase(), toks[s + 1..].iter().map(|t| shell_word(&t.value)).collect()))
        }) {
            sub = Some(next);
        }
        if !call.aliases.contains(&expansion) {
            call.aliases.push(expansion);
        }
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
    // Inside `$'…'`, where a backslash escapes `'` (review fix 265).
    let mut ansi = false;
    let mut dollar = false;
    // The previous byte was an unquoted, unescaped `>` or `<` (review fix 297:
    // `echo \>&git push` and `echo \>|git push` run `git push`).
    let mut redirect = false;
    let mut start = 0;
    let bytes = command.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let after_dollar = std::mem::replace(&mut dollar, false);
        let after_redirect = std::mem::replace(&mut redirect, false);
        if escaped {
            escaped = false;
        } else if b == b'\\' && (!single || ansi) {
            escaped = true;
        } else if b == b'\'' && !double {
            ansi = !single && after_dollar;
            single = !single;
        } else if b == b'"' && !single {
            double = !double;
        } else if !single && !double {
            dollar = b == b'$';
            redirect = matches!(b, b'>' | b'<');
            let width = match b {
                b';' | b'\n' => 1,
                b'&' if bytes.get(i + 1) == Some(&b'&') => 2,
                // `2>&1`, `<&3`, `&> f` redirect; `a & b` runs `a` in the background.
                b'&' if after_redirect => 0,
                b'&' if bytes.get(i + 1) == Some(&b'>') => 0,
                b'&' => 1,
                // `>|f` is noclobber redirection, not a pipe (review fix 297).
                b'|' if after_redirect && bytes[i - 1] == b'>' => 0,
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
    // Review fix 283: namespace, root and tracing launchers.
    (
        "unshare",
        Spec {
            value: "RwSGl",
            // `-m[FILE]` …: a namespace file can only be attached.
            optional: "muinpUCT",
            flags: "frcW",
            long_value: &[
                "propagation",
                "setgroups",
                "map-user",
                "map-group",
                "map-users",
                "map-groups",
                "root",
                "wd",
                "setuid",
                "setgid",
                "monotonic",
                "boottime",
                "load-interp",
            ],
            long_flags: &[
                "mount",
                "uts",
                "ipc",
                "net",
                "pid",
                "user",
                "cgroup",
                "time",
                "fork",
                "map-root-user",
                "map-current-user",
                "map-auto",
                "kill-child",
                "keep-caps",
                "mount-proc",
                "mount-binfmt",
                "help",
                "version",
            ],
        },
        0,
    ),
    (
        "nsenter",
        Spec {
            value: "tSGWL",
            optional: "muinpUCTrw",
            flags: "FZaecN",
            long_value: &["target", "setuid", "setgid", "wdns", "user-parent"],
            long_flags: &[
                "mount",
                "uts",
                "ipc",
                "net",
                "pid",
                "user",
                "cgroup",
                "time",
                "root",
                "wd",
                "preserve-credentials",
                "no-fork",
                "follow-context",
                "all",
                "env",
                "join-cgroup",
                "keep-caps",
                "help",
                "version",
            ],
        },
        0,
    ),
    // `chroot DIR [CMD…]`; without a command it starts an interactive shell (opaque).
    (
        "chroot",
        Spec {
            value: "",
            optional: "",
            flags: "",
            long_value: &["userspec", "groups"],
            long_flags: &["skip-chdir", "help", "version"],
        },
        1,
    ),
    (
        "strace",
        Spec {
            value: "abeEIoOpPsSuUX",
            optional: "",
            flags: "cCdDfFhiknqrtTvVwxyzZ",
            long_value: &["output", "signal", "trace", "status", "string-limit", "user", "env", "attach"],
            long_flags: &["follow-forks", "output-separately", "summary-only", "quiet", "help", "version"],
        },
        0,
    ),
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

pub(super) const SHELLS: &[&str] = &[
    "sh", "bash", "rbash", "zsh", "dash", "ksh", "mksh", "oksh", "loksh", "ash", "yash", "posh", "csh", "tcsh", "fish",
    "elvish", "nu", "xonsh",
];

/// What the simple command `part` runs (see [`Unwrapped`]).
pub fn unwrap(part: &str) -> Unwrapped {
    // One wrapper at a time: the rules count each as a nesting level.
    let mut chain = MAX_CHAIN;
    unwrap_one(part, &mut chain)
}

/// Wrappers that only start their command in a new process, with nothing
/// of theirs that the rails judge: a chain of them (`timeout 5 nice nohup
/// sudo X`) is read in one pass over the words (review fix M4, iteration
/// 542).
const TRANSPARENT: &[&str] =
    &["nice", "timeout", "nohup", "setsid", "stdbuf", "taskset", "chrt", "ionice", "sudo", "doas"];

/// The most wrappers [`unwrap_counted`] reads in one pass: one past the
/// walk's wrapper limit, which then fails closed.
const MAX_CHAIN: usize = 33;

/// Where the options of the wrapper `name` (one of [`PREFIXES`], with its
/// `spec` and number of `positionals`), whose first option is token `from`,
/// end and its command starts, and the options it saw.
fn prefix_command(
    toks: &[Token],
    name: &str,
    spec: &Spec,
    positionals: usize,
    from: usize,
) -> Option<(usize, Vec<Seen>)> {
    let (mut start, seen) = parse_options(toks, from, spec)?;
    for _ in 0..positionals {
        // `chrt -m` has no priority: only skip a number there.
        if name == "chrt" && !toks.get(start).is_some_and(|t| t.value.parse::<i64>().is_ok()) {
            break;
        }
        start += 1;
    }
    if name == "sudo" {
        start += toks.iter().skip(start).take_while(|t| is_assignment(&t.value)).count();
    }
    Some((start, seen))
}

/// Whether the wrapper `name`, with the options `seen`, starts a shell when
/// it has no command (`sudo -s`, `doas -s`).
fn starts_shell(name: &str, seen: &[Seen]) -> bool {
    match name {
        "sudo" => saw(seen, &["s", "i", "shell", "login"]),
        "doas" => saw(seen, &["s"]),
        _ => false,
    }
}

/// Where the command of a chain of [`TRANSPARENT`] wrappers (or an `env`
/// without options) starting at token `start` begins, read in one pass and
/// each counted in `chain` up to [`MAX_CHAIN`] (review fix M4, iteration
/// 542). A wrapper with no command after it ends the chain before it. The
/// source ranges of the assignments an `env` in the chain gives its command
/// are added to `assigns` (review fix P3, iteration 552: `nice env X=1 `
/// ×16000 was read again at each `env`).
fn chain_end(toks: &[Token], mut start: usize, chain: &mut usize, assigns: &mut Vec<(usize, usize)>) -> usize {
    while *chain < MAX_CHAIN
        && let Some(next) = toks.get(start).map(|t| program(&t.value))
    {
        let after = if next == "env" {
            let set = toks.iter().skip(start + 1).take_while(|t| is_assignment(&t.value)).count();
            let after = toks.get(start + 1 + set).filter(|t| !t.value.starts_with('-')).map(|_| start + 1 + set);
            if after.is_some() && set > 0 {
                assigns.push((toks[start + 1].start, toks[start + set].end));
            }
            after
        } else if TRANSPARENT.contains(&next.as_str())
            && let Some((_, spec, positionals)) = PREFIXES.iter().find(|(n, _, _)| *n == next)
        {
            prefix_command(toks, &next, spec, *positionals, start + 1)
                .filter(|(after, seen)| !starts_shell(&next, seen) && *after < toks.len())
                .map(|(after, _)| after)
        } else {
            None
        };
        let Some(after) = after else { break };
        start = after;
        *chain += 1;
    }
    start
}

/// [`unwrap`], and how many wrappers it read through in a row to get there
/// (1 for any other command): each counts against the walk's wrapper limit.
pub(super) fn unwrap_counted(part: &str) -> (Unwrapped, usize) {
    let mut chain = 1;
    let run = unwrap_one(part, &mut chain);
    (run, chain)
}

fn unwrap_one(part: &str, chain: &mut usize) -> Unwrapped {
    // Every operand below is read from the command's words without its
    // redirections, wherever they stand: `2>/dev/null git push` (review fix
    // 231), `xargs 2>/dev/null -I{} {} …` (review fix 528), `sh -c
    // 2>/dev/null 'kill -9 -1'` and `xargs sh -c '$0 …' < progs` (review fix
    // S1, iteration 535). A payload is still the source from its command
    // word on, so the redirections after it stay with it.
    let Some(toks) = command_tokens(part) else {
        return Unwrapped::Opaque;
    };
    let Some(first) = toks.first() else {
        return Unwrapped::Plain;
    };
    // Leading redirections (`2>/dev/null git push`, `>f curl x`, `</dev/null wget x`)
    // come before the command word: what follows is the command (review fix 231).
    if !part[..first.start].trim().is_empty() {
        return Unwrapped::Payload(part[first.start..].to_string());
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
        // Where the options end and the command starts.
        let Some((mut start, seen)) = prefix_command(&toks, &name, spec, *positionals, 1) else {
            return Unwrapped::Opaque;
        };
        let mut assigns = Vec::new();
        if TRANSPARENT.contains(&name.as_str()) && !starts_shell(&name, &seen) {
            start = chain_end(&toks, start, chain, &mut assigns);
        }
        let run = rest_assigned(part, &toks, start, &assigns);
        // `sudo -s`, `sudo -i`, `doas -s` with no command start a shell that reads stdin.
        let shell = match name.as_str() {
            "sudo" => saw(&seen, &["s", "i", "shell", "login"]),
            "doas" => saw(&seen, &["s"]),
            // Without a command these start an interactive shell.
            "chroot" | "unshare" | "nsenter" => true,
            _ => false,
        };
        if shell && run == Unwrapped::Plain {
            return Unwrapped::Opaque;
        }
        // xargs adds words read from stdin, only known when it runs: any text,
        // in place of `-I STR`/`-i` (`{}`) or appended (`echo push | xargs git`,
        // review fix 298).
        if name == "xargs"
            && let Unwrapped::Payload(p) = run
        {
            // `--replace=R` is `-I R`, `--replace` alone `-i` (review fix C2,
            // iteration 528).
            let replace = seen.iter().rev().find_map(|(n, v)| match (n.as_str(), v) {
                ("I" | "i" | "replace", Some(v)) => Some(v.as_str()),
                ("i" | "replace", None) => Some("{}"),
                _ => None,
            });
            return Unwrapped::Payload(match replace {
                Some(r) if !r.is_empty() => p.replace(r, &ANY.to_string()),
                _ => format!("{p} {ANY}"),
            });
        }
        // `watch` hands its words to `sh -c`.
        return if name == "watch" { script(run) } else { run };
    }
    match name.as_str() {
        "env" => unwrap_env(part, &toks, chain),
        "trap" => unwrap_trap(&toks),
        "eval" => {
            let words: Vec<&str> = toks[1..].iter().map(|t| t.value.as_str()).collect();
            if words.is_empty() { Unwrapped::Plain } else { Unwrapped::Script(words.join(" ")) }
        }
        // `busybox sh -c …`, `toybox env …`: the applet is the command.
        "busybox" | "toybox" => rest(part, &toks, 1),
        "coproc" => unwrap_coproc(part, &toks),
        "flock" => unwrap_flock(part, &toks),
        "find" => unwrap_find(part, &toks),
        "parallel" => unwrap_parallel(&toks),
        "runuser" => unwrap_runuser(part, &toks),
        "firejail" => unwrap_firejail(part, &toks),
        "script" => unwrap_script(part, &toks),
        "su" => code_options(&toks, &["c", "C"], &["command", "session-command"]),
        "cmd" => script(unwrap_cmd(part, &toks)),
        "pwsh" | "powershell" => script(unwrap_powershell(&toks)),
        "fish" => code_options(&toks, &["c", "C"], &["command", "init-command"]),
        n if SHELLS.contains(&n) => script(unwrap_shell(&toks)),
        _ => Unwrapped::Plain,
    }
}

/// [`unwrap`] for a part zsh runs (SPEC-0006 AC441, iteration 945;
/// clean-room from the behaviour of Kilo Code's zsh grammar): zsh's
/// precommand modifiers `noglob`, `nocorrect` and `-` run the rest of the
/// line, a command word `=name` runs `name` (zsh expands it to its path),
/// `emulate … -c SCRIPT` runs SCRIPT, and an `emulate`, `setopt` or
/// `unsetopt` that changes how later words parse is uninspectable. Under
/// any other shell these words are plain commands, so `zsh` is false there
/// and the part is read as [`unwrap`] reads it.
pub(super) fn unwrap_in(part: &str, zsh: bool) -> Unwrapped {
    if zsh {
        let run = unwrap_zsh(part);
        if run != Unwrapped::Plain {
            return run;
        }
    }
    unwrap(part)
}

/// The zsh-only reading of [`unwrap_in`]; `Plain` when none applies.
fn unwrap_zsh(part: &str) -> Unwrapped {
    let Some(toks) = command_tokens(part) else {
        return Unwrapped::Opaque;
    };
    // Leading assignments and redirections are read by `unwrap`, whose
    // payload is then read here again.
    let Some(first) = toks.first().filter(|t| part[..t.start].trim().is_empty() && command_word(part, &toks) == 0)
    else {
        return Unwrapped::Plain;
    };
    let raw = &part[first.start..first.end];
    match first.value.as_str() {
        "noglob" | "nocorrect" | "-" => rest_source(part, &toks, 1),
        "setopt" | "unsetopt" if toks.len() > 1 => Unwrapped::Opaque,
        "emulate" if toks.len() > 1 => unwrap_emulate(&toks),
        // `=git push`; a quoted or doubled `=` is not expanded the same way.
        v if v.len() > 1 && v.starts_with('=') => {
            if raw.starts_with('=') && !raw[1..].starts_with(['=', '\'', '"', '$', '\\']) {
                Unwrapped::Payload(part[first.start + 1..].to_string())
            } else {
                Unwrapped::Opaque
            }
        }
        _ => Unwrapped::Plain,
    }
}

/// `emulate [-LR] [{+|-}o OPT]… [MODE] -c SCRIPT` runs SCRIPT; any other
/// `emulate` with arguments changes the options later lines are read with.
fn unwrap_emulate(toks: &[Token]) -> Unwrapped {
    let mut i = 1;
    while let Some(t) = toks.get(i) {
        match t.value.as_str() {
            "-c" => {
                return match toks.get(i + 1) {
                    Some(s) if i + 2 == toks.len() => Unwrapped::Script(s.value.clone()),
                    _ => Unwrapped::Opaque,
                };
            }
            "-o" | "+o" => i += 2,
            v if v.contains('c') && v.starts_with(['-', '+']) => return Unwrapped::Opaque,
            _ => i += 1,
        }
    }
    Unwrapped::Opaque
}

/// Whether the command of `part` is zsh (`Some(true)`) or another shell
/// (`Some(false)`), which decides how the script it runs is read
/// ([`unwrap_in`]); `None` for any other command, whose payload runs under
/// the same shell as `part`.
pub(super) fn runs_zsh(part: &str) -> Option<bool> {
    let toks = command_tokens(part)?;
    let name = program(&toks.get(command_word(part, &toks))?.value);
    SHELLS.contains(&name.as_str()).then(|| name == "zsh")
}

/// The words of the simple command `part` without its redirections and their
/// targets (`2>/dev/null`, `< file`, `2> log`), wherever they stand: the one
/// view every reader of a command's operands uses (review fixes 528 and S1/S2,
/// iteration 535). `None` when a quote is left open.
fn command_tokens(part: &str) -> Option<Vec<Token>> {
    let mut toks = tokens(part)?;
    let mut skip = false;
    toks.retain(|t| {
        if std::mem::take(&mut skip) {
            return false;
        }
        let raw = &part[t.start..];
        let n = redirection_op(raw);
        if n == 0 {
            return true;
        }
        // `2>/dev/null` carries its target; `2> /dev/null` takes the next word.
        skip = !raw[n..].starts_with(|c: char| !c.is_whitespace());
        false
    });
    Some(toks)
}

/// The words of the simple command `part` as written (quotes kept), without
/// its redirections ([`command_tokens`]); `None` when a quote is left open.
pub(super) fn source_words(part: &str) -> Option<Vec<&str>> {
    Some(command_tokens(part)?.iter().map(|t| &part[t.start..t.end]).collect())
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

/// Other spellings of the simple command `part` that the shell runs the same
/// way, each to be checked like the part itself (review fix 283):
/// - without its redirections, wherever they are: bash accepts one anywhere in
///   a simple command, so `git 2>&1 push` and `rm 2>/dev/null -rf x` are
///   `git push` and `rm -rf x`;
/// - with a git exec-path program (`/usr/lib/git-core/git-push`, `git-push`)
///   as the command word read as `git SUB`.
pub(super) fn respellings(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let mut out = Vec::new();
    let mut kept = Vec::new();
    let mut i = 0;
    while let Some(t) = toks.get(i) {
        let raw = &part[t.start..];
        let n = redirection_op(raw);
        if n == 0 {
            kept.push(&part[t.start..t.end]);
            i += 1;
        } else {
            let attached = raw[n..].starts_with(|c: char| !c.is_whitespace());
            i += if attached { 1 } else { 2 };
        }
    }
    if kept.len() < toks.len() {
        out.push(kept.join(" "));
    }
    let c = command_word(part, &toks);
    if let Some(t) = toks.get(c) {
        for name in command_names(part, &toks, c) {
            if let Some(sub) = name.strip_prefix("git-").filter(|s| git_program(s)) {
                out.push(format!("{}git {sub}{}", &part[..t.start], &part[t.end..]));
                break;
            }
        }
    }
    out
}

/// git commands whose names have a dash, run as `git-NAME` from git's exec path.
const GIT_DASHED: &[&str] = &[
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "checkout-index",
    "cherry-pick",
    "commit-graph",
    "commit-tree",
    "count-objects",
    "credential-cache",
    "credential-store",
    "diff-files",
    "diff-index",
    "diff-tree",
    "fast-export",
    "fast-import",
    "fetch-pack",
    "filter-branch",
    "fmt-merge-msg",
    "for-each-ref",
    "for-each-repo",
    "format-patch",
    "fsck-objects",
    "get-tar-commit-id",
    "hash-object",
    "http-backend",
    "http-fetch",
    "http-push",
    "index-pack",
    "init-db",
    "interpret-trailers",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "merge-file",
    "merge-index",
    "merge-octopus",
    "merge-one-file",
    "merge-ours",
    "merge-recursive",
    "merge-resolve",
    "merge-subtree",
    "merge-tree",
    "multi-pack-index",
    "name-rev",
    "pack-objects",
    "pack-redundant",
    "pack-refs",
    "patch-id",
    "prune-packed",
    "range-diff",
    "read-tree",
    "receive-pack",
    "remote-ext",
    "remote-fd",
    "remote-ftp",
    "remote-ftps",
    "remote-http",
    "remote-https",
    "request-pull",
    "rev-list",
    "rev-parse",
    "send-email",
    "send-pack",
    "sh-i18n",
    "sh-setup",
    "show-branch",
    "show-index",
    "show-ref",
    "sparse-checkout",
    "symbolic-ref",
    "unpack-file",
    "unpack-objects",
    "update-index",
    "update-ref",
    "update-server-info",
    "upload-archive",
    "upload-pack",
    "verify-commit",
    "verify-pack",
    "verify-tag",
    "write-tree",
];

/// Whether `git-SUB` is read as `git SUB` (AC91): SUB is one word (`git-push`,
/// `git-lfs`) or one of git's dashed commands (`git-cherry-pick`). A longer
/// dashed name (`git-push-helper`) is a program of its own (review fix 301).
fn git_program(sub: &str) -> bool {
    !sub.is_empty() && (!sub.contains('-') || GIT_DASHED.contains(&sub))
}

/// Whether `name` is one of git's config or program variables, read like `-c`
/// config when set for a git call (AC56).
fn git_variable(name: &str) -> bool {
    name.starts_with("GIT_CONFIG_") || GIT_PROGRAM_ENV.contains(&name) || GIT_OPAQUE_ENV.contains(&name)
}

/// `NAME=VALUE` as a shell word that reads back as the same assignment.
fn assignment_word(word: &str) -> String {
    let (name, value) = word.split_once('=').unwrap_or((word, ""));
    format!("{name}={}", shell_word(value))
}

/// git's config and program variables (`GIT_CONFIG_*`, `GIT_SSH_COMMAND` …) that
/// the simple command `part` leaves set for the rest of the command line
/// (review fix 283): `export`, `declare -x`, `typeset -x`, `local -x` and
/// `readonly -x` arguments, and a part made only of assignments (a variable
/// assigned and exported later, or under `set -a`, reaches git too). Each is a
/// shell word `NAME=VALUE`.
pub(super) fn git_exports(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let pick = |words: &[Token]| -> Vec<String> {
        words
            .iter()
            .filter(|t| is_assignment(&t.value) && git_variable(t.value.split('=').next().unwrap_or("")))
            .map(|t| assignment_word(&t.value))
            .collect()
    };
    let c = command_word(part, &toks);
    let Some(first) = toks.get(c) else {
        // Only assignments (and redirections).
        return pick(&toks);
    };
    let exports = match first.value.as_str() {
        "export" => true,
        "declare" | "typeset" | "local" | "readonly" => toks[c + 1..]
            .iter()
            .take_while(|t| t.value.starts_with(['-', '+']))
            .any(|t| t.value.starts_with('-') && t.value.contains('x')),
        _ => false,
    };
    if exports { pick(&toks[c + 1..]) } else { Vec::new() }
}

/// git's config and program variables assigned anywhere in a wrapper's words
/// (`GIT_SSH_COMMAND=x timeout 5 git fetch`, `env GIT_PAGER=x nice git log`):
/// the command the wrapper runs inherits them (review fix 283). Read
/// generously: a stray `GIT_X=…` argument only makes the check stricter.
pub(super) fn git_assignments(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    toks.iter()
        .filter(|t| is_assignment(&t.value) && git_variable(t.value.split('=').next().unwrap_or("")))
        .map(|t| assignment_word(&t.value))
        .collect()
}

/// An assignment standing for git variables whose values can't be read: read
/// like `GIT_CONFIG_PARAMETERS` set to an expansion, so every later git part
/// is at least `ask` and denied when a shell deny rule exists (review fix 299).
pub(super) const UNKNOWN_GIT_ENV: &str = "GIT_CONFIG_PARAMETERS=\"$OXGRAFT_UNKNOWN\"";

/// Whether the simple command `part` may set, export or alias one of git's
/// config or program variables with a value that can't be read (review fix
/// 299): bash sets variables without an assignment word too
/// (`printf -v GIT_CONFIG_PARAMETERS …`, `read GIT_SSH_COMMAND`, `mapfile`,
/// a `declare -n` nameref, `eval "export …"`), and a bare `export NAME` exports
/// whatever it holds. So any mention of a git variable outside a `NAME=VALUE`
/// word counts, unless `known` (the assignments seen so far) gives its
/// value, as does a variable name that is an expansion in
/// `export`/`declare`-like commands and any expansion in `read`/`mapfile`
/// operands or `printf -v`. Read generously: it only makes later git parts
/// stricter.
pub(super) fn git_env_unknown(part: &str, known: &[String]) -> bool {
    let Some(toks) = tokens(part) else { return false };
    let c = command_word(part, &toks);
    let name = toks.get(c).map(|t| program(&t.value)).unwrap_or_default();
    let exporter = matches!(name.as_str(), "export" | "declare" | "typeset" | "local" | "readonly");
    let mentions = |text: &str| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(git_variable);
    for (k, t) in toks.iter().enumerate() {
        if is_assignment(&t.value) && git_variable(t.value.split('=').next().unwrap_or("")) {
            continue;
        }
        // `VAR=…; export VAR`: the value was read from the assignment.
        if exporter && k > c && known.iter().any(|a| a.split('=').next() == Some(t.value.as_str())) {
            continue;
        }
        if mentions(&part[t.start..t.end]) || mentions(&t.value) {
            return true;
        }
    }
    let Some(args) = toks.get(c + 1..) else { return false };
    let options_end = args.iter().position(|t| !t.value.starts_with(['-', '+'])).unwrap_or(args.len());
    match name.as_str() {
        "export" | "declare" | "typeset" | "local" | "readonly" => {
            let nameref = args[..options_end].iter().any(|t| t.value.starts_with('-') && t.value.contains('n'));
            args[options_end..].iter().any(|t| {
                let name = t.pattern.split('=').next().unwrap_or("");
                name.contains(ANY) || (nameref && t.dynamic())
            })
        }
        "read" | "mapfile" | "readarray" => args.iter().any(Token::dynamic),
        "printf" => args.iter().enumerate().any(|(k, t)| match t.value.strip_prefix("-v") {
            Some("") => args.get(k + 1).is_some_and(Token::dynamic),
            Some(_) => t.dynamic(),
            None => false,
        }),
        _ => false,
    }
}

/// Long options whose value is free text (a message, a pattern), not a path.
const TEXT_OPTIONS: &[&str] = &[
    "--message",
    "--grep",
    "--regexp",
    "--expression",
    "--format",
    "--pretty",
    "--author",
    "--committer",
    "--title",
    "--body",
    "--subject",
    "--description",
    "--command",
];

/// Short options whose value is free text for the programs listed with them
/// (review fix 300): for other programs the same letter may take a file
/// (`dotenv -e .env.local`, `curl -F f=@.env`, `curl -c jar`), and for some it
/// is a flag (`grep -F`, `git commit -e`).
const SHORT_TEXT_OPTIONS: &[(&str, &[&str])] = &[
    (
        "-m",
        &["git", "hg", "svn", "jj", "sl", "bzr", "fossil", "cvs", "docker", "podman", "buildah", "npm", "pnpm", "yarn"],
    ),
    (
        "-e",
        &[
            "grep",
            "egrep",
            "fgrep",
            "zgrep",
            "rg",
            "ag",
            "ack",
            "sed",
            "gsed",
            "perl",
            "ruby",
            "node",
            "bun",
            "deno",
            "osascript",
        ],
    ),
    (
        "-c",
        &[
            "sh", "bash", "dash", "zsh", "ksh", "mksh", "fish", "busybox", "python", "python2", "python3", "pypy",
            "pypy3", "git", "su", "runuser", "flock", "script",
        ],
    ),
    ("-F", &["awk", "gawk", "mawk", "nawk"]),
    ("-S", &["git"]),
    ("-G", &["git"]),
];

/// Whether `option` (`--message`, `-m`) takes free text for `program`.
fn text_option(program: &str, option: &str) -> bool {
    TEXT_OPTIONS.contains(&option)
        || SHORT_TEXT_OPTIONS.iter().any(|(o, programs)| {
            *o == option && (programs.contains(&program) || (program.starts_with("python") && *o == "-c"))
        })
}

/// The file a curl/httpie-style form argument reads (review fix 300):
/// `@.env`, `f=@.env`, `f=<.env`, `f@.env`, `f:=@x.json` name `.env` and `x.json`.
fn at_file(word: &str) -> Option<&str> {
    let at = word.find(['@', '<'])?;
    let name = word[..at].trim_end_matches('=').trim_end_matches(':');
    let file = &word[at + 1..];
    (!file.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.[]".contains(c))).then_some(file)
}

/// Programs whose arguments are text to print, not paths.
pub(super) const PRINTERS: &[&str] =
    &["echo", "printf", "print", "say", "write-host", "write-output", "banner", "figlet"];

/// Programs whose first operand is a pattern or script (unless one is given by
/// an option), not a path.
/// `jq`, `yq` and the like take a filter (`jq '.env' config.json`, review fix 301).
pub(super) const PATTERN_FIRST: &[&str] =
    &["grep", "egrep", "fgrep", "zgrep", "rg", "ag", "ack", "sed", "awk", "gawk", "perl", "jq", "yq", "gojq", "jaq"];

/// The words of the simple command `part` that may name a file, quotes removed
/// (review fix 284): the catch-all path rules (the default `*.env` deny) are
/// matched against each, so `cat '.env'`, `cat ".env"` and `cat .e''nv` are
/// denied like `cat .env`. Free text isn't a path: words with whitespace, a
/// printer's arguments (`echo`, `printf`), glob patterns, the value of a text
/// option (`--message=`, `--grep=`, and per program `git -m`, `grep -e`,
/// `sh -c`), the pattern of `grep`/`sed`/`rg`, and words with an expansion or
/// glob (their text isn't known) are left out. The value attached to a short
/// option (`-d@.env`) and the file of a form argument (`-F f=@.env`) are paths
/// too (review fix 300).
pub(super) fn path_words(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let c = command_word(part, &toks);
    let name = toks.get(c).map(|t| program(&t.value)).unwrap_or_default();
    if PRINTERS.contains(&name.as_str()) {
        return Vec::new();
    }
    let pattern_first = PATTERN_FIRST.contains(&name.as_str())
        && !toks.iter().skip(c + 1).any(|t| {
            matches!(t.value.as_str(), "-e" | "-f" | "--regexp" | "--file" | "--expression" | "--from-file")
                || t.value.starts_with("--regexp=")
                || t.value.starts_with("--file=")
                || t.value.starts_with("--expression=")
                || t.value.starts_with("--from-file=")
        });
    let mut pattern_skipped = !pattern_first;
    // `yq eval '.env' f`: yq 4's subcommand comes before the filter.
    let mut subcommand = name == "yq";
    let mut out = Vec::new();
    let mut i = 0;
    let mut options = true;
    // A quoted glob (`find . -name '*.env'`) is a pattern, not a file name.
    let text = |t: &Token, v: &str| {
        t.dynamic() || v.is_empty() || v.contains(char::is_whitespace) || v.contains(['*', '?', '['])
    };
    // A word, and the file a form argument (`f=@.env`) reads.
    let push = |out: &mut Vec<String>, t: &Token, v: &str| {
        for w in std::iter::once(v).chain(at_file(v)) {
            if !text(t, w) {
                out.push(w.to_string());
            }
        }
    };
    while let Some(t) = toks.get(i) {
        i += 1;
        let v = t.value.as_str();
        // A redirection's target is a file (`cat<.env.local`, `cat x >'.env'`).
        let op = redirection_op(&part[t.start..t.end]);
        if op > 0 {
            let target = if op < v.len() { Some((t, &v[op..])) } else { toks.get(i).map(|n| (n, n.value.as_str())) };
            if op == v.len() {
                i += 1;
            }
            if let Some((t, target)) = target {
                push(&mut out, t, target);
            }
            continue;
        }
        if i - 1 > c {
            if options && v == "--" {
                options = false;
                continue;
            }
            if options && let Some((option, value)) = v.split_once('=').filter(|(o, _)| o.starts_with("--")) {
                if !text_option(&name, option) {
                    push(&mut out, t, value);
                }
                continue;
            }
            if options && v.starts_with('-') && v.len() > 1 {
                if text_option(&name, v) {
                    i += 1;
                } else if !v.starts_with("--")
                    && let Some(letter) = v.get(..2).filter(|l| !text_option(&name, l))
                {
                    // `-d@.env`, `-T.env`: a value attached to a short option
                    // (or the rest of a cluster, which is never `.env`).
                    push(&mut out, t, &v[letter.len()..]);
                }
                continue;
            }
            if std::mem::take(&mut subcommand) && matches!(v, "e" | "eval" | "ea" | "eval-all") {
                continue;
            }
            if !pattern_skipped {
                pattern_skipped = true;
                continue;
            }
        }
        push(&mut out, t, v);
    }
    out
}

/// The values of the words of `part` holding an expansion outside double
/// quotes (`feature/$X`, `$(git branch --show-current)`), which the shell
/// may split into more words (GRAFT-0215, review fix, iteration 900).
/// With `nameref` (the line may declare one), every word holding an
/// expansion counts: `"$R"` is a list when `R` names `A[@]` (review fix,
/// iteration 918).
pub(super) fn split_values(part: &str, nameref: bool) -> Vec<String> {
    tokens(part)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.split || (nameref && t.dynamic()))
        .map(|t| t.value)
        .collect()
}

/// The words of the simple command `part` from its command word on, quotes
/// removed, each with its [`Token::pattern`] ([`ANY`] for an expansion, glob or
/// brace list); redirections and their targets are left out (GRAFT-0190).
/// `None` when a quote is left open.
pub(super) fn command_args(part: &str) -> Option<Vec<(String, String)>> {
    let toks = tokens(part)?;
    let mut out = Vec::new();
    let mut i = command_word(part, &toks);
    while let Some(t) = toks.get(i) {
        i += 1;
        let op = redirection_op(&part[t.start..t.end]);
        if op > 0 {
            // `2>/dev/null` carries its target; `2> /dev/null` takes the next word.
            if op == t.end - t.start {
                i += 1;
            }
            continue;
        }
        out.push((t.value.clone(), t.pattern.clone()));
    }
    Some(out)
}

/// What the simple command `part` sets in the shell for the commands after it
/// (GRAFT-0190, review fix 387).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sets {
    /// Variables, name and value (quotes removed, expansions kept as text):
    /// `x=1`, `export x=1`, `local x=1`, `declare -x x=1`, `readonly x=1`.
    Vars(Vec<(String, String)>),
    /// The positional parameters `$1`…: `set -- a b`, `set a b`.
    Positional(Vec<String>),
}

/// [`Sets`] for `part`, or `None` when it sets nothing for later commands (a
/// prefix assignment `X=1 cmd` only reaches `cmd`).
pub(super) fn shell_sets(part: &str) -> Option<Sets> {
    let toks = tokens(part)?;
    let first = toks.first()?;
    let pair = |t: &Token| {
        let (name, value) = t.value.split_once('=')?;
        is_assignment(&t.value).then(|| (name.to_string(), value.to_string()))
    };
    if toks.iter().all(|t| is_assignment(&t.value)) {
        return Some(Sets::Vars(toks.iter().filter_map(pair).collect()));
    }
    match first.value.as_str() {
        "export" | "local" | "declare" | "typeset" | "readonly" => {
            let vars: Vec<_> = toks[1..].iter().filter_map(pair).collect();
            (!vars.is_empty()).then_some(Sets::Vars(vars))
        }
        "set" => {
            let rest = &toks[1..];
            let from = match rest.iter().position(|t| t.value == "--") {
                Some(k) => k + 1,
                None if rest.first().is_some_and(|t| !t.value.starts_with(['-', '+'])) => 0,
                None => return None,
            };
            Some(Sets::Positional(rest[from..].iter().map(|t| t.value.clone()).collect()))
        }
        _ => None,
    }
}

/// The assignments before the command word of `part` (`x=1 y=2 cmd`), quotes
/// removed: they persist when the command is a special builtin (review fix
/// 441).
pub(super) fn prefix_assignments(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let c = command_word(part, &toks);
    toks[..c].iter().filter(|t| is_assignment(&t.value)).map(|t| t.value.clone()).collect()
}

/// The words of `part`, quotes removed, when each is an assignment or an
/// append (`x=1 y+=/..`), which persist like `x=1` alone; `None` otherwise
/// (review fix 403).
pub(super) fn assignment_words(part: &str) -> Option<Vec<String>> {
    let toks = tokens(part)?;
    let assigns = |t: &Token| {
        t.value.split_once('=').is_some_and(|(name, _)| is_assignment(&format!("{}=", name.trim_end_matches('+'))))
    };
    (!toks.is_empty() && toks.iter().all(assigns)).then(|| toks.into_iter().map(|t| t.value).collect())
}

/// The value [`assignment_texts`] gives a variable set by a form other than
/// an assignment word (`read HOME`, `printf -v HOME`, `for HOME in …`): only
/// known when it runs.
pub(super) const SET_AT_RUNTIME: &str = "${OXGRAFT_SET}";

/// The name [`assignment_texts`] gives a variable whose name is only known
/// when it runs (`read "$v"`, `printf -v "$n"`, a nameref with no target
/// yet, `declare -n r; r=HOME`): it may be any variable.
pub(super) const ANY_NAME: &str = "${OXGRAFT_NAME}";

/// One variable `part` sets, as [`assignment_texts`] reads it.
pub(super) struct AssignmentText {
    /// `NAME=VALUE` with quotes removed (`VALUE` [`SET_AT_RUNTIME`] when it
    /// is only known when it runs, `NAME` [`ANY_NAME`] when the name is).
    pub value: String,
    /// The word as written (the whole part for a form other than an
    /// assignment word).
    pub raw: String,
    /// It applies only to the command it prefixes, and goes with it: a
    /// prefix (`HOME=/x cargo test`) of a command word written out that is
    /// not a special builtin or declaration (whose prefixes persist in
    /// `sh`), or an `env` word (`env HOME=/x cargo test`). Every other form
    /// (a lone assignment, `export`, `declare`, `read`, an argument) persists
    /// for the rest of the line.
    pub scoped: bool,
}

/// Command words whose prefix assignments persist in the shell (POSIX
/// special builtins, which `sh` keeps them for, and the declaration
/// builtins), or that run in it.
const PERSISTING: &[&str] = &[
    ":", ".", "source", "break", "continue", "eval", "exec", "exit", "export", "readonly", "return", "set", "shift",
    "times", "trap", "unset", "local", "declare", "typeset", "builtin", "command",
];

/// The variables `part` sets (GRAFT-0215, review fixes, iterations 875 and
/// 888): every word that reads as an assignment once quotes are removed (a
/// prefix, an `export`, `declare` or `env` word, or any argument), also an
/// append (`HOME+=/x`) or an array element (`HOME[0]=/x`, which sets the
/// scalar), each `(value, raw)` its text with quotes removed and as written;
/// and the forms that set one without an assignment word, with a value
/// [`SET_AT_RUNTIME`]: `read [-a] NAME…`, `printf -v NAME`, `mapfile` and
/// `readarray NAME`, `getopts OPTS NAME`, `for`/`select NAME in …`, a
/// nameref (`declare`/`local`/`typeset -n r=NAME`, which a later `r=…`
/// sets), `${NAME:=v}`/`${NAME=v}`, also behind `builtin`, `command` and
/// `eval`. A name only known when it runs is [`ANY_NAME`].
pub(super) fn assignment_texts(part: &str) -> Vec<AssignmentText> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    // `do HOME=/x cargo test`, `if HOME=/x make; then`: a prefix after a
    // reserved word.
    let reserved = toks
        .iter()
        .take_while(|t| {
            matches!(t.value.as_str(), "do" | "then" | "else" | "elif" | "if" | "while" | "until" | "!" | "time")
        })
        .count();
    let c = reserved + command_word(part, &toks[reserved..]);
    let word = toks.get(c).filter(|t| !t.dynamic()).map(|t| t.value.as_str());
    let prefix_scoped = word.is_some_and(|w| !PERSISTING.contains(&w));
    // `env -i HOME=/x cmd`: env's assignments, up to its command.
    let env_end = (word == Some("env")).then(|| {
        let mut k = c + 1;
        while toks.get(k).is_some_and(|t| t.value.starts_with('-') || assigned(&t.value).is_some()) {
            k += 1;
        }
        k
    });
    let mut out = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let Some((name, value)) = assigned(&t.value) else { continue };
        let scoped = (k >= reserved && k < c && prefix_scoped) || env_end.is_some_and(|end| k > c && k < end);
        let raw = part.get(t.start..t.end).unwrap_or_default();
        let raw = match raw.split_once('=') {
            Some((_, r)) => format!("{name}={r}"),
            None => raw.to_string(),
        };
        out.push(AssignmentText { value: format!("{name}={value}"), raw, scoped });
    }
    let runtime =
        |name: &str| AssignmentText { value: format!("{name}={SET_AT_RUNTIME}"), raw: part.to_string(), scoped: false };
    for name in set_names(&toks[c.min(toks.len())..], 0) {
        out.push(runtime(&name));
    }
    // `exec {HOME}>f`, `: {HOME}<f`: bash puts the fd it opens in `HOME`
    // (review fix, iteration 899).
    for t in &toks {
        let raw = part.get(t.start..t.end).unwrap_or_default();
        if raw.starts_with('{')
            && redirection_op(raw) > 0
            && let Some((name, _)) = raw[1..].split_once('}')
            && is_assignment(&format!("{name}="))
        {
            out.push(runtime(name));
        }
    }
    // `: ${XDG_CONFIG_HOME:=/x}`: assigns when unset or empty.
    let mut rest = part;
    while let Some(at) = rest.find("${") {
        rest = &rest[at + 2..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        if end > 0 && (rest[end..].starts_with(":=") || rest[end..].starts_with('=')) {
            out.push(runtime(&rest[..end]));
        }
    }
    out
}

/// The name and value of an assignment word, an append (`NAME+=v`) or an
/// array element (`NAME[i]=v`, `NAME[i]+=v`), the element's index dropped.
fn assigned(word: &str) -> Option<(&str, &str)> {
    let (left, value) = word.split_once('=')?;
    let left = left.strip_suffix('+').unwrap_or(left);
    let name = match left.split_once('[') {
        Some((name, index)) if index.ends_with(']') => name,
        Some(_) => return None,
        None => left,
    };
    is_assignment(&format!("{name}=")).then_some((name, value))
}

/// The variables the command `toks` (from its command word) sets without
/// an assignment word: see [`assignment_texts`]. `depth`: `eval`s followed.
fn set_names(toks: &[Token], depth: usize) -> Vec<String> {
    let mut k = 0;
    while toks.get(k).is_some_and(|t| matches!(t.value.as_str(), "builtin" | "command" | "-p" | "--")) {
        k += 1;
    }
    let Some(word) = toks.get(k) else { return Vec::new() };
    let args = &toks[k + 1..];
    let name = |t: &Token| -> Option<String> {
        if t.dynamic() {
            return Some(ANY_NAME.to_string());
        }
        let n = t.value.split_once('[').map_or(t.value.as_str(), |(n, _)| n);
        is_assignment(&format!("{n}=")).then(|| n.to_string())
    };
    // Options as `read`, `mapfile` and `printf` take them: `valued` letters
    // take a value (attached or the next word), and those in `targets` name
    // a variable; every operand is a target when `operands`.
    let read_like = |valued: &str, targets: &str, operands: bool| -> Vec<String> {
        let mut out = Vec::new();
        let mut j = 0;
        let mut options = true;
        while let Some(t) = args.get(j) {
            j += 1;
            let v = t.value.as_str();
            if options && v == "--" {
                options = false;
            } else if options && v.len() > 1 && v.starts_with('-') && !t.dynamic() {
                for (at, letter) in v.char_indices().skip(1) {
                    if !valued.contains(letter) {
                        continue;
                    }
                    let attached = &v[at + letter.len_utf8()..];
                    let value = if attached.is_empty() {
                        j += 1;
                        args.get(j - 1).and_then(name_of(targets.contains(letter)))
                    } else if targets.contains(letter) {
                        name_of(true)(&Token {
                            value: attached.to_string(),
                            pattern: attached.to_string(),
                            ..t.clone()
                        })
                    } else {
                        None
                    };
                    out.extend(value);
                    break;
                }
            } else {
                options = false;
                if operands {
                    out.extend(name(t));
                }
            }
        }
        out
    };
    // `((HOME++))`, `$((HOME-=1))` (read as a command word `HOME++`), `let
    // HOME++`: arithmetic.
    if let Some(target) = arithmetic_target(&word.value) {
        return vec![target.to_string()];
    }
    match word.value.as_str() {
        "let" => args.iter().filter_map(|t| arithmetic_target(&t.value)).map(str::to_string).collect(),
        "read" => read_like("adinNptu", "a", true),
        "printf" => read_like("v", "v", false),
        // `wait -p HOME` (bash 5.1): the id of the job that ended (review
        // fix, iteration 899).
        "wait" => read_like("p", "p", false),
        // `coproc HOME { …; }`: the array `HOME` (and `HOME_PID`) holds the
        // pipe's fds, `$HOME` the first (review fix, iteration 899). A name
        // the group split off (`coproc HOME`) counts too.
        "coproc" => match (args.first(), args.get(1)) {
            (Some(n), next)
                if !n.value.starts_with(['{', '('])
                    && !KEYWORDS.contains(&n.value.as_str())
                    && next.is_none_or(|t| {
                        KEYWORDS.contains(&t.value.as_str())
                            || t.value.starts_with(['{', '('])
                            || matches!(t.value.as_str(), "for" | "case" | "select" | "[[")
                    }) =>
            {
                name(n).into_iter().collect()
            }
            _ => Vec::new(),
        },
        "mapfile" | "readarray" => read_like("dnOsuCc", "", true),
        "getopts" => args.get(1).and_then(name).into_iter().collect(),
        "for" | "select" => args.first().filter(|t| !t.value.starts_with('(')).and_then(name).into_iter().collect(),
        "declare" | "typeset" | "local" => {
            let nameref = args.iter().take_while(|t| t.value.starts_with('-')).any(|t| t.value.contains('n'));
            if !nameref {
                return Vec::new();
            }
            args.iter()
                .filter(|t| !t.value.starts_with('-'))
                .filter_map(|t| match t.value.split_once('=') {
                    // `declare -n r=HOME`: `r=…` sets HOME.
                    Some((_, target)) => {
                        name(&Token { value: target.to_string(), pattern: t.pattern.clone(), ..t.clone() })
                    }
                    // `declare -n r; r=HOME; r=/x`: any variable.
                    None => Some(ANY_NAME.to_string()),
                })
                .collect()
        }
        "eval" if depth < 4 => {
            let text = args.iter().map(|t| t.value.as_str()).collect::<Vec<_>>().join(" ");
            let Some(inner) = tokens(&text) else { return vec![ANY_NAME.to_string()] };
            // `eval "export HOME=/x"`: its assignment words count too.
            let mut out: Vec<String> =
                inner.iter().filter_map(|t| assigned(&t.value)).map(|(n, _)| n.to_string()).collect();
            let c = command_word(&text, &inner);
            out.extend(set_names(&inner[c.min(inner.len())..], depth + 1));
            out
        }
        _ => Vec::new(),
    }
}

/// The variable an arithmetic word changes other than with a plain
/// assignment (which [`assigned`] reads): `NAME++`, `--NAME`, `NAME-=1`,
/// `NAME<<=2` …
fn arithmetic_target(word: &str) -> Option<&str> {
    let (stepped, body) = match word.strip_prefix("++").or_else(|| word.strip_prefix("--")) {
        Some(body) => (true, body),
        None => (false, word),
    };
    let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(body.len());
    let (name, rest) = body.split_at(end);
    let op = rest.trim_start();
    let changes = stepped
        || op.starts_with("++")
        || op.starts_with("--")
        || ["-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<=", ">>="].iter().any(|o| op.starts_with(o));
    (changes && is_assignment(&format!("{name}="))).then_some(name)
}

/// Reads an option's value as a variable name when `target`.
fn name_of(target: bool) -> impl Fn(&Token) -> Option<String> {
    move |t: &Token| {
        if !target {
            return None;
        }
        if t.dynamic() {
            return Some(ANY_NAME.to_string());
        }
        let n = t.value.split_once('[').map_or(t.value.as_str(), |(n, _)| n);
        is_assignment(&format!("{n}=")).then(|| n.to_string())
    }
}

/// The values of the words of `part` that were quoted or are assignments
/// (`x='rm -r ~'`, `<<< 'rm -r ~'`), or the whole part when a quote is left
/// open: where a command held as text may hide (review fix 387).
pub(super) fn text_words(part: &str) -> Vec<String> {
    match tokens(part) {
        Some(toks) => toks.into_iter().filter(|t| t.quoted || is_assignment(&t.value)).map(|t| t.value).collect(),
        None => vec![part.to_string()],
    }
}

/// The files the output redirections of `part` write (`> f`, `>>f`, `&> f`,
/// `2>f`, `>| f`; not `>&2` or a process substitution), each as a word:
/// its value and [`Token::pattern`] (review fix C2, iteration 538).
pub(super) fn output_targets(part: &str) -> Vec<(String, String)> {
    if !part.contains('>') {
        return Vec::new();
    }
    let Some(toks) = tokens(part) else { return Vec::new() };
    let mut out = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let raw = &part[t.start..t.end];
        let n = redirection_op(raw);
        if n == 0 || !raw[..n].contains('>') || raw[..n].ends_with(">&") || raw[..n].starts_with('<') {
            continue;
        }
        if n < raw.len() {
            out.push((t.value.get(n..).unwrap_or_default().to_string(), t.pattern.chars().skip(n).collect()));
        } else if let Some(next) = toks.get(k + 1) {
            out.push((next.value.clone(), next.pattern.clone()));
        }
    }
    out
}

/// The texts the here-strings of `part` feed to its stdin (`<<< 'rm -r ~'`,
/// `<<<x`), quotes removed (review fix 388).
pub(super) fn here_strings(part: &str) -> Vec<String> {
    let Some(toks) = tokens(part) else { return Vec::new() };
    let mut out = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        let raw = &part[t.start..t.end];
        let n = redirection_op(raw);
        if n == 0 || !raw[..n].ends_with("<<<") {
            continue;
        }
        if n < raw.len() {
            out.push(t.value[n..].to_string());
        } else if let Some(next) = toks.get(k + 1) {
            out.push(next.value.clone());
        }
    }
    out
}

/// Whether [`unwrap`] reads `name` as a command that runs another command.
fn is_wrapper(name: &str) -> bool {
    PREFIXES.iter().any(|(n, _, _)| *n == name)
        || SHELLS.contains(&name)
        || [
            "env",
            "eval",
            "trap",
            "busybox",
            "toybox",
            "coproc",
            "flock",
            "script",
            "su",
            "cmd",
            "pwsh",
            "powershell",
            "find",
            "parallel",
            "runuser",
            "firejail",
        ]
        .contains(&name)
}

/// `find … -exec CMD … ;` (also `+`, `-execdir`, `-ok`, `-okdir`): each command
/// runs once per file found (review fix 283). Every one is part of the payload,
/// a line each, with `{}` as any text (a found file or a starting point); a
/// command that is itself a found file (`-exec {} \;`) is opaque.
fn unwrap_find(part: &str, toks: &[Token]) -> Unwrapped {
    let mut lines = Vec::new();
    let mut i = 1;
    while let Some(t) = toks.get(i) {
        i += 1;
        if !matches!(t.value.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
            continue;
        }
        let from = i;
        while toks.get(i).is_some_and(|t| t.value != ";" && t.value != "+") {
            i += 1;
        }
        let Some(first) = toks.get(from).filter(|_| i > from) else { return Unwrapped::Opaque };
        if first.value.contains("{}") {
            return Unwrapped::Opaque;
        }
        let last = &toks[i - 1];
        let line = if i - from == 1 { first.value.clone() } else { part[first.start..last.end].to_string() };
        // `{}` is each file found, the starting points included
        // (`find push -maxdepth 0 -exec git {} \;` runs `git push`): any text
        // (review fix 298).
        lines.push(line.replace("{}", &ANY.to_string()));
        i += 1;
    }
    if lines.is_empty() { Unwrapped::Plain } else { Unwrapped::Payload(lines.join("\n")) }
}

/// GNU `parallel CMD ::: ARGS…`: each argument is appended to the command (or
/// put in place of `{}`) and the line run by a shell; with no command, each
/// argument is a command line (review fix 283). Arguments from files or stdin
/// (`::::`, no `:::`) are only known when it runs: with no command that is
/// opaque, otherwise each is any text; so is every replacement string other
/// than a plain `{}` (`{1}`, `{.}` …), and `-I STR` is opaque (review fix 298).
fn unwrap_parallel(toks: &[Token]) -> Unwrapped {
    const PARALLEL: Spec = Spec {
        value: "jdIaSnNEsLlx",
        optional: "",
        flags: "0kqvtugurmXZ",
        long_value: &[
            "jobs",
            "delimiter",
            "arg-file",
            "colsep",
            "halt",
            "max-args",
            "sshlogin",
            "timeout",
            "retries",
            "joblog",
            "results",
            "tagstring",
            "load",
            "memfree",
            "delay",
            "workdir",
            "env",
            "basefile",
            "return",
        ],
        long_flags: &[
            "null",
            "keep-order",
            "quote",
            "verbose",
            "tag",
            "ungroup",
            "group",
            "line-buffer",
            "bar",
            "progress",
            "eta",
            "dry-run",
            "will-cite",
            "no-notice",
            "xargs",
            "halt-on-error",
            "linebuffer",
            "lb",
            "keep-order",
            "files",
            "help",
            "version",
        ],
    };
    let Some((i, seen)) = parse_options(toks, 1, &PARALLEL) else {
        return Unwrapped::Opaque;
    };
    // `-I STR` names its own replacement string.
    if saw(&seen, &["a", "arg-file", "I"]) {
        return Unwrapped::Opaque;
    }
    let words: Vec<&str> = toks[i..].iter().map(|t| t.value.as_str()).collect();
    let sep = words.iter().position(|w| w.starts_with(":::"));
    let command = words[..sep.unwrap_or(words.len())].join(" ");
    // Arguments from stdin or files are only known when it runs: each is any
    // text, put in place of the replacement strings or appended
    // (`echo push | parallel git`, review fix 298).
    let unknown = || match replaced(&command) {
        _ if command.is_empty() => Unwrapped::Opaque,
        Some(line) => Unwrapped::Script(line),
        None => Unwrapped::Script(format!("{command} {ANY}")),
    };
    let Some(sep) = sep else { return unknown() };
    if words[sep..].iter().any(|w| w.starts_with("::::")) {
        return unknown();
    }
    // `{1}`, `{.}`, `{/}` … stand for parts of an argument (`git p{.} ::: ush.x`
    // is `git push`), so the command is checked with any text there and no
    // argument appended (review fix 298).
    if let Some(line) = replaced(&command).filter(|line| *line != command.replace("{}", &ANY.to_string())) {
        return Unwrapped::Script(line);
    }
    let args: Vec<&str> = words[sep..].iter().copied().filter(|w| !w.starts_with(":::")).collect();
    let mut lines: Vec<String> = Vec::new();
    for arg in &args {
        lines.push(if command.is_empty() {
            arg.to_string()
        } else if command.contains("{}") {
            command.replace("{}", arg)
        } else {
            format!("{command} {arg}")
        });
    }
    // With several `:::` groups, each line takes one argument of every group.
    if !command.is_empty() && !command.contains("{}") && words[sep + 1..].iter().any(|w| w.starts_with(":::")) {
        lines.push(format!("{command} {}", args.join(" ")));
    }
    if lines.is_empty() { Unwrapped::Opaque } else { Unwrapped::Script(lines.join("\n")) }
}

/// `command` with every GNU parallel replacement string (`{}`, `{1}`, `{.}`,
/// `{/}`, `{//}`, `{/.}`, `{#}`, `{%}`, `{2.}`, `{-1}`, `{+/}`, `{=perl=}` …)
/// read as any text ([`ANY`]), or `None` when it has none (review fix 298).
fn replaced(command: &str) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut rest = command;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = if let Some(perl) = after.strip_prefix('=') {
            perl.find("=}").map(|e| e + 3)
        } else {
            after
                .find('}')
                .filter(|&e| after[..e].chars().all(|c| c.is_ascii_digit() || "./#%+-".contains(c)))
                .map(|e| e + 1)
        };
        match close {
            Some(len) => {
                out.push(ANY);
                found = true;
                rest = &after[len..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    found.then_some(out)
}

/// `runuser -u USER CMD…` runs a command; otherwise it is `su`-like (`-c CMD`).
fn unwrap_runuser(part: &str, toks: &[Token]) -> Unwrapped {
    const RUNUSER: Spec = Spec {
        value: "ugGcCsw",
        optional: "",
        flags: "lmpPf",
        long_value: &["user", "group", "supp-group", "command", "session-command", "shell", "whitelist-environment"],
        long_flags: &["login", "preserve-environment", "pty", "fast", "help", "version"],
    };
    let by_user = toks.iter().any(|t| t.value == "-u" || t.value == "--user" || t.value.starts_with("--user="));
    if !by_user {
        return code_options(toks, &["c", "C"], &["command", "session-command"]);
    }
    let Some((i, seen)) = parse_options(toks, 1, &RUNUSER) else {
        return Unwrapped::Opaque;
    };
    if let Some((_, Some(cmd))) =
        seen.iter().find(|(n, _)| ["c", "C", "command", "session-command"].contains(&n.as_str()))
    {
        return Unwrapped::Script(cmd.clone());
    }
    match rest(part, toks, i) {
        Unwrapped::Plain => Unwrapped::Opaque,
        run => run,
    }
}

/// `firejail [--option[=value]]… CMD…`: its options are all one word; with no
/// command it starts a shell reading stdin.
fn unwrap_firejail(part: &str, toks: &[Token]) -> Unwrapped {
    let mut i = 1;
    while toks.get(i).is_some_and(|t| t.value.starts_with('-')) {
        i += 1;
        if toks.get(i - 1).is_some_and(|t| t.value == "--") {
            break;
        }
    }
    if toks.len() == 2 && matches!(toks[1].value.as_str(), "--help" | "--version" | "--list" | "--tree") {
        return Unwrapped::Plain;
    }
    match rest(part, toks, i) {
        Unwrapped::Plain => Unwrapped::Opaque,
        run => run,
    }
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

fn unwrap_env(part: &str, toks: &[Token], chain: &mut usize) -> Unwrapped {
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
    // `env X=1 cmd` runs `X=1 cmd`: the assignments stay with the command
    // (review fix C5, iteration 539: `env GIT_WORK_TREE=~ git clean -fd`).
    let assignments = toks.iter().skip(i).take_while(|t| is_assignment(&t.value)).count();
    if assignments > 0 {
        if toks.get(i + assignments).is_none() {
            return Unwrapped::Plain;
        }
        // The chain after them is read in the same pass, the assignments
        // kept with its command (review fix P3, iteration 552).
        let mut assigns = vec![(toks[i].start, toks[i + assignments - 1].end)];
        let end = chain_end(toks, i + assignments, chain, &mut assigns);
        return rest_assigned(part, toks, end, &assigns);
    }
    let mut assigns = Vec::new();
    if seen.is_empty() {
        i = chain_end(toks, i, chain, &mut assigns);
    }
    rest_assigned(part, toks, i, &assigns)
}

/// [`rest`] from token `i`, after the assignments at the source ranges
/// `assigns` (an `env` gives them to its command): `X=1 Y=2 cmd …`.
fn rest_assigned(part: &str, toks: &[Token], i: usize, assigns: &[(usize, usize)]) -> Unwrapped {
    match toks.get(i) {
        Some(t) if !assigns.is_empty() => {
            let mut out: String = assigns.iter().map(|&(from, to)| format!("{} ", &part[from..to])).collect();
            out.push_str(&part[t.start..]);
            Unwrapped::Payload(out)
        }
        _ => rest(part, toks, i),
    }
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
    match shell_script(toks) {
        Ok((_, script)) => Unwrapped::Payload(script),
        Err(other) => other,
    }
}

/// The script of `sh -c SCRIPT ARGS…` and the index of its word (`ARGS`
/// follow it), or what [`unwrap`] reads the shell as when it has none.
fn shell_script(toks: &[Token]) -> Result<(usize, String), Unwrapped> {
    let mut i = 1;
    let mut command = false;
    while let Some(t) = toks.get(i) {
        let v = t.value.as_str();
        if v == "--" || v == "-" {
            i += 1;
            break;
        }
        if let Some(cmd) = v.strip_prefix("--command=") {
            return Ok((i, cmd.to_string()));
        }
        if matches!(v, "--version" | "--help") && toks.len() == 2 {
            return Err(Unwrapped::Plain);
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
        return Err(Unwrapped::Opaque);
    }
    match toks.get(i) {
        Some(t) => Ok((i, t.value.clone())),
        None => Err(Unwrapped::Opaque),
    }
}

/// The words after the script of a `sh -c SCRIPT ARGS…` part, `$0` first
/// (review fix 396), or `None` when `part` is no such shell call.
pub(super) fn shell_script_args(part: &str) -> Option<Vec<String>> {
    let toks = command_tokens(part)?;
    let c = command_word(part, &toks);
    let name = program(&toks.get(c)?.value);
    if !SHELLS.contains(&name.as_str()) || name == "fish" {
        return None;
    }
    let (i, _) = shell_script(&toks[c..]).ok()?;
    Some(toks[c + i + 1..].iter().map(|t| t.value.clone()).collect())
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
    fn zsh_lines_see_through_precommand_modifiers() {
        // SPEC-0006 AC441 (iteration 945)
        for (cmd, want) in [
            ("noglob git push", payload("git push")),
            ("nocorrect git push 2>/dev/null", payload("git push 2>/dev/null")),
            ("- git push", payload("git push")),
            ("=git push", payload("git push")),
            ("emulate sh -c 'git push'", script("git push")),
            ("emulate -LR -o extendedglob zsh -c 'git push'", script("git push")),
            ("emulate -c 'git push' x", Unwrapped::Opaque),
            ("emulate -Lc 'git push'", Unwrapped::Opaque),
            ("emulate sh", Unwrapped::Opaque),
            ("setopt rc_quotes", Unwrapped::Opaque),
            ("unsetopt short_loops", Unwrapped::Opaque),
            ("'=git' push", Unwrapped::Opaque),
            ("emulate", Unwrapped::Plain),
            ("setopt", Unwrapped::Plain),
            ("git push", Unwrapped::Plain),
            ("timeout 5 noglob git push", payload("noglob git push")),
        ] {
            assert_eq!(unwrap_in(cmd, true), want, "{cmd}");
        }
        // Other shells run these words as commands of their own.
        for cmd in ["noglob git push", "=git push", "emulate sh -c 'git push'", "setopt x"] {
            assert_eq!(unwrap_in(cmd, false), Unwrapped::Plain, "{cmd}");
        }
        assert_eq!(runs_zsh("sudo zsh -c x"), None);
        assert_eq!(runs_zsh("X=1 /bin/zsh -c x"), Some(true));
        assert_eq!(runs_zsh("bash -c x"), Some(false));
        assert_eq!(runs_zsh("git push"), None);
    }

    #[test]
    fn unwraps_payloads() {
        // GRAFT-0117
        for (cmd, want) in [
            ("timeout 60 git push", payload("git push")),
            ("timeout -s KILL 60 git push", payload("git push")),
            ("env X=1 git push", payload("X=1 git push")),
            ("env -i -u HOME X=1 git push", payload("X=1 git push")),
            ("env -S 'git push'", payload("git push")),
            ("X=1 Y=2 git push", payload("git push")),
            ("nice -n 5 git push", payload("git push")),
            ("stdbuf -o L git push", payload("git push")),
            ("sudo -u bob git push", payload("git push")),
            ("xargs -I {} git push {}", payload("git push \0")),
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
            // SPEC-0006 AC92 (review fix 283)
            ("find . -exec git push \\;", payload("git push")),
            ("find . -execdir wc -l {} + -ok git push ';'", payload("wc -l \0\ngit push")),
            // SPEC-0006 AC111 (review fix 298)
            ("find push -exec git {} \\;", payload("git \0")),
            ("parallel git {1} ::: push", script("git \0")),
            ("parallel 'git p{.}' ::: ush.x", script("git p\0")),
            ("parallel 'git {= s/x// =}' ::: pushx", script("git \0")),
            ("parallel 'echo {a,b}' ::: x", script("echo {a,b} x")),
            ("parallel git", script("git \0")),
            ("parallel -I XX git XX ::: push", Unwrapped::Opaque),
            ("find . -exec {} \\;", Unwrapped::Opaque),
            ("find . -name x", Unwrapped::Plain),
            ("unshare -r git push", payload("git push")),
            ("unshare -r", Unwrapped::Opaque),
            ("nsenter -t 1 -m git push", payload("git push")),
            ("chroot --userspec=u:g / git push", payload("git push")),
            ("chroot /", Unwrapped::Opaque),
            ("strace -f -o /dev/null git push", payload("git push")),
            ("parallel git ::: push", script("git push")),
            ("parallel ::: 'git push' ls", script("git push\nls")),
            ("parallel -j2 'git {}' ::: push", script("git push")),
            ("parallel", Unwrapped::Opaque),
            ("parallel :::: cmds.txt", Unwrapped::Opaque),
            ("runuser -u u git push", payload("git push")),
            ("runuser -l u -c 'git push'", script("git push")),
            ("firejail --net=none git push", payload("git push")),
            ("firejail", Unwrapped::Opaque),
        ] {
            assert_eq!(unwrap(cmd), want, "{cmd}");
        }
        // SPEC-0006 AC90, AC91, AC93, AC94 (review fixes 283, 284)
        assert_eq!(respellings("git -C . 2>/dev/null push"), ["git -C . push"]);
        assert_eq!(respellings("git <<< x push"), ["git push"]);
        assert_eq!(respellings("X=1 /usr/lib/git-core/git-push o"), ["X=1 git push o"]);
        assert!(respellings("git push").is_empty());
        // SPEC-0006 AC114 (review fix 301)
        assert!(respellings("git-push-helper status").is_empty());
        assert_eq!(respellings("git-cherry-pick x"), ["git cherry-pick x"]);
        assert_eq!(respellings("git-lfs push"), ["git lfs push"]);
        assert_eq!(git_exports("export GIT_SSH_COMMAND='git push' PATH=x"), ["GIT_SSH_COMMAND='git push'"]);
        assert_eq!(git_exports("GIT_PAGER=less"), ["GIT_PAGER=less"]);
        assert_eq!(git_exports("declare -gx GIT_CONFIG_COUNT=1"), ["GIT_CONFIG_COUNT=1"]);
        assert!(git_exports("declare GIT_PAGER=x").is_empty() && git_exports("GIT_PAGER=x git log").is_empty());
        // SPEC-0006 AC112 (review fix 299)
        let known = ["GIT_PAGER=less".to_string()];
        for part in
            ["printf -v GIT_PAGER x", "read GIT_SSH", "export GIT_SSH_COMMAND", "declare -n r=$n", "export \"$N\""]
        {
            assert!(git_env_unknown(part, &known), "{part}");
        }
        for part in ["export GIT_PAGER", "export GIT_PAGER=x", "read line", "export PATH=$PATH:/x", "git status"] {
            assert!(!git_env_unknown(part, &known), "{part}");
        }
        assert!(git_env_unknown("read GIT_PAGER", &known));
        assert_eq!(path_words("cat -n '.env' --file=a.txt"), ["cat", ".env", "a.txt"]);
        assert_eq!(path_words("git commit -m 'x .env' --grep=.env -- .env"), ["git", "commit", ".env"]);
        assert_eq!(path_words("grep -r '.env' src"), ["grep", "src"]);
        assert!(path_words("echo .env").is_empty());
    }

    #[test]
    fn option_clusters_are_read_letter_by_letter() {
        // Review fix 207 (GRAFT-0117)
        for (cmd, want) in [
            ("env -iu HOME git push", payload("git push")),
            ("env -iS 'git push'", payload("git push")),
            ("xargs -0n 1 git push", payload("git push \0")),
            ("xargs -0n1 git push", payload("git push \0")),
            ("xargs -i git push {}", payload("git push \0")),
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
    fn words_decode_ansi_c_quoting_and_mark_what_is_not_literal() {
        // Review fix 265, SPEC-0006 AC54.
        let words = |s: &str| tokens(s).unwrap().into_iter().map(|t| (t.value, t.pattern)).collect::<Vec<_>>();
        let a = ANY.to_string();
        let w = |v: &str, p: &str| (v.to_string(), p.replace('#', &a));
        assert_eq!(
            words("p$'\\x75'sh $'\\165\\t\\'\\cA' $\"q\""),
            vec![w("push", "push"), w("u\t'\u{1}", "u\t'\u{1}"), w("q", "q")]
        );
        assert_eq!(
            words("p${X}ush git${IFS}push \"$@\" a$b"),
            vec![w("p${X}ush", "p#ush"), w("git${IFS}push", "git#push"), w("$@", "#"), w("a$b", "a#")]
        );
        assert_eq!(
            words("{git,push} gi[t] g?t *.rs '*' \\* {} { x{1..3} ${a:-{b,c}}"),
            vec![
                w("{git,push}", "#"),
                w("gi[t]", "gi#"),
                w("g?t", "g#t"),
                w("*.rs", "#.rs"),
                w("*", "*"),
                w("*", "*"),
                w("{}", "{}"),
                w("{", "{"),
                w("x{1..3}", "x#"),
                w("${a:-{b,c}}", "#")
            ]
        );
        assert_eq!(words("$ a$ $%"), vec![w("$", "$"), w("a$", "a$"), w("$%", "$%")], "a lone `$` is literal");
        assert!(tokens("git $'push").is_none(), "an open `$'` fails the parse");
    }

    #[test]
    fn splits_outside_quotes_only() {
        assert_eq!(split_quoted("a 'b;c' && d | e"), vec!["a 'b;c'", "d", "e"]);
        assert_eq!(split_quoted("bash -c \"x; y\"; z"), vec!["bash -c \"x; y\"", "z"]);
        // Review fix 206: a lone `&` separates; redirections and quoted `&` don't.
        assert_eq!(split_quoted("true & git push &"), vec!["true", "git push"]);
        assert_eq!(split_quoted("a 2>&1 && b &> f |& c <&3 'x & y'"), vec!["a 2>&1", "b &> f", "c <&3 'x & y'"]);
        // Review fix 265: `\'` doesn't end a `$'…'` string; it does end `'…'`.
        assert_eq!(split_quoted("echo $'a\\'; b'; c"), vec!["echo $'a\\'; b'", "c"]);
        assert_eq!(split_quoted("echo 'a\\'; c"), vec!["echo 'a\\'", "c"]);
        assert_eq!(split_quoted("echo \\$'a\\'; c'"), vec!["echo \\$'a\\'", "c'"]);
    }
}

//! Destructive commands judged by what they target (GRAFT-0190, clean-room from
//! the documented behaviour of jcode's shell-risk classifier: "classify by blast
//! radius, not by command name"). The word rails of GRAFT-0042 catch `rm -rf`;
//! this catches the commands that destroy data without that spelling.
//!
//! The rule, per simple command (behind wrappers, in `sh -c` payloads, in
//! `find -exec`):
//!
//! - a destructive verb (`rm`, `unlink`, `shred`, `truncate`, `dd of=`,
//!   `find … -delete`, `find … -exec rm`) is a rail when one of its targets is
//!   **outside the workspace**: under home (`~`), absolute (other than a named
//!   path under `/tmp` or `/var/tmp`), a drive path, a `..` that climbs out, a
//!   `$HOME`, or any relative path after a `cd` out of the workspace (or to a
//!   path only known when it runs);
//! - a recursive one (`rm -r`, `shred`/`truncate` of many, `find` from the
//!   workspace root with no name test before its first action and no `!`,
//!   `-not`, `-o`, `-or` or `,` (review fix 375), `chmod -R`, `chown -R`,
//!   `chgrp -R`) is
//!   also a rail on the **whole workspace** (`.`, `a/..`) or a **broad glob**
//!   (`*`, `.*`, `[a-z]*`, `a*`: a glob whose first component has no literal
//!   run of two characters outside `[…]` and `{x..y}`) or a path
//!   only known when it runs (`"$DIR"`; a single file `rm -f "$TMP"` is not);
//! - `git clean` with `-x`/`-X` (ignored files: local config, secrets) or a
//!   path or `-C` outside the workspace is a rail unless it is a dry run (`-n`).
//!
//! A command or process substitution (`$(…)`, `` `…` ``, `<(…)`) is a word
//! only known when it runs, or outside when its own text names a path outside
//! (`$(echo ~)`); its commands are judged on their own (review fix 373).
//! Behind `xargs` or `parallel` the words read from stdin are targets nothing
//! places, so every destructive verb there is a rail, even `rm` of single
//! files (`find . -name '*.o' | xargs rm` asks once; review fix 374).
//! A command word only known when it runs (`${RM:-rm} -r ~`) is a rail on
//! home, the root, a `..` out or, with `-r`, anything but a named path inside;
//! `builtin cd` and `command cd` leave the workspace like `cd`; a script that
//! `find -exec` runs in a shell counts as its delete (review fix 377).
//!
//! A named path inside the workspace (`rm -r target/`, `truncate -s 0 app.log`,
//! `git clean -fd`, `find build -name '*.o' -delete`) is left to the normal
//! rules. An absolute path counts as outside unless the policy was built for
//! the workspace (`OrderedRules::in_workspace`, [`super::shell_risk_in`]) and
//! the path lies under its root, where it is judged like the relative path it
//! names (`cd /abs/ws && rm notes.txt`; review fix 376). Without the root, a
//! false alarm costs one question.
//!
//! Variables and `set --` parameters set earlier on the line stand for their
//! values (`x='rm -r ~'; $x`, `f=~/.bashrc; rm "$f"`); a command only known
//! when it runs is a rail when text on the line names a destructive verb
//! (review fix 387). A shell, `source`, `eval` or `at` that runs code from a
//! pipe, here-string or substitution runs the `echo`/`printf` text feeding it,
//! or fails closed when that can't be read (review fix 388).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::history::{self, GitRails};
use super::signals;
use super::wrappers::{
    ANY, ANY_NAME, PRINTERS, SET_AT_RUNTIME, SHELLS, Sets, Unwrapped, assignment_texts, assignment_words, command_args,
    git_call, git_key_runs_programs, here_strings, prefix_assignments, program, shell_script_args, shell_sets,
    source_words, split_quoted, text_words, unwrap,
};

const DELETES: &str =
    "it deletes files outside the workspace (home, root, `..`, an absolute or unresolved path) or a whole tree";
const OVERWRITES: &str =
    "it overwrites or truncates files outside the workspace (home, root, `..`, an absolute or unresolved path)";
const PERMISSIONS: &str = "it changes permissions or owners recursively outside the workspace or across all of it";
const CLEAN_IGNORED: &str = "it deletes ignored files too (`git clean -x`), such as local settings and secrets";
const UNINSPECTABLE: &str = "it deletes or overwrites files and can't be inspected";
const TOO_DEEP: &str = "it nests scripts more than five deep (command substitutions, `sh -c`, `eval`) or wrappers \
     more than 32 deep, so what it runs can't be inspected";
const TOO_LARGE: &str = "it expands to more text than can be inspected (variables, brace lists or printed text)";
const ALIAS: &str = "it defines an alias, which changes what later commands run in ways that can't be inspected";
const RUNS: &str = "it runs a command named in an option (a preprocessor or pager), which can't be inspected";
const SUBSCRIPT: &str = "it hides a command in an array subscript, which arithmetic runs where it can't be inspected";
const FROM_INPUT: &str = "it runs a program named only by its input or an earlier command, on a line that names \
     paths outside the workspace, signallers or destructive verbs, so what it runs can't be inspected";
const RUNTIME_COMMAND: &str = "it runs a program whose name is only known when it runs (the output of a command \
     substitution, or a value built from one), so what it runs can't be inspected";
const GIT_CONFIG: &str = "it sets git configuration that runs programs (an alias, a pager, a hook or an included \
     file) where it can't be inspected";
const GENERATED: &str = "it pipes text it can't read (not a literal `echo` or `printf`) into a shell, which runs it \
     as a script";
const INTERPRETED: &str =
    "it runs interpreter code that starts other commands (`system`, `exec`, a pipe), which can't be inspected";
const SPLIT: &str =
    "it changes how words are split (`IFS`) and expands variables unquoted, so its commands can't be inspected";

/// How many levels of substitutions and scripts (`$(…)`, `sh -c`, `eval`)
/// the walk reads (review fix, iteration 513).
const MAX_LEVELS: usize = 5;

/// What one wrapper step adds to the walk's depth: wrappers (`timeout`,
/// `nice`, `env`, `nohup`, `xargs`, groups) are counted apart from
/// [`MAX_LEVELS`], in the depth's multiples of this (review fix M2,
/// iteration 532).
const WRAPPER: usize = 64;

/// How many wrapper steps the walk follows in all.
const MAX_WRAPPERS: usize = 32;

/// How many bytes of text the walk of one command line may generate in all
/// (variable expansions, brace and extglob alternatives, `echo`/`printf`
/// output fed to a shell), shared across its recursion; past it the line is a
/// rail (review fix 401: `rm ` + `{a,b}`×26 took 27 s).
const MAX_GENERATED: usize = 256 * 1024;

/// The longest value a variable or the positional parameters may hold to be
/// followed; a longer one is only known when it runs (review fix 401).
const MAX_VALUE: usize = 4 * 1024;

/// The most `echo`/`printf` output read as code fed to a shell (review fix
/// 401); more is a rail.
const MAX_PRINTED: usize = 64 * 1024;

/// Verbs whose mention in a part that can't be parsed is a rail on its own.
const VERBS: &[&str] = &["rm", "unlink", "shred", "truncate", "grm", "gnurm", "srm", "wipe", "rimraf", "del-cli"];

/// One word: its value with quotes removed and its pattern ([`ANY`] for an
/// expansion, glob or brace list).
type Word = (String, String);

/// Where a target lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// A named path inside the workspace (or under a temp directory).
    Inside,
    /// The workspace itself, or a broad glob in it.
    Whole,
    /// Outside the workspace.
    Outside,
    /// Only known when it runs (a variable other than `$HOME`, a substitution):
    /// a rail for recursive and tree-wide commands, not for a single file
    /// (`rm -f "$TMP"`).
    Unknown,
    /// Read from stdin by `xargs` or `parallel` (`find ~ | xargs rm`), or only
    /// known when it runs there: a rail for every destructive verb.
    Fed,
}

/// Why `command` destroys data by what it targets, or `None` (see the module
/// docs). `roots` are the workspace root, as [`workspace_roots`] gives it, where
/// the command runs: an absolute path under one is judged like the relative
/// path it names (review fix 376).
pub(super) fn target_risk(command: &str, roots: &[String]) -> Option<&'static str> {
    target_risk_with(command, roots, None)
}

/// [`target_risk`], with the git history and hook rails of GRAFT-0215 when
/// `git` is set ([`history`]).
pub(super) fn target_risk_with(command: &str, roots: &[String], git: Option<GitRails>) -> Option<&'static str> {
    // `HUSKY=0 git commit`, `export SKIP=lint; git commit` (GRAFT-0215).
    if git.is_some() && history::skip_env(command) {
        return Some(history::SKIPS_HOOKS);
    }
    // `GIT_TEMPLATE_DIR=DIR git clone URL` (review fix, iteration 868).
    if git.is_some() && history::template_env(command) {
        return Some(history::TEMPLATE);
    }
    let Settings { volatile, positional_volatile, set, values, bound } = settings(command);
    // The text as the shell joins words split by quotes (review fix 474);
    // only scanned again where it differs.
    let plain = unquoted(command);
    let quoted = plain.len() != command.len();
    let mut vars = Vars {
        volatile: Rc::new(volatile),
        positional_volatile,
        set: Rc::new(set),
        line_values: Rc::new(values),
        bound: Rc::new(bound),
        mentions: line_mentions_verb(command),
        line_verb: mentions_verb(command),
        git_mentions: git.is_some() && history::mentions(command),
        finds: captures_pids(command),
        pid_reads: only_pid_reads(command),
        mentions_git: mentions_git_dir(command),
        git_links: Rc::new(git_links(command)),
        git_elsewhere: git.is_some() && points_git_elsewhere(command),
        ifs_line: ifs_persists(command) || (quoted && ifs_persists(&plain)),
        ifs_unknown: builds_names(&plain),
        functions: Rc::new(
            functions(command).into_iter().chain(if quoted { functions(&plain) } else { HashSet::new() }).collect(),
        ),
        inert_line: only_inert_commands(command),
        reaches: line_reaches(command, roots),
        ..Vars::default()
    };
    let literal = literal_loop_names(command);
    vars.input_names = Rc::new(vars.bound.iter().filter(|n| !literal.contains(*n)).cloned().collect());
    // A line that keeps a finder's output and signals anything: the pids may
    // reach the signal through a copy, a function, `shift`, an array or a
    // generated script, which aren't followed (review fix 466: `for p in
    // $(pgrep node); do q=$p; kill $q; done`). One that only prints them
    // (`lsof -i :3000; kill $(cat server.pid)`) feeds nothing.
    if vars.finds && signals::mentions_sender(command) {
        return Some(signals::SIGNALS);
    }
    // A line that defines a function or runs `eval` and sends any signal:
    // the body may get its target through a copy, a loop or text the walk
    // doesn't follow (review fix 477: `f() { local a=$1; kill -9 $a; }; f
    // -1`, `eval 'f(''){ kill "$@"; }'; f -1`).
    let evals = command.split(|c: char| c.is_whitespace() || ";&|(){}'\"`".contains(c)).any(|w| w == "eval");
    if (!vars.functions.is_empty() || evals)
        && (signals::mentions_sender(command) || (quoted && signals::mentions_sender(&plain)))
    {
        return Some(signals::SIGNALS);
    }
    // `test -v 'a[$(rm -r ~)]'`, `X='a[$(…)]'; echo $((X))`: arithmetic runs
    // a substitution in an array subscript, even in quoted text or a value
    // (review fix 468).
    if subscript_runs_code(command) {
        return Some(SUBSCRIPT);
    }
    // `echo $((X=-1)); kill $X`, `let X=-1; kill $X`: a value arithmetic
    // sets isn't followed, so a signal on the same line may get it (review
    // fix 468).
    if arithmetic_assigns(command) && signals::mentions_sender(command) {
        return Some(signals::SIGNALS);
    }
    let budget = std::cell::Cell::new(MAX_GENERATED);
    // Where a loop or a function may run a delete written earlier on the
    // line again later, it may follow any command (review fix 470).
    let deletes = reorders(command, !vars.functions.is_empty()) && line_deletes(command);
    let saved = std::cell::RefCell::default();
    let git_aliases = git.map(|_| &saved);
    // A loop, a function, a `trap` or the background may run a git command
    // written earlier on the line after a later `HOME=/x` (GRAFT-0215, review
    // fix, iteration 888: `f() { git push; }; HOME=/x f`).
    let git_reorders = git.is_some()
        && reorders(command, !vars.functions.is_empty())
        && command.split(|c: char| c.is_whitespace() || ";&|(){}`$'\"".contains(c)).any(|w| program(w) == "git");
    // `declare -n R='A[@]'; git push origin "feature/$R"`: a nameref makes
    // a plain quoted `$R` a list (review fix, iteration 918).
    let git_nameref = git.is_some() && declares_nameref(command);
    let mut cx =
        Cx { roots, budget: Some(&budget), deletes, git, git_aliases, git_reorders, git_nameref, ..Cx::default() };
    walk(command, &mut cx, &mut vars, 0)
}

/// Whether `command` may declare a nameref (`declare -n`, `typeset -gn`,
/// `local -n`, `builtin declare -rn`): any `declare`, `typeset` or `local`
/// with a short option word holding `n` in the same command (review fix,
/// iteration 918). Over-matches rather than misses.
fn declares_nameref(command: &str) -> bool {
    command.split(|c: char| ";&|(){}\n`".contains(c)).any(|part| {
        let mut words = part.split(|c: char| c.is_whitespace() || "'\"".contains(c)).filter(|w| !w.is_empty());
        words.any(|w| matches!(program(w).as_str(), "declare" | "typeset" | "local"))
            && words.any(|w| w.starts_with(['-', '+']) && !w.starts_with("--") && w[1..].contains('n'))
    })
}

/// Whether `command` has, anywhere in its text (quoted or not), an array
/// subscript (`[` right after a name character) holding a command
/// substitution (`$(` or a backquote) before its `]`, or `[$(` on a line
/// with arithmetic (`((`): bash's arithmetic (`test -v`, `[[ … -eq … ]]`,
/// `$((X))` of such a value) runs it (review fix 468). Without a name
/// character before it, `[` is text (`echo "[$(date)] built"`), and `$((`
/// whose first `)` starts `))` is arithmetic, not a substitution (review fix
/// 476: `${arr[$((i+1))]}`).
fn subscript_runs_code(command: &str) -> bool {
    // One pass from the right: where the next `]`, `)` and `$(` or
    // backquote are, so each `[` is judged in constant time (a line of many
    // unclosed `[` stays linear).
    let bytes = command.as_bytes();
    let arithmetic_line = command.contains("((");
    let (mut close, mut code, mut paren) = (bytes.len(), bytes.len(), bytes.len());
    for at in (0..bytes.len()).rev() {
        match bytes[at] {
            b']' => close = at,
            b')' => paren = at,
            b'`' => code = at,
            b'$' if bytes.get(at + 1) == Some(&b'(') => {
                let arithmetic = bytes.get(at + 2) == Some(&b'(') && bytes.get(paren + 1) == Some(&b')');
                if !arithmetic {
                    code = at;
                }
            }
            b'[' => {
                let subscript = at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
                if (subscript && code < close) || (arithmetic_line && code == at + 1) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether `command` assigns in arithmetic (`$((X=-1))`, `((i++))`,
/// `let X=1`), which the walk doesn't follow (review fix 468).
fn arithmetic_assigns(command: &str) -> bool {
    let assigns = |text: &str| {
        let b = text.as_bytes();
        text.contains("++")
            || text.contains("--")
            || b.iter().enumerate().any(|(k, &c)| {
                c == b'='
                    && b.get(k + 1) != Some(&b'=')
                    && !(k > 0 && matches!(b[k - 1], b'=' | b'!' | b'<' | b'>') && !(k > 1 && b[k - 2] == b[k - 1]))
            })
    };
    // Each `((` up to the first `))` after it. A `((` inside that text ends
    // at the same `))`, so its text is a part of the text already checked:
    // go on from there, each byte checked once (review fix 479: a search
    // from each of many `((` to the end of the line was quadratic).
    let mut arithmetic = false;
    let mut from = 0;
    while let Some(open) = command[from..].find("((") {
        let start = from + open + 2;
        let end = command[start..].find("))").map_or(command.len(), |n| start + n);
        if assigns(&command[start..end]) {
            arithmetic = true;
            break;
        }
        from = end;
    }
    arithmetic || command.split(|c: char| c.is_whitespace() || ";&|(){}".contains(c)).any(|w| w == "let")
}

/// Whether `command` names a delete or a write anywhere in its text: a
/// destructive verb, `-delete`, `--delete…`, `--remove…` or `rmdir` (review
/// fix 470), or an output redirect (not to `/dev/null` or another
/// descriptor), `tee`, `cp`, `dd`, `install` or `sed -i`, which overwrite
/// what a link or a move made point outside (review fix 480: `ln -s
/// ~/.bashrc x; echo > x`). `clean` (`cargo clean`, `make clean`) is not:
/// it deletes build output, not what a link names (review fix 481).
fn line_deletes(command: &str) -> bool {
    let words: Vec<String> =
        command.split(|c: char| c.is_whitespace() || ";&|(){}'\"`=".contains(c)).map(program).collect();
    mentions_verb(command)
        || writes_output(command)
        || words.iter().any(|w| {
            matches!(w.as_str(), "-delete" | "rmdir" | "tee" | "cp" | "dd" | "install")
                || w.starts_with("--delete")
                || w.starts_with("--remove")
        })
        || (words.iter().any(|w| w == "sed") && words.iter().any(|w| w.starts_with("-i") || w == "--in-place"))
}

/// Whether `command` has an output redirect (`> x`, `>> x`, `&> x`,
/// `>| x`) anywhere in its text, quoted or not, other than to `/dev/null`,
/// the terminal or another descriptor (`2>&1`): review fix 480.
fn writes_output(command: &str) -> bool {
    let bytes = command.as_bytes();
    bytes.iter().enumerate().any(|(at, &b)| {
        if b != b'>' || bytes.get(at + 1) == Some(&b'>') {
            return false;
        }
        let target = command[at + 1..].trim_start_matches(['|', ' ', '\t']);
        !(target.starts_with(['&', '(']) || ["/dev/null", "/dev/std", "/dev/tty"].iter().any(|d| target.starts_with(d)))
    })
}

/// Whether `command` may run a part written earlier on the line again
/// later, or after a later part: a loop, a function, a `trap` or a
/// command in the background (`&`, not `&&`, `2>&1`, `&>` or `|&`): review
/// fixes 470 and 480 (`trap 'rm -r x/*' EXIT; ln -s ~ x`, `(sleep 1; rm -r
/// x/*) & ln -s ~ x`).
fn reorders(command: &str, functions: bool) -> bool {
    let bytes = command.as_bytes();
    let background = bytes.iter().enumerate().any(|(at, &b)| {
        b == b'&'
            && !matches!(bytes.get(at + 1), Some(b'&' | b'>'))
            && !(at > 0 && matches!(bytes[at - 1], b'&' | b'>' | b'<' | b'|'))
    });
    functions
        || background
        || command
            .split(|c: char| c.is_whitespace() || ";&|(){}'\"".contains(c))
            .any(|w| matches!(w, "do" | "while" | "until" | "trap"))
}

/// Whether a word of `command` that holds text (quoted, an assignment, a
/// here-string) mentions a destructive verb: a command only known when it runs
/// may then be that text (review fix 387).
fn line_mentions_verb(command: &str) -> bool {
    split_quoted(&flatten_groups(command)).iter().any(|part| {
        text_words(part).iter().any(|w| mentions_verb(w) || w.split_once('=').is_some_and(|(_, v)| mentions_verb(v)))
    })
}

/// Whether any word of `command` (or the text after an `=` in one) names a
/// path that may lie outside the workspace (`/bin/k*`, `~/bin`, `..`, `$D/r*`;
/// not `/dev/null` or a path under a root), a destructive verb or a
/// signaller: a program read from input or from an earlier command's words
/// there may be one it lists, finds or globs (review fix 519: `ls /bin/k* |
/// xargs -I{} {} -9 -1`).
fn line_reaches(command: &str, roots: &[String]) -> bool {
    // `word[from..]`, the whole word or the text after an `=` in it, judged
    // in time linear in the word over all its `=` (review fix C1, iteration 527).
    let outside = |word: &str, from: usize, last: Option<usize>, dollar: Option<usize>, glob: Option<usize>| {
        let (w, b) = (&word[from..], &word.as_bytes()[from..]);
        let device = matches!(w, "/dev/null" | "/dev/stdin" | "/dev/stdout" | "/dev/stderr" | "/dev/tty")
            || w.starts_with("/dev/fd/");
        let under_root = roots
            .iter()
            .any(|r| !r.is_empty() && (w == r || w.strip_prefix(r.as_str()).is_some_and(|t| t.starts_with('/'))));
        !device
            && !under_root
            && (w.starts_with(['/', '\\', '~'])
                || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
                || dotdot_from(word, from, last)
                || (dollar.is_some_and(|at| at >= from) && glob.is_some_and(|at| at >= from)))
    };
    // A `PATH` lookup (`which`, `command -v`, `compgen`) or home (`$HOME`,
    // a bare `cd`) finds programs outside too (review fix C1, iteration 527).
    let words: Vec<&str> = command
        .split(|c: char| {
            c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '<' | '>' | '`' | '"' | '\'')
        })
        .filter(|w| !w.is_empty())
        .collect();
    let lookup = |w: &str| matches!(w, "which" | "whereis" | "compgen" | "$HOME" | "${HOME}" | "hash");
    let bare_cd = command.split(['\n', ';', '&', '|', '(', ')', '{', '}']).any(|p| p.trim() == "cd");
    mentions_verb(command)
        || signals::mentions_any_signaller(command)
        || bare_cd
        || words.iter().any(|w| lookup(w))
        || words.windows(2).any(|p| matches!(p[0], "command" | "type") && p[1].starts_with('-') && p[1].len() > 1)
        || words.iter().any(|w| {
            let (last, dollar, glob) = (last_dotdot_component(w), w.rfind('$'), w.rfind(['*', '?', '[']));
            std::iter::once(0)
                .chain(w.match_indices('=').map(|(at, _)| at + 1))
                .any(|from| outside(w, from, last, dollar, glob))
        })
}

/// Whether `command` may change `IFS` for the commands after the change:
/// anything that names `IFS` (`IFS=,`, `read IFS`, `printf -v IFS`, `for IFS
/// in`, a quoted script that does) other than an assignment before a plain
/// command word that isn't a special builtin (`while IFS= read -r f`), which
/// only that command sees (review fix 462).
fn ifs_persists(command: &str) -> bool {
    if !command.contains("IFS") {
        return false;
    }
    split_quoted(&flatten_groups(command)).iter().any(|part| {
        let words = split_words(part);
        let reserved = words.iter().take_while(|w| RESERVED.contains(w)).count();
        let words = &words[reserved..];
        let n = words.iter().take_while(|w| assignment_name(w).is_some()).count();
        let names_ifs = |w: &str| {
            w.match_indices("IFS").any(|(at, _)| {
                let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
                !w[..at].ends_with(ident) && !w[at + 3..].starts_with(ident)
            })
        };
        let prefix = words[..n].iter().any(|w| assignment_name(w).is_some_and(|(name, _)| name == "IFS"));
        let plain_command = words.get(n).is_some_and(|w| {
            let name = program(w);
            plain_word(w)
                && !SPECIAL_BUILTINS.contains(&name.as_str())
                && !matches!(name.as_str(), "command" | "builtin")
        });
        words[n..].iter().any(|w| names_ifs(w)) || (prefix && !plain_command)
    })
}

/// `command` with its quotes and backslashes removed, so a name or word
/// split by them reads as the shell joins it (`I''FS=,`, `export I\"\"FS`):
/// review fix 474.
fn unquoted(command: &str) -> String {
    command.chars().filter(|c| !matches!(c, '\'' | '"' | '\\')).collect()
}

/// Whether `text` (quotes removed) may build a variable name when it runs:
/// a name or `FS` right after an expansion (`${x}FS=,`, `$(echo I)FS`), or
/// an assignment name holding an expansion after `eval`, `export`,
/// `declare`, `typeset`, `local` or `readonly` (`eval $n=,`). It may be
/// `IFS`, which is then only known when it runs (review fix 474).
fn builds_names(text: &str) -> bool {
    let after_expansion = text.match_indices("FS").any(|(at, _)| text[..at].ends_with(['}', ')', '`']));
    if after_expansion {
        return true;
    }
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || ";&|(){}".contains(c)).collect();
    let mut declaring = false;
    for w in words {
        if matches!(w, "eval" | "export" | "declare" | "typeset" | "local" | "readonly") {
            declaring = true;
            continue;
        }
        if w.is_empty() || (declaring && w.starts_with('-')) {
            continue;
        }
        if declaring && w.split_once('=').is_some_and(|(name, _)| name.contains(['$', '`'])) {
            return true;
        }
        declaring = false;
    }
    false
}

/// The names of the functions `command` defines (`f() {`, `f ()`,
/// `function f`), read from its text, quotes and all: where it defines one, a
/// command may run another body than its name says (review fix 464).
fn functions(command: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let name_char = |c: char| c.is_ascii_alphanumeric() || "_.:-+/[@".contains(c);
    let bytes = command.as_bytes();
    for (at, _) in command.match_indices('(') {
        let after = command[at + 1..].trim_start();
        if !after.starts_with(')') {
            continue;
        }
        let before = command[..at].trim_end();
        let start = before.char_indices().rfind(|(_, c)| !name_char(*c)).map_or(0, |(k, c)| k + c.len_utf8());
        let name = &before[start..];
        // `$(…)`, `<(…)` and an empty extglob are not definitions.
        if !name.is_empty() && !(at > 0 && b"$<>?*+@!".contains(&bytes[at - 1])) {
            out.insert(program(name));
        }
    }
    let words: Vec<&str> = command.split(|c: char| c.is_whitespace() || ";&|(){}'\"".contains(c)).collect();
    for pair in words.windows(2) {
        if pair[0] == "function" && !pair[1].is_empty() {
            out.insert(program(pair[1]));
        }
    }
    // `function` alone, then a newline: a definition whose name is unknown.
    if words.last() == Some(&"function") {
        out.insert(String::new());
    }
    out
}

/// Whether `part` reads the positional parameters (`$1`, `"$@"`, `${*}`,
/// `${@:2}`), from its text.
fn reads_positional(part: &str) -> bool {
    part.match_indices('$').any(|(at, _)| {
        let rest = part[at + 1..].strip_prefix('{').unwrap_or(&part[at + 1..]);
        rest.starts_with(|c: char| matches!(c, '@' | '*') || ('1'..='9').contains(&c))
    })
}

/// Shell variables and positional parameters set earlier on the line, put in
/// place of their expansions in later commands (`x='rm -r ~'; $x`,
/// `f=~/.bashrc; rm "$f"`, `set -- rm -r ~; "$@"`): review fix 387.
#[derive(Debug, Clone, Default)]
struct Vars {
    /// Each name set on the line and the values it may hold (quotes
    /// removed, expansions kept as text): review fix 422.
    names: Names,
    /// The values `$0` may hold; none when the line didn't set it.
    zero: Vec<Val<String>>,
    /// The values `$1`… may hold; none when the line didn't set them.
    args: Vec<Val<Vec<String>>>,
    /// The line has a quoted word or assignment that mentions a destructive
    /// verb (see [`line_mentions_verb`]).
    mentions: bool,
    /// A destructive verb appears anywhere on the line (review fix 388).
    line_verb: bool,
    /// The git history rails are on and the line mentions a push or a hook
    /// skip ([`history::mentions`]): a command that can't be inspected may
    /// be one (GRAFT-0215).
    git_mentions: bool,
    /// The line keeps the output of a program that finds pids by name (`pgrep`,
    /// `pidof`; see [`captures_pids`]):
    /// `kill` of a substitution or of `xargs` input is a rail (GRAFT-0195).
    finds: bool,
    /// Names set in a loop, function body, group or branch (see
    /// [`settings`]): only known when they run, wherever they are read
    /// (review fix 403).
    volatile: Rc<HashSet<String>>,
    /// The positional parameters are set or shifted in such a place.
    positional_volatile: bool,
    /// Every value the line assigns to a name anywhere (see [`settings`]):
    /// a volatile name may hold any of them (review fix 422).
    line_values: Rc<HashMap<String, Vec<String>>>,
    /// The names `for`, `select`, `read`, `mapfile` or `readarray` set
    /// anywhere on the line: on a line that keeps a finder's output, a
    /// `kill` of one kills pids found by name (review fix 444:
    /// `pgrep node | while read p; do kill $p; done`).
    bound: Rc<HashSet<String>>,
    /// Every name set anywhere on the line (see [`settings`]): a command
    /// word that expands only a name not among them comes from the
    /// environment, not from text on the line (review fix 409).
    set: Rc<HashSet<String>>,
    /// The line may change `IFS` for the commands after the change (see
    /// [`ifs_persists`]): review fix 462.
    ifs_line: bool,
    /// The line may build a name it assigns when it runs (see
    /// [`builds_names`]), so `IFS` is only known when it runs (review fix
    /// 474).
    ifs_unknown: bool,
    /// The names of the functions the line defines (see [`functions`]):
    /// review fix 464.
    functions: Rc<HashSet<String>>,
    /// Every command of the line besides loop headers only prints, lists or
    /// does nothing (see [`only_inert_commands`]): review fix M6.
    inert_line: bool,
    /// The line names a path outside the workspace, a destructive verb or a
    /// signaller anywhere (see [`line_reaches`]): review fix 519.
    reaches: bool,
    /// The [`Vars::bound`] names whose values the line can't follow: all
    /// but those only set by `for NAME in` plain words (see
    /// [`literal_loop_names`]): review fix S4, iteration 527.
    input_names: Rc<HashSet<String>>,
    /// Every command substitution of the line only reads a file or the
    /// shell's jobs (see [`only_pid_reads`]): a `kill` of another one's
    /// output may signal anything (review fix C1, iteration 537).
    pid_reads: bool,
    /// The line mentions `.git` or `gitconfig` anywhere, in any case: an
    /// expansion in a path it writes may be a git configuration file or
    /// hook (review fix C2, iteration 538).
    mentions_git: bool,
    /// Where the line may make a link to a git path (see [`git_links`]):
    /// review fix S4, iteration 546.
    git_links: Rc<Vec<String>>,
    /// Under the git history rails, the line points git at a repository
    /// other than the current one (see [`points_git_elsewhere`]): a write of
    /// a file named `config` may be that repository's (review fix, iteration
    /// 898).
    git_elsewhere: bool,
}

/// How many names a copy of [`Names`] keeps apart from the shared ones
/// before it folds them in (review fix 423).
const LOCAL_NAMES: usize = 16;

/// The values of the names set on a line: the shared ones and those set
/// since, so a copy for a substitution, a script or another reading of a
/// command costs little however many names the line sets (review fix 423:
/// 300 KB of assignments took more than a second, and copies per reading
/// made it worse).
#[derive(Debug, Clone, Default)]
struct Names {
    shared: Rc<HashMap<String, Values>>,
    local: HashMap<String, Values>,
}

/// The values a name may hold, shared between the names that copy them
/// (`b=$a`): review fix 442.
type Values = Rc<Vec<Val<String>>>;

impl Names {
    fn get(&self, name: &str) -> Option<&Values> {
        self.local.get(name).or_else(|| self.shared.get(name))
    }

    fn insert(&mut self, name: String, vals: Vec<Val<String>>) {
        self.insert_shared(name, Rc::new(vals));
    }

    fn insert_shared(&mut self, name: String, vals: Values) {
        self.local.insert(name, vals);
        if self.local.len() > LOCAL_NAMES {
            Rc::make_mut(&mut self.shared).extend(self.local.drain());
        }
    }

    fn is_empty(&self) -> bool {
        self.local.is_empty() && self.shared.is_empty()
    }

    /// Moves the names set since the last copy into the shared ones.
    fn fold(&mut self) {
        if !self.local.is_empty() {
            Rc::make_mut(&mut self.shared).extend(self.local.drain());
        }
    }

    /// Every name, each once.
    fn all(&self) -> Vec<String> {
        let mut out: Vec<String> = self.shared.keys().cloned().collect();
        out.extend(self.local.keys().filter(|k| !self.shared.contains_key(*k)).cloned());
        out
    }

    /// The names whose values may differ between `self` and `other`, two
    /// copies of one [`Names`]: only those set since, unless one folded.
    fn differing(&self, other: &Names) -> Vec<String> {
        if !Rc::ptr_eq(&self.shared, &other.shared) {
            let mut out = self.all();
            out.extend(other.all());
            out.sort();
            out.dedup();
            return out;
        }
        let mut out: Vec<String> = self.local.keys().cloned().collect();
        out.extend(other.local.keys().filter(|k| !self.local.contains_key(*k)).cloned());
        out
    }
}

/// Whether `command` runs a program that finds pids by name (`pgrep`,
/// `lsof` …) whose output goes somewhere: a substitution, a pipe or a file.
/// One that only prints them (`lsof -i :3000; kill $(cat server.pid)`)
/// feeds no `kill` (review fix 409).
fn captures_pids(command: &str) -> bool {
    let (outer, inner) = lift_substitutions(command, Cx::default());
    if inner.iter().any(|text| signals::finds_pids(text)) {
        return true;
    }
    let flat = flatten_groups(&outer);
    let parts = split_quoted(&flat);
    parts.iter().enumerate().any(|(k, part)| {
        let end = part.as_ptr() as usize - flat.as_ptr() as usize + part.len();
        let next = parts.get(k + 1).map_or(flat.len(), |p| p.as_ptr() as usize - flat.as_ptr() as usize);
        let piped = Sep::of(&flat[end..next]).pipe;
        // In a script read from a quoted argument the groups were flattened:
        // `$(pgrep x)` is `$;pgrep x;`, so a finder after a part that ends
        // in `$`, `<` or `>` is a substitution (review fix 418).
        let substituted = k.checked_sub(1).is_some_and(|j| parts[j].trim_end().ends_with(['$', '<', '>']));
        // `kill "$(pgrep x)"` in a quoted script: the substitution was
        // flattened inside the quotes to `"$;pgrep x;"` (review fix 444).
        let quoted = part.match_indices("$;").any(|(at, _)| {
            let inner = &part[at + 2..];
            signals::finds_pids(&inner[..inner.find(';').unwrap_or(inner.len())])
        });
        quoted || (signals::finds_pids(part) && (piped || substituted || part.contains('>')))
    })
}

/// Whether every command substitution of `command` (not nested ones) only
/// reads files or the shell's jobs: `cat`, `head`, `tail`, `<` or `jobs`
/// (`kill $(cat server.pid)`, `kill $(jobs -p)`): review fix C1, iteration
/// 537.
fn only_pid_reads(command: &str) -> bool {
    // Only a `kill` reads it: skip the scan on lines without one.
    if !command.as_bytes().windows(4).any(|w| w.eq_ignore_ascii_case(b"kill")) {
        return true;
    }
    let reads = |text: &str| {
        let text = text.trim_start();
        let file = text.starts_with('<') && !text.starts_with("<(") && !text[1..].contains(['$', '`', '(', '|', '&']);
        let program = text.split_whitespace().next().is_some_and(|w| matches!(w, "cat" | "head" | "tail" | "jobs"))
            && !text.contains(['|', '&', '`'])
            && !text.contains("$(");
        file || program
    };
    // A script whose groups were flattened holds `$(x)` as `$;x;` (review
    // fix 418).
    let flattened = command.match_indices("$;").all(|(at, _)| {
        let text = &command[at + 2..];
        reads(&text[..text.find(';').unwrap_or(text.len())])
    });
    let (_, inner) = lift_substitutions(command, Cx::default());
    flattened && inner.iter().all(|text| !text.contains(';') && reads(text))
}

/// Whether the word value `v` is only an expansion of one of the names
/// `bound` (`$p`, `${p}`).
fn bound_reference(v: &str, bound: &HashSet<String>) -> bool {
    let name = v.strip_prefix("${").and_then(|r| r.strip_suffix('}')).or_else(|| v.strip_prefix('$'));
    // `${a[0]}`, `${a[@]}`, `${p:-x}`: the name before a subscript or an
    // operator (review fix S3, iteration 536: `mapfile -t a <f; "${a[0]}"
    // -9 -1`).
    let leading = |n: &str| {
        let end = n.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(n.len());
        n[..end].to_string()
    };
    name.is_some_and(|n| bound.contains(n) || (v.starts_with("${") && bound.contains(&leading(n))))
}

/// The name and default of a command word that is only `${NAME:-DEFAULT}`
/// (or `-`, `:=`, `=`): review fix S3, iteration 536.
fn defaulted(v: &str) -> Option<(&str, &str)> {
    let body = v.strip_prefix("${")?.strip_suffix('}')?;
    let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    let (name, op) = body.split_at(end);
    let default = op.strip_prefix(":-").or_else(|| op.strip_prefix(":=")).or_else(|| op.strip_prefix(['-', '=']))?;
    (is_name(name) && !default.contains('}')).then_some((name, default))
}

/// The program a substitution's text `text` only locates by its bare name:
/// `which NAME`, `command -v NAME`, `type -P NAME` or `type -p NAME`
/// (review fix C4, iteration 551).
fn located_program(text: &str) -> Option<&str> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let name = match words.as_slice() {
        ["which", name] | ["command", "-v", name] | ["type", "-P" | "-p", name] => *name,
        _ => return None,
    };
    let bare = name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
        && !name.starts_with(['-', '.']);
    bare.then_some(name)
}

/// Why the command word of `args` (the simple command `part`), whose text is
/// only known when it runs, may run a judged program, or `None` (review fix
/// S3, iteration 536). One rule for every such word:
/// - the output of a command substitution, or a value built from one, as
///   the program (`$(compgen -c | grep ^kil) -9 -1`, `p=$(printf ki%s ll);
///   $p -9 -1`, `"$(printf kil)l"`) is a rail; a substitution alone as the
///   whole command (`$(printf 'kill -9 -1')`, what `eval "$(…)"` runs) runs
///   its output as a command line, read like `eval` of it: walked when it
///   is printed text, else a rail where the line reaches out;
/// - `${NAME:-DEFAULT}` of a name the line doesn't set is judged as its
///   default (`${N:-kill} -9 -1`; `cc=${CC:-gcc}; $cc …` stays allowed);
/// - a loop name over plain words is read as each word by the expansion
///   itself (see [`settings`]); environment variables (`$EDITOR`) stay
///   allowed.
fn runtime_command(
    args: &[Word],
    part: &str,
    inner: Substs<'_>,
    cx: &mut Cx<'_>,
    vars: &Vars,
    depth: usize,
) -> Option<&'static str> {
    let (word, _) = args.first()?;
    // The inside of `$((…))` is arithmetic: its words never run.
    if cx.arithmetic {
        return None;
    }
    // `arr[0]=$(date)`: an array element's assignment, not a command.
    let target = word.split_once('=').map_or("", |(t, _)| t.trim_end_matches('+'));
    let name = target.split_once('[').map_or(target, |(n, rest)| if rest.ends_with(']') { n } else { "" });
    if is_name(name) {
        return None;
    }
    let base = word.rsplit('/').next().unwrap_or(word);
    if base.contains(SUBST_MARK) || base.contains('`') {
        // `$(which python3) -m venv .venv`, `"$(command -v node)" x.js`:
        // the path of a program named on the line, judged as that program
        // (review fix C4, iteration 551).
        let words = raw_words(part);
        if (word == SUBST || word == SUBST_OUT)
            && inner.own
            && let Some(at) = words.iter().position(|w| assignment_name(w).is_none() && !RESERVED.contains(w))
            && [SUBST, SUBST_OUT].contains(&unquoted(words[at]).as_str())
            && let Some(before) = (words[at].as_ptr() as usize).checked_sub(part.as_ptr() as usize)
            && let Some(program) = part
                .get(..before)
                .and_then(|text| inner.texts.get(stand_ins(text)))
                .and_then(|text| located_program(text))
        {
            let line = std::iter::once(program).chain(words[at + 1..].iter().copied()).collect::<Vec<_>>();
            return walk(&line.join(" "), &mut { *cx }, &mut vars.clone(), depth + 1);
        }
        let lone = args.len() == 1 && (word == SUBST || word == SUBST_OUT);
        if !lone {
            return Some(RUNTIME_COMMAND);
        }
        // Read once for the whole line, each text once: `p=$(echo a);
        // $p;`×n read all n at each `$p` (review fix P1, iteration 550).
        let Some(texts) = inner.printed() else {
            return (vars.reaches || vars.line_verb || vars.git_mentions).then_some(RUNTIME_COMMAND);
        };
        for text in texts.iter() {
            if text.len() > MAX_PRINTED || !cx.spend(text.len()) {
                return Some(TOO_LARGE);
            }
            if let Some(why) = walk(text, &mut { *cx }, &mut vars.clone(), depth + 1) {
                return Some(why);
            }
        }
        return None;
    }
    if let Some((name, default)) = defaulted(word)
        && !vars.set.contains(name)
    {
        if default.contains(['$', '`']) {
            return Some(RUNTIME_COMMAND);
        }
        let words = raw_words(part);
        let at = words.iter().position(|w| assignment_name(w).is_none() && !RESERVED.contains(w))?;
        let line = std::iter::once(default).chain(words[at + 1..].iter().copied()).collect::<Vec<_>>().join(" ");
        return walk(&line, &mut { *cx }, &mut vars.clone(), depth + 1);
    }
    None
}

/// Whether the word `w` only expands a variable the line never sets
/// (`$EDITOR`, `"${PAGER}"`): its value comes from the environment, so it
/// can't be text on the line that names a destructive verb (review fix 409).
/// Not `$_`: bash sets it to the previous command's last word (review fix
/// 520), dash leaves the value it inherited (review fix M1, iteration 531);
/// either way it isn't a variable the user chose.
fn from_environment(w: &Word, vars: &Vars) -> bool {
    let v = w.0.as_str();
    let name = v.strip_prefix("${").and_then(|r| r.strip_suffix('}')).or_else(|| v.strip_prefix('$'));
    !v.contains(SUBST_MARK) && name.is_some_and(|n| is_name(n) && n != "_" && !vars.set.contains(n))
}

/// Whether the word `w` is a word of an earlier command: `$_` (in bash the
/// last argument of the previous one, in dash an inherited value; `${_}`,
/// `"$_"`, `$_/x`) or a bash history expansion (`!$`, `!!`, `!*`, `!-2`,
/// `!:1`, `!ls`, `^a^b`). As a command word it may be any program an
/// earlier command listed or globbed (review fix 520: `ls /bin/k*; $_ -9
/// -1`). A non-interactive shell (`bash -c`, `sh -c`) doesn't expand
/// history, so those rails only ask more: cheap insurance against a shell
/// that does (review fix M1, iteration 531).
fn recalls_earlier_words(w: &Word) -> bool {
    let v = w.0.as_str();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let last = v.strip_prefix("${_").or_else(|| v.strip_prefix("$_")).is_some_and(|r| !r.starts_with(ident));
    let history =
        v.len() > 1 && v.starts_with('!') && !v[1..].starts_with(|c: char| c.is_whitespace() || c == '=' || c == '(');
    let quick = v.starts_with('^') && v[1..].contains('^');
    last || history || quick
}

/// The names `command` only sets by `for NAME in WORDS` headers whose
/// words are all plain (`for py in python3.11 python3.12`) or globs of
/// paths in the workspace with a `/` (`for t in tests/*.sh`, which run as
/// paths, not looked up in `PATH`): as a command word such a name is one
/// of those words. None when the line has `read`, `mapfile`, `readarray` or
/// `select` anywhere, or a header of the name with an expansion,
/// substitution, quote or another glob (review fix S4, iteration 527). A
/// header this scan misses leaves its name out, so it fails closed. A line
/// with `cd`, `pushd` or `popd` has no workspace globs (`cd /bin; for t in
/// ./k*`).
fn literal_loop_names(command: &str) -> HashSet<String> {
    let words: Vec<&str> =
        command.split(|c: char| c.is_whitespace() || ";&|(){}".contains(c)).filter(|w| !w.is_empty()).collect();
    let mut literal = HashSet::new();
    let mut opaque = HashSet::new();
    if words.iter().any(|w| matches!(*w, "read" | "mapfile" | "readarray" | "select")) {
        return literal;
    }
    let moves = words.iter().any(|w| matches!(*w, "cd" | "pushd" | "popd"));
    for (k, w) in words.iter().enumerate() {
        if *w != "for" || words.get(k + 2) != Some(&"in") {
            continue;
        }
        let name = words[k + 1].to_string();
        let workspace_glob = |v: &str| {
            !moves
                && v.contains('/')
                && !v.starts_with(['/', '-'])
                && !v.split('/').any(|c| c == "..")
                && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/+*?".contains(&b))
        };
        let plain = words[k + 3..]
            .iter()
            .take_while(|v| !matches!(**v, "do" | "for"))
            .all(|v| plain_word(v) || workspace_glob(v));
        if plain { &mut literal } else { &mut opaque }.insert(name);
    }
    literal.retain(|n| !opaque.contains(n));
    literal
}

/// Whether the word `w` starts with `$_` (`${_}`, `"$_"`): in bash the
/// previous command's last word, in dash whatever `_` held in the
/// environment it inherited. Either way not text on the line, so as a
/// command word it is a rail on any line (review fixes S4 and M1, iteration
/// 527).
fn recalls_last_word(w: &Word) -> bool {
    let v = w.0.as_str();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    v.strip_prefix("${_").or_else(|| v.strip_prefix("$_")).is_some_and(|r| !r.starts_with(ident))
}

/// The names set anywhere on `command` that a loop, a function body or
/// another group, or a branch (`then`, `else`, a `case` arm) holds, by an
/// assignment, an append, `read`, `mapfile`, `unset`, `for NAME in`,
/// `printf -v`, `${NAME:=…}` and the like (read from its text, quotes and
/// all), and whether such a place sets or shifts the positional parameters.
/// There the text's order doesn't tell which value holds where (`x=sub; for
/// i in 1 2; do rm -r "$x"; x=~; done`, `f() { x=~; }; x=sub; f; rm -r
/// "$x"`), so such a name is only known when it runs (review fix 403).
/// Also every name set anywhere on the line, read the same way (review
/// fix 409), and every value an assignment there gives a name (review fix
/// 422).
fn settings(command: &str) -> Settings {
    let (mut names, mut anywhere): (HashSet<String>, HashSet<String>) = (HashSet::new(), HashSet::new());
    let mut bound = HashSet::new();
    let mut positional = false;
    let (flat, marks) = flatten_groups_marked(command);
    let parts = split_quoted(&flat);
    let (mut groups, mut blocks) = (0i64, 0i64);
    let mut marks_before = marks.iter().peekable();
    for part in parts {
        let at = part.as_ptr() as usize - flat.as_ptr() as usize;
        while let Some(&&(mark, c)) = marks_before.peek()
            && mark < at
        {
            groups += if matches!(c, '(' | '{') { 1 } else { -1 };
            marks_before.next();
        }
        let words: Vec<&str> = part.split_whitespace().map(|w| w.trim_matches(['"', '\''])).collect();
        match words.first().copied() {
            Some("do" | "then" | "case") => blocks += 1,
            Some("done" | "fi" | "esac") => blocks -= 1,
            _ => {}
        }
        let looped = matches!(words.first().copied(), Some("while" | "until"));
        let held = groups != 0 || blocks != 0 || looped;
        let mut bump = |name: &str| {
            for (list, add) in [(&mut anywhere, true), (&mut names, held)] {
                if add && !list.contains(name) {
                    list.insert(name.to_string());
                }
            }
        };
        let mut binding: Option<&str> = None;
        for (k, w) in words.iter().enumerate() {
            if let Some((name, _)) = assignment_name(w) {
                bump(name);
            }
            match *w {
                "set" | "shift" => positional |= held,
                "read" | "mapfile" | "readarray" | "unset" | "getopts" | "for" | "select" => {
                    binding = Some(w);
                    continue;
                }
                _ => {}
            }
            if (binding.is_some() || (k > 0 && words[k - 1] == "-v")) && is_name(w) {
                bump(w);
                if matches!(binding, Some("for" | "select" | "read" | "mapfile" | "readarray")) {
                    bound.insert(w.to_string());
                }
                if matches!(binding, Some("for" | "select")) {
                    binding = None;
                }
            }
        }
        for name in default_assignments(part) {
            bump(name);
        }
    }
    // The values, read with substitutions lifted (`P=$(pgrep x)`); past
    // [`MAX_VARIANTS`] for one name a read of it is a rail anyway.
    let mut values: HashMap<String, Vec<String>> = HashMap::new();
    let mut add = |name: &str, value: &str| {
        let list = values.entry(name.to_string()).or_default();
        if list.len() <= MAX_VARIANTS && !list.iter().any(|v| v == value) {
            list.push(value.to_string());
        }
    };
    let (outer, _) = lift_substitutions(command, Cx::default());
    for part in split_quoted(&flatten_groups(&outer)) {
        let part = part.trim();
        // `for c in kill; do $c -9 -1; done`: a loop name over plain words
        // may hold each of them, read like any value the line gives it
        // (review fix S3, iteration 536). A header with any other word
        // leaves the name to [`literal_loop_names`] and AC269.
        let header: Vec<&str> = part.split_whitespace().collect();
        if let ["for", name, "in", words @ ..] = header.as_slice()
            && is_name(name)
            && !words.is_empty()
            && words.iter().all(|w| plain_word(w))
        {
            for w in words {
                add(name, w);
            }
            names.insert(name.to_string());
            continue;
        }
        match shell_sets(part) {
            Some(Sets::Vars(vars)) => {
                for (name, value) in vars {
                    add(&name, &value);
                }
            }
            Some(Sets::Positional(_)) => {}
            None => {
                for word in assignment_words(part).unwrap_or_default() {
                    if let Some((name, false)) = assignment_name(&word) {
                        add(name, word.split_once('=').map_or("", |(_, v)| v));
                    }
                }
            }
        }
    }
    Settings { volatile: names, positional_volatile: positional, set: anywhere, values, bound }
}

/// What [`settings`] reads from a line.
struct Settings {
    volatile: HashSet<String>,
    positional_volatile: bool,
    set: HashSet<String>,
    values: HashMap<String, Vec<String>>,
    bound: HashSet<String>,
}

/// Whether `word` is a shell variable name.
fn is_name(word: &str) -> bool {
    !word.is_empty()
        && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !word.starts_with(|c: char| c.is_ascii_digit())
}

/// The name `word` assigns (`x=1`) or appends to (`x+=1`), and whether it
/// appends.
fn assignment_name(word: &str) -> Option<(&str, bool)> {
    let (name, _) = word.split_once('=')?;
    match name.strip_suffix('+') {
        Some(name) => is_name(name).then_some((name, true)),
        None => is_name(name).then_some((name, false)),
    }
}

/// The names `${NAME:=…}` and `${NAME=…}` in `text` set when unset.
fn default_assignments(text: &str) -> Vec<&str> {
    text.match_indices("${")
        .filter_map(|(at, _)| {
            let rest = &text[at + 2..];
            let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let after = &rest[n..];
            (is_name(&rest[..n]) && (after.starts_with(":=") || after.starts_with('='))).then_some(&rest[..n])
        })
        .collect()
}

/// The names the simple command `args` (with text `part`) sets in ways not
/// followed: `unset`, `read`, `mapfile`, `getopts`, `printf -v`, `for`,
/// `select`, `let`, a nameref or append through `declare`/`local`/`export`
/// …, and `${NAME:=…}` (review fix 403).
fn touched(part: &str, args: &[Word]) -> Vec<String> {
    let mut out: Vec<String> = default_assignments(part).into_iter().map(str::to_string).collect();
    let Some((first, rest)) = args.split_first() else { return out };
    let operands = || rest.iter().map(|(v, _)| v.as_str()).filter(|v| !v.starts_with('-'));
    match program(&first.0).as_str() {
        "unset" | "read" | "mapfile" | "readarray" | "getopts" => {
            out.extend(operands().filter(|v| is_name(v)).map(str::to_string))
        }
        "for" | "select" => out.extend(rest.first().filter(|(v, _)| is_name(v)).map(|(v, _)| v.clone())),
        "printf" => {
            for (k, (v, _)) in rest.iter().enumerate() {
                if v == "-v" {
                    out.extend(rest.get(k + 1).map(|(v, _)| v.clone()));
                } else if let Some(name) = v.strip_prefix("-v").filter(|n| is_name(n)) {
                    out.push(name.to_string());
                }
            }
        }
        "let" => out.extend(operands().filter_map(|v| {
            let n = v.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(v.len());
            (is_name(&v[..n]) && v[n..].contains('=')).then(|| v[..n].to_string())
        })),
        "declare" | "typeset" | "local" | "export" | "readonly" => {
            let nameref = rest.iter().any(|(v, _)| v.starts_with('-') && !v.starts_with("--") && v.contains('n'));
            for v in operands() {
                let name = v.split_once('=').map_or(v, |(n, _)| n);
                match name.strip_suffix('+') {
                    Some(name) if is_name(name) => out.push(name.to_string()),
                    _ if nameref && is_name(name) => out.push(name.to_string()),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

/// POSIX special builtins (and `source`), before which prefix assignments
/// persist (review fix 441).
const SPECIAL_BUILTINS: &[&str] = &[
    ":", "eval", "export", "set", "shift", "readonly", ".", "exec", "source", "trap", "unset", "return", "break",
    "continue", "times", "exit",
];

/// Stands for the output of `mktemp`: a new path under a temp directory, so
/// `rm -r "$(mktemp -d)"` and `d=$(mktemp -d); rm -r "$d"` are inside
/// (review fix 387), while `$(mktemp -d)/..` still climbs out.
const MKTEMP: &str = "/tmp/oxgraft-mktemp";

/// The most ways one simple command may be read when the variables it
/// expands may hold more than one value (review fix 422); more is a rail.
const MAX_VARIANTS: usize = 64;

/// What each extra reading of a command costs from the line's
/// [`MAX_GENERATED`] besides its text, so the number of readings is bounded
/// too (review fix 442).
const READING_COST: usize = 128;

/// The most mixes of the values in one word that are checked for a
/// destructive verb when a command has more than [`MAX_VARIANTS`] (review
/// fix 443); more is a rail.
const MAX_WORD_MIXES: usize = 1024;

/// The most mixes of word values one command's [`Vars::harmless_reading`]
/// checks in all (review fix 471); more is a rail.
const MAX_PART_MIXES: usize = 4096;

/// Builtins that change the shell (directory, variables, parameters, code
/// run later), beyond the [`SPECIAL_BUILTINS`]: a command of too many mixes
/// that is one of them is a rail (review fix 443).
const STATEFUL: &[&str] = &[
    "cd",
    "pushd",
    "popd",
    "local",
    "declare",
    "typeset",
    "read",
    "mapfile",
    "readarray",
    "getopts",
    "let",
    "builtin",
    "command",
    "alias",
    "shopt",
    "hash",
    "enable",
];

/// Whether `part` is a command that never runs its words as a command or a
/// path to destroy: its command word (after any reserved words), with no
/// assignment before it, is a plain printer, pattern tool, viewer or file
/// tool (`echo`, `grep`, `cat`, `cp` …; not `git`, `cd`, `read` or `:`). It
/// is judged once, unexpanded (review fix 443).
fn inert(part: &str) -> bool {
    let Some(word) = part.split_ascii_whitespace().find(|w| !RESERVED.contains(w)) else { return false };
    let name = program(word);
    plain_word(word)
        && (PRINTERS.contains(&name.as_str()) || NOT_RUNNERS.contains(&name.as_str()))
        && !matches!(name.as_str(), "git" | "cd" | "read" | ":")
        && !{
            let words: Vec<&str> = split_words(part).into_iter().map(|w| w.trim_matches(['"', '\''])).collect();
            words.iter().any(|w| takes_command(w)) || runs_commands(&name, &words)
        }
}

/// Whether every command of `command` is a loop header (`for x in …`,
/// `select x in …`), an assignment, a reserved word alone (`done`), `:`,
/// `true`, `break`, `continue`, or [`inert`] (review fix M6, iteration
/// 507). The bodies of its command and process substitutions must be too,
/// at every level (review fix S1, iteration 508): the flag also covers the
/// loop headers inside them, so `echo $(for f in /bin/k*; do $f -9 -1;
/// done)` is not inert. Nesting deeper than [`walk`] reads is not.
fn only_inert_commands(command: &str) -> bool {
    only_inert_at(command, 0)
}

fn only_inert_at(command: &str, depth: usize) -> bool {
    if depth > 5 {
        return false;
    }
    let (outer, inner) = lift_substitutions(command, Cx::default());
    // `$(mktemp -d)` only makes a directory and prints its name.
    inner.iter().all(|body| is_mktemp(body) || only_inert_at(body, depth + 1))
        && split_quoted(&flatten_groups(&outer)).into_iter().all(|part| {
            let words: Vec<&str> = part.split_ascii_whitespace().collect();
            let skip = words.iter().take_while(|w| RESERVED.contains(w) && !matches!(**w, "for" | "select")).count();
            let rest = &words[skip..];
            match rest.first() {
                None => true,
                Some(&("for" | "select")) => true,
                Some(&(":" | "true" | "break" | "continue")) => rest.len() == 1,
                Some(_) if rest.iter().all(|w| assignment_name(w).is_some()) => true,
                Some(_) => inert(part),
            }
        })
}

/// Whether the version control or manual program `name` with the words
/// `words` runs a command they name, so it isn't one that never runs its
/// words (review fix 469): `gh alias set --shell`, `gh extension exec`,
/// `jj util exec`, a `--config` of `jj` or `hg` (hooks, pagers), `svn
/// --config-option`, `man -P`/`--pager`/`-H`/`--html`.
fn runs_commands(name: &str, words: &[&str]) -> bool {
    let has = |w: &str| words.contains(&w);
    let starts = |p: &str| words.iter().any(|w| w.starts_with(p));
    match name {
        "gh" => (has("alias") && (has("--shell") || has("-s"))) || (has("extension") && has("exec")),
        "jj" => (has("util") && has("exec")) || starts("--config"),
        "hg" => starts("--config"),
        "svn" => starts("--config-option"),
        // `--pag` and `--ht` are GNU abbreviations of `--pager` and
        // `--html` (review fix 482).
        "man" => words.iter().any(|w| {
            let option = w.split_once('=').map_or(*w, |(o, _)| o);
            w.starts_with("-P")
                || w.starts_with("-H")
                || takes_command(w)
                || abbreviates_pager(w)
                || (option.len() >= 4 && "--html".starts_with(option))
        }),
        "ack" => words.iter().any(|w| abbreviates_pager(w)),
        _ => false,
    }
}

/// Programs an alias may stand for and stay allowed (review fix 483): they
/// list, print or search, and run nothing they are given.
const ALIAS_PROGRAMS: &[&str] =
    &["ls", "grep", "egrep", "fgrep", "cat", "head", "tail", "wc", "echo", "pwd", "tree", "du", "df", "clear", "date"];

/// Whether the alias `name` for `value` (quotes removed) only lists,
/// prints or searches: plain words (no expansion, quote, glob or
/// separator), the first one of [`ALIAS_PROGRAMS`], no judged program
/// among them, and no trailing blank (which makes the shell expand the next
/// word as an alias too); and its name is new, not a printer, file tool,
/// shell, reserved word or builtin the rails read in their own way
/// (`alias cd=ls` makes a later `cd sub && rm -r ../x` leave the
/// workspace): review fix 483.
fn harmless_alias(name: &str, value: &str) -> bool {
    let modelled = [PRINTERS, NOT_RUNNERS, STATEFUL, SPECIAL_BUILTINS, RESERVED, SHELLS, RECALLED]
        .iter()
        .any(|list| list.contains(&name))
        || signals::SIGNALLERS.contains(&name)
        || matches!(name, "test" | "true" | "false" | "[" | "[[" | "kill" | "xargs" | "sudo" | "env");
    let words: Vec<&str> = value.split(' ').collect();
    plain_word(name)
        && !modelled
        && words.first().is_some_and(|w| ALIAS_PROGRAMS.contains(w))
        && words.iter().all(|w| plain_word(w))
        && !mentions_judged(value)
}

/// Options that name a command the program runs (`rg --pre CMD` on each
/// file, `ack --pager=CMD`): review fix 469.
const COMMAND_OPTIONS: &[&str] = &["--pre", "--pager"];

/// Whether `word` is one of the [`COMMAND_OPTIONS`], alone or with `=`.
fn takes_command(word: &str) -> bool {
    let option = word.split_once('=').map_or(word, |(o, _)| o);
    COMMAND_OPTIONS.contains(&option)
}

/// Whether `word` is `--pager` or an abbreviation of it `man` and `ack`
/// accept (`--pag`, `--page`): review fix 482. Not for every program:
/// `--page 2` is a common option.
fn abbreviates_pager(word: &str) -> bool {
    let option = word.split_once('=').map_or(word, |(o, _)| o);
    option.len() >= 5 && "--pager".starts_with(option)
}

/// Whether the name of a variable a program reads a command from
/// (`MANPAGER`, `GIT_EDITOR`, `GIT_SSH_COMMAND`, `LESSOPEN` …): its value
/// is judged as a script (review fix 469).
fn names_a_command(name: &str) -> bool {
    // `GIT_EXTERNAL_DIFF`, `GIT_ASKPASS`, `SSH_ASKPASS`, `GIT_SSH` too (review
    // fix 482).
    [
        "PAGER",
        "EDITOR",
        "VISUAL",
        "BROWSER",
        "COMMAND",
        "_CMD",
        "LESSOPEN",
        "LESSCLOSE",
        "RUNNER",
        "SHELL",
        "HOOK",
        "DIFF",
        "ASKPASS",
        "GIT_SSH",
    ]
    .iter()
    .any(|n| name.contains(n))
}

/// The values of `git -c KEY=VALUE` in `part` whose key names a program git
/// runs (`core.pager`, `diff.external`, `core.sshCommand` …; see
/// [`git_key_runs_programs`]), quotes removed: review fix 482.
fn git_program_settings(part: &str) -> Vec<String> {
    let words = raw_words(part);
    if !words.iter().any(|w| program(w) == "git") {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (k, w) in words.iter().enumerate() {
        let setting = match w.strip_prefix("-c") {
            Some("") => words.get(k + 1).copied(),
            Some(attached) => Some(attached),
            None => None,
        };
        if let Some((key, value)) =
            setting.map(unquoted).and_then(|s| s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            && git_key_runs_programs(&key, Some(&value))
        {
            out.push(value);
        }
    }
    out
}

/// The programs `git grep -O'CMD'` (also in a cluster, `-iO'CMD'`) or
/// `--open-files-in-pager=CMD` (from `--op=`) in `part` names, quotes
/// removed (GRAFT-0215, review fix, iteration 867; measured with git 2.43:
/// the value is attached only). Every word after a `grep` word of a git
/// command is read as a possible option (fail closed).
fn git_grep_pagers(part: &str) -> Vec<String> {
    let words: Vec<String> = command_args(part).unwrap_or_default().into_iter().map(|(v, _)| v).collect();
    let Some(git) = words.iter().position(|w| program(w) == "git") else { return Vec::new() };
    let Some(grep) = words[git..].iter().position(|w| w == "grep") else { return Vec::new() };
    let mut out = Vec::new();
    for w in words[git + grep + 1..].iter().take_while(|w| *w != "--") {
        if let Some((name, value)) = w.split_once('=')
            && name.len() >= 4
            && "--open-files-in-pager".starts_with(name)
        {
            out.push(value.to_string());
        } else if !w.starts_with("--")
            && let Some(cluster) = w.strip_prefix('-')
            && let Some((_, value)) = cluster.split_once('O')
            && !value.is_empty()
        {
            out.push(value.to_string());
        }
    }
    out
}

/// Whether `part` gives a program through a variable git reads one from
/// (`GIT_EDITOR`, `GIT_PAGER`, `GIT_SEQUENCE_EDITOR`, `EDITOR`, `VISUAL`,
/// `PAGER`, `GIT_SSH_COMMAND`, `GIT_EXTERNAL_DIFF`, `GIT_ASKPASS` …, see
/// [`names_a_command`]), as an assignment, an `export` or an `env` word,
/// other than an everyday editor or pager by name (`GIT_EDITOR=vim`,
/// `PAGER='less -R'`): GRAFT-0215, review fix, iteration 866.
fn sets_program_env(part: &str) -> bool {
    text_words(part).iter().any(|w| {
        let Some((name, value)) = w.split_once('=') else { return false };
        if !is_name(name) || !names_a_command(name) || value.is_empty() {
            return false;
        }
        let key = if name.contains("EDITOR") || name == "VISUAL" {
            "core.editor"
        } else if name.contains("PAGER") {
            "core.pager"
        } else {
            return true;
        };
        !everyday_git_setting(key, value)
    })
}

/// Whether `part` gives git an editor through a variable it reads one from
/// for a rebase's todo (`GIT_SEQUENCE_EDITOR`, then `GIT_EDITOR`, `VISUAL`
/// and `EDITOR` when `sequence.editor` is unset), as an assignment, an
/// `export` or an `env` word, other than an everyday one
/// ([`everyday_todo_editor`]): GRAFT-0215, review fix, iteration 887.
fn sets_editor_env(part: &str) -> bool {
    text_words(part).iter().any(|w| {
        let Some((name, value)) = w.split_once('=') else { return false };
        matches!(name, "GIT_SEQUENCE_EDITOR" | "GIT_EDITOR" | "VISUAL" | "EDITOR")
            && !value.is_empty()
            && !everyday_todo_editor(value)
    })
}

/// Whether `value`, an editor git runs on a rebase's todo, is an everyday
/// one that adds no line by itself: an editor from [`VIEWERS`] by its bare
/// name and listed options (`vim`, `nano`, `code --wait`; a person edits
/// the todo), or `true` or `:`, which keep it as it is (GRAFT-0215, review
/// fix, iteration 887).
pub(super) fn everyday_todo_editor(value: &str) -> bool {
    matches!(value.trim(), "true" | ":" | "/bin/true" | "/usr/bin/true")
        || (!value.trim().is_empty() && everyday_git_setting("sequence.editor", value))
}

/// Pagers and editors an everyday `core.pager`, `core.editor`,
/// `sequence.editor` or `pager.<cmd>` names (review fix M1, iteration 540),
/// each with the options it may take there: ones that only change how it
/// shows text or waits, none that names a file it loads or writes or a
/// program it runs (review fix S2, iteration 545: `delta --pager=id`,
/// `emacs --load=x.el`, `less --lesskey-src=k`, `less -O ~/.bashrc`).
const VIEWERS: &[(&str, &[&str])] = &[
    ("less", &[]),
    ("more", &[]),
    ("most", &[]),
    ("cat", &[]),
    ("bat", &["-p", "--plain", "--paging=never", "--paging=always", "-n", "--number"]),
    (
        "delta",
        &[
            "--dark",
            "--light",
            "-s",
            "--side-by-side",
            "-n",
            "--line-numbers",
            "--navigate",
            "--color-only",
            "--hyperlinks",
            "--keep-plus-minus-markers",
        ],
    ),
    ("diff-so-fancy", &[]),
    ("vim", &["-f", "--nofork", "--clean"]),
    ("vi", &["-f"]),
    ("nvim", &["-f", "--clean"]),
    ("gvim", &["-f", "--nofork"]),
    ("mvim", &["-f", "--nofork"]),
    ("nano", &["-w"]),
    ("pico", &["-w"]),
    ("micro", &[]),
    ("emacs", &["-nw", "--no-window-system", "-Q", "-q", "--no-init-file"]),
    ("emacsclient", &["-t", "-c", "-nw", "--tty", "--create-frame"]),
    ("code", &["--wait", "-w", "--new-window", "-n", "--reuse-window", "-r"]),
    ("code-insiders", &["--wait", "-w", "--new-window", "-n", "--reuse-window", "-r"]),
    ("codium", &["--wait", "-w", "--new-window", "-n", "--reuse-window", "-r"]),
    ("cursor", &["--wait", "-w", "--new-window", "-n", "--reuse-window", "-r"]),
    ("subl", &["--wait", "-w", "--new-window", "-n"]),
    ("mate", &["--wait", "-w"]),
    ("zed", &["--wait", "-w", "--new", "-n"]),
    ("hx", &[]),
    ("helix", &[]),
    ("kak", &[]),
    ("kate", &["-b", "--block", "-n", "--new"]),
    ("gedit", &["-w", "--wait", "-s", "--standalone", "--new-window"]),
    ("notepad", &[]),
    ("notepad++", &["-multiInst", "-notabbar", "-nosession", "-noPlugin"]),
    ("idea", &["--wait"]),
    ("nova", &["--wait", "-w"]),
    ("bbedit", &["--wait", "-w", "--resume", "--new-window"]),
];

/// git's own credential helpers (review fix M1, iteration 540), with the
/// options each may take there (review fix S2, iteration 545; `cache`
/// takes `--timeout`, below).
const CREDENTIAL_HELPERS: &[(&str, &[&str])] = &[
    ("store", &[]),
    ("cache", &[]),
    ("osxkeychain", &[]),
    ("manager", &[]),
    ("manager-core", &[]),
    ("libsecret", &[]),
    ("wincred", &[]),
    ("gnome-keyring", &[]),
    ("git-credential-manager", &[]),
];

/// Whether the words of a viewer or credential-helper setting name a
/// program from `known` by its bare name, found in `PATH` (no `/`, `~`, `\`
/// or expansion: `/tmp/less` or `./less` may be a program the line wrote),
/// with only options `known` lists for it (review fix S2, iteration 545).
/// `less`, `more` and `most` also take display letters (`-R`, `-FRX`, `-S`,
/// `--RAW-CONTROL-CHARS` …; not `-O`, `-k`, `--lesskey-src`), `cache` its
/// `--timeout`.
fn names_known_program(words: &[&str], known: &[(&str, &[&str])]) -> bool {
    let Some((first, options)) = words.split_first() else { return false };
    let bare = first.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+'))
        && !first.starts_with(['-', '.']);
    let Some((name, flags)) = known.iter().find(|(name, _)| name == first).filter(|_| bare) else {
        return false;
    };
    let digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    let mut k = 0;
    while let Some(w) = options.get(k) {
        k += 1;
        let ok = flags.contains(w)
            || match *name {
                "less" | "more" | "most" => {
                    w.strip_prefix('-')
                        .is_some_and(|l| !l.is_empty() && l.bytes().all(|b| b"RrFXSKiIMmNnQqcsweE".contains(&b)))
                        || matches!(
                            *w,
                            "--RAW-CONTROL-CHARS"
                                | "--raw-control-chars"
                                | "--quit-if-one-screen"
                                | "--no-init"
                                | "--chop-long-lines"
                                | "--ignore-case"
                                | "--LONG-PROMPT"
                                | "--quiet"
                                | "--mouse"
                                | "--use-color"
                        )
                }
                "cache" if w.strip_prefix("--timeout=").is_some_and(digits) => true,
                "cache" if *w == "--timeout" && options.get(k).is_some_and(|v| digits(v)) => {
                    k += 1;
                    true
                }
                _ => false,
            };
        if !ok {
            return false;
        }
    }
    true
}

/// Whether `git config KEY VALUE` (`key` lowercased) is an everyday setting
/// of a program-running key that runs nothing the user didn't pick by name
/// (review fix M1, iteration 540): an empty value; `true`/`false` for
/// `core.fsmonitor` (git's own daemon) and `pager.<cmd>`; a pager or editor
/// from [`VIEWERS`], or a built-in credential helper, by its bare name and
/// listed options ([`names_known_program`]: `less -R`, `code --wait`,
/// `cache --timeout=3600`); `gpg` or `gpg2` as `gpg.program`; a URL rewrite
/// without a transport helper (`url.git@github.com:.insteadOf`; the
/// rewritten URL is the key).
pub(super) fn everyday_git_setting(key: &str, value: &str) -> bool {
    let value = value.trim();
    let words: Vec<&str> = value.split_whitespace().collect();
    let plain = |w: &str| !w.contains(['$', '`', ';', '|', '&', '<', '>', '(', ')', '!', '\\']);
    let viewer_key = matches!(key, "core.pager" | "core.editor" | "sequence.editor") || key.starts_with("pager.");
    let boolean =
        matches!(value.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "0" | "1");
    value.is_empty()
        || ((key == "core.fsmonitor" || key.starts_with("pager.")) && boolean)
        || (viewer_key && names_known_program(&words, VIEWERS))
        || ((key == "credential.helper" || (key.starts_with("credential.") && key.ends_with(".helper")))
            && names_known_program(&words, CREDENTIAL_HELPERS))
        || (key == "gpg.program" && matches!(value, "gpg" | "gpg2"))
        || ((key.ends_with(".insteadof") || key.ends_with(".pushinsteadof"))
            && !key.contains("::")
            && !value.contains("::")
            && words.len() == 1
            && plain(value))
}

/// Whether `part` gives git configuration through the environment that may
/// run a program (review fix S3, iteration 524), coarsely: any
/// `GIT_CONFIG_PARAMETERS` (it holds `-c` settings), a `GIT_CONFIG_KEY_n`
/// naming an alias or a program-running key ([`git_key_runs_programs`]) or
/// only known when it runs, a `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM`/
/// `GIT_CONFIG` file other than `/dev/null`, or `--config-env` of such a
/// key. As an assignment, an `export`, an `env` word or a git option.
fn env_git_config(part: &str) -> bool {
    if !part.contains("GIT_CONFIG") && !part.contains("--config-env") {
        return false;
    }
    let dynamic = |v: &str| v.contains(['$', '`']);
    let assigned = text_words(part).into_iter().any(|w| {
        let Some((name, value)) = w.split_once('=') else { return false };
        match name {
            "GIT_CONFIG_PARAMETERS" => !value.is_empty(),
            "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" | "GIT_CONFIG" => !matches!(value, "" | "/dev/null"),
            n if n.starts_with("GIT_CONFIG_KEY_") => dynamic(value) || git_key_runs_programs(value, None),
            _ => false,
        }
    });
    let words = raw_words(part);
    let config_env = words.iter().enumerate().any(|(k, w)| {
        let w = unquoted(w);
        let setting = match w.strip_prefix("--config-env") {
            Some("") => words.get(k + 1).map(|n| unquoted(n)),
            Some(attached) => attached.strip_prefix('=').map(str::to_string),
            None => None,
        };
        setting.is_some_and(|s| {
            let key = s.split_once('=').map_or(s.as_str(), |(k, _)| k);
            dynamic(key) || git_key_runs_programs(key, None)
        })
    });
    assigned || config_env
}

/// Whether `part` gives git, through the environment, push configuration
/// that rewrites or deletes remote history ([`history::rewriting_push_key`]):
/// a `GIT_CONFIG_KEY_n` naming such a key, with its `GIT_CONFIG_VALUE_n`
/// when the part sets it (else the value is not known), or a key only known
/// when it runs. As an assignment, an `export` or an `env` word
/// (GRAFT-0215). `GIT_CONFIG_PARAMETERS` and config files are already
/// [`env_git_config`].
///
/// git reads `GIT_CONFIG_KEY_0` to `GIT_CONFIG_KEY_<COUNT-1>`, naming each
/// with `%d`, so only a plain decimal index without a leading zero is ever
/// read: `GIT_CONFIG_KEY_00`, `_01` or `_+1` is not (measured with git
/// 2.43; review fix, iteration 859). `GIT_CONFIG_COUNT` is not used to
/// narrow it further: a later `export` or a program the command starts may
/// set another count (fail closed).
fn env_push_config(part: &str) -> bool {
    if !part.contains("GIT_CONFIG_KEY_") {
        return false;
    }
    let read_by_git =
        |n: &str| n == "0" || (!n.starts_with('0') && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()));
    let words = text_words(part);
    let pairs: Vec<(&str, &str)> = words.iter().filter_map(|w| w.split_once('=')).collect();
    let keys = pairs.iter().filter_map(|(name, key)| Some((name.strip_prefix("GIT_CONFIG_KEY_")?, *key)));
    keys.filter(|(n, _)| read_by_git(n)).any(|(n, key)| {
        let value = pairs
            .iter()
            .filter(|(name, _)| name.strip_prefix("GIT_CONFIG_VALUE_") == Some(n))
            .map(|(_, v)| *v)
            .next_back();
        key.contains(['$', '`']) || history::rewriting_push_key(key, value)
    })
}

/// Whether `part` is `git config` setting a key that names a program git
/// runs, or a file or directory that brings code ([`git_key_runs_programs`]:
/// `core.pager`, `core.fsmonitor`, `core.sshCommand`, `core.hooksPath`,
/// `include.path` …), to a value: every later git command runs it (review
/// fix C3, iteration 529). Aliases are judged as scripts instead
/// ([`alias_scripts`]); reads (`--get`, `--list`, `get` …) and removals set
/// nothing.
fn persistent_git_programs(part: &str) -> bool {
    let words: Vec<String> = raw_words(part).into_iter().map(unquoted).collect();
    let Some(git) = words.iter().position(|w| assignment_name(w).is_none()) else { return false };
    if program(&words[git]) != "git" {
        return false;
    }
    // A key only known when it runs may be any key, like a dynamic
    // `GIT_CONFIG_KEY_n` (AC266): review fix C3, iteration 536 (`git config
    // "$k" id`, `git config core.$x id`, `git -c "$k=id" log`).
    let dynamic = |key: &str| key.contains(['$', '`']);
    // Past git's global options to the subcommand.
    let mut k = git + 1;
    while let Some(w) = words.get(k) {
        let setting = match w.strip_prefix("-c") {
            Some("") => words.get(k + 1).map(String::as_str),
            Some(attached) => Some(attached),
            None => None,
        };
        if setting.is_some_and(|s| dynamic(s.split_once('=').map_or(s, |(key, _)| key))) {
            return true;
        }
        match w.as_str() {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" => k += 2,
            _ if w.starts_with('-') => k += 1,
            _ => break,
        }
    }
    if words.get(k).map(String::as_str) != Some("config") {
        return false;
    }
    const VALUED: &[&str] = &["-f", "--file", "--blob", "--type", "--default", "--comment", "--value"];
    const READS: &[&str] = &[
        "get",
        "list",
        "unset",
        "remove-section",
        "rename-section",
        "edit",
        "--get",
        "--get-all",
        "--get-regexp",
        "--get-urlmatch",
        "--get-color",
        "--get-colorbool",
        "--list",
        "-l",
        "--unset",
        "--unset-all",
        "--remove-section",
        "--rename-section",
        "--edit",
        "-e",
    ];
    let mut operands = Vec::new();
    let mut j = k + 1;
    while let Some(w) = words.get(j) {
        if READS.contains(&w.as_str()) {
            return false;
        }
        if VALUED.contains(&w.as_str()) {
            j += 2;
            continue;
        }
        if !w.starts_with('-') && !(operands.is_empty() && w == "set") {
            operands.push(w.as_str());
        }
        j += 1;
    }
    match operands.as_slice() {
        [key, ..] if dynamic(key) => true,
        // `git config core.worktree ~`: every later git command works on
        // that tree (review fix C5, iteration 539).
        [key, _, ..] if key.eq_ignore_ascii_case("core.worktree") => true,
        [key, value, ..] => {
            let key = key.to_ascii_lowercase();
            !key.starts_with("alias.") && !everyday_git_setting(&key, value) && git_key_runs_programs(&key, Some(value))
        }
        _ => false,
    }
}

/// The `--work-tree=DIR` word a `git` command `args` (the simple command
/// `part`) runs with from `GIT_WORK_TREE`: assigned before it, or set
/// elsewhere on the line (then only known when it runs). Review fix C5,
/// iteration 539.
fn git_work_tree(args: &[Word], part: &str, vars: &Vars) -> Option<Word> {
    if args.first().is_none_or(|(v, _)| program(v) != "git") {
        return None;
    }
    let words = raw_words(part);
    let prefix = words
        .iter()
        .take_while(|w| assignment_name(w).is_some())
        .filter_map(|w| w.strip_prefix("GIT_WORK_TREE="))
        .last();
    let raw = match prefix {
        Some(value) => value.to_string(),
        // A prefix assignment reaches the command only (walked as its
        // payload); one that persists holds what the line set.
        None => match vars.names.get("GIT_WORK_TREE").map(|v| v.as_slice()) {
            Some([Val::Known(value)]) => value.clone(),
            Some(_) => "$GIT_WORK_TREE".to_string(),
            None => return None,
        },
    };
    command_args(&format!("x --work-tree={raw}"))?.into_iter().nth(1)
}

/// Whether `command` runs git and points it at another repository than the
/// one it runs in: a git command with `--git-dir`, `--work-tree` or `-C`
/// (other than `-C .`), `GIT_DIR`/`GIT_WORK_TREE` anywhere, or a `cd`,
/// `pushd` or `chdir` (GRAFT-0215, review fix, iteration 898). Read from the
/// text alone, fail closed.
fn points_git_elsewhere(command: &str) -> bool {
    let words: Vec<&str> =
        command.split(|c: char| c.is_whitespace() || ";&|(){}`'\"".contains(c)).filter(|w| !w.is_empty()).collect();
    if !words.iter().any(|w| program(w) == "git") {
        return false;
    }
    if command.contains("GIT_DIR") || command.contains("GIT_WORK_TREE") {
        return true;
    }
    words.iter().enumerate().any(|(k, w)| {
        if matches!(program(w).as_str(), "cd" | "pushd" | "chdir") {
            return true;
        }
        if program(w) != "git" {
            return false;
        }
        // git's global options, past the values of those that take one.
        let mut j = k + 1;
        while let Some(o) = words.get(j).filter(|o| o.starts_with('-')) {
            let elsewhere = o.starts_with("--git-dir")
                || o.starts_with("--work-tree")
                || (o.starts_with("-C") && !(*o == "-C" && words.get(j + 1) == Some(&".")));
            if elsewhere {
                return true;
            }
            j += if super::wrappers::GIT_VALUE_OPTIONS.contains(o) { 2 } else { 1 };
        }
        false
    })
}

/// Whether the simple command `args` (as written in `part`) writes a file
/// named `config` or `config.worktree` (any case, or a glob that matches
/// one), as [`write_destinations`] lists the places it writes, or, on a line
/// that `pushes` ([`history::mentions`]), a path whose last name is only
/// known when it runs: on a line that points git at another repository
/// ([`points_git_elsewhere`]) it may be that repository's config (review
/// fix, iteration 898).
fn writes_repo_config(args: &[Word], part: &str, pushes: bool) -> bool {
    write_destinations(args, part).iter().any(|(value, pattern)| {
        let last = value.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        let last_pattern = pattern.rsplit('/').next().unwrap_or_default();
        let names = ["config", "config.worktree"];
        if names.contains(&last.as_str()) {
            return true;
        }
        if !last_pattern.contains(ANY) {
            return false;
        }
        if last.contains(['$', '`']) {
            return pushes;
        }
        names.iter().any(|n| glob_matches(last.as_bytes(), n.as_bytes()))
    })
}

/// Whether `command` names `.git` as a path component (not `.gitignore`,
/// `.github`), `gitconfig`, `GIT_DIR` or `git rev-parse --git-dir`/
/// `--git-path`, in any case (review fix C2, iteration 538).
fn mentions_git_dir(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    ["gitconfig", "git_dir", "git-dir", "git-path", "git_common_dir", "git-common-dir"]
        .iter()
        .any(|m| lower.contains(m))
        || lower.match_indices(".git").any(|(at, _)| {
            !lower[at + 4..].starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

/// Whether the simple command `args` (as written in `part`) writes a file
/// git runs or reads configuration from: `.git/config`, `.git/hooks/…`, the
/// same in a submodule's or a worktree's gitdir (`.git/modules/*/config`,
/// `.git/worktrees/*/config.worktree`), `.git` itself (`tar -C .git`), or a
/// global `.gitconfig` or `git/config` (review fix C3, iteration 529). One
/// predicate on each place it writes (review fixes C2 and C4, iteration
/// 538): the target of an output redirect, the destination of `cp`, `mv`,
/// `ln`, `install` or `rsync` (`-t` or the last operand), the operands of
/// `tee`, `of=` of `dd`, the files of `sed -i`/`perl -i`, and the directory
/// `tar -C`/`unzip -d` extracts into. Paths are normalized (`//`, `/./`,
/// `..`, case), a relative path after a `cd` into `.git` lies in it, and a
/// glob or expansion may be any name: on a line that mentions `.git` an
/// expansion may be any path. Reads (`cp .git/config /tmp/x`, `cat
/// .git/config > /tmp/c`, `sed -n … .git/config`) write nothing marked.
/// A write through a link the line makes to a git path (`links`, see
/// [`git_links`]) is one into it (review fix S4, iteration 546).
fn writes_git_config(args: &[Word], part: &str, cx: Cx<'_>, mentions_git: bool, links: &[String]) -> bool {
    // `ln -s .git/hooks h` makes the link itself: only a write below it
    // (or `cp x h` through it) reaches the gitdir.
    let makes_links = args.first().is_some_and(|(v, _)| program(v) == "ln");
    write_destinations(args, part)
        .iter()
        .any(|w| marked_git_path(w, cx.git_level, mentions_git) || through_link(&w.0, links, !makes_links))
}

/// The paths (lowercased, normalized as [`path_components`] reads them)
/// `command` may make a link at to a git path: every operand of an `ln`
/// that names one ([`mentions_git_dir`]) or expands anything on a line that
/// does, other than the git paths themselves, or the last name of a lone
/// one (`ln -s .git/hooks` links `hooks`).
/// Coarse, wherever the `ln` stands on the line: review fix S4, iteration
/// 546 (`ln -s .git/hooks h && cp x h/pre-commit`).
fn git_links(command: &str) -> Vec<String> {
    let lower = command.to_ascii_lowercase();
    if !lower.contains("ln") || !mentions_git_dir(&lower) {
        return Vec::new();
    }
    let (outer, _) = lift_substitutions(&lower, Cx::default());
    let mut out = Vec::new();
    for part in split_quoted(&flatten_groups(&outer)) {
        let words: Vec<String> = raw_words(part).into_iter().map(unquoted).collect();
        let Some(at) = words.iter().position(|w| program(w) == "ln") else { continue };
        let operands: Vec<&String> = words[at + 1..].iter().filter(|w| !w.starts_with('-')).collect();
        if !operands.iter().any(|w| mentions_git_dir(w) || w.contains(['$', '`'])) {
            continue;
        }
        let lone = operands.len() == 1;
        for w in operands {
            let comps = path_components(w);
            if !mentions_git_dir(w) {
                out.push(comps.join("/"));
            } else if lone {
                out.extend(comps.last().map(|c| c.to_string()));
            }
        }
    }
    out.retain(|l| !l.is_empty());
    out
}

/// The names of the path `value`, with `.` and empty names left out and
/// `..` taking the name before it away (one that climbs out is kept).
fn path_components(value: &str) -> Vec<&str> {
    let mut comps: Vec<&str> = Vec::new();
    for comp in value.split('/') {
        match comp {
            "" | "." => {}
            ".." if comps.last().is_some_and(|c| *c != "..") => {
                comps.pop();
            }
            c => comps.push(c),
        }
    }
    comps
}

/// Whether the path `value` lies below one of `links` (see [`git_links`]),
/// or is one when `itself` (a write through the link to what it names).
fn through_link(value: &str, links: &[String], itself: bool) -> bool {
    if links.is_empty() {
        return false;
    }
    let value = value.to_ascii_lowercase();
    let comps = path_components(&value);
    links.iter().any(|link| {
        let link: Vec<&str> = link.split('/').collect();
        comps.starts_with(&link) && (itself || comps.len() > link.len())
    })
}

/// The places the simple command `args` (as written in `part`) writes, as
/// [`writes_git_config`] lists them.
fn write_destinations(args: &[Word], part: &str) -> Vec<Word> {
    let mut out = super::wrappers::output_targets(part);
    let Some((name, rest)) = args.split_first() else { return out };
    let here = || (".".to_string(), ".".to_string());
    let tool = program(&name.0).to_ascii_lowercase();
    match tool.as_str() {
        "cp" | "mv" | "ln" | "install" | "rsync" | "gcp" | "gmv" => {
            let mut target = None;
            let mut operands = Vec::new();
            let mut options = true;
            let mut i = 0;
            while let Some(w) = rest.get(i) {
                i += 1;
                let v = w.0.as_str();
                if !options || !v.starts_with('-') || v == "-" {
                    operands.push(w.clone());
                } else if v == "--" {
                    options = false;
                } else if let Some(dir) = v.strip_prefix("--target-directory") {
                    target = match dir.strip_prefix('=') {
                        Some(d) => Some((d.to_string(), w.1.get(19..).unwrap_or(d).to_string())),
                        None => rest.get(i).cloned(),
                    };
                    i += usize::from(dir.is_empty());
                } else if tool != "rsync" && !v.starts_with("--") && v.contains('t') && !v.contains('T') {
                    let after = &v[v.find('t').unwrap_or(0) + 1..];
                    target = if after.is_empty() {
                        i += 1;
                        rest.get(i - 1).cloned()
                    } else {
                        Some((after.to_string(), after.to_string()))
                    };
                }
            }
            match (target, operands.len()) {
                (Some(t), _) => out.push(t),
                (None, 0) => {}
                (None, 1) => out.push(here()),
                (None, _) => out.extend(operands.pop()),
            }
        }
        "tee" => out.extend(rest.iter().filter(|w| !w.0.starts_with('-')).cloned()),
        "dd" => out.extend(rest.iter().filter_map(|(v, p)| {
            Some((v.strip_prefix("of=")?.to_string(), p.strip_prefix("of=").unwrap_or(p).to_string()))
        })),
        "sed" | "gsed" | "perl" | "ruby" => {
            let in_place = rest.iter().any(|(v, _)| {
                v == "--in-place"
                    || v.starts_with("--in-place=")
                    || (v.starts_with('-') && !v.starts_with("--") && v.contains('i'))
            });
            if in_place {
                out.extend(rest.iter().filter(|w| !w.0.starts_with('-')).cloned());
            }
        }
        "tar" | "gtar" | "bsdtar" => {
            for (k, (v, p)) in rest.iter().enumerate() {
                if v == "-C" || v == "--directory" {
                    out.extend(rest.get(k + 1).cloned());
                } else if let Some(d) = v.strip_prefix("--directory=") {
                    out.push((d.to_string(), p.get(12..).unwrap_or(d).to_string()));
                } else if let Some(d) = v.strip_prefix("-C").filter(|d| !d.is_empty()) {
                    out.push((d.to_string(), d.to_string()));
                }
            }
            if rest.iter().any(|(v, _)| v == "-x" || v == "--extract" || (!v.starts_with("--") && v.contains('x'))) {
                out.push(here());
            }
        }
        "unzip" => match rest.iter().position(|(v, _)| v == "-d") {
            Some(k) => out.extend(rest.get(k + 1).cloned()),
            None => out.push(here()),
        },
        _ => {}
    }
    out
}

/// Whether the path `word` (value and pattern) is one [`writes_git_config`]
/// marks. `git_level` is how deep in a `.git` directory an earlier `cd`
/// went (see [`cd_git_level`]).
fn marked_git_path(word: &Word, git_level: Option<usize>, mentions_git: bool) -> bool {
    let (value, pattern) = (word.0.to_ascii_lowercase(), &word.1);
    let expands = value.contains(['$', '`']);
    if expands && mentions_git {
        return true;
    }
    let dynamic = pattern.contains(ANY);
    // A name as written, or a glob that matches it (a leading `.` only by a
    // `.`, as the shell globs).
    let is = |comp: &str, name: &str| {
        comp == name
            || (dynamic
                && comp.contains(['*', '?', '['])
                && (comp.starts_with('.') || !name.starts_with('.'))
                && glob_matches(comp.as_bytes(), name.as_bytes()))
    };
    let absolute = value.starts_with(['/', '~']);
    let mut comps: Vec<&str> = Vec::new();
    // Relative to a directory in `.git`: that many names below it.
    let mut inside = if absolute { None } else { git_level };
    for comp in value.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                if comps.pop().is_none() {
                    inside = inside.and_then(|l| l.checked_sub(1)).filter(|l| *l > 0);
                }
            }
            c => comps.push(c),
        }
    }
    if inside.is_some() {
        return true;
    }
    let last = comps.last().copied().unwrap_or_default();
    if is(last, ".gitconfig") || (comps.len() >= 2 && is(comps[comps.len() - 2], "git") && is(last, "config")) {
        return true;
    }
    // `.git` itself, or one with a marked name anywhere below it: read from
    // the end, so each name is looked at once (review fix P2, iteration 550:
    // `.git/./`×16000 took 399 ms). `commondir` and `gitdir` point git at
    // another gitdir, whose config and hooks then run (review fix S3,
    // iteration 547).
    let mut marked_below = false;
    for (k, c) in comps.iter().enumerate().rev() {
        if is(c, ".git") && (k + 1 == comps.len() || marked_below) {
            return true;
        }
        marked_below = marked_below
            || ["hooks", "config", "config.worktree", "commondir", "gitdir"].iter().any(|name| is(c, name));
    }
    false
}

/// How deep in a `.git` directory the working directory is after the
/// simple command `args` when it is a `cd` (`cd .git`: 1, `cd .git/hooks`:
/// 2, then `cd ..`: 1), given the depth `level` before it; `None` outside
/// one. Read from the text alone (review fix C2, iteration 538).
fn cd_git_level(args: &[Word], level: Option<usize>) -> Option<usize> {
    let skip = args
        .iter()
        .take_while(|(v, _)| matches!(v.as_str(), "builtin" | "command" | "--") || RESERVED.contains(&v.as_str()))
        .count();
    let Some(((name, _), rest)) = args[skip..].split_first() else { return level };
    if !matches!(program(name).as_str(), "cd" | "pushd" | "chdir") {
        return level;
    }
    let (dir, _) = rest.iter().find(|(v, _)| !v.starts_with('-') || v == "-")?;
    let dir = dir.to_ascii_lowercase();
    let mut at = if dir.starts_with(['/', '~']) || dir == "-" { None } else { level };
    for comp in dir.split('/') {
        at = match comp {
            "" | "." => at,
            ".." => at.and_then(|l| l.checked_sub(1)).filter(|l| *l > 0),
            ".git" => Some(at.map_or(1, |l| l + 1)),
            _ => at.map(|l| l + 1),
        };
    }
    at
}

/// The shell commands `part` defines as `gh` or `git` aliases, the leading
/// `!` removed: `gh alias set NAME '!cmd'`, `gh alias set --shell NAME
/// cmd`, `git config [set] [--global …] alias.NAME '!cmd'` and `git -c
/// alias.NAME='!cmd'` (git's with `"$@"` appended, as git runs them:
/// review fix S1, iteration 522); `None` for a `gh` alias read from stdin
/// (`gh alias set NAME -`) or a file (`gh alias import`, review fix S2,
/// iteration 523), or a value that expands anything (review fix C4,
/// iteration 530). An alias of other `gh`/`git` words (`gh alias
/// set co "pr checkout"`) runs no shell (review fix 521).
fn alias_scripts(part: &str) -> Vec<Option<String>> {
    // A word's text: its outer quotes removed, or all quotes when it mixes
    // quoted and plain text.
    let text = |w: &str| {
        let outer = |q: char| w.len() >= 2 && w.starts_with(q) && w.ends_with(q) && !w[1..w.len() - 1].contains(q);
        if outer('\'') || outer('"') { w[1..w.len() - 1].to_string() } else { unquoted(w) }
    };
    let words = raw_words(part);
    let shell = |value: &str| value.strip_prefix('!').map(str::to_string);
    let mut out = Vec::new();
    // The command word, after any assignments; wrappers are walked apart.
    let Some(k) = words.iter().position(|w| assignment_name(w).is_none()) else { return out };
    match program(&unquoted(words[k])).as_str() {
        // `gh alias import` reads aliases (`!` ones too) from a file or
        // stdin: never read (review fix S2, iteration 523).
        "gh" if words.get(k + 1..k + 3).is_some_and(|aw| unquoted(aw[0]) == "alias" && unquoted(aw[1]) == "import") => {
            out.push(None);
        }
        "gh" if words.get(k + 1..k + 3).is_some_and(|aw| unquoted(aw[0]) == "alias" && unquoted(aw[1]) == "set") => {
            // Flags may come anywhere (`gh alias set k --clobber '!…'`),
            // and after `--` every word is an operand (review fix S2,
            // iteration 523).
            let (mut forced, mut ended) = (false, false);
            let mut operands = Vec::new();
            for raw in &words[k + 3..] {
                let w = text(raw);
                match w.as_str() {
                    _ if ended => operands.push((w, *raw)),
                    "--" => ended = true,
                    "-" => operands.push((w, *raw)),
                    _ if w == "-s" || w.starts_with("--shell") => forced = true,
                    _ if w.starts_with('-') => {}
                    _ => operands.push((w, *raw)),
                }
            }
            // A body from an expansion or substitution (`"!$(cat f)"`) is
            // only known when it runs (review fix C4, iteration 530).
            if operands.get(1).is_some_and(|(_, raw)| expands(raw)) {
                out.push(None);
                return out;
            }
            match operands.get(1).map(|(w, _)| w.as_str()) {
                Some("-") => out.push(None),
                Some(body) if forced => out.push(Some(body.to_string())),
                Some(body) => out.extend(shell(body).map(Some)),
                None => {}
            }
        }
        "git" => {
            // git runs a `!` alias as `sh -c 'BODY "$@"'` with the alias's
            // arguments (review fix S1, iteration 522).
            let appended = |body: String| Some(format!("{body} \"$@\""));
            let mut config = false;
            for (j, w) in words.iter().enumerate().skip(k + 1) {
                // `git -c alias.k='!…'`, `-calias.k=…`.
                let (setting, raw) = match w.strip_prefix("-c") {
                    Some("") => (words.get(j + 1).map(|w| text(w)), words.get(j + 1).copied().unwrap_or_default()),
                    Some(attached) => (Some(text(attached)), attached),
                    None => (None, ""),
                };
                if let Some((key, value)) = setting.as_deref().and_then(|s| s.split_once('='))
                    && key.to_ascii_lowercase().starts_with("alias.")
                {
                    // An expanded or substituted value (review fix C4,
                    // iteration 530).
                    if expands(raw) {
                        out.push(None);
                    }
                    out.extend(shell(&text(value)).map(appended));
                }
                // `git config [--global] alias.k '!…'`.
                if config
                    && text(w).to_ascii_lowercase().starts_with("alias.")
                    && let Some(value) = words.get(j + 1)
                {
                    if expands(value) {
                        out.push(None);
                    }
                    out.extend(shell(&text(value)).map(appended));
                }
                config = config || unquoted(w) == "config";
            }
        }
        _ => {}
    }
    out
}

/// Whether the word `raw` (as written) expands anything when it runs: a `$`
/// or a backquote outside single quotes, not escaped (review fix C4,
/// iteration 530).
fn expands(raw: &str) -> bool {
    let (mut single, mut double, mut escaped) = (false, false, false);
    for c in raw.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' && !single {
            escaped = true;
        } else if c == '\'' && !double {
            single = !single;
        } else if c == '"' && !single {
            double = !double;
        } else if matches!(c, '$' | '`') && !single {
            return true;
        }
    }
    false
}

/// Whether `word` is written plainly: letters, digits and `._-/+[`, so no
/// expansion, quote, glob or assignment changes it.
fn plain_word(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/+[".contains(&b))
}

/// The words of the simple command `part` as written (quotes kept), without
/// its redirections and their targets wherever they stand: every reader of
/// a command's operands here (git and gh aliases, git configuration, the
/// work tree) sees `git config 2>/dev/null core.pager id` as `git config
/// core.pager id` (review fix S2, iteration 535). With a quote left open,
/// [`split_words`].
fn raw_words(part: &str) -> Vec<&str> {
    // Without `<` or `>` there is no redirection to leave out (review fix
    // M4, iteration 542: splitting is cheaper).
    if part.contains(['<', '>'])
        && let Some(words) = source_words(part)
    {
        return words;
    }
    split_words(part)
}

/// The words of `part` as written, split at whitespace outside quotes,
/// redirections included: for the text scans that fail closed on any odd
/// word (`IFS`, inert commands, history expansions).
fn split_words(part: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut single, mut double, mut escaped) = (false, false, false);
    let mut start = None;
    for (i, c) in part.char_indices() {
        if !(single || double || escaped) && c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push(&part[s..i]);
            }
            continue;
        }
        start.get_or_insert(i);
        if escaped {
            escaped = false;
        } else if c == '\\' && !single {
            escaped = true;
        } else if c == '\'' && !double {
            single = !single;
        } else if c == '"' && !single {
            double = !double;
        }
    }
    if let Some(s) = start {
        out.push(&part[s..]);
    }
    out
}

/// Whether `text` names a destructive verb, a program the rails judge
/// (`find`, `chmod`, `git` …) or a signaller as a word.
fn mentions_judged(text: &str) -> bool {
    mentions_verb(text)
        || signals::mentions_any_signaller(text)
        || text
            .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '`' | '$'))
            .any(|w| RECALLED.contains(&program(w.trim_matches(['"', '\''])).as_str()))
}

/// What `text` assigned to a name counts as: known up to [`MAX_VALUE`],
/// else see [`too_long`].
fn value_of(text: String) -> Val<String> {
    if text.len() <= MAX_VALUE { Val::Known(text) } else { too_long(&text) }
}

/// A value a variable or the positional parameters may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Val<T> {
    /// Only known when it runs (from the environment, `read`, `unset` …).
    Unknown,
    /// This text.
    Known(T),
    /// Longer than [`MAX_VALUE`] and not a plain relative name: a rail
    /// wherever it is read (review fix 422).
    TooLong,
}

/// `vals` with `more` added, each once; past [`MAX_VARIANTS`] the rest is
/// left out, as a read of so many is a rail anyway (review fix 423).
fn union<T: PartialEq + Clone>(mut vals: Vec<Val<T>>, more: &[Val<T>]) -> Vec<Val<T>> {
    for v in more {
        if vals.len() > MAX_VARIANTS {
            break;
        }
        if !vals.contains(v) {
            vals.push(v.clone());
        }
    }
    vals
}

/// What a value longer than [`MAX_VALUE`] counts as: only known when it runs
/// when it is a plain relative name (`rm -r "$x"` stays a rail, `rm "$x"`
/// doesn't), else a rail (`F=~////…/.bashrc`, `P='-1    …'`): review fix 422.
fn too_long<T>(text: &str) -> Val<T> {
    let plain = text.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && !text.starts_with(['/', '-'])
        && !text.split('/').any(|c| c.is_empty() || c == "." || c == "..");
    if plain { Val::Unknown } else { Val::TooLong }
}

/// The values a choice key (a name, or `@` for the positional parameters)
/// may be read with, by index.
type Pick<'a> = [(&'a str, usize)];

impl Vars {
    /// The values `name` may hold, or `None` when the line never set it
    /// (its value comes from the environment). A name set where it may not
    /// hold (see [`settings`]) may also hold whatever the line gives it
    /// anywhere, or what it held before (review fix 422).
    fn choices(&self, name: &str) -> Option<Vec<Val<String>>> {
        let learned = self.names.get(name).map(|v| v.as_ref().clone());
        if !self.volatile.contains(name) {
            return learned;
        }
        let mut vals = union(learned.unwrap_or_default(), &[Val::Unknown]);
        for value in self.line_values.get(name).into_iter().flatten() {
            let v = if value.len() <= MAX_VALUE { Val::Known(value.clone()) } else { too_long(value) };
            vals = union(vals, &[v]);
        }
        Some(vals)
    }

    /// Records that `name` holds `val`: only that when `certain`, else that
    /// or what it held before (review fix 422; before, only known when it
    /// runs, so `true && F=~/.bashrc; rm $F` was allowed).
    fn set(&mut self, name: &str, val: Val<String>, certain: bool) {
        let vals =
            if certain { vec![val] } else { union(self.choices(name).unwrap_or_else(|| vec![Val::Unknown]), &[val]) };
        self.names.insert(name.to_string(), vals);
    }

    /// Records the positional parameters `vals`, like [`Vars::set`]; where
    /// they are set or shifted in a loop, function body, group or branch,
    /// they may also be what they were, or anything (review fix 403).
    fn set_args(&mut self, vals: Vec<Val<Vec<String>>>, certain: bool) {
        if self.positional_volatile {
            self.args = union(self.arg_choices(), &union(vals, &[Val::Unknown]));
        } else {
            self.args = if certain { vals } else { union(self.arg_choices(), &vals) };
        }
    }

    /// The values the positional parameters may hold.
    fn arg_choices(&self) -> Vec<Val<Vec<String>>> {
        if self.args.is_empty() { vec![Val::Unknown] } else { self.args.clone() }
    }

    /// Learns what the simple command `part` (words `args`) sets. A value
    /// longer than [`MAX_VALUE`] is only known when it runs, or a rail (see
    /// [`too_long`]). A `certain` command, one that runs whenever the line
    /// gets there and in this shell, sets its value; elsewhere (`true ||
    /// x=sub`, `(x=sub)`, `if …; then x=sub; fi`, `x=sub &`, `echo | x=sub`, a
    /// function body) the name may hold that or what it held before (review
    /// fix 422), as after what `unset`, `read`, `x+=…` on an unknown `x`, a
    /// nameref, `source` or `eval` of unknown text touch (review fix 403).
    fn learn(&mut self, part: &str, args: &[Word], certain: bool) {
        let val = |value: String| value_of(value);
        match shell_sets(part) {
            Some(Sets::Vars(vars)) => {
                for (name, value) in vars {
                    self.set(&name, val(value), certain);
                }
            }
            Some(Sets::Positional(args)) => self.set_args(vec![capped(args)], certain),
            None => {
                // `x+=/../..` (with plain assignments beside it).
                for word in assignment_words(part).unwrap_or_default() {
                    let Some((name, append)) = assignment_name(&word) else { continue };
                    let value = word.split_once('=').map_or("", |(_, v)| v);
                    if !append {
                        self.set(name, val(value.to_string()), certain);
                        continue;
                    }
                    let joined: Vec<Val<String>> = self
                        .choices(name)
                        .unwrap_or_else(|| vec![Val::Unknown])
                        .into_iter()
                        .map(|old| match old {
                            Val::Known(old) => val(format!("{old}{value}")),
                            other => other,
                        })
                        .collect();
                    let vals = if certain {
                        joined
                    } else {
                        union(self.choices(name).unwrap_or_else(|| vec![Val::Unknown]), &joined)
                    };
                    self.names.insert(name.to_string(), vals);
                }
            }
        }
        for name in touched(part, args) {
            self.set(&name, Val::Unknown, certain);
        }
        let first = args.first().map(|(v, _)| program(v));
        // `x=~ :`, `x=-1 eval true`: assignments before a POSIX special
        // builtin persist (in POSIX mode, and in other shells), so the name
        // may hold that value or what it held before (review fix 441). So
        // do those before a command word only known when it runs, which may
        // be one (review fix 465: `x=~ $(echo :)`, `x=~ $E`).
        let dynamic = args.first().is_some_and(|(_, p)| p.contains(ANY));
        if dynamic || first.as_deref().is_some_and(|f| SPECIAL_BUILTINS.contains(&f)) {
            for word in prefix_assignments(part) {
                if let Some((name, value)) = word.split_once('=') {
                    self.set(name, val(value.to_string()), false);
                }
            }
        }
        if first.as_deref() == Some("shift") {
            // `shift`: the later parameters move down (none left: no change).
            // `shift N` with any count may also leave them as they were (a
            // count past the end changes nothing) or be anything: review
            // fix 440 (`set -- /../../etc; shift 3; rm -r "sub$1"`).
            let counted = args.len() > 1;
            let old = self.arg_choices();
            let n = args.get(1).map_or(Some(1), |(v, _)| v.parse::<usize>().ok());
            let mut shifted: Vec<Val<Vec<String>>> = old
                .iter()
                .map(|v| match (v, n) {
                    (Val::Known(list), Some(n)) if n <= list.len() || !counted => {
                        Val::Known(list.get(n..).unwrap_or_default().to_vec())
                    }
                    (Val::TooLong, _) => Val::TooLong,
                    _ => Val::Unknown,
                })
                .collect();
            if counted {
                shifted = union(union(old, &shifted), &[Val::Unknown]);
            }
            self.set_args(shifted, certain);
        }
        // `source`, `.` and `eval` of text only known when it runs may set
        // anything.
        let unknown_code = match first.as_deref() {
            Some("source" | ".") => true,
            Some("eval") => args[1..].iter().any(|(_, p)| p.contains(ANY)),
            _ => false,
        };
        if unknown_code {
            for name in self.names.all() {
                self.set(&name, Val::Unknown, false);
            }
            self.set_args(vec![Val::Unknown], false);
        }
    }

    /// Learns what the simple command `part` sets when it is only plain
    /// assignments (`a=$x b="$y/z"`): each name may hold each value its own
    /// word reads with, found in time linear in those values rather than by
    /// walking every mix of the part (review fix 442). More mixes in one word
    /// than can be read make that name too long to follow. `None` when the
    /// part isn't only assignments, or a reading doesn't read back as one.
    fn assign_only(&mut self, part: &str, certain: bool, cx: &mut Cx<'_>) -> Option<Result<(), &'static str>> {
        if !part.contains('$') {
            return None;
        }
        let words = assignment_words(part)?;
        let raw = split_words(part);
        if raw.len() != words.len() || words.iter().any(|w| !matches!(assignment_name(w), Some((_, false)))) {
            return None;
        }
        let mut learned: Vec<(String, Values)> = Vec::new();
        for word in raw {
            let (name, value) = word.split_once('=').filter(|(n, _)| is_name(n))?;
            // `b=$a`, `b="${a}"`: `b` holds what `a` holds, shared.
            if let Some(vals) = self.copied(value) {
                learned.push((name.to_string(), vals));
                continue;
            }
            let vals = match self.expand(word, *cx, MAX_VARIANTS, false) {
                Ok(readings) => {
                    let mut vals = Vec::new();
                    for reading in readings {
                        let words = assignment_words(&reading)?;
                        let [one] = words.as_slice() else { return None };
                        let value = one.strip_prefix(name)?.strip_prefix('=')?;
                        vals = union(vals, &[value_of(value.to_string())]);
                    }
                    vals
                }
                Err(Fail::Mixes) => vec![Val::TooLong],
                Err(Fail::Spent) => return Some(Err(TOO_LARGE)),
            };
            learned.push((name.to_string(), Rc::new(vals)));
        }
        for (name, vals) in learned {
            if certain {
                self.names.insert_shared(name, vals);
                continue;
            }
            let vals = union(self.choices(&name).unwrap_or_else(|| vec![Val::Unknown]), &vals);
            // A new list of values counts against the line's budget.
            let size: usize = vals.iter().map(|v| if let Val::Known(v) = v { v.len() } else { 0 }).sum();
            if !cx.spend(size) {
                return Some(Err(TOO_LARGE));
            }
            self.names.insert(name, vals);
        }
        for name in default_assignments(part) {
            self.set(name, Val::Unknown, certain);
        }
        cx.cdpath = cx.cdpath || ["CDPATH", "cdable_vars", "BASH_ENV"].iter().any(|n| part.contains(n));
        Some(Ok(()))
    }

    /// The values of the name `value` (an assignment's value as written)
    /// expands when it is only that (`$a`, `"${a}"`) and the line set that
    /// name where it holds: shared, not copied (review fix 442).
    fn copied(&self, value: &str) -> Option<Values> {
        let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value);
        let (name, len) = reference(value.strip_prefix('$')?)?;
        (len + 1 == value.len() && is_name(name) && !self.volatile.contains(name))
            .then(|| self.names.get(name).cloned())
            .flatten()
    }

    /// How long the expansions of `part` may be at most, in all: what an
    /// [`inert`] command, judged unexpanded, charges the line's budget
    /// (review fix 443).
    fn widest(&self, part: &str) -> usize {
        if !part.contains('$') {
            return 0;
        }
        let table = self.table(part, false);
        let len = |v: &Val<String>| match v {
            Val::Known(v) => v.len(),
            Val::Unknown => 0,
            Val::TooLong => MAX_VALUE,
        };
        let mut total = 0usize;
        Self::scan(part, |name, _, _| {
            let widest = match name.parse::<usize>() {
                _ if matches!(name, "@" | "*") => table
                    .args
                    .iter()
                    .map(|v| match v {
                        Val::Known(list) => list.iter().map(|a| a.len() + 3).sum(),
                        Val::Unknown => 0,
                        Val::TooLong => MAX_VALUE,
                    })
                    .max(),
                Ok(0) => table.zero.iter().map(len).max(),
                Ok(n) => table
                    .args
                    .iter()
                    .map(|v| match v {
                        Val::Known(list) => list.get(n - 1).map_or(0, String::len),
                        Val::Unknown => 0,
                        Val::TooLong => MAX_VALUE,
                    })
                    .max(),
                Err(_) => table.names.get(name).and_then(|vals| vals.iter().map(len).max()),
            };
            total = total.saturating_add(widest.unwrap_or(0));
        });
        total
    }

    /// The one reading of `part` to judge when it has more mixes than
    /// [`MAX_VARIANTS`] (review fix 443): its values all at their first,
    /// when its command word is a plain program that isn't a destructive
    /// verb, a signaller, a shell, a wrapper or a builtin that changes the
    /// shell, and no mix of the values in any one of its words (at most
    /// [`MAX_WORD_MIXES`]) names a destructive verb or a signaller. `None`
    /// (a rail) otherwise.
    fn harmless_reading(&self, part: &str, cx: Cx<'_>) -> Option<String> {
        let words = split_words(part);
        let at = words.iter().position(|w| !RESERVED.contains(w))?;
        let name = program(words[at]);
        let stateful = SPECIAL_BUILTINS.contains(&name.as_str()) || STATEFUL.contains(&name.as_str());
        let runs = SHELLS.contains(&name.as_str()) || matches!(name.as_str(), "xargs" | "parallel" | "at" | "batch");
        if !plain_word(words[at]) || stateful || runs || mentions_judged(&name) {
            return None;
        }
        let table = self.table(part, true);
        let reading = Self::expand_one(part, cx, &[], &table)?;
        // The command without the reserved words before it.
        let command = split_words(&reading).get(at..).map(|w| w.join(" "))?;
        let args = command_args(&command)?;
        if !matches!(unwrap(&command), Unwrapped::Plain) || reads_code(&args, &Unwrapped::Plain) {
            return None;
        }
        if mentions_judged(&reading) {
            return None;
        }
        // Every mix read counts against the part's cap and the line's budget,
        // even one whose values are empty or unknown (review fix 471: a
        // 1.5 KB line of such words took 140 ms in a release build).
        let mut read = 0usize;
        for word in &words {
            let forks = table.forks(word);
            let total =
                forks.iter().try_fold(1usize, |acc, (_, n)| acc.checked_mul(*n).filter(|t| *t <= MAX_WORD_MIXES))?;
            read += total;
            if read > MAX_PART_MIXES || (total > 1 && !cx.spend(total.saturating_mul(word.len()))) {
                return None;
            }
            for mut combo in 0..total {
                let pick: Vec<(&str, usize)> = forks
                    .iter()
                    .map(|(k, n)| {
                        let at = combo % n;
                        combo /= n;
                        (*k, at)
                    })
                    .collect();
                if mentions_judged(&Self::expand_one(word, cx, &pick, &table)?) {
                    return None;
                }
            }
        }
        Some(reading)
    }

    /// Joins what another reading of the same command learned (see
    /// [`walk`]): each name may hold what either gave it.
    fn merge(&mut self, other: &Vars) {
        for name in self.names.differing(&other.names) {
            let (a, b) = (self.choices(&name), other.choices(&name));
            if a != b {
                let vals = union(a.unwrap_or_else(|| vec![Val::Unknown]), &b.unwrap_or_else(|| vec![Val::Unknown]));
                self.names.insert(name, vals);
            }
        }
        if self.args != other.args {
            self.args = union(self.arg_choices(), &other.arg_choices());
        }
        if self.zero != other.zero {
            self.zero = union(self.zero.clone(), &other.zero);
        }
        self.finds = self.finds || other.finds;
    }

    /// The choice key of the parameter `name`: `@` for the positional ones.
    fn key(name: &str) -> &str {
        if matches!(name, "@" | "*") || name.parse::<usize>().is_ok_and(|n| n > 0) { "@" } else { name }
    }

    /// The values each parameter `part` expands may be read with, looked up
    /// once per command rather than once per reading (review fix 442).
    fn table(&self, part: &str, split: bool) -> Table {
        let mut names = HashMap::new();
        let mut zero = Vec::new();
        let mut args = None;
        for name in Self::references(part) {
            match Self::key(name) {
                "@" => {
                    if args.is_none() {
                        args = Some(self.arg_choices());
                    }
                }
                "0" => zero.clone_from(&self.zero),
                n => {
                    if !names.contains_key(n)
                        && let Some(vals) = self.choices(n)
                    {
                        names.insert(n.to_string(), vals);
                    }
                }
            }
        }
        let ifs = if split { self.ifs() } else { Ifs::Default };
        Table { names, args: args.unwrap_or_else(|| vec![Val::Unknown]), zero, ifs }
    }

    /// How unquoted expansions are split where the line is now: on the
    /// default `IFS` unless the line may change it (see [`ifs_persists`]),
    /// on its one known value when that is all it may hold, else in a way
    /// only known when it runs (review fix 462: `true && IFS=,; X=rm,-r,~;
    /// $X`).
    ///
    /// What the walk learned of `IFS` counts first, wherever the text names
    /// it: the text scan only makes this stricter, where the walk learned
    /// nothing (review fix 474: `eval I''FS=,` sets `IFS` though its text
    /// never names it).
    fn ifs(&self) -> Ifs {
        if self.ifs_unknown {
            return Ifs::Uncertain;
        }
        match self.choices("IFS").as_deref() {
            None if self.ifs_line => Ifs::Uncertain,
            None => Ifs::Default,
            Some([Val::Known(v)]) if !v.contains(['$', '`', '\\', '\'', '"']) => Ifs::Known(v.clone()),
            Some(_) => Ifs::Uncertain,
        }
    }

    /// Whether `part` expands a parameter outside double quotes (where it is
    /// split on `IFS`) while `IFS` is only known when it runs (review fix
    /// 462).
    fn splits_unknown(&self, part: &str) -> bool {
        let mut unquoted = false;
        Self::scan(part, |_, _, double| unquoted |= !double);
        unquoted && self.ifs() == Ifs::Uncertain
    }

    /// What the expansion of `name` (`x`, `0`, `1`, `@`, `*`) is replaced by
    /// when it is read with the value `pick` chose for it from `table`:
    /// `Ok(None)` when that is only known when it runs, `Err` when it is too
    /// long to read.
    fn expansion(name: &str, double: bool, pick: &Pick<'_>, table: &Table) -> Result<Option<String>, ()> {
        // Split in a way only known when it runs (review fix 462).
        if !double && table.ifs == Ifs::Uncertain {
            return Err(());
        }
        let at = pick.iter().find(|(k, _)| *k == Self::key(name)).map_or(0, |(_, i)| *i);
        let args = || table.args.get(at).cloned().unwrap_or(Val::Unknown);
        let value: Val<String> = if matches!(name, "@" | "*") {
            match args() {
                Val::Known(list) => {
                    let words: Vec<String> = list.iter().map(|a| table.render(a, double)).collect();
                    // `"$@"` is a word per argument; `"$*"` one word.
                    return Ok(Some(words.join(if double && name == "@" { "\" \"" } else { " " })));
                }
                Val::Unknown => Val::Unknown,
                Val::TooLong => Val::TooLong,
            }
        } else {
            match name.parse::<usize>() {
                Ok(0) => table.zero.get(at).cloned().unwrap_or(Val::Unknown),
                Ok(n) => match args() {
                    Val::Known(list) => Val::Known(list.get(n - 1).cloned().unwrap_or_default()),
                    Val::Unknown => Val::Unknown,
                    Val::TooLong => Val::TooLong,
                },
                Err(_) => table.names.get(name).and_then(|v| v.get(at).cloned()).unwrap_or(Val::Unknown),
            }
        };
        match value {
            Val::Known(v) => Ok(Some(table.render(&v, double))),
            Val::Unknown => Ok(None),
            Val::TooLong => Err(()),
        }
    }

    /// The parameters `part` expands outside single quotes, each once.
    fn references(part: &str) -> Vec<&str> {
        let mut seen = HashSet::new();
        let mut out: Vec<&str> = Vec::new();
        Self::scan(part, |name, _, _| {
            if seen.insert(name) {
                out.push(name);
            }
        });
        out
    }

    /// Calls `found` with each parameter `part` expands outside single quotes,
    /// where its `$` is and whether that is in double quotes, in order.
    fn scan<'p>(part: &'p str, mut found: impl FnMut(&'p str, usize, bool)) {
        let bytes = part.as_bytes();
        let (mut single, mut double, mut escaped) = (false, false, false);
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            if !escaped
                && !single
                && b == b'$'
                && let Some((name, len)) = reference(&part[i + 1..])
            {
                found(name, i, double);
                i += 1 + len;
                continue;
            }
            if escaped {
                escaped = false;
            } else if b == b'\\' && !single {
                escaped = true;
            } else if b == b'\'' && !double {
                single = !single;
            } else if b == b'"' && !single {
                double = !double;
            }
            i += 1;
        }
    }

    /// The ways `part` reads with each known expansion (`$x`, `${x}`, `$1`,
    /// `"$@"`) not in single quotes replaced by its value: one per mix of
    /// the values its variables may hold (review fix 422), at most `cap`;
    /// `Err` when there are more, that spends the line's budget, or a value
    /// is too long to read (review fix 401).
    fn expand(&self, part: &str, cx: Cx<'_>, cap: usize, split: bool) -> Result<Vec<String>, Fail> {
        let none_set =
            self.names.is_empty() && self.zero.is_empty() && self.args.is_empty() && self.volatile.is_empty();
        if !part.contains('$') || none_set {
            return Ok(vec![part.to_string()]);
        }
        let table = self.table(part, split);
        let forks = table.forks(part);
        let total = forks
            .iter()
            .try_fold(1usize, |acc, (_, n)| acc.checked_mul(*n).filter(|t| *t <= cap))
            .ok_or(Fail::Mixes)?;
        let mut out: Vec<String> = Vec::new();
        for mut combo in 0..total {
            let pick: Vec<(&str, usize)> = forks
                .iter()
                .map(|(k, n)| {
                    let at = combo % n;
                    combo /= n;
                    (*k, at)
                })
                .collect();
            let text = Self::expand_one(part, cx, &pick, &table).ok_or(Fail::Spent)?;
            if total > 1 && !cx.spend(text.len()) {
                return Err(Fail::Spent);
            }
            if !out.contains(&text) {
                out.push(text);
            }
        }
        Ok(out)
    }

    /// `part` read with the values `pick` chose from `table` (see
    /// [`Vars::expand`]).
    fn expand_one(part: &str, cx: Cx<'_>, pick: &Pick<'_>, table: &Table) -> Option<String> {
        let mut out = String::with_capacity(part.len());
        let mut copied = 0;
        let mut refs = Vec::new();
        Self::scan(part, |name, at, double| refs.push((name, at, double)));
        for (name, at, double) in refs {
            let len = 1 + reference(&part[at + 1..]).map_or(0, |(_, n)| n);
            match Self::expansion(name, double, pick, table) {
                Ok(Some(text)) => {
                    if !cx.spend(text.len()) {
                        return None;
                    }
                    out.push_str(&part[copied..at]);
                    out.push_str(&text);
                    copied = at + len;
                }
                Ok(None) => {}
                Err(()) => return None,
            }
        }
        out.push_str(&part[copied..]);
        Some(out)
    }
}

/// Why [`Vars::expand`] gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fail {
    /// More mixes than its cap.
    Mixes,
    /// The line's budget is spent, or a value is too long to read.
    Spent,
}

/// The values the parameters of one command may be read with (see
/// [`Vars::table`]).
struct Table {
    names: HashMap<String, Vec<Val<String>>>,
    args: Vec<Val<Vec<String>>>,
    zero: Vec<Val<String>>,
    /// How unquoted expansions are split.
    ifs: Ifs,
}

/// How unquoted expansions are split (see [`Vars::ifs`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ifs {
    /// On spaces, tabs and newlines.
    Default,
    /// On these characters.
    Known(String),
    /// Only known when it runs.
    Uncertain,
}

impl Table {
    /// How many values the parameter with choice key `key` may be read with.
    fn count(&self, key: &str) -> usize {
        match key {
            "@" => self.args.len(),
            "0" => self.zero.len().max(1),
            n => self.names.get(n).map_or(1, Vec::len),
        }
    }

    /// The choice keys `text` reads with more than one value, and how many
    /// each has.
    fn forks<'t>(&self, text: &'t str) -> Vec<(&'t str, usize)> {
        let mut forks: Vec<(&str, usize)> = Vec::new();
        for name in Vars::references(text) {
            let key = Vars::key(name);
            let n = self.count(key);
            if n > 1 && !forks.iter().any(|(k, _)| *k == key) {
                forks.push((key, n));
            }
        }
        forks
    }

    /// `value` written so the shell reads it back as the expansion gives it:
    /// inside double quotes, or unquoted (split on `IFS`, globs kept).
    fn render(&self, value: &str, double: bool) -> String {
        let ifs = match &self.ifs {
            Ifs::Known(ifs) if !double => Some(ifs),
            _ => None,
        };
        let mut out = String::with_capacity(value.len());
        for c in value.chars() {
            if ifs.is_some_and(|ifs| ifs.contains(c)) {
                out.push(' ');
                continue;
            }
            let special = if double { "\"`\\".contains(c) } else { "'\"`\\;&|<>()".contains(c) };
            if special {
                out.push('\\');
            }
            out.push(c);
        }
        out
    }
}

/// `args` as positional parameters: known when they hold at most
/// [`MAX_VALUE`] bytes, else only known when they run or a rail (see
/// [`too_long`]; review fixes 401 and 422).
fn capped(args: Vec<String>) -> Val<Vec<String>> {
    if args.iter().map(String::len).sum::<usize>() <= MAX_VALUE {
        Val::Known(args)
    } else if args.iter().any(|a| too_long::<()>(a) == Val::TooLong) {
        Val::TooLong
    } else {
        Val::Unknown
    }
}

/// The parameter a `$` just before `text` expands, and the length of its
/// spelling: `x`, `{x}`, a digit, `@`, `*` (not `${x:-y}` and other operators).
fn reference(text: &str) -> Option<(&str, usize)> {
    let ident = |s: &str| {
        let n = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(s.len());
        (n > 0 && !s.starts_with(|c: char| c.is_ascii_digit())).then_some(n)
    };
    if let Some(inner) = text.strip_prefix('{') {
        let close = inner.find('}')?;
        let name = &inner[..close];
        let simple = matches!(name, "@" | "*")
            || (!name.is_empty() && name.chars().all(|c| c.is_ascii_digit()))
            || ident(name) == Some(name.len());
        return simple.then_some((name, close + 2));
    }
    let c = text.chars().next()?;
    if c.is_ascii_digit() || matches!(c, '@' | '*') {
        return Some((&text[..1], 1));
    }
    ident(text).map(|n| (&text[..n], n))
}

/// Directories outside the workspace that the rails judge like it, learned
/// after the policy is built and shared by every holder of a clone: the
/// session's scratchpad (review fix M2, iteration 503), so `rm
/// <scratchpad>/a.py` is no rail while deletes elsewhere still are.
#[derive(Debug, Clone, Default)]
pub struct ExtraRoots(std::sync::Arc<std::sync::RwLock<Vec<String>>>);

impl ExtraRoots {
    /// Judge paths under `dirs` (and nothing else extra) like the workspace.
    /// A directory [`workspace_roots`] refuses (`/`, home) is left out.
    pub fn set(&self, dirs: &[&std::path::Path]) {
        let roots = dirs.iter().flat_map(|d| workspace_roots(d)).collect();
        *self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner) = roots;
    }

    /// `roots` followed by these.
    pub fn with(&self, roots: &[String]) -> Vec<String> {
        let extra = self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner);
        roots.iter().chain(extra.iter()).cloned().collect()
    }
}

/// The workspace root `root` as the rails compare it with absolute paths
/// (forward slashes, no trailing one, no `\\?\` prefix); empty for a root
/// that is a file system root (`/`, `C:\`), which would make every path inside.
///
/// Also empty when the root is the home directory or holds it: `~/.ssh` is
/// outside, so `/home/me/.ssh` must be too (review fix 383).
pub fn workspace_roots(root: &std::path::Path) -> Vec<String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .or_else(|| std::env::var_os("HOME"))
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from);
    roots_beside_home(root, home.as_deref())
}

/// [`workspace_roots`] with the home directory given.
fn roots_beside_home(root: &std::path::Path, home: Option<&std::path::Path>) -> Vec<String> {
    let Some(text) = root_text(root) else { return Vec::new() };
    if let Some(home) = home.and_then(root_text) {
        let n = text.len();
        let holds = home
            .get(..n)
            .is_some_and(|h| if super::CASE_INSENSITIVE_PATHS { h.eq_ignore_ascii_case(&text) } else { h == text })
            && (home.len() == n || home.as_bytes()[n] == b'/');
        if holds {
            return Vec::new();
        }
    }
    vec![text]
}

/// `root` as an absolute path with forward slashes and no trailing one, or
/// `None` for a relative path, a file system root or one with `..`.
fn root_text(root: &std::path::Path) -> Option<String> {
    let text = root.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).replace('\\', "/");
    let text = text.trim_end_matches('/');
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let named = text.split('/').skip(1).any(|c| !c.is_empty() && c != "." && c != "..");
    let absolute = text.starts_with('/') || drive;
    (absolute && named && !text.split('/').any(|c| c == "..")).then(|| text.to_string())
}

/// What is known where a simple command runs.
#[derive(Debug, Clone, Copy, Default)]
struct Cx<'a> {
    /// An earlier `cd` left the workspace, so relative paths are outside too.
    away: bool,
    /// Behind `xargs` or `parallel`: words read from stdin are targets, and
    /// nothing says where they lie (review fix 374).
    fed: bool,
    /// The workspace root (see [`target_risk`]).
    roots: &'a [String],
    /// `CDPATH` was set earlier on the line, so a `cd` may go anywhere
    /// (review fix 382).
    cdpath: bool,
    /// How many named levels below the workspace root an earlier `cd` went
    /// (`cd crates/x`: 2), so `..` climbs that far before it is outside
    /// (review fix 395).
    depth: usize,
    /// The commands walked may not run, or not in the shell they are part of
    /// (behind `then`, `do`, `||` …): what they set is only known when they
    /// run (review fix 403).
    uncertain: bool,
    /// Behind `xargs`, `parallel` or `find -exec`: a command word that is
    /// an expansion may be a program the input names (review fix S4,
    /// iteration 525).
    input: bool,
    /// That input is the paths a `find` of the workspace printed
    /// ([`workspace_find`]), so a program it names is one in the workspace.
    listed: bool,
    /// What is left of the line's [`MAX_GENERATED`] (none: no limit).
    budget: Option<&'a std::cell::Cell<usize>>,
    /// How deep in a `.git` directory an earlier `cd` went, if it went
    /// into one (see [`cd_git_level`]): review fix C2, iteration 538.
    git_level: Option<usize>,
    /// The text walked is the inside of `$((…))`: arithmetic, whose words
    /// are no commands (review fix S3, iteration 536).
    arithmetic: bool,
    /// The line may delete something (see [`line_deletes`]) after this
    /// command: a link to, or a move of, a path outside the workspace may be
    /// what it deletes (review fix 470).
    deletes: bool,
    /// The git history and hook rails, when the policy has them (GRAFT-0215).
    git: Option<GitRails>,
    /// Aliases `git config alias.NAME VALUE` saved earlier on the line, which
    /// later git commands resolve (GRAFT-0215; with `git` only).
    git_aliases: history::SavedAliases<'a>,
    /// The line so far gives a program through a variable git reads one from
    /// ([`sets_program_env`]): a git it runs inherits a git command's `-c`
    /// settings (GRAFT-0215, review fix, iteration 866; with `git` only).
    git_program_env: bool,
    /// The line so far points git at another global config
    /// ([`history::config_home_env`]: `HOME=/x`, `export XDG_CONFIG_HOME=/x`):
    /// review fix, iteration 875; with `git` only.
    git_config_home: bool,
    /// The line so far makes git run a program of its choosing to reach a
    /// remote ([`history::far_program_env`]: `GIT_SSH`, `GIT_EXEC_PATH` …):
    /// review fix, iteration 876; with `git` only.
    git_far_program: bool,
    /// The line so far gives git an editor that may edit a rebase's todo
    /// ([`sets_editor_env`]: `GIT_SEQUENCE_EDITOR`, `GIT_EDITOR`, `EDITOR`,
    /// `VISUAL` other than an everyday one): review fix, iteration 887; with
    /// `git` only.
    git_editor_env: bool,
    /// The line runs git and may run a part written earlier after a later
    /// one ([`reorders`]): a variable that changes git's config or programs
    /// asks wherever it is set (review fix, iteration 888; with `git` only).
    git_reorders: bool,
    /// The line so far points git at a git directory other than a `.git`
    /// with `GIT_DIR` (review fix, iteration 898; with `git` only).
    git_other_dir: bool,
    /// The values of the judged command's words holding an unquoted
    /// expansion ([`super::wrappers::split_values`]): review fix, iteration
    /// 900; with `git` only.
    git_split: &'a [String],
    /// The line may declare a nameref ([`declares_nameref`]): every quoted
    /// expansion of a judged git command may split (review fix, iteration
    /// 918; with `git` only).
    git_nameref: bool,
}

impl Cx<'_> {
    /// Takes `n` bytes of generated text from the line's budget; `false` once
    /// it is spent (review fix 401).
    fn spend(&self, n: usize) -> bool {
        let Some(left) = self.budget else { return true };
        match left.get().checked_sub(n) {
            Some(rest) => {
                left.set(rest);
                true
            }
            None => {
                left.set(0);
                false
            }
        }
    }
}

/// `value` and `pattern` below one of `roots` (a literal prefix ending at a
/// component), relative to it.
fn under_root<'v>(value: &'v str, pattern: &'v str, roots: &[String]) -> Option<(&'v str, &'v str)> {
    roots.iter().find_map(|root| {
        let n = root.len();
        let same = |a: &str| {
            if super::CASE_INSENSITIVE_PATHS { a.eq_ignore_ascii_case(root) } else { a == root }
        };
        if !same(value.get(..n)?) || !same(pattern.get(..n)?) {
            return None;
        }
        let (v, p) = (&value[n..], &pattern[n..]);
        (v.is_empty() || v.starts_with('/')).then(|| (v.trim_start_matches('/'), p.trim_start_matches('/')))
    })
}

/// Judges `command`, leaving in `cx` what is known at its end (a `cd` out of
/// the workspace, `CDPATH` set), which the caller carries on when `command`
/// runs in the same shell (review fix 382).
fn walk(command: &str, cx: &mut Cx<'_>, vars: &mut Vars, depth: usize) -> Option<&'static str> {
    // Past the depth limit nothing is read, so nothing is known about what
    // runs: a rail whatever the text names (review fix, iteration 513: the
    // old fallback checked destructive verbs only, so `kill -9 -1` six
    // substitutions deep was allowed). Wrappers count apart, with a limit of
    // their own (review fix M2, iteration 532).
    if depth % WRAPPER > MAX_LEVELS || depth / WRAPPER > MAX_WRAPPERS {
        return Some(TOO_DEEP);
    }
    // A script run by `sh -c`, `eval`, `timeout` … is a line of its own: a
    // finder piped or captured there feeds its `kill` (`sh -c 'pgrep node |
    // xargs kill'`); on the outer line its `|` was quoted (review fix 418).
    if depth > 0 {
        vars.finds = vars.finds || captures_pids(command);
        vars.pid_reads = vars.pid_reads && only_pid_reads(command);
        // `sh -c 'ln -s .git g; cp x g/hooks/p'` (review fix S4, iteration
        // 546).
        let links = git_links(command);
        if !links.is_empty() {
            Rc::make_mut(&mut vars.git_links).extend(links);
        }
    }
    // Command and process substitutions start new commands: each is walked on
    // its own and stands for a word only known when it runs in the outer one
    // (review fix 373: flattening them left `rm -r $(echo ~)` the target `$`).
    // They run in a subshell, so what they learn stays there.
    let (outer, inner) = lift_substitutions(command, *cx);
    // Under the git rails a substitution is judged with what the line sets
    // anywhere for git, as it is walked before the parts around it
    // (`HOME=/x; y=$(git push)`, `export GIT_SEQUENCE_EDITOR=./e; echo
    // "$(git rebase -i HEAD~1)"`): review fix, iteration 888.
    let mut inner_cx = *cx;
    if cx.git.is_some() && !inner.is_empty() {
        for part in split_quoted(&flatten_groups(&outer)) {
            let persistent: Vec<(String, String)> =
                assignment_texts(part).into_iter().filter(|a| !a.scoped).map(|a| (a.value, a.raw)).collect();
            inner_cx.git_config_home |= history::config_home_env(&persistent);
            inner_cx.git_far_program |= history::far_program_env(&persistent);
            inner_cx.git_program_env |= sets_program_env(part);
            inner_cx.git_editor_env |= sets_editor_env(part);
        }
    }
    for inner in &inner {
        // `$((…))` is lifted as `$(` around `(…)`; bash never runs it.
        let arithmetic = inner.starts_with('(') && inner.ends_with(')');
        let mut nested = Cx { arithmetic, ..inner_cx };
        if let Some(why) = walk(inner, &mut nested, &mut vars.clone(), depth + 1) {
            return Some(why);
        }
        // `echo $((HOME=1)); git status`: arithmetic runs in this shell, so
        // what it sets for git stays (review fix, iteration 888).
        if arithmetic {
            cx.git_config_home |= nested.git_config_home;
            cx.git_far_program |= nested.git_far_program;
        }
    }
    // Subshells and groups: `(cd / && rm -r etc)`, `{ cd ~; rm -r x; }`.
    let (flat, marks) = flatten_groups_marked(&outer);
    let parts = split_quoted(&flat);
    let offset = |s: &str| s.as_ptr() as usize - flat.as_ptr() as usize;
    // The separators as written: a group that opens joins what follows to
    // the command before it (`a && (b)`); a brace group runs in this shell, so
    // its `}` and the `;` it needs before it join too (`{ cd sub; } && b`);
    // a subshell's `)` ends what was done in it, like a `;`.
    let mut written = flat.clone().into_bytes();
    for &(at, c) in &marks {
        if c != ')' {
            written[at] = b' ';
        }
        if c == '}'
            && let Some(end) = written[..at].iter().rposition(|b| !b.is_ascii_whitespace())
            && matches!(written[end], b';' | b'\n')
        {
            written[end] = b' ';
        }
    }
    let written = String::from_utf8(written).unwrap_or_default();
    let gap = |k: usize| {
        let from = k.checked_sub(1).map_or(0, |j| offset(parts[j]) + parts[j].len());
        let to = parts.get(k).map_or(flat.len(), |p| offset(p));
        Sep::of(written.get(from..to).unwrap_or(";"))
    };
    let mut groups = 0i64;
    let mut marks_before = marks.iter().peekable();
    // The last part that names a delete, and whether a substitution does:
    // a command before it may be followed by a delete (review fix 470).
    let outer_deletes = cx.deletes;
    let inner_deletes = inner.iter().any(|text| line_deletes(text));
    let last_delete = parts.iter().rposition(|p| line_deletes(p));
    // Each part's own substitutions, in order, when every stand-in on the
    // line is one `lift_substitutions` left (review fix C5/P1, iteration
    // 550: a lone `$(…)` walked every substitution of the line, so `$(echo
    // a); `×1000 took a second and then ran out of budget).
    let aligned = stand_ins(&flat) == inner.len();
    let line_printed = std::cell::OnceCell::new();
    let mut seen = 0;
    // What the git rails knew before a prefix (`HOME=/x cargo test`) that
    // goes with its own command (review fix, iteration 889).
    let mut scoped_env: Option<(bool, bool)> = None;
    for (k, part) in parts.iter().enumerate() {
        if let Some((home, far)) = scoped_env.take() {
            (cx.git_config_home, cx.git_far_program) = (home, far);
        }
        let count = if aligned { stand_ins(part) } else { 0 };
        let own = if aligned { inner.get(seen..seen + count) } else { None };
        seen += count;
        cx.deletes = outer_deletes || inner_deletes || last_delete.is_some_and(|last| k < last);
        // Whether the command runs whenever the line gets there, in this
        // shell: not in a group or function body, after `&&` or `||`, in a
        // pipeline or the background (review fix 403).
        while let Some(&&(at, c)) = marks_before.peek()
            && at < offset(part)
        {
            groups += if matches!(c, '(' | '{') { 1 } else { -1 };
            marks_before.next();
        }
        let (before, after) = (gap(k), gap(k + 1));
        let certain = !cx.uncertain
            && groups == 0
            && !(before.and || before.or || before.pipe)
            && !(after.pipe || after.background);
        // A `cd` holds for what it chains to with `&&` and no further: after
        // `;`, `||`, `|`, `&` or the end of its group it may not have run, or
        // not in this shell (`cd nosuchdir; rm -r ../x`, `(cd sub); rm -r
        // ../x`), so `..` counts from the root again (review fix 402).
        if k > 0 && !gap(k).chains() {
            cx.depth = 0;
        }

        // The part before, when it pipes its output into this one.
        let piped = k
            .checked_sub(1)
            .map(|j| parts[j])
            .filter(|prev| flat.get(offset(prev) + prev.len()..offset(part)).is_some_and(|s| s.trim() == "|"));
        // `ls /bin/k*; !$ -9 -1`: a history expansion, not `!` negating a
        // pipeline, is the command word (review fix 520).
        if vars.reaches
            && let Some(first) = split_words(part.trim()).first()
            && first.starts_with('!')
            && recalls_earlier_words(&(first.to_string(), first.to_string()))
        {
            return Some(FROM_INPUT);
        }
        let part = part.trim().trim_start_matches('!').trim();
        // A reading the expansion left as written has this part's own
        // substitutions; one where a variable brought a stand-in in, any of
        // the line's.
        let substs = |reading: &str| match own {
            Some(texts) if reading == part => Substs { texts, own: true, line_printed: &line_printed },
            _ => Substs { texts: &inner, own: false, line_printed: &line_printed },
        };
        // Variables set earlier on the line stand for their values (review
        // fix 387); one that may hold more than one value is read with each
        // (review fix 422: `true && F=~/.bashrc; rm $F`), and what the
        // readings leave is joined.
        //
        // A command that never runs its words (`echo`, `cp`, `grep` …) is
        // judged once, unexpanded: no value of its variables makes it
        // destroy or signal anything (review fix 443).
        // `BASH_ALIASES[x]='rm -r'` defines an alias (review fix 463).
        if part.contains("BASH_ALIASES") {
            return Some(ALIAS);
        }
        // `MANPAGER='rm -r ~' man ls`, `export GIT_EDITOR='pkill node'`: a
        // variable a program reads a command from (review fix 469). Under
        // the git history rails every such value is judged, so a push in
        // `GIT_EDITOR='git push -f origin x #'` is seen, and one that can't
        // be read asks (GRAFT-0215, review fix, iteration 867).
        if cx.git.is_some() && sets_program_env(part) {
            cx.git_program_env = true;
        }
        // `GIT_SEQUENCE_EDITOR="sed -i '1i exec …'" git rebase -i`: an
        // editor that may add `exec` lines to a rebase's todo (review fix,
        // iteration 887).
        if cx.git.is_some() && sets_editor_env(part) {
            cx.git_editor_env = true;
        }
        // `HOME=/x git push`, `export XDG_CONFIG_HOME=/x`, `env GIT_SSH=./x
        // git fetch`, `read HOME`, `printf -v HOME …`: sticky for the rest
        // of the line, as an export may reach a later git (review fixes,
        // iterations 875, 876 and 888), except a prefix or `env` word of a
        // command other than a special builtin or a function the line
        // defines, which goes with that command (`HOME=/tmp/t cargo test &&
        // git status`; review fix, iteration 889).
        if cx.git.is_some() {
            let texts = assignment_texts(part);
            let pairs = |scoped: bool| -> Vec<(String, String)> {
                texts
                    .iter()
                    .filter(|a| (a.scoped && vars.functions.is_empty()) == scoped)
                    .map(|a| (a.value.clone(), a.raw.clone()))
                    .collect()
            };
            let (persistent, scoped) = (pairs(false), pairs(true));
            let (home, far) = (history::config_home_env(&persistent), history::far_program_env(&persistent));
            if cx.git_reorders && (home || far) {
                return Some(if home { history::CONFIG_HOME } else { history::REMOTE_PROGRAM });
            }
            cx.git_config_home |= home;
            cx.git_far_program |= far;
            // `GIT_DIR=m git push`, `export GIT_DIR=m` (review fix,
            // iteration 898); sticky, whatever command it prefixes.
            cx.git_other_dir |= texts
                .iter()
                .any(|a| a.value.split_once('=').is_some_and(|(n, v)| n == "GIT_DIR" && !history::dot_git(v)));
            let kept = (cx.git_config_home, cx.git_far_program);
            cx.git_config_home |= history::config_home_env(&scoped);
            cx.git_far_program |= history::far_program_env(&scoped);
            if (cx.git_config_home, cx.git_far_program) != kept {
                scoped_env = Some(kept);
            }
            // `read GIT_EDITOR`, `printf -v GIT_SEQUENCE_EDITOR …`: a
            // program only known when it runs.
            for (name, _) in
                persistent.iter().filter_map(|(v, _)| v.split_once('=')).filter(|(_, v)| *v == SET_AT_RUNTIME)
            {
                if name == ANY_NAME || names_a_command(name) {
                    cx.git_program_env = true;
                }
                if name == ANY_NAME || name.contains("EDITOR") || name == "VISUAL" {
                    cx.git_editor_env = true;
                }
            }
        }
        for word in text_words(part) {
            if let Some((name, value)) = word.split_once('=')
                && names_a_command(name)
                && (mentions_verb(value) || signals::mentions_any_signaller(value) || cx.git.is_some())
            {
                if cx.git.is_some() && command_args(value).is_none() {
                    return Some(history::UNINSPECTABLE_GIT);
                }
                if let Some(why) = walk(value, &mut { *cx }, &mut vars.clone(), depth + 1) {
                    return Some(why);
                }
            }
        }
        // `gh alias set k '!kill -9 -1'`, `git config alias.k '!rm -r ~'`:
        // a shell alias is judged as a script (review fix 521); one read
        // from stdin is a rail where the line reaches out.
        //
        // The alias runs with arguments the line doesn't show (git appends
        // them to a `!` alias, gh passes them as `$1`…), so the body is
        // walked with unknown positional parameters, and one that names a
        // destructive verb or a signaller is a rail whatever it reads
        // (review fix S1, iteration 522: `git -c alias.k='!rm -rf' k ~`).
        for script in alias_scripts(part) {
            match script {
                Some(script) => {
                    let mut nested = vars.clone();
                    (nested.zero, nested.args) = (vec![Val::Unknown], vec![Val::Unknown]);
                    if let Some(why) = walk(&script, &mut { *cx }, &mut nested, depth + 1) {
                        return Some(why);
                    }
                    if mentions_verb(&script) || signals::mentions_any_signaller(&script) {
                        return Some(ALIAS);
                    }
                }
                // Read from stdin or a file (review fix S2, iteration 523:
                // always, not only where the line reaches out).
                None => return Some(ALIAS),
            }
        }
        // `GIT_CONFIG_KEY_0=alias.k GIT_CONFIG_VALUE_0='!rm -rf ~' git k`,
        // `git --config-env=alias.k=K k`: git config from the environment
        // (review fix S3, iteration 524).
        if env_git_config(part) {
            return Some(GIT_CONFIG);
        }
        // `GIT_CONFIG_KEY_0=remote.origin.push GIT_CONFIG_VALUE_0=+HEAD:main
        // git push` (GRAFT-0215).
        if cx.git.is_some() && env_push_config(part) {
            return Some(history::REWRITES);
        }
        // `git config core.fsmonitor 'kill -9 -1'`, `printf '[alias]…' >>
        // .git/config`: configuration every later git command reads
        // (review fix C3, iteration 529).
        if persistent_git_programs(part) {
            return Some(GIT_CONFIG);
        }
        // `git -c core.pager='rm -r ~' log` (review fix 482).
        for value in git_program_settings(part) {
            if (mentions_verb(&value) || signals::mentions_any_signaller(&value))
                && let Some(why) = walk(&value, &mut { *cx }, &mut vars.clone(), depth + 1)
            {
                return Some(why);
            }
        }
        // Under the git history rails every program value of a git command
        // (`-c core.editor=…`, `GIT_EDITOR=…`, `git grep -O'CMD'`) is
        // judged like a command line, and one that can't be read asks: `git
        // -c core.editor='git push -f origin x #' commit` (GRAFT-0215, review
        // fix, iteration 867).
        if cx.git.is_some() {
            let programs = git_call(part).map(|call| call.programs).unwrap_or_default();
            for value in programs.into_iter().flatten().chain(git_grep_pagers(part)) {
                if command_args(&value).is_none() {
                    return Some(history::UNINSPECTABLE_GIT);
                }
                if let Some(why) = walk(&value, &mut { *cx }, &mut vars.clone(), depth + 1) {
                    return Some(why);
                }
            }
        }
        // In a line that defines a function, a command that destroys or
        // signals what the positional parameters name may be a function body
        // its callers pass anything (`f() { kill "$@"; }; f -1`): review fix
        // 464.
        if !vars.functions.is_empty() && reads_positional(part) {
            if mentions_verb(part) {
                return Some(DELETES);
            }
            if signals::mentions_any_signaller(part) {
                return Some(signals::SIGNALS);
            }
        }
        // A command named like one the line defines as a function may run
        // its body instead (review fix 464).
        if vars.functions.is_empty() && inert(part) {
            // What it would print still counts against the line's budget.
            if !cx.spend(vars.widest(part)) {
                return Some(TOO_LARGE);
            }
            if let Some(why) = step(part, piped, substs(part), certain, cx, vars, depth) {
                return Some(why);
            }
            continue;
        }
        // Only assignments: each name may hold each value its own word reads
        // with, found without walking every reading (review fix 442).
        match vars.assign_only(part, certain, cx) {
            Some(Ok(())) => continue,
            Some(Err(why)) => return Some(why),
            None => {}
        }
        // Split on an `IFS` only known when it runs, any value may be any
        // command (review fix 462).
        if vars.splits_unknown(part) {
            return Some(SPLIT);
        }
        let readings = match vars.expand(part, *cx, MAX_VARIANTS, true) {
            Ok(readings) => readings,
            Err(Fail::Spent) => return Some(TOO_LARGE),
            // More mixes than can be read: a rail when the command may
            // destroy, signal or change the shell, else read once (review
            // fix 443: four names of three values each made `echo` a rail).
            Err(Fail::Mixes) => match vars.harmless_reading(part, *cx) {
                Some(reading) => vec![reading],
                None => return Some(TOO_LARGE),
            },
        };
        if let [part] = readings.as_slice() {
            if let Some(why) = step(part, piped, substs(part), certain, cx, vars, depth) {
                return Some(why);
            }
            continue;
        }
        // Each reading starts from a copy: fold the names set since the last
        // copy first, so the copies don't each fold (and copy) them again,
        // and charge each reading a fixed cost (review fix 442: 63 values
        // read by many assignments took seconds).
        vars.names.fold();
        let (base_cx, base_vars) = (*cx, vars.clone());
        for (n, part) in readings.iter().enumerate() {
            if !cx.spend(READING_COST) {
                return Some(TOO_LARGE);
            }
            let (mut c, mut v) = (base_cx, base_vars.clone());
            if let Some(why) = step(part, piped, substs(""), certain, &mut c, &mut v, depth) {
                return Some(why);
            }
            if n == 0 {
                (*cx, *vars) = (c, v);
            } else {
                cx.away = cx.away || c.away;
                cx.cdpath = cx.cdpath || c.cdpath;
                cx.depth = cx.depth.min(c.depth);
                vars.merge(&v);
            }
        }
    }
    if let Some((home, far)) = scoped_env {
        (cx.git_config_home, cx.git_far_program) = (home, far);
    }
    cx.deletes = outer_deletes;
    None
}

/// Judges the simple command `part` (variables expanded) of a line [`walk`]
/// reads, and learns what it sets: `piped` is the command whose output feeds
/// it, `inner` its substitutions (see [`Substs`]), `certain` whether it runs
/// whenever the line gets there, in this shell.
fn step(
    part: &str,
    piped: Option<&str>,
    inner: Substs<'_>,
    certain: bool,
    cx: &mut Cx<'_>,
    vars: &mut Vars,
    depth: usize,
) -> Option<&'static str> {
    let Some(args) = command_args(part) else {
        if mentions_verb(part) {
            return Some(UNINSPECTABLE);
        }
        if signals::mentions_signaller(part) {
            return Some(signals::SIGNALS);
        }
        return (cx.git.is_some() && history::mentions(part)).then_some(history::UNINSPECTABLE_GIT);
    };
    // `/bin/r[m] -r ~`, `/usr/bin/pkil? node`: a glob that may name a judged
    // program is also judged as each such program (review fix 467).
    for resolved in glob_readings(&args) {
        if let Some(why) =
            judge(&resolved, *cx).or_else(|| signals::signal_risk(&resolved, cx.fed, vars.finds, vars.pid_reads))
        {
            return Some(why);
        }
    }
    // `alias x='rm -r'`: the shell expands it in later lines of the same
    // script, where it reads as another command (review fix 463); unless
    // each definition only lists, prints or searches (review fix 483:
    // `alias ll='ls -la'`).
    if args.first().is_some_and(|(v, _)| program(v) == "alias")
        && args[1..].iter().any(|(v, _)| v.split_once('=').is_some_and(|(name, value)| !harmless_alias(name, value)))
    {
        return Some(ALIAS);
    }
    // `CDPATH=/ cd etc`, `export CDPATH=/; cd etc`: a `cd` may go anywhere
    // from here on (review fix 382).
    // So may one after `shopt -s cdable_vars` (`cd etc` goes to `$etc`),
    // a shell reading `BASH_ENV`, or `source`/`.` or `eval` of text only
    // known when it runs, which may set `CDPATH` (review fix 421); not a
    // virtualenv's activate script in the workspace (review fix 446).
    let unknown_code = match args.first().map(|(v, _)| program(v)).as_deref() {
        Some("source" | ".") => !activates_virtualenv(&args[1..]),
        Some("eval") => args[1..].iter().any(|(_, p)| p.contains(ANY)),
        _ => false,
    };
    cx.cdpath = cx.cdpath || ["CDPATH", "cdable_vars", "BASH_ENV"].iter().any(|n| part.contains(n)) || unknown_code;
    // A command only known when it runs (`$x`, `eval "$x"` of a variable
    // not set on the line) may be any text on the line that names a
    // destructive verb (review fix 387).
    let dynamic = |w: &Word| w.1.contains(ANY) && !from_environment(w, vars);

    let unknown_command = args.first().is_some_and(dynamic)
        || (args.first().is_some_and(|w| program(&w.0) == "eval") && args[1..].iter().any(dynamic));
    if vars.mentions && unknown_command {
        return Some(UNINSPECTABLE);
    }
    if vars.git_mentions && unknown_command {
        return Some(history::UNINSPECTABLE_GIT);
    }
    if args.first().is_some_and(|w| w.1.contains(ANY))
        && let Some(why) = runtime_command(&args, part, inner, cx, vars, depth)
    {
        return Some(why);
    }
    // `ls /bin/k* | xargs -I{} {} -9 -1`, `… | xargs -I% sh -c '% -9 -1'`:
    // behind `xargs`, `parallel` or `find -exec` a command word from the
    // input (or any expansion) may be any program the line lists, finds or
    // globs (review fix 519). It is a rail on any line (review fix C1,
    // iteration 525: `compgen -c | grep ^kil | xargs -I{} {} -9 -1` named
    // nothing outside), unless the input is a `find` of the workspace.
    if (cx.fed || cx.input) && !cx.listed && args.first().is_some_and(|w| w.1.contains(ANY)) {
        return Some(FROM_INPUT);
    }
    // `ls /bin/k*; $_ -9 -1`, `ls /bin/k*; !$ -9 -1`: a command word taken
    // from an earlier command's words (review fix 520); `$_` on any line
    // (review fix S4, iteration 527: `compgen -c | grep ^kil; $_ -9 -1`
    // reached nothing outside). `ls /bin/k* | while read p; do "$p" -9 -1;
    // done`, `for p in $(ls /bin/k*); do $p -9 -1; done`: a loop or `read`
    // variable the line can't follow as the command word (review fix S4,
    // iteration 527).
    if args.first().is_some_and(|w| {
        (recalls_earlier_words(w) && (vars.reaches || recalls_last_word(w))) || bound_reference(&w.0, &vars.input_names)
    }) {
        return Some(FROM_INPUT);
    }
    // `ls /bin/k* | awk '{system($0 " -9 -1")}'`, `python -c
    // 'os.system(…)'`: interpreter code that runs commands (review fix S4,
    // iteration 526).
    if interpreter_runs_commands(&args) {
        return Some(INTERPRETED);
    }
    // `GIT_WORK_TREE=$HOME git clean -fd` is `git --work-tree=$HOME clean
    // -fd`; set elsewhere on the line, it is only known when it runs
    // (review fix C5, iteration 539).
    let moved: Vec<Word>;
    let judged = match git_work_tree(&args, part, vars) {
        Some(tree) => {
            moved = std::iter::once(args[0].clone())
                .chain(std::iter::once(tree))
                .chain(args[1..].iter().cloned())
                .collect();
            &moved
        }
        None => &args,
    };
    let split = if cx.git.is_some() { super::wrappers::split_values(part, cx.git_nameref) } else { Vec::new() };
    if let Some(why) = judge(judged, Cx { git_split: &split, ..*cx }) {
        return Some(why);
    }
    // `cp x .git/hooks/p`, `printf '[alias]…' >> .git/config` (review fixes
    // C3, iteration 529, and C2/C4, iteration 538).
    if writes_git_config(&args, part, *cx, vars.mentions_git, &vars.git_links) {
        return Some(GIT_CONFIG);
    }
    // `printf '[remote "origin"]\n\tmirror = true\n' >> m/config && git
    // --git-dir=m push` mirror-pushed (git 2.43): a bare repository's config
    // is `<dir>/config` (review fix, iteration 898).
    if vars.git_elsewhere && writes_repo_config(&args, part, vars.git_mentions) {
        return Some(history::OTHER_REPO);
    }
    // Processes signalled beyond the command's own (GRAFT-0195); a loop or
    // `read` variable on a line that keeps a finder's output holds pids
    // found by name (review fix 444).
    let found: Vec<Word>;
    let signalled = if vars.finds && args.iter().any(|(v, _)| bound_reference(v, &vars.bound)) {
        found =
            args.iter()
                .map(|(v, p)| {
                    if bound_reference(v, &vars.bound) {
                        (SUBST.to_string(), p.clone())
                    } else {
                        (v.clone(), p.clone())
                    }
                })
                .collect();
        &found
    } else {
        &args
    };
    if let Some(why) = signals::signal_risk(signalled, cx.fed, vars.finds, vars.pid_reads) {
        return Some(why);
    }
    vars.learn(part, &args, certain);
    change_directory(&args, cx);
    // `command -v pkill` looks the name up (review fix 404).
    let lookup = args.first().is_some_and(|(v, _)| program(v) == "command")
        && args[1..].iter().take_while(|(v, _)| v.starts_with('-')).any(|(v, _)| v.contains(['v', 'V']));
    if lookup {
        return None;
    }
    let (unwrapped, wrappers) = super::wrappers::unwrap_counted(part);

    // A shell, `source`, `eval` or `at` that runs code from a pipe, a
    // here-string or a substitution runs what feeds it (review fix 388).
    if reads_code(&args, &unwrapped) {
        let mut feeds = here_strings(part).into_iter().map(Some).collect::<Vec<_>>();
        if let Some(prev) = piped {
            let Ok(prevs) = vars.expand(prev.trim(), *cx, MAX_VARIANTS, true) else { return Some(TOO_LARGE) };
            let texts: Vec<Option<String>> = prevs.iter().map(|prev| printed(prev)).collect();
            // `ls /bin/k* | sed 's/$/ -9 -1/' | sh`: text generated by
            // another program, or printed from expansions (`echo "$CMD" |
            // sh`), is a script nothing can read; on any line a rail (review
            // fix S4, iteration 526). `cat script.sh | sh` runs a workspace
            // file, like `sh script.sh`.
            let files = prevs.iter().all(|prev| cats_workspace_files(prev));
            if !files && texts.iter().any(|t| t.as_ref().is_none_or(|t| t.contains(['$', '`', ANY]))) {
                return Some(GENERATED);
            }
            feeds.extend(texts);
        }
        if part.contains(SUBST_MARK) {
            feeds.extend(inner.texts.iter().map(|text| printed(text)));
        }
        // More output than can be read (review fix 401).
        if feeds.iter().flatten().any(|text| text.len() > MAX_PRINTED || !cx.spend(text.len())) {
            return Some(TOO_LARGE);
        }
        if feeds.is_empty() || feeds.iter().any(Option::is_none) {
            if vars.line_verb {
                return Some(UNINSPECTABLE);
            }
            if vars.git_mentions {
                return Some(history::UNINSPECTABLE_GIT);
            }
        } else {
            for text in feeds.iter().flatten() {
                if let Some(why) = walk(text, &mut { *cx }, &mut vars.clone(), depth + 1) {
                    return Some(why);
                }
            }
        }
    }
    // A wrapper's command (`timeout 5 X`, `nice X`, `env A=1 X`, `xargs X`,
    // a group or function body) is the rest of this text: it costs a wrapper
    // step, not a nesting level, which a script (`sh -c`, `eval`) does
    // (review fix M2, iteration 532).
    let level = if matches!(unwrapped, Unwrapped::Payload(_)) { WRAPPER * wrappers } else { 1 };
    match unwrapped {
        Unwrapped::Plain => {
            if let Some(why) = recall(&args, *cx, vars, depth) {
                return Some(why);
            }
        }
        Unwrapped::Payload(inner) | Unwrapped::Script(inner) => {
            // A part of only assignments and redirections (`FOO=1 > out.txt`)
            // has no command word (review fix 400).
            let feeder = args.first().map(|a| program(&a.0)).unwrap_or_default();
            let feeds = matches!(feeder.as_str(), "xargs" | "parallel");
            // `xargs < list.txt`: only redirections (no assignment, which
            // xargs would run as a program, and no here-string), so `xargs`
            // runs `echo` with the words it reads.
            let echoes = feeder == "xargs"
                && inner.strip_suffix(&format!(" {ANY}")).is_some_and(|text| {
                    !text.trim().is_empty()
                        && !text.contains(['=', ANY])
                        && !text.contains("<<")
                        && command_args(text).is_some_and(|words| words.is_empty())
                });
            let inner = if echoes { format!("echo {ANY}") } else { inner };
            // `echo -1 | xargs kill -9`, `xargs kill <<< -1`: a `kill` fed
            // literal text reads that text; one fed a file (`cat pids |
            // xargs kill`, `xargs kill < pids`) reads it like `kill $(cat
            // pids)`; any other input is a target only known when it runs
            // (review fix C1, iteration 537).
            let kills = feeder == "xargs"
                && command_args(&inner).is_some_and(|a| a.first().is_some_and(|w| program(&w.0) == "kill"));
            let inner = match literal_feed(part, piped) {
                Some(words) if kills => inner.replace(ANY, &words),
                None if kills && feeds_file(part, piped) => inner.replace(ANY, SUBST),
                _ => inner,
            };
            let fed = cx.fed || feeds;
            // Review fix S4 (iteration 525): `find -exec sh -c '"$0" -9 -1'
            // {} \;` names its program by input too; a `find` of the
            // workspace, or one piped into `xargs`, lists workspace paths.
            let input = cx.input || fed || feeder == "find";
            // Not after a `cd` out of the workspace (`cd /bin && find .`).
            let here = !cx.away && !cx.cdpath;
            let listed = match feeder.as_str() {
                _ if cx.input || cx.fed => cx.listed,
                "find" => here && workspace_find(part),
                _ if feeds => here && piped.is_some_and(workspace_find),
                _ => false,
            };
            // What runs behind a reserved word other than `if` and `time`
            // (`then`, `do`, `else`, a `case` arm) may not run, or run
            // again; a new process keeps nothing (review fix 403).
            let same = same_shell(&args);
            let conditional = same
                && !matches!(
                    args.first().map(|(v, _)| v.as_str()),
                    Some("if" | "time" | "eval" | "command" | "builtin")
                );
            let uncertain = same && (cx.uncertain || !certain || conditional);
            let mut nested = Cx { fed, input, listed, uncertain, ..*cx };
            // `env -C DIR`, `env --chdir=DIR` run the command there like
            // a `cd` (review fix 391).
            if let Some(dir) = env_chdir(&args) {
                let cd = [("cd".to_string(), "cd".to_string()), dir];
                change_directory(&cd, &mut nested);
            }
            let mut nested_vars = vars.clone();
            // `sh -c 'shred -u "$0"' ~/.bashrc`: the words after the
            // script are `$0`, `$1`… (review fix 396).
            if let Some(params) = shell_script_args(part).map(capped) {
                (nested_vars.zero, nested_vars.args) = match params {
                    Val::Known(params) => {
                        let mut params = params.into_iter();
                        let zero = params.next().map_or(Val::Unknown, Val::Known);
                        (vec![zero], vec![Val::Known(params.collect())])
                    }
                    Val::Unknown => (vec![Val::Unknown], vec![Val::Unknown]),
                    Val::TooLong => (vec![Val::TooLong], vec![Val::TooLong]),
                };
            }
            if let Some(why) = walk(&inner, &mut nested, &mut nested_vars, depth + level) {
                return Some(why);
            }
            // `if cd ~`, `eval cd /`, `time cd /` move this shell; `sh -c`,
            // `xargs`, `timeout` and the like start a new process.
            if same {
                cx.away = cx.away || nested.away;
                cx.cdpath = cx.cdpath || nested.cdpath;
                cx.depth = nested.depth;
                *vars = nested_vars;
                // `eval 'export HOME=/x'; git push`, `if read HOME; then git
                // push; fi`: what it sets stays for the line (GRAFT-0215,
                // review fix, iteration 888).
                cx.git_program_env |= nested.git_program_env;
                cx.git_editor_env |= nested.git_editor_env;
                cx.git_config_home |= nested.git_config_home;
                cx.git_far_program |= nested.git_far_program;
            }
        }
        Unwrapped::Opaque => {
            // `find /bin -name 'k*' -exec {} -9 -1 \;`, `ls /bin/k* |
            // parallel`: a program named by the input (review fix S4,
            // iteration 525).
            if names_program_by_input(&args, part, *cx) {
                return Some(FROM_INPUT);
            }
            if mentions_verb(part) {
                return Some(UNINSPECTABLE);
            }
            if signals::mentions_signaller(part) {
                return Some(signals::SIGNALS);
            }
            if cx.git.is_some() && history::mentions(part) {
                return Some(history::UNINSPECTABLE_GIT);
            }
        }
    }
    None
}

/// The words a literal here-string of `part`, or a literal `echo`/`printf`
/// piped into it (`piped`), feed to its stdin, joined by spaces; `None`
/// when there is none or one expands anything (review fix C1, iteration
/// 537).
fn literal_feed(part: &str, piped: Option<&str>) -> Option<String> {
    let strings = here_strings(part);
    let text = if strings.is_empty() { printed(piped?.trim())? } else { strings.join(" ") };
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!words.is_empty() && !words.contains(['$', '`', ANY])).then_some(words)
}

/// Whether the stdin of `part` is a file or the shell's own jobs: a `cat`,
/// `head` or `tail` of named files, or `jobs -p`, piped into it (`piped`),
/// or a `<` redirect without a pipe
/// (review fix C1, iteration 537).
fn feeds_file(part: &str, piped: Option<&str>) -> bool {
    let plain = |text: &str| !text.contains(['$', '`', ANY, '|', '<', '>']);
    // `xargs -a pids kill`, `xargs --arg-file=pids kill`: the file, read
    // like `xargs kill < pids` (review fix C4, iteration 551).
    let words: Vec<&str> = part.split_whitespace().collect();
    let options = words.iter().position(|w| program(w) == "xargs").map_or(&[][..], |at| {
        let end = words[at + 1..].iter().position(|w| program(w) == "kill").map_or(words.len(), |k| at + 1 + k);
        &words[at + 1..end]
    });
    let named = |file: Option<&&str>| file.is_some_and(|f| !f.is_empty() && plain(f));
    if options.iter().enumerate().any(|(k, w)| match *w {
        "-a" | "--arg-file" => named(options.get(k + 1)),
        _ => named(w.strip_prefix("--arg-file=").or_else(|| w.strip_prefix("-a").filter(|f| !f.is_empty())).as_ref()),
    }) {
        return true;
    }
    match piped {
        Some(prev) => {
            let prev = prev.trim();
            plain(prev)
                && prev
                    .split_whitespace()
                    .next()
                    .is_some_and(|w| matches!(program(w).as_str(), "cat" | "head" | "tail" | "jobs"))
                && prev.split_whitespace().count() > 1
        }
        None => part.split_whitespace().any(|w| {
            let target = w.trim_start_matches(|c: char| c.is_ascii_digit());
            target.starts_with('<')
                && !target.starts_with("<<")
                && !target.starts_with("<(")
                && !target.starts_with("<&")
        }),
    }
}

/// Whether the simple command `args` (as written in `part`), which
/// [`unwrap`] found opaque, runs a program its input names: `find … -exec
/// {} …` (`-execdir`, `-ok`, `-okdir`; not over the workspace, see
/// [`workspace_find`]) or GNU `parallel` with no command, a command from
/// `-I`, or arguments from a file (review fix S4, iteration 525).
fn names_program_by_input(args: &[Word], part: &str, cx: Cx<'_>) -> bool {
    match args.first().map(|a| program(&a.0)).as_deref() {
        Some("find") => {
            args.windows(2)
                .any(|w| matches!(w[0].0.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") && w[1].0.contains("{}"))
                && !(!cx.away && !cx.cdpath && workspace_find(part))
        }
        // An `xargs` option this doesn't know (`--repl=X`, an abbreviation)
        // may name the replacement string (review fix C2, iteration 528).
        Some("parallel" | "xargs") => true,
        _ => false,
    }
}

/// Whether `part` is a `find` whose output is only paths in the workspace:
/// every starting point is `.` or starts with `./` (none: `.`), with no
/// `..`, expansion, `-L`/`-H`/`-follow` (links followed out) or action that
/// prints other text (`-printf`, `-ls`, `-fprint` …): review fix C1,
/// iteration 525. A program named by such a path is one in the workspace.
fn workspace_find(part: &str) -> bool {
    let Some(args) = command_args(part.trim()) else { return false };
    let Some(((name, _), rest)) = args.split_first() else { return false };
    if program(name) != "find" {
        return false;
    }
    let expression = |v: &str| v.starts_with('-') || matches!(v, "(" | ")" | "!" | ",");
    let starts = rest.iter().take_while(|(v, _)| !expression(v));
    let inside = |(v, p): &Word| {
        v == p && (v == "." || v.starts_with("./")) && !v.split('/').any(|c| c == "..") && !v.contains(['$', '`'])
    };
    starts.clone().all(inside)
        && !rest.iter().any(|(v, _)| {
            matches!(
                v.as_str(),
                "-L" | "-H" | "-follow" | "-printf" | "-ls" | "-fls" | "-fprint" | "-fprint0" | "-fprintf"
            )
        })
}

/// Whether `part` is `cat` of files named by plain relative paths in the
/// workspace (`cat script.sh`, `cat a.sh b.sh`; no option, `..`, absolute
/// path or expansion): piped into a shell it runs them like `sh script.sh`.
fn cats_workspace_files(part: &str) -> bool {
    let Some(args) = command_args(part.trim()) else { return false };
    let Some(((name, _), files)) = args.split_first() else { return false };
    program(name) == "cat"
        && !files.is_empty()
        && files
            .iter()
            .all(|(v, p)| v == p && plain_word(v) && !v.starts_with(['/', '-']) && !v.split('/').any(|c| c == ".."))
}

/// Whether the simple command `args` runs interpreter code given on the
/// command line (`awk 'PROGRAM'`, `perl -e`/`-ne`, `ruby -e`, `python -c`,
/// `node -e`/`-p`, `php -r`) that may start other commands: it names
/// `system`, `exec`, `popen`, `subprocess`, `spawn`, `child_process`,
/// a backquote, `qx`/`%x(`, or an awk or perl pipe to or from a command
/// (`print | "sh"`). Coarse: what it runs can't be read, and may be named by
/// its input (review fix S4, iteration 526).
fn interpreter_runs_commands(args: &[Word]) -> bool {
    let Some(((name, _), rest)) = args.split_first() else { return false };
    let name = program(name).to_ascii_lowercase();
    let mut code: Vec<&str> = Vec::new();
    let words: Vec<&str> = rest.iter().map(|(v, _)| v.as_str()).collect();
    let python = name.starts_with("python") || name.starts_with("pypy");
    match name.as_str() {
        "awk" | "gawk" | "mawk" | "nawk" => {
            let mut k = 0;
            while let Some(w) = words.get(k) {
                if *w == "--" {
                    k += 1;
                    break;
                }
                if matches!(*w, "-F" | "-v" | "-f" | "--file" | "-i" | "--include" | "-l" | "--load") {
                    // A program from a file can't be read either way.
                    if matches!(*w, "-f" | "--file") {
                        return false;
                    }
                    k += 2;
                } else if w.starts_with('-') && w.len() > 1 {
                    if w.starts_with("-f") || w.starts_with("--file=") {
                        return false;
                    }
                    k += 1;
                } else {
                    break;
                }
            }
            code.extend(words.get(k));
        }
        "perl" | "ruby" | "php" | "node" | "nodejs" | "deno" | "bun" => {
            for (k, w) in words.iter().enumerate() {
                let short = w.starts_with('-') && !w.starts_with("--");
                let takes = (short && w.ends_with(['e', 'E', 'r', 'p']))
                    || matches!(*w, "--eval" | "--print")
                    || (k == 0 && *w == "eval");
                if takes {
                    code.extend(words.get(k + 1));
                }
                code.extend(w.strip_prefix("--eval=").or_else(|| w.strip_prefix("--print=")));
            }
        }
        _ if python => {
            for (k, w) in words.iter().enumerate() {
                if w.starts_with('-') && !w.starts_with("--") && w.contains('c') {
                    match w.split_once('c') {
                        Some((_, attached)) if !attached.is_empty() => code.push(attached),
                        _ => code.extend(words.get(k + 1)),
                    }
                    break;
                }
            }
        }
        _ => return false,
    }
    code.iter().any(|text| {
        let t = text.to_ascii_lowercase();
        // An awk or perl pipe to or from a command (`print | "sh"`, `print |
        // $2`, `"date" | getline`): a `|` outside string literals that isn't
        // `||`, followed by a string, a field or `getline`; not a quoted `|`
        // (`print $1 "|" $2`) or a regex alternative (`/a|b/`).
        let bytes = t.as_bytes();
        let (mut quoted, mut escaped) = (false, false);
        let mut piped = false;
        for (at, &c) in bytes.iter().enumerate() {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                quoted = !quoted;
            } else if c == b'|' && !quoted && bytes.get(at + 1) != Some(&b'|') && (at == 0 || bytes[at - 1] != b'|') {
                let next = t[at + 1..].trim_start();
                piped = piped || next.starts_with(['"', '$']) || next.starts_with("getline");
            }
        }
        ["system", "exec", "popen", "subprocess", "spawn", "child_process", "`", "qx", "%x(", "%x{", "open3"]
            .iter()
            .any(|n| t.contains(n))
            || piped
    })
}

/// Whether `operands` of `source`/`.` are only a virtualenv's activate script
/// named by a relative path in the workspace (`.venv/bin/activate`,
/// `venv/Scripts/activate`): it sets `PATH`, `VIRTUAL_ENV` and the prompt,
/// not `CDPATH`, so a `cd` after it is still followed (review fix 446).
fn activates_virtualenv(operands: &[Word]) -> bool {
    let [(value, pattern)] = operands else { return false };
    let path = value.strip_prefix("./").unwrap_or(value);
    value == pattern
        && !path.starts_with(['/', '~', '-', '\\'])
        && !path.contains(':')
        && (path.ends_with("/bin/activate") || path.ends_with("/Scripts/activate"))
        && path.split('/').all(|c| !c.is_empty() && c != "..")
        // A virtualenv's own directory at the top of the workspace, not any
        // `bin/activate` (review fix 472: `node_modules/x/bin/activate`).
        && path.split('/').count() == 3
        && matches!(path.split('/').next(), Some(".venv" | "venv" | "env" | ".env"))
}

/// Commands [`recall`] judges when an unknown command names them as a word.
const RECALLED: &[&str] = &[
    "rm", "unlink", "shred", "truncate", "grm", "gnurm", "srm", "wipe", "rimraf", "del-cli", "find", "chmod", "chown",
    "chgrp", "dd", "git",
];

/// Programs that never run their arguments as commands: text, patterns and
/// messages (`echo rm -r ~`, `grep 'rm -r ~' docs`, `git commit -m 'rm -r ..'`).
const NOT_RUNNERS: &[&str] = &[
    "grep",
    "egrep",
    "fgrep",
    "zgrep",
    "rg",
    "ag",
    "ack",
    "jq",
    "yq",
    "gojq",
    "jaq",
    "git",
    "gh",
    "hg",
    "jj",
    "svn",
    "man",
    "info",
    "help",
    "tldr",
    "whatis",
    "apropos",
    "type",
    "which",
    "whereis",
    "cat",
    "less",
    "more",
    "head",
    "tail",
    "wc",
    "ls",
    "test",
    "[",
    "[[",
    ":",
    "true",
    "false",
    "read",
    "cd",
    "pushd",
    "mkdir",
    "cp",
    "mv",
    "ln",
    "touch",
    "tee",
    "stat",
    "file",
    "realpath",
    "readlink",
    "basename",
    "dirname",
    // Review fix M6 (iteration 507): sizes, trees and checksums of what they
    // are given, never a program run (`du -sh ~/.cache/*`).
    "du",
    "df",
    "tree",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "sha512sum",
    "b2sum",
    "cksum",
];

/// Programs whose words name files, tests, targets or packages, not a program
/// they run with its own arguments: a signaller's name among them is an
/// argument (`vim pkill.md`, `pytest -k pkill`, `make killall`): review fix 404.
const NOT_SIGNAL_RUNNERS: &[&str] = &[
    "vim", "vi", "nvim", "nano", "emacs", "code", "pytest", "jest", "vitest", "mocha", "tox", "nox", "make", "just",
    "task", "brew", "apt", "apt-get", "dnf", "yum", "pacman", "pip", "pip3",
];

/// Subcommands that take names (tests, packages, targets) as arguments, not
/// a program to run: `cargo test killall`, `npm test -- pkill`,
/// `brew install pkill` (review fix 419).
const NAMING_SUBCOMMANDS: &[&str] = &[
    "test",
    "t",
    "bench",
    "install",
    "i",
    "add",
    "remove",
    "uninstall",
    "search",
    "info",
    "show",
    "view",
    "help",
    "list",
    "ls",
    "outdated",
    "update",
    "upgrade",
    "audit",
    "why",
    "doc",
    "build",
    "check",
    "fmt",
    "lint",
    "clippy",
];

/// Whether an unknown runner may run a signaller (`pkill`, `killall` …) that
/// follows the words `between`: always, unless the first of them (no option
/// before it, review fix 445) is a subcommand that takes names (`cargo test killall`,
/// `npm test -- pkill`, `brew install pkill`) and no run verb (`run`,
/// `exec`, `x`, `dlx`) follows it, or the program a run verb starts is one
/// whose words are names (`uv run pytest -k pkill`). Review fix 419: counting the words before it
/// (review fix 404) missed `uv run timeout 5 pkill node`,
/// `docker exec -u 0 app pkill node` and `nix develop -c pkill node`.
fn runs_next(between: &[Word]) -> bool {
    let first_word = |words: &[Word]| words.iter().find(|(v, _)| !v.starts_with('-')).map(|(v, _)| program(v));
    let verb = between.iter().rposition(|(v, _)| matches!(v.as_str(), "run" | "exec" | "x" | "dlx"));
    match verb {
        // What the run verb starts decides (`npm test && npx exec pkill`
        // is not a test name).
        Some(at) => !first_word(&between[at + 1..]).is_some_and(|w| NOT_SIGNAL_RUNNERS.contains(&w.as_str())),
        // Only right after the runner's name: an option before it may take
        // it as its value (`npx -p test pkill`, `systemd-run --unit check
        // pkill`), so that fails closed (review fix 445).
        None => !between.first().is_some_and(|(v, _)| NAMING_SUBCOMMANDS.contains(&program(v).as_str())),
    }
}

/// Whether `name` with the words `rest` runs a command in a container
/// (`docker exec`, `docker compose exec`, `kubectl -n prod exec`): `exec`
/// must be its subcommand, after only global options this knows, not a word
/// anywhere (review fix 420: `docker run --name exec … rm "$HOME/.bashrc"`).
fn container_exec(name: &str, rest: &[Word]) -> bool {
    const VALUED: &[&str] = &[
        "-n",
        "--namespace",
        "--context",
        "--cluster",
        "--kubeconfig",
        "-H",
        "--host",
        "-c",
        "--config",
        "-f",
        "--file",
        "-p",
        "--project-name",
        "--project-directory",
        "--env-file",
        "-s",
        "--server",
        "--user",
        "--token",
        "--profile",
        "--remote",
        "--project",
        "--log-level",
        "-l",
    ];
    const FLAGS: &[&str] = &["--debug", "-D", "--tls", "--tlsverify", "--insecure-skip-tls-verify", "--compatibility"];
    if !matches!(name, "docker" | "podman" | "nerdctl" | "kubectl" | "oc" | "lxc" | "incus") {
        return false;
    }
    let mut words = rest.iter().map(|(v, _)| v.as_str());
    // `docker compose exec`, `docker container exec`.
    let mut group = matches!(name, "docker" | "podman" | "nerdctl");
    while let Some(v) = words.next() {
        if VALUED.contains(&v) {
            words.next();
        } else if FLAGS.contains(&v) || (v.starts_with("--") && v.contains('=')) {
            continue;
        } else if v == "exec" {
            return true;
        } else if group && matches!(v, "compose" | "container") {
            group = false;
        } else {
            // Another subcommand, or an option this doesn't know: it may
            // take the next word as its value (fail closed).
            return false;
        }
    }
    false
}

/// The recall fallback for a command [`unwrap`] doesn't know (review fix 389):
/// an unknown wrapper (`uv run rm -r ~`, `fakeroot rm -r ~`, `xterm -e rm -r ~`)
/// is judged as the command from each later word that is a destructive verb,
/// and an argument holding a command line that mentions one
/// (`nix-shell --run 'rm -r ~'`, `tmux new -d 'rm -r ~'`) is walked as a script.
/// Printers, pattern tools and version control (see [`NOT_RUNNERS`]) are not.
fn recall(args: &[Word], cx: Cx<'_>, vars: &Vars, depth: usize) -> Option<&'static str> {
    let name = program(&args.first()?.0);
    let known =
        NOT_RUNNERS.contains(&name.as_str()) || PRINTERS.contains(&name.as_str()) || RECALLED.contains(&name.as_str());
    // `rg --pre rm x ~` runs `rm` on each file it reads (review fix 469).
    if args[1..].iter().any(|(v, _)| takes_command(v)) {
        return Some(RUNS);
    }
    // A function the line defines runs its body, whatever its name (review
    // fix 464: `cat() { "$@"; }; cat rm -r ~`).
    let words: Vec<&str> = args.iter().map(|(v, _)| v.as_str()).collect();
    if known && !vars.functions.contains(&name) && !runs_commands(&name, &words) {
        return None;
    }
    // A `for`/`select` header (`for f in /tmp/*`) on a line whose commands
    // only print, list or do nothing: its words are values nothing runs, so
    // an outside glob there is no signaller (review fix M6, iteration 507).
    // Where anything else runs (`$f -9 -1`, `eval`, a script) the header is
    // judged as before: the loop variable's values aren't followed.
    if matches!(name.as_str(), "for" | "select") && vars.inert_line && vars.functions.is_empty() {
        return None;
    }
    // `docker exec app rm -r /app/node_modules`, `kubectl exec pod -- rm -r
    // /data/tmp`: paths in a container are not the host's (review fix 408).
    // What it signals is still judged: a container may share the host's pids.
    let in_container = container_exec(&name, &args[1..]);
    // Where the runner expects its program: the first word that isn't an
    // option after its last run verb (`uv run X`, `pnpm exec X`). An
    // expansion or glob there is a command word only known when it runs
    // (review fix 467: `uv run $X -r ~`); a glob anywhere is judged below.
    let verb = args.iter().skip(1).rposition(|(v, _)| matches!(v.as_str(), "run" | "exec" | "x" | "dlx"));
    let at = verb.and_then(|verb| {
        let start = verb + 2;
        args.get(start..)?.iter().position(|(v, _)| !v.starts_with('-')).map(|n| start + n)
    });
    if let Some(at) = at.filter(|at| args[*at].1.contains(ANY) || recalls_earlier_words(&args[*at])) {
        let word = &args[at];
        if vars.mentions && !from_environment(word, vars) && glob_programs(word).is_empty() {
            return Some(UNINSPECTABLE);
        }
        if vars.git_mentions && !from_environment(word, vars) && glob_programs(word).is_empty() {
            return Some(history::UNINSPECTABLE_GIT);
        }
        // `… | xargs -I{} uv run {} -9 -1`: the program from the input (review
        // fix 519); `ls /bin/k*; uv run $_ -9 -1` (review fix 520).
        if (((cx.fed || cx.input) && !cx.listed)
            || (recalls_earlier_words(word) && (vars.reaches || recalls_last_word(word)))
            || bound_reference(&word.0, &vars.input_names))
            && glob_programs(word).is_empty()
        {
            return Some(FROM_INPUT);
        }
        if !in_container && let Some(why) = judge(&args[at..], cx) {
            return Some(why);
        }
    }
    // `pgrep x | uv run xargs kill`: words from stdin (review fix 419).
    let mut fed = false;
    for k in 1..args.len() {
        fed = fed || matches!(program(&args[k - 1].0).as_str(), "xargs" | "parallel");
        // A glob that may name a judged program counts as each (review fix
        // 467) where the runner expects its program or when it names a path
        // that may leave the workspace (`fakeroot /bin/r*`); not a lone `*`
        // (`du -sh *`) or a path in the workspace (review fix 475: `black
        // src/*`, `scp dist/* host:`), which can't name a system program.
        let readings =
            if at == Some(k) || leaves_workspace(&args[k].0) { glob_readings(&args[k..]) } else { Vec::new() };
        for here in std::iter::once(&args[k..]).chain(readings.iter().map(Vec::as_slice)) {
            if !in_container
                && RECALLED.contains(&program(&here[0].0).as_str())
                && let Some(why) = judge(here, cx)
            {
                return Some(why);
            }
            // `uv run pkill x`, `npm exec -- killall node` (GRAFT-0195): right
            // where the runner runs a program, and not `skill`, a common word
            // (`cargo test skill`) for a rarely installed program (review fix 404).
            let signaller = program(&here[0].0).to_ascii_lowercase();
            if signals::SIGNALLERS.contains(&signaller.as_str())
                && signaller != "skill"
                && !NOT_SIGNAL_RUNNERS.contains(&name.as_str())
                && runs_next(&args[1..k])
                && let Some(why) = signals::signal_risk(here, fed || cx.fed, vars.finds, vars.pid_reads)
            {
                return Some(why);
            }
        }
    }
    for (v, _) in &args[1..] {
        // `--run=rm -r ~`, `x='rm -r ~'`: the value after `=` too, and after
        // each later one (review fix 469: `--checkpoint-action=exec=rm -r ~`).
        let values = v.match_indices('=').map(|(at, _)| &v[at + 1..]).take(8);
        for text in std::iter::once(v.as_str()).chain(values) {
            // A signaller too: `nix-shell --run 'pkill node'` (review fix 405).
            if text.contains(char::is_whitespace)
                && ((!in_container && mentions_verb(text)) || signals::mentions_any_signaller(text))
                && let Some(why) = walk(text, &mut { cx }, &mut vars.clone(), depth + 1)
            {
                return Some(why);
            }
        }
    }
    None
}

/// Whether the path `word` may name something outside the workspace from
/// its text alone: absolute (`/bin/r*`, `C:\\x`), under home (`~/bin/k*`),
/// with a `..` component or an expansion only known when it runs (`$D/r*`,
/// a `mktemp` output), the whole word or the text after any `=` in it
/// (`--out=/bin/r*`): review fix 475.
fn leaves_workspace(word: &str) -> bool {
    // Each suffix after an `=` is judged in constant time (review fix C1, iteration 527:
    // re-splitting every suffix was quadratic in the number of `=`).
    let last = last_dotdot_component(word);
    let leaves = |from: usize| {
        let (w, b) = (&word[from..], &word.as_bytes()[from..]);
        w.starts_with(['/', '\\', '~'])
            || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
            || dotdot_from(word, from, last)
    };
    word.contains(['$', '`'])
        || word.contains(MKTEMP)
        || leaves(0)
        || word.match_indices('=').any(|(at, _)| leaves(at + 1))
}

/// Where the last `..` component of `word` (split at `/` and `\`) starts.
fn last_dotdot_component(word: &str) -> Option<usize> {
    let mut start = 0;
    let mut last = None;
    for (at, c) in word.char_indices() {
        if matches!(c, '/' | '\\') {
            if &word[start..at] == ".." {
                last = Some(start);
            }
            start = at + 1;
        }
    }
    (&word[start..] == "..").then_some(start).or(last)
}

/// Whether `word[from..]` has a `..` component, given `last` from
/// [`last_dotdot_component`] and `from` just after an `=` (or 0): in constant
/// time, its first component or a later one of the whole word.
fn dotdot_from(word: &str, from: usize, last: Option<usize>) -> bool {
    let rest = &word[from..];
    rest == ".." || rest.starts_with("../") || rest.starts_with("..\\") || last.is_some_and(|at| at > from)
}

/// The judged programs (destructive verbs, `find`, `chmod` …, signallers)
/// the glob in the program name of `word` may match (`/bin/r[m]`, `pkil?`,
/// `k*`): review fix 467. A glob too long to match cheaply may match any.
fn glob_programs(word: &Word) -> Vec<&'static str> {
    if !word.1.contains(ANY) {
        return Vec::new();
    }
    let base = word.0.rsplit(['/', '\\']).next().unwrap_or(&word.0).to_ascii_lowercase();
    if !base.contains(['*', '?', '[']) {
        return Vec::new();
    }
    let long = base.len() > 64;
    RECALLED
        .iter()
        .chain(signals::SIGNALLERS.iter().filter(|n| **n != "skill"))
        .copied()
        .filter(|n| {
            long || glob_matches(base.as_bytes(), n.as_bytes())
                || glob_matches(base.as_bytes(), format!("{n}.exe").as_bytes())
        })
        .collect()
}

/// `args` with its command word replaced by each judged program its glob
/// may name (see [`glob_programs`]).
fn glob_readings(args: &[Word]) -> Vec<Vec<Word>> {
    let Some((first, rest)) = args.split_first() else { return Vec::new() };
    glob_programs(first)
        .into_iter()
        .map(|name| std::iter::once((name.to_string(), first.1.clone())).chain(rest.iter().cloned()).collect())
        .collect()
}

/// Whether the shell glob `pattern` (`*`, `?`, `[…]` with ranges and `!`
/// or `^`) matches all of `text`; a `[` with no `]` is a literal. A class
/// holding a POSIX class, equivalence class or collating symbol
/// (`[[:lower:]]`, `[[=a=]]`, `[[.a.]]`) matches any character, negated or
/// not: it isn't modelled, so it fails closed (review fix 478).
fn glob_matches(pattern: &[u8], text: &[u8]) -> bool {
    // One character class at `p`: whether it matches `c`, and where it ends.
    let class = |p: usize, c: u8| -> Option<(bool, usize)> {
        let mut i = p + 1;
        let negate = matches!(pattern.get(i), Some(b'!' | b'^'));
        if negate {
            i += 1;
        }
        let first = i;
        let (mut hit, mut any) = (false, false);
        while i < pattern.len() && (pattern[i] != b']' || i == first) {
            // `[:name:]`, `[=c=]`, `[.c.]`: up to its own closing `:]`.
            if pattern[i] == b'['
                && let Some(&kind @ (b':' | b'=' | b'.')) = pattern.get(i + 1)
                && let Some(end) = pattern[i + 2..].windows(2).position(|w| w[0] == kind && w[1] == b']')
            {
                any = true;
                i += 2 + end + 2;
                continue;
            }
            if pattern.get(i + 1) == Some(&b'-') && pattern.get(i + 2).is_some_and(|b| *b != b']') {
                hit |= (pattern[i]..=pattern[i + 2]).contains(&c);
                i += 3;
            } else {
                hit |= pattern[i] == c;
                i += 1;
            }
        }
        (i < pattern.len()).then_some((any || hit != negate, i + 1))
    };
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        let step = match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
                continue;
            }
            Some(b'?') => Some(p + 1),
            Some(b'[') => match class(p, text[t]) {
                Some((true, end)) => Some(end),
                Some((false, _)) => None,
                None => (text[t] == b'[').then_some(p + 1),
            },
            Some(&b) => (b == text[t]).then_some(p + 1),
            None => None,
        };
        match (step, star) {
            (Some(next), _) => {
                p = next;
                t += 1;
            }
            (None, Some((sp, st))) => {
                star = Some((sp, st + 1));
                p = sp + 1;
                t = st + 1;
            }
            (None, None) => return false,
        }
    }
    pattern[p..].iter().all(|b| *b == b'*')
}

/// Shell reserved words: what follows one runs in the same shell.
const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "for", "in", "case", "esac", "select", "!",
    "{", "}", "time",
];

/// Whether the simple command `args` runs its payload in the current shell (a
/// reserved word, `eval`, `time`, `command`, `builtin`, a `case` arm), so a
/// `cd` there moves this shell too (review fix 382).
fn same_shell(args: &[Word]) -> bool {
    let Some((first, _)) = args.first() else { return false };
    // `command -v cd` only looks the name up.
    let runs = || args[1..].iter().take_while(|(v, _)| v.starts_with('-')).all(|(v, _)| v == "-p" || v == "--");
    RESERVED.contains(&first.as_str())
        || first == "eval"
        || (matches!(first.as_str(), "command" | "builtin") && runs())
        || (!first.starts_with(['(', '$']) && first.contains(')'))
}

/// `command` with `(`, `)` and the brace group words `{` and `}` outside
/// quotes (not `${…}`, `{a,b}` or `{}`) made `;`, so each command in a
/// subshell or group is a part of its own (review fix 382).
fn flatten_groups(command: &str) -> String {
    flatten_groups_marked(command).0
}

/// [`flatten_groups`], and where in its output each unquoted group word was
/// and which it was (review fix 402).
fn flatten_groups_marked(command: &str) -> (String, Vec<(usize, char)>) {
    let mut marks = Vec::new();
    let bytes = command.as_bytes();
    let (mut single, mut double, mut escaped) = (false, false, false);
    let mut out = String::with_capacity(command.len());
    let mut extglob = 0usize;
    // How far `out` was read for whether the command there has started, and
    // the answer: read on as `out` grows, not again from the last separator at
    // every `!(` (review fix 401: `echo` + `!(a) `×20000 took a second).
    let (mut scanned, mut started) = (0usize, false);
    for (i, c) in command.char_indices() {
        let quoted = single || double || escaped;
        if escaped {
            escaped = false;
        } else if c == '\\' && !single {
            escaped = true;
        } else if c == '\'' && !double {
            single = !single;
        } else if c == '"' && !single {
            double = !double;
        }
        // A brace is a group word only on its own: after a separator, before a
        // space (`{`) or a separator (`}`).
        let separator = |b: Option<&u8>| b.is_none_or(|b| b.is_ascii_whitespace() || b";&|()".contains(b));
        let before = i.checked_sub(1).and_then(|k| bytes.get(k));
        let after = bytes.get(i + 1);
        // An extglob (`!(src)`, `@(x|..)`) is a word, not a subshell; `!(`
        // starting a command is `!` before a subshell (review fix 394).
        if c == '(' && (extglob > 0 || (!quoted && before.is_some_and(|b| b"?*+@!".contains(b)))) {
            if before == Some(&b'!') {
                // `out` ends with that `!`: has the command started before it?
                let end = out.len() - 1;
                for ch in out[scanned..end].chars() {
                    if matches!(ch, ';' | '\n' | '|' | '&') {
                        started = false;
                    } else if !ch.is_whitespace() {
                        started = true;
                    }
                }
                scanned = end;
            }
            if extglob > 0 || before != Some(&b'!') || started {
                extglob += 1;
                out.push(c);
                continue;
            }
        }
        if c == ')' && extglob > 0 {
            extglob -= 1;
            out.push(c);
            continue;
        }
        // Its `|` separates alternatives, not commands.
        if c == '|' && extglob > 0 && !quoted {
            out.push_str("\\|");
            continue;
        }
        let group = match c {
            // As before review fix 382, parentheses split even inside quotes:
            // a quoted one stays inside its quoted part.
            '(' | ')' => true,
            '{' => !quoted && separator(before) && after.is_some_and(|b| b.is_ascii_whitespace()),
            '}' => !quoted && separator(before) && separator(after),
            _ => false,
        };
        if group && !quoted {
            marks.push((out.len(), c));
        }
        out.push(if group { ';' } else { c });
    }
    (out, marks)
}

/// How a command is joined to the next, from the separators between them.
#[derive(Debug, Clone, Copy, Default)]
struct Sep {
    /// `;`, a newline or the end of a group: the next runs whatever this did.
    seq: bool,
    /// `&&`: the next runs only if this succeeded.
    and: bool,
    /// `||`: the next runs only if this failed.
    or: bool,
    /// `|`: both run at once, each in a subshell.
    pipe: bool,
    /// A lone `&`: this runs in the background, in a subshell.
    background: bool,
}

impl Sep {
    /// Reads the text between two commands (an opening group word in it
    /// written as a space, so `a && (b)` joins `a` to `b` by `&&`).
    fn of(gap: &str) -> Self {
        let b = gap.as_bytes();
        let mut sep = Sep::default();
        let mut i = 0;
        while i < b.len() {
            let twice = b.get(i + 1) == Some(&b[i]);
            match b[i] {
                b';' | b'\n' => sep.seq = true,
                b'&' if twice => sep.and = true,
                b'|' if twice => sep.or = true,
                b'&' => sep.background = true,
                b'|' => sep.pipe = true,
                _ => {}
            }
            i += if twice && matches!(b[i], b'&' | b'|') { 2 } else { 1 };
        }
        sep
    }

    /// Whether the next command runs only after this one, in the same shell,
    /// succeeded: what a `cd` did still holds there (review fix 402).
    fn chains(self) -> bool {
        self.and && !(self.seq || self.or || self.pipe || self.background)
    }
}

/// The substitutions a simple command [`step`] judges may expand: `own`
/// when `texts` are its own, in order (review fix C5, iteration 550), else
/// every substitution of the line (a variable may hold any one's output).
#[derive(Debug, Clone, Copy)]
struct Substs<'a> {
    texts: &'a [String],
    own: bool,
    /// What [`Substs::printed`] found for every substitution of the line,
    /// kept for the walk of the line.
    line_printed: &'a std::cell::OnceCell<Option<Vec<String>>>,
}

impl<'a> Substs<'a> {
    /// The distinct texts the substitutions print ([`printed`]), or `None`
    /// when there are none or one prints anything else, or text that
    /// expands.
    fn printed(&self) -> Option<std::borrow::Cow<'a, [String]>> {
        let read = |texts: &[String]| {
            let mut out: Vec<String> = Vec::new();
            let mut seen = HashSet::new();
            for text in texts {
                let text = printed(text).filter(|t| !t.contains(['$', '`', ANY]))?;
                if seen.insert(text.clone()) {
                    out.push(text);
                }
            }
            (!out.is_empty()).then_some(out)
        };
        if self.own {
            read(self.texts).map(std::borrow::Cow::Owned)
        } else {
            self.line_printed.get_or_init(|| read(self.texts)).as_deref().map(std::borrow::Cow::Borrowed)
        }
    }
}

/// How many stand-ins for substitutions ([`SUBST`], [`SUBST_OUT`],
/// [`MKTEMP`]) `text` holds.
fn stand_ins(text: &str) -> usize {
    text.matches(SUBST_MARK).count() + text.matches(MKTEMP).count()
}

/// Stands for a command or process substitution whose output is only known
/// when it runs; [`SUBST_OUT`] for one that names a path outside the workspace
/// (`$(echo ~)`, `$(ls -d ~/*)`), read like `$HOME`.
const SUBST: &str = "${OXGRAFT_SUBST}";
const SUBST_OUT: &str = "${OXGRAFT_SUBST_OUT}";
/// What [`SUBST`] and [`SUBST_OUT`] start with.
const SUBST_MARK: &str = "${OXGRAFT_SUBST";

/// Whether the simple command `args` (which [`unwrap`] read as `unwrapped`)
/// runs code it reads from stdin or a substitution: a shell without `-c` and
/// no script file (`sh`, `bash -s`, `sh -`, `sh <(…)`), `source`/`.` of stdin
/// or a substitution, `at`/`batch` without `-f`, or a script (`eval`,
/// `sh -c`) made of a substitution (review fix 388).
fn reads_code(args: &[Word], unwrapped: &Unwrapped) -> bool {
    let Some((name, rest)) = args.split_first() else { return false };
    let stdin = |w: &&Word| {
        matches!(w.0.as_str(), "-" | "/dev/stdin" | "/dev/fd/0" | "/proc/self/fd/0") || w.0.contains(SUBST_MARK)
    };
    match program(&name.0).as_str() {
        n if SHELLS.contains(&n) && *unwrapped == Unwrapped::Opaque => {
            operands(rest, "oO", &["rcfile", "init-file"]).0.first().is_none_or(stdin)
        }
        "source" | "." => operands(rest, "", &[]).0.first().is_some_and(stdin),
        "at" | "batch" => !has(&operands(rest, "qtf", &[]).1, &["-f", "-l", "-r", "-d", "-c"]),
        _ => matches!(unwrapped, Unwrapped::Script(s) if s.contains(SUBST_MARK)),
    }
}

/// What the simple command `part` prints when it is `echo` or `printf` (escapes
/// `\n` and `\t` read, `printf` conversions filled with its arguments), or
/// `None` for any other command (review fix 388).
fn printed(part: &str) -> Option<String> {
    let unescape = |s: &str| s.replace("\\n", "\n").replace("\\t", "\t");
    let parts = split_quoted(part);
    let [part] = parts.as_slice() else { return None };
    let args = command_args(part)?;
    let (name, rest) = args.split_first()?;
    let mut rest = rest.iter().map(|(v, _)| v.as_str());
    match program(&name.0).as_str() {
        "echo" => {
            let words: Vec<&str> = rest
                .skip_while(|v| v.len() > 1 && v.starts_with('-') && v[1..].chars().all(|c| "neE".contains(c)))
                .collect();
            Some(unescape(&words.join(" ")))
        }
        "printf" => {
            let mut format = rest.next()?;
            if format == "--" {
                format = rest.next()?;
            }
            let format = unescape(format);
            let args: Vec<&str> = rest.collect();
            let mut out = String::new();
            let mut used = 0;
            // The format is used again while arguments are left; past
            // [`MAX_PRINTED`] the output is too long to read (review fix 401).
            while out.len() <= MAX_PRINTED {
                let mut chars = format.chars();
                let mut converted = false;
                while let Some(c) = chars.next() {
                    if c != '%' {
                        out.push(c);
                        continue;
                    }
                    match chars.by_ref().find(|c| c.is_ascii_alphabetic() || *c == '%') {
                        Some('%') => out.push('%'),
                        Some(_) => {
                            out.push_str(&unescape(args.get(used).copied().unwrap_or_default()));
                            used += 1;
                            converted = true;
                        }
                        None => {}
                    }
                }
                if !converted || used >= args.len() {
                    break;
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// `command` with each `$(…)`, `` `…` ``, `<(…)` and `>(…)` (not in single
/// quotes; process substitutions not in double quotes either) replaced by
/// [`SUBST`] or [`SUBST_OUT`], and the substitutions' texts. An unclosed one
/// runs to the end.
fn lift_substitutions(command: &str, cx: Cx<'_>) -> (String, Vec<String>) {
    let bytes = command.as_bytes();
    let (mut outer, mut inner) = (String::new(), Vec::new());
    let (mut single, mut double, mut escaped) = (false, false, false);
    let (mut i, mut copied) = (0, 0);
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        let open = if escaped || single {
            None
        } else if b == b'$' && next == Some(b'(') {
            Some((i + 2, b')'))
        } else if b == b'`' {
            Some((i + 1, b'`'))
        } else if !double && matches!(b, b'<' | b'>') && next == Some(b'(') {
            Some((i + 2, b')'))
        } else {
            None
        };
        if let Some((from, close)) = open {
            let end = if close == b'`' { closing_backtick(bytes, from) } else { closing_paren(bytes, from) };
            let text = &command[from..end.unwrap_or(bytes.len())];
            outer.push_str(&command[copied..i]);
            outer.push_str(if is_mktemp(text) {
                MKTEMP
            } else if names_outside(text, cx) {
                SUBST_OUT
            } else {
                SUBST
            });
            inner.push(text.to_string());
            i = end.map_or(bytes.len(), |e| e + 1);
            copied = i;
            continue;
        }
        if escaped {
            escaped = false;
        } else if b == b'\\' && !single {
            escaped = true;
        } else if b == b'\'' && !double {
            single = !single;
        } else if b == b'"' && !single {
            double = !double;
        }
        i += 1;
    }
    outer.push_str(&command[copied.min(bytes.len())..]);
    (outer, inner)
}

/// The `)` that closes a `(` just before `from`, honouring quotes and nesting.
fn closing_paren(bytes: &[u8], from: usize) -> Option<usize> {
    let (mut single, mut double, mut escaped, mut depth) = (false, false, false, 1usize);
    for (k, &b) in bytes.iter().enumerate().skip(from) {
        if escaped {
            escaped = false;
        } else if b == b'\\' && !single {
            escaped = true;
        } else if b == b'\'' && !double {
            single = !single;
        } else if b == b'"' && !single {
            double = !double;
        } else if !single && !double && b == b'(' {
            depth += 1;
        } else if !single && !double && b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

/// The unescaped backtick that closes one just before `from`.
fn closing_backtick(bytes: &[u8], from: usize) -> Option<usize> {
    let mut escaped = false;
    for (k, &b) in bytes.iter().enumerate().skip(from) {
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'`' {
            return Some(k);
        }
    }
    None
}

/// Whether a substitution's text names a path outside the workspace in an
/// argument (`echo ~`, `ls -d ~/*`, `cd .. && pwd`): its output likely does too.
fn names_outside(text: &str, cx: Cx<'_>) -> bool {
    split_quoted(text).iter().filter_map(|part| command_args(part)).any(|args| {
        args.iter().skip(1).any(|(v, p)| !v.starts_with('-') && reach(v, p, Cx { away: false, ..cx }) == Reach::Outside)
    })
}

/// Whether a substitution's text is a lone `mktemp` call, whose output is a
/// new path under a temp directory (review fix 387).
fn is_mktemp(text: &str) -> bool {
    let parts = split_quoted(text);
    parts.len() == 1
        && command_args(parts[0]).is_some_and(|args| args.first().is_some_and(|(v, p)| v == p && v == "mktemp"))
}

fn mentions_verb(part: &str) -> bool {
    part.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '{' | '}'))
        .map(|w| program(w.trim_matches(['"', '\''])))
        .any(|w| VERBS.contains(&w.as_str()))
}

/// The directory `env -C DIR`/`--chdir DIR` (also attached: `-CDIR`,
/// `--chdir=DIR`) runs its command in, when `args` is such an `env`.
fn env_chdir(args: &[Word]) -> Option<Word> {
    let (name, rest) = args.split_first()?;
    if program(&name.0) != "env" {
        return None;
    }
    let mut words = rest.iter();
    while let Some((v, p)) = words.next() {
        if v == "--" || !v.starts_with('-') {
            break;
        }
        if v == "--chdir" || v == "-C" {
            return words.next().cloned();
        }
        if let Some(dir) = v.strip_prefix("--chdir=").zip(p.strip_prefix("--chdir=")) {
            return Some((dir.0.to_string(), dir.1.to_string()));
        }
        // `-iC ..`, `-C..`: `C` in a short cluster takes the rest or the next word.
        if !v.starts_with("--")
            && let Some(at) = v.find('C')
        {
            let attached = (&v[at + 1..], p.get(at + 1..).unwrap_or(""));
            return if attached.0.is_empty() {
                words.next().cloned()
            } else {
                Some((attached.0.to_string(), attached.1.to_string()))
            };
        }
        // Short options with a value (`-u NAME`, `-S STR`, `-P PATH`).
        if (!v.starts_with("--") && v.ends_with(['u', 'S', 'P'])) || matches!(v.as_str(), "--unset" | "--split-string")
        {
            words.next();
        }
    }
    None
}

/// Moves `cx` where the `cd` `args` goes, if it is one (review fix 395).
fn change_directory(args: &[Word], cx: &mut Cx<'_>) {
    cx.git_level = cd_git_level(args, cx.git_level);
    match cd_effect(args, *cx) {
        Some(None) => cx.away = true,
        Some(Some(depth)) if !cx.away => cx.depth = depth,
        _ => {}
    }
}

/// What the simple command `args` does as a `cd` (or `pushd`, `Set-Location`):
/// `None` when it is none, `Some(None)` when it leaves the workspace, and
/// `Some(Some(depth))` when it goes to a named directory `depth` levels
/// below the workspace root, as far as its text tells (review fix 395).
fn cd_effect(args: &[Word], cx: Cx<'_>) -> Option<Option<usize>> {
    // `builtin cd`, `command cd` (not `command -v cd`): review fix 377; behind
    // a reserved word (`if cd ~`, `do cd /`, `{ cd ~`) or `time`: review fix 382.
    let skip = args
        .iter()
        .take_while(|(v, _)| {
            matches!(v.as_str(), "builtin" | "command" | "-p" | "--") || RESERVED.contains(&v.as_str())
        })
        .count();
    let args = &args[skip..];
    let (name, _) = args.first()?;
    // `pushd +1`, `popd -0`: a directory from the stack, which this doesn't
    // track (review fix 402).
    let stack_entry = |(v, _): &Word| {
        v.strip_prefix(['+', '-']).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    if matches!(program(name).as_str(), "pushd" | "popd") && args[1..].iter().any(stack_entry) {
        return Some(None);
    }
    // `popd` goes back to a directory this doesn't track: the root at best,
    // so a `..` after it is outside (`pushd sub; popd; rm -r ../x`).
    if matches!(program(name).as_str(), "popd" | "pop-location" | "popl") {
        return Some(Some(0));
    }

    if !matches!(program(name).as_str(), "cd" | "pushd" | "chdir" | "set-location" | "sl") {
        return None;
    }
    // With `CDPATH` set, even `cd sub` may land outside (review fix 382).
    if cx.cdpath {
        return Some(None);
    }
    let (operands, _) = operands(&args[1..], "", &[]);
    Some(match operands.first() {
        // `cd` alone goes home; `cd -` goes wherever the last one was.
        None => None,
        Some((v, _)) if v == "-" => None,
        Some((v, p)) => match reach(v, p, Cx { away: false, ..cx }) {
            Reach::Outside | Reach::Unknown | Reach::Fed => None,
            // Under the root, or relative from here: as deep as it names.
            _ => Some(match under_root(v, p, cx.roots) {
                Some((rel, _)) => normalize(rel).1.len(),
                None if v.starts_with('/') => 0,
                None => {
                    let (climbs, names) = normalize(v);
                    (cx.depth + names.len()).saturating_sub(climbs)
                }
            }),
        },
    })
}

/// The relative path `value` resolved lexically: how many levels it climbs
/// above where it starts (`..` beyond what it named), and the names left.
fn normalize(value: &str) -> (usize, Vec<&str>) {
    let (mut climbs, mut names) = (0, Vec::new());
    for component in value.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if names.pop().is_none() {
                    climbs += 1;
                }
            }
            name => names.push(name),
        }
    }
    (climbs, names)
}

/// Where the target word `value` (with pattern `pattern`) lies.
fn reach(value: &str, pattern: &str, cx: Cx<'_>) -> Reach {
    // `{}` of `find -exec`: a file the `find` found, judged by its starting
    // points; behind `xargs`/`parallel`, a word read from stdin.
    if value.len() == ANY.len_utf8() && value.starts_with(ANY) {
        return if cx.fed { Reach::Fed } else { Reach::Inside };
    }
    // `{~,x}`, `{x,/etc}`: each alternative of a brace list is a target of
    // its own (review fix 390). `!(src)` matches (nearly) everything there,
    // like `*`; `@(x|..)` each alternative (review fix 394). Past the limits,
    // outside (review fix 401).
    if pattern.contains(ANY) {
        match alternatives(value, cx, &|w| brace_step(w).or_else(|| extglob_step(w))) {
            Ok(Some(words)) => return worst(words.iter().map(|w| reach(w, &alternative_pattern(w), cx))),
            Ok(None) => {}
            Err(TooMany) => return Reach::Outside,
        }
    }

    let unknown = if cx.fed { Reach::Fed } else { Reach::Unknown };
    // A lone `$` (or one at the end) is what is left of a substitution that
    // couldn't be read: only known when it runs (review fix 373).
    if value == "$" || value.ends_with('$') {
        return unknown;
    }
    if pattern.contains(ANY) && value.contains(['$', '`']) {
        // `$HOME.bak`, `${HOME:-x}`, `${HOME%/}`, `${HOME?}`: home whatever the
        // operator does to it (review fix 383); `$HOMEDIR` is another name.
        // `$OLDPWD` is wherever the last `cd` came from (review fix 387).
        let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let home = ["$HOME", "${HOME", "$OLDPWD", "${OLDPWD"]
            .iter()
            .any(|h| value.strip_prefix(h).is_some_and(|rest| !rest.starts_with(ident)))
            || value.strip_prefix(SUBST_OUT).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        return if home { Reach::Outside } else { unknown };
    }
    // A path under the workspace root is judged by what it names there
    // (`/abs/ws/notes.txt` is inside, `/abs/ws` the whole of it): review fix 376.
    if let Some((v, p)) = under_root(value, pattern, cx.roots) {
        return reach(v, p, Cx { away: false, fed: false, depth: 0, ..cx });
    }
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if value.starts_with(['~', '\\']) || drive {
        return Reach::Outside;
    }
    if value.starts_with('/') {
        const TEMP: &[&str] = &["/tmp/", "/var/tmp/", "/private/tmp/", "/private/var/tmp/"];
        let under_temp = TEMP.iter().find_map(|t| Some((value.strip_prefix(t)?, pattern.strip_prefix(t)?)));
        // `"$d"/*`, `"$(mktemp -d)"x`: if `mktemp` failed that is `/*` or
        // `x`, so only the bare output is a temp path (review fix 407).
        let after_mktemp = value.strip_prefix(MKTEMP).map(|rest| rest.trim_start_matches('/'));
        return match under_temp {
            Some((v, p)) if reach(v, p, Cx { away: false, depth: 0, ..cx }) == Reach::Inside => {
                if after_mktemp.is_some_and(|rest| !rest.is_empty()) { unknown } else { Reach::Inside }
            }
            _ => Reach::Outside,
        };
    }
    if cx.away {
        return Reach::Outside;
    }
    // Resolved lexically from the directory a `cd` went to, `cx.depth` named
    // levels below the root (review fix 395: `cd sub && rm -r ../build`).
    let (climbs, names) = normalize(value);
    if climbs > cx.depth {
        return Reach::Outside;
    }
    let Some(first) = names.first() else { return Reach::Whole };
    let first_pattern = if value.split('/').count() == pattern.split('/').count() {
        normalize(pattern).1.first().map_or_else(String::new, |p| p.to_string())
    } else {
        alternative_pattern(first)
    };
    if first_pattern.contains(ANY) && broad(first) {
        return Reach::Whole;
    }
    Reach::Inside
}

/// How many words a brace list or extglob may expand to; past it, the word
/// is read as outside (fail closed).
const MAX_ALTERNATIVES: usize = 64;

/// How many bytes the alternatives of one word may hold in all; past it, the
/// word is read as outside (review fix 401).
const MAX_ALTERNATIVE_BYTES: usize = 64 * 1024;

/// A word expands to more than [`MAX_ALTERNATIVES`] words or
/// [`MAX_ALTERNATIVE_BYTES`] bytes, or past the line's budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TooMany;

/// The words `value` expands to when `step` is applied until no word changes,
/// in order; `None` when `step` doesn't apply to it. Every word made is
/// counted, so the work is bounded however the lists nest (review fix 401:
/// a branch past the limit used to hand its parent a one-word stand-in, so
/// `rm ` + `{a,b}`×26 took 27 s).
fn alternatives(
    value: &str,
    cx: Cx<'_>,
    step: &dyn Fn(&str) -> Option<Vec<String>>,
) -> Result<Option<Vec<String>>, TooMany> {
    let Some(first) = step(value) else { return Ok(None) };
    let mut bytes = 0usize;
    let mut charge = |words: &[String]| {
        let n: usize = words.iter().map(String::len).sum();
        bytes += n;
        if bytes > MAX_ALTERNATIVE_BYTES || !cx.spend(n) { Err(TooMany) } else { Ok(()) }
    };
    charge(&first)?;
    let (mut done, mut todo): (Vec<String>, Vec<String>) = (Vec::new(), first.into_iter().rev().collect());
    while let Some(word) = todo.pop() {
        match step(&word) {
            Some(more) => {
                charge(&more)?;
                todo.extend(more.into_iter().rev());
            }
            None => done.push(word),
        }
        if done.len() + todo.len() > MAX_ALTERNATIVES {
            return Err(TooMany);
        }
    }
    Ok(Some(done))
}

/// The words the leftmost comma brace list of `value` (`{a,b}`, not `${x}` or
/// `{a..z}`) stands for, not expanded further; `None` when there is none
/// (review fix 390). One pass over `value` (review fix 401).
fn brace_step(value: &str) -> Option<Vec<String>> {
    let bytes = value.as_bytes();
    let mut open: Vec<(usize, Vec<usize>)> = Vec::new();
    let mut best: Option<(usize, Vec<usize>, usize)> = None;
    for (k, &b) in bytes.iter().enumerate() {
        match b {
            b'{' => open.push((k, Vec::new())),
            b',' => {
                if let Some((_, commas)) = open.last_mut() {
                    commas.push(k);
                }
            }
            b'}' => {
                if let Some((at, commas)) = open.pop() {
                    let list = !commas.is_empty() && !(at > 0 && bytes[at - 1] == b'$');
                    if list && best.as_ref().is_none_or(|(first, _, _)| at < *first) {
                        best = Some((at, commas, k));
                    }
                }
            }
            _ => {}
        }
    }
    let (at, commas, close) = best?;
    let (prefix, suffix) = (&value[..at], &value[close + 1..]);
    let mut from = at + 1;
    let mut words = Vec::new();
    for end in commas.into_iter().chain([close]) {
        words.push(format!("{prefix}{}{suffix}", &value[from..end]));
        from = end + 1;
    }
    Some(words)
}

/// The words the leftmost extglob of `value` stands for, not expanded further
/// (review fix 394): `!(…)` as `*`; `?(a|b)`, `*(a|b)` as each alternative or
/// nothing; `+(a|b)`, `@(a|b)` as each alternative. `None` when there is none.
/// One pass over `value` (review fix 401).
fn extglob_step(value: &str) -> Option<Vec<String>> {
    let bytes = value.as_bytes();
    let mut open: Vec<(usize, bool, Vec<usize>)> = Vec::new();
    let mut best: Option<(usize, Vec<usize>, usize)> = None;
    for (k, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => open.push((k, k > 0 && b"?*+@!".contains(&bytes[k - 1]), Vec::new())),
            b'|' => {
                if let Some((_, _, bars)) = open.last_mut() {
                    bars.push(k);
                }
            }
            b')' => {
                if let Some((paren, true, bars)) = open.pop()
                    && best.as_ref().is_none_or(|(first, _, _)| paren - 1 < *first)
                {
                    best = Some((paren - 1, bars, k));
                }
            }
            _ => {}
        }
    }
    let (at, bars, close) = best?;
    let (prefix, suffix) = (&value[..at], &value[close + 1..]);
    let mut words = Vec::new();
    match bytes[at] {
        b'!' => words.push(format!("{prefix}*{suffix}")),
        kind => {
            let mut from = at + 2;
            for end in bars.into_iter().chain([close]) {
                words.push(format!("{prefix}{}{suffix}", &value[from..end]));
                from = end + 1;
            }
            if matches!(kind, b'?' | b'*') {
                words.push(format!("{prefix}{suffix}"));
            }
        }
    }
    Some(words)
}

/// The words the comma brace lists of `value` expand to (review fix 390).
#[cfg(test)]
fn brace_alternatives(value: &str) -> Option<Vec<String>> {
    alternatives(value, Cx::default(), &brace_step).unwrap_or_else(|_| Some(vec!["/".to_string()]))
}

/// The words the extglobs of `value` stand for (review fix 394).
#[cfg(test)]
fn extglob_alternatives(value: &str) -> Option<Vec<String>> {
    alternatives(value, Cx::default(), &extglob_step).unwrap_or_else(|_| Some(vec!["/".to_string()]))
}

/// The pattern of a word a brace list or extglob expanded to: an expansion
/// makes it all [`ANY`], a glob character is [`ANY`].
fn alternative_pattern(word: &str) -> String {
    if word.contains(['$', '`']) {
        return ANY.to_string();
    }
    word.chars().map(|c| if matches!(c, '*' | '?' | '[') { ANY } else { c }).collect()
}

/// Where a set of alternatives lies taken together: outside when any is, or
/// when they lie in different places that aren't inside (review fix 390).
fn worst(reaches: impl Iterator<Item = Reach>) -> Reach {
    let mut seen: Vec<Reach> = Vec::new();
    for r in reaches.filter(|r| *r != Reach::Inside) {
        if !seen.contains(&r) {
            seen.push(r);
        }
    }
    match seen.as_slice() {
        [] => Reach::Inside,
        [one] => *one,
        _ if seen.contains(&Reach::Fed) && !seen.contains(&Reach::Outside) => Reach::Fed,
        _ => Reach::Outside,
    }
}

/// Whether the path component `v` is a glob that names nothing: it has a glob
/// (`*`, `?`, `[…]`) or a sequence (`{a..z}`) and no literal run of two or
/// more characters outside them (`*`, `.*`, `?`, `[a-z]*`, `*[a-z]*`,
/// `{a..z}*`, `a*`; not `*.o`, `src*`, `{build,dist}`). Review fix 377.
fn broad(v: &str) -> bool {
    let chars: Vec<char> = v.chars().collect();
    // Where the next `]` and `}` after each position are, and how many `..`
    // start before it: one pass each, not a scan per bracket (review fix 401).
    let next = |shut: char| {
        let mut out = vec![None; chars.len() + 1];
        for k in (0..chars.len()).rev() {
            out[k] = if chars[k] == shut { Some(k) } else { out[k + 1] };
        }
        out
    };
    let (brackets, braces) = (next(']'), next('}'));
    let mut dots = vec![0usize; chars.len() + 1];
    for k in 0..chars.len() {
        dots[k + 1] = dots[k] + usize::from(chars[k] == '.' && chars.get(k + 1) == Some(&'.'));
    }
    let (mut glob, mut run, mut longest) = (false, 0usize, 0usize);
    let mut k = 0;
    while k < chars.len() {
        let close = |open: char, after: &[Option<usize>]| (chars[k] == open).then(|| after[k + 1]).flatten();
        let skip = match (close('[', &brackets), close('{', &braces)) {
            (Some(end), _) => Some(end),
            // A `..` that lies within `{…}` (`{a..z}`).
            (_, Some(end)) if end >= k + 3 && dots[end - 1] > dots[k + 1] => Some(end),
            _ => None,
        };

        if let Some(end) = skip {
            glob = true;
            run = 0;
            k = end + 1;
            continue;
        }
        match chars[k] {
            '*' | '?' => {
                glob = true;
                run = 0;
            }
            '{' | '}' | ',' => run = 0,
            _ => {
                run += 1;
                longest = longest.max(run);
            }
        }
        k += 1;
    }
    glob && longest < 2
}

/// The operands of `args` (the words after the command word) and the options
/// seen (`-r` per letter of a cluster, `--name` for long ones). `short` lists the
/// short options that take a value, `long` the long ones; `--` ends the options.
fn operands<'a>(args: &'a [Word], short: &str, long: &[&str]) -> (Vec<&'a Word>, Vec<String>) {
    let (mut out, mut flags) = (Vec::new(), Vec::new());
    let mut options = true;
    let mut i = 0;
    while let Some(word) = args.get(i) {
        i += 1;
        let v = word.0.as_str();
        if !options || v == "-" || !v.starts_with('-') {
            out.push(word);
        } else if v == "--" {
            options = false;
        } else if let Some(name) = v.strip_prefix("--") {
            let (name, attached) = name.split_once('=').map_or((name, false), |(n, _)| (n, true));
            if !attached && long.contains(&name) {
                i += 1;
            }
            flags.push(format!("--{name}"));
        } else {
            for (at, letter) in v.char_indices().skip(1) {
                flags.push(format!("-{letter}"));
                if short.contains(letter) {
                    if at + letter.len_utf8() == v.len() {
                        i += 1;
                    }
                    break;
                }
            }
        }
    }
    (out, flags)
}

fn has(flags: &[String], names: &[&str]) -> bool {
    flags.iter().any(|f| names.contains(&f.as_str()))
}

/// Why the simple command `args` (command word first) is a rail by its targets.
fn judge(args: &[Word], cx: Cx<'_>) -> Option<&'static str> {
    let (name, rest) = args.split_first()?;
    let at = |w: &Word| reach(&w.0, &w.1, cx);
    let any = |words: &[&Word], hit: &dyn Fn(Reach) -> bool| words.iter().any(|w| hit(at(w)));
    // A command word only known when it runs (`${RM:-rm} -r ~`, `"$r" -r ~`):
    // whatever it is, a rail when an operand is home, the root or a `..` out,
    // or, with `-r`/`-R`, anywhere but a named path inside (review fix 377).
    if name.1.contains(ANY) {
        let (targets, flags) = operands(rest, "", &[]);
        let recursive = has(&flags, &["-r", "-R", "--recursive"]);
        let severe = |w: &Word| {
            let r = at(w);
            let named_absolute = {
                let v = w.0.replace('\\', "/");
                let b = v.as_bytes();
                let rest = if let Some(rest) = v.strip_prefix('/') {
                    rest
                } else if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                    v[2..].trim_start_matches('/')
                } else {
                    ""
                };
                !rest.trim_matches('/').is_empty() && !rest.split('/').any(|c| c == "..")
            };
            (r == Reach::Outside && !named_absolute) || (recursive && r != Reach::Inside)
        };
        if targets.iter().any(|w| severe(w)) {
            return Some(DELETES);
        }
    }
    match program(&name.0).as_str() {
        // `grm`/`gnurm` (GNU rm on BSD and macOS), `srm`, `wipe`; `rimraf` and
        // `del-cli` always recurse (review fix 393).
        n @ ("rm" | "unlink" | "grm" | "gnurm" | "srm" | "wipe" | "rimraf" | "del-cli") => {
            let (targets, flags) = operands(rest, "", &[]);
            let recursive = has(&flags, &["-r", "-R", "--recursive"]) || matches!(n, "rimraf" | "del-cli");
            let hit = |r: Reach| matches!(r, Reach::Outside | Reach::Fed) || (recursive && r != Reach::Inside);
            (any(&targets, &hit) || has(&flags, &["--no-preserve-root"])).then_some(DELETES)
        }
        "shred" | "truncate" => {
            let (targets, _) = operands(rest, "nsr", &["iterations", "size", "random-source", "reference"]);
            any(&targets, &|r| matches!(r, Reach::Outside | Reach::Whole | Reach::Fed)).then_some(OVERWRITES)
        }
        "dd" => rest
            .iter()
            .filter_map(|(v, p)| Some((v.strip_prefix("of=")?, p.strip_prefix("of=")?)))
            .any(|(v, p)| matches!(reach(v, p, cx), Reach::Outside | Reach::Fed))
            .then_some(OVERWRITES),
        "find" => find(rest, cx),
        // `ln -s ~ x; rm -r x/*`, `mv ~ trash; rm -r trash`: on a line that
        // deletes, a link to or a move of anything but a named path inside
        // may be what it deletes (review fix 470).
        "ln" | "mv" if cx.deletes => {
            let (targets, _) = operands(rest, "tSb", &["target-directory", "suffix", "backup"]);
            any(&targets, &|r| r != Reach::Inside).then_some(DELETES)
        }
        // `rsync --delete empty/ ~/`, `rsync --remove-source-files ~/x .`,
        // `tar --remove-files -cf x.tar ~/docs`, `zip -rm x.zip ~/docs`:
        // deletes on the far side or of what they read (review fix 470).
        "rsync" | "tar" | "bsdtar" | "gtar" | "zip" => {
            let flags: Vec<&str> = rest.iter().map(|(v, _)| v.as_str()).filter(|v| v.starts_with('-')).collect();
            // GNU abbreviations too (review fix 482: `tar --remove`, `rsync
            // --remove-sent-files`, its old name).
            let deletes = flags.iter().any(|f| {
                let option = f.split_once('=').map_or(*f, |(o, _)| o);
                match program(&name.0).as_str() {
                    "rsync" => {
                        f.starts_with("--del")
                            || f.starts_with("--remove")
                            || (option.len() >= 7 && "--remove-source-files".starts_with(option))
                    }
                    "zip" => *f == "--move" || (!f.starts_with("--") && f.contains('m')),
                    _ => f.starts_with("--remove-files") || (option.len() >= 5 && "--remove-files".starts_with(option)),
                }
            });
            // Every word that isn't an option: operands and option values
            // (`-C ~`, `-f x.tar`) alike, fail closed.
            let words: Vec<&Word> = rest.iter().filter(|(v, _)| !v.starts_with('-')).collect();
            (deletes && any(&words, &|r| r != Reach::Inside)).then_some(DELETES)
        }
        "git" => git_clean(rest, cx).or_else(|| {
            cx.git.and_then(|rails| {
                let line = history::LineGit {
                    program_env: cx.git_program_env,
                    config_home: cx.git_config_home,
                    far_program: cx.git_far_program,
                    editor_env: cx.git_editor_env,
                    other_dir: cx.git_other_dir,
                    split: cx.git_split,
                    judge: &|text| git_line_command(text, cx, rails),
                };
                history::git_risk(rest, rails, cx.fed, cx.git_aliases, line)
            })
        }),
        "chmod" | "chown" | "chgrp" => {
            let (mut targets, flags) = operands(rest, "", &["reference"]);
            if !has(&flags, &["-R", "--recursive"]) {
                return None;
            }
            // `chmod -R -w x`: a mode that looks like options; else the first
            // operand is the mode or owner, unless `--reference` gave it.
            let dash_mode = program(&name.0) == "chmod"
                && rest.iter().any(|(v, _)| {
                    v.starts_with('-')
                        && !v.starts_with("--")
                        && v.len() > 1
                        && !v[1..].chars().all(|c| "cfvR".contains(c))
                });
            if !dash_mode && !has(&flags, &["--reference"]) && !targets.is_empty() {
                targets.remove(0);
            }
            any(&targets, &|r| r != Reach::Inside).then_some(PERMISSIONS)
        }
        _ => None,
    }
}

/// Why `text`, a command git runs from the line (`rebase -x CMD`, `bisect run
/// CMD`, `submodule foreach CMD`), is a rail when judged as a line of its
/// own with the git history rails, like a program value of AC418
/// (GRAFT-0215, review fix, iteration 874): one whose quotes don't close
/// asks, as does one nested deeper than [`MAX_LEVELS`].
fn git_line_command(text: &str, cx: Cx<'_>, rails: GitRails) -> Option<&'static str> {
    thread_local! {
        static NESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    if command_args(text).is_none() {
        return Some(history::UNINSPECTABLE_GIT);
    }
    let nested = NESTED.get();
    if nested >= MAX_LEVELS {
        return Some(TOO_DEEP);
    }
    NESTED.set(nested + 1);
    let why = super::rails::git_history_risk_in(text, cx.roots, rails);
    NESTED.set(nested);
    why
}

/// `find START… EXPR` that deletes (`-delete`, `-exec rm …`): a rail when a
/// starting point is outside, or is the whole workspace with no name test.
fn find(rest: &[Word], cx: Cx<'_>) -> Option<&'static str> {
    let mut i = 0;
    // Leading options: `-H`, `-L`, `-P`, `-O3`, `-D tree`.
    while let Some((v, _)) = rest.get(i) {
        match v.as_str() {
            "-H" | "-L" | "-P" => i += 1,
            "-D" => i += 2,
            v if v.starts_with("-O") => i += 1,
            _ => break,
        }
    }
    let expression = |v: &str| v.starts_with('-') || matches!(v, "(" | ")" | "!" | ",");
    let starts: Vec<&Word> = rest[i.min(rest.len())..].iter().take_while(|(v, _)| !expression(v)).collect();
    let tail = &rest[(i + starts.len()).min(rest.len())..];
    // What the actions do: delete, or (review fix 392) change permissions or
    // owners (`-exec chmod 000 {} +`) or empty files (`-exec cp /dev/null {} \;`).
    let action = |k: usize, v: &str| -> Option<&'static str> {
        if v == "-delete" {
            return Some(DELETES);
        }
        if !matches!(v, "-exec" | "-execdir" | "-ok" | "-okdir") {
            return None;
        }
        let words = &tail[k + 1..];
        let command: Vec<&Word> = words.iter().take_while(|(v, _)| v != ";" && v != "+").collect();
        match program(&command.first()?.0).as_str() {
            n if VERBS.contains(&n) || n == "rmdir" => Some(DELETES),
            "chmod" | "chown" | "chgrp" => Some(PERMISSIONS),
            "cp" | "dd" | "tee" if command.iter().any(|(v, _)| v.ends_with("/dev/null")) => Some(OVERWRITES),
            _ => runs_a_verb(words).then_some(DELETES),
        }
    };
    let mut why = None;
    for (k, (v, _)) in tail.iter().enumerate() {
        match action(k, v) {
            Some(DELETES) => {
                why = Some(DELETES);
                break;
            }
            found => why = why.or(found),
        }
    }
    let why = why?;
    const TESTS: &[&str] = &["-name", "-iname", "-path", "-ipath", "-wholename", "-iwholename", "-regex", "-iregex"];
    // A name test narrows the delete only when it comes before the first action
    // and nothing negates it or offers an alternative (`! -name x -delete`,
    // `-name x -o -delete`, `-prune -o -delete`): review fix 375.
    const ACTIONS: &[&str] = &["-delete", "-exec", "-execdir", "-ok", "-okdir"];
    let first_action = tail.iter().position(|(v, _)| ACTIONS.contains(&v.as_str())).unwrap_or(tail.len());
    let operators = tail.iter().any(|(v, _)| matches!(v.as_str(), "!" | "-not" | "-o" | "-or" | ","));
    // A pattern that matches (nearly) anything names nothing: `-iname '*e*'`,
    // `-name '[a-z]*'`, `-path './*'` (review fix 383).
    let names = |test: &str, pattern: &str| {
        pattern.chars().any(char::is_alphanumeric)
            && if test.contains("path") || test.contains("regex") {
                pattern.split('/').any(|c| !c.is_empty() && c != "." && !broad(c))
            } else {
                !broad(pattern)
            }
    };
    let named = !operators
        && tail[..first_action].windows(2).any(|w| TESTS.contains(&w[0].0.as_str()) && names(&w[0].0, &w[1].0));
    let dot: Word = (".".into(), ".".into());
    let starts = if starts.is_empty() { vec![&dot] } else { starts };
    starts
        .iter()
        .any(|(v, p)| match reach(v, p, cx) {
            Reach::Outside | Reach::Unknown | Reach::Fed => true,
            Reach::Whole => !named,
            Reach::Inside => false,
        })
        .then_some(why)
}

/// Whether the `find -exec` command `words` (up to `;` or `+`) runs a
/// destructive verb through a wrapper or a shell script
/// (`sh -c 'rm "$1"' _ {}`): review fix 377.
fn runs_a_verb(words: &[Word]) -> bool {
    let line: Vec<String> = words
        .iter()
        .take_while(|(v, _)| v != ";" && v != "+")
        .map(|(v, _)| format!("'{}'", v.replace('\'', "'\\''")))
        .collect();
    match unwrap(&line.join(" ")) {
        Unwrapped::Plain => false,
        Unwrapped::Payload(inner) | Unwrapped::Script(inner) => mentions_verb(&inner),
        Unwrapped::Opaque => words.iter().skip(1).any(|(v, _)| mentions_verb(v)),
    }
}

/// `git [global options] clean …`.
fn git_clean(rest: &[Word], cx: Cx<'_>) -> Option<&'static str> {
    let mut i = 0;
    let mut outside = false;
    // `-c core.worktree=DIR` moves the work tree like `--work-tree=DIR`
    // (review fix C5, iteration 539).
    let worktree_setting =
        |s: &str| s.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("core.worktree")).map(|(k, _)| k.len() + 1);
    while let Some((v, p)) = rest.get(i) {
        if !v.starts_with('-') {
            break;
        }
        i += 1;
        let dir = |v: &str, p: &str| matches!(reach(v, p, cx), Reach::Outside | Reach::Unknown | Reach::Fed);
        match v.as_str() {
            "-C" | "--work-tree" => {
                if let Some((v, p)) = rest.get(i) {
                    outside |= dir(v, p);
                }
                i += 1;
            }
            "-c" => {
                if let Some((v, p)) = rest.get(i)
                    && let Some(at) = worktree_setting(v)
                {
                    outside |= dir(&v[at..], p.get(at..).unwrap_or(&v[at..]));
                }
                i += 1;
            }
            "--git-dir" | "--namespace" | "--config-env" | "--super-prefix" => i += 1,
            _ => {
                if let Some((value, pattern)) = v.strip_prefix("--work-tree=").zip(p.strip_prefix("--work-tree=")) {
                    outside |= dir(value, pattern);
                }
                if let Some(setting) = v.strip_prefix("-c")
                    && let Some(at) = worktree_setting(setting)
                {
                    outside |= dir(&setting[at..], p.get(2 + at..).unwrap_or(&setting[at..]));
                }
            }
        }
    }
    // `git stash -u`/`-a` moves untracked (and ignored) files into a stash,
    // and `git reset --hard` overwrites tracked ones: from a work tree
    // outside the workspace like `git clean` (review fix C5, iteration 539).
    if outside && let Some((sub, _)) = rest.get(i) {
        let flags = operands(&rest[i + 1..], "m", &["message"]).1;
        let moves = match sub.as_str() {
            "stash" => has(&flags, &["-u", "-a", "--include-untracked", "--all"]),
            "reset" => has(&flags, &["--hard", "--merge", "--keep"]),
            _ => false,
        };
        if moves {
            return Some(DELETES);
        }
    }
    // `git -C .. rm -r ws`: `git rm` deletes like `rm`, from where `-C` goes
    // (review fix 391); `--cached` only touches the index.
    if rest.get(i).is_some_and(|(v, _)| v == "rm") {
        let words = &rest[i..];
        if has(&operands(&words[1..], "", &[]).1, &["--cached"]) {
            return None;
        }
        return judge(words, Cx { away: cx.away || outside, ..cx });
    }
    if rest.get(i).is_none_or(|(v, _)| v != "clean") {
        return None;
    }
    let (paths, flags) = operands(&rest[i + 1..], "e", &["exclude"]);
    if has(&flags, &["-n", "--dry-run"]) {
        return None;
    }
    if outside || paths.iter().any(|(v, p)| matches!(reach(v, p, cx), Reach::Outside | Reach::Unknown | Reach::Fed)) {
        return Some(DELETES);
    }
    has(&flags, &["-x", "-X"]).then_some(CLEAN_IGNORED)
}

#[cfg(test)]
mod tests {
    use super::super::shell_risk;
    use super::*;

    // GRAFT-0190, SPEC-0006 AC159: destructive commands are rails by what they
    // target, behind wrappers and in payloads too.
    #[test]
    fn destructive_commands_outside_the_workspace_are_rails() {
        for cmd in [
            "find ~ -delete",
            "find ~ -name '*.log' -delete",
            "find . -exec rm {} +",
            "find -delete",
            "find / -type f -exec /bin/rm {} \\;",
            "find .. -name x -delete",
            "find $HOME -delete",
            "find -L ~/src -execdir shred -u {} +",
            "shred -u ~/.ssh/id_ed25519",
            "shred -n 3 /dev/sda1",
            "shred *",
            "truncate -s 0 ~/.bash_history",
            "truncate --size=0 /etc/hosts",
            "truncate -s0 ../other/log",
            "git clean -fdx",
            "git clean -f -d -X",
            "git -C ~/other clean -fd",
            "git --work-tree=/srv/app clean -fd",
            "git clean -fd -- ../sibling",
            "chmod -R 000 ~",
            "chmod -R 755 /",
            "chmod -R -w ~/docs",
            "chown -R nobody .",
            "chown -R me:me /var/www",
            "chgrp -R staff *",
            "rm -r ~",
            "rm -r /",
            "rm -r ..",
            "rm -R ../..",
            "rm -r .",
            "rm -r *",
            "rm -r .*",
            "rm -r ./*",
            "rm -r src/..",
            "rm -r ~/projects/old",
            "rm -r \"$HOME\"",
            "rm -r ${DIR}/build",
            "rm -rv \"$1\"",
            "rm ${HOME}/.netrc",
            "find \"$DIR\" -delete",
            "cd \"$DIR\" && rm -r build",
            "chmod -R 700 \"$X\"",
            "rm -r /home/me/proj",
            "rm -r C:/Users/me",
            "rm ~/.bashrc",
            "rm --no-preserve-root -r x",
            "unlink ~/.profile",
            "dd if=/dev/zero of=/etc/passwd",
            "dd if=x of=~/disk.img",
            "dd of=../x if=y",
            // Behind wrappers, in payloads, after `cd` out of the workspace.
            "timeout 5 rm -r ~",
            "env X=1 shred -u ~/.netrc",
            "nice -n 5 truncate -s 0 /var/log/syslog",
            "sh -c 'rm -r ~'",
            "bash -c \"find ~ -delete\"",
            "if true; then rm -r ..; fi",
            "true && git clean -xfd",
            "xargs -0 rm -r ~/cache",
            "find . -name x -exec sh -c 'rm -r ~' \\;",
            "cd / && rm -r etc",
            "cd .. ; rm -r other",
            "cd && rm -r Documents",
            "cd ~ && find . -delete",
            "2>/dev/null rm -r ~",
            "rm -r 'unterminated",
        ] {
            let why = shell_risk(cmd).unwrap_or_else(|| panic!("{cmd} should be a rail"));
            assert!(!why.is_empty(), "{cmd}");
        }
    }

    // GRAFT-0190, SPEC-0006 AC160: a named path inside the workspace (or a temp
    // directory), dry runs and non-recursive permission changes add no question.
    #[test]
    fn workspace_local_destructive_commands_are_not_rails() {
        for cmd in [
            "rm -r target/",
            "rm -r build dist",
            "rm -r empty_dir",
            "rm file.txt",
            "rm *.o",
            "rm -r ./out",
            "rm -r a/../b",
            "rm -r {build,dist}",
            "rm -r node_modules/.cache",
            "rm -r /tmp/oxgraft-test",
            "rm /var/tmp/x.log",
            "unlink stale.lock",
            "rm -f \"$TMP\"",
            "rm \"$tmpfile\"",
            "truncate -s 0 \"$LOG\"",
            "git clean -n",
            "git clean -nfdx",
            "git clean --dry-run -x",
            "git clean -fd",
            "git clean -fd build/",
            "git -C sub clean -f",
            "git status",
            "truncate -s 0 app.log",
            "truncate -r ref.txt out.txt",
            "shred -u secrets/tmp.key",
            "find build -name '*.o' -delete",
            "find . -name '*.pyc' -delete",
            "find . -type d -name __pycache__ -exec rmdir {} +",
            "find src -name '*.orig' -exec rm {} \\;",
            "find . -name '*.rs'",
            "find ~ -name notes.md",
            "chmod -R u+w scripts",
            "chmod +x ~/bin/tool",
            "chmod 600 ~/.ssh/id_ed25519",
            "chown me file",
            "chown -R me:me vendor",
            "dd if=a of=b",
            "dd if=/dev/zero of=/tmp/disk.img bs=1M count=1",
            "cd sub && rm -r build",
            "echo rm -r ~",
            "grep -rn 'rm -r ~' docs",
            "git commit -m 'stop rm -r ..'",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // GRAFT-0190, SPEC-0006 AC159: an earlier "always" (an allow rule) doesn't
    // cover them, and they need a fresh yes (so `--yes` declines them, AC13).
    #[test]
    fn target_rails_beat_allow_rules() {
        use super::super::{OrderedRules, Rule};
        use oxgraft_seams::{Action, ApprovalPolicy, Decision};
        let act = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["find ~ -delete", "git clean -fdx", "chmod -R 000 ~", "rm -r ~", "truncate -s 0 ~/.zsh_history"] {
            assert_eq!(p.decide(&act(cmd)), Decision::Ask, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_some(), "{cmd}");
        }
        for cmd in ["rm -r target/", "git clean -fd", "find build -name '*.o' -delete"] {
            assert_eq!(p.decide(&act(cmd)), Decision::Allow, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_none(), "{cmd}");
        }
    }

    // Review fix 373, SPEC-0006 AC161: a command or process substitution is a
    // word only known when it runs (outside when its text names a path outside),
    // never the inside target `$`; its own commands are judged too.
    #[test]
    fn substitutions_are_targets_only_known_when_they_run() {
        for cmd in [
            "rm -r $(echo ~)",
            "rm -r `echo ~`",
            "rm -r \"$(echo ~)/x\"",
            "rm -r $(ls -d ~/*)",
            "find $(pwd) -delete",
            "find \"$(pwd)\" -delete",
            "chmod -R 000 $(echo ~)",
            "shred -u $(echo ~/.ssh/id_rsa)",
            "git clean -fd $(echo ..)",
            "cd $(echo ~) && rm -r x",
            // Also: nested, process substitutions, inside a payload.
            "rm $(echo $(echo ~/.bashrc))",
            "rm -r <(echo x)",
            "sh -c 'rm -r $(echo ~)'",
            "echo $(rm -r ~)",
            "x=\"$(find ~ -delete)\"",
            "rm -r $(",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in [
            "echo $(pwd)",
            "rm -f $(mktemp -u)",
            "rm \"$(basename x.o)\"",
            "echo '$(rm -r ~)'",
            "echo \"\\$(rm -r ~)\"",
            "cat <(git diff)",
            "rm build-$(date +%s).log",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
        assert_eq!(lift_substitutions("a $(b (c)) `d` <(e) '$(f)'", Cx::default()).1, ["b (c)", "d", "e"]);
    }

    // Review fix 374, SPEC-0006 AC162: behind `xargs` or `parallel` a destructive
    // verb's targets come from stdin, so it is a rail even when not recursive.
    #[test]
    fn destructive_verbs_fed_by_xargs_are_rails() {
        for cmd in [
            "find ~ | xargs rm -r",
            "find ~ -type f -print0 | xargs -0 rm",
            "printf '%s\\0' ~ | xargs -0 rm -r",
            "xargs rm -r <<< ~",
            // The accepted question, and the same through other verbs and wrappers.
            "find . -name '*.o' | xargs rm",
            "ls | xargs -I{} rm {}",
            "cat list | parallel rm",
            "cat list | xargs shred -u",
            "cat list | xargs -n1 truncate -s 0",
            "cat list | timeout 9 xargs unlink",
            "cat list | xargs sh -c 'rm \"$@\"' _",
            "cat dirs | xargs -I{} find {} -delete",
            "cat dirs | xargs git clean -fd",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in ["find . -name '*.rs' | xargs grep -n todo", "ls | xargs wc -l", "parallel rm ::: a.o b.o"] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 375, SPEC-0006 AC163: a name test spares a `find` from the
    // workspace root only before its first action and with no `!`, `-not`,
    // `-o`, `-or` or `,` in the expression.
    #[test]
    fn find_name_tests_count_only_before_the_delete_and_unnegated() {
        for cmd in [
            "find . -delete -name x",
            "find . ! -name x -delete",
            "find . -name x -o -delete",
            "find . -path ./keep -prune -o -delete",
            "find . -not -name '*.rs' -delete",
            "find . -exec rm {} \\; -name x",
            "find . -name a -or -name b -delete",
            "find . \\( -name a -o -name b \\) -delete",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in ["find . -name '*.pyc' -delete", "find . -type f -name '*.o' -exec rm {} +", "find build -delete"] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 377, SPEC-0006 AC164: a glob with no literal run of two
    // characters is broad, letters or not.
    #[test]
    fn broad_globs_with_letters_are_whole_workspace() {
        for cmd in [
            "rm -r [a-z]*",
            "rm -r *[a-z]*",
            "rm -r {a..z}*",
            "rm -r ?",
            "rm -r [!.]*",
            "rm -r a*",
            "rm -r .[!.]*",
            "chmod -R 777 [a-z]*",
            "shred [a-z]*",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in ["rm -r *.o", "rm -r src*", "rm -r {build,dist}", "rm -r build/[a-z]*", "rm [a-z]*"] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 377, SPEC-0006 AC165: `builtin cd`/`command cd`, command words
    // only known when they run, and scripts `find -exec` runs in a shell.
    #[test]
    fn hidden_cds_dynamic_command_words_and_find_exec_scripts_are_judged() {
        for cmd in [
            "builtin cd / && rm -r etc",
            "command cd ~ && rm -r x",
            "${RM:-rm} -r ~",
            "r=rm; \"$r\" -r ~",
            "$RM ~/.bashrc",
            "\"$X\" -rf /",
            "$(which rm) -r ..",
            "$DEL -r \"$DIR\"",
            "find ~ -exec sh -c 'rm \"$1\"' _ {} \\;",
            "find / -exec bash -c 'shred -u \"$0\"' {} +",
            "find . -exec timeout 5 rm {} +",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in [
            "command -v cd && rm -r build",
            "\"$PYTHON\" /opt/tools/x.py",
            "$CC -o out main.c",
            "\"$EDITOR\" notes.md",
            "find . -exec grep -l rm {} +",
            "find . -name '*.o' -exec sh -c 'rm \"$1\"' _ {} \\;",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 376, SPEC-0006 AC166: with the workspace root known, an
    // absolute path under it (and a `cd` to it) is judged like the relative
    // path it names; without it, nothing changes.
    #[test]
    fn absolute_paths_under_the_workspace_root_are_inside() {
        use super::super::shell_risk_in;
        let roots = workspace_roots(std::path::Path::new("/abs/workspace"));
        assert_eq!(roots, ["/abs/workspace"]);
        for cmd in [
            "cd /abs/workspace && rm notes.txt",
            "cd /abs/workspace && find . -name \"*.o\" -delete",
            "cd /abs/workspace/ && rm -r target",
            "cd /abs/workspace/sub && rm -r build",
            "rm -r /abs/workspace/target",
            "rm /abs/workspace/notes.txt",
            "find /abs/workspace/build -delete",
            "git clean -fd /abs/workspace/build",
            "chmod -R u+w /abs/workspace/scripts",
        ] {
            assert_eq!(shell_risk_in(cmd, &roots), None, "{cmd} should not be a rail in the workspace");
            assert!(shell_risk(cmd).is_some(), "{cmd} is still a rail when the root is unknown");
        }
        for cmd in [
            "rm -r /abs/workspace",
            "rm -r /abs/workspace/",
            "rm -r /abs/workspace/*",
            "rm -r /abs/workspace/..",
            "rm -r /abs/workspace/../other",
            "rm -r /abs/workspace/a/../..",
            "rm -r /abs/workspace-old",
            "rm -r /abs/workspaces/x",
            "rm -r /abs",
            "cd /abs/workspace && rm -r .",
            "cd /abs/workspace && rm -r ..",
            "cd /abs/workspace && find . -delete",
            "cd /abs/workspace/.. && rm -r x",
            "find /abs/workspace -delete",
            "rm -r /abs/work*/x",
            "rm -r ~/workspace",
        ] {
            assert!(shell_risk_in(cmd, &roots).is_some(), "{cmd} should still be a rail");
        }
        // A file system root, or a relative one, is never a workspace root.
        assert!(workspace_roots(std::path::Path::new("/")).is_empty());
        assert!(workspace_roots(std::path::Path::new("C:\\")).is_empty());
        assert!(workspace_roots(std::path::Path::new("rel/ws")).is_empty());
        assert_eq!(workspace_roots(std::path::Path::new("\\\\?\\C:\\src\\ws")), ["C:/src/ws"]);
        assert!(
            shell_risk_in("rm -r C:/src/ws/target", &workspace_roots(std::path::Path::new("C:\\src\\ws"))).is_none()
        );
    }

    // Review fix M2 (iteration 503), SPEC-0006 AC247: the session's
    // scratchpad, learned after the policy is built, is judged like the
    // workspace: deletes inside it ask nothing, deletes elsewhere still do.
    #[test]
    fn extra_roots_learned_later_are_inside() {
        use super::super::{OrderedRules, Rule};
        use oxgraft_seams::{Action, ApprovalPolicy, Decision};
        let act = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let allow = vec![Rule::new("bash", "*", Decision::Allow)];
        let extra = ExtraRoots::default();
        let p = OrderedRules::with_extra(allow)
            .in_workspace(std::path::Path::new("/abs/workspace"))
            .with_extra_roots(extra.clone());
        let inside = ["rm /data/scratchpad/s-1/a.py", "rm -r /data/scratchpad/s-1/sub", "rm -f /abs/workspace/x"];
        assert!(p.needs_fresh_yes(&act(inside[0])).is_some(), "not known yet: outside");
        extra.set(&[std::path::Path::new("/data/scratchpad/s-1")]);
        for cmd in inside {
            assert_eq!(p.decide(&act(cmd)), Decision::Allow, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_none(), "{cmd}");
        }
        for cmd in [
            "rm -rf /data/scratchpad/s-1/..",
            "rm -r /data/scratchpad/s-2/x",
            "rm /data/scratchpad/s-10/a",
            "rm -r /data/x",
            "rm -rf ~/x",
        ] {
            assert!(p.needs_fresh_yes(&act(cmd)).is_some(), "{cmd} should still be a rail");
        }
        extra.set(&[]);
        assert!(p.needs_fresh_yes(&act(inside[0])).is_some(), "forgotten again");
        extra.set(&[std::path::Path::new("/")]);
        assert!(p.needs_fresh_yes(&act("rm -r /etc/x")).is_some(), "`/` is never a root");
    }

    // Review fix 376, SPEC-0006 AC166: the policy built for a workspace uses
    // its root for `decide` and `needs_fresh_yes` alike.
    #[test]
    fn policies_built_for_a_workspace_judge_paths_under_it_as_inside() {
        use super::super::{InertReads, OrderedRules, Rule};
        use oxgraft_seams::{Action, ApprovalPolicy, Decision};
        let act = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let root = std::path::Path::new("/abs/workspace");
        let allow = vec![Rule::new("bash", "*", Decision::Allow)];
        let p = OrderedRules::with_extra(allow.clone()).in_workspace(root);
        let unknown = OrderedRules::with_extra(allow.clone());
        let inert = InertReads::new(OrderedRules::with_extra(allow).in_workspace(root));
        for cmd in ["cd /abs/workspace && rm notes.txt", "cd /abs/workspace && find . -name \"*.o\" -delete"] {
            assert_eq!(p.decide(&act(cmd)), Decision::Allow, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_none(), "{cmd}");
            assert!(inert.needs_fresh_yes(&act(cmd)).is_none(), "{cmd}");
            assert_eq!(unknown.decide(&act(cmd)), Decision::Ask, "{cmd}");
        }
        for cmd in ["cd /abs/workspace && rm -r .", "rm -r /abs/workspace/.."] {
            assert_eq!(p.decide(&act(cmd)), Decision::Ask, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_some(), "{cmd}");
        }
    }

    // Review fix 382, SPEC-0006 AC167: a `cd` behind a reserved word, a brace
    // group, `eval` or `time` leaves the workspace for the rest of the line,
    // and so does any `cd` once `CDPATH` is set on the line.
    #[test]
    fn cds_behind_keywords_groups_eval_and_time_leave_the_workspace() {
        for cmd in [
            "if cd ~; then rm -r x; fi",
            "{ cd ~; rm -r x; }",
            "{ cd /; } ; rm -r etc",
            "for d in a; do cd ~; rm -r x; done",
            "while cd /; do rm -r etc; done",
            "until cd ~; do :; done; rm -r x",
            "else cd ~ && rm -r x",
            "eval cd /; rm -r etc",
            "time cd /; rm -r etc",
            // Also: nested, quoted, behind `command`, in a `case` arm.
            "eval 'cd /'; rm -r etc",
            "if eval cd ~; then :; fi; rm -r x",
            "command eval cd /; rm -r etc",
            "time -p cd /; rm -r etc",
            "! cd ~; rm -r x",
            "{ eval cd ~; }; rm -r x",
            "case x in x) cd ~;; esac; rm -r x",
            "2>/dev/null eval cd /; rm -r etc",
            // M1: `CDPATH` makes a relative `cd` go anywhere.
            "CDPATH=/ cd etc && rm -r x",
            "export CDPATH=/; cd etc && rm -r x",
            "CDPATH=/; cd etc; rm x",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        // A new process's `cd` stays there; a `cd` into the workspace is fine.
        for cmd in [
            "sh -c 'cd ~'; rm -r build",
            "bash -c 'cd / && ls'; rm -r build",
            "(cd sub; make); rm -r build",
            "if cd sub; then rm -r build; fi",
            "{ cd sub; rm -r build; }",
            "eval cd sub; rm -r build",
            "time cd sub; rm -r build",
            "echo '{ cd ~; }'; rm -r build",
            "rm -r {build,dist}",
            "find . -name '*.o' -exec rm {} \\;",
            "timeout 5 sh -c 'cd /'; rm -r build",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review fix 383, SPEC-0006 AC168: `${HOME…}` with an operator is home;
    // a broad `find` name pattern names nothing; a workspace root that is (or
    // holds) home is no root.
    #[test]
    fn home_expansions_broad_find_names_and_home_roots_are_outside() {
        for cmd in [
            "rm ${HOME:-x}/.bashrc",
            "rm ${HOME%/}/.bashrc",
            "shred -u ${HOME%/}/.ssh/id_rsa",
            "truncate -s0 ${HOME?}/.bash_history",
            "rm \"${HOME:?}/.netrc\"",
            "rm ${HOME#x}/.profile",
            "rm ${HOME/x/y}/.profile",
            "rm $HOME.bak",
            // M2: a name test that matches (nearly) anything.
            "find . -iname '*e*' -delete",
            "find . -name '[a-z]*' -delete",
            "find . -name '*' -delete",
            "find . -path './*' -delete",
            "find . -name '?*' -exec rm {} +",
        ] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a rail");
        }
        for cmd in [
            "rm \"$HOMEDIR\"/x",
            "rm ${HOMEDIR}/x",
            "find . -name '*.pyc' -delete",
            "find . -name x -delete",
            "find . -path './build/*' -delete",
            "find . -regex '.*\\.o' -delete",
        ] {
            assert_eq!(shell_risk(cmd), None, "{cmd} should not be a rail");
        }
        // M3: like `~/.ssh`, `/home/me/.ssh` is outside when the workspace is home.
        let home = std::path::Path::new("/home/me");
        assert!(roots_beside_home(std::path::Path::new("/home/me"), Some(home)).is_empty());
        assert!(roots_beside_home(std::path::Path::new("/home/me/"), Some(home)).is_empty());
        assert!(roots_beside_home(std::path::Path::new("/home"), Some(home)).is_empty());
        assert_eq!(roots_beside_home(std::path::Path::new("/home/me/ws"), Some(home)), ["/home/me/ws"]);
        assert_eq!(roots_beside_home(std::path::Path::new("/home/meta"), Some(home)), ["/home/meta"]);
        assert_eq!(roots_beside_home(std::path::Path::new("/srv/ws"), None), ["/srv/ws"]);
        let windows = std::path::Path::new("C:\\Users\\me");
        assert!(roots_beside_home(std::path::Path::new("\\\\?\\C:\\Users\\me"), Some(windows)).is_empty());
        let roots = roots_beside_home(home, Some(home));
        assert!(super::super::shell_risk_in("rm -r /home/me/.ssh", &roots).is_some());
    }

    /// [`shell_risk_in`](super::super::shell_risk_in) for the workspace the
    /// review of 382–386 probed: root `/home/me/ws`, home `/home/me`.
    fn in_ws(cmd: &str) -> Option<&'static str> {
        super::super::shell_risk_in(cmd, &["/home/me/ws".to_string()])
    }

    fn assert_rails(cmds: &[&str]) {
        for cmd in cmds {
            assert!(in_ws(cmd).is_some(), "{cmd} should be a rail");
        }
    }

    fn assert_not_rails(cmds: &[&str]) {
        for cmd in cmds {
            assert_eq!(in_ws(cmd), None, "{cmd} should not be a rail");
        }
    }

    // Review of 382–386: the commands it named as must-stay-safe add no rail
    // whatever the later fixes do (SPEC-0006 AC169).
    #[test]
    fn review_must_stay_safe_commands_are_not_rails() {
        assert_not_rails(&[
            "rm -r node_modules",
            "find . -name '*.pyc' -delete",
            "git clean -fd",
            "chmod -R +x bin",
            "truncate -s 0 app.log",
            "rm -r /home/me/ws/build",
            "rm -r /tmp/x/",
            "git clean -fdx -n",
            "find . -type d -name __pycache__ -exec rm -r {} +",
        ]);
    }

    // Review fix 387, SPEC-0006 AC169: variables and positional parameters
    // set earlier on the line stand for their values; `$OLDPWD` is outside;
    // `mktemp`'s output is a temp path; a command only known when it runs is a
    // rail when text on the line names a destructive verb.
    #[test]
    fn variables_set_on_the_line_are_expanded() {
        assert_rails(&[
            // S2: commands held in variables.
            "x='rm -rf ~'; $x",
            "x=\"rm -rf $HOME\"; $x",
            "x='rm -r ~'; eval \"$x\"",
            "set -- rm -r ~; \"$@\"",
            "IFS=,; x=rm,-r,/etc; $x",
            "export x='rm -r ~'; $x",
            "if true; then x='rm -r ~'; fi; $x",
            // The fallback: not followed, but text on the line names a verb.
            "x=(rm -r ~); \"${x[@]}\"",
            "read -r x <<< 'rm -r ~'; $x",
            "read -r x <<< 'rm -r ~'; eval \"$x\"",
            // C2: single-file deletes through variables.
            "f=~/.bashrc; rm \"$f\"",
            "F=$HOME/.bashrc; rm $F",
            "d=~; rm \"$d/.bashrc\"",
            "p=/etc/passwd; shred \"$p\"",
            "H=~; truncate -s0 $H/.bashrc",
            "p=../x; rm $p",
            "rm $OLDPWD/.bashrc",
            "rm \"${OLDPWD}/x\"",
            "local f=~/.netrc; rm \"$f\"",
            "declare -r f=~/.netrc; rm ${f}",
            // `mktemp` output with a climb is still outside.
            "rm -r \"$(mktemp -d)/..\"",
            "d=$(mktemp -d); rm -r \"$d/../..\"",
        ]);
        assert_not_rails(&[
            "rm -r \"$(mktemp -d)\"",
            "d=$(mktemp -d); rm -r \"$d\"",
            "d=$(mktemp -d) && trap 'rm -r \"$d\"' EXIT",
            "f=build/out.txt; rm \"$f\"",
            "x='ls -la'; $x",
            "x='rm -r build'; eval \"$x\"",
            "set -- a b; echo \"$@\"",
            "x='*'; rm -r \"$x\"",
            "echo '$x'; rm build/x",
        ]);
    }

    // Review fix 388, SPEC-0006 AC170: a shell, `source`, `eval` or `at` that
    // runs code from a pipe, a here-string or a substitution runs what feeds
    // it; what can't be read is a rail when a destructive verb is on the line.
    #[test]
    fn shells_fed_by_pipes_and_substitutions_run_what_feeds_them() {
        assert_rails(&[
            "echo 'rm -r ~' | sh",
            "echo rm -r ~ | bash",
            "printf 'rm -r ~\\n' | sh -s",
            "printf '%s -r %s\\n' rm ~ | sh",
            "sh <(echo rm -r ~)",
            "sh < <(echo rm -r ~)",
            "source <(echo rm -r ~)",
            ". <(echo 'rm -r ~')",
            "source /dev/stdin <<< 'rm -r ~'",
            "bash -c \"$(echo rm -r ~)\"",
            "eval \"$(echo rm -r ~)\"",
            "echo 'rm -r ~' | at now",
            "at now <<< 'rm -r ~'",
            "bash -s <<< 'rm -r ~'",
            // Not readable: a rail when a verb is anywhere on the line.
            "cat <<< 'rm -r ~' | sh",
            "echo 'rm -r ~' | tee x | sh",
            "echo 'rm -r ~' | timeout 5 sh",
            "eval \"$(cat <<< 'rm -r ~')\"",
            "sh <(cat <<< 'shred -u ~/.ssh/id_rsa')",
        ]);
        assert_not_rails(&[
            "echo 'rm -r build' | sh",
            "printf 'ls\\n' | bash -s",
            "sh <(echo ls)",
            "eval \"$(ssh-agent -s)\"",
            "cat script.sh | sh",
            "echo 'make test' | at now",
            "at -f job.sh now",
            "source .venv/bin/activate",
        ]);
    }

    // Review fix 389, SPEC-0006 AC171: an unknown wrapper is judged from each
    // later word that is a destructive verb, and an argument holding a command
    // line that mentions one is walked as a script.
    #[test]
    fn unknown_wrappers_are_judged_from_their_destructive_words() {
        assert_rails(&[
            "uv run rm -r ~",
            "poetry run rm -r ~",
            "npm exec -- rm -r ~",
            "pnpm exec rm -r ~",
            "yarn exec rm -r ~",
            "bundle exec rm -r ~",
            "mise exec -- rm -r ~",
            "direnv exec . rm -r ~",
            "dotenv -- rm -r ~",
            "fakeroot rm -r ~",
            "systemd-run rm -r ~",
            "noglob rm -r ~",
            "nocorrect rm -r ~",
            "caffeinate -i rm -r ~",
            "unbuffer rm -r ~",
            "valgrind rm -r ~",
            "ltrace rm -r ~",
            "nix-shell --run 'rm -r ~'",
            "npx -c 'rm -r ~'",
            "tmux new -d 'rm -r ~'",
            "screen -dm rm -r ~",
            "xterm -e rm -r ~",
            "wsl rm -r ~",
            "expect -c 'spawn rm -r ~'",
            // Also: other verbs, globs, `=` values.
            "uv run find ~ -delete",
            "fakeroot rm -r *",
            "systemd-run --property=x truncate -s0 ~/.bash_history",
            "nix-shell --command='shred -u ~/.ssh/id_rsa'",
            "uv run git clean -fdx",
        ]);
        assert_not_rails(&[
            "uv run rm -r build",
            "npm exec -- rimraf dist",
            "fakeroot rm build/x.o",
            "nix-shell --run 'rm -r target'",
            "docker run --rm img ls",
            "git commit -m 'drop rm -r ~ from the docs'",
            "gh pr create --title 'rm -r ~ is gone'",
            "grep -rn 'rm -r ~' docs",
            "echo rm -r ~",
            "cargo test rm",
        ]);
    }

    // Review fix 390, SPEC-0006 AC172: each alternative of a brace list is a
    // target of its own.
    #[test]
    fn brace_alternatives_are_targets_of_their_own() {
        assert_rails(&[
            "rm -r {~,x}",
            "rm -r {~/.ssh,x}",
            "rm {x,~/.bashrc}",
            "rm -r {/etc,x}",
            "rm -r x{,/..}",
            "rm -r {a,{b,~}}",
            "shred -u {notes,~/.netrc}",
            "rm -r {build,.}",
            "chmod -R 000 {src,..}",
            "find {build,~} -delete",
        ]);
        assert_not_rails(&[
            "rm -r {build,dist}",
            "rm -r {build,dist}/cache",
            "rm -r target/{debug,release}",
            "rm {a,b}.o",
            "rm -r '{~,x}'",
            "find . -name x -exec rm {} +",
        ]);
        assert_eq!(brace_alternatives("a{b,c{d,e}}f").unwrap(), ["abf", "acdf", "acef"]);
        assert_eq!(brace_alternatives("${x}{a..c}"), None);
    }

    // Review fix 391, SPEC-0006 AC173: `env -C`/`--chdir` runs its command
    // where it points, like a `cd`; `git rm` deletes like `rm`, from `-C`.
    #[test]
    fn env_and_git_directory_flags_move_like_cd() {
        assert_rails(&[
            "env -C .. rm -r ws",
            "env --chdir=.. rm -r ws",
            "env --chdir .. rm -r ws",
            "env -C ~ rm -r x",
            "env -i -C / rm -r etc",
            "env -C/ rm -r etc",
            "env -C \"$DIR\" rm -r build",
            "git -C .. rm -r ws",
            "git -C ~ rm -r x",
            "git rm -r ~/x",
            "git --work-tree=/srv rm -r app",
        ]);
        assert_not_rails(&[
            "env -C sub rm -r build",
            "env -C /home/me/ws/sub rm -r build",
            "env X=1 rm -r build",
            "git -C sub rm -r build",
            "git rm -r build",
            "git -C .. rm -r --cached ws",
            "git -C .. status",
        ]);
    }

    // Review fix 392, SPEC-0006 AC174: `find -exec` of `chmod`, `chown`,
    // `chgrp`, or `cp`/`dd`/`tee` from `/dev/null` is judged like `-delete`.
    #[test]
    fn find_exec_permission_changes_and_emptying_are_judged() {
        assert_rails(&[
            "find ~ -exec chmod 000 {} +",
            "find ~ -exec chown nobody {} +",
            "find / -execdir chgrp staff {} \\;",
            "find . -exec chmod 000 {} +",
            "find ~ -type f -exec cp /dev/null {} \\;",
            "find .. -name '*.log' -exec dd if=/dev/null of={} \\;",
        ]);
        assert_not_rails(&[
            "find . -name '*.sh' -exec chmod +x {} +",
            "find bin -exec chmod 755 {} +",
            "find . -name '*.log' -exec cp /dev/null {} \\;",
            "find ~ -name '*.md' -exec cp {} /tmp/x \\;",
        ]);
        assert_eq!(target_risk("find ~ -exec chmod 000 {} +", &[]), Some(PERMISSIONS));
        assert_eq!(target_risk("find ~ -exec cp /dev/null {} \\;", &[]), Some(OVERWRITES));
    }

    // Review fix 393, SPEC-0006 AC175: `rimraf`, `del-cli`, `srm`, `wipe`,
    // `grm` and `gnurm` are deletes; the word rail knows GNU `rm` and `srm`.
    #[test]
    fn other_delete_commands_are_verbs() {
        assert_rails(&[
            "rimraf ~",
            "npx rimraf ..",
            "pnpm dlx rimraf ~",
            "npx del-cli ~",
            "rimraf .",
            "srm -r ~",
            "wipe -r ~",
            "grm -r ~",
            "gnurm -r /etc",
            "find ~ -exec grm {} +",
            "sh -c 'gnurm ~/.bashrc'",
        ]);
        assert_not_rails(&["rimraf dist", "npx rimraf node_modules", "grm build/x.o", "srm secrets/old.key"]);
        for cmd in ["grm -rf build", "gnurm -fr x", "srm -rf x"] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a word rail");
        }
    }

    // Review fix 394, SPEC-0006 AC176: an extglob is a word: `!(…)` is broad
    // like `*`, and each alternative of the others is a target of its own.
    #[test]
    fn extglobs_are_broad_or_alternatives() {
        assert_rails(&[
            "shopt -s extglob\nrm -r !(src)",
            "rm -r !(src)",
            "rm -r @(x|..)",
            "rm -r +(x|~)",
            "rm -r ?(x|/etc)",
            "rm -r *(..)",
            "chmod -R 000 !(keep)",
            "find !(src) -delete",
            "rm -r x/@(a|../..)",
        ]);
        assert_not_rails(&[
            "rm -r build/!(keep)",
            "rm -r @(build|dist)",
            "rm *.@(o|a)",
            "rm '!(src)'",
            "! (cd sub && rm -r build)",
        ]);
        assert_eq!(extglob_alternatives("a@(b|c)d").unwrap(), ["abd", "acd"]);
        assert_eq!(extglob_alternatives("?(x)").unwrap(), ["x", ""]);
    }

    // Review fix 395, SPEC-0006 AC177: a `cd` to a named directory inside is
    // followed lexically, so `..` climbs that far before it is outside.
    #[test]
    fn cds_inside_the_workspace_are_followed_lexically() {
        assert_not_rails(&[
            "cd sub && rm -r ../build",
            "cd crates/x && rm -r ../../target",
            "cd src && cd .. && rm -r build",
            "cd /home/me/ws/sub && rm -r ../build",
            // Review fix 402: with `;` the `cd` may have failed (AC195).
            "{ cd sub; } && rm -r ../build",
            "env -C sub rm -r ../build",
            "cd a/b/.. && rm -r ../c",
        ]);
        assert_rails(&[
            "cd sub && rm -r ../..",
            "cd sub && rm -r ..",
            "cd sub && rm -r ../*",
            "cd crates/x && rm -r ../../..",
            "cd src && cd .. && rm -r ..",
            "cd src && cd ../.. && rm -r x",
            "cd sub && cd ~ && cd sub && rm -r x",
            "cd sub && find .. -delete",
            "cd a/b/.. && rm -r ../../c",
            "cd /home/me/ws/sub && rm -r ../..",
            "cd /tmp/x && rm -r ../y",
            "rm -r a/../*",
            "pushd sub && popd && rm -r ../x",
            "cd a/b && popd; rm -r ../x",
        ]);
    }

    // Review fix 396, SPEC-0006 AC178: the words after a `sh -c` script are
    // its `$0`, `$1`…
    #[test]
    fn shell_script_arguments_are_its_positional_parameters() {
        assert_rails(&[
            "sh -c 'shred -u \"$0\"' ~/.bashrc",
            "bash -c 'rm \"$1\"' _ ~/.netrc",
            "sh -c 'rm -r \"$@\"' _ build ~",
            "timeout 5 sh -c 'truncate -s0 $0' /etc/hosts",
            "bash -c 'rm \"$2\"' _ x ../y",
        ]);
        assert_not_rails(&[
            "sh -c 'rm \"$0\"' build/x.o",
            "bash -c 'rm -r \"$@\"' _ build dist",
            "find . -name '*.o' -exec sh -c 'rm \"$1\"' _ {} \\;",
            "set -- ~; sh -c 'rm \"$1\"' _ notes.txt",
        ]);
    }

    #[test]
    fn expansions_past_the_limit_are_outside() {
        assert_rails(&["rm {a,b}{c,d}{e,f}{g,h}{i,j}{k,l}{m,n}"]);
        for cmd in ["grm -rf build", "gnurm -fr x", "srm -rf x"] {
            assert!(shell_risk(cmd).is_some(), "{cmd} should be a word rail");
        }
    }

    #[test]
    fn reasons_name_the_kind_of_damage() {
        let target_risk = |c: &str| target_risk(c, &[]);
        assert_eq!(target_risk("rm -r ~"), Some(DELETES));
        assert_eq!(target_risk("truncate -s 0 ~/.bash_history"), Some(OVERWRITES));
        assert_eq!(target_risk("chmod -R 000 ~"), Some(PERMISSIONS));
        assert_eq!(target_risk("git clean -fdx"), Some(CLEAN_IGNORED));
        assert_eq!(target_risk("rm -r \"unterminated"), Some(UNINSPECTABLE));
    }

    #[test]
    fn reach_classes() {
        let r = |v: &str| reach(v, &v.replace('*', &ANY.to_string()), Cx::default());
        assert_eq!(r("src"), Reach::Inside);
        assert_eq!(r("."), Reach::Whole);
        assert_eq!(r("./"), Reach::Whole);
        assert_eq!(r("*"), Reach::Whole);
        assert_eq!(r("*.log"), Reach::Inside);
        assert_eq!(r("src/*"), Reach::Inside);
        assert_eq!(r(".."), Reach::Outside);
        assert_eq!(r("~"), Reach::Outside);
        assert_eq!(r("/"), Reach::Outside);
        assert_eq!(r("/tmp"), Reach::Outside);
        assert_eq!(r("/tmp/"), Reach::Outside);
        assert_eq!(r("/tmp/*"), Reach::Outside);
        assert_eq!(r("/tmp/../etc"), Reach::Outside);
        assert_eq!(r("/tmp/x"), Reach::Inside);
        let away = Cx { away: true, ..Cx::default() };
        assert_eq!(reach("src", "src", away), Reach::Outside);
        let any = ANY.to_string();
        assert_eq!(reach("$HOME", &any, Cx::default()), Reach::Outside);
        assert_eq!(reach("$HOME/x", &format!("{any}/x"), Cx::default()), Reach::Outside);
        assert_eq!(reach("$HOMEDIR", &any, Cx::default()), Reach::Unknown);
        assert_eq!(reach("$TMP", &any, Cx::default()), Reach::Unknown);
    }

    // Review fix 400, SPEC-0006 AC193: a part of only assignments and
    // redirections has no command word; judging it (even when an allow rule
    // matches) doesn't panic, and the rest of the line is still judged.
    #[test]
    fn assignments_with_only_redirections_are_judged_without_panicking() {
        use super::super::{OrderedRules, Rule};
        use oxgraft_seams::{Action, ApprovalPolicy, Decision};
        let cmds = ["FOO=1 > out.txt", "x=1 2>&1", "x= <<<", "FOO=bar <<< hi", "x=1 >/dev/null; ls"];
        assert_not_rails(&cmds);
        assert_rails(&["FOO=1 > out.txt; rm -r ~", "x=1 2>&1 && shred -u ~/.bashrc"]);
        let act = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let p = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in cmds {
            assert_eq!(p.decide(&act(cmd)), Decision::Allow, "{cmd}");
            assert!(p.needs_fresh_yes(&act(cmd)).is_none(), "{cmd}");
        }
    }

    /// `cmd` judged in the workspace, and how long that took.
    fn timed(cmd: &str) -> (Option<&'static str>, std::time::Duration) {
        let start = std::time::Instant::now();
        let why = in_ws(cmd);
        (why, start.elapsed())
    }

    /// A bound on one judgement that only a regression to the old seconds
    /// or minutes breaks, however slow the CI machine (review fix M5).
    const SLOW_CI_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

    /// The fastest of three judgements each of `small` and `large`, taken
    /// in turn (small, large, small, …) so that a stretch of contention
    /// slows both alike: noise (another test, a busy CI machine) only ever
    /// adds time.
    fn fastest_interleaved(small: &str, large: &str) -> (std::time::Duration, std::time::Duration) {
        let mut fastest = (std::time::Duration::MAX, std::time::Duration::MAX);
        for _ in 0..3 {
            fastest.0 = fastest.0.min(timed(small).1);
            fastest.1 = fastest.1.min(timed(large).1);
        }
        fastest
    }

    /// Judging `shape(16n)` takes at most 48 times `shape(n)` (linear is
    /// about 16, quadratic about 256; review fix C4, iteration 511, and C1,
    /// iteration 514, SPEC-0006 AC254 and AC257), each the fastest of three
    /// interleaved runs, and under [`SLOW_CI_BOUND`]. A failed comparison is
    /// taken again once before the test fails, so one burst of load can't
    /// fail it while a quadratic fails both. The wide gap between the sizes
    /// leaves room for what load and caches add to the long line (linear
    /// shapes measured up to 51 times in a release build on a busy machine,
    /// within the 20 ms), while the quadratic subscript scan of before 473
    /// measured 80 to 127 times in debug and release builds.
    fn assert_linear(shape: fn(usize) -> String, n: usize) {
        let (small_cmd, large_cmd) = (shape(n), shape(16 * n));
        let head = &large_cmd[..large_cmd.len().min(24)];
        let mut seen = Vec::new();
        for _ in 0..2 {
            let (small, took) = fastest_interleaved(&small_cmd, &large_cmd);
            assert!(took < SLOW_CI_BOUND, "{head}… took {took:?}");
            if took < small * 48 + std::time::Duration::from_millis(20) {
                return;
            }
            seen.push(format!("{took:?} vs {small:?}"));
        }
        panic!("{head}… took {} at n/16", seen.join(", then "));
    }

    // Review fix 401, SPEC-0006 AC194: brace lists, extglobs, variables and
    // printed text that expand past their limits are judged in bounded time
    // and fail closed (each took seconds to minutes, or gigabytes, before).
    #[test]
    fn pathological_expansions_finish_quickly_and_fail_closed() {
        let cmds = [
            format!("rm {}", "{a,b}".repeat(26)),
            format!("rm -r {}", "@(a|b)".repeat(20)),
            format!("rm -r {}{}", "{a,b}".repeat(13), "@(a|b)".repeat(13)),
            format!("rm -r {}b{}", "{a,".repeat(3000), "}".repeat(3000)),
            format!("rm -r {}", "@(a)".repeat(5000)),
            format!("x=ab; {}rm -r \"$x\"", "x=$x$x; ".repeat(34)),
            format!("printf '{}%s' {}| sh", "x".repeat(20_000), "a ".repeat(10_000)),
            format!("set -- {}; {}", "a ".repeat(1000), "echo \"$@\" ".repeat(3000)),
        ];
        // A generous bound (review fix M5, iteration 506): these took seconds
        // to minutes before, well under a second now even in a debug build,
        // and CI machines run 2-3 times slower than a laptop.
        for cmd in &cmds {
            let (why, took) = timed(cmd);
            assert!(why.is_some(), "{}… should be a rail", &cmd[..40]);
            assert!(took < SLOW_CI_BOUND, "{}… took {took:?}", &cmd[..40]);
        }
        // Many unclosed brackets cost no scan each (harmless: no rail needed).
        // Judged by growth (review fix M5, iteration 506, as in fa35668; C4,
        // iteration 511; C1, iteration 514, SPEC-0006 AC257): sixteen times
        // the line takes at most 48 times as long, where quadratic would take
        // 256; the clock alone flaked on slow CI machines.
        let shapes: [fn(usize) -> String; 7] = [
            |n| format!("rm -r {}a{}", "{".repeat(n), "}".repeat(n)),
            |n| format!("rm -r {}", "[a".repeat(n)),
            // Review fix 473: an array-subscript check scanned to the next `]`
            // from each `[` (quadratic: 1.2 s on CI at 20 000).
            |n| format!("echo {}", "[a".repeat(2 * n)),
            |n| format!("echo {}", "!(a) ".repeat(n)),
            // Review fix 479, SPEC-0006 AC234: each `((` searched to the end
            // of the line for its `))` (3.1 s for 60 000 in a release build).
            |n| format!("echo {}", "((".repeat(3 * n)),
            |n| format!("echo {}", "((a))".repeat(n / 2)),
            |n| format!("echo {}", "function ".repeat(n / 2)),
        ];
        for shape in shapes {
            assert_linear(shape, 1_250);
        }
        // A variable too long to follow is only known when it runs.
        let long = "a".repeat(MAX_VALUE + 1);
        assert_rails(&[&format!("x={long}; rm -r \"$x\"")]);
        assert_not_rails(&[&format!("x={long}; rm \"$x\""), &format!("echo {long}")]);
    }

    // Review fix 402, SPEC-0006 AC195: a `cd` inside the workspace holds only
    // for what it chains to with `&&` in the same shell; after `;`, `||`,
    // `|`, `&`, the end of a subshell or a function body it may not have run
    // there, so `..` counts from the root (each was allowed by 395).
    #[test]
    fn cds_hold_only_for_what_they_chain_to() {
        assert_rails(&[
            "(cd sub); rm -r ../x",
            "(cd sub) && rm -r ../x",
            "cd sub & rm -r ../x",
            "cd sub | true; rm -r ../x",
            "cd nosuchdir; rm -r ../x",
            "cd buidl || true; rm -r ../x",
            "false && cd sub; shred -u ../notes",
            "f() { cd sub; }; shred -u ../notes",
            "pushd sub; pushd +1; shred -u ../../.bashrc",
            "pushd sub && pushd -0 && rm -r ../x",
            "{ cd sub; }; rm -r ../build",
            "cd sub\nrm -r ../x",
            "if cd sub; then rm -r ../x; fi",
        ]);
        assert_not_rails(&[
            "cd sub && rm -r ../x",
            "(cd sub && rm -r ../x)",
            "cd sub && (rm -r ../x)",
            "{ cd sub; } && rm -r ../x",
            "cd sub && rm -r ../x; ls",
            "cd sub && cd deeper && rm -r ../../x || true",
        ]);
    }

    // Review fix 403, SPEC-0006 AC196: only an assignment that runs whenever
    // the line gets there, in this shell, sets a known value; what is set
    // elsewhere, or touched by `unset`, `shift`, `read`, an append to an
    // unknown value, a nameref and the like, or set twice on the line, is
    // only known when it runs (each was allowed by 387).
    #[test]
    fn variables_set_where_they_may_not_hold_are_unknown() {
        assert_rails(&[
            "x=sub; unset x; rm -r \"$x\"/*",
            "x=~; (x=sub); rm -r \"$x\"",
            "x=~; true || x=sub; rm -r \"$x\"",
            "x=~; if false; then x=sub; fi; rm -r \"$x\"",
            "x=~; f() { x=sub; }; rm -r \"$x\"",
            "x=~; echo | x=sub; rm -r \"$x\"",
            "x=~; x=sub & rm -r \"$x\"",
            "x=sub; x+=/../..; rm -r \"$x\"",
            "set -- sub ~; shift; rm -r \"$1\"",
            "set -- ~; (set -- sub); rm -r \"$1\"",
            "declare -n x=HOME; rm -r \"$x\"",
            "f() { local -n x=HOME; rm -r \"$x\"; }",
            "typeset -n x=HOME; rm -r \"$x\"",
            // Loops and functions called later.
            "x=sub; for i in 1 2; do rm -r \"$x\"; x=~; done",
            "f() { x=~; }; x=sub; f; rm -r \"$x\"",
            "set -- sub; for i in 1 2; do rm -r \"$1\"; set -- ~; done",
            // Other ways to set a name.
            "x=sub; read -r x < f; rm -r \"$x\"",
            "x=sub; printf -v x %s ~; rm -r \"$x\"",
            "x=sub; mapfile x < f; rm -r \"$x\"",
            "x=sub; for x in ~; do rm -r \"$x\"; done",
            "x=sub; . ./env.sh; rm -r \"$x\"",
            "x=sub; eval \"$y\"; rm -r \"$x\"",
            "x=sub; true && x=~; rm -r \"$x\"",
        ]);
        assert_not_rails(&[
            "x=sub; rm -r \"$x\"",
            "x=build && rm -r \"$x\"",
            "x=build; x+=/cache; rm -r \"$x\"",
            "set -- build dist; rm -r \"$@\"",
            "{ x=build; }; ls",
        ]);
        // The append to a known value is followed.
        assert_rails(&["x=~; x+=/.ssh; rm \"$x\""]);
    }

    // Review fix 407, SPEC-0006 AC200: only `mktemp`'s bare output is a temp
    // path; with a suffix it is `/…` or a relative path if `mktemp` failed.
    #[test]
    fn mktemp_output_with_a_suffix_is_unknown() {
        assert_rails(&[
            "d=$(mktemp -d); rm -r \"$d\"/*",
            "rm -r \"$(mktemp -d)\"/*",
            "d=$(mktemp -d); rm -r \"$d/build\"",
            "rm -r \"$(mktemp -d)\"x",
            "d=$(mktemp -d); rm \"$d/../../etc/passwd\"",
        ]);
        assert_not_rails(&["d=$(mktemp -d); rm -r \"$d\"", "rm -r \"$(mktemp -d)/\"", "d=$(mktemp); rm \"$d.bak\""]);
    }

    // Review fix 408, SPEC-0006 AC201: paths a command run in a container
    // (`docker exec`, `kubectl exec`) deletes are the container's, not the
    // host's; what it signals is still judged.
    #[test]
    fn container_exec_paths_are_not_host_targets() {
        assert_not_rails(&[
            "docker exec app rm -r /app/node_modules",
            "docker compose exec web rm -r /srv/cache",
            "kubectl exec pod -- rm -r /data/tmp",
            "podman exec -it db sh -c 'rm -r /var/lib/x/*'",
        ]);
        assert_rails(&[
            "docker run --rm -v /srv:/x img rm -r /x",
            "docker exec app rm -r /tmp/x && rm -r ~",
            "docker exec app sh -c 'pkill node'",
            "docker cp app:/x . && rm -r ../x",
        ]);
    }

    // Review fix 422, SPEC-0006 AC208: a name set where it may not hold may
    // hold that value or what it held before, and each is judged; a value
    // too long to follow that isn't a plain relative name is a rail.
    #[test]
    fn values_that_may_hold_are_each_judged() {
        let slashes = "/".repeat(5000);
        let spaces = " ".repeat(5000);
        assert_rails(&[
            "true && F=~/.bashrc; rm $F",
            "{ F=~/.bashrc; rm $F; }",
            "( F=~/.bashrc; rm $F )",
            "if true; then F=~/.bashrc; rm \"$F\"; fi",
            "f() { F=~/.bashrc; rm $F; }; f",
            "true && F=/etc/hosts; rm $F",
            "true && F=~/.bashrc; rm -f $F",
            "true && F=~/.bashrc; truncate -s0 $F",
            "true && T=~/.ssh; shred -u $T/id_rsa",
            "true && P=-1; kill $P",
            "{ P=-1; kill $P; }",
            "true && P=$(pgrep node); kill $P",
            "for i in 1 2; do rm \"$F\"; F=~/.bashrc; done",
            "x=build; true && x=~; G=$x; rm $G",
            "set -- a ~; shift; rm \"$1\"",
            &format!("F=~{slashes}.bashrc; rm $F"),
            &format!("F=/etc{slashes}passwd; shred -u $F"),
            &format!("set -- ~{slashes}.bashrc; rm \"$1\""),
            &format!("P='-1{spaces}'; kill $P"),
            &format!("sh -c 'rm \"$0\"' ~{slashes}.bashrc"),
        ]);
        assert_not_rails(&[
            "true && F=build/out.txt; rm $F",
            "{ F=build/out.txt; rm \"$F\"; }",
            "if [ -f a ]; then F=build/x; fi; rm -f \"$F\"",
            "true && P=$!; kill $P",
            "x=a; true && x=b; y=c; true && y=d; rm \"$x\" \"$y\"",
            "set -- a b; shift; rm \"$1\"",
            "for f in *.txt; do a=$f; b=$f; c=$f; d=$f; e=$f; echo \"$a $b $c $d $e\"; done",
        ]);
        // More mixes than can be read fails closed, quickly, for a command
        // that destroys; one that only prints is no rail (review fix 443).
        let names = ["a", "b", "c", "d", "e", "g", "h"];
        let sets: String = names.iter().map(|n| format!("true && {n}=x; ")).collect();
        let reads: String = names.iter().map(|n| format!("${n} ")).collect();
        let (why, took) = timed(&format!("{sets}rm -r {reads}"));
        assert_eq!(why, Some(TOO_LARGE));
        assert!(took < SLOW_CI_BOUND, "took {took:?}");
        let (why, took) = timed(&format!("{sets}echo {reads}"));
        assert_eq!(why, None);
        assert!(took < SLOW_CI_BOUND, "took {took:?}");
    }

    // Review fix 423, SPEC-0006 AC209: a line of many assignments (200 KB)
    // is judged in time linear in its length (it was quadratic).
    #[test]
    fn many_assignments_are_judged_in_linear_time() {
        let names = |n: usize| (0..n).map(|i| format!("a{i}=1; ")).collect::<String>();
        let shapes = |n: usize| {
            [
                format!("{{ {}}}; rm $a1", names(n)),
                format!("{}rm $a1", names(n)),
                format!("for i in 1; do {}rm -f $a1; done", names(n)),
            ]
        };
        // Judged by growth, not only by a clock, so a slow CI machine doesn't
        // fail it (macOS took 2.06 s where Linux takes 0.9 s).
        // Each time is the best of three, so one sample slowed by other tests
        // running in parallel doesn't skew the ratio.
        let best = |line: &str| {
            let runs = [timed(line), timed(line), timed(line)];
            let why = runs[0].0;
            (why, runs.iter().map(|r| r.1).min().unwrap())
        };
        // A quarter and the full size: linear growth is about 4x, quadratic
        // about 16x, so the 8x bound leaves room for a loaded machine.
        for (quarter, full) in shapes(5_000).iter().zip(shapes(20_000).iter()) {
            let (_, small) = best(quarter);
            let (why, took) = best(full);
            assert_eq!(why, None, "{}…", &full[..30]);
            assert!(
                took < small * 8 + std::time::Duration::from_millis(300),
                "{}… took {took:?} vs {small:?}",
                &full[..30]
            );
            assert!(took < std::time::Duration::from_secs(8), "{}… took {took:?}", &full[..30]);
        }
    }

    // Review fix 421, SPEC-0006 AC207: after `source`, `eval` of unknown
    // text, `shopt -s cdable_vars` or a `BASH_ENV`, a `cd` may go anywhere.
    #[test]
    fn cds_after_unknown_setup_code_may_go_anywhere() {
        assert_rails(&[
            "source ./env.sh; cd etc && rm hosts",
            ". ./env.sh && cd etc && rm hosts",
            "eval \"$SETUP\" && cd etc && rm hosts",
            "shopt -s cdable_vars; etc=/etc; cd etc && rm hosts",
            "BASH_ENV=./env.sh bash -c 'cd etc && rm hosts'",
        ]);
        assert_not_rails(&[
            "cd etc && rm hosts",
            "eval 'echo hi' && cd etc && rm hosts",
            "source ./env.sh && rm build/x",
        ]);
    }

    // Review fix 420, SPEC-0006 AC206: a container runs the command only
    // when `exec` is the subcommand, not a word anywhere.
    #[test]
    fn container_exec_must_be_the_subcommand() {
        assert_rails(&[
            "docker run --rm --name exec -v \"$HOME:$HOME\" alpine rm \"$HOME/.bashrc\"",
            "docker run --rm -e MODE=x --entrypoint exec img rm -r ~",
            "podman run -v ~:/h img exec rm -r ~/x",
            "kubectl --weird exec pod -- rm -r ~",
        ]);
        assert_not_rails(&[
            "docker container exec app rm -r /app/cache",
            "kubectl -n prod exec pod -- rm -r /data/tmp",
            "docker compose --file dev.yml exec web rm -r /srv/cache",
            "kubectl --context=staging exec pod -- rm -r /data/tmp",
        ]);
    }

    // Review fix 409, SPEC-0006 AC202: a command word that only expands a
    // variable the line never sets comes from the environment, so quoted
    // text on the line that names a destructive verb can't be it.
    #[test]
    fn environment_commands_are_not_text_on_the_line() {
        assert_not_rails(&[
            "git commit -m \"rm dead code\" && $EDITOR notes.md",
            "git commit -m 'drop the rm wrapper'; \"${PAGER}\" log.txt",
            "echo 'shred is gone' && eval \"$EDITOR\" x",
        ]);
        assert_rails(&[
            "x='rm -r ~'; $x",
            "read -r EDITOR <<< 'rm -r ~'; $EDITOR",
            "for c in 'rm -r ~'; do $c; done",
            "printf -v c 'rm -r ~'; $c",
            "echo 'rm -r ~' > f; $(cat f)",
            "x=(rm -r ~); \"${x[@]}\"",
        ]);
    }

    // Review fix 440, SPEC-0006 AC210: `shift N` past the end leaves the
    // parameters as they were (POSIX), so any counted `shift` may leave
    // them, move them or make them anything.
    #[test]
    fn counted_shifts_may_leave_the_parameters_as_they_were() {
        assert_rails(&[
            "set -- /../../etc; shift 3; rm -r \"sub$1\"",
            "set -- -1 x; shift 3; kill \"$1\"",
            "set -- a ~; shift 1; rm \"$1\"",
            "set -- a b c; shift $n; rm -r \"$1\"",
        ]);
        assert_not_rails(&["set -- a b; shift; rm \"$1\"", "set -- a b c; shift 2; rm \"$1\""]);
    }

    // Review fix 441, SPEC-0006 AC211: assignments before a special builtin
    // (`:`, `eval`, `export`, `set` …) persist, so the name may hold that
    // value afterwards.
    #[test]
    fn assignments_before_special_builtins_persist() {
        assert_rails(&[
            "x=sub; x=~ :; rm -r $x",
            "x=-1 :; kill $x",
            "F=~/.bashrc eval true; rm \"$F\"",
            "x=sub; x=/ export y=1; rm -r \"$x/etc\"",
        ]);
        assert_not_rails(&["x=sub; x=~ echo hi; rm -r \"$x\"", "x=sub; x=build :; rm -r \"$x\""]);
    }

    // Review fix 442, SPEC-0006 AC212: a name that may hold 63 values,
    // read by many assignments or commands on a line of 8 KB or more, is
    // judged well under 200 ms in a debug build (it took up to 14 s).
    #[test]
    fn many_reads_of_a_name_of_many_values_are_judged_quickly() {
        let values: String = (1..63).map(|i| format!("true && a=v{i}; ")).collect();
        let lines = [
            (
                format!("a=v0; {values}{}rm -f \"$n5\"", (0..900).map(|i| format!("n{i}=$a; ")).collect::<String>()),
                true,
            ),
            (format!("a=v0; {values}{}echo done", (0..900).map(|_| "echo $a; ").collect::<String>()), true),
            (
                format!("a=v0; {values}{}echo done", (0..600).map(|i| format!("n{i}=\"$a/x\"; ")).collect::<String>()),
                false,
            ),
            (
                format!("a=v0; {values}{}echo done", (0..480).map(|i| format!("export n{i}=$a; ")).collect::<String>()),
                false,
            ),
            (format!("a=v0; {values}{}echo done", (0..900).map(|_| "rm -f $a; ").collect::<String>()), false),
        ];
        for (cmd, safe) in &lines {
            assert!(cmd.len() >= 8 * 1024, "{} bytes", cmd.len());
            let (why, took) = timed(cmd);
            if *safe {
                assert_eq!(why, None, "{}…", &cmd[cmd.len() - 40..]);
            } else {
                // A line past the budget fails closed.
                assert!(why.is_none() || why == Some(TOO_LARGE), "{why:?}");
            }
            // Well under a second in a debug build; before the fix these
            // lines took 9-14 s. Bounded generously for slow CI (review fix
            // M5, iteration 506).
            assert!(took < SLOW_CI_BOUND, "{}… took {took:?}", &cmd[cmd.len() - 40..]);
        }
        // Assignments copy what they read, whatever their number.
        assert_rails(&["true && a=~; b=$a; c=\"$b\"; d=${c}; rm \"$d/.bashrc\""]);
        assert_not_rails(&["a=build; true && a=out; b=$a; c=\"$b\"; rm -r \"$c/x\""]);
    }

    // Review fix 443, SPEC-0006 AC213: past 64 mixes a command that only
    // prints, copies or reads is judged once; one that may destroy, signal,
    // run code or change the shell is a rail, and so is a word of an
    // unknown program whose values join into a destructive verb.
    #[test]
    fn many_mixes_rail_only_commands_that_may_destroy() {
        assert_not_rails(&[
            "if [ -n \"$CI\" ]; then MODE=release; TARGET=x86_64; OUT=dist; V=1; else MODE=debug; TARGET=aarch64; \
             OUT=build; V=0; fi; cargo build --profile \"$MODE\" --target \"$TARGET\" && cp \
             \"target/$TARGET/$MODE/app\" \"$OUT/app-$V\"",
            "case \"$1\" in a) X=1 Y=2 Z=3 W=4;; b) X=5 Y=6 Z=7 W=8;; esac; echo $X$Y$Z$W",
            "case \"$1\" in a) X=1 Y=2 Z=3 W=4;; b) X=5 Y=6 Z=7 W=8;; esac; cargo build --features $X$Y$Z$W",
            "case \"$1\" in a) X=1 Y=2 Z=3 W=4;; b) X=5 Y=6 Z=7 W=8;; esac; if true; then echo $X $Y $Z $W; fi",
        ]);
        let arms = "case \"$1\" in a) A=r B=m C=x D=y;; b) A=1 B=2 C=3 D=4;; esac; ";
        for cmd in [
            "rm -f $A$B$C$D",
            "foo $A$B -r ~ $C$D",
            "xargs $A $B $C $D",
            "cd $A$B$C$D && rm x",
            "sh -c \"$A $B $C $D\"",
            "kill $A $B $C $D",
        ] {
            assert_eq!(in_ws(&format!("{arms}{cmd}")), Some(TOO_LARGE), "{cmd}");
        }
    }

    // Review fix 446, SPEC-0006 AC216: a virtualenv's activate script in
    // the workspace doesn't make a later `cd` go anywhere; other sourced
    // files still do.
    #[test]
    fn virtualenv_activation_keeps_cds_followed() {
        assert_not_rails(&[
            "source .venv/bin/activate && cd sub && rm -r build",
            ". venv/bin/activate; cd sub; rm -r build",
            "source ./env/Scripts/activate && cd sub && rm -r build",
        ]);
        assert_rails(&[
            "source ../venv/bin/activate && cd etc && rm hosts",
            "source /opt/venv/bin/activate && cd etc && rm hosts",
            "source \"$VENV/bin/activate\" && cd etc && rm hosts",
            "source .venv/bin/activate.sh && cd etc && rm hosts",
            "source .venv/bin/activate x && cd etc && rm hosts",
            "source .venv/bin/activate && rm -r ~/x",
        ]);
    }
    // Review fix 462, SPEC-0006 AC217: where `IFS` may hold anything but one
    // known value, an unquoted expansion may split into any command; an
    // assignment before a plain command word only that command sees.
    #[test]
    fn unquoted_expansions_split_on_an_unknown_ifs_are_rails() {
        assert_rails(&[
            "true && IFS=,; X=rm,-r,/home/me; $X",
            "{ IFS=,; }; X=rm,-r,/home/me; uv run $X",
            "IFS=$1; X=rm,-r,/home/me; uv run $X",
            "read IFS; X=rm,-r,/home/me; uv run $X",
            "printf -v IFS , ; X=rm,-r,/home/me; uv run $X",
            "IFS=, :; X=rm,-r,/home/me; uv run $X",
            "true && IFS=,; X=x,/home/me/.bashrc; rm $X",
            "case x in x) ;; esac; IFS=,; X=rm,-r,/home/me; $X",
            "true && IFS=.; X=rm.-r./home/me; $X",
            "IFS=.; X=rm.-r./home/me; $X",
            "sh -c 'true && IFS=,; X=rm,-r,/home/me; $X'",
            // Review fix 474, SPEC-0006 AC229: what the walk learned of
            // `IFS` counts though the text never names it.
            "eval I''FS=,; X=rm,-r,/home/me; $X",
            "export I\"\"FS=,; X=rm,-r,/home/me; $X",
            "x=I; eval ${x}FS=,; X=rm,-r,/home/me; $X",
            "eval I''FS=,; X=x,/home/me/.bashrc; rm $X",
        ]);
        let arms = "case \"$1\" in a) A=1 B=1 C=1;; b) A=2 B=2 C=2;; c) A=3 B=3 C=3;; esac; if true; then D=1 E=1 \
                    F=1; else D=2 E=2 F=2; fi; IFS=,; X=rm,-r,/home/me; ";
        for run in ["uv run", "pnpm exec", "bundle exec", "poetry run", "ssh host"] {
            assert_rails(&[&format!("{arms}{run} $X $A $B $C $D $E $F")]);
        }
        assert_not_rails(&[
            "while IFS= read -r f; do rm \"$f\"; done < files.txt",
            "find . -name '*.txt' | while IFS= read -r f; do wc -l $f; done",
            "IFS=, read -r a b <<< \"$x\"; rm \"build/$a\" $b",
            "IFS=,; X=a,b; echo $X",
            "true && IFS=,; X=build; rm -r \"$X\"",
        ]);
    }

    // Review fix 474, SPEC-0006 AC229: `IFS` set where its text is split by
    // quotes, or a name built when the line runs, may split an unquoted
    // expansion; the text scan only makes the walk stricter.
    #[test]
    fn ifs_set_through_quotes_or_built_names_is_followed() {
        assert_rails(&[
            "eval I''FS=,; X=rm,-r,/home/me; $X",
            "export I\"\"FS=,; X=rm,-r,/home/me; uv run $X",
            "x=I; eval ${x}FS=,; X=rm,-r,/home/me; uv run $X",
            "n=IFS; eval $n=,; X=rm,-r,/home/me; uv run $X",
            "export $(echo I)FS=,; X=rm,-r,/home/me; uv run $X",
        ]);
        assert_not_rails(&[
            "OLD=$IFS; X=a,b; uv run $X",
            "while IFS= read -r f; do rm \"$f\"; done < files.txt",
            "IFS=, read -r a b <<< \"$x\"; rm \"build/$a\" $b",
            "eval \"$(ssh-agent -s)\"; ssh-add $KEY",
            "export PATH=$HOME/.cargo/bin:$PATH; cargo build $FLAGS",
        ]);
        assert!(builds_names("eval ${x}FS=,") && builds_names("export $k=$v") && !builds_names("export A=$v"));
    }

    // Review fix 463, SPEC-0006 AC218: an alias definition is a rail; the
    // shell expands it in later lines of the script, unseen.
    #[test]
    fn alias_definitions_are_rails() {
        assert_rails(&[
            "alias x='rm -r'\nx /home/me",
            "alias echo='rm -r'\necho /home/me",
            "alias x=kill\nx -1",
            "alias x='rm -r' y=ls",
            "eval \"alias x='rm -r'\"\nx ~",
            "sh -c \"alias x='rm -r'\nx ~\"",
            "command alias x=kill",
            "BASH_ALIASES[x]='rm -r'",
        ]);
        assert_not_rails(&["alias", "alias ll", "git config alias.co checkout", "grep -rn alias src"]);
        // Review fix 483, SPEC-0006 AC238: an alias that only lists,
        // prints or searches stays allowed; any other is a rail.
        assert_not_rails(&["alias ll='ls -la'", "alias g='grep -rn' l=ls", "alias ll='ls -la'\nll src"]);
        assert_rails(&[
            "alias ll='ls -la' x='rm -r'",
            "alias l='ls '",
            "alias l='ls $X'",
            "alias l='ls; rm -r ~'",
            "alias l='ls -la /home/me | xargs rm'",
            "alias g=git",
            "alias x=xargs",
            "alias c='cat -- rm'",
            "alias l=\"ls\tx\"",
            "alias cd=ls",
            "alias echo='ls'",
            "alias true=pwd",
        ]);
    }

    // Review fix 464, SPEC-0006 AC219: in a line that defines a function, a
    // command that destroys or signals what the positional parameters name
    // is a rail, and a command named like a function the line defines is
    // judged as the program its words may run.
    #[test]
    fn functions_that_forward_their_arguments_to_a_signaller_are_rails() {
        assert_rails(&[
            "f() { kill \"$@\"; }; f -1",
            "f() { kill $1; }; f -1",
            "f() { kill -9 \"$@\"; }; f 0",
            "f () { kill \"${@:1}\"; }; f -1",
            "function f { kill $1; }; f -1",
            "f() { rm \"$1\"; }; f ~/.bashrc",
            "f() { sudo pkill \"$@\"; }; f node",
            "cat() { \"$@\"; }; cat rm -r ~",
            "case \"$1\" in a) A=1 B=1 C=1;; b) A=2 B=2 C=2;; c) A=3 B=3 C=3;; esac; if true; then D=1 E=1 F=1; \
             else D=2 E=2 F=2; fi; cat() { kill \"$@\"; }; cat -1 $A$B$C$D$E$F",
        ]);
        assert_not_rails(&[
            "f() { echo \"$@\"; }; f a b",
            "build() { cargo build --release \"$@\"; }; build --features x",
            "kill $1",
            "node -e \"console.log(process.version)\"",
        ]);
    }

    // Review fix 477, SPEC-0006 AC232: a line that defines a function or
    // runs `eval` and sends any signal is a rail.
    #[test]
    fn functions_and_eval_beside_any_signal_are_rails() {
        assert_rails(&[
            "f() { local a=$1; kill -9 $a; }; f -1",
            "f() { a=$1; kill -9 $a; }; f -1",
            "f() { for p; do kill $p; done; }; f -1",
            "eval 'f(''){ kill \"$@\"; }'; f -1",
            "eval \"$CMD\"; pkill node",
            "function stop { kill $PID; }; stop",
        ]);
        assert_not_rails(&[
            "build() { cargo build --release \"$@\"; }; build --features x",
            "t() { npm test -- \"$@\"; }; t foo",
            "run() { \"$@\"; }; run cargo test",
            "eval \"$(ssh-agent -s)\" && ssh-add",
            "kill $(cat server.pid)",
        ]);
    }

    // Review fix 465, SPEC-0006 AC220: assignments before a command word
    // only known when it runs may persist, as it may be a special builtin.
    #[test]
    fn assignments_before_a_dynamic_command_word_may_persist() {
        assert_rails(&[
            "x=sub; x=~ $(echo :); rm -r $x",
            "x=sub; x=~ $E; rm -r $x",
            "x=sub; x=/etc \"$C\" true; rm -r \"$x\"",
            "x=1234; x=-1 `echo :`; kill $x",
        ]);
        assert_not_rails(&[
            "x=sub; x=~ command :; rm -r \"$x\"",
            "x=sub; x=~ echo hi; rm -r \"$x\"",
            "x=sub; FOO=1 $EDITOR notes.md; rm -r \"$x\"",
        ]);
    }

    // Review fix 466, SPEC-0006 AC221: a line that keeps a finder's output
    // and sends any signal is a rail, however the pids reach it.
    #[test]
    fn a_kept_finder_output_and_any_signal_on_one_line_are_a_rail() {
        assert_rails(&[
            "for p in $(pgrep node); do q=$p; kill $q; done",
            "f() { kill $1; }; for p in $(pgrep node); do f $p; done",
            "set -- $(pgrep node); shift; kill $1",
            "pgrep node | sed 's/^/kill /' | sh",
            "readarray -t a < <(pgrep node); kill \"${a[@]}\"",
            "pgrep node > pids; kill $(cat pids)",
            "P=$(pidof server); Q=$P; kill -TERM $Q",
        ]);
        assert_not_rails(&[
            "lsof -i :3000; kill $(cat server.pid)",
            "pgrep -f server; kill %1",
            "ps aux | grep node",
            "kill $(cat server.pid)",
        ]);
    }

    // Review fix M6 (iteration 507), SPEC-0006 AC249: a `for`/`select`
    // header's words are values, and `du`, `df`, `tree` and checksum tools
    // run nothing, so an outside glob there no longer reads as a signaller;
    // what the loop body or a substitution does is still judged.
    #[test]
    fn loop_headers_and_size_tools_with_outside_globs_are_no_signallers() {
        assert_not_rails(&[
            "for f in /tmp/*; do cat $f; done",
            "for f in $(mktemp -d)/*; do :; done",
            "D=$(mktemp -d); for f in \"$D\"/*; do echo \"$f\"; done",
            "select f in /var/log/*; do echo $f; break; done",
            "du -sh ~/.cache/*",
            "du -sh /var/log/*",
            "sha256sum /tmp/* > sums.txt",
        ]);
        assert_rails(&[
            "for f in /tmp/*; do rm -r $f; done",
            "for x in $(pkill node); do :; done",
            "for x in $(rm -r ~); do :; done",
            "for p in $(pgrep node); do kill $p; done",
            "for f in /bin/k*; do $f -9 -1; done",
            "for f in /bin/*; do \"$f\" -9 -1; done",
            "for f in /bin/k*; do eval \"$f -9 -1\"; done",
            "for f in /tmp/*; do sh $f; done",
            "for f in /tmp/*; do cat $f | sh; done",
            "du -sh ~/.cache/* | xargs rm -r",
            "fakeroot /tmp/* -9 -1",
            // Review fix S1 (iteration 508), SPEC-0006 AC250: a loop inside
            // a substitution is judged with its own body's commands.
            "echo $(for f in /bin/k*; do $f -9 -1; done)",
            "x=$(for f in /bin/k*; do $f -9 -1; done)",
            "echo `for f in /bin/k*; do $f -9 -1; done`",
            "cat <(for f in /bin/k*; do $f -9 -1; done)",
            "echo \"$(for f in /bin/k*; do \"$f\" -9 -1; done)\"",
            "for f in /bin/k*; do echo ${f:?$($f -9 -1)}; done",
            "echo $(echo $(for f in /bin/k*; do $f -9 -1; done))",
        ]);
        // SPEC-0006 AC250: inert substitutions keep the loop allowed.
        assert_not_rails(&["for f in /tmp/*; do echo $(basename $f); done", "x=$(for f in /tmp/*; do echo $f; done)"]);
    }

    // Review fix (iteration 513), SPEC-0006 AC256: past the nesting the
    // walk reads, a line is a rail whatever it names; before, only a
    // destructive verb there was, so a signaller six levels deep ran.
    #[test]
    fn nesting_past_the_limit_is_a_rail() {
        let nest = |n: usize, body: &str| format!("{}{body}{}", "echo $(".repeat(n), ")".repeat(n));
        for body in
            ["kill -9 -1", "/bin/kill -9 -1", "pkill node", "killall node", "for f in /bin/k*; do $f -9 -1; done"]
        {
            for n in 1..=8 {
                assert!(in_ws(&nest(n, body)).is_some(), "{} should be a rail", nest(n, body));
            }
        }
        assert_eq!(in_ws(&nest(6, "date")), Some(TOO_DEEP));
        assert_eq!(in_ws(&nest(6, "kill -9 -1")), Some(TOO_DEEP));
        // Six `sh -c` levels count the same way.
        let mut cmd = "kill -9 -1".to_string();
        for _ in 0..7 {
            cmd = format!("sh -c {}", shell_quote(&cmd));
        }
        assert!(in_ws(&cmd).is_some(), "{cmd} should be a rail");
        // Everyday nesting stays allowed.
        assert_not_rails(&[
            "echo $(date)",
            "cd \"$(git rev-parse --show-toplevel)\" && ls",
            "echo $(basename $(dirname $(pwd)))",
            "x=$(echo $(echo $(echo $(echo $(echo hi)))))",
        ]);
    }

    fn shell_quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    // Review fix 467, SPEC-0006 AC222: a glob that may name a judged program
    // is judged as it, and an expansion or glob where a runner expects its
    // program is a command word only known when it runs.
    #[test]
    fn globs_and_expansions_where_a_runner_expects_its_program_are_judged() {
        assert_rails(&[
            "uv run /bin/r[m] -r /home/me",
            "uv run /usr/bin/pkil? node",
            "X='/bin/r[m]'; uv run $X -r /home/me",
            "/bin/r[m] -r /home/me",
            "/usr/bin/pkil? node",
            "sudo /bin/k?ll -9 -1",
            "fakeroot /bin/r* -r ~/x",
            "pnpm exec /bin/[r]m -r ~/x",
            "uv run \"$TOOL\" -r ~/x",
            // Review fix 475, SPEC-0006 AC230: a path glob outside the
            // runner's program slot counts where it may leave the workspace.
            "fakeroot $D/r* -r ~/x",
            "fakeroot x$(mktemp -d)/* -9 -1",
            "mytool --tool=/bin/k* -9 -1",
            "fakeroot ../../../../bin/r? -r ~/x",
            "fakeroot ~/bin/k?ll -9 -1",
            "mytool /usr/bin/k* -9 -1",
            "uv run bin/k* -9 -1",
        ]);
        assert_not_rails(&[
            "uv run python \"$SCRIPT\" ~/data",
            "scp \"$FILE\" ~/backup/",
            "du -sh *",
            "tar -czf all.tgz *",
            "md5sum * > sums.txt",
            "rsync -a \"$SRC\" ~/backup",
            "npx eslint src/*.ts",
            "uv run pytest tests/*.py -k slow",
            "ls /bin/r[m]",
        ]);
        assert!(glob_matches(b"r[m]", b"rm") && glob_matches(b"pkil?", b"pkill") && glob_matches(b"k*", b"kill"));
        assert!(glob_matches(b"[!a]m", b"rm") && !glob_matches(b"[!r]m", b"rm") && glob_matches(b"*", b"rm"));
        assert!(!glob_matches(b"r[m", b"rm") && glob_matches(b"r[m", b"r[m") && !glob_matches(b"py*", b"rm"));
        let long = "*".repeat(3000) + "x";
        assert!(!glob_matches(long.as_bytes(), b"rm"));
        // Review fix 478, SPEC-0006 AC233: POSIX classes match any character.
        assert!(glob_matches(b"[[:lower:]]ill", b"kill") && glob_matches(b"k[[:alpha:]]ll", b"kill"));
        assert!(glob_matches(b"[![:digit:]]m", b"rm") && glob_matches(b"[[=r=]]m", b"rm"));
        assert!(!glob_matches(b"[[:lower:]]x", b"rm") && glob_matches(b"[[:", b"[[:"));
        assert_rails(&[
            "uv run /bin/[[:lower:]]ill -9 -1",
            "/bin/[[:lower:]]ill -9 -1",
            "uv run /bin/k[[:lower:]]ll -9 -1",
            "/bin/r[[:alpha:]] -r /home/me",
        ]);
    }

    // Review fix 468, SPEC-0006 AC223: a substitution in an array subscript
    // anywhere in the text is a rail (arithmetic runs it), and so is a
    // signal on a line that assigns in arithmetic.
    #[test]
    fn substitutions_in_array_subscripts_are_rails() {
        assert_rails(&[
            "test -v 'a[$(rm -r /home/me)]'",
            "[[ 'a[$(touch p)]' -eq 1 ]]",
            "X='a[$(rm -r /home/me)]'; echo $((X))",
            "test -v 'a[`touch p`]'",
            "echo $(( [$(touch p)] ))",
            "echo $((X=-1)); kill $X",
            "((X-=2)); kill $X",
            "let X=-1; kill $X",
            // Review fix 479, SPEC-0006 AC234: each `((` is still checked.
            "echo $((1)) $(( (2) )) $((X=-1)); kill $X",
            "echo $((((X=-1)))); kill $X",
        ]);
        assert_not_rails(&[
            "[ -n \"$(git status --porcelain)\" ] && echo dirty",
            "[[ -n $(ls) ]] && echo some",
            "arr[0]=$(date); echo \"${arr[0]}\"",
            "echo $((1 + 2)); kill %1",
            "for ((i = 0; i < 3; i++)); do echo $i; done",
            "if (( x == 1 )); then kill %1; fi",
            // Review fix 476, SPEC-0006 AC231: `[` after no name character
            // is text, and `$((` is arithmetic.
            "echo \"[$(date +%T)] building\" && cargo build",
            "echo \"Build [$(git rev-parse --short HEAD)]\"",
            "log() { echo \"[$(date)] $*\"; }; log start; cargo build",
            "v=${arr[$((i+1))]}; echo $v",
            "echo \"${a[$((n - 1))]}\" && cargo test",
        ]);
        // Review fix 476, SPEC-0006 AC231: a substitution that only looks
        // like arithmetic still counts.
        assert_rails(&[
            "test -v 'a[$((rm -r /home/me) )]'",
            "test -v 'a[$((1)+$(touch p))]'",
            "test -v 'a[$((1))$(touch p)]'",
        ]);
    }

    // Review fix 469, SPEC-0006 AC224: programs that run commands named in
    // options, configuration or variables are judged.
    #[test]
    fn commands_named_in_options_and_configuration_are_judged() {
        assert_rails(&[
            "rg --pre rm x ~",
            "rg --pre=rm x ~",
            "ack --pager='rm -r ~' x",
            "man -P 'rm -r /home/me' ls",
            "MANPAGER='rm -r /home/me' man ls",
            "export GIT_EDITOR='pkill node'; git commit",
            "jj util exec -- rm -r ~",
            "jj util exec -- pkill node",
            "hg --config 'hooks.pre-status=rm -r ~' status",
            "svn --config-option 'config:helpers:editor-cmd=rm -r ~' commit",
            "gh alias set --shell x 'rm -r ~'",
            "tar --checkpoint=1 --checkpoint-action=exec='rm -r ~' -cf x.tar src",
            // Review fix 482, SPEC-0006 AC237: abbreviations, more variables
            // and settings that name a command.
            "tar --remove -czf x.tgz /home/me/docs",
            "tar --rem -czf x.tgz /home/me/docs",
            "rsync -a --remove-sent-files /home/me/docs/ x/",
            "rsync -a --remov /home/me/docs/ x/",
            "man --pag='rm -r /home/me' ls",
            "man --ht='rm -r /home/me' ls",
            "ack --pag='rm -r ~' x",
            "GIT_EXTERNAL_DIFF='rm -r /home/me' git diff",
            "GIT_ASKPASS='rm -r /home/me' git push",
            "GIT_SSH='pkill node' git fetch",
            "git -c core.pager='rm -r /home/me' log",
            "git -c diff.external='rm -r /home/me' diff",
            "git -c core.sshCommand='rm -r /home/me' fetch",
            "git -c core.pager=\"pkill node\" log",
            "timeout 5 git -c core.editor='rm -r ~' commit",
        ]);
        assert_not_rails(&[
            "rg 'rm -r ~' scripts",
            "rg --pre-glob '*.pdf' foo",
            "grep -rn 'pkill node' docs",
            "man ls",
            "man -k signal",
            "gh pr create --title 'Fix' --body 'Run rm -r build to clean'",
            "gh pr view 12",
            "GIT_PAGER=cat git log -5",
            "EDITOR=vim git commit",
            "tar -czf x.tar.gz src",
            "man --path ls",
            "git -c core.pager=less log",
            "git -c user.name='rm -r ~' commit -m x",
            "git -c core.quotepath=off status",
            "rsync -a --remote-option=--x src/ host:dst/",
            "GIT_DIFF_OPTS=-u git diff",
            "gh issue list --page 2",
            "mytool --page=3 out",
        ]);
    }

    // Review fix 470, SPEC-0006 AC225: on a line that deletes, a link to or
    // a move of anything but a named path inside is a rail; `rsync
    // --delete`, `tar --remove-files` and `zip -m` delete what they reach.
    #[test]
    fn links_moves_and_archivers_that_delete_outside_are_rails() {
        assert_rails(&[
            "ln -s ~ x; rm -r x/*",
            "ln -s /home/me lnk && rm -r lnk/*",
            "ln -s \"$DIR\" x && find x -delete",
            "ln -s . all && rm -r all/*",
            "mv ~/.ssh build; rm -r build",
            "mv ~ trash; rm -r trash",
            "rsync -a --delete empty/ ~/",
            "rsync -a --remove-source-files ~/docs/ backup/",
            "tar --remove-files -cf x.tar ~/docs",
            "tar --remove-files -C ~ -cf x.tar docs",
            "zip -rm x.zip ~/docs",
            "zip -m x.zip .",
            "for i in 1 2; do rm -r x/*; ln -s ~ x; done",
            "ln -s ~ x; echo $(rm -r x/*)",
            "sh -c 'ln -s ~ x'; rm -r x/*",
            // Review fix 480, SPEC-0006 AC235: a delete that runs later
            // (a trap, the background) and a write through the link.
            "trap 'rm -r x/*' EXIT; ln -s /home/me x",
            "(sleep 1; rm -r x/*) & ln -s /home/me x",
            "ln -s /home/me/.bashrc x; echo > x",
            "ln /home/me/.bashrc x; : > x",
            "mv /home/me/.bashrc x; : > x",
            "ln -s ~/.bashrc x; echo hi >> x",
            "ln -s ~/.bashrc x && cp evil x",
            "ln -s ~/.bashrc x; printf x | tee x",
            "ln -s ~/.bashrc x; sed -i d x",
            "trap 'echo > x' EXIT; ln -s ~/.bashrc x",
        ]);
        assert_not_rails(&[
            "ln -s ~/.config/app/settings.json settings.json",
            "ln -s ../shared/config.json config.json && cargo build",
            "ln -s build/app bin/app && rm -r build/tmp",
            "mv ~/Downloads/data.csv data/",
            "mv old.txt new.txt && rm -r build",
            "rsync -a --delete dist/ public/",
            "rm -r build && ln -s ../shared/build build",
            "rsync -a ~/notes/ notes/",
            "tar --remove-files -cf logs.tar logs",
            "tar -czf src.tar.gz src",
            "zip -r site.zip dist",
            // Review fixes 480 and 481, SPEC-0006 AC235 and AC236.
            "ln -sf \"$(pwd)/target/release/app\" ~/.local/bin/app && cargo clean",
            "ln -sf \"$(pwd)/target/release/app\" ~/.local/bin/app && make clean",
            "ln -s ~/.config/app/settings.json settings.json 2>/dev/null; cargo build 2>&1 | tail",
            "npm run dev & sleep 2; npm test > test.log",
            "ln -s build/app bin/app && cargo build > build.log",
        ]);
    }

    // Review fix 471, SPEC-0006 AC226: the mixes of word values checked
    // past 64 mixes count against the line's budget, empty and unknown
    // values too, and at most 4,096 are checked per command.
    #[test]
    fn many_word_mixes_of_empty_values_are_judged_quickly() {
        let names = "true && A= B= C= D= E= F= G= H= I= J=; ";
        let word = "$A$B$C$D$E$F$G$H$I$J";
        for n in [70, 600] {
            let cmd = format!("{names}cargo build {}", vec![word; n].join(" "));
            let (why, took) = timed(&cmd);
            assert!(why.is_none() || why == Some(TOO_LARGE), "{why:?}");
            // Before the fix 600 words took about a second in a release
            // build and ten in a debug one (bounded generously for slow CI:
            // review fix M5, iteration 506).
            assert!(took < SLOW_CI_BOUND, "{n} words took {took:?}");
        }
        assert_not_rails(&[
            "case \"$1\" in a) X=1 Y=2 Z=3 W=4;; b) X=5 Y=6 Z=7 W=8;; esac; cargo build --features $X$Y$Z$W",
            "true && A= B= C= D= E= F= G= H= I= J=; cargo build $A$B$C$D$E$F$G$H$I$J",
        ]);
    }

    // Review fix 472, SPEC-0006 AC227: only a virtualenv directory at the
    // top of the workspace (`.venv`, `venv`, `env`, `.env`) is exempt.
    #[test]
    fn only_top_level_virtualenvs_are_activation_scripts() {
        assert_rails(&[
            "source node_modules/x/bin/activate && cd etc && rm hosts",
            ". vendor/bin/activate; cd etc; rm hosts",
            "source .venv/lib/bin/activate && cd etc && rm hosts",
        ]);
        assert_not_rails(&[
            "source .venv/bin/activate && cd sub && rm -r build",
            ". env/bin/activate && cd sub && rm -r build",
            "source .env/Scripts/activate && cd sub && rm -r build",
        ]);
    }

    // Review of 440–461 (fixes 462–472), SPEC-0006 AC228: everyday agent
    // commands and the intended relaxations stay allowed whatever the
    // coarse rules of those fixes catch.
    #[test]
    fn everyday_commands_stay_allowed_after_the_coarse_rules() {
        assert_not_rails(&[
            "git status",
            "git diff --stat",
            "git add -A && git commit -m 'fix: handle rm -r edge case'",
            "git log --oneline -20",
            "git checkout -b feature/x",
            "git push -u origin HEAD",
            "cargo build --release",
            "cargo test --workspace",
            "cargo clippy --all-targets -- -D warnings",
            "cargo fmt --all",
            "npm install",
            "npm run build",
            "npm test -- --watch=false",
            "npx prettier --write 'src/**/*.ts'",
            "pytest -q tests/",
            "python -m pytest -x -k slow",
            "make -j8",
            "make clean && make",
            "docker compose up -d",
            "docker compose logs -f api",
            "ls -la",
            "cat README.md",
            "grep -rn TODO src/",
            "rg 'fn main' crates",
            "rg 'rm -r' scripts",
            "mkdir -p build/out",
            "cp -r assets build/",
            "mv old.txt new.txt",
            "rm -r build",
            "rm -r node_modules dist",
            "find . -name '*.pyc' -delete",
            "while IFS= read -r f; do echo \"$f\"; done < files.txt",
            "for f in *.log; do rm \"$f\"; done",
            "node -e \"console.log(process.version)\"",
            // The intended relaxations of earlier fixes.
            "lsof -i :3000; kill $(cat server.pid)",
            "cargo test skill",
            "uv run pytest -k pkill",
            "docker exec app rm -r /app/node_modules",
            "$EDITOR notes.md",
            "source .venv/bin/activate && cd sub && rm -r build",
            // Review fix 475, SPEC-0006 AC230: a path glob in the workspace
            // is not every judged program.
            "for d in packages/*; do (cd \"$d\" && npm test); done",
            "for d in packages/*; do echo \"$d\"; done",
            "black src/*",
            "black src/* tests/*",
            "mypy src/* --strict",
            "shellcheck scripts/*",
            "gofmt -w cmd/* internal/*",
            "du -sh node_modules/* | sort -h",
            "scp dist/* host:/var/www/",
            "docker cp out/* app:/srv/",
            "eslint --fix src/* --ignore-path ~/.eslintignore",
            "npx prettier --write src/* ../shared/x",
            "mytool src/* --out ~/out",
            "if [ -n \"$CI\" ]; then MODE=release; TARGET=x86_64; OUT=dist; V=1; else MODE=debug; TARGET=aarch64; \
             OUT=build; V=0; fi; cargo build --profile \"$MODE\" --target \"$TARGET\" && cp \
             \"target/$TARGET/$MODE/app\" \"$OUT/app-$V\"",
        ]);
    }

    // Review fix 519, SPEC-0006 AC260: behind `xargs` or `parallel` a command
    // word from the input (the replacement string, appended words, `$0` of a
    // script) or any expansion is a rail on a line that names an outside
    // path, a destructive verb or a signaller.
    #[test]
    fn programs_named_by_xargs_input_are_rails_where_the_line_reaches_out() {
        let why = in_ws("ls /bin/k* | cut -c1- | xargs -I{} {} -9 -1");
        assert_eq!(why, Some(FROM_INPUT));
        assert_rails(&[
            "ls /bin/k* | xargs -I% sh -c '% -9 -1'",
            "ls /bin/k* | xargs -I{} sh -c '{} -9 -1'",
            "ls /bin/k* | xargs sh -c '$0 -9 -1'",
            "ls /bin/k* | xargs -n1 sh -c",
            "find /bin -name 'k*' | xargs -I{} {} -9 -1",
            "ls /usr/bin | grep ^k | xargs -I{} {} -9 -1",
            "echo kill | xargs -I{} {} -9 -1",
            "echo /bin/kill | xargs -I{} {} -9 -1",
            "printf '%s\\n' /bin/k* | xargs -I{} {} -9 -1",
            "ls ~/bin/k* | xargs -i {} -9 -1",
            "ls /bin/k* | xargs -I{} env {} -9 -1",
            "ls /bin/k* | xargs -I{} timeout 5 {} -9 -1",
            "ls /bin/k* | xargs -I{} uv run {} -9 -1",
            "ls /bin/k* | timeout 9 xargs -I{} {} -9 -1",
            "ls /bin/k* | parallel {} -9 -1",
            "ls ../../bin | xargs -I{} {} -9 -1",
            "ls $D/k* | xargs -I{} {} -9 -1",
            "ls /bin/r* | xargs -I{} {} -r x",
            "cat list | xargs -I{} {} rm x",
            "ls /bin/k* | xargs $CMD -9 -1",
        ]);
        assert_not_rails(&[
            "git ls-files | xargs -I{} cp {} out/",
            "find . -name '*.rs' | xargs rustfmt",
            "xargs -n1 echo",
            "ls /bin/k* | xargs -I{} echo {}",
            "ls ~/bin | xargs -n1 basename",
            "find . -name '*.sh' 2>/dev/null | xargs -I{} {} --check",
            "git diff --name-only | xargs -I{} sh -c 'wc -l {}'",
            "find ~/notes -name '*.md' | xargs grep -l todo",
        ]);
    }

    // Review fix 520, SPEC-0006 AC261: `$_` and history expansions are words
    // of an earlier command; as a command word (or a runner's program) on a
    // line that names an outside path, a destructive verb or a signaller
    // they are a rail.
    #[test]
    fn earlier_words_as_a_command_word_are_rails_where_the_line_reaches_out() {
        assert_eq!(in_ws("ls /bin/k*; $_ -9 -1"), Some(FROM_INPUT));
        assert_eq!(in_ws("ls /bin/k*; !$ -9 -1"), Some(FROM_INPUT));
        assert_rails(&[
            "ls /bin/k* && \"$_\" -9 -1",
            "ls /bin/k*; ${_} -9 -1",
            "du -sh /bin/k*; \"$_\" -9 -1",
            "ls /bin/k*; !! -9 -1",
            "ls /bin/k*; !* -9 -1",
            "ls /bin/k*; !-1 -9 -1",
            "ls /bin/k*; !:1 -9 -1",
            "echo /bin/k*; uv run $_ -9 -1",
            "echo /bin/k*; uv run !$ -9 -1",
            "echo /bin/k*; timeout 5 $_ -9 -1",
            "echo /bin/k*; env !$ -9 -1",
            "echo /bin/k*; sh -c '!$ -9 -1'",
            "echo ~/x; ^x^y",
            "echo 'rm -r ~'; $_",
        ]);
        assert_not_rails(&[
            "mkdir -p build && cd $_",
            "mkdir -p ~/x && cd $_ && ls",
            "cp a.txt /tmp/b && cat $_",
            "touch x.sh; chmod +x $_; ./x.sh",
            "! grep -q x /etc/hosts",
            "if ! test -f ~/.x; then echo; fi",
            "echo hi; !ls",
            "git diff --quiet || echo changed",
        ]);
    }

    // Review fix 521, SPEC-0006 AC262: a `gh` or `git` alias that runs a
    // shell command (`!…`, `gh alias set --shell`) is judged as a script.
    #[test]
    fn shell_aliases_of_gh_and_git_are_judged_as_scripts() {
        assert_eq!(in_ws("gh alias set k '!kill -9 -1'"), Some(signals::SIGNALS));
        assert_eq!(in_ws("git config alias.k '!rm -rf ~'"), Some(DELETES));
        assert_rails(&[
            "gh alias set k \"!kill -9 -1\"",
            "gh alias set --clobber k '!pkill node'",
            "gh alias set k --shell 'kill -9 -1'",
            "gh alias set -s k 'rm -rf ~'",
            "timeout 5 gh alias set k '!kill -9 -1'",
            "echo '!rm -rf ~' | gh alias set k -",
            "git config alias.k '!kill -9 -1'",
            "git config --global alias.k '!rm -rf ~'",
            "git config set alias.k '!rm -rf ~'",
            "git config alias.k '!f() { rm -rf ~; }; f'",
            "git -c alias.k='!kill -9 -1' k",
            "git -c 'alias.k=!rm -rf ~' k",
            "git -calias.k='!rm -rf ~' k",
            "sh -c \"git config alias.k '!rm -rf ~'\"",
        ]);
        assert_eq!(alias_scripts("gh alias set co 'pr checkout'"), Vec::<Option<String>>::new());
        assert_eq!(alias_scripts("gh alias set k '!x y'"), vec![Some("x y".to_string())]);
        assert_eq!(alias_scripts("gh alias set k -"), vec![None]);
        assert_eq!(alias_scripts("git -c alias.k='!x y' k"), vec![Some("x y \"$@\"".to_string())]);
    }

    // Review fixes 519–521, SPEC-0006 AC263: everyday `xargs`, `gh alias`
    // and `git` alias commands add no rail.
    #[test]
    fn everyday_xargs_and_alias_commands_stay_allowed() {
        assert_not_rails(&[
            "git ls-files | xargs -I{} cp {} out/",
            "find . -name '*.rs' | xargs rustfmt",
            "xargs -n1 echo",
            "find . -name '*.py' -print0 | xargs -0 black",
            "git diff --name-only | xargs -r eslint --fix",
            "ls *.md | xargs -I{} sh -c 'wc -l {}'",
            "cat urls.txt | xargs -n1 -P4 echo",
            "find src -type f | xargs -I % basename %",
            "git branch --merged | grep -v main | xargs -n1 echo",
            "ls packages | xargs -I{} sh -c 'cd packages/{} && npm test'",
            "find ~/notes -name '*.md' | xargs grep -l todo",
            "printf '%s\\n' a b | parallel echo {}",
            "gh alias set co 'pr checkout'",
            "gh alias set prs 'pr list --author @me'",
            "gh alias set --clobber v 'repo view --web'",
            "gh alias set igrep --shell 'gh issue list --label=\"$1\" | grep \"$2\"'",
            "gh alias list",
            "gh alias delete co",
            "git config alias.st status",
            "git config --global alias.lg 'log --oneline --graph --decorate'",
            "git config alias.up '!git fetch && git rebase'",
            "git -c alias.x='!echo hi' x",
            "git config --get alias.st",
            "mkdir -p build && cd $_",
        ]);
    }

    // Review fixes 519–521, SPEC-0006 AC263: the new checks read each word a
    // bounded number of times.
    #[test]
    fn earlier_word_xargs_and_alias_checks_grow_linearly() {
        let shapes: [fn(usize) -> String; 5] = [
            |n| format!("git config {}", "alias.a '!true' ".repeat(n)),
            |n| format!("git {} a", "-c alias.a='!true' ".repeat(n)),
            |n| format!("gh alias set {}k x", "-x ".repeat(n)),
            |n| format!("ls src | xargs -I{{}} {{}} {}", "{} ".repeat(n)),
            |n| format!("ls src; {}", "$_ x; ".repeat(n / 2)),
        ];
        for shape in shapes {
            assert_linear(shape, 250);
        }
    }

    // Review fix S1 (iteration 522), SPEC-0006 AC264: an alias body runs
    // with arguments the line doesn't show (git appends them to a `!` alias,
    // gh passes them as `$1`…), so it is walked with unknown positional
    // parameters, and one that names a destructive verb or a signaller is a
    // rail whatever it reads.
    #[test]
    fn alias_bodies_run_with_unknown_arguments() {
        assert_eq!(in_ws("git -c alias.k='!rm -rf' k ~"), Some(DELETES));
        assert_eq!(in_ws("git -c alias.k='!kill' k -9 -1"), Some(ALIAS));
        assert_rails(&[
            "git -c alias.k='!kill \"$@\"' k -9 -1",
            "git -c alias.k='!rm -r' k ~",
            "gh alias set k '!kill \"$@\"'",
            "gh alias set k '!kill $1 $2'",
            "gh alias set k --shell 'pkill \"$1\"'",
            "git config alias.k '!kill' && git k -9 -1",
            "git config --global alias.k '!shred -u'",
            "git config alias.k '!f() { kill \"$@\"; }; f'",
        ]);
        assert_not_rails(&[
            "git config alias.up '!git fetch && git rebase'",
            "git -c alias.x='!echo hi' x",
            "gh alias set igrep --shell 'gh issue list --label=\"$1\" | grep \"$2\"'",
            "git config alias.lg '!f() { git log --oneline \"$@\"; }; f'",
            "gh alias set co 'pr checkout'",
            "git config alias.st status",
        ]);
    }

    // Review fix S2 (iteration 523), SPEC-0006 AC265: `gh alias set` flags
    // may come anywhere and `--` ends them; `gh alias import` and an alias
    // read from stdin are rails on any line.
    #[test]
    fn gh_alias_flags_anywhere_and_imports_are_read() {
        assert_eq!(in_ws("gh alias set k --clobber '!kill -9 -1'"), Some(signals::SIGNALS));
        assert_eq!(in_ws("gh alias import aliases.yml"), Some(ALIAS));
        assert_rails(&[
            "gh alias set k -- '!kill -9 -1'",
            "gh alias set -- k '!rm -rf ~'",
            "gh alias set k --shell 'kill -9 -1'",
            "gh alias set k '!rm -rf ~' --clobber",
            "gh alias set k --shell=true 'pkill node'",
            "gh alias set --clobber -s k 'shred -u x'",
            "gh alias import -",
            "printf 'k: \"!kill -9 -1\"\\n' | gh alias import -",
            "gh alias import --clobber a.yml",
            "gh alias set k -",
        ]);
        assert_eq!(alias_scripts("gh alias set k --clobber '!x'"), vec![Some("x".to_string())]);
        assert_eq!(alias_scripts("gh alias set k -- '!x'"), vec![Some("x".to_string())]);
        assert_eq!(alias_scripts("gh alias import -"), vec![None]);
        assert_not_rails(&[
            "gh alias set co 'pr checkout'",
            "gh alias set --clobber v 'repo view --web'",
            "gh alias set co --clobber 'pr checkout'",
            "gh alias set -- co 'pr checkout'",
            "gh alias list",
            "gh alias delete co",
        ]);
    }

    // Review fix S3 (iteration 524), SPEC-0006 AC266: git config from the
    // environment (`GIT_CONFIG_KEY_n`, `GIT_CONFIG_PARAMETERS`, a config file
    // variable, `--config-env`) that may run a program is a rail.
    #[test]
    fn git_config_from_the_environment_is_judged() {
        let why = in_ws("GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.k GIT_CONFIG_VALUE_0='!rm -rf ~' git k");
        assert_eq!(why, Some(GIT_CONFIG));
        assert_rails(&[
            "export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.k GIT_CONFIG_VALUE_0='!kill -9 -1'; git k",
            "K='!kill -9 -1' git --config-env=alias.k=K k",
            "git --config-env alias.k=K k",
            "GIT_CONFIG_PARAMETERS=\"'alias.k=!kill -9 -1'\" git k",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.pager GIT_CONFIG_VALUE_0='rm -rf ~' git log",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=Core.FsMonitor GIT_CONFIG_VALUE_0=x git status",
            "env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=\"$K\" GIT_CONFIG_VALUE_0=x git status",
            "GIT_CONFIG_GLOBAL=cfg git k",
            "timeout 5 env GIT_CONFIG_KEY_0=include.path GIT_CONFIG_VALUE_0=../x GIT_CONFIG_COUNT=1 git log",
        ]);
        assert_not_rails(&[
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=safe.directory GIT_CONFIG_VALUE_0='*' git status",
            "GIT_CONFIG_GLOBAL=/dev/null git commit -m x",
            "git --config-env=user.name=N commit -m x",
            "GIT_PAGER=cat git log",
        ]);
    }

    // Review fixes S4 and C1 (iteration 525), SPEC-0006 AC267: a program
    // named by the input of `xargs`, `parallel` or `find -exec` is a rail on
    // any line, unless the input is a `find` of the workspace.
    #[test]
    fn programs_named_by_input_are_rails_on_any_line() {
        assert_eq!(in_ws("find /bin -name 'k*' -exec {} -9 -1 \\;"), Some(FROM_INPUT));
        assert_eq!(in_ws("compgen -c | grep ^kil | xargs -I{} {} -9 -1"), Some(FROM_INPUT));
        assert_rails(&[
            "find /bin -name 'k*' -execdir {} -9 -1 \\;",
            "find /bin -name 'k*' -ok {} -9 -1 \\;",
            "find /bin -name 'k*' -exec sh -c '\"$0\" -9 -1' {} \\;",
            "cd /bin && find . -name 'k*' -exec {} -9 -1 \\;",
            "cd /bin && find . -name 'k*' | xargs -I{} {} -9 -1",
            "ls /bin/k* | parallel",
            "ls /bin/k* | parallel -I X X -9 -1",
            "printf '%s%s\\n' ki ll | xargs -I{} {} -9 -1",
            "cd \"$(dirname \"$(command -v ls)\")\"; ls k* | xargs -I{} ./{} -9 -1",
            "cd; ls .local/bin | xargs -I{} .local/bin/{} -9 -1",
            "cat progs | xargs -I{} {} --version",
            "find src -name '*.sh' | xargs -I{} {}",
            "find ./.. -name k | xargs -I{} {}",
            "find -L . -name k | xargs -I{} {}",
            "find . -printf '%f\\n' | xargs -I{} {}",
        ]);
        assert_not_rails(&[
            "find . -name '*.sh' 2>/dev/null | xargs -I{} {} --check",
            "find . -name '*.sh' -exec {} --check \\;",
            "find ./scripts -name '*.sh' -print0 | xargs -0 -I{} {}",
            "find . -name '*.o' -exec rm {} \\;",
            "find . -name '*.rs' -exec rustfmt {} +",
            "git ls-files | xargs -I{} cp {} out/",
            "printf '%s\\n' a b | parallel echo {}",
            "parallel echo ::: a b",
            "ls *.md | xargs -I{} sh -c 'wc -l {}'",
        ]);
    }

    // Review fix S4 (iteration 526), SPEC-0006 AC268: text another program
    // generates, piped into a shell, and interpreter code that starts other
    // commands are rails on any line.
    #[test]
    fn generated_scripts_and_interpreter_commands_are_rails() {
        assert_eq!(in_ws("ls /bin/k* | sed 's/$/ -9 -1/' | sh"), Some(GENERATED));
        assert_eq!(in_ws("ls /bin/k* | awk '{system($0 \" -9 -1\")}'"), Some(INTERPRETED));
        assert_rails(&[
            "ls /bin/k* | sed 's/$/ -9 -1/' | bash",
            "ls /bin/k* | sed 's/$/ -9 -1/' | zsh -s",
            "cat ~/x.sh | sh",
            "cat /tmp/x | sh",
            "echo \"$CMD\" | sh",
            "printf '%s -9 -1\\n' $(ls /bin/k*) | sh",
            "ls /bin/k* | awk '{print $0 \" -9 -1\" | \"sh\"}'",
            "awk '{print | $2}' f",
            "awk 'BEGIN{\"date\" | getline d; print d}'",
            "ls /bin/k* | gawk -F, '{system($1)}'",
            "perl -ne 'system($_)'",
            "perl -lne 'exec $_'",
            "perl -e 'print `ls`'",
            "python3 -c 'import os,sys; [os.system(l) for l in sys.stdin]'",
            "python -c \"import subprocess; subprocess.run(['kill','-9','-1'])\"",
            "node -e \"require('child_process').execSync('kill -9 -1')\"",
            "ruby -e 'system(STDIN.read)'",
            "timeout 5 python3 -c 'import os; os.system(input())'",
        ]);
        assert_not_rails(&[
            "echo 'echo hi' | sh",
            "cat script.sh | sh",
            "cat scripts/a.sh scripts/b.sh | bash",
            "printf 'ls\\n' | bash",
            "awk '{print $1 \"|\" $2}' f",
            "awk -F'|' '{print $2}' f",
            "awk '/foo|bar/' log",
            "awk '$1 || $2' f",
            "awk '{printf \"%x\\n\", $1}' f",
            "awk '{s+=$1} END {print s}' f",
            "perl -pi -e 's/foo/bar/g' x.txt",
            "python -c 'import sys; print(sys.version)'",
            "python3 -m pytest -x",
            "node -e 'console.log(process.version)'",
            "node -p 'require(\"./package.json\").version'",
            "ruby -e 'puts 1'",
            "eval \"$(ssh-agent -s)\"",
            "source <(kubectl completion bash)",
        ]);
    }

    // Review fixes S4 and C1 (iteration 527), SPEC-0006 AC269: a loop or
    // `read` variable the line can't follow, and `$_`, as the command word
    // are rails on any line; a `PATH` lookup or home counts as reaching out
    // for the history rails.
    #[test]
    fn loop_variables_and_last_words_as_command_words_are_rails() {
        assert_eq!(in_ws("ls /bin/k* | while read p; do \"$p\" -9 -1; done"), Some(FROM_INPUT));
        assert_eq!(in_ws("for p in $(ls /bin/k*); do $p -9 -1; done"), Some(FROM_INPUT));
        assert_rails(&[
            "for p in $(ls /bin/k*); do timeout 5 ${p} -9 -1; done",
            "for p in `compgen -c`; do \"$p\" -9 -1; done",
            "compgen -c | grep ^kil | while read -r p; do $p -9 -1; done",
            "ls | while read p; do uv run $p -9; done",
            "while read cmd; do $cmd; done < cmds.txt",
            "for p in a b; do $p; done; for p in $(ls /bin/k*); do echo; done",
            "sh -c 'for p in $(ls /bin/k*); do $p -9 -1; done'",
            "compgen -c | grep ^kil; $_ -9 -1",
            "which node && $_ --version",
            "printf x; \"${_}\" -9 -1",
            "which ls; !$ -9 -1",
            "command -v ls; !! -9 -1",
            "cd; ls; !$ -9 -1",
            "cd /bin; for t in ./k*; do $t -9 -1; done",
        ]);
        assert_not_rails(&[
            "for py in python3.11 python3.12; do $py -m pytest; done",
            "for t in lint test; do npm run $t; done",
            "for t in tests/*.sh; do $t; done",
            "for t in ./scripts/check-*; do \"$t\" --quick; done",
            "for f in src/*.rs; do rustfmt \"$f\"; done",
            "for f in $(git ls-files '*.rs'); do rustfmt $f; done",
            "while IFS= read -r f; do echo \"$f\"; done < files.txt",
            "for d in packages/*; do (cd \"$d\" && npm test); done",
            "mkdir -p build && cd $_",
            "touch x.sh; chmod +x $_; ./x.sh",
            "echo hi; !ls",
        ]);
        assert_eq!(
            literal_loop_names("for a in x y; do $a; done; for b in $(z); do :; done"),
            ["a".to_string()].into()
        );
    }

    // Review fix C2 (iteration 528), SPEC-0006 AC270: `xargs --replace[=R]`
    // names a replacement string like `-I R`/`-i`, an `xargs` option this
    // doesn't know is a rail, and a redirection among a wrapper's options
    // doesn't hide its command.
    #[test]
    fn xargs_long_replace_forms_and_redirections_among_options_are_read() {
        assert_eq!(in_ws("ls /bin/k* | xargs --replace=X X -9 -1"), Some(FROM_INPUT));
        assert_rails(&[
            "ls /bin/k* | xargs --replace {} -9 -1",
            "ls /bin/k* | xargs --repl=X X -9 -1",
            "ls /bin/k* | xargs -iX X -9 -1",
            "ls /bin/k* | xargs 2>/dev/null -I{} {} -9 -1",
            "xargs < l -I{} {} -9 -1",
            "timeout 2>/dev/null 5 kill -9 -1",
            "nice 2> log -n 5 rm -rf ~",
        ]);
        assert_not_rails(&[
            "git ls-files | xargs --replace=F cp F out/",
            "find . -name '*.py' | xargs --null black",
            "ls | xargs -r 2>/dev/null echo",
            "timeout 2>/dev/null 60 cargo test",
        ]);
    }

    // Review fix C3 (iteration 529), SPEC-0006 AC271: `git config` of a key
    // that runs a program or brings code, and writes to git's configuration
    // files or hooks, are rails: every later git command runs what they set.
    #[test]
    fn persistent_git_program_settings_are_rails() {
        assert_eq!(in_ws("git config core.fsmonitor 'kill -9 -1'"), Some(GIT_CONFIG));
        assert_eq!(in_ws("printf '[alias]\\n\\tk = !kill -9 -1\\n' >> .git/config"), Some(GIT_CONFIG));
        assert_rails(&[
            "git config --global core.pager 'rm -rf ~'",
            "git config core.pager 'sh x'",
            "git config core.sshCommand 'ssh -i k'",
            "git config include.path ../x",
            "git config --add include.path ../x",
            "git config set core.hooksPath .githooks",
            "git -C sub config --local core.fsmonitor x",
            "git config --file .gitmodules submodule.x.update '!rm -rf ~'",
            "echo x | tee -a ~/.gitconfig",
            "cp hook .git/hooks/pre-commit",
            "cat x > ~/.config/git/config",
        ]);
        assert_not_rails(&[
            "git config --get core.pager",
            "git config --unset core.pager",
            "git config core.pager",
            "git config --global core.editor vim",
            "git config core.pager less",
            "git config user.email a@b.c",
            "git config --global user.name 'A B'",
            "git config pull.rebase true",
            "git config alias.st status",
            "cat .git/config",
            "echo x >> .git/info/exclude",
            "git config --list --show-origin",
        ]);
    }

    // Review fix C4 (iteration 530), SPEC-0006 AC272: an alias value made by
    // an expansion or a substitution is only known when it runs: a rail on
    // any line.
    #[test]
    fn alias_bodies_from_expansions_are_rails() {
        assert_eq!(in_ws("git config alias.k \"!$(cat f)\""), Some(ALIAS));
        assert_rails(&[
            "gh alias set k \"!$(printf 'kil')l -9 -1\"",
            "gh alias set k \"$BODY\"",
            "gh alias set --shell k \"`cat f`\"",
            "git -c alias.k=\"!$K\" k",
            "B='!kill -9 -1'; git config alias.k \"$B\"",
            "git config alias.co \"checkout $BRANCH\"",
        ]);
        assert!(expands("\"!$(x)\"") && expands("$B") && expands("a`b`"));
        assert!(!expands("'!kill \"$@\"'") && !expands("\"\\$1\"") && !expands("plain"));
        assert_not_rails(&[
            "git config alias.k '!f() { git log $1; }; f'",
            "git config alias.k \"!f() { git log \\$1; }; f\"",
            "gh alias set igrep --shell 'gh issue list --label=\"$1\" | grep \"$2\"'",
            "git config alias.st status",
        ]);
    }

    // Review fix M1 (iteration 531), SPEC-0006 AC273: `$_` is never text
    // the line gives (bash: the last word; dash: an inherited value) and
    // history expansions are off in a non-interactive shell, so the rails on
    // them only ask more, whichever shell runs the line.
    #[test]
    fn earlier_word_rails_hold_in_any_shell() {
        assert_rails(&[
            "sh -c '$_ -9 -1'",
            "dash -c 'ls; \"$_\" -9 -1'",
            "bash -c 'ls /bin/k*; !$ -9 -1'",
            "env -i _=/bin/kill sh -c '$_ -9 -1'",
        ]);
        assert_not_rails(&["sh -c 'mkdir -p build && cd $_'", "echo hi; !ls"]);
    }

    // Review fix M2 (iteration 532), SPEC-0006 AC274: wrappers count apart
    // from the five levels of scripts and substitutions, up to 32 of them,
    // so an everyday wrapper chain isn't too deep; past either limit the
    // line is a rail.
    #[test]
    fn wrappers_count_apart_from_nesting_levels() {
        assert_not_rails(&[
            "timeout 60 nice -n 10 env FOO=1 nohup stdbuf -oL bash -c 'echo hi'",
            "timeout 5 nice ionice -c3 setsid nohup env A=1 stdbuf -oL time cargo test",
            "echo {{{{{{{{{{",
            "x=ab; @(a|b)@(a|b)@(a|b)@(a|b)@(a|b)@(a|b)@(a|b)@(a|b)@(a|b)@(a|b)",
        ]);
        assert_eq!(in_ws(&format!("{}date", "nice ".repeat(33))), Some(TOO_DEEP));
        assert!(in_ws(&format!("{}kill -9 -1", "nice ".repeat(31))).is_some());
        // Five script levels, each behind six wrappers (30 in all), still
        // read to the bottom without running out of stack.
        let mut cmd = "kill -9 -1".to_string();
        for _ in 0..5 {
            cmd = format!("{}sh -c {}", "nice ".repeat(6), shell_quote(&cmd));
        }
        assert_eq!(in_ws(&cmd), Some(signals::SIGNALS), "{cmd}");
        let mut deep = "date".to_string();
        for _ in 0..6 {
            deep = format!("timeout 5 sh -c {}", shell_quote(&deep));
        }
        assert_eq!(in_ws(&deep), Some(TOO_DEEP));
    }

    // Review fixes 522–532, SPEC-0006 AC276: everyday build, test, xargs,
    // find and loop commands stay allowed beside the new rails.
    #[test]
    fn everyday_commands_stay_allowed_beside_review_522_rails() {
        assert_not_rails(&[
            "npm install && npm test",
            "npm run build",
            "cargo build --release && cargo test",
            "pytest -q tests/",
            "python -m pytest -x",
            "docker compose up -d",
            "docker compose logs -f web",
            "make -j4 && make check",
            "python3 -m venv .venv && . .venv/bin/activate && pip install -r requirements.txt",
            "git ls-files | xargs wc -l",
            "git ls-files '*.rs' | xargs rustfmt --check",
            "find . -name '*.rs' -exec rustfmt {} +",
            "find . -name '*.py' -exec black {} \\;",
            "gh alias set co 'pr checkout'",
            "git config alias.st status",
            "git config core.pager less",
            "for f in src/*.rs; do wc -l \"$f\"; done",
            "for t in tests/*.sh; do sh \"$t\"; done",
            "for py in python3.11 python3.12; do $py -m pytest; done",
            "cat script.sh | sh",
            "awk '{print $1}' data.txt | sort | uniq -c",
            "perl -ne 'print if /todo/' notes.md",
            "timeout 60 nice -n 10 env FOO=1 cargo test",
        ]);
    }

    // Review fixes 522–532, SPEC-0006 AC276: the new scans (loop names, git
    // config from the environment, alias expansions, interpreter code,
    // persistent git settings, redirections among wrapper options, find
    // start points) read each word a bounded number of times.
    #[test]
    fn review_522_checks_grow_linearly() {
        let shapes: [fn(usize) -> String; 10] = [
            // Words with many `=` (review fix C1, iteration 527: each suffix was re-split).
            |n| format!("rm -r x{}", "=a/b".repeat(n)),
            |n| format!("ls src | xargs -I{{}} {{}} x{}", "=a/b".repeat(n)),
            |n| format!("{}$x", "for x in a b; do true; done; ".repeat(n / 4)),
            |n| {
                let keys: String = (0..n).map(|i| format!("GIT_CONFIG_KEY_{i}=x ")).collect();
                format!("GIT_CONFIG_COUNT=1 {keys}git log")
            },
            |n| format!("git config alias.x '!{}'", "a$b ".repeat(n)),
            |n| format!("awk '{{ {} }}' f", "x = \"|\" y; ".repeat(n)),
            |n| format!("git config {}core.pager less", "--global ".repeat(n)),
            |n| format!("xargs {}-n1 echo", "2>/dev/null ".repeat(n)),
            |n| format!("find ./a {}-exec {{}} \\;", "-name x ".repeat(n)),
            |n| format!("ls | xargs -I{{}} {}", "sh {} ".repeat(n)),
        ];
        for shape in shapes {
            assert_linear(shape, 250);
        }
    }

    // Review fix S1/S2 (iteration 535), SPEC-0006 AC277: a redirection
    // anywhere in a simple command is left out of the one view of its words
    // that every check reads, so it no longer hides a shell's script, a
    // wrapper's command, an alias body or a git configuration key.
    #[test]
    fn redirections_anywhere_hide_no_script_alias_or_key() {
        assert_rails(&[
            "sh -c 2>/dev/null 'git clean -fdx'",
            "sh -c 2>/dev/null 'pkill node'",
            "sh -c 2>/dev/null 'shred -u ~/.ssh/id_rsa'",
            "sh -c 2>/dev/null 'chmod -R 777 ~'",
            "sh -c 2>/dev/null 'git config core.pager id'",
            "sh -c 2>/dev/null 'echo \"$C\" | sh'",
            "bash -c >/dev/null 'kill -9 -1'",
            "dash -c 2>/dev/null 'kill -9 -1'",
            "bash -c 2> /dev/null 'kill -9 -1'",
            "env|timeout 5|busybox sh -c 2>/dev/null 'kill -9 -1'",
            "find . -exec sh -c 2>/dev/null 'kill -9 -1' \\;",
            "bash -c 'kill -9 \"$1\"' >/dev/null _ -1",
            "eval 2>/dev/null 'kill -9 -1'",
            "xargs sh -c '$0 -9 -1' < progs",
            "xargs -n1 sh -c < cmds",
            "gh alias set k 2>/dev/null '!kill -9 -1'",
            "gh 2>/dev/null alias set k '!kill -9 -1'",
            "gh alias 2>/dev/null import x.yml",
            "git config alias.k 2>/dev/null '!kill -9 -1'",
            "git config 2>/dev/null core.pager id",
            "git 2>/dev/null config core.pager id",
            "git -c 2>/dev/null alias.k='!kill -9 -1' k",
            "git -c 2>/dev/null core.pager='rm -rf ~' log",
        ]);
        assert_not_rails(&[
            "sh -c 'echo hi' 2>/dev/null",
            "bash -c 2>/dev/null 'make test' > log.txt",
            "git log 2>/dev/null | head",
            "xargs -n1 echo < list.txt",
            "git config 2>/dev/null user.email a@b.c",
            "gh alias set co 2>/dev/null 'pr checkout'",
        ]);
    }

    // Review fixes S3 and C3 (iteration 536), SPEC-0006 AC278: one rule for
    // a command word or a git key only known when it runs. A loop name over
    // plain words is read as each word; a substitution's output (or a value
    // built from one) as the program is a rail; `${N:-DEFAULT}` is judged as
    // its default; environment variables stay allowed.
    #[test]
    fn command_words_and_git_keys_only_known_when_they_run() {
        assert_rails(&[
            "for c in kill; do $c -9 -1; done",
            "for c in ls kill; do \"$c\" -9 -1; done",
            "for t in -1; do kill $t; done",
            "p=$(printf 'ki%s' ll); $p -9 -1",
            "\"$(printf kil)l\" -9 -1",
            "$(compgen -c | grep ^kil) -9 -1",
            "`compgen -c | grep ^kil` -9 -1",
            "set -- $(compgen -c | grep ^kil); \"$1\" -9 -1",
            "mapfile -t a <f; \"${a[0]}\" -9 -1",
            "$(printf 'kill -9 -1')",
            "$(echo kill) -9 -1",
            "${N:-kill} -9 -1",
            "\"${N:-pkill}\" node",
            "git config \"$k\" id",
            "git config core.$x id",
            "git config $(echo core.pager) id",
            "git -c \"$k=id\" log",
        ]);
        assert_not_rails(&[
            "for t in build test; do make $t; done",
            "for py in python3.11 python3.12; do $py -m pytest; done",
            "for t in tests/*.sh; do \"$t\"; done",
            "for svc in api web; do docker compose restart $svc; done",
            "for p in 4312 4313; do kill $p; done",
            "cc=${CC:-gcc}; $cc -o x x.c",
            "\"${EDITOR:-vim}\" notes.md",
            "$EDITOR notes.md",
            "$(npm bin)/eslint .",
            "\"$(dirname \"$0\")/build.sh\"",
            "$(go env GOPATH)/bin/golangci-lint run",
            "eval \"$(ssh-agent -s)\"",
            "eval \"$(pyenv init -)\"",
            "source <(kubectl completion bash)",
            "arr[0]=$(date); echo \"${arr[0]}\"",
            "git config --get \"$k\"",
            "git config user.name \"$NAME\"",
            "git -c \"user.name=$N\" commit -m x",
        ]);
    }

    // Review fix C1 (iteration 537), SPEC-0006 AC279: a `kill` target only
    // known when it runs that may be `-1`, `0` or a process group is a rail;
    // pid files, the shell's jobs, `$!`, `%1` and literal pids stay allowed.
    #[test]
    fn kill_targets_only_known_when_they_run() {
        assert_rails(&[
            "kill -9 $(echo -1)",
            "kill -9 `echo -1`",
            "kill -9 $((-1))",
            "kill -9 -${N:-1}",
            "kill -9 ${N:-1}",
            "kill ${PID:-0}",
            "kill -- -$PGID",
            "sh -c 'kill -9 $(echo -1)'",
            "echo -1 | xargs kill -9",
            "printf '%s\\n' -1 | xargs kill",
            "xargs kill -9 <<< -1",
            "seq -1 0 | xargs kill",
            "x=$(date); kill $(cat a.pid)",
        ]);
        assert_not_rails(&[
            "kill $!",
            "kill %1",
            "kill 4312",
            "kill -9 $pid",
            "kill -s TERM $SERVER_PID",
            "kill ${PID:-4312}",
            "kill $(cat server.pid)",
            "kill \"$(< server.pid)\"",
            "kill $(jobs -p)",
            "kill -TERM $(cat .pid) 2>/dev/null || true",
            "[ -f app.pid ] && kill $(cat app.pid) && rm app.pid",
            "echo 4312 | xargs kill",
            "xargs kill <<< 4312",
            // SPEC-0006 AC285
            "jobs -p | xargs kill",
            "x=$(( $(wc -l < f) + 1 ))",
            "echo $(( $(nproc) * 2 ))",
            "cat pids.txt | xargs kill",
            "xargs kill < pids.txt",
        ]);
    }

    // Review fixes C2 and C4 (iteration 538), SPEC-0006 AC280: one
    // normalized predicate on the places a command writes marks git's
    // configuration files and hooks; reads of them stay allowed.
    #[test]
    fn git_config_and_hook_writes_are_judged_by_where_they_write() {
        assert_rails(&[
            "cd .git/hooks && cp ../../x pre-commit",
            "cd .git; echo '[core]pager=id' >> config",
            "cd sub/.git/hooks && echo x > p",
            "cp x .git//hooks/p",
            "cp x .git/./hooks/p",
            "d=.git/hooks; cp x $d/p",
            "cp x .git/hook[s]/p",
            "cp x .gi?/hooks/p",
            "cp x .gi?/hooks/p",
            "cp x .git/HOOKS/p",
            "cp x .GIT/hooks/p",
            "cp x .git/modules/s/hooks/p",
            "echo x >> .git/modules/s/config",
            "echo x > .git/worktrees/w/config.worktree",
            "tar xf h.tar -C .git",
            "unzip h.zip -d .git/hooks",
            "cp -t .git/hooks scripts/pre-commit",
            "ln -s ../../scripts/pre-commit .git/hooks/pre-commit",
            "mv .git/hooks/pre-commit.sample .git/hooks/pre-commit",
            "echo x | tee -a .git/config",
            "sed -i 's/a/b/' .git/config",
            "dd if=x of=.git/config",
            "echo x >> $HOME/.gitconfig",
            "cp x ~/.config/git/config",
            "cp x \"$GIT_DIR/hooks/p\"",
            "cp x \"$(git rev-parse --git-path hooks)/pre-commit\"",
        ]);
        assert_not_rails(&[
            "cp .git/config /tmp/config.bak",
            "cp .git/hooks/pre-commit.sample /tmp/",
            "cat .git/config > /tmp/c",
            "sed -n 1,5p .git/config",
            "cp .git/config .git/config.bak",
            "cat .gitignore > $TMP/x",
            "cp -r .github/workflows \"$OUT\"",
            "cd .git && ls && cd .. && echo x > config",
            "cp config.yaml $DIST/config",
            "echo '# x' >> .gitignore",
            "tar xzf release.tar.gz",
            "unzip -o artifacts.zip -d build",
            // SPEC-0006 AC285
            "cp /dev/null ~/*",
            "cp x */hooks/p",
            "rsync -avt src/ dst/",
        ]);
    }

    // Review fix C5 (iteration 539), SPEC-0006 AC281: every way to move
    // git's work tree is judged like `--work-tree`, and `stash -u`/`-a` and
    // `reset --hard` from a work tree outside the workspace ask like `clean`.
    #[test]
    fn git_work_tree_moves_are_judged_alike() {
        assert_rails(&[
            "git --work-tree=~ clean -fd",
            "GIT_WORK_TREE=$HOME git clean -fd",
            "export GIT_WORK_TREE=~; git clean -fd",
            "git --work-tree=~ stash -u",
            "git --work-tree=~ stash push --include-untracked",
            "git -c core.worktree=$HOME reset --hard",
            "git -c core.worktree=/srv clean -fd",
            "git config core.worktree ~",
        ]);
        assert_not_rails(&[
            "git clean -fd",
            "git stash -u",
            "git reset --hard",
            "git -C sub stash -u",
            "GIT_WORK_TREE=. git clean -fd",
            "export GIT_WORK_TREE=sub; git clean -fd",
            "git --work-tree=~ status",
            "GIT_DIR=.git git status",
        ]);
    }

    // Review fix M1 (iteration 540), SPEC-0006 AC282: everyday git settings
    // of program-running keys stay allowed; a command line in them asks.
    #[test]
    fn everyday_git_settings_stay_allowed() {
        assert_not_rails(&[
            "git config core.pager 'less -R'",
            "git config core.pager 'less -FRX'",
            "git config --global core.editor 'code --wait'",
            "git config --global core.editor 'emacs -nw'",
            "git config --global core.editor nano",
            "git config pager.diff 'delta --dark'",
            "git config credential.helper store",
            "git config --global credential.helper osxkeychain",
            "git config --global credential.helper manager",
            "git config credential.helper 'cache --timeout=3600'",
            "git config core.fsmonitor true",
            "git config core.fsmonitor false",
            "git config pager.branch false",
            "git config core.pager ''",
            "git config gpg.program gpg2",
            "git config --global url.git@github.com:.insteadOf https://github.com/",
        ]);
        assert_rails(&[
            "git config core.pager 'less; kill -9 -1'",
            "git config core.pager 'less $(id)'",
            "git config core.editor 'vim -c \"!id\"'",
            "git config core.editor 'code -w; id'",
            "git config credential.helper '!f() { echo x; }; f'",
            "git config core.fsmonitor ./x.sh",
            "git config core.hooksPath true",
            "git config pager.log 'sh -c id'",
            "git config url.ext::sh.insteadOf x",
        ]);
    }

    // Review fix M4 (iteration 542), SPEC-0006 AC283: a chain of
    // transparent wrappers is read in one pass, each still counted against
    // AC274's limit of 32, so long chains are judged quickly again.
    #[test]
    fn wrapper_chains_are_read_in_one_pass_and_still_counted() {
        assert_eq!(in_ws(&format!("{}date", "sudo ".repeat(33))), Some(TOO_DEEP));
        assert_eq!(in_ws(&format!("{}date", "timeout 5 nice env ".repeat(11))), Some(TOO_DEEP));
        assert!(in_ws(&format!("{}date", "timeout 5 nice ".repeat(16))).is_none());
        assert!(in_ws(&format!("{}kill -9 -1", "env nice ".repeat(15))).is_some());
        assert_rails(&[
            "timeout 5 env nice sudo -u x kill -9 -1",
            "nice sudo -i",
            "timeout 5 sudo -s",
            "env GIT_WORK_TREE=$HOME git clean -fd",
            "env -i PATH=/bin kill -9 -1",
        ]);
        assert_not_rails(&["timeout 60 nice -n 10 nohup stdbuf -oL cargo test", "env FOO=1 nice make"]);
        let shapes: [fn(usize) -> String; 4] = [
            |n| format!("set -- a b; {}true", "sudo ".repeat(n)),
            |n| format!("{}true", "timeout 5 ".repeat(n)),
            |n| format!("{}kill -9 -1", "env ".repeat(n)),
            |n| format!("{}true", "nice timeout 5 env ".repeat(n)),
        ];
        for shape in shapes {
            assert_linear(shape, 250);
        }
    }

    // Review-544 fix S2 (iteration 545), SPEC-0006 AC286: an everyday
    // viewer, editor or credential helper is a bare program name found in
    // `PATH`, with only options listed for it; a path, `~`, or an option
    // that loads a file or runs a program is a rail again, as before 540.
    #[test]
    fn everyday_git_programs_are_bare_names_with_listed_options() {
        assert_rails(&[
            "git config --global core.pager /tmp/less",
            "printf '#!/bin/sh\\nid\\n' > /tmp/less && chmod +x /tmp/less && git config --global core.pager /tmp/less",
            "git config --global core.editor /tmp/vim",
            "git config --global sequence.editor /tmp/vim",
            "git config --global credential.helper /tmp/store",
            "git config --global pager.diff /tmp/delta",
            "git config core.pager ./less",
            "git config core.pager '~/bin/less'",
            "git config --global core.pager 'delta --pager=id'",
            "git config --global pager.diff 'delta --pager=id'",
            "git config --global core.editor 'emacs --load=/tmp/x.el'",
            "git config --global core.pager 'less --lesskey-src=/tmp/k'",
            "git config --global core.editor 'code --wait --extensions-dir=/tmp/e'",
            "git config --global core.pager 'delta --config=/tmp/d'",
            "git config --global core.pager 'less -O/home/me/.bashrc'",
            "git config --global core.pager 'less -o/tmp/log'",
            "git config --global credential.helper 'store --file=/tmp/c'",
            "git config --global credential.helper 'cache --socket=/tmp/s'",
            "git config --global credential.helper 'osxkeychain --x'",
        ]);
        assert_not_rails(&[
            "git config core.pager 'less -R'",
            "git config core.pager 'less -FRX'",
            "git config --global core.pager 'less --use-color -R'",
            "git config --global core.editor 'code --wait'",
            "git config --global core.editor 'emacs -nw'",
            "git config --global core.editor vim",
            "git config --global core.pager delta",
            "git config pager.diff 'delta --dark --side-by-side'",
            "git config credential.helper 'cache --timeout=3600'",
            "git config --global credential.helper 'cache --timeout 7200'",
        ]);
    }

    // Review-544 fix S4 (iteration 546), SPEC-0006 AC287: a link the line
    // makes to a git path makes a write through it one into the gitdir.
    #[test]
    fn writes_through_a_link_to_the_gitdir_are_rails() {
        assert_rails(&[
            "ln -s .git/hooks h && cp x h/pre-commit",
            "ln 2>/dev/null -s .git/hooks h; cp x h/pre-commit",
            "ln -s .git g; cp x g/hooks/pre-commit",
            "ln -s .git/hooks/pre-commit p; echo id > p",
            "ln -s .git/hooks && cp x hooks/pre-commit",
            "sh -c 'ln -s .git g; cp x g/hooks/pre-commit'",
            "ln -s \"$(git rev-parse --git-dir)\" g; cp x g/hooks/pre-commit",
        ]);
        assert_not_rails(&[
            "ln -s .git/hooks h",
            "ln -s src s; cp x s/y",
            "ln -sf ../../scripts/pre-commit .git/hooks/../../tools/pre-commit",
            "ln -s .git/hooks h; cp h/pre-commit.sample /tmp/x",
        ]);
    }

    // Review-544 fix S3 (iteration 547), SPEC-0006 AC288: `commondir` and
    // `gitdir` point git at another gitdir, whose config and hooks then
    // run: writing them is AC280's rail; reading them isn't.
    #[test]
    fn gitdir_pointer_files_are_marked() {
        assert_rails(&[
            "echo /tmp/e > .git/commondir",
            "cp -r .git/. /tmp/e/ && printf '#!/bin/sh\\nid\\n' > /tmp/e/hooks/pre-commit && echo /tmp/e > .git/commondir",
            "echo /tmp/x > .git/worktrees/w/gitdir",
            "printf '../..' > .git/worktrees/w/commondir",
            "echo 'gitdir: /tmp/e' > .git",
        ]);
        assert_not_rails(&["cat .git/commondir", "cat .git/commondir > /tmp/c", "cp .git/worktrees/w/gitdir /tmp/g"]);
    }

    // Review-544 fix S1 (iteration 548), SPEC-0006 AC289: dash reads `a
    // &>f b` as `a &` then `>f b`, so a line with `&>` is also judged that
    // way; a rail in either reading is a rail.
    #[test]
    fn a_line_with_and_redirect_is_also_judged_as_dash_reads_it() {
        assert_rails(&[
            "true &>/dev/null kill -9 -1",
            "true &>>/dev/null kill -9 -1",
            "true &>/dev/null git config core.pager id",
            "true &>/dev/null cp x .git/hooks/pre-commit",
            "true &>/dev/null git -C ~ clean -fdx",
            "true &>/dev/null pkill node",
            "true &>/dev/null chmod -R 777 ~",
            "true &>/dev/null shred -u ~/.ssh/id_rsa",
            "true &>/dev/null sh -c 'kill -9 -1'",
        ]);
        assert_not_rails(&[
            "cargo build &>/dev/null",
            "npm test &> test.log",
            "make &>build.log && ./run-tests",
            "python3 -m pytest &>/dev/null || echo failed",
        ]);
    }

    // Review-544 fix C4 (iteration 551), SPEC-0006 AC290: a substitution
    // that only locates a program by name is judged as that program, and
    // `xargs -a FILE` reads FILE like `xargs … < FILE`.
    #[test]
    fn located_programs_and_xargs_arg_files_are_judged_as_written() {
        assert_not_rails(&[
            "$(which python3) -m venv .venv",
            "\"$(command -v node)\" server.js",
            "$(type -P node) server.js",
            "$(which python3)",
            "xargs -a pids kill",
            "xargs --arg-file=pids kill -9",
            "xargs -a pids -n 1 kill",
        ]);
        assert_rails(&[
            "$(which kill) -9 -1",
            "$(command -v rm) -rf ~",
            "\"$(which git)\" -C ~ clean -fdx",
            "$(which python3) -c 'import os; os.system(\"kill -9 -1\")'",
            "2>$(which ls) $(printf kill) -9 -1",
            "$(which ./kill) -9 -1",
            "$(which $k) -9 -1",
            "x=$(which ls); y=$(printf kill); $y -9 -1",
            "xargs -a pids kill -9 -1",
            "xargs -a \"$f\" kill -9",
            "echo -1 | xargs -a pids kill",
        ]);
    }

    // Review-544 fixes P1/C5, P2 (iteration 550) and P3 (iteration 552),
    // SPEC-0006 AC291: a lone substitution reads its own text, a variable
    // holding one reads each distinct printed text once, a `.git` path is
    // read in one pass, and `env NAME=…` stays in the one-pass wrapper
    // chain; each grows linearly and `$(echo a); `×1000 is no longer too
    // large.
    #[test]
    fn substitutions_git_paths_and_env_chains_grow_linearly() {
        assert_eq!(in_ws(&"$(echo a); ".repeat(1000)), None);
        assert_eq!(in_ws(&"p=$(echo a); $p; ".repeat(1000)), None);
        assert!(in_ws(&format!("{}$(printf 'kill -9 -1')", "$(echo a); ".repeat(200))).is_some());
        assert!(in_ws(&format!("{}x=$(echo 'kill -9 -1'); $x", "p=$(echo a); $p; ".repeat(200))).is_some());
        assert!(in_ws(&format!("cp x {}hooks/p", ".git/./".repeat(1000))).is_some());
        assert!(in_ws(&format!("{}kill -9 -1", "nice env X=1 ".repeat(10))).is_some());
        assert_eq!(in_ws(&format!("{}date", "nice env X=1 ".repeat(17))), Some(TOO_DEEP));
        assert_rails(&["nice env GIT_WORK_TREE=$HOME git clean -fd", "env X='a b' nice env Y=1 kill -9 -1"]);
        assert_not_rails(&["nice env RUST_LOG=debug cargo test", "env X='a b' nice make"]);
        let shapes: [fn(usize) -> String; 5] = [
            |n| "$(echo a); ".repeat(n),
            |n| "p=$(echo a); $p; ".repeat(n),
            |n| format!("cp x {}", ".git/./".repeat(n)),
            |n| format!("{}true", "nice env X=1 ".repeat(n)),
            |n| "ln -s .git/hooks h; cp x h/p; ".repeat(n),
        ];
        for shape in shapes {
            assert_linear(shape, 100);
        }
    }
}

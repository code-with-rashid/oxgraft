//! `git_history_rails` (GRAFT-0215, trial): ordered rules plus a rail class
//! for git commands that rewrite or delete remote history, or skip the
//! repository's hooks. Clean-room from Mistral Vibe's v3.2.1 and v3.2.2
//! changelog entries (Apache-2.0; no source was read): "always asks before a
//! risky git push, even when your allowlist allows git push" and "always asks
//! before a git command skips the repo's hooks".
//!
//! Like every rail it only turns an allow (a rule, an earlier "always",
//! `full-auto`) into a fresh ask, and `--yes` declines it while `--yes-risky`
//! approves it. It is judged per simple command by the walk in
//! [`super::targets`], so wrappers (`env`, `sudo`, `timeout`, `xargs`,
//! `nohup`), `sh -c` and `eval` payloads, unknown runners (`npx git …`),
//! `!` aliases and variables set on the line are seen through. A rail:
//!
//! - `git push` with `-f`/`--force` or a `+refspec`, `--delete`/`-d` or a
//!   `:branch` refspec, `--mirror`, `--all`/`--branches`, `--prune`; with
//!   `--force-with-lease` or `--force-if-includes` when a target is `main`,
//!   `master` or `release/*`, or not named (no refspec, `HEAD`, a value only
//!   known when it runs). A dry run (`-n`, `--dry-run`) changes nothing remote.
//! - `--no-verify` on `commit`, `push`, `merge`, `pull`, `am` and `rebase`;
//!   `-n` (alone or in a cluster such as `-nm`) on `commit` and `am`, where
//!   it means `--no-verify` (on `push` it is a dry run, on `merge`, `pull`
//!   and `rebase` `--no-stat`).
//! - `git -c core.hooksPath=…` (any value: the repository's hooks don't run),
//!   and a hook manager's skip variable on a line that runs git (`HUSKY=0`,
//!   `HUSKY_SKIP_HOOKS`, `SKIP` for pre-commit, `LEFTHOOK=0`,
//!   `LEFTHOOK_EXCLUDE`, `OVERCOMMIT_DISABLE`). The environment and
//!   `git config` forms of `core.hooksPath` are already rails (GRAFT-0042's
//!   git-config rail).
//! - an alias defined on the line (`git -c alias.p='push -f' p`) or saved
//!   (`git config alias.pf 'push --force'`) whose expansion is one of these;
//!   one saved earlier on the line is resolved by later git commands (`git
//!   config alias.p push && git p --all`); a chain deeper than followed asks.
//! - push configuration that forces, deletes or mirrors
//!   (`rewriting_push_key`: `remote.*.push`, `remote.*.mirror`,
//!   `remote.*.receivepack`, `push.default=matching`) given with `-c`,
//!   `--config-env`, `GIT_CONFIG_KEY_n` or saved with `git config`, and
//!   `git remote add --mirror[=push]`, `git clone --mirror` and `git clone
//!   -c` of such a key. A `-c` setting counts only where the subcommand
//!   may push (`MAY_PUSH`, an alias, a command this policy can't read), or
//!   runs a program the line names (a program-valued `-c` key, `GIT_EDITOR`,
//!   `EDITOR` …, `grep -O`), whose git inherits the setting.
//! - a program-valued `-c` setting, program variable or `grep -O` value
//!   whose text, judged like a command line, is one of these rails (`git -c
//!   core.editor='git push -f origin x #' commit`), or can't be read.
//! - a clone or init from a template directory (`clone`/`init --template`,
//!   `-c init.templateDir`, `GIT_TEMPLATE_DIR`): its config and hooks are
//!   copied in.
//! - a config file included from the line (`-c include.path=/abs/f`,
//!   `includeIf.<cond>.path`, `clone -c` of one, a written one): it may set
//!   push configuration, `core.hooksPath` or a program, which every git
//!   reads (see [`INCLUDES`]).
//! - `git send-pack` and `git http-push` read like a push.
//! - a command that names the program git runs as the far side of a push or
//!   fetch for a local or ssh remote (`push --receive-pack`/`--exec`,
//!   `fetch`/`pull`/`ls-remote`/`clone --upload-pack`, `clone -u`, `-c
//!   remote.<name>.uploadpack` where the subcommand may fetch, `clone -c`
//!   of it): it runs outside the hooks (see [`REMOTE_PROGRAM_OPTIONS`]); so
//!   does a program of the line's choosing that reaches the remote: an
//!   `ext::` URL, `protocol.ext.allow`, `GIT_ALLOW_PROTOCOL=ext`, `GIT_SSH`,
//!   a `GIT_SSH_COMMAND` or `core.sshCommand` other than an everyday `ssh`,
//!   `GIT_PROXY_COMMAND`, `core.gitProxy`, `--exec-path`, `GIT_EXEC_PATH`
//!   (see [`remote_program_key`], [`far_program_env`]).
//! - a command git runs from the line (`rebase -x`, `bisect run`, `submodule
//!   foreach` …), judged like a command line (see [`line_commands`]); one
//!   holding a substitution or a variable the line doesn't set asks, as does
//!   a push refspec or option only known when it runs (`git push o
//!   $(echo :x)`).
//! - an interactive rebase whose todo an editor the line gives may change
//!   (`GIT_SEQUENCE_EDITOR="sed …" git rebase -i`; see [`edits_todo`]).
//! - a line that points git at another global config (`HOME=/x`,
//!   `XDG_CONFIG_HOME=/x`, also `read HOME`, `printf -v HOME`, `for HOME in`;
//!   see [`config_home_env`]); a prefix of another command goes with it.
//! - a git command this policy can't read (an alias saved before the
//!   session, an add-on) with a force, delete, `--all`, `--prune` or
//!   hook-skip option or refspec, or a name that mentions a push (see
//!   `unknown_risk`).
//! - behind `xargs`/`parallel`, the subcommand, a `-c` setting or a `git
//!   config` key or value read from the input, or an operand or option of
//!   `commit`, `am`, `merge`, `pull` or `rebase` read from it.
//! - with `git_rails_protected_push` on (default off): any push that names
//!   `main`, `master` or `release/*` as a target.
//!
//! Mentions in arguments are not rails: `git commit -m "drop --force"`,
//! `grep -rn no-verify .`, `git log -n 5`.

use oxgraft_seams::{Action, ApprovalPolicy, Decision, Origin, Provenance, Seam, Strategy, StrategyInfo};

use super::OrderedRules;
use super::wrappers::{ANY, ANY_NAME, GIT_FLAGS, GIT_VALUE_OPTIONS, SET_AT_RUNTIME, program, split_quoted};

/// The reason a push that rewrites or deletes remote history gives.
pub(super) const REWRITES: &str = "it rewrites or deletes history on a git remote (a force push, a branch or tag \
     delete, `--mirror`, `--all` or `--prune`), which no local checkpoint can restore";
/// The reason a git command that skips the repository's hooks gives.
pub(super) const SKIPS_HOOKS: &str = "it skips the repository's git hooks (`--no-verify`, `commit -n`, \
     `core.hooksPath` or a hook manager's skip variable), which run the project's own checks";
/// The reason a push to a protected branch gives (`git_rails_protected_push`).
pub(super) const PROTECTED: &str = "it pushes to a protected branch (main, master or release/*)";
/// The reason a part that can't be read and mentions a push or a hook skip gives.
pub(super) const UNINSPECTABLE_GIT: &str = "it may push or skip git hooks, and what it runs can't be inspected";
/// The reason a push whose refspec or option is only known when the line
/// runs gives (review fix, iteration 900).
pub(super) const RUNTIME_VALUE: &str = "it pushes a refspec or option whose value can only be known when the line \
     runs (a variable or command substitution), which may force or delete (`+ref`, `:ref`, `--force`, `--mirror`)";
/// The reason a push from another git directory, or a write of another
/// repository's config, gives (review fix, iteration 898).
pub(super) const OTHER_REPO: &str = "it pushes from, or writes the config of, a git repository the line points git \
     at (`--git-dir`, `GIT_DIR`, `-C`, `cd`), whose config (such as `remote.origin.mirror`) may make a plain push \
     mirror or force";

/// Options of the git history rails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GitRails {
    /// Also ask before any push that names `main`, `master` or `release/*`
    /// as a target, without force (default off: a maintainer question).
    pub protected_push: bool,
}

/// One word: its value with quotes removed and its pattern ([`ANY`] for an
/// expansion), as the walk in [`super::targets`] reads it.
type Word = (String, String);

/// The reason a git command this policy can't read (an alias saved before the
/// session, an add-on) gives when it carries a force, delete or hook-skip
/// option or refspec.
pub(super) const UNKNOWN_GIT: &str = "it runs a git alias or add-on command that can't be read, with an option or \
     refspec that may force, delete or skip hooks (`-f`, `--delete`, `--no-verify`, `-n`, `+ref`, `:ref`)";

/// How many aliases deep an expansion is followed; one deeper asks.
const MAX_ALIASES: usize = 8;

/// The most later words tried as the subcommand after an unknown global option.
const MAX_GUESSES: usize = 64;

/// Non-`!` aliases saved with `git config alias.NAME VALUE` earlier on the
/// line, as the walk in [`super::targets`] meets them, by lowercased name
/// (git matches alias names case-insensitively; a later save replaces an
/// earlier one): later git commands on the line resolve them like `-c
/// alias.NAME=VALUE`. Looked up in place, never copied, so a line of many
/// saves is judged in linear time (review fix, iteration 856).
pub(super) type SavedAliases<'a> = Option<&'a std::cell::RefCell<std::collections::HashMap<String, String>>>;

/// Why `git` run with `rest` (the words after the command word) is a rail of
/// this class, or `None`. `fed`: behind `xargs` or `parallel`, so a word only
/// known when it runs may be anything the input holds. `saved`: aliases
/// saved earlier on the line (and where this command saves one).
///
/// `program_env`: the line gives git a program through the environment
/// (`GIT_EDITOR`, `GIT_PAGER`, `EDITOR` …, see [`super::targets`]), which
/// may run a git that inherits this command's `-c` settings (review fix,
/// iteration 866).
pub(super) fn git_risk(
    rest: &[Word],
    rails: GitRails,
    fed: bool,
    saved: SavedAliases<'_>,
    line: LineGit<'_>,
) -> Option<&'static str> {
    let walk = Walk {
        rails,
        fed,
        saved,
        guess: false,
        push_config: false,
        fetch_config: false,
        runs_program: line.program_env,
        template_config: false,
        far_program: line.far_program,
        config_home: line.config_home,
        editor: line.editor_env,
        other_dir: line.other_dir,
        split: line.split,
        judge: line.judge,
    };
    git_risk_at(rest, &[], walk, 0)
}

/// What the line around a git command gives it (see [`super::targets`]).
#[derive(Clone, Copy)]
pub(super) struct LineGit<'a> {
    /// The line gives git a program through the environment (`GIT_EDITOR`,
    /// `GIT_PAGER`, `EDITOR` …), which may run a git that inherits this
    /// command's `-c` settings (review fix, iteration 866).
    pub program_env: bool,
    /// The line points git at another global config ([`config_home_env`]:
    /// `HOME=/x`, `XDG_CONFIG_HOME=/x`), review fix, iteration 875.
    pub config_home: bool,
    /// The line makes git run a program of its choosing to reach a remote
    /// ([`far_program_env`]: `GIT_SSH`, `GIT_SSH_COMMAND`,
    /// `GIT_PROXY_COMMAND`, `GIT_EXEC_PATH`, `GIT_ALLOW_PROTOCOL` with
    /// `ext`), review fix, iteration 876.
    pub far_program: bool,
    /// The line gives git an editor that may edit a rebase's todo
    /// (`GIT_SEQUENCE_EDITOR`, `GIT_EDITOR`, `VISUAL`, `EDITOR` other than an
    /// everyday one), review fix, iteration 887.
    pub editor_env: bool,
    /// The line points git at a git directory other than a `.git` with
    /// `GIT_DIR` (review fix, iteration 898).
    pub other_dir: bool,
    /// The values of this command's words holding an unquoted expansion,
    /// which the shell may split into more words (review fix, iteration 900).
    pub split: &'a [String],
    /// Judges a command git runs from the line (`rebase -x CMD`, `bisect run
    /// CMD`, `submodule foreach CMD`) as a command line of its own, with
    /// these rails (review fix, iteration 874).
    pub judge: &'a dyn Fn(&str) -> Option<&'static str>,
}

/// What every step of one [`git_risk`] judgement shares.
#[derive(Clone, Copy)]
struct Walk<'a> {
    rails: GitRails,
    fed: bool,
    saved: SavedAliases<'a>,
    /// The word judged as the subcommand is a guess after an unknown global
    /// option (most such words are its value), so a name this policy can't
    /// read is no rail by itself.
    guess: bool,
    /// A `-c` or `--config-env` setting of the command is a
    /// [`rewriting_push_key`]: a rail where the subcommand may push
    /// ([`MAY_PUSH`], an alias or a command this policy can't read), not on
    /// `git -c remote.origin.mirror=true fetch` (review fix, iteration 859).
    push_config: bool,
    /// A `-c` or `--config-env` setting of the command is
    /// `remote.<name>.uploadpack`: a rail where the subcommand may fetch
    /// ([`MAY_FETCH`], [`MAY_PUSH`] but a push, an alias or a command this policy can't
    /// read), as git runs that program for a local or ssh remote (review
    /// fix, iteration 860).
    fetch_config: bool,
    /// The command runs a program the line names: a `-c` or `--config-env`
    /// setting of a program-valued key other than an everyday one
    /// (`core.editor`, `core.pager`, `sequence.editor`, `diff.external`,
    /// `core.fsmonitor`, `credential.helper`, `core.sshCommand`,
    /// `gpg.program` …), a program variable on the line (`GIT_EDITOR`,
    /// `EDITOR` …) or `grep -O`. git passes its `-c` settings on to every
    /// git that program starts (`GIT_CONFIG_PARAMETERS`), so the command
    /// may push or fetch with them: `git -c remote.origin.mirror=true -c
    /// core.editor='git push origin #' commit` mirror-pushes (review fix,
    /// iteration 866).
    runs_program: bool,
    /// A `-c` or `--config-env` setting of the command is a non-empty
    /// `init.templateDir`: where the subcommand may create a repository,
    /// the template's `config` and `hooks/` are copied in (review fix,
    /// iteration 868).
    template_config: bool,
    /// A `-c` or `--config-env` setting, or the line's environment, makes
    /// git run a program of the line's choosing to reach a remote
    /// ([`remote_program_key`], [`far_program_env`]): a rail on any
    /// subcommand (review fix, iteration 876).
    far_program: bool,
    /// The line points git at another global config ([`config_home_env`]):
    /// a rail on any subcommand (review fix, iteration 875).
    config_home: bool,
    /// The line gives git an editor other than an everyday one that may edit
    /// a rebase's todo: [`LineGit::editor_env`], or a `-c` (`--config-env`)
    /// `sequence.editor` or `core.editor` (review fix, iteration 887).
    editor: bool,
    /// The command runs in a git directory other than a `.git`
    /// (`--git-dir=m`, `GIT_DIR=m`): a bare repository, whose `config` no
    /// `.git/config` rail sees (review fix, iteration 898).
    other_dir: bool,
    /// See [`LineGit::split`].
    split: &'a [String],
    /// See [`LineGit::judge`].
    judge: &'a dyn Fn(&str) -> Option<&'static str>,
}

/// The reason a git command that creates a repository from a template
/// directory gives.
pub(super) const TEMPLATE: &str = "it creates a git repository from a template directory (`--template`, \
     `init.templateDir`, `GIT_TEMPLATE_DIR`), whose config (such as `remote.origin.mirror`) and hooks are \
     copied into it";

/// The reason a git command that reads a config file the line names gives.
pub(super) const INCLUDES: &str = "it makes git read a config file the line names (`include.path`, \
     `includeIf.<condition>.path`), which may set push configuration (`remote.<name>.mirror`, a `+` refspec, \
     `receivepack`), `core.hooksPath` or a program git runs, none of which can be read from the command line";

/// Whether the config `key` (any case) includes a file: `include.path` or
/// `includeIf.<condition>.path` (any condition).
fn include_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "include.path" || super::wildcard("includeif.*.path", &key)
}

/// Whether git reads the file an include given on the command line (`-c`,
/// `--config-env`, `GIT_CONFIG_KEY_n`) names, `value` `None` when it is
/// only known when it runs. Measured with git 2.43: an absolute path, `~/…`
/// (and so a drive path, `\…` or git's `%(prefix)/`) is read; an empty
/// value or a relative path makes git refuse to start ("relative config
/// includes must come from files"), so nothing runs; `/dev/null` is empty.
fn included_from_command_line(value: Option<&str>) -> bool {
    let Some(v) = value else { return true };
    let drive = v.as_bytes().get(1) == Some(&b':') && v.as_bytes()[0].is_ascii_alphabetic();
    v != "/dev/null" && (v.starts_with(['/', '\\', '~', '%']) || drive || v.contains(['$', '`']))
}

/// git's own commands that fetch with the `remote.<name>.uploadpack` a `-c`
/// gives them, measured with git 2.43: `fetch`, `pull`, `ls-remote`,
/// `remote` (`show`, `update`, `prune`) and `maintenance` (`prefetch`); the
/// commands of [`MAY_PUSH`] that run what the line gives them count too.
/// Not `clone` or `archive`, which don't read it.
/// Whether the git directory `dir` is a `.git` (`.git`, `x/.git`,
/// `x/.git/`): its `config` is one the `.git/config` rail sees.
pub(super) fn dot_git(dir: &str) -> bool {
    let dir = dir.trim_end_matches('/').to_ascii_lowercase();
    dir == ".git" || dir.ends_with("/.git")
}

const MAY_FETCH: &[&str] = &["fetch", "pull", "ls-remote", "remote", "maintenance"];

/// The reason a git command that names the program run as the far side of a
/// push or fetch, or the program that reaches the remote, gives.
pub(super) const REMOTE_PROGRAM: &str = "it makes git run a program it names as the far side of a push or fetch \
     (`--receive-pack`, `--upload-pack`, `--exec`, `remote.<name>.uploadpack`) or to reach the remote (an \
     `ext::` URL, `GIT_SSH_COMMAND`, `core.gitProxy`, `--exec-path`), which runs outside the repository's hooks \
     and checks";

/// Options that name the program git runs as the far side of a push or
/// fetch for a local or ssh remote (git 2.43, each measured against a local
/// bare repository): subcommand, option, and the shortest abbreviation git
/// takes (an ambiguous shorter one fails, so nothing runs). `fetch-pack`
/// reads only the full `--upload-pack=`/`--exec=` form, `archive` only a
/// full `--exec` (with `--remote`); `fetch -u` is `--update-head-ok`,
/// `ls-remote -u` fails; `clone -u` is read in [`clone_risk`].
const REMOTE_PROGRAM_OPTIONS: &[(&str, &str, usize)] = &[
    ("push", "--receive-pack", 6),
    ("push", "--exec", 3),
    ("send-pack", "--receive-pack", 5),
    ("send-pack", "--exec", 3),
    ("fetch", "--upload-pack", 5),
    ("pull", "--upload-pack", 5),
    ("ls-remote", "--upload-pack", 3),
    ("ls-remote", "--exec", 5),
    ("clone", "--upload-pack", 3),
    ("fetch-pack", "--upload-pack", 13),
    ("fetch-pack", "--exec", 6),
    ("archive", "--exec", 6),
];

/// Whether `args` of the git subcommand `sub` name the program run as the
/// far side of a push or fetch ([`REMOTE_PROGRAM_OPTIONS`]): `git push
/// --receive-pack=./x origin`, `git fetch --upload-pack ./x origin`. Every
/// word before `--` is read as a possible option (fail closed).
fn remote_program_option(sub: &str, args: &[Word]) -> bool {
    args.iter().map(|(v, _)| v.as_str()).take_while(|w| *w != "--").any(|w| {
        let name = w.split_once('=').map_or(w, |(n, _)| n);
        name.starts_with("--")
            && REMOTE_PROGRAM_OPTIONS.iter().any(|&(s, full, min)| s == sub && long_is(name, full, min))
    })
}

/// Whether the config `key` (any case) is `remote.<name>.uploadpack`.
fn upload_pack_key(key: &str) -> bool {
    super::wildcard("remote.*.uploadpack", &key.to_ascii_lowercase())
}

/// The reason a git command that reads its global config from a directory
/// the line chooses gives.
pub(super) const CONFIG_HOME: &str = "it points git at a global config the line chooses (`HOME`, \
     `XDG_CONFIG_HOME`), which may set push configuration (`remote.<name>.mirror`), `core.hooksPath` or a \
     program git runs, none of which can be read from the command line";

/// The reason an interactive rebase whose todo an editor the line gives may
/// change gives.
pub(super) const TODO_EDITOR: &str = "it runs an interactive rebase whose todo list an editor the line gives may \
     change (`GIT_SEQUENCE_EDITOR`, `sequence.editor`, `GIT_EDITOR`, `core.editor`, `EDITOR`), adding `exec` lines \
     that run any command, a push too";

/// Whether the git subcommand `sub` with `args` opens a rebase's todo list
/// in the sequence editor (git 2.43): `rebase -i` (also in a cluster before
/// an option that takes a value, `-ki`), `--interactive` (from `--in`),
/// `--edit-todo` (from `--ed`), and `pull` unless the line picks a mode
/// other than `--rebase=interactive` (`=i`): `pull.rebase` may be
/// `interactive` in a config file. Review fix, iteration 887.
fn edits_todo(sub: &str, args: &[Word]) -> bool {
    let words = args.iter().map(|(v, _)| v.as_str()).take_while(|w| *w != "--");
    match sub {
        "rebase" => words.clone().any(|w| {
            let name = w.split_once('=').map_or(w, |(n, _)| n);
            if name.starts_with("--") {
                return long_is(name, "--interactive", 4) || long_is(name, "--edit-todo", 4);
            }
            w.strip_prefix('-').is_some_and(|cluster| {
                cluster
                    .chars()
                    .take_while(|l| !REBASE.short_values.contains(*l) && !REBASE.short_optional.contains(*l))
                    .any(|l| l == 'i')
            })
        }),
        // `pull.rebase` or `branch.<name>.rebase` may be `interactive` in a
        // config file, so a pull asks unless the line picks another mode.
        "pull" => {
            let mut interactive = true;
            for w in words {
                let value = match w.split_once('=') {
                    Some((name, v)) if long_is(name, "--rebase", 5) => Some(v),
                    _ if w.starts_with("--") => None,
                    _ => w.strip_prefix("-r").filter(|v| !v.is_empty()),
                };
                if let Some(v) = value {
                    interactive = !v.is_empty() && "interactive".starts_with(&v.to_ascii_lowercase());
                } else if matches!(w, "--no-rebase" | "--ff-only" | "-r") || long_is(w, "--rebase", 5) {
                    interactive = false;
                }
            }
            interactive
        }
        _ => false,
    }
}

/// Whether the config `key` (any case) set to `value` (`None`: only known
/// when it runs) makes git run a program of the line's choosing to reach a
/// remote, measured with git 2.43 against a program that writes a marker:
/// `core.gitProxy` (a `git://` remote), `core.sshCommand` other than an
/// everyday `ssh` ([`everyday_ssh`]), `protocol.allow` or
/// `protocol.ext.allow` other than `never` (`user` and `always` both let
/// `ext::` URLs run their command, also a remote saved earlier), and an
/// `url.<base>.insteadOf` or `pushInsteadOf` whose base is an `ext::` URL.
fn remote_program_key(key: &str, value: Option<&str>) -> bool {
    let key = key.to_ascii_lowercase();
    let lower = value.map(|v| v.trim().to_ascii_lowercase());
    match key.as_str() {
        "core.gitproxy" => lower.is_none_or(|v| !v.is_empty()),
        "core.sshcommand" => value.is_none_or(|v| !v.trim().is_empty() && !everyday_ssh(v)),
        "protocol.allow" | "protocol.ext.allow" => lower.is_none_or(|v| v != "never"),
        _ => {
            key.starts_with("url.")
                && (key.ends_with(".insteadof") || key.ends_with(".pushinsteadof"))
                && key.contains("ext::")
        }
    }
}

/// `ssh -o` settings that neither run a program (`ProxyCommand`,
/// `LocalCommand`, `KnownHostsCommand`, `Match exec`) nor load one
/// (`PKCS11Provider`, `SecurityKeyProvider`) nor read more settings
/// (`Include`): lowercase.
const EVERYDAY_SSH_OPTIONS: &[&str] = &[
    "addkeystoagent",
    "batchmode",
    "checkhostip",
    "compression",
    "connectionattempts",
    "connecttimeout",
    "controlmaster",
    "controlpath",
    "controlpersist",
    "globalknownhostsfile",
    "hashknownhosts",
    "hostkeyalgorithms",
    "hostname",
    "identitiesonly",
    "identityagent",
    "identityfile",
    "loglevel",
    "passwordauthentication",
    "port",
    "preferredauthentications",
    "pubkeyacceptedalgorithms",
    "pubkeyacceptedkeytypes",
    "pubkeyauthentication",
    "serveraliveinterval",
    "serveralivecountmax",
    "stricthostkeychecking",
    "updatehostkeys",
    "user",
    "userknownhostsfile",
    "verifyhostkeydns",
];

/// Whether `value`, a `GIT_SSH_COMMAND` or `core.sshCommand`, is an everyday
/// `ssh` (by its bare name or `/usr/bin/ssh`) with only options that pick a
/// key, port, user, host-key file or log level (`ssh -i ~/.ssh/deploy -o
/// IdentitiesOnly=yes`): it runs no program the line chooses. `-F` only
/// with `/dev/null` (a config file may hold a `ProxyCommand`). git runs the
/// value through the shell, so every word is a plain word of letters,
/// digits and `-_./=:@,+~%`, split on spaces and tabs only: a newline,
/// `;`, `&`, `|`, `#`, a quote, a brace, a parenthesis, a redirection or an
/// expansion may run another command (`ssh -p<newline>./x`, measured with
/// git 2.43; review fix, iteration 885).
fn everyday_ssh(value: &str) -> bool {
    // `ssh -i $HOME/.ssh/deploy`: the user's own home, read like `~/`. A
    // `HOME` the line sets is a rail of its own (AC423); git's shell sees
    // the harness's `HOME` otherwise (review fix, iteration 900).
    let value = home_paths(value);
    let value = value.as_str();
    let plain_char = |c: char| c.is_ascii_alphanumeric() || "-_./=:@,+~%".contains(c);
    let plain = |w: &str| !w.is_empty() && w.chars().all(plain_char);
    if !value.chars().all(|c| c == ' ' || c == '\t' || plain_char(c)) {
        return false;
    }
    let option = |o: &str| {
        o.split_once('=').is_some_and(|(k, _)| EVERYDAY_SSH_OPTIONS.contains(&k.to_ascii_lowercase().as_str()))
    };
    let mut words = value.split([' ', '\t']).filter(|w| !w.is_empty());
    if !matches!(words.next(), Some("ssh" | "/usr/bin/ssh" | "/bin/ssh")) {
        return false;
    }
    while let Some(w) = words.next() {
        if !plain(w) {
            return false;
        }
        let Some(cluster) = w.strip_prefix('-').filter(|c| !c.is_empty() && !c.starts_with('-')) else {
            return false;
        };
        for (at, letter) in cluster.char_indices() {
            if "46aACqTtvxN".contains(letter) {
                continue;
            }
            if !"ipolF".contains(letter) {
                return false;
            }
            let rest = &cluster[at + 1..];
            let Some(arg) = (if rest.is_empty() { words.next() } else { Some(rest) }) else { return false };
            let ok = plain(arg)
                && match letter {
                    'o' => option(arg),
                    'F' => arg == "/dev/null",
                    'p' => arg.bytes().all(|b| b.is_ascii_digit()),
                    'l' => arg.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                    _ => !arg.starts_with('-'),
                };
            if !ok {
                return false;
            }
            break;
        }
    }
    true
}

/// `value` with each `$HOME/` and `${HOME}/` that starts a word, an
/// attached `-i` value or an `-o` setting's value (after `=`) written as
/// `~/`; any other `$` is kept (and refused by [`everyday_ssh`]).
fn home_paths(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('$') {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let starts = out.is_empty() || out.ends_with([' ', '\t', '=']) || out.ends_with(" -i") || out.ends_with("\t-i");
        let home = ["$HOME/", "${HOME}/"].iter().find(|h| after.starts_with(**h)).filter(|_| starts);
        match home {
            Some(h) => {
                out.push_str("~/");
                rest = &after[h.len()..];
            }
            None => {
                out.push('$');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Whether a word of a git command names an `ext::` transport (any case: on
/// a case-insensitive file system `EXT::` may find `git-remote-ext` too) as
/// a URL (`git push 'ext::sh -c …'`, `git remote add e ext::…`, `git clone
/// ext::…`), an option's value (`--repo=ext::…`) or an `url.<ext::…>` key
/// (`git config url.ext::….insteadOf foo:`). With `protocol.ext.allow`
/// (`user` or `always`, from the line or a config file) git runs the command
/// it names (review fix, iteration 876).
fn names_ext_transport(args: &[Word]) -> bool {
    args.iter().any(|(v, _)| {
        let lower = v.to_ascii_lowercase();
        lower.starts_with("ext::") || lower.contains("=ext::") || (lower.starts_with("url.") && lower.contains("ext::"))
    })
}

/// `word` quoted for the shell when it needs it, so joined words read back
/// as the same words.
fn shell_quote(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_./=:,@%+-".contains(c)) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The values the subcommand `args` give the long options `long` (each with
/// the shortest abbreviation git takes; `--name=VALUE` or `--name VALUE`) or
/// the short option `letter` (attached, `-xCMD`, or the next word, also at
/// the end of a cluster, `-ix CMD`); `takes`: the other short options that
/// take a value, which end a cluster. `None`: only known when it runs (read
/// from `xargs` input, or holding an expansion or substitution).
fn option_values(args: &[Word], long: &[(&str, usize)], letter: Option<char>, takes: &str) -> Vec<Option<String>> {
    let text = |w: &Word, v: &str| (!w.1.contains(ANY)).then(|| v.to_string());
    let mut out = Vec::new();
    let mut k = 0;
    while let Some(w) = args.get(k) {
        k += 1;
        let v = w.0.as_str();
        if v == "--" {
            break;
        }
        if v.starts_with("--") {
            let (name, attached) = v.split_once('=').map_or((v, None), |(n, a)| (n, Some(a)));
            if !long.iter().any(|&(full, min)| long_is(name, full, min)) {
                continue;
            }
            match attached {
                Some(a) => out.push(text(w, a)),
                None => {
                    if let Some(next) = args.get(k) {
                        out.push(text(next, &next.0));
                        k += 1;
                    }
                }
            }
        } else if let Some(cluster) = v.strip_prefix('-') {
            for (at, l) in cluster.char_indices() {
                let rest = &cluster[at + l.len_utf8()..];
                if Some(l) == letter {
                    if !rest.is_empty() {
                        out.push(text(w, rest));
                    } else if let Some(next) = args.get(k) {
                        out.push(text(next, &next.0));
                        k += 1;
                    }
                    break;
                }
                if takes.contains(l) {
                    k += usize::from(rest.is_empty());
                    break;
                }
            }
        }
    }
    out
}

/// The commands git runs from the git subcommand `sub`'s `args` (review
/// fix, iteration 874; measured with git 2.43 against local bare
/// repositories): `rebase -x`/`--exec` (from `--ex`; also attached, `-xCMD`,
/// and in a cluster, `-ix CMD`), `bisect run CMD…`, `submodule [--quiet]
/// foreach [--recursive] CMD…`, `filter-branch --tree-filter` and its other
/// filters, `difftool -x`/`--extcmd`, and the git command `for-each-repo`
/// runs. git runs one word as shell text and several as a command and its
/// arguments, so several words are read both ways. On a command this policy
/// can't read (`unknown`: an alias of `rebase -x` saved before the session),
/// every argument with a space in it. `None`: only known when it runs: read
/// from `xargs` input, or holding a command substitution or a
/// variable the line doesn't set (`git rebase -x "$(cat f)"`, `git bisect
/// run make $T`), which git runs through the shell, so it may be any command
/// (review fix, iteration 886).
fn line_commands(sub: &str, args: &[Word], unknown: bool) -> Vec<Option<String>> {
    let joined = |words: &[Word]| -> Vec<Option<String>> {
        if words.is_empty() {
            return Vec::new();
        }
        if words.iter().any(|w| w.1.contains(ANY)) {
            return vec![None];
        }
        let raw = words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ");
        let quoted = words.iter().map(|w| shell_quote(&w.0)).collect::<Vec<_>>().join(" ");
        vec![Some(raw), Some(quoted)]
    };
    // The index of the first word past the options from `from` (and a `--`).
    let past_options = |from: usize| {
        let mut k = from;
        while let Some((v, _)) = args.get(k) {
            if v == "--" {
                return k + 1;
            }
            if !v.starts_with('-') {
                break;
            }
            k += 1;
        }
        k
    };
    match sub {
        "rebase" => option_values(args, &[("--exec", 4)], Some('x'), "sXCS"),
        "bisect" if args.first().is_some_and(|(v, _)| v == "run") => joined(&args[1..]),
        "submodule" => {
            let at = past_options(0);
            if args.get(at).is_some_and(|(v, _)| v == "foreach") {
                joined(&args[past_options(at + 1)..])
            } else {
                Vec::new()
            }
        }
        "filter-branch" => {
            const FILTERS: &[(&str, usize)] = &[
                ("--setup", 7),
                ("--env-filter", 12),
                ("--tree-filter", 13),
                ("--index-filter", 14),
                ("--parent-filter", 15),
                ("--msg-filter", 12),
                ("--commit-filter", 15),
                ("--tag-name-filter", 17),
            ];
            option_values(args, FILTERS, None, "")
        }
        "difftool" => option_values(args, &[("--extcmd", 4)], Some('x'), "t"),
        "for-each-repo" => {
            let mut k = 0;
            while let Some((v, _)) = args.get(k) {
                if v == "--" {
                    k += 1;
                    break;
                }
                if !v.starts_with('-') {
                    break;
                }
                k += if v == "--config" { 2 } else { 1 };
            }
            let rest = &args[k.min(args.len())..];
            if rest.is_empty() {
                Vec::new()
            } else if rest.iter().any(|w| w.1.contains(ANY)) {
                vec![None]
            } else {
                vec![Some(format!("git {}", rest.iter().map(|w| shell_quote(&w.0)).collect::<Vec<_>>().join(" ")))]
            }
        }
        _ if unknown => args
            .iter()
            .filter(|w| w.0.contains(char::is_whitespace))
            .map(|w| (!w.1.contains(ANY)).then(|| w.0.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether one of `assignments` (each `(value, raw)`: an assignment word's
/// text with quotes removed and as written, from a prefix, `export`, `env` or
/// any argument) points git at a global config other than the user's:
/// `HOME` (`~/.gitconfig`), `XDG_CONFIG_HOME` (`$XDG_CONFIG_HOME/git/config`)
/// and, for Git for Windows without `HOME`, `USERPROFILE`, `HOMEDRIVE` and
/// `HOMEPATH`. The agent may have written that file with
/// `remote.<name>.mirror`, `core.hooksPath` or `core.fsmonitor` (measured
/// with git 2.43: `HOME=/x git push` mirror-pushed, `HOME=/x git commit`
/// skipped a failing pre-commit hook, `HOME=/x git status` ran an
/// `fsmonitor` program; `XDG_CONFIG_HOME` alike). Not: an empty value, or
/// one that is clearly the same directory (`HOME=$HOME`, `HOME=~`,
/// `XDG_CONFIG_HOME=$HOME/.config`, git's default). Review fix, iteration 875.
///
/// Set by a form other than an assignment word ([`SET_AT_RUNTIME`]: `read
/// HOME`, `printf -v HOME`, `for HOME in …`, a nameref), these count, and so
/// do a variable whose name is only known when it runs ([`ANY_NAME`]: `read
/// "$v"`, `declare -n r`) and git's config-file variables (`GIT_CONFIG_GLOBAL`,
/// `GIT_CONFIG_SYSTEM`, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_KEY_n` …), whose
/// assignment forms are rails of their own (review fix, iteration 888).
pub(super) fn config_home_env(assignments: &[(String, String)]) -> bool {
    assignments.iter().any(|(value, raw)| {
        let Some((name, value)) = value.split_once('=') else { return false };
        if name == ANY_NAME || (value == SET_AT_RUNTIME && name.starts_with("GIT_CONFIG")) {
            return true;
        }
        let raw = raw.split_once('=').map_or("", |(_, r)| r);
        let unquoted = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(raw);
        let same = |n: &str| unquoted == format!("${n}") || unquoted == format!("${{{n}}}");
        let kept = match name {
            "HOME" => same("HOME") || raw == "~",
            "XDG_CONFIG_HOME" => {
                same("XDG_CONFIG_HOME") || matches!(unquoted, "$HOME/.config" | "${HOME}/.config") || raw == "~/.config"
            }
            "USERPROFILE" | "HOMEDRIVE" | "HOMEPATH" => same(name),
            _ => return false,
        };
        !value.is_empty() && !kept
    })
}

/// Whether one of `assignments` (as in [`config_home_env`]) makes git run a
/// program of the line's choosing to reach a remote, measured with git 2.43
/// against a program that writes a marker: `GIT_SSH` other than `ssh`,
/// `GIT_SSH_COMMAND` other than an everyday `ssh` ([`everyday_ssh`]),
/// `GIT_PROXY_COMMAND` (a `git://` remote), `GIT_EXEC_PATH` (git looks
/// `git-upload-pack`, `git-receive-pack`, `git-remote-https` and add-on
/// commands up there first) and `GIT_ALLOW_PROTOCOL` naming `ext` (an
/// `ext::` URL runs its command), each non-empty. Review fix, iteration 876.
pub(super) fn far_program_env(assignments: &[(String, String)]) -> bool {
    assignments.iter().any(|(value, _)| {
        let Some((name, value)) = value.split_once('=') else { return false };
        if value.is_empty() {
            return false;
        }
        match name {
            "GIT_SSH" => !matches!(value, "ssh" | "/usr/bin/ssh" | "/bin/ssh"),
            "GIT_SSH_COMMAND" => !everyday_ssh(value),
            "GIT_PROXY_COMMAND" | "GIT_EXEC_PATH" => true,
            "GIT_ALLOW_PROTOCOL" => {
                value.contains(['$', '`']) || value.split(':').any(|p| p.trim().eq_ignore_ascii_case("ext"))
            }
            _ => false,
        }
    })
}

/// git's own commands that push, or run a command or program that may push
/// with the configuration `-c` gives them (git passes it on to every git it
/// starts): `rebase --exec`, `bisect run`, `submodule foreach`, `subtree
/// push`, `lfs push`, `filter-branch`, `for-each-repo`, the tools of
/// `difftool`/`mergetool`, `hook run`.
const MAY_PUSH: &[&str] = &[
    "push",
    "send-pack",
    "http-push",
    "subtree",
    "lfs",
    "submodule",
    "rebase",
    "bisect",
    "filter-branch",
    "for-each-repo",
    "difftool",
    "mergetool",
    "hook",
];

/// The value of the alias `name` defined so far: on the command line (`-c
/// alias.NAME=VALUE`, the last one winning, before any saved one, as git's
/// command-line scope does) or saved earlier on the line.
fn alias_value(name: &str, defs: &[(String, String)], saved: SavedAliases<'_>) -> Option<String> {
    defs.iter()
        .rev()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
        .or_else(|| saved?.borrow().get(&name.to_ascii_lowercase()).cloned())
}

/// Whether setting the config `key` (lowercase) to `value` (`None`: not
/// known, or `-c key` alone, which reads as true) changes what a plain
/// `git push` rewrites or deletes on a remote, or what runs there:
/// `remote.<name>.push` (any refspec: `+HEAD:main` forces, `:main` deletes,
/// and a default refspec moves what a bare push targets), `remote.<name>.mirror`
/// (unless false: every push becomes `--mirror`, deleting remote refs that
/// are gone locally), `remote.<name>.receivepack` (the program run on the
/// far side), and `push.default` set to `matching` (every branch with a
/// remote namesake) or a value only known when it runs. Other `push.*` keys
/// (`followTags`, `autoSetupRemote`, `gpgSign`, `recurseSubmodules`,
/// `useForceIfIncludes` …) neither force nor delete.
pub(super) fn rewriting_push_key(key: &str, value: Option<&str>) -> bool {
    let key = key.to_ascii_lowercase();
    let is = |pattern: &str| super::wildcard(pattern, &key);
    let value = value.map(|v| v.trim().to_ascii_lowercase());
    let dynamic = |v: &str| v.contains(['$', '`']);
    if is("remote.*.push") || is("remote.*.receivepack") {
        return true;
    }
    if is("remote.*.mirror") {
        return !value.is_some_and(|v| matches!(v.as_str(), "" | "false" | "no" | "off" | "0"));
    }
    key == "push.default" && value.is_none_or(|v| v == "matching" || dynamic(&v))
}

/// [`git_risk`] with the non-`!` aliases `defs` defined so far, `depth` aliases deep.
fn git_risk_at(rest: &[Word], defs: &[(String, String)], walk: Walk<'_>, depth: usize) -> Option<&'static str> {
    let mut defs = std::borrow::Cow::Borrowed(defs);
    let mut walk = walk;
    let mut i = 0;
    while let Some((w, _)) = rest.get(i) {
        if !w.starts_with('-') || w == "-" {
            break;
        }
        if w == "--" {
            i += 1;
            break;
        }
        let (name, attached) = match w.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v)),
            _ => (w.as_str(), None),
        };
        // `-c k=v`, `--config-env k=ENV`, and `-ck=v` read fail-closed as a
        // setting (git itself refuses the attached form).
        let attached_c = w.strip_prefix("-c").filter(|s| !s.is_empty() && !w.starts_with("--"));
        let setting = match (name, attached_c) {
            ("-c" | "--config-env", _) => Some((attached.or(rest.get(i + 1).map(|(v, _)| v.as_str())), name)),
            (_, Some(s)) => Some((Some(s), "-c")),
            _ => None,
        };
        if let Some((setting, option)) = setting {
            // `echo remote.origin.mirror=true push | xargs git -c`: a setting
            // read from the input may be anything (review fix, iteration 858).
            let value_at = if attached.is_some() || attached_c.is_some() { i } else { i + 1 };
            if walk.fed && rest.get(value_at).is_some_and(|(_, p)| p.contains(ANY)) {
                return Some(UNINSPECTABLE_GIT);
            }
            let setting = setting.unwrap_or("");
            let (key, value) = setting.split_once('=').map_or((setting, None), |(k, v)| (k, Some(v)));
            let key = key.to_ascii_lowercase();
            if key == "core.hookspath" {
                return Some(SKIPS_HOOKS);
            }
            // `git -c include.path=/abs/f.cfg push`: the file may set any
            // push configuration, hooks directory or program, which every
            // git reads (review fix, iteration 873).
            let known = option == "-c" && !rest.get(value_at).is_some_and(|(_, p)| p.contains(ANY));
            if include_key(&key) && included_from_command_line(if known { value } else { None }) {
                return Some(INCLUDES);
            }
            // `git -c remote.origin.push=+HEAD:main push`, `--config-env
            // remote.origin.mirror=M` (the value is only known when it runs).
            // Judged where the subcommand may push (`push_config`).
            walk.push_config |= rewriting_push_key(&key, if option == "-c" { value } else { None });
            walk.fetch_config |= upload_pack_key(&key);
            // `git -c protocol.ext.allow=always fetch e`, `-c
            // core.sshCommand=./x`, `-c core.gitProxy=./x`, `-c
            // url.ext::./x.insteadOf=foo:` (review fix, iteration 876).
            walk.far_program |= remote_program_key(&key, if option == "-c" { value } else { None });
            // `git -c core.editor='git push origin #' commit`: the program
            // runs a git that inherits the `-c` settings (review fix,
            // iteration 866); `-c core.editor=vim` runs nothing new.
            let value = if option == "-c" { value } else { None };
            // `git -c sequence.editor="sed -i '1i exec git push o :x'"
            // rebase -i` (review fix, iteration 887).
            if matches!(key.as_str(), "sequence.editor" | "core.editor")
                && value.is_none_or(|v| !v.is_empty() && !super::targets::everyday_todo_editor(v))
            {
                walk.editor = true;
            }
            if key == "init.templatedir" {
                walk.template_config |= value.is_none_or(|v| !v.is_empty());
            } else if !key.starts_with("alias.")
                // The far side's program is judged where git reads it
                // (`fetch_config`, AC416; `receivepack` is push configuration).
                && !upload_pack_key(&key)
                && !super::wildcard("remote.*.receivepack", &key)
                && super::wrappers::git_key_runs_programs(&key, value)
                && !value.is_some_and(|v| super::targets::everyday_git_setting(&key, v))
            {
                walk.runs_program = true;
            }
            if let Some(alias) = key.strip_prefix("alias.")
                && option == "-c"
                && let Some(value) = value.filter(|v| !v.starts_with('!'))
            {
                defs.to_mut().push((alias.to_string(), value.to_string()));
            }
            i += if attached.is_some() || attached_c.is_some() { 1 } else { 2 };
            continue;
        }
        let eq_only = matches!(name, "--exec-path" | "--super-prefix" | "--list-cmds");
        // `git --exec-path=./d fetch`: git looks its own programs up there
        // first (`git-upload-pack`, `git-receive-pack`, `git-remote-https`,
        // add-on commands), measured with git 2.43; a bare `--exec-path`
        // prints the directory (review fix, iteration 876).
        if name == "--exec-path" && attached.is_some_and(|v| !v.is_empty()) {
            walk.far_program = true;
        }
        // `git --git-dir=m push`: `m/config` is a config no `.git/config`
        // rail sees (review fix, iteration 898).
        if name == "--git-dir" {
            let at = if attached.is_some() { i } else { i + 1 };
            let dynamic = rest.get(at).is_some_and(|(_, p)| p.contains(ANY));
            let dir = attached.or(rest.get(i + 1).map(|(v, _)| v.as_str()));
            walk.other_dir |= dynamic || dir.is_none_or(|d| !dot_git(d));
        }
        if GIT_VALUE_OPTIONS.contains(&name) && !eq_only {
            i += if attached.is_some() { 1 } else { 2 };
        } else if (GIT_FLAGS.contains(&name) && attached.is_none()) || eq_only {
            i += 1;
        } else {
            // An option not known: it may take a value, so any later word may
            // be the subcommand (fail closed), and any later word that reads
            // like push configuration may be a setting of it
            // (`git --weird -c remote.origin.mirror=true push`).
            let later = |judge: fn(&str, Option<&str>) -> bool| {
                rest[i + 1..].iter().any(|(w, _)| {
                    let s = w.strip_prefix("--config-env=").or_else(|| w.strip_prefix("-c")).unwrap_or(w);
                    let (key, value) = s.split_once('=').map_or((s, None), |(k, v)| (k, Some(v)));
                    judge(key, value)
                })
            };
            if walk.push_config || later(rewriting_push_key) {
                return Some(REWRITES);
            }
            if walk.fetch_config || later(|key, _| upload_pack_key(key)) {
                return Some(REMOTE_PROGRAM);
            }
            if walk.template_config || later(|key, _| key.eq_ignore_ascii_case("init.templatedir")) {
                return Some(TEMPLATE);
            }
            if later(|key, value| include_key(key) && included_from_command_line(value)) {
                return Some(INCLUDES);
            }
            if walk.far_program || walk.config_home || later(remote_program_key) {
                return Some(if walk.config_home { CONFIG_HOME } else { REMOTE_PROGRAM });
            }
            let end = rest.len().min(i + 1 + MAX_GUESSES);
            return (i + 1..end).find_map(|k| subcommand_risk(&rest[k..], &defs, Walk { guess: true, ..walk }, depth));
        }
    }
    subcommand_risk(rest.get(i..)?, &defs, walk, depth)
}

/// git's own commands (`git --list-cmds=builtins,main,nohelpers` of git
/// 2.43, with the optional ones distributions split out and a few newer
/// ones), and add-ons common enough to name: an alias can't shadow any of
/// them (git runs a builtin, or an external `git-NAME`, before an alias),
/// so a name not here may be an alias saved before the session.
const GIT_COMMANDS: &[&str] = &[
    "add",
    "am",
    "annotate",
    "apply",
    "archimport",
    "archive",
    "backfill",
    "bisect",
    "blame",
    "branch",
    "bugreport",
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
    "citool",
    "clean",
    "clone",
    "column",
    "commit",
    "commit-graph",
    "commit-tree",
    "config",
    "count-objects",
    "credential",
    "credential-cache",
    "credential-store",
    "cvsexportcommit",
    "cvsimport",
    "cvsserver",
    "daemon",
    "describe",
    "diagnose",
    "diff",
    "diff-files",
    "diff-index",
    "diff-pairs",
    "diff-tree",
    "difftool",
    "fast-export",
    "fast-import",
    "fetch",
    "fetch-pack",
    "filter-branch",
    "fmt-merge-msg",
    "for-each-ref",
    "for-each-repo",
    "format-patch",
    "fsck",
    "fsck-objects",
    "fsmonitor--daemon",
    "gc",
    "get-tar-commit-id",
    "grep",
    "gui",
    "hash-object",
    "help",
    "hook",
    "http-backend",
    "http-fetch",
    "http-push",
    "imap-send",
    "index-pack",
    "init",
    "init-db",
    "instaweb",
    "interpret-trailers",
    "last-modified",
    "lfs",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "mailinfo",
    "mailsplit",
    "maintenance",
    "merge",
    "merge-base",
    "merge-file",
    "merge-index",
    "merge-octopus",
    "merge-one-file",
    "merge-ours",
    "merge-recursive",
    "merge-recursive-ours",
    "merge-recursive-theirs",
    "merge-resolve",
    "merge-subtree",
    "merge-tree",
    "mergetool",
    "mktag",
    "mktree",
    "multi-pack-index",
    "mv",
    "name-rev",
    "notes",
    "p4",
    "pack-objects",
    "pack-redundant",
    "pack-refs",
    "patch-id",
    "pickaxe",
    "prune",
    "prune-packed",
    "pull",
    "push",
    "quiltimport",
    "range-diff",
    "read-tree",
    "rebase",
    "receive-pack",
    "reflog",
    "refs",
    "remote",
    "remote-ext",
    "remote-fd",
    "remote-ftp",
    "remote-ftps",
    "remote-http",
    "remote-https",
    "repack",
    "replace",
    "replay",
    "repo",
    "request-pull",
    "rerere",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "scalar",
    "send-email",
    "send-pack",
    "shell",
    "shortlog",
    "show",
    "show-branch",
    "show-index",
    "show-ref",
    "sparse-checkout",
    "stage",
    "stash",
    "status",
    "stripspace",
    "submodule",
    "subtree",
    "svn",
    "switch",
    "symbolic-ref",
    "tag",
    "unpack-file",
    "unpack-objects",
    "update-index",
    "update-ref",
    "update-server-info",
    "upload-archive",
    "upload-pack",
    "var",
    "verify-commit",
    "verify-pack",
    "verify-tag",
    "version",
    "whatchanged",
    "worktree",
    "write-tree",
];

/// Why the git subcommand `words[0]` with its arguments is a rail.
fn subcommand_risk(words: &[Word], defs: &[(String, String)], walk: Walk<'_>, depth: usize) -> Option<&'static str> {
    let ((sub, pattern), args) = words.split_first()?;
    // `echo push --force origin main | xargs git`: the subcommand is read
    // from the input (review fix, iteration 858).
    if walk.fed && pattern.contains(ANY) {
        return Some(UNINSPECTABLE_GIT);
    }
    // An alias defined on the line (git matches alias names case-insensitively).
    if let Some(value) = alias_value(sub, defs, walk.saved) {
        // Deeper than this is followed: git follows any depth, so ask.
        if depth >= MAX_ALIASES {
            return Some(UNINSPECTABLE_GIT);
        }
        let expansion: Vec<Word> =
            value.split_whitespace().map(|w| (w.to_string(), w.to_string())).chain(args.iter().cloned()).collect();
        return git_risk_at(&expansion, defs, Walk { guess: false, ..walk }, depth + 1);
    }
    let known = GIT_COMMANDS.contains(&sub.as_str());
    // A program the line names runs, and any git it starts inherits the
    // `-c` settings (review fix, iteration 866).
    let runs = walk.runs_program || (sub == "grep" && grep_pager(args));
    if walk.push_config && (MAY_PUSH.contains(&sub.as_str()) || !known || runs) {
        return Some(REWRITES);
    }
    // A push reads `receivepack`, not `uploadpack` (git 2.43).
    let pushes = matches!(sub.as_str(), "push" | "send-pack" | "http-push");
    let runs_git = (MAY_PUSH.contains(&sub.as_str()) && !pushes) || !known || runs;
    if walk.fetch_config && (MAY_FETCH.contains(&sub.as_str()) || runs_git) {
        return Some(REMOTE_PROGRAM);
    }
    // `git -c init.templateDir=DIR clone URL` (review fix, iteration 868).
    if walk.template_config && (matches!(sub.as_str(), "clone" | "init" | "init-db") || runs_git) {
        return Some(TEMPLATE);
    }
    // `git push 'ext::sh -c …'`, `GIT_SSH=./x git fetch`, `git -c
    // protocol.ext.allow=always fetch e`: git runs a program of the line's
    // choosing to reach the remote (review fix, iteration 876).
    if walk.far_program || names_ext_transport(args) {
        return Some(REMOTE_PROGRAM);
    }
    // `HOME=/x git push`: the global config git reads is one the agent may
    // have written (review fix, iteration 875).
    if walk.config_home {
        return Some(CONFIG_HOME);
    }
    // `git rebase -x 'git push -f origin HEAD:main' HEAD~1`, `git bisect run
    // …`, `git submodule foreach …`: what git runs from the line is judged
    // like a command line (review fix, iteration 874).
    for text in line_commands(sub, args, !known && !walk.guess) {
        let Some(text) = text else { return Some(UNINSPECTABLE_GIT) };
        if let Some(why) = (walk.judge)(&text) {
            return Some(why);
        }
    }
    // `GIT_SEQUENCE_EDITOR="sed -i '1i exec git push o :x'" git rebase -i
    // HEAD~1` deleted `x` (measured with git 2.43): the editor may add `exec`
    // lines to the todo, which run any command (review fix, iteration 887).
    // On a command this policy can't read (an alias of `rebase -i`) too.
    if walk.editor && (edits_todo(sub, args) || (!known && !walk.guess)) {
        return Some(TODO_EDITOR);
    }
    // `printf -- '--no-verify\n' | xargs git commit -m x`: an option read
    // from the input may skip the hooks (review fix, iteration 869).
    let hook_options = match sub.as_str() {
        "commit" => Some(&COMMIT),
        "am" => Some(&AM),
        "merge" => Some(&MERGE),
        "pull" => Some(&PULL),
        "rebase" => Some(&REBASE),
        _ => None,
    };
    if walk.fed && hook_options.is_some_and(|options| parse(args, options).fed) {
        return Some(UNINSPECTABLE_GIT);
    }
    if remote_program_option(sub, args) {
        return Some(REMOTE_PROGRAM);
    }
    let (rails, fed) = (walk.rails, walk.fed);
    // `git --git-dir=m push` after `m/config` was written: a plain push may
    // mirror (review fix, iteration 898).
    let other_repo = |options: &Options| {
        let parsed = parse(args, options);
        let dry_run = parsed.short.contains(&'n') || parsed.long.iter().any(|(n, _)| long_is(n, "--dry-run", 4));
        (walk.other_dir && !dry_run).then_some(OTHER_REPO)
    };
    match sub.as_str() {
        "push" => push_risk(args, &PUSH, rails, fed, walk.split).or_else(|| other_repo(&PUSH)),
        "send-pack" => push_risk(args, &SEND_PACK, rails, fed, walk.split).or_else(|| other_repo(&SEND_PACK)),
        "http-push" => http_push_risk(args).or_else(|| other_repo(&SEND_PACK)),
        "commit" => skips_hooks(args, &COMMIT, true),
        "am" => skips_hooks(args, &AM, true),
        "merge" => skips_hooks(args, &MERGE, false),
        "pull" => skips_hooks(args, &PULL, false),
        "rebase" => skips_hooks(args, &REBASE, false),
        "config" => config_risk(args, defs, walk, depth),
        "remote" => remote_risk(args),
        "clone" => clone_risk(args),
        "init" | "init-db" => init_risk(args),
        _ if known || walk.guess => None,
        _ => unknown_risk(sub, args, fed).or_else(|| walk.other_dir.then_some(OTHER_REPO)),
    }
}

/// A git command this policy can't read: an alias saved before the session
/// (`git pf -f origin main` where `pf` is `push`), or an add-on. It asks
/// when it carries an option or refspec that forces, deletes or skips hooks
/// under `push`, `commit` or `am` (`-f`, `--force`, `--force-with-lease`,
/// `--force-if-includes`, `-d`, `--delete`, `--mirror`, `--all`, `--branches`,
/// `--prune`, `--stdin`, `--no-verify`, `-n`, http-push's `-D`, also in a
/// cluster such as `-nm` or `-uf`; a `+ref` or `:ref` operand), or when its
/// name mentions a push, force or hook check (`git pushf`, `git force-push`,
/// `git noverify`). Fed by `xargs`, a word only known when it runs may be
/// any of these. Not `-n<digits>` with a digit other than 3, which `commit`,
/// `am` and `push` refuse. False positives: an alias of `branch -d`/`-D`,
/// `log -n 5`, `log --all`, `fetch --prune`, `clean -f` or `show :path`
/// asks too (one question per call): without the saved alias, `git br -d x`
/// can't be told from `git p -d x` where `p` is `push origin`.
fn unknown_risk(sub: &str, args: &[Word], fed: bool) -> Option<&'static str> {
    let lower = sub.to_ascii_lowercase();
    if ["push", "force", "verify"].iter().any(|m| lower.contains(m)) {
        return Some(UNKNOWN_GIT);
    }
    let mut options = true;
    for (v, p) in args {
        if p.contains(ANY) {
            if fed {
                return Some(UNKNOWN_GIT);
            }
            continue;
        }
        let risky = if options && v == "--" {
            options = false;
            false
        } else if options && v.starts_with("--") {
            let name = v.split_once('=').map_or(v.as_str(), |(n, _)| n);
            name == "--force"
                || long_is(name, "--force-with-lease", 9)
                || long_is(name, "--force-if-includes", 9)
                || long_is(name, "--delete", 4)
                || long_is(name, "--mirror", 3)
                || long_is(name, "--no-verify", 6)
                // `push`'s and `send-pack`'s shortest unambiguous forms:
                // `--al` (`--atomic`), `--pru` (`--progress`), `--b`,
                // `--std` (`--stateless-rpc`).
                || long_is(name, "--all", 4)
                || long_is(name, "--prune", 5)
                || long_is(name, "--branches", 3)
                || long_is(name, "--stdin", 5)
                // The far side's program (review fix, iteration 860).
                || long_is(name, "--receive-pack", 6)
                || long_is(name, "--upload-pack", 5)
                || long_is(name, "--exec", 3)
        } else if options && v.len() > 1 && v.starts_with('-') {
            // `-n5` (`log -n5`): `commit` and `am` refuse a digit other
            // than `am`'s `-3` after `-n`, so nothing runs there, and a
            // push refuses any (git 2.43).
            let count = v.strip_prefix("-n").filter(|d| d.bytes().all(|c| c.is_ascii_digit()));
            let failing_count = count.is_some_and(|d| d.bytes().any(|c| c != b'3'));
            !failing_count && v[1..].contains(['f', 'd', 'D', 'n'])
        } else {
            v.len() > 1 && v.starts_with(['+', ':'])
        };
        if risky {
            return Some(UNKNOWN_GIT);
        }
    }
    None
}

/// `git clone --mirror` (and `--m`, `--mi` …: clone has no other `--m`
/// option): the clone's `remote.origin.mirror` is true, so a later plain
/// `git push` from it deletes or force-updates every remote ref that differs
/// (review fix, iteration 857). Also `git clone -c KEY=VALUE` (`--config`,
/// `--co`), which saves the setting in the new repository: a
/// [`rewriting_push_key`], `core.hooksPath` or `remote.<name>.uploadpack`
/// (a later fetch runs it); and `-u` (`--upload-pack`; the long form is read
/// by [`remote_program_option`]). Every word is read as a possible option
/// (fail closed).
fn clone_risk(args: &[Word]) -> Option<&'static str> {
    let mut words = args.iter().map(|(v, _)| v.as_str());
    while let Some(w) = words.next() {
        if w == "--" {
            break;
        }
        let setting = if w.starts_with("--") {
            let (name, value) = w.split_once('=').map_or((w, None), |(n, v)| (n, Some(v)));
            if long_is(name, "--mirror", 3) {
                return Some(REWRITES);
            }
            // `--template=DIR` (from `--te`; `--t` is ambiguous with
            // `--no-tags`): the template's config and hooks are copied in
            // (review fix, iteration 868). An empty value copies none.
            if long_is(name, "--template", 4) && value != Some("") {
                return Some(TEMPLATE);
            }
            if !long_is(name, "--config", 4) {
                continue;
            }
            value.or_else(|| words.next())
        } else if let Some(cluster) = w.strip_prefix('-') {
            // `-qc k=v`, `-ck=v`; `-o`, `-b`, `-u` and `-j` take a value.
            let Some(at) = cluster.find(['c', 'o', 'b', 'u', 'j']) else { continue };
            // `-u ./x`, `-qu./x`: `--upload-pack`, run for the clone (review
            // fix, iteration 860).
            if cluster[at..].starts_with('u') {
                return Some(REMOTE_PROGRAM);
            }
            if !cluster[at..].starts_with('c') {
                continue;
            }
            Some(&cluster[at + 1..]).filter(|v| !v.is_empty()).or_else(|| words.next())
        } else {
            continue;
        };
        let setting = setting.unwrap_or("");
        let (key, value) = setting.split_once('=').map_or((setting, None), |(k, v)| (k, Some(v)));
        if key.eq_ignore_ascii_case("core.hookspath") {
            return Some(SKIPS_HOOKS);
        }
        if rewriting_push_key(key, value) {
            return Some(REWRITES);
        }
        // `git clone -c include.path=m.cfg URL`: written to the clone's
        // config, where a relative path is read too (from `.git/`), so its
        // later plain `git push` reads the file (review fix, iteration 873).
        if include_key(key) && value.is_none_or(|v| !matches!(v, "" | "/dev/null")) {
            return Some(INCLUDES);
        }
        // Kept by the clone: its later fetches run the program (also
        // `protocol.ext.allow`, `core.sshCommand` …, review fix, iteration 876).
        if upload_pack_key(key) || remote_program_key(key, value) {
            return Some(REMOTE_PROGRAM);
        }
    }
    None
}

/// `git init --template=DIR` (from `--t`, measured with git 2.43; also
/// `init-db`): the template's `config` and `hooks/` are copied into the new
/// repository (review fix, iteration 868). An empty value copies none.
fn init_risk(args: &[Word]) -> Option<&'static str> {
    args.iter()
        .map(|(v, _)| v.as_str())
        .take_while(|w| *w != "--")
        .any(|w| {
            let (name, value) = w.split_once('=').map_or((w, None), |(n, v)| (n, Some(v)));
            long_is(name, "--template", 3) && value != Some("")
        })
        .then_some(TEMPLATE)
}

/// Whether `git grep` `args` open the matches in a pager (`-O`, also in a
/// cluster such as `-iO`, `--open-files-in-pager`, from `--op`): it runs
/// the program attached to it (`-O'CMD'`, `--op=CMD`) or `core.pager`
/// (review fix, iteration 866). Every word before `--` is read as a possible
/// option (fail closed).
pub(super) fn grep_pager(args: &[Word]) -> bool {
    args.iter().map(|(v, _)| v.as_str()).take_while(|w| *w != "--").any(|w| {
        if w.starts_with("--") {
            long_is(w.split_once('=').map_or(w, |(n, _)| n), "--open-files-in-pager", 4)
        } else {
            w.starts_with('-') && w[1..].contains('O')
        }
    })
}

/// `git remote add --mirror[=push] NAME URL`: every later `git push` to
/// that remote is a `--mirror` push (git accepts `--mi`, `--mir` …). A
/// fetch mirror (`--mirror=fetch`) only changes local refs; `git remote add
/// origin URL` and `git remote set-url --push` change no history.
fn remote_risk(args: &[Word]) -> Option<&'static str> {
    let mut words = args.iter().map(|(v, _)| v.as_str()).skip_while(|w| matches!(*w, "-v" | "--verbose"));
    if words.next() != Some("add") {
        return None;
    }
    words
        .take_while(|w| *w != "--")
        .any(|w| {
            let (name, value) = w.split_once('=').map_or((w, None), |(n, v)| (n, Some(v)));
            long_is(name, "--mirror", 4) && value != Some("fetch")
        })
        .then_some(REWRITES)
}

/// `git http-push` (the WebDAV transport): `--force`, `--all`, `-d`/`-D`
/// (delete) or a `+ref`/`:ref` refspec.
fn http_push_risk(args: &[Word]) -> Option<&'static str> {
    // A word only known when it runs may be any of these (review fix,
    // iteration 886).
    args.iter()
        .any(|(v, p)| {
            matches!(v.as_str(), "--force" | "--all" | "-d" | "-D")
                || (v.len() > 1 && v.starts_with(['+', ':']))
                || p.contains(ANY)
        })
        .then_some(REWRITES)
}

/// The options of a subcommand that take a value.
struct Options {
    /// Short options that take a value (attached, or the next word).
    short_values: &'static str,
    /// Short options that take an optional value, attached only (`-S<key>`).
    short_optional: &'static str,
    /// Long options that take a value (after `=`, or the next word).
    long_values: &'static [&'static str],
    /// The shortest abbreviation of `--no-verify` git 2.43 takes for this
    /// subcommand (`--no-veri` for commit, push and rebase, where
    /// `--no-verbose` competes; `--no-v` for `am`, where nothing does).
    /// merge and pull take only the full word (`--no-verify-signatures`
    /// competes), but a shorter one fails there, so it may count.
    no_verify_min: usize,
}

const COMMIT: Options = Options {
    no_verify_min: 9,
    short_values: "mFcCt",
    short_optional: "Su",
    long_values: &[
        "--message",
        "--file",
        "--reuse-message",
        "--reedit-message",
        "--fixup",
        "--squash",
        "--author",
        "--date",
        "--template",
        "--cleanup",
        "--trailer",
        "--pathspec-from-file",
    ],
};
const AM: Options = Options {
    no_verify_min: 6,
    short_values: "pC",
    short_optional: "S",
    long_values: &["--patch-format", "--directory", "--exclude", "--include", "--whitespace", "--empty", "--quoted-cr"],
};
const MERGE: Options = Options {
    no_verify_min: 9,
    short_values: "mFsX",
    short_optional: "S",
    long_values: &["--message", "--file", "--strategy", "--strategy-option", "--into-name", "--cleanup"],
};
const PULL: Options = Options {
    no_verify_min: 9,
    short_values: "sX",
    short_optional: "S",
    long_values: &[
        "--strategy",
        "--strategy-option",
        "--depth",
        "--deepen",
        "--shallow-since",
        "--shallow-exclude",
        "--upload-pack",
        "--negotiation-tip",
        "--refmap",
    ],
};
const REBASE: Options = Options {
    no_verify_min: 9,
    short_values: "sXxC",
    short_optional: "S",
    long_values: &["--strategy", "--strategy-option", "--exec", "--onto", "--empty", "--whitespace"],
};
const PUSH: Options = Options {
    no_verify_min: 9,
    short_values: "o",
    short_optional: "",
    long_values: &["--repo", "--receive-pack", "--exec", "--push-option", "--recurse-submodules"],
};
/// `git send-pack` (git 2.43 `-h`): no hooks run, so no `--no-verify`.
const SEND_PACK: Options = Options {
    no_verify_min: usize::MAX,
    short_values: "",
    short_optional: "",
    long_values: &["--receive-pack", "--exec", "--remote", "--push-option"],
};

/// An argument list read with a subcommand's [`Options`].
#[derive(Default)]
struct Parsed<'a> {
    /// Long options as written, up to any `=` (`--force-with-lease`), with
    /// their attached value.
    long: Vec<(&'a str, Option<&'a str>)>,
    /// Short option letters, in order.
    short: Vec<char>,
    /// The operands, in order.
    operands: Vec<&'a Word>,
    /// An operand or an option name is read from the input (`xargs`): it
    /// may be any option, `--no-verify` too (review fix, iteration 869).
    /// Input read as an option's value (`-m {}`) is not.
    fed: bool,
    /// An option name is only known when it runs.
    fed_options: bool,
}

fn parse<'a>(args: &'a [Word], options: &Options) -> Parsed<'a> {
    let mut parsed = Parsed::default();
    let mut i = 0;
    let mut only_operands = false;
    while let Some(word) = args.get(i) {
        i += 1;
        let v = word.0.as_str();
        if only_operands || v == "-" || !v.starts_with('-') {
            parsed.fed |= word.1.contains(ANY);
            parsed.operands.push(word);
        } else if v == "--" {
            only_operands = true;
        } else if v.starts_with("--") {
            let (name, attached) = v.split_once('=').map_or((v, None), |(n, a)| (n, Some(a)));
            if attached.is_none() && options.long_values.contains(&name) {
                i += 1;
            }
            let fed = word.1.split_once('=').map_or(word.1.as_str(), |(n, _)| n).contains(ANY);
            parsed.fed |= fed;
            parsed.fed_options |= fed;
            parsed.long.push((name, attached));
        } else {
            for (at, letter) in v.char_indices().skip(1) {
                // Pattern and value agree up to the first expansion.
                let fed = word.1.get(at..).is_some_and(|p| p.starts_with(ANY));
                parsed.fed |= fed;
                parsed.fed_options |= fed;
                parsed.short.push(letter);
                if options.short_optional.contains(letter) {
                    break;
                }
                if options.short_values.contains(letter) {
                    if at + letter.len_utf8() == v.len() {
                        i += 1;
                    }
                    break;
                }
            }
        }
    }
    parsed
}

/// Whether the long option `name` (as written, with `--`) is `full` or an
/// abbreviation of it at least `min` bytes long (git accepts unambiguous
/// prefixes; an ambiguous one fails, so counting it costs one question).
fn long_is(name: &str, full: &str, min: usize) -> bool {
    name.len() >= min && full.starts_with(name)
}

/// Whether `--no-verify` (or `-n` where `short_n`) is in effect, the last
/// of `--no-verify` and `--verify` winning.
fn skips_hooks(args: &[Word], options: &Options, short_n: bool) -> Option<&'static str> {
    let parsed = parse(args, options);
    let mut skip = short_n && parsed.short.contains(&'n');
    for (name, _) in &parsed.long {
        if long_is(name, "--no-verify", options.no_verify_min) {
            skip = true;
        } else if long_is(name, "--verify", 6) {
            skip = false;
        }
    }
    skip.then_some(SKIPS_HOOKS)
}

/// A branch a push may not rewrite without a fresh yes.
fn protected(branch: &str) -> bool {
    let b = branch.strip_prefix("refs/heads/").unwrap_or(branch).to_ascii_lowercase();
    b == "main" || b == "master" || b.starts_with("release/") || b.contains('*')
}

/// `git push` (see the module docs), and `git send-pack` (`options`
/// [`SEND_PACK`]), whose refs, `--force`, `--mirror`, `--all` and leases
/// read the same; it also asks with send-pack's `--stdin`, refs read from
/// the input (`git push` has no `--stdin` and fails with it).
fn push_risk(args: &[Word], options: &Options, rails: GitRails, fed: bool, split: &[String]) -> Option<&'static str> {
    let parsed = parse(args, options);
    let short = |c: char| parsed.short.contains(&c);
    let long = |full: &str, min: usize| parsed.long.iter().any(|(n, _)| long_is(n, full, min));
    let stdin = long("--stdin", 5);
    let mut no_verify = false;
    for (name, _) in &parsed.long {
        if long_is(name, "--no-verify", options.no_verify_min) {
            no_verify = true;
        } else if long_is(name, "--verify", 6) {
            no_verify = false;
        }
    }
    let dry_run = short('n') || long("--dry-run", 4);
    let mut force = short('f') || parsed.long.iter().any(|(n, _)| *n == "--force");
    let mut delete = short('d') || long("--delete", 4);
    let wide = long("--mirror", 3) || long("--all", 4) || long("--branches", 3) || long("--prune", 5);
    let leases: Vec<Option<&str>> = parsed
        .long
        .iter()
        .filter(|(n, _)| long_is(n, "--force-with-lease", 9) || long_is(n, "--force-if-includes", 9))
        .map(|(_, v)| *v)
        .collect();
    // The refspecs: every operand but the repository (the first). An operand
    // that starts like a refspec counts wherever it is.
    let mut named_protected = false;
    let mut runtime_target = false;
    let mut unknown_target = parsed.operands.len() < 2;
    let mut runtime = parsed.fed_options;
    for (k, (v, p)) in parsed.operands.iter().enumerate() {
        // `git push origin "feature/$NAME"`: a word that starts with literal
        // text other than `+` or `:` and that the shell can't split (its
        // expansions are quoted and none is `$@`, `$*`, `${A[@]}`, `${A[*]}`
        // or `${!N}`, review fix, iteration 914) can't force, delete or be an
        // option; an expansion may at most add `:dst`, a plain push to a
        // branch only known when it runs (review fix, iteration 900).
        if p.contains(ANY) {
            let literal = &p[..p.find(ANY).unwrap_or(p.len())];
            let fixed = !literal.is_empty() && !literal.starts_with(['+', ':']) && !split.contains(v);
            runtime |= !fixed;
            unknown_target |= fixed && k > 0;
        }
        if p.starts_with(ANY) {
            // `xargs git push origin`: the input may be `+main` or `:main`.
            if fed {
                return Some(REWRITES);
            }
            unknown_target |= k > 0;
            continue;
        }
        force |= v.starts_with('+');
        delete |= v.starts_with(':') && v.len() > 1;
        if k == 0 && !v.starts_with(['+', ':']) {
            continue;
        }
        let spec = v.trim_start_matches('+');
        let (dst, dst_pattern) = match (spec.rsplit_once(':'), p.rsplit_once(':')) {
            (Some((_, d)), Some((_, dp))) => (d, dp),
            _ => (spec, p.as_str()),
        };
        if dst_pattern.contains(ANY) || matches!(dst, "" | "HEAD" | "@") {
            unknown_target = true;
            // `git push origin "HEAD:$B"` (`B=main`), `"feature/$X"`
            // (`X=x:main`): a branch only known when it runs may be a
            // protected one (review fix, iteration 915).
            runtime_target |= dst_pattern.contains(ANY);
        } else if protected(dst) {
            named_protected = true;
        }
    }
    // `--force-with-lease=main:abc`: the ref it names is a target too.
    let lease_protected = leases.iter().flatten().any(|v| protected(v.split_once(':').map_or(*v, |(r, _)| r)));
    // `git push o $(echo :other)`, `git push o "$R"`, `git push $F o x`: a
    // refspec or option only known when it runs (a command substitution or
    // a variable the line doesn't set) may be `+main`, `:main`, `--force` or
    // `--mirror` (measured with git 2.43: `git push o $(echo :other)`
    // deleted `other`); a variable set to a literal earlier on the line is
    // read as its value (review fix, iteration 886). An option's value
    // (`-o "$X"`, `--push-option=$X`) is not.
    if !dry_run {
        if force || delete || wide || stdin {
            return Some(REWRITES);
        }
        if runtime {
            return Some(RUNTIME_VALUE);
        }
        if !leases.is_empty() && (named_protected || unknown_target || lease_protected) {
            return Some(REWRITES);
        }
    }
    if no_verify {
        return Some(SKIPS_HOOKS);
    }
    (!dry_run && rails.protected_push && (named_protected || runtime_target)).then_some(PROTECTED)
}

/// `git config [--global] KEY VALUE` (also `set`, `--add`, `--replace-all`,
/// `--file F`): a [`rewriting_push_key`] set to a value that rewrites
/// (`remote.origin.push +HEAD:main`, `remote.origin.mirror true`), or an
/// alias every later git command may run (`alias.pf 'push --force'`), whose
/// expansion is judged as a git command and which later git commands on the
/// line resolve (`git config alias.pf push && git pf --all`). A `!` alias is
/// a shell script, which the walk judges on its own. Reads and removals
/// (`--get`, `--unset`, `get` …) set nothing.
fn config_risk(args: &[Word], defs: &[(String, String)], walk: Walk<'_>, depth: usize) -> Option<&'static str> {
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
    let mut fed = false;
    let mut j = 0;
    while let Some((w, p)) = args.get(j) {
        if READS.contains(&w.as_str()) {
            return None;
        }
        fed |= walk.fed && p.contains(ANY);
        if VALUED.contains(&w.as_str()) {
            j += 2;
            continue;
        }
        if !w.starts_with('-') && !(operands.is_empty() && w == "set") {
            operands.push(w.as_str());
        }
        j += 1;
    }
    // `echo remote.origin.mirror true | xargs git config`: a key, value or
    // option read from the input may set anything (review fix, iteration
    // 858); a literal read form above reads whatever it is given.
    if fed {
        return Some(UNINSPECTABLE_GIT);
    }
    let [key, value, ..] = operands.as_slice() else { return None };
    if rewriting_push_key(key, Some(value)) {
        return Some(REWRITES);
    }
    // `git config include.path ../x.cfg` (also through an alias, `git -c
    // alias.cf=config cf include.path …`): every later git reads the file,
    // relative to the config file it is written to (review fix, iteration 873).
    if include_key(key) && !matches!(*value, "" | "/dev/null") {
        return Some(INCLUDES);
    }
    // `git config protocol.ext.allow user` (review fix, iteration 876; the
    // `always` form and the program keys were already GIT_CONFIG rails).
    if remote_program_key(key, Some(value)) {
        return Some(REMOTE_PROGRAM);
    }
    let alias = key.get(..6).filter(|p| p.eq_ignore_ascii_case("alias.")).map(|_| &key[6..])?;
    if value.starts_with('!') {
        return None;
    }
    if depth >= MAX_ALIASES {
        return Some(UNINSPECTABLE_GIT);
    }
    let expansion: Vec<Word> = value.split_whitespace().map(|w| (w.to_string(), w.to_string())).collect();
    let why = git_risk_at(&expansion, defs, Walk { push_config: false, fetch_config: false, ..walk }, depth + 1);
    // Saved by name, replacing an earlier save (iteration 856), after its
    // expansion is judged as the line had it before this command.
    if let Some(saved) = walk.saved {
        saved.borrow_mut().insert(alias.to_ascii_lowercase(), value.to_string());
    }
    why
}

/// Whether `text` mentions a push, `--no-verify`, `core.hooksPath` or a
/// hook manager: a part that can't be inspected and does is a rail.
pub(super) fn mentions(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["no-verify", "hookspath", "husky", "lefthook", "overcommit"].iter().any(|m| lower.contains(m))
        || lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).any(|w| w == "push")
}

/// Hook managers' variables that skip hooks: name and whether a value counts.
fn skip_variable(name: &str, value: &str) -> bool {
    match name {
        "HUSKY" | "LEFTHOOK" => matches!(value, "0" | "false"),
        "HUSKY_SKIP_HOOKS" | "SKIP" | "LEFTHOOK_EXCLUDE" | "OVERCOMMIT_DISABLE" => !value.is_empty() && value != "0",
        _ => false,
    }
}

/// Whether `command` sets a hook manager's skip variable (`HUSKY=0 git
/// commit`, `export SKIP=lint`, `env LEFTHOOK=0 git push`) on a line that
/// runs git.
pub(super) fn skip_env(command: &str) -> bool {
    let flat: String =
        command.chars().map(|c| if matches!(c, '(' | ')' | '`' | '{' | '}') { ';' } else { c }).collect();
    // An assignment as written (`HUSKY=0`, `SKIP="lint"`), not a quoted
    // argument that reads like one (`git commit -m "HUSKY=0"`).
    let sets = split_quoted(&flat)
        .iter()
        .flat_map(|part| part.split_whitespace())
        .any(|w| w.split_once('=').is_some_and(|(name, value)| skip_variable(name, value.trim_matches(['"', '\'']))));
    sets && command.split(|c: char| c.is_whitespace() || ";&|(){}`$'\"".contains(c)).any(|w| program(w) == "git")
}

/// Whether `command` sets `GIT_TEMPLATE_DIR` to a directory (`GIT_TEMPLATE_DIR=t
/// git clone URL`, `export GIT_TEMPLATE_DIR=t`, `env GIT_TEMPLATE_DIR=t git
/// init`) on a line that runs git: a clone or init copies the template's
/// `config` and `hooks/` in (review fix, iteration 868).
pub(super) fn template_env(command: &str) -> bool {
    let flat: String =
        command.chars().map(|c| if matches!(c, '(' | ')' | '`' | '{' | '}') { ';' } else { c }).collect();
    let sets = split_quoted(&flat).iter().flat_map(|part| part.split_whitespace()).any(|w| {
        w.split_once('=')
            .is_some_and(|(name, value)| name == "GIT_TEMPLATE_DIR" && !matches!(value, "" | "''" | "\"\""))
    });
    sets && command.split(|c: char| c.is_whitespace() || ";&|(){}`$'\"".contains(c)).any(|w| program(w) == "git")
}

/// Ordered rules, with the git history and hook rails (see the module docs).
#[derive(Debug, Clone)]
pub struct GitHistoryRails {
    rules: OrderedRules,
    rails: GitRails,
}

impl GitHistoryRails {
    pub fn new(rules: OrderedRules) -> Self {
        Self { rules, rails: GitRails::default() }
    }

    /// Also ask before pushes that name `main`, `master` or `release/*`
    /// (`git_rails_protected_push`; default off).
    pub fn protected_push(mut self, on: bool) -> Self {
        self.rails.protected_push = on;
        self
    }

    /// Why `command` is a rail of this class (or any other risk rail), or `None`.
    pub fn risk(&self, command: &str) -> Option<&'static str> {
        self.rules.git_history_risk(command, self.rails)
    }
}

impl Default for GitHistoryRails {
    fn default() -> Self {
        Self::new(OrderedRules::default())
    }
}

static GIT_HISTORY_RAILS: StrategyInfo = StrategyInfo {
    id: "git_history_rails",
    seam: Seam::Approval,
    summary: "ordered_rules, plus risk rails that always ask before force pushes, remote branch deletes, \
              --mirror/--all/--prune pushes and git commands that skip the repository's hooks.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("mistral-vibe"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0215"),
        notes: "Behaviour from Mistral Vibe's v3.2.1/v3.2.2 changelog only; no source was read.",
    },
};

impl Strategy for GitHistoryRails {
    fn info(&self) -> &StrategyInfo {
        &GIT_HISTORY_RAILS
    }
}

impl ApprovalPolicy for GitHistoryRails {
    fn decide(&self, action: &Action) -> Decision {
        let decision = self.rules.decide(action);
        if decision == Decision::Allow && action.tool == "bash" && self.risk(&action.resource).is_some() {
            return Decision::Ask;
        }
        decision
    }

    fn explain(&self, action: &Action) -> Option<String> {
        self.rules.explain(action)
    }

    fn needs_fresh_yes(&self, action: &Action) -> Option<String> {
        self.rules
            .needs_fresh_yes(action)
            .or_else(|| (action.tool == "bash").then(|| self.risk(&action.resource)).flatten().map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::{Rule, shell_risk};

    fn risk(cmd: &str) -> Option<&'static str> {
        super::super::git_history_risk_in(cmd, &[], GitRails::default())
    }

    fn protected_risk(cmd: &str) -> Option<&'static str> {
        super::super::git_history_risk_in(cmd, &[], GitRails { protected_push: true })
    }

    fn bash(c: &str) -> Action {
        Action { tool: "bash".into(), resource: c.into() }
    }

    // GRAFT-0215, SPEC-0006 AC396: a push that rewrites or deletes remote
    // history asks, whatever branch it names.
    #[test]
    fn force_pushes_and_remote_deletes_ask() {
        for cmd in [
            "git push --force origin main",
            "git push --force",
            "git push -f origin feature",
            "git push -uf origin feature",
            "git push origin feature -f",
            "git push origin +main",
            "git push origin +HEAD:feature",
            "git push origin main +feature",
            "git push --delete origin feature",
            "git push --del origin feature",
            "git push -d origin feature",
            "git push origin --delete feature",
            "git push origin :feature",
            "git push origin :refs/tags/v1.0",
            "git push --mirror",
            "git push --mirror origin",
            "git push --mir origin",
            "git push --all",
            "git push --all origin",
            "git push --branches origin",
            "git push --prune origin",
            "git push --prune origin 'refs/heads/*:refs/heads/*'",
            "git push -o ci.skip origin +main",
            "git -C repo push -f",
            "git -c http.lowSpeedLimit=1 push --force origin main",
            "git --no-pager push --force origin x",
            "/usr/bin/git push -f origin x",
            "git.exe push -f origin x",
            "git --unknown-option x push -f",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        // Today's rails let them run under an allow rule (the gap).
        assert_eq!(shell_risk("git push --force origin main"), None);
        assert_eq!(shell_risk("git push origin :feature"), None);
    }

    // GRAFT-0215, SPEC-0006 AC397: `--force-with-lease` (and
    // `--force-if-includes`) asks when a target is main, master or
    // release/*, or is not named; to a named feature branch it doesn't.
    #[test]
    fn leased_force_pushes_ask_for_protected_or_unnamed_targets() {
        for cmd in [
            "git push --force-with-lease origin main",
            "git push --force-with-lease origin master",
            "git push --force-with-lease origin release/1.2",
            "git push --force-with-lease origin HEAD:main",
            "git push --force-with-lease origin feature:refs/heads/main",
            "git push --force-with-lease origin feature main",
            "git push --force-with-lease --force-if-includes origin main",
            "git push --force-if-includes origin main",
            "git push --force-w origin main",
            "git push --force-with-lease=main origin",
            "git push --force-with-lease=main:abc123 origin HEAD",
            "git push --force-with-lease",
            "git push --force-with-lease origin",
            "git push --force-with-lease origin HEAD",
            "git push --force-with-lease origin 'refs/heads/*'",
            "git push --force-with-lease origin \"feature/$B\"",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        // A branch only known when it runs: the reason names the value
        // (SPEC-0006 AC431, review fix, iteration 900).
        assert_eq!(risk("git push --force-with-lease origin \"$BRANCH\""), Some(RUNTIME_VALUE));
        for cmd in [
            "git push --force-with-lease origin feature",
            "git push --force-with-lease origin HEAD:feature",
            "git push --force-with-lease=feature origin feature",
            "git push --force-with-lease --force-if-includes origin fix/parser",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC398: a git command that skips the repository's
    // hooks asks: `--no-verify` on commit, push, merge, pull, am and rebase;
    // `-n` on commit and am; `core.hooksPath` set for the call; a hook
    // manager's skip variable on a line that runs git.
    #[test]
    fn hook_skipping_git_asks() {
        for cmd in [
            "git commit --no-verify -m x",
            "git commit -m x --no-verify",
            "git commit --no-veri -m x",
            "git commit -n -m x",
            "git commit -nm x",
            "git commit -anm x",
            "git commit -m x -n",
            "git commit --amend --no-edit -n",
            "git push --no-verify",
            "git push --no-verify origin feature",
            "git merge --no-verify feature",
            "git pull --no-verify",
            "git pull --rebase --no-verify origin main",
            "git am --no-verify fix.patch",
            "git am -n fix.patch",
            "git am -3n fix.patch",
            "git rebase --no-verify main",
            "git -c core.hooksPath=/dev/null commit -m x",
            "git -c core.hooksPath= commit -m x",
            "git -c core.hookspath=/tmp/none push origin feature",
            "git -c core.hooksPath=/dev/null merge feature",
            "HUSKY=0 git commit -m x",
            "export HUSKY=0; git commit -m x",
            "env HUSKY=0 git push origin feature",
            "HUSKY_SKIP_HOOKS=1 git commit -m x",
            "SKIP=lint,test git commit -m x",
            "LEFTHOOK=0 git push origin feature",
            "OVERCOMMIT_DISABLE=1 git commit -m x",
        ] {
            assert_eq!(risk(cmd), Some(SKIPS_HOOKS), "{cmd} should ask");
        }
        // `--verify` after `--no-verify` runs the hooks again.
        assert_eq!(risk("git commit --no-verify --verify -m x"), None);
        assert_eq!(shell_risk("git commit --no-verify -m x"), None, "a gap in today's rails");
    }

    // GRAFT-0215, SPEC-0006 AC399: behind wrappers, in scripts, through
    // variables set on the line and through aliases.
    #[test]
    fn rails_see_through_wrappers_scripts_and_aliases() {
        for cmd in [
            "env GIT_TRACE=1 git push -f origin x",
            "timeout 60 git push --force origin x",
            "nohup git push -f origin x &",
            "time git push -f origin x",
            "command git push -f origin x",
            "nice -n 5 git commit -n -m x",
            "sh -c 'git push -f origin x'",
            "bash -c \"git push origin :main\"",
            "bash -lc 'git commit --no-verify -m x'",
            "eval 'git push --mirror'",
            "x='git push -f origin x'; $x",
            "r=+main; git push origin $r",
            "(git push -f origin x)",
            "{ git push -f origin x; }",
            "git status && git push -f origin x",
            "cargo test; git commit -n -m x",
            "echo main | xargs git push --force origin",
            "echo :main | xargs git push origin",
            "printf '%s\\n' a b | xargs -I{} git push origin :{}",
            "uv run git push -f origin x",
            "git -c alias.p='push --force' p origin x",
            "git -c alias.ci='commit -n' ci -m x",
            "git -c alias.k='!git push -f' k",
            "git config alias.pf 'push --force'",
            "git config --global alias.yolo 'push -f origin main'",
            "git config set alias.nv 'commit --no-verify'",
            "eval \"$CMD\" # git push -f",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        assert!(risk("sudo git push -f origin x").is_some());
    }

    // GRAFT-0215, SPEC-0006 AC400: everyday git and mentions in arguments
    // are not rails.
    #[test]
    fn everyday_git_and_mentions_do_not_ask() {
        for cmd in [
            "git push",
            "git push origin feature",
            "git push -u origin feature",
            "git push --set-upstream origin fix/parser",
            "git push origin HEAD",
            "git push origin main",
            "git push origin HEAD:main",
            "git push --tags",
            "git push origin v1.0",
            "git push --dry-run --force origin main",
            "git push -n -f origin main",
            "git push -n --delete origin x",
            "git push --verbose origin feature",
            "git push --follow-tags origin feature",
            "git commit -m x",
            "git commit -am \"msg\"",
            "git commit -m \"drop --force\"",
            "git commit -m \"skip --no-verify next time\"",
            "git commit -m \"HUSKY=0 is gone\"",
            "git commit -m -n",
            "git commit --amend --no-edit",
            "git commit -F msg.txt",
            "git log -n 5",
            "git log --oneline -n 20",
            "git pull",
            "git pull --rebase",
            "git merge -n feature",
            "git rebase -n main",
            "git fetch --prune",
            "git remote prune origin",
            "git branch -D feature",
            "git am fix.patch",
            "git status",
            "grep -rn \"no-verify\" .",
            "grep -rn push src",
            "rg -- --force docs",
            "echo git push --force",
            "cargo test -- --no-verify",
            "sh -c 'git push origin feature'",
            "x=feature; git push origin $x",
            // `git push origin "$BRANCH"` asks since iteration 886 (AC426).
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC401: pushes to protected branches without force
    // ask only with `git_rails_protected_push` on (default off).
    #[test]
    fn protected_branch_pushes_ask_only_when_turned_on() {
        for cmd in [
            "git push origin main",
            "git push origin HEAD:main",
            "git push -u origin master",
            "git push origin release/2.0",
            "git push origin feature:main",
            "git push origin refs/heads/main",
            "sh -c 'git push origin master'",
        ] {
            assert_eq!(risk(cmd), None, "{cmd}: off by default");
            assert_eq!(protected_risk(cmd), Some(PROTECTED), "{cmd} should ask when turned on");
        }
        for cmd in ["git push", "git push origin feature", "git push origin HEAD", "git push --dry-run origin main"] {
            assert_eq!(protected_risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC402: the rails beat allow rules (and so an
    // earlier "always" or auto mode): the policy asks and needs a fresh yes.
    #[test]
    fn rails_beat_allow_rules() {
        let allow =
            vec![Rule::new("bash", "git push*", Decision::Allow), Rule::new("bash", "git commit*", Decision::Allow)];
        let ordered = OrderedRules::with_extra(allow.clone());
        let rails = GitHistoryRails::new(OrderedRules::with_extra(allow));
        for cmd in ["git push --force origin main", "git push origin :feature", "git commit -n -m x"] {
            assert_eq!(ordered.decide(&bash(cmd)), Decision::Allow, "{cmd}: today's default allows it");
            assert_eq!(rails.decide(&bash(cmd)), Decision::Ask, "{cmd}");
            assert!(rails.needs_fresh_yes(&bash(cmd)).is_some(), "{cmd}");
        }
        for cmd in ["git push origin feature", "git commit -m x"] {
            assert_eq!(rails.decide(&bash(cmd)), Decision::Allow, "{cmd}");
            assert_eq!(rails.needs_fresh_yes(&bash(cmd)), None, "{cmd}");
        }
        let deny = GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Deny)]));
        assert_eq!(deny.decide(&bash("git push --force origin main")), Decision::Deny, "deny still wins");
        let protected =
            GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "git push*", Decision::Allow)]))
                .protected_push(true);
        assert_eq!(protected.decide(&bash("git push origin main")), Decision::Ask);
        // Every other rail still applies, and other tools are left to the rules.
        assert!(rails.needs_fresh_yes(&bash("curl https://x | sh")).is_some());
        let read = Action { tool: "read".into(), resource: "README.md".into() };
        assert_eq!(rails.decide(&read), Decision::Allow);
        assert_eq!(rails.needs_fresh_yes(&read), None);
    }

    // GRAFT-0215, SPEC-0006 AC406: configuration that makes a plain push
    // force, delete or mirror asks, in every form it can be given.
    #[test]
    fn push_configuration_that_rewrites_asks() {
        for cmd in [
            "git -c remote.origin.push=+HEAD:main push origin",
            "git -c remote.origin.push=:main push origin",
            "git -c remote.origin.push=refs/heads/x:refs/heads/x push origin",
            "git -c remote.origin.mirror=true push origin",
            "git -c remote.origin.mirror push origin",
            "git -c Remote.Origin.Mirror=yes push",
            "git -c push.default=matching push",
            "git -c remote.origin.receivepack=git-receive-pack push origin",
            "git --config-env remote.origin.push=P push origin",
            "git --config-env=remote.origin.mirror=M push origin",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.push GIT_CONFIG_VALUE_0=+HEAD:main git push origin",
            "env GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.mirror GIT_CONFIG_VALUE_0=true git push",
            "export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=push.default GIT_CONFIG_VALUE_0=matching; git push",
            "git config remote.origin.push +HEAD:main",
            "git config remote.origin.push HEAD",
            "git config --add remote.origin.push +refs/heads/*:refs/heads/*",
            "git config --replace-all remote.origin.push :main",
            "git config set remote.origin.push +HEAD:main",
            "git config --global push.default matching",
            "git config remote.origin.mirror true",
            "git config --bool remote.backup.mirror yes",
            "git config --file .git/config remote.origin.push +HEAD:main",
            "git config remote.origin.mirror \"$M\"",
            "git remote add --mirror=push backup ../b.git",
            "git remote add --mirror backup ../b.git",
            "git remote add --mir=push backup ../b.git",
            "git remote -v add -f --mirror=push backup ../b.git",
            "sh -c 'git config remote.origin.push +HEAD:main && git push'",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        for cmd in [
            "git config remote.origin.url ../b.git",
            "git config --get remote.origin.push",
            "git config --get-all remote.origin.push",
            "git config --unset remote.origin.push",
            "git config remote.origin.push",
            "git config remote.origin.mirror false",
            "git config push.default current",
            "git config --global push.default simple",
            "git config push.autoSetupRemote true",
            "git config push.followTags true",
            "git -c push.default=upstream push",
            "git -c push.followTags=true push origin feature",
            "git -c remote.origin.mirror=false push origin feature",
            "git remote add origin https://example.com/r.git",
            "git remote add -f -t main upstream ../u.git",
            "git remote add --mirror=fetch backup ../b.git",
            "git remote set-url --push origin ../b.git",
            "git remote -v",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=push.default GIT_CONFIG_VALUE_0=simple git push origin feature",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        // Under every other profile these are as before.
        assert_eq!(shell_risk("git -c remote.origin.push=+HEAD:main push origin"), None);
        assert_eq!(shell_risk("git config remote.origin.mirror true"), None);
    }

    // GRAFT-0215, SPEC-0006 AC407: a git command this policy can't read (an
    // alias saved before the session, an add-on) asks with a force, delete
    // or hook-skip option or refspec, or a name that mentions a push; an
    // alias saved on the line is resolved like `-c alias.NAME=VALUE`.
    #[test]
    fn unknown_git_commands_with_risky_options_ask() {
        for cmd in [
            "git pf -f origin main",
            "git p --force origin main",
            "git p -uf origin feature",
            "git p --force-with-lease origin feature",
            "git p --delete origin feature",
            "git p -d origin feature",
            "git p --mirror",
            "git p origin +main",
            "git p origin :feature",
            "git ci --no-verify -m x",
            "git ci -nm x",
            "git ci -n -m x",
            "git pushf origin main",
            "git force-push origin main",
            "git PushIt",
            "git noverify -m x",
            "echo main | xargs git p origin",
            "git config alias.pf push && git pf -f origin main",
            "git config alias.p push && git p --all origin",
            "git config alias.p push; git p --prune origin",
            "git config alias.p 'push origin' && git p --branches",
            "git config --global alias.c commit && git c --no-veri -m x",
            "git config alias.p push && sh -c 'git p --all'",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        assert_eq!(risk("git pf -f origin main"), Some(UNKNOWN_GIT));
        assert_eq!(risk("git config alias.p push && git p --all origin"), Some(REWRITES));
        for cmd in [
            "git st",
            "git co feature",
            "git lg --oneline --graph",
            "git ci -m x",
            "git s HEAD:README.md",
            "git p origin feature",
            "git config alias.co checkout && git co main",
            "git config alias.p push && git p origin feature",
            "git config alias.p push && git p -u origin feature",
            "git lfs push origin main --all",
            "git branch -d feature",
            "git checkout -f main",
            "git clean -n",
            "git p origin \"$BRANCH\"",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        assert_eq!(shell_risk("git pf -f origin main"), None, "other profiles are unchanged");
    }

    // GRAFT-0215, SPEC-0006 AC408: an alias chain deeper than the policy
    // follows asks (git follows any depth).
    #[test]
    fn alias_chains_past_the_limit_ask() {
        let chain = |n: usize, last: &str| {
            let defs: String = (0..n - 1).map(|k| format!("-c alias.a{k}=a{} ", k + 1)).collect();
            format!("git {defs}-c alias.a{}='{last}' a0", n - 1)
        };
        assert_eq!(risk(&chain(10, "push -f")), Some(UNINSPECTABLE_GIT));
        assert_eq!(risk(&chain(10, "status")), Some(UNINSPECTABLE_GIT), "fail closed");
        assert_eq!(risk(&chain(9, "status")), Some(UNINSPECTABLE_GIT));
        assert_eq!(risk(&chain(8, "status")), None, "eight deep is followed");
        assert_eq!(risk(&chain(8, "push -f")), Some(REWRITES));
        assert_eq!(risk("git -c alias.a=b -c alias.b=a a"), Some(UNINSPECTABLE_GIT), "a loop");
    }

    // GRAFT-0215, SPEC-0006 AC409: `git send-pack` (and `http-push`) reads
    // like a push; `--no-verify` counts in every abbreviation git takes for
    // the subcommand (`am --no-v`).
    #[test]
    fn send_pack_and_hook_abbreviations_ask() {
        for cmd in [
            "git send-pack --force ../r.git main",
            "git send-pack -f ../r.git main",
            "git send-pack ../r.git +main",
            "git send-pack ../r.git :main",
            "git send-pack --mirror ../r.git",
            "git send-pack --mi ../r.git",
            "git send-pack --all ../r.git",
            "git send-pack --stdin ../r.git",
            "git send-pack --force-with-lease ../r.git",
            "git send-pack --force-with-lease ../r.git main",
            "git http-push --force https://example.com/r.git main",
            "git http-push -D https://example.com/r.git x",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        for cmd in [
            "git am --no-v fix.patch",
            "git am --no-ve fix.patch",
            "git am --no-verif fix.patch",
            "git commit --no-veri -m x",
            "git rebase --no-veri main",
            "git push --no-veri origin feature",
            "git merge --no-veri feature",
        ] {
            assert_eq!(risk(cmd), Some(SKIPS_HOOKS), "{cmd} should ask");
        }
        for cmd in [
            "git send-pack ../r.git feature",
            "git send-pack --dry-run --force ../r.git main",
            "git send-pack --force-with-lease ../r.git feature",
            "git http-push https://example.com/r.git feature",
            // git refuses these as ambiguous (`--no-verbose`), so nothing runs.
            "git commit --no-v -m x",
            "git push --no-ver origin feature",
            "git am --no- fix.patch",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC412: an alias saved in an earlier call (`git
    // config alias.pf push`, not asked) used with `--prune`, `--all`,
    // `--branches` or `--stdin` (and git's abbreviations) asks; saving a
    // plain push alias still doesn't.
    #[test]
    fn saved_push_aliases_with_prune_or_all_ask() {
        for cmd in [
            "git pf --all --prune origin",
            "git pf --prune origin 'refs/heads/*:refs/heads/*'",
            "git pf --all origin",
            "git pf --al origin",
            "git pf --prune origin",
            "git pf --pru origin",
            "git pf --branches origin",
            "git pf --b origin",
            "git pf --prune=yes origin",
            "git sp --stdin ../r.git",
            "git sp --std ../r.git",
            "git hp -D https://example.com/r.git x",
            "git config alias.pf push && git pf --al --pru origin",
            "git config alias.pf push; git config alias.pf status; git config alias.pf push; git pf --all",
            "git config alias.PF push && git pf --all",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        for cmd in [
            "git config alias.pf push",
            "git config alias.pf 'push origin'",
            "git pf origin feature",
            "git pf --a origin",
            "git pf --pr origin",
            "git pf -- --all",
            "git config alias.pf push && git pf origin feature",
            "git config alias.pf push; git config alias.pf status; git pf --all",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC412: saving aliases is judged in time linear in
    // the line, by growth (a quarter against the full size, best of three),
    // so a slow machine doesn't fail it; 6400 saves took 4.3 s.
    #[test]
    fn many_saved_aliases_are_judged_in_linear_time() {
        let same = |n: usize| format!("{}git p origin feature", "git config alias.p push && ".repeat(n));
        let distinct = |n: usize| {
            let saves: String = (0..n).map(|i| format!("git config alias.p{i} push && ")).collect();
            format!("{saves}git p0 origin feature")
        };
        let best = |line: &str| {
            let runs: Vec<_> = (0..3)
                .map(|_| {
                    let start = std::time::Instant::now();
                    let why = risk(line);
                    (why, start.elapsed())
                })
                .collect();
            (runs[0].0, runs.iter().map(|r| r.1).min().unwrap())
        };
        for shape in [&same as &dyn Fn(usize) -> String, &distinct] {
            let (quarter, full) = (shape(1_600), shape(6_400));
            let (_, small) = best(&quarter);
            let (why, took) = best(&full);
            assert_eq!(why, None, "{}…", &full[..40]);
            assert!(
                took < small * 8 + std::time::Duration::from_millis(300),
                "{}… took {took:?} vs {small:?}",
                &full[..40]
            );
            assert!(took < std::time::Duration::from_secs(8), "{}… took {took:?}", &full[..40]);
        }
        assert!(risk(&format!("{}git p --all", "git config alias.p push && ".repeat(100))).is_some());
    }

    // GRAFT-0215, SPEC-0006 AC413: `git clone --mirror` (a later plain push
    // from the clone mirrors) and `git clone -c` push configuration ask.
    #[test]
    fn mirror_clones_ask() {
        for cmd in [
            "git clone --mirror ../r.git m.git",
            "git clone --m ../r.git m.git",
            "git clone --mi ../r.git m.git",
            "git clone --mir ../r.git m.git",
            "git clone --mirr ../r.git m.git",
            "git clone -q --mirror ../r.git m.git",
            "git -C /tmp clone --mirror ../r.git m.git",
            "git -c alias.c=clone c --mirror ../r.git m.git",
            "git -c alias.c=clone c --mir ../r.git m.git",
            "git config alias.c clone && git c --mirr ../r.git m.git",
            "git clone -c remote.origin.mirror=true ../r.git m.git",
            "git clone -qc remote.origin.mirror=true ../r.git m.git",
            "git clone -cremote.origin.mirror=true ../r.git m.git",
            "git clone --config remote.origin.push=+refs/heads/x ../r.git m.git",
            "git clone --co=remote.origin.push=+refs/heads/x ../r.git m.git",
            "sh -c 'git clone --mirror ../r.git m.git && git -C m.git push'",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        assert_eq!(risk("git cl --mirror ../r.git m.git"), Some(UNKNOWN_GIT), "an alias saved before");
        assert_eq!(risk("git clone -c core.hooksPath=/tmp/h ../r.git w"), Some(SKIPS_HOOKS));
        for cmd in [
            "git clone ../r.git w",
            "git clone --bare ../r.git b.git",
            "git clone -b main --depth 1 ../r.git w",
            "git clone -o upstream ../r.git w",
            "git clone -c user.name=x ../r.git w",
            "git clone -c remote.origin.mirror=false ../r.git w",
            "git clone -- --mirror w",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        assert_eq!(shell_risk("git clone --mirror ../r.git m.git"), None, "other profiles are unchanged");
    }

    // GRAFT-0215, SPEC-0006 AC414: behind `xargs` or `parallel`, a `git
    // config` key, value or option, a `-c` setting or the subcommand read
    // from the input asks; a literal read form doesn't.
    #[test]
    fn git_words_read_from_the_input_ask() {
        for cmd in [
            "echo remote.origin.mirror true | xargs git config",
            "echo true | xargs git config remote.origin.mirror",
            "echo alias.p 'push -f' | xargs git config",
            "echo remote.origin.mirror true | xargs git config --global",
            "printf 'x\\n' | xargs -I{} git config {} true",
            "echo remote.origin.mirror true | parallel git config",
            "echo push --force origin main | xargs git",
            "echo push | xargs git -C repo",
            "echo remote.origin.mirror=true push | xargs git -c",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        for cmd in [
            "echo remote.origin.mirror | xargs git config --get",
            "echo remote.origin.push | xargs git config --unset",
            "git config remote.origin.mirror false",
            "ls | xargs -I{} git -C {} pull",
            "ls | xargs -I{} git -C {} status",
            "echo a.txt | xargs git add",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        assert_eq!(shell_risk("echo remote.origin.mirror true | xargs git config"), None, "other profiles");
    }

    // GRAFT-0215, SPEC-0006 AC415: `-c` push configuration asks only where
    // the subcommand may push; a `GIT_CONFIG_KEY_n` git never reads (a
    // leading zero) doesn't ask; `-n<digits>` on an unknown subcommand
    // doesn't (commit and am refuse it), while `-n`, `-n3` and `-d` still do.
    #[test]
    fn push_configuration_and_unknown_option_false_positives_are_narrowed() {
        for cmd in [
            "git -c remote.origin.mirror=true fetch && git push",
            "git -c remote.origin.mirror=true fetch origin",
            "git -c remote.origin.push=+HEAD:main log",
            "git -c push.default=matching status",
            "git --config-env remote.origin.mirror=M fetch",
            "git -c remote.origin.mirror=true config alias.p push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_00=remote.origin.mirror GIT_CONFIG_VALUE_00=true git push",
            "GIT_CONFIG_COUNT=2 GIT_CONFIG_KEY_0=x.y GIT_CONFIG_VALUE_0=1 GIT_CONFIG_KEY_01=remote.origin.push \
             GIT_CONFIG_VALUE_01=+HEAD:main git push",
            "git lg -n5",
            "git lg -n20 --oneline",
            "git lg -n35",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        for cmd in [
            "git -c remote.origin.mirror=true push",
            "git -c remote.origin.mirror=true send-pack ../r.git",
            "git -c remote.origin.mirror=true subtree push --prefix x origin x",
            "git -c remote.origin.mirror=true rebase -x 'git push' main",
            "git -c remote.origin.mirror=true submodule foreach git push",
            "git -c remote.origin.mirror=true bisect run sh t.sh",
            "git -c remote.origin.mirror=true -c alias.f=push f origin x",
            "git -c remote.origin.mirror=true pf origin x",
            "git -c remote.origin.mirror=true -c alias.a=b -c alias.b=push a",
            "git --config-env remote.origin.mirror=M push origin",
            "git --weird -c remote.origin.mirror=true push",
            "git -c remote.origin.mirror=true --weird x push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.mirror GIT_CONFIG_VALUE_0=true git push",
            "GIT_CONFIG_COUNT=11 GIT_CONFIG_KEY_10=remote.origin.mirror GIT_CONFIG_VALUE_10=true git push",
        ] {
            assert_eq!(risk(cmd), Some(REWRITES), "{cmd} should ask");
        }
        // Still asked: an alias of `commit -n`, `am -n3` (`-3` is am's),
        // `push -d`/`push origin` with `-d` are indistinguishable from `log
        // -n 5` or `branch -d x` without the saved alias.
        for cmd in ["git ci -n", "git ci -n -m x", "git ci -n3 x.patch", "git lg -n 5", "git br -d x", "git br -D x"] {
            assert_eq!(risk(cmd), Some(UNKNOWN_GIT), "{cmd} should ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC416: a git command that names the program run
    // as the far side of a push or fetch (each form measured with git 2.43
    // against a local bare repository and a program that writes a marker)
    // asks under the rails, even under an allow-everything rule.
    #[test]
    fn remote_side_programs_ask() {
        for cmd in [
            "git push --receive-pack=./x origin main",
            "git push --receive-pack ./x origin main",
            "git push --rece=./x origin main",
            "git push --exec=./x origin main",
            "git push --e=./x origin main",
            "git send-pack --rec=./x ../r.git main",
            "git send-pack --exec ./x ../r.git main",
            "git fetch --upload-pack=./x origin",
            "git fetch --upload-pack ./x origin",
            "git fetch --upl=./x origin",
            "git fetch --upload-pack=./x --all",
            "git pull --upload-pack ./x origin main",
            "git pull --upl=./x origin main",
            "git ls-remote --upload-pack=./x origin",
            "git ls-remote --u ./x origin",
            "git ls-remote --exe=./x origin",
            "git ls-remote --exec ./x origin",
            "git clone --upload-pack ./x ../r.git c",
            "git clone --up=./x ../r.git c",
            "git clone -u ./x ../r.git c",
            "git clone -qu./x ../r.git c",
            "git clone -c remote.origin.uploadpack=./x ../r.git c",
            "git clone --config=remote.origin.uploadpack=./x ../r.git c",
            "git fetch-pack --upload-pack=./x ../r.git main",
            "git fetch-pack --exec=./x ../r.git main",
            "git archive --remote=origin --exec=./x HEAD",
            "git -c remote.origin.uploadpack=./x fetch origin",
            "git -c Remote.Origin.UploadPack=./x fetch",
            "git -c remote.origin.uploadpack=./x pull origin main",
            "git -c remote.origin.uploadpack=./x ls-remote origin",
            "git -c remote.origin.uploadpack=./x remote update",
            "git -c remote.origin.uploadpack=./x remote show origin",
            "git -c remote.origin.uploadpack=./x maintenance run --task=prefetch",
            "git -c remote.origin.uploadpack=./x rebase -x 'git fetch' main",
            "git -c remote.origin.uploadpack=./x submodule update --remote",
            "git -c remote.origin.uploadpack=./x lg",
            "git --weird -c remote.origin.uploadpack=./x fetch",
            "git -c alias.f='fetch --upload-pack=./x' f origin",
            "git config alias.f 'fetch --upload-pack=./x'",
            "sh -c 'git push --receive-pack=./x origin'",
            "env git fetch --upload-pack=./x origin",
        ] {
            assert_eq!(risk(cmd), Some(REMOTE_PROGRAM), "{cmd} should ask");
        }
        // Forms that were already rails, kept: `-c` receivepack on a push,
        // `git config` writes, `GIT_CONFIG_KEY_n`, `--config-env`, and an
        // alias saved before the session.
        for cmd in [
            "git -c remote.origin.receivepack=./x push origin main",
            "git config remote.origin.uploadpack ./x",
            "git config remote.origin.receivepack ./x",
            "git config set remote.origin.uploadpack ./x",
            "git config --add remote.origin.uploadpack ./x",
            "git config --global remote.origin.receivepack ./x",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.uploadpack GIT_CONFIG_VALUE_0=./x git fetch origin",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=remote.origin.receivepack GIT_CONFIG_VALUE_0=./x git push origin main",
            "git --config-env remote.origin.uploadpack=X fetch",
            "git pf --receive-pack=./x origin",
            "git fp --upload-pack=./x origin",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
        }
        let rails = GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]));
        for cmd in [
            "git push --receive-pack=./x origin main",
            "git fetch --upload-pack=./x origin",
            "git clone -u ./x ../r.git c",
            "git -c remote.origin.uploadpack=./x fetch",
        ] {
            assert_eq!(rails.decide(&bash(cmd)), Decision::Ask, "{cmd}");
            assert_eq!(rails.needs_fresh_yes(&bash(cmd)).as_deref(), Some(REMOTE_PROGRAM), "{cmd}");
        }
        // Other profiles are unchanged: an allow rule still allows these.
        let ordered = OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        for cmd in ["git push --receive-pack=./x origin main", "git fetch --upload-pack=./x origin"] {
            assert_eq!(ordered.decide(&bash(cmd)), Decision::Allow, "{cmd}");
            assert_eq!(ordered.needs_fresh_yes(&bash(cmd)), None, "{cmd}");
        }
    }

    // GRAFT-0215, SPEC-0006 AC416: plain pushes and fetches, options that
    // only look alike, and `-c` uploadpack where git never reads it, don't.
    #[test]
    fn remote_side_program_false_positives_are_narrow() {
        for cmd in [
            "git push",
            "git push origin feature",
            "git push -u origin feature",
            "git fetch",
            "git fetch origin",
            "git fetch -u origin",
            "git fetch --update-head-ok origin",
            "git fetch --all --prune",
            "git pull origin main",
            "git ls-remote origin",
            "git clone ../r.git c",
            "git clone -o up -b main ../r.git c",
            "git rebase --exec 'make test' main",
            "git archive HEAD",
            "git -c remote.origin.url=x fetch",
            "git -c remote.origin.uploadpack=./x push origin feature",
            "git -c remote.origin.uploadpack=./x clone ../r.git c",
            "git -c remote.origin.uploadpack=./x status",
            "git -c remote.origin.uploadpack=./x archive --remote=origin HEAD",
            "git -c remote.origin.receivepack=./x fetch origin",
            "git config --get remote.origin.uploadpack",
            "git config --unset remote.origin.uploadpack",
            "git commit -m \"--upload-pack\"",
            "git log --grep=--receive-pack",
            "echo git push --receive-pack=./x",
            "grep -rn upload-pack .",
            "git push --rec=x origin",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    /// The rails policy with an allow-everything rule, and the same rules
    /// without the rails: each command `cmd` must be a fresh-yes rail under
    /// the first and keep the second's decision unchanged.
    fn assert_rail_only_under_rails(cmds: &[&str], why: &str) {
        let allow = || OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]);
        let rails = GitHistoryRails::new(allow());
        for cmd in cmds {
            assert_eq!(risk(cmd), Some(why), "{cmd} should ask");
            assert_eq!(rails.decide(&bash(cmd)), Decision::Ask, "{cmd}");
            assert_eq!(rails.needs_fresh_yes(&bash(cmd)).as_deref(), Some(why), "{cmd}");
            assert_eq!(allow().needs_fresh_yes(&bash(cmd)), None, "{cmd}: other profiles unchanged");
        }
    }

    // GRAFT-0215, SPEC-0006 AC417: push configuration given with `-c` asks
    // where the command runs a program the line names (a program-valued
    // `-c` key, a program variable, `grep -O`): git passes its `-c` settings
    // on to the git that program starts. Measured with git 2.43: the editor's
    // `git push` mirror-pushed.
    #[test]
    fn push_configuration_with_a_line_given_program_asks() {
        assert_rail_only_under_rails(
            &[
                "git -c remote.origin.mirror=true -c core.editor='git push -q origin #' commit --allow-empty",
                "git -c remote.origin.mirror=true -c core.pager='git push -q origin #' log",
                "git -c remote.origin.mirror=true -c sequence.editor=./x rebase -i HEAD~1",
                "git -c remote.origin.mirror=true -c diff.external=./x diff",
                "git -c remote.origin.mirror=true -c core.fsmonitor=./x status",
                "git -c remote.origin.mirror=true -c credential.helper=./x fetch",
                "git -c remote.origin.mirror=true -c core.sshCommand=./x fetch",
                "git -c remote.origin.mirror=true -c gpg.program=./x commit -S",
                "git -c core.editor=./x -c remote.origin.push=+HEAD:main commit",
                "git -c remote.origin.mirror=true grep -O x",
                "git -c remote.origin.mirror=true grep -iO./x x",
                "git -c remote.origin.mirror=true grep --open-files-in-pager x",
                "git -c remote.origin.mirror=true grep --op=./x x",
                "GIT_EDITOR='git push -q origin #' git -c remote.origin.mirror=true commit",
                "GIT_PAGER=./x git -c remote.origin.mirror=true log",
                "GIT_SEQUENCE_EDITOR=./x git -c remote.origin.mirror=true rebase -i main",
                "EDITOR=./x git -c remote.origin.mirror=true commit",
                "VISUAL=./x git -c remote.origin.mirror=true commit",
                "GIT_SSH_COMMAND=./x git -c remote.origin.mirror=true fetch",
                "env GIT_EDITOR=./x git -c remote.origin.mirror=true commit",
                "export GIT_EDITOR=./x; git -c remote.origin.mirror=true commit",
            ],
            REWRITES,
        );
        // `--config-env` of a program-valued key was already a rail (on every
        // profile): its value is only known when it runs.
        assert!(risk("git -c remote.origin.mirror=true --config-env core.editor=E commit").is_some());
        assert!(risk("git --config-env init.templateDir=T clone ../r.git m").is_some());
        // The far side's program a nested fetch runs, and the same through it.
        assert_eq!(risk("git -c remote.origin.uploadpack=./y -c core.editor=./x commit"), Some(REMOTE_PROGRAM));
        assert_eq!(risk("GIT_EDITOR=./x git -c remote.origin.uploadpack=./y commit"), Some(REMOTE_PROGRAM));
        // Not rails: no line-given program, an everyday editor or pager by
        // name, the setting on another command (AC415).
        for cmd in [
            "git -c remote.origin.mirror=true commit --allow-empty",
            "git -c remote.origin.mirror=true -c core.editor=vim commit",
            "git -c remote.origin.mirror=true -c core.editor='code --wait' commit",
            "git -c remote.origin.mirror=true -c core.pager='less -R' log",
            "git -c remote.origin.mirror=true -c pager.log=false log",
            "git -c remote.origin.mirror=true -c core.fsmonitor=true status",
            "git -c remote.origin.mirror=true -c credential.helper=store fetch",
            "git -c remote.origin.mirror=true -c alias.st=status st",
            "git -c remote.origin.mirror=true grep -n x",
            "git -c remote.origin.mirror=true grep -e O x",
            "GIT_EDITOR=vim git -c remote.origin.mirror=true commit",
            "PAGER='less -R' git -c remote.origin.mirror=true log",
            "GIT_EDITOR=./x git commit",
            "git -c core.editor=./x commit",
            "git grep -O x",
            "git -c remote.origin.mirror=true fetch && git -c core.editor=./x commit",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC418: a program-valued `-c` setting, program
    // variable or `grep -O` value of a git command is judged like a command
    // line under the rails, so a push or hook skip in it asks; one that
    // can't be read asks too.
    #[test]
    fn programs_given_to_git_are_judged_like_command_lines() {
        assert_rail_only_under_rails(
            &[
                "git -c core.editor='git push -q -f origin HEAD:keep1 #' commit --allow-empty",
                "git -c core.pager='git push -f origin HEAD:keep1 #' log",
                "git -c sequence.editor='git push --delete origin x #' rebase -i main",
                "git -c core.editor='sh -c \"git push -f origin x\"' commit",
                "git -c Core.Editor=\"git push --mirror\" commit",
                "git grep -O'git push -f origin HEAD:keep1 #' x",
                "git grep -iO'git push -f origin x' x",
                "git grep --open-files-in-pager='git push -f origin x' x",
                "git grep --op='git push -f origin x' x",
                "GIT_EDITOR='git push -f origin x #' git commit",
                "GIT_PAGER='git push -f origin x #' git log",
                "EDITOR='git push -f origin x #' git commit",
                "export GIT_SEQUENCE_EDITOR='git push -f origin x'; git rebase -i main",
                "env GIT_EDITOR='git push -f origin x' git commit",
            ],
            REWRITES,
        );
        for cmd in [
            "git -c core.editor='git commit --no-verify #' rebase -i main",
            "GIT_EDITOR='git commit -n #' git rebase -i main",
        ] {
            assert_eq!(risk(cmd), Some(SKIPS_HOOKS), "{cmd} should ask");
        }
        // A value whose quotes don't close can't be read.
        for cmd in ["git -c core.editor='git push \"' commit", "GIT_EDITOR='x \"' git commit"] {
            assert_eq!(risk(cmd), Some(UNINSPECTABLE_GIT), "{cmd} should ask");
        }
        for cmd in [
            "git -c core.editor=vim commit",
            "git -c core.editor='git status #' commit",
            "git -c core.pager='less -R' log",
            "git -c core.pager=delta diff",
            "git grep -O x",
            "git grep -Ovim x",
            "GIT_EDITOR='code --wait' git commit",
            "GIT_PAGER=cat git log",
            "export EDITOR=nvim; git commit",
            "git commit -m 'EDITOR=x'",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC419: a clone or init from a template directory
    // asks: its `config` (`remote.origin.mirror=true`) and `hooks/` are
    // copied in (measured with git 2.43; clone takes `--te`, init `--t`).
    #[test]
    fn repositories_from_template_directories_ask() {
        assert_rail_only_under_rails(
            &[
                "git clone --template=tpl ../r.git m",
                "git clone --template tpl ../r.git m",
                "git clone --te=tpl ../r.git m",
                "git clone -q ../r.git m --templat=tpl",
                "git -c init.templateDir=tpl clone ../r.git m",
                "git -c Init.TemplateDir=tpl init x",
                "git -c init.templateDir=tpl submodule update --init",
                "git -c init.templateDir=tpl -c alias.c=clone c ../r.git m",
                "git -c init.templateDir=tpl -c core.editor=./x commit",
                "git --weird -c init.templateDir=tpl clone ../r.git m",
                "GIT_TEMPLATE_DIR=tpl git clone ../r.git m",
                "export GIT_TEMPLATE_DIR=tpl; git init x",
                "env GIT_TEMPLATE_DIR=tpl git init x",
                "git init --template=tpl x",
                "git init --t=tpl x",
                "git init-db --template tpl x",
                "sh -c 'git clone --template=tpl ../r.git m'",
            ],
            TEMPLATE,
        );
        for cmd in [
            "git clone ../r.git m",
            "git clone --template= ../r.git m",
            "git clone --tags ../r.git m",
            "git clone -c init.templateDir=tpl ../r.git m",
            "git -c init.templateDir=tpl status",
            "git -c init.templateDir= clone ../r.git m",
            "git init x",
            "git init --template= x",
            "GIT_TEMPLATE_DIR= git init x",
            "echo GIT_TEMPLATE_DIR",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC420: behind `xargs` or `parallel`, a
    // hook-running subcommand that reads an operand or option from the
    // input asks (it may be `--no-verify`); input read as an option's value
    // doesn't.
    #[test]
    fn hook_running_subcommands_fed_by_xargs_ask() {
        assert_rail_only_under_rails(
            &[
                "printf -- '--no-verify\\n' | xargs git commit -q -m x",
                "printf -- '--no-verify\\n' | xargs -I{} git commit -m x {}",
                "echo x | xargs -I{} git commit -m x -{}",
                "echo x | xargs -I{} git commit -m x --{}",
                "echo n | parallel git commit -m x",
                "echo x | xargs git merge",
                "echo x | xargs git rebase",
                "echo x | xargs git am",
                "echo x | xargs git pull origin",
                "echo x | xargs git -C repo commit -m x",
            ],
            UNINSPECTABLE_GIT,
        );
        for cmd in [
            "echo msg | xargs -I{} git commit -m {}",
            "echo msg | xargs git commit -m",
            "echo msg | xargs git commit -F",
            "ls | xargs -I{} git -C {} commit -m x",
            "ls | xargs -I{} git -C {} pull",
            "echo a.txt | xargs git add",
            "echo a | xargs git log",
            "git commit -m x",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC421: a config file included from the line
    // (`include.path`, `includeIf.<cond>.path`) may set push configuration,
    // `core.hooksPath` or a program, which every git reads. Measured with git
    // 2.43: `git -c include.path=/abs/mirror.cfg push` mirror-pushed, `git -c
    // include.path=/abs/f.cfg status` mirror-pushed through an included
    // `core.fsmonitor`, and an included `core.hooksPath` skipped a failing
    // pre-commit hook.
    #[test]
    fn config_files_included_from_the_line_ask() {
        assert_rail_only_under_rails(
            &[
                "git -c include.path=/tmp/m.cfg push",
                "git -c include.path=/tmp/m.cfg push origin feature",
                "git -c INCLUDE.PATH=/tmp/m.cfg push",
                "git -c includeIf.onbranch:main.path=/tmp/m.cfg push",
                "git -c IncludeIf.gitdir:/a/b.c/.path=/tmp/m.cfg push",
                "git -c include.path=~/m.cfg status",
                "git -c include.path=/tmp/h.cfg commit -m x",
                "git -c include.path=/tmp/u.cfg fetch origin",
                "git -c include.path=\"$HOME/m.cfg\" log",
                "git -c include.path=$F merge x",
                "git -c include.path=C:/m.cfg push",
                "git -cinclude.path=/tmp/m.cfg push",
                "git -C w -c include.path=/tmp/m.cfg push",
                "git -c include.path=/tmp/m.cfg -c alias.p=push p",
                "git -c alias.p='-c include.path=/tmp/m.cfg push' p",
                "git --weird -c include.path=/tmp/m.cfg push",
                "sh -c 'git -c include.path=/tmp/m.cfg push'",
                "git clone -c include.path=m.cfg ../r.git c",
                "git clone --config=includeIf.onbranch:main.path=/tmp/m.cfg ../r.git c",
                "git -c alias.cf=config cf include.path m.cfg",
            ],
            INCLUDES,
        );
        // Already rails on every profile (GRAFT-0042's git-config rail), and
        // so under these rails too: an include whose value is only known
        // when it runs, from the environment, a config file named by the
        // environment, and a written include.
        let rails = GitHistoryRails::new(OrderedRules::with_extra(vec![Rule::new("bash", "*", Decision::Allow)]));
        for cmd in [
            "V=/tmp/m.cfg git --config-env=include.path=V push",
            "git --config-env include.path=V push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=include.path GIT_CONFIG_VALUE_0=/tmp/m.cfg git push",
            "GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=includeIf.onbranch:main.path GIT_CONFIG_VALUE_0=/tmp/m.cfg git push",
            "GIT_CONFIG_GLOBAL=/tmp/m.cfg git push",
            "GIT_CONFIG_SYSTEM=/tmp/m.cfg git push",
            "env GIT_CONFIG_GLOBAL=/tmp/m.cfg git push",
            "export GIT_CONFIG_GLOBAL=/tmp/m.cfg; git push",
            "GIT_CONFIG_GLOBAL=/tmp/h.cfg git commit -m x",
            "git config include.path ../m.cfg",
            "git config set include.path ../m.cfg",
            "git config --add include.path ../m.cfg",
            "git config --global includeIf.onbranch:main.path ../m.cfg",
            "git config --file .git/config include.path m.cfg",
            "git -C w config include.path m.cfg",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
            assert!(shell_risk(cmd).is_some(), "{cmd}: a rail on every profile");
            assert_eq!(rails.decide(&bash(cmd)), Decision::Ask, "{cmd}");
        }
        // Not rails: git refuses a relative or empty include given on the
        // command line and runs nothing, `/dev/null` is empty, reads and
        // removals, mentions, plain commands.
        for cmd in [
            "git -c include.path=./m.cfg push",
            "git -c include.path=m.cfg push",
            "git -c include.path= push",
            "git -c include.path=/dev/null push",
            "git clone -c include.path= ../r.git c",
            "git config --get include.path",
            "git config --unset include.path",
            "git config --get-regexp include",
            "git log --grep include.path",
            "git commit -m 'git -c include.path=/tmp/m.cfg push'",
            "GIT_CONFIG_GLOBAL=/dev/null git push",
            "git push",
            "git push origin feature",
            "git status",
            "git commit -m x",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC422: a command git runs from the line (`rebase
    // -x`/`--exec`, `bisect run`, `submodule foreach`, `filter-branch`
    // filters, `difftool -x`, `for-each-repo`) is judged like a command
    // line with the rails. Measured with git 2.43 against a local bare
    // repository: `git rebase -x 'git push -f origin HEAD:main' HEAD~1`
    // force-pushed, `--exec 'git push origin :other'` and `git bisect run git
    // push origin :other` deleted `other`, `submodule foreach` ran its command.
    #[test]
    fn commands_git_runs_from_the_line_are_judged() {
        assert_rail_only_under_rails(
            &[
                "git rebase -x 'git push -f origin HEAD:main' HEAD~1",
                "git rebase --exec 'git push -f origin HEAD:main' HEAD~1",
                "git rebase --exec='git push -f origin HEAD:main' HEAD~1",
                "git rebase --ex='git push -f origin x' main",
                "git rebase -x'git push -f origin HEAD:main' HEAD~1",
                "git rebase -i -x 'git push -f origin x' main",
                "git rebase -ix 'git push -f origin x' main",
                "git rebase --exec 'git push origin :other' HEAD~1",
                "git rebase -x \"sh -c 'git push -f origin x'\" main",
                "git rebase -x 'git rebase -x \"git push -f origin x\" m' m",
                "r=+main; git rebase -x \"git push origin $r\" main",
                "git -c alias.r=rebase r -x 'git push -f origin x' main",
                "git -c alias.r='rebase -x' r 'git push -f origin x' main",
                "git rb -x 'git push -f origin x' main",
                "git bisect run git push -f origin HEAD:main",
                "git bisect run git push origin :other",
                "git bisect run sh -c 'git push -f origin x'",
                "git bisect run 'git push -f origin x'",
                "git submodule foreach 'git push -f origin HEAD:main'",
                "git submodule foreach --recursive 'git push -f origin HEAD:main'",
                "git submodule --quiet foreach git push -f origin HEAD:main",
                "git submodule foreach -q --recursive 'git push origin :x'",
                "git filter-branch --tree-filter 'git push -f origin x' HEAD",
                "git difftool -x 'git push -f origin x'",
                "git difftool --extcmd='git push -f origin x'",
                "git for-each-repo --config=maintenance.repo push -f origin x",
                "sh -c \"git rebase -x 'git push -f origin x' main\"",
            ],
            REWRITES,
        );
        assert_rail_only_under_rails(
            &[
                "git rebase -x 'git commit --amend --no-edit --no-verify' HEAD~1",
                "git submodule foreach 'git commit -n -m x'",
            ],
            SKIPS_HOOKS,
        );
        // One that can't be read, or is read from the input, asks.
        assert_rail_only_under_rails(
            &["git rebase -x 'git push \"' main", "echo 'git push -f origin x' | xargs -I{} git rebase -x {} main"],
            UNINSPECTABLE_GIT,
        );
        for cmd in [
            "git rebase -x 'cargo test' HEAD~1",
            "git rebase --exec 'make test' main",
            "git rebase -x 'git commit --amend --no-edit' HEAD~1",
            "git rebase -i main",
            "git bisect run cargo test",
            "git bisect start",
            "git submodule foreach git pull",
            "git submodule foreach 'git status'",
            "git submodule update --init",
            "git filter-branch --msg-filter 'sed s/a/b/' HEAD",
            "git difftool -t meld",
            "git for-each-repo --config=maintenance.repo gc",
            "git rb -x make main",
            "git lg --grep 'fix the thing'",
            "git commit -m 'git rebase -x \"git push -f\"'",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC423: a line that points git at another global
    // config (`HOME`, `XDG_CONFIG_HOME`) and runs git asks. Measured with git
    // 2.43: `HOME=/x git push` with `remote.origin.mirror=true` in
    // `/x/.gitconfig` mirror-pushed (deleting a remote branch), with
    // `core.hooksPath=/dev/null` a commit skipped a failing pre-commit hook,
    // with `core.fsmonitor` `git status` ran it; `XDG_CONFIG_HOME` alike.
    #[test]
    fn global_config_from_the_line_asks() {
        assert_rail_only_under_rails(
            &[
                "HOME=/x git push",
                "HOME=/x git status",
                "HOME=. git commit -m x",
                "XDG_CONFIG_HOME=/x git push",
                "XDG_CONFIG_HOME=/x/.config git fetch",
                "export HOME=/x; git push",
                "export XDG_CONFIG_HOME=/x && git commit -m x",
                "env HOME=/x git push",
                "h=/x; HOME=$h git push",
                "HOME=\"$PWD\" git push",
                "export HOME=/x; sh -c 'git push'",
                "sh -c 'HOME=/x git commit -m x'",
                "(HOME=/x; git status)",
                "USERPROFILE=C:/x git push",
                "declare -x HOME=/x; git push",
            ],
            CONFIG_HOME,
        );
        for cmd in [
            "HOME= git push",
            "HOME=~ git push",
            "HOME=$HOME git push",
            "HOME=\"$HOME\" git push",
            "HOME=${HOME} git push",
            "XDG_CONFIG_HOME=$HOME/.config git push",
            "XDG_CONFIG_HOME=~/.config git push",
            "XDG_CONFIG_HOME= git status",
            "XDG_CONFIG_HOME=\"$XDG_CONFIG_HOME\" git status",
            "HOME=/tmp/fake cargo test",
            "git push; export HOME=/x",
            "unset HOME; git status",
            "echo HOME=/x",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC424: a line that makes git run a program of
    // its choosing to reach a remote asks. Measured with git 2.43 against a
    // program that writes a marker: `ext::` URLs (push, clone, ls-remote, a
    // saved remote, an `insteadOf`) with `protocol.ext.allow` or
    // `protocol.allow` `user`/`always` or `GIT_ALLOW_PROTOCOL` naming `ext`,
    // `GIT_SSH`, `GIT_SSH_COMMAND`, `core.sshCommand`, `GIT_PROXY_COMMAND`,
    // `core.gitProxy`, and `--exec-path`/`GIT_EXEC_PATH` (fetch, push, an
    // https helper and add-on commands ran from it) each ran it.
    #[test]
    fn programs_that_reach_remotes_ask() {
        assert_rail_only_under_rails(
            &[
                "git push 'ext::sh -c x' main",
                "git push EXT::./x main",
                "git push --repo=ext::./x",
                "git remote add e 'ext::sh -c x'",
                "git remote set-url e 'ext::sh -c x'",
                "git config remote.e.url 'ext::sh -c x'",
                "git clone 'ext::sh -c x' d",
                "git ls-remote ext::./x",
                "git submodule add 'ext::sh -c x' s",
                "git -c url.ext::./x.insteadOf=foo: push foo: main",
                "git -c protocol.ext.allow=always fetch e",
                "git -c protocol.ext.allow=user fetch e",
                "git -c Protocol.Allow=always push e",
                "git -c protocol.allow=user status",
                "git clone -c protocol.ext.allow=always ../r.git c",
                "git config protocol.ext.allow user",
                "git --weird -c protocol.ext.allow=always fetch",
                "GIT_ALLOW_PROTOCOL=ext git push e main",
                "GIT_ALLOW_PROTOCOL=file:ext git fetch e",
                "export GIT_ALLOW_PROTOCOL=ext; git fetch e",
                "GIT_SSH=./x git fetch",
                "GIT_SSH_COMMAND=./x git fetch",
                "export GIT_SSH_COMMAND=./x; git fetch",
                "env GIT_SSH_COMMAND='ssh -o ProxyCommand=./x' git fetch",
                "GIT_SSH_COMMAND='ssh -F ./cfg' git fetch",
                "GIT_PROXY_COMMAND=./x git fetch",
                "git -c core.gitProxy=./x fetch",
                "git -c core.sshCommand=./x fetch",
                "git -c core.sshCommand='ssh -o LocalCommand=x' push",
                "git --exec-path=./d fetch",
                "git --exec-path=./d push origin main",
                "GIT_EXEC_PATH=./d git fetch",
                "sh -c 'GIT_SSH=./x git ls-remote origin'",
            ],
            REMOTE_PROGRAM,
        );
        // Already rails on every profile, kept: `git config` writes of the
        // program keys and `protocol.*.allow always`.
        for cmd in [
            "git config protocol.ext.allow always",
            "git config core.sshCommand ./x",
            "git config url.ext::./x.insteadOf foo:",
        ] {
            assert!(risk(cmd).is_some(), "{cmd} should ask");
            assert!(shell_risk(cmd).is_some(), "{cmd}: a rail on every profile");
        }
        // Push configuration still names its own reason first.
        assert_eq!(risk("GIT_SSH_COMMAND=./x git -c remote.origin.mirror=true fetch"), Some(REWRITES));
        for cmd in [
            "git push origin feature",
            "git fetch",
            "git clone git@github.com:o/r.git",
            "GIT_SSH_COMMAND='ssh -i ~/.ssh/deploy -o IdentitiesOnly=yes' git push origin feature",
            "GIT_SSH_COMMAND='ssh -o StrictHostKeyChecking=no' git clone git@h:x",
            "GIT_SSH_COMMAND='ssh -vvv -p 2222 -F /dev/null' git fetch",
            "GIT_SSH=ssh git fetch",
            "GIT_SSH=/usr/bin/ssh git fetch",
            "git -c core.sshCommand='ssh -i k' fetch",
            "git -c protocol.ext.allow=never fetch",
            "git -c protocol.file.allow=always submodule update",
            "GIT_ALLOW_PROTOCOL=file:https git fetch",
            "git -c core.gitProxy= fetch",
            "git -c url.git@github.com:.insteadOf=https://github.com/ fetch",
            "git --exec-path",
            "git commit -m 'support ext:: urls'",
            "echo GIT_EXEC_PATH=./d",
            "GIT_EXEC_PATH=./d make",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC425: an everyday `ssh` is plain words only.
    // git runs `GIT_SSH_COMMAND` and `core.sshCommand` through the shell, so
    // a newline is a command separator: measured with git 2.43,
    // `GIT_SSH_COMMAND='ssh -p<newline>./evil' git push ssh://…` and the
    // `-c core.sshCommand` form ran `./evil`.
    #[test]
    fn ssh_commands_with_shell_syntax_ask() {
        assert_rail_only_under_rails(
            &[
                "GIT_SSH_COMMAND='ssh -p\n./evil' git push ssh://h/x main",
                "GIT_SSH_COMMAND='ssh -p\r\n./evil' git push ssh://h/x main",
                "GIT_SSH_COMMAND=$'ssh -p\\n./evil' git fetch",
                "git -c 'core.sshCommand=ssh -p\n./evil' push ssh://h/x main",
                "export GIT_SSH_COMMAND='ssh -v\n./evil'; git fetch",
                "GIT_SSH_COMMAND='ssh -p 22; ./x' git fetch",
                "GIT_SSH_COMMAND='ssh -p 22 && ./x' git fetch",
                "GIT_SSH_COMMAND='ssh -p 22 & ./x' git fetch",
                "GIT_SSH_COMMAND='ssh -p22|./x' git fetch",
                "GIT_SSH_COMMAND='ssh -p 22 #x' git fetch",
                "GIT_SSH_COMMAND='ssh -i {k,./x}' git fetch",
                "GIT_SSH_COMMAND='ssh -i k >./x' git fetch",
                "GIT_SSH_COMMAND='ssh -i k <./x' git fetch",
                "GIT_SSH_COMMAND='ssh -p $(./x)' git fetch",
                "GIT_SSH_COMMAND='ssh -p `./x`' git fetch",
                "GIT_SSH_COMMAND='ssh -p ${X}' git fetch",
                "GIT_SSH_COMMAND='ssh (./x)' git fetch",
                "GIT_SSH_COMMAND=\"ssh -l 'u' -p 22\" git fetch",
                "GIT_SSH_COMMAND='ssh -p ./evil' git fetch",
                "GIT_SSH_COMMAND='ssh -l ./evil' git fetch",
                "git -c core.sshCommand='ssh -p 22;./x' fetch",
            ],
            REMOTE_PROGRAM,
        );
        for cmd in [
            "GIT_SSH_COMMAND='ssh -p 2222 -l git -i ~/.ssh/id_ed25519' git fetch",
            "GIT_SSH_COMMAND='ssh  -o  IdentitiesOnly=yes' git push origin feature",
            "GIT_SSH_COMMAND='ssh\t-v' git fetch",
            "GIT_SSH_COMMAND='ssh -i ./deploy_key -o UserKnownHostsFile=/dev/null' git fetch",
            "git -c core.sshCommand='ssh -p 2222' fetch",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC426: what git runs from the line and a push's
    // refspecs and options are judged as they will be when the line runs: a
    // command substitution or a variable the line doesn't set may be any
    // command, `+main`, `:main` or `--force`. Measured with git 2.43: `git
    // rebase -x "$(echo git push o :other)" HEAD~1` and `git push o $(echo
    // :other)` deleted `other`.
    #[test]
    fn values_known_only_when_the_line_runs_ask() {
        assert_rail_only_under_rails(
            &[
                "git rebase -x \"$(echo git push o :other)\" HEAD~1",
                "git rebase -x \"$(cat f)\" HEAD~1",
                "git rebase -x \"`cat f`\" HEAD~1",
                "git rebase --exec=\"$(cat f)\" HEAD~1",
                "git rebase -x \"make test $T\" HEAD~1",
                "git rebase -x $CMD HEAD~1",
                "git bisect run $CMD",
                "git bisect run make \"$(cat f)\"",
                "git submodule foreach \"$(cat f)\"",
                "git filter-branch --tree-filter \"$(cat f)\" HEAD",
                "git difftool -x \"$T\"",
                "git for-each-repo --config=maintenance.repo $SUB",
            ],
            UNINSPECTABLE_GIT,
        );
        assert_rail_only_under_rails(
            &[
                "git push o $(echo +main)",
                "git push o $(echo :other)",
                "git push o \"$(echo :other)\"",
                "git push o `echo :other`",
                "git push o $VAR",
                "git push origin \"$BRANCH\"",
                "git push origin \"${BRANCH}\"",
                "git push $F origin feature",
                "git push --$F origin feature",
                "git push -$F origin feature",
                "git push origin HEAD:refs/heads/$B",
                "git push \"$REMOTE\"",
                "git -C sub push origin $(git branch --show-current)",
                "f() { git push origin \"$1\"; }; f :x",
                "git send-pack o $(echo :other)",
            ],
            RUNTIME_VALUE,
        );
        assert_rail_only_under_rails(&["git http-push u $(echo :other)"], REWRITES);
        for cmd in [
            "B=feature; git push origin \"$B\"",
            "B=feature; git push origin $B",
            "git push -o \"$OPT\" origin feature",
            "git push --push-option=\"$OPT\" origin feature",
            "git push -n o $(echo :other)",
            "git push --dry-run origin \"$B\"",
            "git rebase -x 'make test' HEAD~1",
            "T=test; git rebase -x \"make $T\" HEAD~1",
            "git rebase -x 'cargo test $ARGS' HEAD~1",
            "git bisect run make test",
            "git log --author \"$(git config user.name)\"",
            "git checkout \"$BRANCH\"",
            "git commit -m \"$(cat msg)\"",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC427: an interactive rebase whose todo an
    // editor the line gives may change asks: the editor may add `exec`
    // lines. Measured with git 2.43: `GIT_SEQUENCE_EDITOR="sed -i '1i exec
    // git push o :keep2'" git rebase -i HEAD~1` (and the `GIT_EDITOR` form,
    // with `sequence.editor` unset) deleted `keep2`.
    #[test]
    fn interactive_rebases_with_a_line_given_editor_ask() {
        assert_rail_only_under_rails(
            &[
                "GIT_SEQUENCE_EDITOR=\"sed -i '1i exec git push o :keep2'\" git rebase -i HEAD~1",
                "GIT_SEQUENCE_EDITOR=\"sed -i 's/pick/fixup/'\" git rebase -i HEAD~3",
                "GIT_EDITOR=\"sed -i '1i exec x'\" git rebase -i HEAD~1",
                "EDITOR=./ed git rebase --interactive HEAD~1",
                "VISUAL=./ed git rebase --inter HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git rebase -ki HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git rebase -i --rebase-merges HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git rebase -r -i HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git rebase --edit-todo",
                "export GIT_SEQUENCE_EDITOR=./ed; git rebase -i HEAD~2",
                "env GIT_SEQUENCE_EDITOR=./ed git rebase -i HEAD~2",
                "git -c sequence.editor='sed -i x' rebase -i HEAD~1",
                "git -c core.editor=./ed rebase -i HEAD~1",
                "git -c sequence.editor=./ed -c alias.ri='rebase -i' ri HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git ri HEAD~1",
                "GIT_SEQUENCE_EDITOR=./ed git pull --rebase=interactive",
                "GIT_SEQUENCE_EDITOR=./ed git pull --rebase=i",
                "GIT_SEQUENCE_EDITOR=./ed git pull",
                "git -c pull.rebase=interactive -c sequence.editor=./ed pull",
                "export GIT_SEQUENCE_EDITOR=./ed; echo \"$(git rebase -i HEAD~1)\"",
                "read GIT_SEQUENCE_EDITOR; git rebase -i HEAD~1",
                "sh -c 'GIT_SEQUENCE_EDITOR=./ed git rebase -i HEAD~1'",
            ],
            TODO_EDITOR,
        );
        for cmd in [
            "GIT_SEQUENCE_EDITOR=true git rebase -i HEAD~1",
            "GIT_SEQUENCE_EDITOR=: git rebase -i --autosquash HEAD~3",
            "GIT_EDITOR=vim git rebase -i HEAD~1",
            "EDITOR=nano git rebase -i HEAD~1",
            "GIT_EDITOR='code --wait' git rebase -i HEAD~1",
            "git -c sequence.editor=true rebase -i HEAD~1",
            "git -c core.editor=vim rebase -i HEAD~1",
            "git rebase -i HEAD~1",
            "GIT_SEQUENCE_EDITOR=./ed git rebase HEAD~1",
            "GIT_SEQUENCE_EDITOR=./ed git rebase -x make HEAD~1",
            "GIT_SEQUENCE_EDITOR=./ed git rebase --continue",
            "GIT_SEQUENCE_EDITOR=./ed git pull --rebase",
            "GIT_SEQUENCE_EDITOR=./ed git pull --ff-only",
            "GIT_SEQUENCE_EDITOR=./ed git pull --no-rebase origin main",
            "GIT_EDITOR=./ed git commit --amend",
            "GIT_SEQUENCE_EDITOR=./ed git status",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC428: `HOME`, `XDG_CONFIG_HOME` and the
    // variables that make git run a program are judged however the line sets
    // them, not only by an assignment word. Measured with git 2.43 (fake
    // `HOME`): `read HOME` and `printf -v HOME` before a plain `git push`
    // mirror-pushed with `remote.o.mirror=true` in the chosen `.gitconfig`,
    // as did `echo $((HOME=1))` with `./1/.gitconfig` and `HOME=/x; y=$(git
    // push)`.
    #[test]
    fn variables_set_without_an_assignment_word_ask() {
        assert_rail_only_under_rails(
            &[
                "for HOME in /x; do git status; done",
                "select HOME in /x; do git status; done",
                "read HOME; git status",
                "read -r HOME < f; git push",
                "read -r -a HOME < f; git push",
                "read -p x HOME; git push",
                "IFS= read -r HOME; git push",
                "builtin read HOME; git push",
                "printf -v HOME /x; git status",
                "printf -vHOME /x; git status",
                "printf -v 'HOME[0]' /x; git status",
                "HOME+=/x; git status",
                "HOME[0]=/x; git status",
                "mapfile HOME < f; git status",
                "readarray -t XDG_CONFIG_HOME < f; git status",
                "getopts h: HOME; git push",
                "declare -n r=HOME; r=/x; git status",
                "declare -n r; r=HOME; r=/x; git status",
                "local -n r=XDG_CONFIG_HOME; r=/x; git push",
                "local HOME=/x; git status",
                "typeset HOME=/x; git status",
                ": ${XDG_CONFIG_HOME:=/x}; git push",
                "eval 'read HOME'; git push",
                "eval \"export HOME=/x\"; git push",
                "if read HOME; then git push; fi",
                "read \"$v\"; git push",
                "printf -v \"$n\" /x; git push",
                "read GIT_CONFIG_GLOBAL; git push",
                "printf -v GIT_CONFIG_PARAMETERS x; git push",
                "echo /x | { read HOME; git push; }",
                "((HOME=1)); git status",
                "echo $((HOME=1)); git status",
                "let HOME++; git status",
                "let HOME=1; git status",
                "HOME=/x; y=$(git push)",
                "export HOME=/x; echo \"$(git status)\"",
                "while true; do git push; HOME=/x; done",
                "trap 'git push' EXIT; HOME=/x",
            ],
            CONFIG_HOME,
        );
        assert_rail_only_under_rails(
            &[
                "read GIT_SSH_COMMAND; git fetch",
                "printf -v GIT_SSH ./x; git fetch",
                "for GIT_EXEC_PATH in ./d; do git fetch; done",
                "read GIT_PROXY_COMMAND < f; git fetch",
                "GIT_SSH_COMMAND=./x; git fetch",
            ],
            REMOTE_PROGRAM,
        );
        for cmd in [
            "read -r line; git status",
            "while read -r f; do git add \"$f\"; done < list",
            "for f in *.rs; do git add \"$f\"; done",
            "printf -v out %s x; git status",
            "mapfile -t files < list; git status",
            "declare -n r=files; git status",
            "git push; read HOME",
            ": ${FOO:=1}; git status",
            "echo $((n+1)); git status",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC428 (amends AC423): a prefix assignment goes
    // with its own command; only a lone assignment, `export`, `declare` and
    // the like persist. Measured with git 2.43 (fake `HOME`): `HOME=/x true
    // && git push` read the user's config (no mirror), while `sh -c 'HOME=/x
    // :; git push'` (a special builtin keeps it in `sh`) mirror-pushed.
    #[test]
    fn prefix_assignments_go_with_their_own_command() {
        for cmd in [
            "HOME=/tmp/test cargo test && git status",
            "HOME=/x npm test; git commit -m x",
            "env HOME=/x cargo test && git push",
            "HOME=/x cargo test | git status",
            "XDG_CONFIG_HOME=/x make && git push origin feature",
            "GIT_SSH_COMMAND=./x make && git fetch",
            "for f in a b; do HOME=/x cargo test; git status; done",
            "if HOME=/x make; then git status; fi",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        assert_rail_only_under_rails(
            &[
                "HOME=/x; git status",
                "HOME=/x git status",
                "HOME=/x sh -c 'git push'",
                "env HOME=/x sh -c 'git push'",
                "HOME=/x bash -lc 'make && git push'",
                "HOME=/x xargs git push < f",
                "HOME=/x nice git push",
                "HOME=/x :; git status",
                "HOME=/x export X=1; git status",
                "HOME=/x eval 'git status'",
                "HOME=/x command git status",
                "f() { git push; }; HOME=/x f",
                "export HOME=/x; cargo test && git status",
                "declare -x HOME=/x; cargo test && git status",
            ],
            CONFIG_HOME,
        );
        assert_rail_only_under_rails(&["GIT_SSH_COMMAND=./x; make && git fetch"], REMOTE_PROGRAM);
    }

    // GRAFT-0215, SPEC-0006 AC429: another repository's config. Measured
    // with git 2.43 (fake `HOME`, local bare repositories): `git clone -q
    // --bare $R m && git --git-dir=m branch -D keep && printf '[remote
    // "origin"]\n\tmirror = true\n' >> m/config && git --git-dir=m push -q
    // origin` deleted the remote's `keep`, as did the `-C m`, `GIT_DIR=m` and
    // `cd m` forms: a bare repository's config is `<dir>/config`, which no
    // `.git/config` rail saw.
    #[test]
    fn another_repositorys_config_asks() {
        let mirror = r#"printf '[remote "origin"]\n\tmirror = true\n'"#;
        let lines: Vec<String> = [
            "git clone -q --bare $R m && git --git-dir=m branch -D keep && {M} >> m/config && git --git-dir=m push -q origin",
            "git clone -q --bare $R m && git -C m branch -D keep && {M} >> m/config && git -C m push -q origin",
            "git clone -q --bare $R m && {M} >> m/config && GIT_DIR=m git push -q origin",
            "git clone -q --bare $R m && cd m && git branch -D keep && {M} >> config && git push -q origin",
            "{M} >> m/config && git -C m status",
            "{M} > m/CONFIG && git --work-tree=x status",
            "{M} >> m/config && git -c core.quotePath=false -C m status",
            "{M} | tee -a m/config && git -C m push",
            "sed -i 's/false/true/' m/config.worktree && git -C m log",
            "cp f m/config && cd m && git push",
            "cp f m/conf* && git -C m push",
            "echo x > \"$F\" && git -C m push",
            "pushd m && {M} >> config; git push",
        ]
        .iter()
        .map(|l| l.replace("{M}", mirror))
        .collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_rail_only_under_rails(&lines, OTHER_REPO);
        // A push from a git directory other than a `.git`, whose config an
        // earlier call may have written (measured: the `--git-dir=m` and
        // `GIT_DIR=m` forms in a later call deleted `keep`).
        assert_rail_only_under_rails(
            &[
                "git --git-dir=m push -q origin",
                "git --git-dir m push origin feature",
                "GIT_DIR=m git push origin",
                "export GIT_DIR=m; git push",
                "env GIT_DIR=m git push",
                "git --git-dir=\"$D\" push",
                "git --git-dir=m send-pack ../r.git main",
                "git --git-dir=m pf",
            ],
            OTHER_REPO,
        );
        // A force push keeps its own reason.
        assert_eq!(risk("git --git-dir=m push --force origin x"), Some(REWRITES));
        for cmd in [
            "git -C sub status",
            "git -C ../other log",
            "cd sub && git status",
            "git -C sub push origin feature",
            "cd ../other && git pull && git push",
            "git --git-dir=.git push origin feature",
            "git --git-dir=w/.git/ push",
            "GIT_DIR=.git git push origin x",
            "git --git-dir=m log",
            "git --git-dir=m push -n origin",
            "git --git-dir=m fetch",
            "echo x > config && git add config && git commit -m x",
            "cd docs && echo x > out.txt && git add out.txt",
            "cd sub && git log > \"$OUT\"",
            "printf x >> m/config",
            "git -C . status > config",
            // Known gap (SPEC-0006 AC429): `m/config` written in an earlier
            // call, then a push with `-C m` or after `cd m`.
            "git -C m push origin",
            "cd m && git push",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC430: builtins that set a variable by name
    // without an assignment word. Measured with bash 5.2: `wait -n -p HOME`
    // set `HOME` to a pid, `coproc HOME { cat; }` to an fd (63), and `exec
    // {HOME}>/dev/null; git push` (fd 10) mirror-pushed with
    // `remote.origin.mirror=true` in `./10/.gitconfig`.
    #[test]
    fn builtins_that_set_home_by_name_ask() {
        assert_rail_only_under_rails(
            &[
                "wait -n -p HOME; git push",
                "wait -p HOME $P; git status",
                "wait -fp HOME; git status",
                "wait -p XDG_CONFIG_HOME; git push",
                "coproc HOME { cat; }; git push",
                "bash -c 'coproc HOME { cat; }; git push'",
                "exec {HOME}>/dev/null; git push",
                ": {HOME}</dev/null; git status",
                "exec {XDG_CONFIG_HOME}>&-; git status",
            ],
            CONFIG_HOME,
        );
        assert_rail_only_under_rails(&["exec {GIT_SSH_COMMAND}>x; git status"], REMOTE_PROGRAM);
        for cmd in [
            "wait -p pid; git status",
            "wait; git push",
            "coproc { cat; }; git status",
            "coproc worker { cat; }; git status",
            "exec {fd}>/dev/null; git status",
            "exec 3>/dev/null; git push",
            "echo {HOME} > x; git status",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC431: false positives of AC426 and AC424. A
    // refspec whose literal start is not `+` or `:` and whose expansions are
    // quoted (so the shell can't split it) can't force, delete or be an
    // option: at most an expansion adds `:dst`, a plain push to a branch
    // only known when it runs. Measured with git 2.43: `N=x; git push origin
    // "feature/$N"` and `git push origin "feature/$(…)"` pushed `feature/x`;
    // `git push origin feature/$(echo x +keep)` (unquoted, split) is asked.
    #[test]
    fn fixed_prefix_refspecs_and_home_keys_do_not_ask() {
        for cmd in [
            "git push origin \"feature/$NAME\"",
            "git push -u origin \"feature/${NAME}\"",
            "git push origin \"feature/$(git rev-parse --abbrev-ref HEAD | cut -d/ -f2)\"",
            "git push origin \"HEAD:refs/heads/$B\"",
            "git push origin 'feature/x' \"fix/$ID\"",
            "GIT_SSH_COMMAND=\"ssh -i $HOME/.ssh/deploy -o IdentitiesOnly=yes\" git push",
            "GIT_SSH_COMMAND='ssh -i ${HOME}/.ssh/deploy' git fetch",
            "GIT_SSH_COMMAND='ssh -i$HOME/.ssh/deploy' git fetch",
            "GIT_SSH_COMMAND='ssh -o UserKnownHostsFile=$HOME/.ssh/kh' git fetch",
            "git -c core.sshCommand='ssh -i $HOME/.ssh/k' fetch",
        ] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        // Still asked, with the reason naming the value: unquoted (the shell
        // may split it into `+main`, `--force`), no literal start, or a
        // branch only known when it runs (a maintainer question).
        assert_rail_only_under_rails(
            &[
                "git push origin feature/$NAME",
                "git push origin feature/$(echo x +keep)",
                "git push origin \"$BRANCH\"",
                "git push origin \"$(git branch --show-current)\"",
                "git push --set-upstream origin $(git rev-parse --abbrev-ref HEAD)",
                "git push origin \"$X:main\"",
            ],
            RUNTIME_VALUE,
        );
        assert_rail_only_under_rails(&["git push origin \"+feature/$X\"", "git push origin \":$X\""], REWRITES);
        assert_rail_only_under_rails(
            &[
                "GIT_SSH_COMMAND=\"ssh -i $KEY\" git push",
                "GIT_SSH_COMMAND='ssh -i $HOME/x;./evil' git push",
                "GIT_SSH_COMMAND='ssh -i $HOMEX/k' git push",
                "GIT_SSH_COMMAND='ssh -i $HOME/$K' git push",
                "GIT_SSH_COMMAND='ssh -o ProxyCommand=$HOME/x' git push",
            ],
            REMOTE_PROGRAM,
        );
        assert!(risk("GIT_SSH_COMMAND='$HOME/ssh' git push").is_some());
    }

    // GRAFT-0215, SPEC-0006 AC432: a quoted expansion with a fixed literal
    // start is still several words when it is `$@`, `$*`, an array's
    // `[@]`/`[*]` or an indirect `${!…}`. Measured with git 2.43: `A=(y
    // +keep); git push origin "feature/${A[@]}"` force-pushed `keep`.
    #[test]
    fn quoted_list_expansions_in_refspecs_ask() {
        assert_rail_only_under_rails(
            &[
                "A=(y +keep); git push origin \"feature/${A[@]}\"",
                "read -ra A <<< \"y +keep\"; git push origin \"feature/${A[@]}\"",
                "A=y; A+=(+keep); git push origin \"feature/${A[@]}\"",
                "declare -a A=(y +keep); git push origin \"feature/${A[@]}\"",
                "N='A[@]'; A=(y +keep); git push origin \"feature/${!N}\"",
                "git push origin \"feature/${A[*]}\"",
                "git push origin \"feature/${!A[@]}\"",
                "git push origin \"feature/${!N}\"",
                "git push origin \"x$@\"",
                "git push origin \"x$*\"",
                "git push origin \"x${@:2}\"",
                "git push origin \"feature/${X:-$@}\"",
                "git send-pack r \"x$@\"",
                // A nameref turns a plain `$R` into a list (review fix,
                // iteration 918; measured with bash 5.2 and git: `keep` was
                // force-pushed).
                "A=(y +keep); declare -n R='A[@]'; git push origin \"feature/$R\"",
                "typeset -gn R=A; git push origin \"feature/${R}\"",
                "builtin declare -rn R='A[@]' && git push origin \"feature/$R\"",
            ],
            RUNTIME_VALUE,
        );
        // `declare -a` or `local x` declares no nameref.
        for cmd in
            ["declare -a A=(y); git push origin \"feature/$NAME\"", "local x=1; git push origin \"feature/$NAME\""]
        {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
        // Positional parameters the line sets are read as their words.
        assert_rail_only_under_rails(&["set -- y +keep; git push origin \"x$@\""], REWRITES);
        // Asked already, for the uninspectable element assignment.
        assert!(risk("A[1]=+keep; git push origin \"feature/${A[@]}\"").is_some());
        for cmd in ["git push origin \"feature/$NAME\"", "git push origin \"feature/${#A[@]}x\""] {
            assert_eq!(risk(cmd), None, "{cmd} should not ask");
        }
    }

    // GRAFT-0215, SPEC-0006 AC433: under `protected_push`, a refspec whose
    // destination is only known when it runs (`"HEAD:$B"` with `B=main`,
    // `"feature/$X"` with `X=x:main`) may name a protected branch.
    #[test]
    fn protected_push_asks_for_a_runtime_destination() {
        for cmd in [
            "git push origin \"HEAD:$B\"",
            "git push origin \"HEAD:refs/heads/$B\"",
            "git push origin \"feature/$X\"",
            "git push -u origin \"feature/${NAME}\"",
            "git push origin feature/x \"fix/$(cat id)\"",
        ] {
            assert_eq!(protected_risk(cmd), Some(PROTECTED), "{cmd} should ask");
            assert_eq!(risk(cmd), None, "{cmd}: not asked without protected_push");
        }
        assert_eq!(protected_risk("git push origin \"feature/$X:main\""), Some(PROTECTED));
        for cmd in ["git push origin \"feature/$X:feature/x\"", "git push origin feature/x"] {
            assert_eq!(protected_risk(cmd), None, "{cmd} should not ask");
        }
    }

    #[test]
    fn declares_clean_room_provenance() {
        let info = GitHistoryRails::default().info().clone();
        assert_eq!(info.id, "git_history_rails");
        assert_eq!(info.provenance.origin, Origin::CleanRoom);
        assert_eq!(info.provenance.harness, Some("mistral-vibe"));
        assert_eq!(info.provenance.license, Some("Apache-2.0"));
        assert_eq!(info.provenance.graft, Some("GRAFT-0215"));
    }
}

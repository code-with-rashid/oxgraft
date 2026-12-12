//! The `oxgraft` command (SPEC-0004).

mod agents;
mod commands;
mod config;
mod indicator;
mod profiles;
mod render;
mod restrict;
mod secrets;
mod stdout;
mod suggest;
mod trust;
mod unattended;

use std::io::{BufRead, IsTerminal, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use oxgraft_core::{
    Agent, AgentConfig, Answer, Approver, Available, Fixed, Profile, Restrictions, Rubric, Session, Status, Toolkit,
};
use oxgraft_protocol::Event;
use oxgraft_seams::Action;
use serde_json::Value;

/// Oxgraft: the best of every coding agent, grafted into one.
#[derive(Debug, Parser)]
#[command(name = "oxgraft", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    common: Common,
}

#[derive(Debug, Clone, clap::Args)]
struct Common {
    /// Model as provider/model (e.g. anthropic/claude-opus-5-5, openai/<model>, ollama/<model>) or mock:<script.json>.
    #[arg(long, short = 'm', global = true)]
    model: Option<String>,
    /// Profile name (default, baseline, ci, or profiles/<name>.toml) or path to a .toml file.
    #[arg(long, short = 'p', global = true)]
    profile: Option<String>,
    /// Anthropic effort level: low, medium, high, xhigh, max (or none).
    #[arg(long, global = true)]
    effort: Option<String>,
    /// Maximum model turns per task.
    #[arg(long, global = true)]
    max_turns: Option<u32>,
    /// Approve every `ask` action without prompting (deny rules still apply). Risky
    /// shell commands (pipe-to-shell, `rm -rf`, sudo, raw disk …) are still declined.
    #[arg(long, short = 'y', global = true)]
    yes: bool,
    /// With `--yes`, also approve risky shell commands. Only for disposable sandboxes.
    #[arg(long, global = true, requires = "yes")]
    yes_risky: bool,
    /// Approval mode: read-only, suggest (default), auto-edit, full-auto.
    #[arg(long, global = true)]
    mode: Option<String>,
    /// Extra instructions added to the system prompt for this run.
    #[arg(long, global = true, value_name = "TEXT")]
    append_system_prompt: Option<String>,
    /// Allow a tool without asking for this run: `TOOL` or `TOOL:PATTERN`, e.g.
    /// `bash:cargo *` (repeatable; deny rules still win).
    #[arg(long = "allow-tool", global = true, value_name = "TOOL[:PATTERN]")]
    allow_tool: Vec<String>,
    /// Deny a tool for this run: `TOOL` or `TOOL:PATTERN` (repeatable).
    #[arg(long = "deny-tool", global = true, value_name = "TOOL[:PATTERN]")]
    deny_tool: Vec<String>,
    /// Plan only: read-only mode, and the model returns a step-by-step plan
    /// instead of changing anything. Carry it out with `--resume last --mode suggest`.
    #[arg(long, global = true, conflicts_with = "mode")]
    plan: bool,
    /// Workspace directory (default: current directory).
    #[arg(long, global = true)]
    cwd: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run one task and exit.
    Run {
        /// The task. Reads stdin if omitted.
        task: Vec<String>,
        /// Stream protocol events as JSON lines on stdout.
        #[arg(long)]
        json: bool,
        /// Continue a saved session (id from `oxgraft sessions`, or `last`).
        #[arg(long)]
        resume: Option<String>,
        /// Don't accept "done" until this command passes (e.g. "cargo test"); its
        /// failures go back to the model, up to 3 times.
        #[arg(long)]
        until: Option<String>,
        /// Before accepting "done", a separate grader model call checks the diff and
        /// final answer against these criteria (one per line); failures go back to
        /// the model, up to 3 times.
        #[arg(long, value_name = "FILE")]
        rubric: Option<PathBuf>,
        /// Start a new session from a copy of another's history: `ID`, or `ID@N` to
        /// keep its first N messages (N must follow a finished reply).
        #[arg(long, conflicts_with = "resume")]
        fork: Option<String>,
        /// Print only the final answer on stdout (no streaming or tool activity);
        /// errors still go to stderr.
        #[arg(long, short = 'q', conflicts_with = "json")]
        quiet: bool,
        /// Also write the final answer to this file.
        #[arg(long, value_name = "FILE")]
        output_last_message: Option<PathBuf>,
        /// Run in a new git worktree on branch `oxgraft/<id>`, leaving your checkout
        /// untouched; merge the branch afterwards if you like the result.
        #[arg(long, conflicts_with_all = ["resume", "fork"])]
        worktree: bool,
        /// The final answer must be a JSON object matching this JSON schema file;
        /// it is printed as compact JSON (pair with --quiet for scripts).
        #[arg(long, value_name = "FILE")]
        output_schema: Option<PathBuf>,
        /// Don't save the session (and take no checkpoints): nothing is written
        /// under .oxgraft/sessions, so the run can't be resumed.
        #[arg(long, conflicts_with = "worktree")]
        ephemeral: bool,
        /// Attach an image (PNG, JPEG, GIF or WebP, at most 3.75 MiB and 8000 px a side) from the workspace
        /// to the task; repeat for more. The `read` approval rules apply.
        #[arg(long = "image", short = 'i', value_name = "PATH")]
        images: Vec<String>,
    },
    /// Interactive session (the default when no command is given).
    Chat {
        /// Continue a saved session (id or `last`).
        #[arg(long)]
        resume: Option<String>,
        /// Start a new session from a copy of another's history: `ID`, or `ID@N` to
        /// keep its first N messages (N must follow a finished reply).
        #[arg(long, conflicts_with = "resume")]
        fork: Option<String>,
        /// Read approval answers from piped stdin, interleaved with messages
        /// (for scripted tests; SPEC-0004 AC51). Without it, approvals are
        /// declined when stdin is not a terminal, as in `run`.
        #[arg(long, hide = true)]
        approvals_from_stdin: bool,
    },
    /// List saved sessions in this workspace.
    Sessions {
        /// One JSON object per session (id, created, title, model, profile, counts).
        #[arg(long)]
        json: bool,
    },
    /// Restore files changed by a session (default: the latest).
    Undo { id: Option<String> },
    /// Show the settings in effect here, after every config layer, and where they came from.
    Config,
    /// Trust this workspace's hooks, MCP servers, rules and agents again after reviewing
    /// a change (it must be in `trusted_workspaces`; records their fingerprint).
    Trust,
    /// What a session changed since it started, as a patch (default: the latest).
    Diff { id: Option<String> },
    /// Token use per model across this workspace's sessions.
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Approval history tools.
    Approvals {
        #[command(subcommand)]
        action: ApprovalsAction,
    },
    /// Notes saved with the `remember` tool (`memory = true`): list, forget or
    /// clear them. They are kept in the user data dir, never in the workspace.
    Memory {
        /// The global list rather than the one configured for this workspace.
        #[arg(long)]
        global: bool,
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Worktrees kept by writing subagents (`writing_subagents = true`):
    /// list them, apply one's changes to the workspace, or discard it.
    Worktree {
        #[command(subcommand)]
        action: WorktreeAction,
    },
    /// Delete old sessions in this workspace, keeping the newest ones.
    Prune {
        /// How many sessions to keep.
        #[arg(long, default_value_t = 50)]
        keep: usize,
        /// Only list what would be deleted.
        #[arg(long)]
        dry_run: bool,
    },
    /// Write a session as a Markdown transcript (default: the latest session).
    Export {
        id: Option<String>,
        /// Write to this file instead of stdout.
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
    },
    /// List a session's workspace checkpoints (default: the latest session).
    Checkpoints { id: Option<String> },
    /// Put the workspace back to checkpoint N of a session (see `oxgraft checkpoints`).
    Restore {
        /// Checkpoint number; 0 is the state when the session started.
        number: usize,
        #[arg(long, default_value = "last")]
        session: String,
        /// Put back only the paths the agent's turns changed after N (shell
        /// changes included; a path changed while an agent's shell command
        /// ran counts as the agent's); leave the other paths as they are.
        #[arg(long)]
        only_agent: bool,
        /// With --only-agent: also restore paths both you and the agent changed.
        #[arg(long, requires = "only_agent")]
        force: bool,
    },
    /// Check the setup: model and credentials, shell, sandbox, git, skills, MCP, config.
    Doctor {
        /// Also send two tiny requests to the model: a plain reply (credentials,
        /// streaming) and a tool call (whether the model can use tools at all).
        #[arg(long)]
        live: bool,
    },
    /// Have the agent study this repository and write (or improve) AGENTS.md.
    Init {
        #[arg(long)]
        json: bool,
    },
    /// Show supported providers and how to configure them.
    Models,
    /// List every strategy and where it was learned from.
    Strategies {
        #[arg(long)]
        json: bool,
    },
    /// Validate a profile (a .toml path or a built-in name) and print the session preamble it would produce.
    Profile {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run a tiny MCP server over stdio (for tests and MCP setup checks).
    #[command(name = "__mcp-fixture", hide = true)]
    McpFixture,
    /// Run a tiny language server over stdio (for tests of the `diagnostics` tool).
    #[command(name = "__lsp-fixture", hide = true)]
    LspFixture,
}

const INIT_TASK: &str = "Study this repository and write AGENTS.md at its root: concise instructions for coding \
agents working here. Cover: what the project is (2-3 sentences); the layout (key directories and what lives in them); \
exact commands to install, build, test, lint and run (verify each one you can by running it); code conventions you can \
see in the code; and anything surprising a newcomer would get wrong. If AGENTS.md already exists, read it first and \
improve it rather than replacing good content. Keep it under 150 lines; no generic advice.";

/// Plan mode instructions (GRAFT-0070, after Claude Code's plan mode).
const PLAN_INSTRUCTIONS: &str = "PLAN MODE: do not change anything (edits and commands are disabled). Explore with \
the read-only tools, then reply with a concise plan: the goal, the files to change and how, the risks, and how the \
change will be verified, as numbered steps. The user will review it and continue the session to carry it out.";

/// Providers that run on the user's machine, with small default context windows.
const LOCAL_PROVIDERS: &[&str] = &["ollama", "lmstudio"];
/// Compaction window assumed for local providers unless `context_window` is set.
const LOCAL_CONTEXT_WINDOW: u64 = 32_768;

/// Exit codes (SPEC-0004 AC2).
const EXIT_ERROR: u8 = 1;
const EXIT_USAGE: u8 = 2;
const EXIT_STOPPED: u8 = 3;
/// A run whose stdout reader went away (GRAFT-0216, SPEC-0004 AC88): 128 + SIGPIPE,
/// the status a shell reports for a writer killed by a closed pipe.
const EXIT_STDOUT_CLOSED: u8 = 141;

fn available() -> Available {
    available_with(Vec::new(), &[], None, false)
}

/// A new git worktree for a run (GRAFT-0102, after Claude Code's `--worktree`):
/// `.oxgraft/worktrees/<id>` on branch `oxgraft/<id>` from the current HEAD.
fn create_worktree(ws: &Path) -> Result<(PathBuf, String), String> {
    oxgraft_core::worktree::add(ws, "--worktree").map(|(path, branch, _)| (path, branch))
}

/// Commit everything in a worktree made by `run --worktree`. Ok(false) = nothing
/// to commit. Uses the user's git identity, falling back to a neutral one.
fn commit_worktree(path: &Path, title: &str) -> Result<bool, String> {
    oxgraft_core::worktree::commit_all(path, title)
}

/// Rules from `--allow-tool` / `--deny-tool` (GRAFT-0097, after Claude Code's
/// `--allowedTools` / `--disallowedTools`): `TOOL` or `TOOL:PATTERN`. Added last,
/// so they beat mode and config allows; any deny still wins over any allow.
fn flag_rules(allow: &[String], deny: &[String]) -> Vec<oxgraft_strategies::approval::Rule> {
    use oxgraft_seams::Decision;
    use oxgraft_strategies::approval::Rule;
    let parse = |spec: &str, d: Decision| {
        let (tool, pattern) = spec.split_once(':').unwrap_or((spec, "*"));
        // Tool names are lowercase (`bash`, `web_fetch`); accept `Bash` too.
        let rule = Rule::new(&tool.trim().to_ascii_lowercase(), pattern.trim(), d);
        if d == Decision::Deny { rule.because("denied for this run with --deny-tool") } else { rule }
    };
    allow.iter().map(|a| parse(a, Decision::Allow)).chain(deny.iter().map(|d| parse(d, Decision::Deny))).collect()
}

/// Approval modes, in order of autonomy.
const MODES: &[&str] = &["read-only", "suggest", "auto-edit", "full-auto"];

/// Rules for an approval mode (GRAFT-0052, after Codex's suggest / auto-edit /
/// full-auto and read-only modes). They sit between the built-in defaults and the
/// user's own rules, so explicit rules still win. Protected paths and risk rails
/// apply in every mode.
fn mode_rules(mode: &str) -> Result<Vec<oxgraft_strategies::approval::Rule>, String> {
    use oxgraft_seams::Decision::{Allow, Deny};
    use oxgraft_strategies::approval::Rule;
    let why = "read-only mode: describe the change instead, or rerun with --mode suggest";
    Ok(match mode {
        "suggest" => Vec::new(),
        "read-only" => {
            ["edit", "write", "bash", "mcp__*"].iter().map(|t| Rule::new(t, "*", Deny).because(why)).collect()
        }
        "auto-edit" => vec![Rule::new("edit", "*", Allow), Rule::new("write", "*", Allow)],
        "full-auto" => {
            vec![Rule::new("edit", "*", Allow), Rule::new("write", "*", Allow), Rule::new("bash", "*", Allow)]
        }
        other => {
            return Err(format!("unknown approval mode `{other}`: use read-only, suggest, auto-edit or full-auto"));
        }
    })
}

/// `oxgraft memory` (GRAFT-0170).
#[derive(Subcommand, Debug)]
enum MemoryAction {
    /// List saved notes, numbered as `forget` takes them.
    List,
    /// Remove note N.
    Forget { number: usize },
    /// Remove every note in this list.
    Clear,
}

/// `oxgraft worktree` (GRAFT-0176).
#[derive(Subcommand, Debug)]
enum WorktreeAction {
    /// List the subagent worktrees kept in this workspace, with their changes.
    List,
    /// Apply a worktree's changes to the workspace (all or nothing), then remove it.
    Apply { id: String },
    /// Remove a worktree and its branch without applying anything.
    Discard { id: String },
}

/// `oxgraft worktree list|apply|discard` (GRAFT-0176).
fn worktree_command(common: &Common, action: WorktreeAction) -> CliResult {
    let ws = workspace(common)?;
    match action {
        WorktreeAction::List => {
            let all = oxgraft_core::worktree::list(&ws);
            if all.is_empty() {
                println!("no subagent worktrees");
            }
            for entry in all {
                match entry {
                    Ok(c) => {
                        // Worktree records are workspace content (SPEC-0004 AC54).
                        let e = render::escape_for_display;
                        let label =
                            if c.record.label.is_empty() { String::new() } else { format!(" {}", e(&c.record.label)) };
                        println!("{} ({}){label}: {}", e(&c.record.id), e(&c.record.created), c.summary());
                    }
                    Err((id, e)) => println!("{}: {}", render::escape_for_display(&id), render::escape_lines(&e)),
                }
            }
            Ok(0)
        }
        WorktreeAction::Apply { id } => {
            let changes = oxgraft_core::worktree::apply(&ws, &id).map_err(|e| (EXIT_ERROR, e))?;
            println!("applied worktree {id} to the workspace and removed it: {}", changes.summary());
            Ok(0)
        }
        WorktreeAction::Discard { id } => {
            oxgraft_core::worktree::discard(&ws, &id).map_err(|e| (EXIT_ERROR, e))?;
            println!("discarded worktree {id}");
            Ok(0)
        }
    }
}

/// Strategies, with user-configured approval rules appended to the defaults.
#[derive(Subcommand, Debug)]
enum ApprovalsAction {
    /// Propose allow rules for shell commands you approved by hand most often in
    /// this workspace's sessions (GRAFT-0164). Prints TOML; changes nothing.
    Suggest {
        /// Only propose prefixes approved at least this many times.
        #[arg(long, default_value_t = 3)]
        min: usize,
    },
}

/// GRAFT-0170: tell the user when saved notes will open the session.
fn memory_notice(config: &AgentConfig) -> Option<String> {
    let n = config.memory.as_ref()?.entries().ok()?.len();
    (n > 0).then(|| format!("memory: {n} saved note(s) will be shown to the model (see `oxgraft memory list`)"))
}

/// `oxgraft memory list|forget N|clear` (GRAFT-0170): the user's side of the
/// notes the model proposes. Uses the configured scope unless `--global`.
fn memory_command(common: &Common, global: bool, action: MemoryAction) -> CliResult {
    let ws = workspace(common)?;
    let flags = config::Flags {
        model: None,
        profile: None,
        effort: None,
        max_turns: None,
        approval_mode: None,
        instructions: None,
    };
    let cfg = config::resolve(&ws, &flags).map_err(usage)?;
    let memory =
        oxgraft_core::memory::Memory::for_workspace(&ws, global || cfg.memory_global).map_err(|e| (EXIT_ERROR, e))?;
    let failed = |e: String| (EXIT_ERROR, e);
    match action {
        MemoryAction::List => {
            let entries = memory.entries().map_err(failed)?;
            println!(
                "{} note(s) of at most {} · {} · {}",
                entries.len(),
                oxgraft_core::memory::MAX_ENTRIES,
                memory.scope(),
                memory.path().display()
            );
            for (i, e) in entries.iter().enumerate() {
                println!("{:>3}. {}  ({})", i + 1, render::escape_for_display(&e.text), e.saved);
            }
            if !cfg.memory {
                println!("memory is off here: set `memory = true` in the user config to use these notes");
            }
        }
        MemoryAction::Forget { number } => {
            let gone = memory.forget(number).map_err(failed)?;
            println!("forgot note {number}: {}", render::escape_for_display(&gone.text));
        }
        MemoryAction::Clear => {
            let n = memory.clear().map_err(failed)?;
            println!("removed {n} note(s) from {}", memory.scope());
        }
    }
    Ok(0)
}

/// `oxgraft approvals suggest`: what the current rules would still ask about,
/// mined from saved sessions; risk rails and destructive commands excluded.
fn approvals_suggest(common: &Common, min: usize) -> CliResult {
    let ws = workspace(common)?;
    let flags = config::Flags {
        model: common.model.as_deref(),
        profile: common.profile.as_deref(),
        effort: common.effort.as_deref(),
        max_turns: common.max_turns,
        approval_mode: if common.plan { Some("read-only") } else { common.mode.as_deref() },
        instructions: common.append_system_prompt.as_deref(),
    };
    let cfg = config::resolve(&ws, &flags).map_err(usage)?;
    let model = cfg.model.as_deref().map(|m| m.rsplit('/').next().unwrap_or(m).to_string()).unwrap_or_default();
    let (_, profile_text) =
        profiles::load(&ws, &profiles::resolve_auto(&cfg.profile, &model), cfg.trusted).map_err(usage)?;
    let profile = Profile::from_toml(&profile_text).map_err(usage)?;
    let mut rules = mode_rules(&cfg.approval_mode).map_err(usage)?;
    rules.extend(cfg.rules.clone());
    let toolkit = Toolkit::assemble(profile, available_with(rules, &[], Some(&ws), cfg.git_rails_protected_push))
        .map_err(usage)?;
    // Session files in an untrusted workspace may have come with the repository,
    // so their "approvals" prove nothing (C6 review fix, as for other workspace files).
    if !cfg.trusted {
        eprintln!(
            "oxgraft: no suggestions: this workspace is not trusted, so its saved sessions are not read (a cloned \
             repository could include made-up ones). Trust it with `oxgraft trust` first."
        );
        return Ok(0);
    }
    let sessions = Session::list(&ws);
    let commands: Vec<String> =
        sessions.iter().flat_map(|s| suggest::approved_commands(&s.messages, &s.approved_by_hand)).collect();
    let secrets = oxgraft_core::Secrets::fixed(secrets::values(std::env::vars(), &cfg.mcp_servers));
    let found = suggest::suggest(
        &commands,
        min,
        |c| {
            toolkit.approval.decide(&Action { tool: "bash".into(), resource: c.into() }) == oxgraft_seams::Decision::Ask
        },
        |c| {
            oxgraft_strategies::approval::shell_risk_in(c, &oxgraft_strategies::approval::workspace_roots(&ws))
                .is_some()
        },
        |c| secrets.mask(c),
    );
    if found.is_empty() {
        eprintln!(
            "no suggestions: no shell command prefix was approved by hand at least {min} time(s) in {} \
             saved session(s) that the current rules still ask about (only answers at an interactive prompt \
             count, and only in sessions that recorded them)",
            sessions.len()
        );
        return Ok(0);
    }
    eprintln!("# Paste what you want into .oxgraft/config.toml (nothing was changed). Risk-rail commands are");
    eprintln!("# still asked about every time; deleting, pushing and permission commands are never proposed.");
    print!("{}", suggest::render_toml(&found));
    Ok(0)
}

/// The session's scratchpad (GRAFT-0205), which the rails judge like the
/// workspace once core plans it (review fix M2, iteration 503): one per
/// process, shared by the approval policies and the approvers.
fn scratch_roots() -> &'static oxgraft_strategies::approval::ExtraRoots {
    static ROOTS: std::sync::OnceLock<oxgraft_strategies::approval::ExtraRoots> = std::sync::OnceLock::new();
    ROOTS.get_or_init(Default::default)
}

/// Whether `sandbox` confines shell commands' writes (an OS sandbox), as
/// opposed to running them with the user's full authority.
fn confines_writes(sandbox: &dyn oxgraft_seams::Sandbox) -> bool {
    let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![String::new()] };
    matches!(sandbox.confinement(&probe), oxgraft_seams::Confinement::Restricted { .. })
}

/// What core calls when it plans the session's scratchpad (GRAFT-0205). The
/// rails judge paths in it like the workspace (review fix M2, iteration
/// 503) only when `confined`: the rails judge the scratchpad lexically, so
/// a link planted there in an earlier call (`ln -s ~ $PAD/h`) leads a
/// delete out of it, which only the OS sandbox stops (review fix M3,
/// iteration 512). The OS sandbox protects no names in it (review fix C1,
/// iteration 509).
fn scratch_notify(confined: bool) -> oxgraft_core::scratchpad::Notify {
    oxgraft_core::scratchpad::Notify(std::sync::Arc::new(move |dir| {
        scratch_roots().set(&dir.filter(|_| confined).into_iter().collect::<Vec<_>>());
        oxgraft_tools::set_sandbox_scratchpad(dir);
    }))
}

/// `sandbox_network`: hosts sandboxed commands may reach through the egress
/// proxy (GRAFT-0174); empty leaves every sandbox as it is. `ws`: the
/// workspace shell commands run in, so the target rails read an absolute path
/// into it as inside (review fix 376). `git_protected_push`: the
/// `git_history_rails` strategy also asks before pushes to protected
/// branches (GRAFT-0215, `git_rails_protected_push`).
fn available_with(
    rules: Vec<oxgraft_strategies::approval::Rule>,
    sandbox_network: &[String],
    ws: Option<&Path>,
    git_protected_push: bool,
) -> Available {
    let ordered = |rules| {
        let policy = oxgraft_strategies::approval::OrderedRules::with_extra(rules);
        match ws {
            Some(ws) => policy.in_workspace(ws).with_extra_roots(scratch_roots().clone()),
            None => policy,
        }
    };
    Available {
        edit_formats: oxgraft_strategies::edit_formats(),
        contexts: oxgraft_strategies::contexts(),
        approvals: vec![
            Box::new(ordered(rules.clone())),
            Box::new(oxgraft_strategies::approval::InertReads::new(ordered(rules.clone()))),
            Box::new(
                oxgraft_strategies::approval::GitHistoryRails::new(ordered(rules)).protected_push(git_protected_push),
            ),
            Box::new(oxgraft_strategies::approval::AllowAll),
        ],
        sandboxes: oxgraft_strategies::sandboxes()
            .into_iter()
            .map(|s| oxgraft_strategies::sandbox::NetworkAllowlist::wrap(s, sandbox_network))
            .collect(),
    }
}

/// Repeatable options accepted both before and after the subcommand. clap's
/// `global` args let the subcommand's values replace the top-level ones, which
/// would drop a `--deny-tool` (review fix), so these are defined at both levels
/// under different ids and combined.
/// (top-level id, subcommand-level id).
const REPEATABLE_SHARED: &[(&str, &str)] = &[("allow_tool", "allow_tool__sub"), ("deny_tool", "deny_tool__sub")];

fn cli_command() -> clap::Command {
    let cmd = Cli::command();
    let args: Vec<clap::Arg> = REPEATABLE_SHARED
        .iter()
        .filter_map(|(id, sub)| cmd.get_arguments().find(|a| a.get_id() == *id).map(|a| a.clone().id(*sub)))
        .collect();
    let cmd = REPEATABLE_SHARED.iter().fold(cmd, |cmd, (id, _)| cmd.mut_arg(*id, |a| a.global(false)));
    cmd.mut_subcommands(|sc| args.iter().fold(sc, |sc, a| sc.arg(a.clone())))
}

fn parse_cli(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Cli, clap::Error> {
    let mut cmd = cli_command();
    let matches = cmd.try_get_matches_from_mut(args)?;
    let mut cli = Cli::from_arg_matches(&matches).map_err(|e| e.format(&mut cmd))?;
    if let Some((_, sub)) = matches.subcommand() {
        let values = |id: &str| sub.get_many::<String>(id).into_iter().flatten().cloned().collect::<Vec<_>>();
        cli.common.allow_tool.extend(values("allow_tool__sub"));
        cli.common.deny_tool.extend(values("deny_tool__sub"));
    }
    Ok(cli)
}

/// SIGTERM and SIGHUP (review fix): stop background commands and running
/// checks and hooks (review fix 360), whose process groups would otherwise
/// outlive us, and exit at once with 128 + signal. They
/// are not an interrupt like Ctrl-C (SIGINT, handled by `ctrlc`).
#[cfg(unix)]
fn stop_on_termination() {
    use signal_hook::consts::{SIGHUP, SIGTERM};
    match signal_hook::iterator::Signals::new([SIGTERM, SIGHUP]) {
        Ok(mut signals) => {
            std::thread::spawn(move || {
                if let Some(signal) = signals.forever().next() {
                    oxgraft_tools::background::kill_all();
                    // Checks and hooks run in their own process group (review fix 360).
                    oxgraft_core::hooks::stop_running_checks();
                    std::process::exit(128 + signal);
                }
            });
        }
        Err(e) => render::warn(format_args!("cannot handle SIGTERM/SIGHUP: {e}")),
    }
}

fn main() -> ExitCode {
    // Inside the OS sandbox: relay the command's proxy connections to the
    // egress proxy's socket (GRAFT-0174). Nothing else runs in this mode.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == oxgraft_tools::sandbox_net::FORWARD_ARG) {
        std::process::exit(oxgraft_tools::sandbox_net::forward_main(&args[2..]));
    }
    // Opened now, so an upgrade during the session can't take it away (review fix 292).
    oxgraft_tools::sandbox_net::set_current_forwarder();
    let cli = parse_cli(args).unwrap_or_else(|e| e.exit());
    #[cfg(unix)]
    stop_on_termination();
    let result = dispatch(cli);
    // Stdio MCP servers still stopping (GRAFT-0218) are waited for, bounded,
    // so none outlives Oxgraft (SPEC-0002 AC134).
    oxgraft_tools::mcp::stop_servers();
    match result {
        Ok(code) => ExitCode::from(code),
        Err((code, message)) => {
            eprintln!("oxgraft: {}", render::escape_lines(&message));
            // A command that failed after its output stopped says that too,
            // once (SPEC-0004 AC90); the failure keeps its code.
            ExitCode::from(stdout_stopped(code, ""))
        }
    }
}

type CliResult = Result<u8, (u8, String)>;

/// Where hooks and MCP servers (all from the user config) start in an untrusted
/// workspace (review fixes, SPEC-0005 AC75-AC78): in a private, empty directory
/// made for this run (never the home directory, never the workspace), unless
/// the entry says `cwd = "workspace"`. In a trusted workspace everything starts
/// in the workspace, as before. Dropping the plan removes the directory.
struct StartPlan {
    trusted: bool,
    dir: Option<oxgraft_core::hooks::PrivateStartDir>,
    /// Why no private directory could be made: entries that would need it are
    /// skipped with a warning, and the session starts without them.
    error: Option<String>,
}

impl StartPlan {
    fn new(cfg: &config::Config, ws: &Path) -> Self {
        let needs_dir = !cfg.trusted
            && (cfg.hooks.iter().any(|h| h.cwd.is_none())
                || cfg.mcp_servers.values().any(|s| s.url.is_none() && s.cwd.is_none()));
        let (dir, error) = if needs_dir {
            match oxgraft_core::hooks::PrivateStartDir::create(ws) {
                Ok(d) => (Some(d), None),
                Err(e) => (None, Some(e)),
            }
        } else {
            (None, None)
        };
        StartPlan { trusted: cfg.trusted, dir, error }
    }

    /// Where `hook` starts: `None` is the workspace with the normal `PATH`
    /// (trusted); `Some(dir)` is `dir` with the filtered `PATH`; an error skips it.
    fn hook(&self, ws: &Path, hook: &oxgraft_core::hooks::Hook) -> Result<Option<PathBuf>, String> {
        if self.trusted {
            return Ok(None);
        }
        if hook.cwd == Some(oxgraft_core::hooks::StartCwd::Workspace) {
            return Ok(Some(ws.to_path_buf()));
        }
        match (&self.dir, &self.error) {
            (Some(d), _) => Ok(Some(d.path().to_path_buf())),
            (None, e) => Err(format!(
                "hook `{}` skipped: {}",
                short(&hook.command),
                e.as_deref().unwrap_or("no private start directory")
            )),
        }
    }

    /// As [`Self::hook`], for an MCP server. A stdio server whose arguments
    /// hold a relative path is refused rather than re-rooted (SPEC-0005 AC77).
    fn server<'a>(
        &'a self,
        ws: &'a Path,
        name: &str,
        server: &oxgraft_tools::mcp::ServerConfig,
    ) -> Result<Option<&'a Path>, String> {
        if self.trusted || server.url.is_some() {
            return Ok(None);
        }
        if server.cwd == Some(oxgraft_tools::mcp::StartCwd::Workspace) {
            return Ok(Some(ws));
        }
        if let Some(arg) = oxgraft_tools::mcp::relative_path_arg(server, ws) {
            return Err(format!(
                "MCP server `{name}` not started: its argument `{arg}` is a relative path, and in this untrusted \
                 workspace it would start in a private empty directory, not the workspace. Use an absolute path, add \
                 `cwd = \"workspace\"` to [mcp_servers.{name}] in your user config to run it in the workspace (the \
                 repository can then supply what it runs), or add this workspace to `trusted_workspaces`"
            ));
        }
        match (&self.dir, &self.error) {
            (Some(d), _) => Ok(Some(d.path())),
            (None, e) => {
                Err(format!("MCP server `{name}` skipped: {}", e.as_deref().unwrap_or("no private start directory")))
            }
        }
    }

    /// The one notice naming what starts in the private directory (SPEC-0005 AC76).
    fn notice(&self, cfg: &config::Config) -> Option<String> {
        let dir = self.dir.as_ref()?;
        let hooks: Vec<String> =
            cfg.hooks.iter().filter(|h| h.cwd.is_none()).map(|h| format!("`{}`", short(&h.command))).collect();
        let servers: Vec<String> = cfg
            .mcp_servers
            .iter()
            .filter(|(_, s)| s.url.is_none() && s.cwd.is_none())
            .map(|(n, _)| format!("`{n}`"))
            .collect();
        let mut what = Vec::new();
        if !hooks.is_empty() {
            what.push(format!("hooks {}", hooks.join(", ")));
        }
        if !servers.is_empty() {
            what.push(format!("MCP servers {}", servers.join(", ")));
        }
        if what.is_empty() {
            return None;
        }
        Some(format!(
            "this workspace is not trusted, so your {} start in a private empty directory ({}, removed afterwards), \
             not the workspace; hooks get the workspace in OXGRAFT_WORKSPACE. To run one in the workspace, add \
             `cwd = \"workspace\"` to it in your user config (the repository can then supply what it runs), or add \
             this workspace to `trusted_workspaces`",
            what.join(" and "),
            dir.path().display()
        ))
    }
}

/// A hook command for a message: its first line, at most 40 characters.
fn short(command: &str) -> String {
    let line = command.lines().next().unwrap_or("").trim();
    if line.chars().count() > 40 || command.trim().lines().nth(1).is_some() {
        format!("{}…", line.chars().take(40).collect::<String>())
    } else {
        line.to_string()
    }
}

fn usage(e: impl std::fmt::Display) -> (u8, String) {
    (EXIT_USAGE, e.to_string())
}

fn workspace(common: &Common) -> Result<PathBuf, (u8, String)> {
    let dir = match &common.cwd {
        Some(d) => d.clone(),
        None => std::env::current_dir().map_err(usage)?,
    };
    dir.canonicalize().map_err(|e| usage(format!("workspace {}: {e}", dir.display())))
}

fn dispatch(cli: Cli) -> CliResult {
    let common = cli.common.clone();
    match cli.command {
        None => chat(&common, None, None, false),
        Some(Command::Chat { resume, fork, approvals_from_stdin }) => chat(&common, resume, fork, approvals_from_stdin),
        Some(Command::Run {
            task,
            json,
            resume,
            fork,
            until,
            rubric,
            quiet,
            output_last_message,
            output_schema,
            worktree,
            ephemeral,
            images,
        }) => {
            // GRAFT-0163: from the command line only, like --until; read before the run.
            let rubric = match rubric {
                Some(path) => {
                    let text = std::fs::read_to_string(&path).map_err(|e| usage(format!("{}: {e}", path.display())))?;
                    Some(Rubric::parse(&text).map_err(|e| usage(format!("{}: {e}", path.display())))?)
                }
                None => None,
            };
            let schema = match output_schema {
                Some(path) => {
                    let text = std::fs::read_to_string(&path).map_err(|e| usage(format!("{}: {e}", path.display())))?;
                    Some(serde_json::from_str::<Value>(&text).map_err(|e| usage(format!("{}: {e}", path.display())))?)
                }
                None => None,
            };
            let output =
                RunOutput { json, quiet, last_message: output_last_message, schema, ephemeral, rubric, images };
            if worktree {
                let ws = workspace(&common)?;
                let (path, branch) = create_worktree(&ws).map_err(|e| (EXIT_ERROR, e))?;
                if !json && !quiet {
                    eprintln!("working in {} on branch {branch}", path.display());
                }
                let mut common = common.clone();
                common.cwd = Some(path.clone());
                let title: String = task.join(" ").lines().next().unwrap_or("").chars().take(60).collect();
                let result = run(&common, task, output, None, None, until);
                // Commit what the run changed, so the branch can be merged (review fix).
                let committed = commit_worktree(&path, &title);
                if !json && !quiet {
                    match committed {
                        Ok(true) => eprintln!(
                            "worktree {} on branch {branch}: review with `git diff HEAD...{branch}`, merge with \
                             `git merge {branch}`, discard with `git worktree remove --force {}` and `git branch -D {branch}`",
                            path.display(),
                            path.display()
                        ),
                        Ok(false) => eprintln!(
                            "worktree {} on branch {branch}: no changes; remove with `git worktree remove {}` and \
                             `git branch -D {branch}`",
                            path.display(),
                            path.display()
                        ),
                        Err(e) => eprintln!(
                            "worktree {} on branch {branch}: could not commit the changes: {e}",
                            path.display()
                        ),
                    }
                }
                return result;
            }
            run(&common, task, output, resume, fork, until)
        }
        Some(Command::Sessions { json }) => {
            let ws = workspace(&common)?;
            let (sessions, skipped) = Session::list_reporting(&ws);
            skipped.iter().for_each(render::warn);
            if json {
                for s in &sessions {
                    let line = serde_json::json!({
                        "id": s.id,
                        "created": s.created,
                        "title": s.title,
                        "model": s.model,
                        "profile": s.profile,
                        "messages": s.messages.len(),
                        "files_changed": s.changed_files.len(),
                        "checkpoints": s.checkpoints.len(),
                        "input_tokens": s.usage.input_tokens,
                        "output_tokens": s.usage.output_tokens,
                        "cached_input_tokens": s.usage.cached_input_tokens,
                        "cache_misses": s.cache_misses,
                        "harness_cache_misses": s.harness_cache_misses,
                        "forked_from": s.forked_from,
                    });
                    println!("{line}");
                }
                return Ok(0);
            }
            if sessions.is_empty() {
                println!("no sessions in {}", ws.display());
            }
            // Session files are workspace content: a planted title must not reach
            // the terminal as escape sequences (review fix, SPEC-0004 AC54).
            for s in sessions {
                println!(
                    "{}  {:<28} {:>3} msgs  {:>6} files changed  {}",
                    render::escape_for_display(&s.id),
                    render::escape_for_display(&s.model),
                    s.messages.len(),
                    s.changed_files.len(),
                    render::escape_for_display(&s.title)
                );
            }
            Ok(0)
        }
        Some(Command::Undo { id }) => {
            let ws = workspace(&common)?;
            let session = load_session(&ws, id.as_deref().unwrap_or("last"))?;
            if session.changed_files.is_empty() {
                println!("session {} changed no files", render::escape_for_display(&session.id));
            }
            // SPEC-0004 AC50: refused as a whole if any record leaves the workspace.
            for line in session.undo(&ws).map_err(|e| (EXIT_ERROR, e))? {
                println!("{}", render::escape_for_display(&line));
            }
            Ok(0)
        }
        Some(Command::Config) => {
            let ws = workspace(&common)?;
            let flags = config::Flags {
                model: common.model.as_deref(),
                profile: common.profile.as_deref(),
                effort: common.effort.as_deref(),
                max_turns: common.max_turns,
                approval_mode: if common.plan { Some("read-only") } else { common.mode.as_deref() },
                instructions: common.append_system_prompt.as_deref(),
            };
            let cfg = config::resolve(&ws, &flags).map_err(usage)?;
            for line in describe_config(&ws, &cfg) {
                println!("{}", render::escape_lines(&line));
            }
            Ok(0)
        }
        Some(Command::Trust) => {
            println!("{}", config::retrust(&workspace(&common)?).map_err(usage)?);
            Ok(0)
        }
        Some(Command::Diff { id }) => {
            let ws = workspace(&common)?;
            let session = load_session(&ws, id.as_deref().unwrap_or("last"))?;
            let patch = session_diff(&ws, &session).map_err(|e| (EXIT_ERROR, e))?;
            // The patch quotes repository files: on a terminal each line is
            // escaped, as chat `/diff` shows it; piped, it is the patch as is
            // (SPEC-0004 AC79).
            if std::io::stdout().is_terminal() {
                patch.lines().for_each(|l| println!("{}", printable(l)));
            } else {
                print!("{patch}");
            }
            Ok(0)
        }
        Some(Command::Stats { json }) => {
            let ws = workspace(&common)?;
            let rows = usage_by_model(&Session::list(&ws));
            if json {
                for (model, (sessions, input, output)) in &rows {
                    println!(
                        "{}",
                        serde_json::json!({"model": model, "sessions": sessions, "input_tokens": input, "output_tokens": output})
                    );
                }
                return Ok(0);
            }
            if rows.is_empty() {
                println!("no sessions in {}", ws.display());
            }
            println!("{:<36} {:>8} {:>14} {:>14}", "MODEL", "SESSIONS", "INPUT TOKENS", "OUTPUT TOKENS");
            // Model names come from session files (SPEC-0004 AC79).
            for (model, (sessions, input, output)) in &rows {
                let model = render::escape_for_display(model);
                println!("{model:<36} {sessions:>8} {input:>14} {output:>14}");
            }
            Ok(0)
        }
        Some(Command::Approvals { action: ApprovalsAction::Suggest { min } }) => approvals_suggest(&common, min),
        Some(Command::Memory { global, action }) => memory_command(&common, global, action),
        Some(Command::Worktree { action }) => worktree_command(&common, action),
        Some(Command::Prune { keep, dry_run }) => {
            let ws = workspace(&common)?;
            let scratch = oxgraft_core::scratchpad::Settings::for_current_user();
            let (removed, problems) =
                Session::prune_in(&ws, keep, dry_run, scratch.as_ref()).map_err(|e| (EXIT_ERROR, e.to_string()))?;
            for p in problems {
                render::warn(p);
            }
            let verb = if dry_run { "would delete" } else { "deleted" };
            println!("{verb} {} session(s), keeping the newest {keep}", removed.len());
            for id in removed {
                println!("  {}", render::escape_for_display(&id.to_string()));
            }
            Ok(0)
        }
        Some(Command::Export { id, output }) => {
            let ws = workspace(&common)?;
            let session = load_session(&ws, id.as_deref().unwrap_or("last"))?;
            let text = session.to_markdown();
            match output {
                Some(path) => {
                    std::fs::write(&path, text).map_err(|e| (EXIT_ERROR, format!("{}: {e}", path.display())))?;
                    eprintln!("wrote {}", path.display());
                }
                // On a terminal, without escape sequences (SPEC-0004 AC54); piped, as saved.
                None if std::io::stdout().is_terminal() => print!("{}", render::plain(&text)),
                None => print!("{text}"),
            }
            Ok(0)
        }
        Some(Command::Checkpoints { id }) => {
            let ws = workspace(&common)?;
            let session = load_session(&ws, id.as_deref().unwrap_or("last"))?;
            for line in checkpoint_lines(&ws, &session).map_err(|e| (EXIT_ERROR, e))? {
                println!("{line}");
            }
            Ok(0)
        }
        Some(Command::Restore { number, session, only_agent, force }) => {
            let ws = workspace(&common)?;
            let mut session = load_session(&ws, &session)?;
            // A restore saves the session: never where a planted file says (SPEC-0004 AC49, AC75).
            adopt_workspace(&mut session, &ws);
            let scope = match (only_agent, force) {
                (false, _) => RestoreScope::All,
                (true, force) => RestoreScope::Agent { force },
            };
            let message = restore_checkpoint(&ws, &mut session, number, scope)?;
            // It names the checkpoint's label, from the session file (AC79).
            println!("{}", render::escape_lines(&message));
            Ok(0)
        }
        Some(Command::McpFixture) => {
            oxgraft_tools::mcp::serve_fixture();
            Ok(0)
        }
        Some(Command::LspFixture) => {
            oxgraft_tools::lsp::serve_fixture();
            Ok(0)
        }
        Some(Command::Doctor { live }) => doctor(&common, live),
        // GRAFT-0032: Claude Code's and Codex's /init, as a preset task through the normal loop.
        Some(Command::Init { json }) => {
            let output = RunOutput {
                json,
                quiet: false,
                last_message: None,
                schema: None,
                ephemeral: false,
                rubric: None,
                images: Vec::new(),
            };
            run(&common, vec![INIT_TASK.to_string()], output, None, None, None)
        }
        Some(Command::Models) => {
            render::models();
            Ok(0)
        }
        Some(Command::Strategies { json }) => {
            render::strategies(json).map_err(|e| (EXIT_ERROR, e))?;
            Ok(0)
        }
        Some(Command::Profile { path, json }) => {
            // A path, or a built-in name like `--profile` takes (workspace profiles by path,
            // since this command doesn't check workspace trust).
            let (source, text) = if path.is_file() {
                let text = std::fs::read_to_string(&path).map_err(|e| usage(format!("{}: {e}", path.display())))?;
                (path.display().to_string(), text)
            } else {
                profiles::load(std::path::Path::new("."), &path.to_string_lossy(), false).map_err(usage)?
            };
            let profile = Profile::from_toml(&text).map_err(|e| usage(format!("{source}: {e}")))?;
            let toolkit = Toolkit::assemble(profile, available()).map_err(usage)?;
            if json {
                for event in toolkit.session_preamble() {
                    println!("{}", event.to_jsonl());
                }
            } else {
                println!("profile ok: {toolkit:?}");
            }
            Ok(0)
        }
    }
}

fn load_session(ws: &Path, id: &str) -> Result<Session, (u8, String)> {
    if id == "last" {
        // SPEC-0004 AC63: never an older session in place of a newer one that was skipped.
        let (session, skipped) = Session::last(ws).map_err(usage)?;
        skipped.iter().for_each(render::warn);
        return Ok(session);
    }
    Session::load(ws, id).map_err(usage)
}

struct Setup {
    ws: PathBuf,
    toolkit: Toolkit,
    /// What built `toolkit`, so chat can build one per approval mode (GRAFT-0077).
    profile_text: String,
    user_rules: Vec<oxgraft_strategies::approval::Rule>,
    /// GRAFT-0174: hosts reachable from the sandbox through the egress proxy.
    sandbox_network: Vec<String>,
    /// GRAFT-0215: `git_history_rails` also asks before protected pushes.
    git_rails_protected_push: bool,
    /// SPEC-0006 AC435: refuse unattended shell commands without a sandbox.
    unattended_requires_sandbox: bool,
    /// SPEC-0006 AC435: what the unattended check found for the starting
    /// mode (already printed and applied to `toolkit`).
    unattended: Option<unattended::Finding>,
    /// GRAFT-0211: `chat` stops foreground commands' leftovers at session end.
    stop_leftovers: bool,
    /// GRAFT-0175: what diagnostics after edits asks; chat points it at the
    /// current approval mode.
    diagnostics_gate: Option<DiagnosticsGate>,
    mode: String,
    provider: Box<dyn oxgraft_seams::Provider>,
    model: String,
    config: AgentConfig,
    tools: Vec<Box<dyn oxgraft_seams::Tool>>,
    /// Ring the terminal bell after long tasks.
    bell: bool,
    /// Show the live "thinking" line on a terminal (GRAFT-0180).
    thinking_indicator: bool,
    /// The configured compaction window, and whether it was left at the default
    /// (so `/model` can apply the local-model default).
    context_window: Option<u64>,
    context_window_default: bool,
    /// Provider options (effort, thinking), for switching models in chat.
    effort: Option<String>,
    thinking: bool,
    /// Provider and model for the `task` subagent, when `subagent_model` is set.
    subagent: Option<(Box<dyn oxgraft_seams::Provider>, String)>,
    /// `provider_fallback` events from the fallback chain (GRAFT-0200), sent
    /// ahead of the next event the loop emits.
    fallbacks: FallbackQueue,
    /// `[provider] fallback`, so `/model` puts the new model at its head.
    fallback: Vec<String>,
    /// `[provider] headers_command` (GRAFT-0214), for models switched to in chat.
    headers: Option<std::sync::Arc<oxgraft_providers::headers::HeadersCommand>>,
    /// How to trust the workspace when it isn't trusted (SPEC-0005 AC197:
    /// `--until` is refused there); `None` when it is.
    untrusted: Option<String>,
    /// Where the user's hooks and MCP servers start in an untrusted workspace
    /// (SPEC-0005 AC76): removed when the run ends. Last, so it outlives `tools`.
    _start_dir: StartPlan,
}

/// Events the provider chain reports from inside a request (GRAFT-0200).
#[derive(Clone, Default)]
struct FallbackQueue(std::sync::Arc<std::sync::Mutex<Vec<Event>>>);

impl FallbackQueue {
    /// `provider` (the model `model`) at the head of the `fallback` chain, its
    /// switches queued here; `provider` itself with no chain (SPEC-0001 AC116).
    fn wrap(
        &self,
        model: &oxgraft_providers::ModelRef,
        provider: Box<dyn oxgraft_seams::Provider>,
        fallback: &[String],
        options: &oxgraft_providers::Options,
        config: &AgentConfig,
    ) -> Result<Box<dyn oxgraft_seams::Provider>, String> {
        if fallback.is_empty() {
            return Ok(provider);
        }
        let queue = self.clone();
        let restart = config.stream_restart.clone();
        let mut warnings = Vec::new();
        let chain = oxgraft_providers::with_fallback(
            model,
            provider,
            fallback,
            options,
            std::sync::Arc::new(move |n: &oxgraft_providers::fallback::Notice| {
                // The next model's answer starts afresh (SPEC-0001 AC122).
                restart.store(true, std::sync::atomic::Ordering::Relaxed);
                queue.0.lock().unwrap_or_else(|e| e.into_inner()).push(Event::ProviderFallback {
                    from: n.from.clone(),
                    to: n.to.clone(),
                    reason: n.reason.into(),
                    rest_secs: n.rest_secs,
                })
            }),
            config.cancel.clone(),
            &mut warnings,
        )
        .map_err(|e| e.message)?;
        for warning in warnings {
            render::warn(warning);
        }
        Ok(chain)
    }

    /// Pass `event` to `out`, preceded by any queued fallback events.
    fn emit(&self, event: &Event, out: &mut dyn FnMut(&Event)) {
        let queued = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        for e in &queued {
            out(e);
        }
        out(event);
    }
}

/// What diagnostics after edits (GRAFT-0175) asks before each edit (SPEC-0002
/// AC80): a toolkit built like the one the agent is using, with [`gate_rules`].
/// Only `Allow` runs it; an edit never prompts. Chat points it at the toolkit of
/// the current approval mode.
#[derive(Clone)]
struct DiagnosticsGate(std::sync::Arc<std::sync::RwLock<&'static Toolkit>>);

impl DiagnosticsGate {
    fn new(toolkit: &'static Toolkit) -> Self {
        Self(std::sync::Arc::new(std::sync::RwLock::new(toolkit)))
    }

    fn set(&self, toolkit: &'static Toolkit) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = toolkit;
    }

    fn allows(&self, path: &str) -> bool {
        let toolkit = *self.0.read().unwrap_or_else(|e| e.into_inner());
        let action = Action { tool: "diagnostics".into(), resource: path.into() };
        toolkit.approval.decide(&action) == oxgraft_seams::Decision::Allow
    }

    fn edit_gate(&self) -> oxgraft_tools::lsp::EditGate {
        let gate = self.clone();
        std::sync::Arc::new(move |path: &str| gate.allows(path))
    }
}

/// The rules for [`DiagnosticsGate`]: turning `diagnostics_after_edit` on is
/// the user's consent to `diagnostics` where no rule says otherwise, so an
/// allow goes first, below every other rule (the last match wins, and a deny
/// always does): `diagnostics = ask` or a deny still turns it off.
fn gate_rules(rules: Vec<oxgraft_strategies::approval::Rule>) -> Vec<oxgraft_strategies::approval::Rule> {
    let mut all = vec![oxgraft_strategies::approval::Rule::new("diagnostics", "*", oxgraft_seams::Decision::Allow)];
    all.extend(rules);
    all
}

/// Tools the core adds itself (GRAFT-0199: valid names in a profile's `tools`).
const CORE_TOOLS: &[&str] = &["task", "tool_search", "recall", "remember"];

fn setup(common: &Common) -> Result<Setup, (u8, String)> {
    let ws = workspace(common)?;
    let cfg = config::resolve(
        &ws,
        &config::Flags {
            model: common.model.as_deref(),
            profile: common.profile.as_deref(),
            effort: common.effort.as_deref(),
            max_turns: common.max_turns,
            approval_mode: if common.plan { Some("read-only") } else { common.mode.as_deref() },
            instructions: common.append_system_prompt.as_deref(),
        },
    )
    .map_err(usage)?;
    for warning in &cfg.warnings {
        render::warn(warning);
    }
    let model_spec = cfg.model.clone().ok_or_else(|| {
        usage(
            "no model configured. Set ANTHROPIC_API_KEY to use anthropic/claude-opus-5-5, or pass --model \
             provider/model (see `oxgraft models`), or set `model` in .oxgraft/config.toml",
        )
    })?;
    let model_ref = oxgraft_providers::parse_model(&model_spec).map_err(usage)?;
    // GRAFT-0214: one helper for the run, shared by every provider it names.
    let headers = cfg.headers_command(&ws).map_err(usage)?;
    let provider = oxgraft_providers::build(
        &model_ref,
        &oxgraft_providers::Options {
            effort: cfg.effort.clone(),
            no_thinking: !cfg.thinking,
            workspace: Some(ws.clone()),
            headers: headers.clone(),
        },
    )
    .map_err(usage)?;
    let (_, profile_text) =
        profiles::load(&ws, &profiles::resolve_auto(&cfg.profile, &model_ref.model), cfg.trusted).map_err(usage)?;
    let profile = Profile::from_toml(&profile_text).map_err(usage)?;
    let mut rules = mode_rules(&cfg.approval_mode).map_err(usage)?;
    rules.extend(cfg.rules.clone());
    rules.extend(flag_rules(&common.allow_tool, &common.deny_tool));
    let mut toolkit = Toolkit::assemble(
        profile,
        available_with(rules.clone(), &cfg.sandbox_network, Some(&ws), cfg.git_rails_protected_push),
    )
    .map_err(usage)?;
    // SPEC-0006 AC435 (ADR 0020): shell commands nobody approves need an OS
    // sandbox or a declared outer one; warn, or refuse them with the opt-in.
    let approvals =
        unattended::Approvals { mode: &cfg.approval_mode, rules: &rules, yes: common.yes, yes_risky: common.yes_risky };
    let unattended = unattended::check(&toolkit, &approvals, cfg.unattended_requires_sandbox);
    if let Some(finding) = &unattended {
        unattended::print(finding);
        unattended::apply(&mut toolkit, finding);
    }
    let mut config = AgentConfig::new(&model_ref.model, ws.clone());
    config.max_turns = cfg.max_turns;
    config.max_tokens = cfg.max_tokens;
    config.max_session_tokens = cfg.max_session_tokens;
    config.context_window = cfg.context_window;
    // Local servers usually run far smaller windows than hosted models; compact
    // early rather than overflow (GRAFT-0064). An explicit setting always wins.
    if cfg.context_window_default && LOCAL_PROVIDERS.contains(&model_ref.provider.as_str()) {
        config.context_window = Some(LOCAL_CONTEXT_WINDOW);
    }
    config.verify_command = cfg.verify_command.clone();
    config.verify_gate = cfg.verify_gate;
    config.stale_results_stop = cfg.stale_results_stop;
    config.stream = cfg.stream;
    config.todo_reminder = !common.plan;
    config.plan_mode = common.plan;
    config.finish_checklist = cfg.finish_checklist.clone();
    config.wrap_up_on_limit = cfg.wrap_up_on_limit;
    // GRAFT-0197/0199: the config or the profile turns the meter on.
    config.turn_meter = cfg.turn_meter || toolkit.profile.turn_meter;
    // GRAFT-0199: an evaluation profile may pin the tools offered and the base prompt.
    config.tool_allowlist = toolkit.profile.tools.clone();
    config.base_prompt = toolkit.profile.system_prompt.clone();
    config.price = cfg.price;
    config.checkpoints = cfg.checkpoints;
    config.pin_system_prompt = cfg.pin_system_prompt;
    config.defer_mcp_tools = cfg.defer_mcp_tools;
    config.defer_mcp_tools_eager_bytes = cfg.defer_mcp_tools_eager_bytes;
    config.read_images = cfg.read_images;
    config.compact_at = cfg.compact_at;
    config.verify_prompt = cfg.verify_prompt;
    config.parallel_reads = cfg.parallel_reads;
    config.report_changed_files = cfg.report_changed_files;
    config.argument_repair = cfg.argument_repair;
    if cfg.scratchpad {
        match oxgraft_core::scratchpad::Settings::for_current_user() {
            Some(settings) => {
                config.scratchpad = Some(settings);
                config.scratchpad_notify = Some(scratch_notify(confines_writes(toolkit.sandbox.as_ref())));
            }
            // Fail closed: nowhere outside the workspace to put it.
            None => render::warn(format_args!("scratchpad is off: no user data directory (set OXGRAFT_DATA_DIR)")),
        }
    }
    config.writing_subagents = cfg.writing_subagents;
    if cfg.sandbox_expansion {
        let user_config_dir = config::user_config_path().and_then(|p| p.parent().map(Path::to_path_buf));
        config.sandbox_expansion = Some(expansion_settings(
            oxgraft_core::sandbox_expansion::Settings::for_current_user(),
            user_config_dir,
            cfg.finish_checklist_file.as_deref(),
        ));
    }
    // SPEC-0003 AC72: writing subagents need an OS sandbox; say so at start.
    if cfg.writing_subagents
        && let Some(why) = oxgraft_core::worktree::sandbox_refusal(toolkit.sandbox.as_ref(), &ws)
    {
        render::warn(format_args!("writing subagents are refused in this run: {why}"));
    }
    config.recall = cfg.recall;
    config.compaction_file_lists = cfg.compaction_file_lists;
    if cfg.memory {
        match oxgraft_core::memory::Memory::for_workspace(&ws, cfg.memory_global) {
            Ok(memory) => config.memory = Some(memory),
            // Fail closed: no store we can trust, no memory.
            Err(e) => render::warn(format_args!("memory is off: {e}")),
        }
    }
    // SPEC-0005 AC148: the shell is found once; the pins are taken for the
    // language of the shell the hooks will run in.
    let (hook_shell, hook_syntax) = hook_shell(&oxgraft_tools::shell_kind());
    config.shell = hook_shell;
    // SPEC-0005 AC75: in an untrusted workspace every hook and MCP server comes from
    // the user config; they start outside the repository so it can't supply their code:
    // in a private empty directory made for this run, never $HOME (AC76-AC78).
    let start_plan = StartPlan::new(&cfg, &ws);
    if let Some(notice) = start_plan.notice(&cfg) {
        render::warn(notice);
    }
    config.hooks = Vec::new();
    for h in &cfg.hooks {
        match start_plan.hook(&ws, h) {
            Ok(start_in) => config.hooks.push(oxgraft_core::hooks::Hook { start_in, ..h.clone() }),
            Err(e) => render::warn(e),
        }
    }
    // SPEC-0005 AC113 (review fix, iteration 701): hooks run outside the
    // sandbox, so the files they run that the agent can write (in the
    // workspace, the temporary directory or the sandbox's writable paths)
    // are pinned now; a hook whose file changed later is refused.
    // With the OS sandbox's own writable paths (SPEC-0006 AC384): under
    // Seatbelt `/tmp` is writable whatever `$TMPDIR` says.
    let mut writable_roots = vec![std::env::temp_dir()];
    writable_roots.extend(oxgraft_tools::sandbox_os_writable_paths());
    let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![String::new()] };
    if let oxgraft_seams::Confinement::Restricted { writable, .. } = toolkit.sandbox.confinement(&probe) {
        writable_roots.extend(writable.into_iter().map(PathBuf::from));
    }
    // A hook whose files can't be read for sure is not run where the agent's
    // commands are confined or the workspace is untrusted (SPEC-0005 AC121).
    let strict = !cfg.trusted || confines_writes(toolkit.sandbox.as_ref());
    let pins = oxgraft_core::hooks::Pins::take(&config.hooks, &ws, &writable_roots, strict, hook_syntax);
    for w in pins.warnings() {
        render::warn(w);
    }
    config.hook_pins = std::sync::Arc::new(pins);
    let (types, notes) = agents::discover_noting(&ws, cfg.trusted);
    config.subagent_types = types;
    for note in notes {
        render::warn(note);
    }
    config.secrets = secrets::source(&cfg.mcp_servers);
    let (mut tools, skills, skipped_skills) = oxgraft_tools::for_workspace(&ws);
    // GRAFT-0194: name the skill files that were not loaded (pipes, oversized frontmatter, …).
    for s in &skipped_skills {
        render::warn(format_args!("skill skipped: {}: {}", s.path.display(), s.reason));
    }
    // SPEC-0004 AC55: an instruction file that is a FIFO or device is skipped, not read.
    for w in oxgraft_core::prompt::skipped_instruction_files(&ws) {
        render::warn(w);
    }
    // GRAFT-0172: line-number edits need `read` to issue snapshot tags and
    // `edit` to know which lines the model was shown; the seam carries neither.
    if toolkit.edit_format.info().id == oxgraft_strategies::edit::hashline::ID {
        oxgraft_strategies::edit::hashline::wrap_tools(&mut tools);
    }
    // GRAFT-0189 (trial): `grep` names the definition enclosing its hits.
    if cfg.grep_symbols {
        oxgraft_tools::use_grep_symbols(&mut tools, toolkit.edit_format.as_ref());
    }
    // Custom shell tools (GRAFT-0166) go before MCP tools so their names win. A
    // tool the rules deny by name (`--deny-tool deploy`) is not offered at all:
    // its calls are judged as `bash`, so a name rule could not stop them later.
    for tool in &cfg.custom_tools {
        let named = Action { tool: tool.name().to_string(), resource: String::new() };
        if toolkit.approval.decide(&named) == oxgraft_seams::Decision::Deny {
            continue;
        }
        tools.push(Box::new(tool.clone()));
    }
    for (name, server) in &cfg.mcp_servers {
        let start_in = match start_plan.server(&ws, name, server) {
            Ok(dir) => dir,
            Err(e) => {
                render::warn(e);
                continue;
            }
        };
        match oxgraft_tools::mcp::connect(name, server, &ws, start_in) {
            Ok((found, left_out)) => {
                left_out.into_iter().for_each(render::warn);
                oxgraft_tools::mcp::register(&mut tools, found).into_iter().for_each(render::warn)
            }
            // One broken server must not stop the session (stability over completeness).
            Err(e) => render::warn(e),
        }
    }
    // GRAFT-0165: `diagnostics`, only for file types a user-configured language server handles.
    let (lsp, warnings) = oxgraft_tools::lsp::register_shared(&mut tools, &cfg.lsp_servers, &ws);
    for w in warnings {
        render::warn(w);
    }
    // GRAFT-0175: errors from the same servers after `edit`/`write`. Wrapped last,
    // so it also wraps the hashline wrappers and appends after their output.
    // Each edit asks the approval policy in effect for it (SPEC-0002 AC80).
    let mut diagnostics_gate = None;
    if cfg.diagnostics_after_edit {
        match lsp {
            Some(lsp) => {
                let profile = Profile::from_toml(&profile_text).map_err(usage)?;
                let gate = DiagnosticsGate::new(Box::leak(Box::new(
                    Toolkit::assemble(
                        profile,
                        available_with(
                            gate_rules(rules),
                            &cfg.sandbox_network,
                            Some(&ws),
                            cfg.git_rails_protected_push,
                        ),
                    )
                    .map_err(usage)?,
                )));
                if !gate.allows("") {
                    eprintln!(
                        "oxgraft: warning: diagnostics_after_edit is paused: a rule makes `diagnostics` ask or deny, \
                         and edits never prompt for it"
                    );
                }
                oxgraft_tools::lsp::diagnose_edits(
                    &mut tools,
                    &lsp,
                    std::time::Duration::from_millis(cfg.diagnostics_after_edit_ms),
                    gate.edit_gate(),
                );
                diagnostics_gate = Some(gate);
            }
            None => render::warn(format_args!("diagnostics_after_edit is on but no `[lsp_servers]` are configured")),
        }
    }
    // GRAFT-0199: name allowlist entries no tool answers to (a typo would
    // otherwise just leave the model with fewer tools).
    if let Some(list) = &toolkit.profile.tools {
        let known: Vec<String> = tools.iter().map(|t| t.spec(toolkit.edit_format.as_ref()).name).collect();
        for name in list.iter().filter(|n| !known.contains(n) && !CORE_TOOLS.contains(&n.as_str())) {
            render::warn(format_args!("profile `{}` lists unknown tool `{name}`", toolkit.profile.name));
        }
    }
    // The skills list describes the `skill` tool: left out when it isn't offered.
    let skills = skills.filter(|_| config.tool_allowlist.as_ref().is_none_or(|l| l.iter().any(|t| t == "skill")));
    // Standing instructions (GRAFT-0067) go before the skills list.
    let mut extra: Vec<String> = cfg.instructions.clone();
    if !extra.is_empty() {
        extra.insert(0, "Additional instructions from the user's configuration:".into());
    }
    // GRAFT-0212 (trial, SPEC-0006 AC366, AC367): sandboxed commands can't
    // read credential stores or `.env` files; the model is told which, so it
    // asks instead of retrying. Nothing is said when commands run unconfined.
    oxgraft_tools::set_sandbox_hide_credentials(cfg.sandbox_hide_credentials);
    if cfg.sandbox_hide_credentials && confines_writes(toolkit.sandbox.as_ref()) {
        extra.push(oxgraft_tools::sandbox_hidden_credentials_note());
    }
    if common.plan {
        // Plan mode (GRAFT-0070): edits and commands are denied by read-only mode.
        extra.push(PLAN_INSTRUCTIONS.into());
    }
    extra.extend(skills);
    config.append_system = if extra.is_empty() { None } else { Some(extra.join("\n\n")) };
    // First Ctrl-C interrupts the current run (tools and model turns stop promptly);
    // a second one exits (GRAFT-0020).
    let cancel = config.cancel.clone();
    let _ = ctrlc::set_handler(move || {
        if cancel.swap(true, std::sync::atomic::Ordering::SeqCst) {
            eprintln!("\noxgraft: exiting");
            // `exit` runs no destructors: stop background commands first (review fix).
            oxgraft_tools::background::kill_all();
            // Checks and hooks run in their own process group (review fixes 355, 358).
            oxgraft_core::hooks::stop_running_checks();
            std::process::exit(130);
        }
        indicator::clear();
        eprintln!("\noxgraft: interrupting… (press Ctrl-C again to quit)");
    });
    let subagent = match &cfg.subagent_model {
        Some(spec) => {
            let m =
                oxgraft_providers::parse_model(spec).map_err(|e| usage(format!("subagent_model: {}", e.message)))?;
            let options = oxgraft_providers::Options {
                effort: cfg.effort.clone(),
                no_thinking: !cfg.thinking,
                workspace: Some(ws.clone()),
                headers: headers.clone(),
            };
            let p =
                oxgraft_providers::build(&m, &options).map_err(|e| usage(format!("subagent_model: {}", e.message)))?;
            Some((p, m.model))
        }
        None => None,
    };
    // GRAFT-0200: with `[provider] fallback`, the model is the head of a chain;
    // without it the provider is used as it is.
    let fallbacks = FallbackQueue::default();
    let provider = fallbacks
        .wrap(
            &model_ref,
            provider,
            &cfg.fallback,
            &oxgraft_providers::Options {
                effort: cfg.effort.clone(),
                no_thinking: !cfg.thinking,
                workspace: Some(ws.clone()),
                headers: headers.clone(),
            },
            &config,
        )
        .map_err(usage)?;
    Ok(Setup {
        ws,
        fallbacks,
        fallback: cfg.fallback.clone(),
        headers,
        effort: cfg.effort.clone(),
        thinking: cfg.thinking,
        bell: cfg.bell,
        thinking_indicator: cfg.thinking_indicator,
        context_window: cfg.context_window,
        context_window_default: cfg.context_window_default,
        subagent,
        toolkit,
        profile_text,
        user_rules: {
            let mut r = cfg.rules.clone();
            r.extend(flag_rules(&common.allow_tool, &common.deny_tool));
            r
        },
        sandbox_network: cfg.sandbox_network.clone(),
        git_rails_protected_push: cfg.git_rails_protected_push,
        unattended_requires_sandbox: cfg.unattended_requires_sandbox,
        unattended,
        stop_leftovers: cfg.stop_leftovers,
        diagnostics_gate,
        mode: cfg.approval_mode.clone(),
        provider,
        model: model_spec,
        config,
        tools,
        untrusted: (!cfg.trusted).then(|| cfg.trust_hint.clone()),
        _start_dir: start_plan,
    })
}

fn status_code(status: &Status) -> u8 {
    match status {
        Status::Done => 0,
        Status::Stopped(_) => EXIT_STOPPED,
        Status::Failed(_) => EXIT_ERROR,
    }
}

/// The restriction flags given on this command line (GRAFT-0139).
fn flag_restrictions(common: &Common) -> Restrictions {
    Restrictions {
        mode: common.mode.clone(),
        plan: common.plan,
        allow_tools: common.allow_tool.clone(),
        deny_tools: common.deny_tool.clone(),
        profile: common.profile.clone(),
    }
}

/// A resumed or forked session keeps the restrictions it was started with
/// (GRAFT-0139): returns the flags with the saved ones combined in, never
/// wider unless a flag on this command widens them, which is reported.
fn resumed_common(common: &Common, resume: Option<&str>, fork: Option<&str>) -> Result<Common, (u8, String)> {
    let id = match (fork, resume) {
        (Some(spec), _) => spec.rsplit_once('@').map_or(spec, |(id, _)| id),
        (None, Some(id)) => id,
        (None, None) => return Ok(common.clone()),
    };
    let ws = workspace(common)?;
    let source = load_session(&ws, id)?;
    // SPEC-0004 AC49: a session file is workspace content, so in an untrusted
    // workspace (where it may have been planted) only what narrows is kept.
    // What this invocation would use without the session (no restriction flags:
    // those are merged in below and may widen, with a warning).
    let none = config::Flags {
        model: None,
        profile: None,
        effort: None,
        max_turns: None,
        approval_mode: None,
        instructions: None,
    };
    let current = config::resolve(&ws, &none).map_err(usage)?;
    let stored = if current.trusted {
        source.restrictions.clone()
    } else {
        let (kept, dropped) = restrict::untrusted(&source.restrictions, &current.approval_mode, &current.profile);
        if !dropped.is_empty() {
            eprintln!(
                "oxgraft: notice: ignoring the saved {} of session {}: workspace not trusted (pass flags to choose them)",
                dropped.join(", "),
                source.id
            );
        }
        kept
    };
    let (r, widened) = restrict::merge(&stored, &flag_restrictions(common));
    if !widened.is_empty() {
        render::warn(format_args!(
            "session {} was started with stricter settings; widened by this command: {}",
            source.id,
            widened.join("; ")
        ));
    }
    let mut common = common.clone();
    common.mode = if r.plan { None } else { r.mode };
    common.plan = r.plan;
    common.allow_tool = r.allow_tools;
    common.deny_tool = r.deny_tools;
    common.profile = r.profile;
    Ok(common)
}

/// The session to work in: resumed, forked (GRAFT-0049), or new.
fn open_session(s: &Setup, resume: Option<String>, fork: Option<String>) -> Result<Session, (u8, String)> {
    if let Some(spec) = fork {
        let (id, keep) = match spec.rsplit_once('@') {
            Some((id, n)) => {
                (id.to_string(), Some(n.parse::<usize>().map_err(|_| usage(format!("bad fork point `{n}`")))?))
            }
            None => (spec, None),
        };
        let mut source = load_session(&s.ws, &id)?;
        adopt_workspace(&mut source, &s.ws);
        let fork = source.fork(keep).map_err(usage)?;
        eprintln!(
            "forked session {} from {} ({} messages)",
            render::escape_for_display(&fork.id),
            render::escape_for_display(&source.id),
            fork.messages.len()
        );
        return Ok(fork);
    }
    match resume {
        Some(id) => {
            let mut session = load_session(&s.ws, &id)?;
            adopt_workspace(&mut session, &s.ws);
            Ok(session)
        }
        None => Ok(Session::new(&s.model, &s.toolkit.profile.name, &s.ws)),
    }
}

/// A resumed session lives in the workspace it was loaded from: the
/// `workspace` its file names decides where it is saved and where undo
/// backups go, and a planted file could point it anywhere (review fix,
/// SPEC-0004 AC49).
fn adopt_workspace(session: &mut Session, ws: &Path) {
    if session.workspace != ws {
        eprintln!(
            "oxgraft: notice: session {} was saved for {}; it is kept in {}",
            session.id,
            session.workspace.display(),
            ws.display()
        );
        session.workspace = ws.to_path_buf();
    }
}

/// A fork gets a copy of its source's archive of compacted history, so
/// `recall` finds what the inherited summary points to (GRAFT-0169).
fn inherit_archive(session: &Session) {
    if let Err(e) = oxgraft_core::archive::inherit(session) {
        render::warn(format_args!("could not copy the archived history of the forked session: {e}"));
    }
}

/// How `run` reports (GRAFT-0075 for quiet and last-message).
struct RunOutput {
    json: bool,
    quiet: bool,
    last_message: Option<PathBuf>,
    /// `--output-schema` (GRAFT-0101).
    schema: Option<Value>,
    /// `--ephemeral` (GRAFT-0108).
    ephemeral: bool,
    /// `--rubric` criteria for the finish-time grader (GRAFT-0163).
    rubric: Option<Rubric>,
    /// `--image` paths, attached to the task's message (GRAFT-0177).
    images: Vec<String>,
}

fn run(
    common: &Common,
    task: Vec<String>,
    output: RunOutput,
    resume: Option<String>,
    fork: Option<String>,
    until: Option<String>,
) -> CliResult {
    let _stop_background = oxgraft_tools::background::StopOnDrop;
    let json = output.json;
    if let Some(path) = &output.last_message {
        // Cleared first, so a run that fails early never leaves an old answer behind.
        std::fs::write(path, "").map_err(|e| (EXIT_ERROR, format!("{}: {e}", path.display())))?;
    }
    let mut task = task.join(" ");
    if task.trim().is_empty() {
        if std::io::stdin().is_terminal() {
            return Err(usage("no task given: oxgraft run \"<task>\" (or pipe it on stdin)"));
        }
        std::io::stdin().lock().read_line(&mut task).map_err(usage)?;
        let mut rest = String::new();
        while std::io::stdin().lock().read_line(&mut rest).map_err(usage)? > 0 {
            task.push_str(&rest);
            rest.clear();
        }
    }
    if task.trim().is_empty() {
        return Err(usage("the task is empty"));
    }
    let looks_like_command =
        task.trim_start().strip_prefix('/').and_then(|rest| rest.split_whitespace().next()).is_some_and(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    if looks_like_command {
        let ws = workspace(common)?;
        match commands::expand(&ws, &task) {
            Some(expanded) => task = expanded,
            None if !task.trim().contains(char::is_whitespace) => {
                let names: Vec<String> = commands::discover(&ws).into_iter().map(|c| format!("/{}", c.name)).collect();
                return Err(usage(format!(
                    "unknown command `{}` (available: {})",
                    task.trim(),
                    if names.is_empty() { "none; add .agents/commands/<name>.md".into() } else { names.join(", ") }
                )));
            }
            None => {}
        }
    }
    let common = &resumed_common(common, resume.as_deref(), fork.as_deref())?;
    let mut s = setup(common)?;
    // SPEC-0005 AC197: the finish check runs the repository's own code with no
    // approval, so it runs only in a trusted workspace. Refused rather than
    // dropped: a run that reports "done" must have passed the check it was given.
    if let (Some(check), Some(hint)) = (&until, &s.untrusted) {
        return Err(usage(format!(
            "--until is refused here: this workspace is not trusted, and `{check}` would run the repository's own \
             code (its build scripts and tests) with no approval. To use it, {hint}; or run without --until"
        )));
    }
    s.config.finish_check = until;
    s.config.output_schema = output.schema.clone();
    s.config.rubric = output.rubric.clone();
    if output.ephemeral {
        s.config.checkpoints = false;
    }
    let mut session = open_session(&s, resume, fork)?;
    session.ephemeral = output.ephemeral;
    // A planted `.oxgraft` or `.oxgraft/sessions` symlink: run, but save nothing (SPEC-0004 AC53).
    if let Some(warning) = session.check_storage() {
        render::warn(warning);
    }
    inherit_archive(&session);
    session.restrictions = flag_restrictions(common);
    // One process per session (GRAFT-0126); released when `run` returns.
    let _lock = session.lock().map_err(|e| (EXIT_ERROR, e))?;
    let approver: Box<dyn Approver> = if common.yes || json || !std::io::stdin().is_terminal() {
        if common.yes {
            Box::new(Unattended::new(common.yes_risky, &s.ws).with_git_rails(s.git_rails()))
        } else {
            Box::new(Fixed(Answer::No))
        }
    } else {
        Box::new(TerminalApprover::new(&s.ws, true).with_git_rails(s.git_rails()))
    };
    if !json
        && !output.quiet
        && session.messages.is_empty()
        && let Some(notice) = memory_notice(&s.config)
    {
        eprintln!("{notice}");
    }
    let fallbacks = s.fallbacks.clone();
    let mut agent = Agent::new(&s.toolkit, s.provider.as_ref(), s.tools, approver.as_ref(), s.config);
    agent.subagent = s.subagent.as_ref().map(|(p, m)| (p.as_ref(), m.clone()));
    // Refused images stop the run before anything is sent (GRAFT-0177).
    let images = agent.attach_images(&output.images).map_err(usage)?;
    let mut renderer = render::Human::with_indicator(if json || output.quiet {
        None
    } else {
        indicator::detect(s.thinking_indicator)
    });
    let started = std::time::Instant::now();
    let before = session.checkpoints.len();
    // SPEC-0006 AC435: with `--json` the unattended line is also a
    // `warning` event, sent after the session preamble.
    let mut unattended_event =
        s.unattended.as_ref().filter(|_| json).map(|f| Event::Warning { message: f.line.clone() });
    let mut out = |e: &Event| {
        if json {
            if !matches!(e, Event::SessionStarted { .. } | Event::StrategySelected { .. })
                && let Some(warning) = unattended_event.take()
            {
                stdout::line(&warning.to_jsonl());
            }
            // One whole line per event, whatever the pipe does (GRAFT-0216).
            stdout::line(&e.to_jsonl());
        } else if output.quiet {
            if let Event::Warning { message } = e {
                render::warn(message);
            }
        } else {
            renderer.event(e);
        }
    };
    let outcome =
        agent.run_with_images(&mut session, task.trim(), images, &mut |e: &Event| fallbacks.emit(e, &mut out));
    // With a schema, the answer is reported as compact JSON (fences removed).
    let answer = match &output.schema {
        Some(_) => oxgraft_core::schema::normalise(&outcome.final_text)
            .unwrap_or_else(|| outcome.final_text.trim().to_string()),
        None => outcome.final_text.trim().to_string(),
    };
    if output.quiet {
        // On a terminal without escape sequences, as `export` does; piped,
        // the answer is written as the model gave it (SPEC-0004 AC79).
        if !answer.is_empty() {
            if std::io::stdout().is_terminal() {
                stdout::line(&render::plain(&answer));
            } else {
                stdout::line(&answer);
            }
        }
        if let Status::Stopped(reason) | Status::Failed(reason) = &outcome.status {
            eprintln!("oxgraft: stopped: {}", render::escape_lines(reason));
        }
    } else if !json {
        change_summary(&s.ws, &session, before);
        ring_if_long(started, s.bell);
        if session.ephemeral {
            eprintln!("ephemeral run: session not saved");
        } else {
            // The restriction flags too (GRAFT-0139); resuming keeps them anyway.
            let flags = restrict::flags(&session.restrictions);
            let (id, flags) = (render::escape_for_display(&session.id), render::escape_for_display(&flags));
            eprintln!("session {id} · resume with: oxgraft run --resume {id}{flags} \"...\"");
        }
    }
    if let Some(path) = &output.last_message {
        std::fs::write(path, &answer).map_err(|e| (EXIT_ERROR, format!("{}: {e}", path.display())))?;
    }
    // Output stopped (GRAFT-0216, SPEC-0004 AC88): the run still went on to
    // its end and was saved.
    let id = render::escape_for_display(&session.id);
    let session_note = if session.ephemeral { "ephemeral, not saved".to_string() } else { format!("session {id}") };
    Ok(stdout_stopped(status_code(&outcome.status), &format!(" and the run went on to its end ({session_note})")))
}

/// If stdout output stopped (GRAFT-0216), say so once on stderr (never
/// panicking there either; SPEC-0004 AC87, AC90) as "oxgraft: <why>; output
/// stopped<rest>", and turn a clean end into 141 (the reader went away) or 1
/// (another write error). A command that stopped or failed keeps its code
/// (AC88). Windows has no SIGPIPE; the code is 141 there too, for scripts
/// that check it on every platform.
fn stdout_stopped(code: u8, rest: &str) -> u8 {
    let Some((broken_pipe, message)) = stdout::take_failure() else {
        return code;
    };
    let why = if broken_pipe { "stdout closed".to_string() } else { format!("cannot write to stdout ({message})") };
    let _ = writeln!(std::io::stderr(), "oxgraft: {why}; output stopped{rest}");
    match code {
        0 if broken_pipe => EXIT_STDOUT_CLOSED,
        0 => EXIT_ERROR,
        code => code,
    }
}

/// Read a free-text approval answer (GRAFT-0078, review fix): yes/always phrasings
/// approve, "no, …" declines with the rest as guidance, other text of a few words
/// is guidance. `None` = ask again.
fn classify_answer(lower: &str, original: &str) -> Option<Answer> {
    let first = lower.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    const YES: &[&str] =
        &["y", "yes", "yeah", "yep", "ok", "okay", "sure", "allow", "approve", "approved", "go", "proceed", "fine"];
    if first == "always" {
        return Some(Answer::Always);
    }
    if YES.contains(&first) {
        return Some(Answer::Yes);
    }
    if matches!(first, "n" | "no" | "nope" | "don" | "dont" | "stop") {
        let rest = original
            .trim_start_matches(|c: char| c.is_alphanumeric() || c == '\'')
            .trim_start_matches([',', ':', ';', '-', '.', ' '])
            .trim();
        return Some(if rest.is_empty() { Answer::No } else { Answer::NoWith(rest.to_string()) });
    }
    (lower.chars().count() > 3).then(|| Answer::NoWith(original.to_string()))
}

/// One line of model-supplied text shown in a prompt or a diff: control, bidi
/// and invisible characters are escaped (GRAFT-0130), so they can't repaint
/// the screen or reorder what is shown; tabs become spaces.
fn printable(line: &str) -> String {
    render::escape_for_display(&line.replace('\t', "    "))
}

/// What an approval prompt names (GRAFT-0130): the resource, escaped.
fn approval_detail(tool: &str, action: &Action, input: &Value) -> String {
    let resource = render::escape_for_display(&action.resource);
    match tool {
        "write" => format!("{resource} ({} bytes)", input["content"].as_str().map_or(0, str::len)),
        _ => resource,
    }
}

/// Preview of an edit or write for the approval prompt: SEARCH/REPLACE or patch
/// text as sent; old/new_string pairs (and batched `edits`) as `- old` / `+ new`
/// lines (GRAFT-0084); file content for writes. At most `max` lines.
fn preview_lines(tool: &str, input: &Value, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let pair = |lines: &mut Vec<String>, old: &str, new: &str| {
        lines.extend(old.lines().map(|l| format!("- {l}")));
        lines.extend(new.lines().map(|l| format!("+ {l}")));
    };
    match tool {
        "edit" if input.get("edit").is_some() => {
            lines.extend(input["edit"].as_str().unwrap_or("").lines().map(str::to_string));
        }
        "edit" if input.get("edits").is_some() => {
            for (i, e) in input["edits"].as_array().into_iter().flatten().enumerate() {
                if i > 0 {
                    lines.push("···".into());
                }
                pair(&mut lines, e["old_string"].as_str().unwrap_or(""), e["new_string"].as_str().unwrap_or(""));
            }
        }
        "edit" => {
            pair(&mut lines, input["old_string"].as_str().unwrap_or(""), input["new_string"].as_str().unwrap_or(""))
        }
        "write" => lines.extend(input["content"].as_str().unwrap_or("").lines().map(str::to_string)),
        _ => {}
    }
    if lines.len() > max {
        let more = lines.len() - max;
        lines.truncate(max);
        lines.push(format!("… {more} more lines"));
    }
    lines
}

/// Read one chat message (GRAFT-0082): a line; lines ending in `\\` continue; a
/// line that is just `"""` starts a block that runs until the next `"""`. `None`
/// at end of input. Input that is not valid UTF-8 is decoded lossily (U+FFFD),
/// with a warning, so one bad line never ends the chat (SPEC-0004 AC81).
fn read_message(input: &mut dyn BufRead) -> std::io::Result<Option<String>> {
    let mut first = String::new();
    if read_line_lossy(input, &mut first)? == 0 {
        return Ok(None);
    }
    if first.trim() == "\"\"\"" {
        let mut text = String::new();
        loop {
            let mut line = String::new();
            if read_line_lossy(input, &mut line)? == 0 || line.trim() == "\"\"\"" {
                return Ok(Some(text.trim_end().to_string()));
            }
            text.push_str(&line);
        }
    }
    let mut text = first.trim_end_matches(['\r', '\n']).to_string();
    while text.ends_with('\\') {
        text.pop();
        text.push('\n');
        let mut line = String::new();
        if read_line_lossy(input, &mut line)? == 0 {
            break;
        }
        text.push_str(line.trim_end_matches(['\r', '\n']));
    }
    Ok(Some(text))
}

/// `read_line`, but bytes that are not UTF-8 become U+FFFD (with a warning)
/// instead of an error that would end the chat (SPEC-0004 AC81).
fn read_line_lossy(input: &mut dyn BufRead, line: &mut String) -> std::io::Result<usize> {
    let mut bytes = Vec::new();
    let n = input.read_until(b'\n', &mut bytes)?;
    match String::from_utf8(bytes) {
        Ok(text) => line.push_str(&text),
        Err(e) => {
            render::warn("a line of input was not valid UTF-8; its invalid bytes were replaced with U+FFFD");
            line.push_str(&String::from_utf8_lossy(e.as_bytes()));
        }
    }
    Ok(n)
}

/// The shell hooks run in, and its language for hook pinning, both from one
/// [`oxgraft_tools::ShellKind`] (SPEC-0005 AC148): the scan models only `sh`,
/// so it must know when hooks will run through PowerShell (Windows with no
/// `sh` found) instead of guessing separately.
fn hook_shell(kind: &oxgraft_tools::ShellKind) -> (oxgraft_core::hooks::Shell, oxgraft_core::hooks::ShellSyntax) {
    let (program, args) = oxgraft_tools::shell_program_for(kind);
    let syntax = match kind {
        oxgraft_tools::ShellKind::Posix(_) => oxgraft_core::hooks::ShellSyntax::Sh,
        oxgraft_tools::ShellKind::PowerShell => oxgraft_core::hooks::ShellSyntax::PowerShell,
    };
    (oxgraft_core::hooks::Shell { program, args }, syntax)
}

#[cfg(test)]
mod hook_shell_tests {
    use super::*;
    use oxgraft_core::hooks::{Hook, HookEvent, Pins, ShellSyntax};
    use oxgraft_tools::ShellKind;

    // SPEC-0005 AC148 (iteration 774): the pins are taken for the shell the
    // hooks run in; with PowerShell every hook is refused where hooks are
    // strict, whatever the platform this test runs on.
    #[test]
    fn hooks_run_through_powershell_are_refused_in_strict_mode() {
        let (shell, syntax) = hook_shell(&ShellKind::PowerShell);
        assert_eq!(syntax, ShellSyntax::PowerShell);
        assert_eq!(shell.program, PathBuf::from("powershell"));
        let (shell, syntax) = hook_shell(&ShellKind::Posix("sh".into()));
        assert_eq!(syntax, ShellSyntax::Sh);
        assert_eq!(shell.args, vec!["-c".to_string()]);

        let ws = std::env::temp_dir();
        let hooks = [Hook {
            event: HookEvent::PreTool,
            tools: vec!["bash".into()],
            command: "cargo fmt --all".into(),
            timeout_secs: 5,
            start_in: None,
            cwd: None,
        }];
        let (_, syntax) = hook_shell(&ShellKind::PowerShell);
        let why = Pins::take(&hooks, &ws, &[], true, syntax).check(&hooks[0]).unwrap_err();
        assert!(why.contains("hooks run through PowerShell here"), "{why}");
        let (_, syntax) = hook_shell(&ShellKind::Posix("sh".into()));
        assert!(Pins::take(&hooks, &ws, &[], true, syntax).check(&hooks[0]).is_ok());
    }
}

/// Run a command the user typed with `!` in chat (GRAFT-0058): the user's own
/// action, so no approval; same shell as the bash tool; 5-minute limit.
/// As a command typed at the terminal (review fix 362): on Unix it stays in
/// the terminal's foreground job, so it can prompt there and gets Ctrl-C
/// itself; Ctrl-C (`cancel`) also stops its shell from here.
fn run_user_command(ws: &Path, command: &str, cancel: &std::sync::atomic::AtomicBool) -> (bool, String) {
    use oxgraft_core::hooks::{CheckKind, Shell, run_check};
    let (program, args) = oxgraft_tools::shell_program();
    cancel.store(false, std::sync::atomic::Ordering::SeqCst);
    let result = run_check(&Shell { program, args }, command, ws, 300, CheckKind::UserCommand, cancel);
    cancel.store(false, std::sync::atomic::Ordering::SeqCst);
    result
}

/// Ring the terminal bell when a task took long enough that the user may have
/// looked away (GRAFT-0085). Only on a terminal; `bell = false` turns it off.
fn ring_if_long(started: std::time::Instant, enabled: bool) {
    if enabled && started.elapsed() >= std::time::Duration::from_secs(30) && std::io::stderr().is_terminal() {
        eprint!("\x07");
        let _ = std::io::stderr().flush();
    }
}

/// The resolved configuration as `key  value` lines (GRAFT-0089).
fn describe_config(ws: &Path, cfg: &config::Config) -> Vec<String> {
    let or = |v: Option<String>, d: &str| v.unwrap_or_else(|| d.to_string());
    let mut out = vec![
        format!("{:<20} {}", "workspace", ws.display()),
        format!(
            "{:<20} {}",
            "trusted",
            if cfg.trusted { "yes" } else { "no (repo hooks, MCP, rules, model, profile ignored)" }
        ),
        format!("{:<20} {}", "model", or(cfg.model.clone(), "(none)")),
        format!("{:<20} {}", "subagent_model", or(cfg.subagent_model.clone(), "(same as model)")),
        format!(
            "{:<20} {}",
            "provider.fallback",
            if cfg.fallback.is_empty() { "(none)".to_string() } else { cfg.fallback.join(", ") }
        ),
        // GRAFT-0214: the program and its providers, never its arguments.
        format!(
            "{:<20} {}",
            "provider.headers_command",
            cfg.headers.as_ref().map_or("(none)".to_string(), |h| format!(
                "`{}` for {} (reused {} s)",
                h.argv.first().map_or("", String::as_str),
                h.providers.join(", "),
                h.ttl_secs
            ))
        ),
        format!("{:<20} {}", "profile", cfg.profile),
        format!("{:<20} {}", "approval_mode", cfg.approval_mode),
        format!("{:<20} {}", "effort", or(cfg.effort.clone(), "(provider default)")),
        format!("{:<20} {}", "thinking", cfg.thinking),
        format!("{:<20} {}", "stream", cfg.stream),
        format!("{:<20} {}", "checkpoints", cfg.checkpoints),
        format!("{:<20} {}", "pin_system_prompt", cfg.pin_system_prompt),
        format!("{:<20} {}", "defer_mcp_tools", cfg.defer_mcp_tools),
        format!("{:<20} {}", "defer_mcp_tools_eager_bytes", cfg.defer_mcp_tools_eager_bytes),
        format!("{:<20} {}", "read_images", cfg.read_images),
        format!("{:<20} {}", "compact_at", cfg.compact_at.map_or("off".to_string(), |v| v.to_string())),
        format!("{:<20} {}", "verify_prompt", cfg.verify_prompt),
        format!("{:<20} {}", "parallel_reads", cfg.parallel_reads),
        format!("{:<20} {}", "report_changed_files", cfg.report_changed_files),
        format!("{:<20} {}", "argument_repair", cfg.argument_repair),
        format!("{:<20} {}", "grep_symbols", cfg.grep_symbols),
        format!("{:<20} {}", "writing_subagents", cfg.writing_subagents),
        format!("{:<20} {}", "sandbox_expansion", cfg.sandbox_expansion),
        format!("{:<20} {}", "scratchpad", cfg.scratchpad),
        format!("{:<20} {}", "sandbox_hide_credentials", cfg.sandbox_hide_credentials),
        format!("{:<20} {}", "stop_leftovers", cfg.stop_leftovers),
        format!("{:<20} {}", "git_rails_protected_push", cfg.git_rails_protected_push),
        format!("{:<20} {}", "unattended_requires_sandbox", cfg.unattended_requires_sandbox),
        format!(
            "{:<20} {}",
            "finish_checklist",
            match (&cfg.finish_checklist, &cfg.finish_checklist_file) {
                (None, _) => "off".to_string(),
                (Some(_), Some(file)) => file.display().to_string(),
                (Some(_), None) => "built-in".to_string(),
            }
        ),
        format!("{:<20} {}", "wrap_up_on_limit", cfg.wrap_up_on_limit),
        format!("{:<20} {}", "turn_meter", cfg.turn_meter),
        format!(
            "{:<20} {}",
            "price",
            cfg.price.map_or("(none)".into(), |p| format!(
                "in ${} out ${} cached ${} per Mtok",
                p.input,
                p.output,
                p.cached_input.unwrap_or(p.input)
            ))
        ),
        format!("{:<20} {}", "recall", cfg.recall),
        format!("{:<20} {}", "compaction_file_lists", cfg.compaction_file_lists),
        format!(
            "{:<20} {}",
            "memory",
            match (cfg.memory, cfg.memory_global) {
                (false, _) => "off",
                (true, false) => "on (this workspace's notes)",
                (true, true) => "on (global notes)",
            }
        ),
        format!("{:<20} {}", "bell", cfg.bell),
        format!("{:<20} {}", "thinking_indicator", cfg.thinking_indicator),
        format!("{:<20} {}", "max_turns", cfg.max_turns),
        format!("{:<20} {}", "max_tokens", cfg.max_tokens),
        format!("{:<20} {}", "max_session_tokens", cfg.max_session_tokens.map_or("(none)".into(), |v| v.to_string())),
        format!(
            "{:<20} {}{}",
            "context_window",
            cfg.context_window.map_or("off".into(), |v| v.to_string()),
            if cfg.context_window_default { " (default; 32768 for local models)" } else { "" }
        ),
        format!("{:<20} {}", "verify_command", or(cfg.verify_command.clone(), "(none)")),
        format!("{:<20} {}", "verify_gate", cfg.verify_gate.map_or("off".into(), |v| v.to_string())),
        format!("{:<20} {}", "stale_results_stop", cfg.stale_results_stop.map_or("off".into(), |v| v.to_string())),
        format!("{:<20} {}", "instructions", cfg.instructions.len()),
        format!("{:<20} {}", "hooks", cfg.hooks.len()),
        format!(
            "{:<20} {}",
            "mcp_servers",
            if cfg.mcp_servers.is_empty() {
                "(none)".into()
            } else {
                cfg.mcp_servers.keys().cloned().collect::<Vec<_>>().join(", ")
            }
        ),
        format!(
            "{:<20} {}",
            "lsp_servers",
            if cfg.lsp_servers.is_empty() {
                "(none)".into()
            } else {
                cfg.lsp_servers.keys().cloned().collect::<Vec<_>>().join(", ")
            }
        ),
        format!(
            "{:<20} {}",
            "diagnostics_after_edit",
            if cfg.diagnostics_after_edit {
                format!("on (wait {} ms)", cfg.diagnostics_after_edit_ms)
            } else {
                "off".into()
            }
        ),
        format!("{:<20} {}", "rules", cfg.rules.len()),
        format!(
            "{:<20} {}",
            "custom_tools",
            if cfg.custom_tools.is_empty() {
                "(none)".into()
            } else {
                cfg.custom_tools.iter().map(|t| t.name().to_string()).collect::<Vec<_>>().join(", ")
            }
        ),
        format!(
            "{:<20} {}",
            "sources",
            if cfg.sources.is_empty() { "defaults only".into() } else { cfg.sources.join(", ") }
        ),
        format!(
            "{:<20} {}",
            "user config",
            config::user_config_path().map_or("(none)".into(), |p| p.display().to_string())
        ),
        format!(
            "{:<20} {}",
            "data dir",
            oxgraft_core::checkpoint::data_dir().map_or("(none)".into(), |p| p.display().to_string())
        ),
    ];
    out.extend(cfg.warnings.iter().map(|w| format!("{:<20} {w}", "warning")));
    out
}

use oxgraft_core::git::{NO_SUBMODULES, STAGED_SUBMODULES};

/// `/commit` (GRAFT-0103, after Aider's /commit): commit the staged changes, or
/// when nothing is staged, changes to tracked files plus the new files this
/// session created (other untracked files, such as a stray `.env`, are listed but
/// never staged or sent to the model). The user's git identity is used;
/// attribution lines are never added. If anything fails after Oxgraft staged
/// files, the index is put back as it was (review fix). Each git command may
/// take `git_timeout` at most ([`oxgraft_core::git::WORKSPACE_TIMEOUT`]).
fn commit_with_message(
    ws: &Path,
    provider: &dyn oxgraft_seams::Provider,
    model: &str,
    session_files: &[PathBuf],
    git_timeout: std::time::Duration,
) -> Result<String, String> {
    let git = |args: &[&str]| -> Result<std::process::Output, String> {
        // Repo config can't run programs (GRAFT-0125); this also skips the repo's commit hooks.
        // A repository whose work tree is not the workspace is refused (SPEC-0006 AC294).
        // Bounded, and refused up front for a top-level `.gitattributes` or
        // `.gitignore` that is a pipe, which git would wait on (SPEC-0006 AC298).
        oxgraft_core::git::run_with_timeout(&oxgraft_core::checkpoint::plain_path(ws), args, None, git_timeout)
    };
    if !git(&["rev-parse", "--is-inside-work-tree"])?.status.success() {
        return Err("not a git repository".into());
    }
    // `diff --quiet` exits 0 (no changes) or 1 (changes); anything else is an error.
    let has_staged = |git_out: std::process::Output| match git_out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(format!("git diff failed: {}", String::from_utf8_lossy(&git_out.stderr).trim())),
    };
    let mut left_out: Vec<String> = Vec::new();
    let we_staged =
        !has_staged(git(&["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet", STAGED_SUBMODULES])?)?;
    if we_staged {
        let untracked = String::from_utf8_lossy(&git(&["ls-files", "--others", "--exclude-standard", "-z"])?.stdout)
            .split('\0')
            .filter(|f| !f.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        let ours: Vec<&String> = untracked.iter().filter(|f| created_by_session(ws, f, session_files)).collect();
        left_out = untracked.iter().filter(|f| !ours.contains(f)).cloned().collect();
        // The workspace's changed tracked files, named one by one (SPEC-0006 AC293-AC294):
        // `add -u` would look inside a submodule the repository marks `ignore = none`, and
        // `--relative` keeps a workspace that is a subdirectory of its repository to itself.
        let changed = git(&["diff", "--name-only", "--relative", "--no-renames", "-z", NO_SUBMODULES])?;
        if !changed.status.success() {
            return Err(format!("git diff failed: {}", String::from_utf8_lossy(&changed.stderr).trim()));
        }
        let changed = String::from_utf8_lossy(&changed.stdout).into_owned();
        let mut paths: Vec<&str> = changed.split('\0').filter(|f| !f.is_empty()).collect();
        paths.extend(ours.iter().map(|f| f.as_str()));
        for chunk in paths.chunks(200) {
            let mut args = vec!["--literal-pathspecs", "add", "--"];
            args.extend(chunk);
            let out = git(&args)?;
            if !out.status.success() {
                let _ = git(&["reset", "-q"]);
                return Err(format!("git add failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
        }
    }
    let result = commit_staged(&git, provider, model);
    if result.is_err() && we_staged {
        let _ = git(&["reset", "-q"]);
    }
    let mut summary = result?;
    if !left_out.is_empty() {
        let shown: Vec<&str> = left_out.iter().take(10).map(String::as_str).collect();
        summary.push_str(&format!(
            "\nnot included (untracked; add them with git first): {}{}",
            shown.join(", "),
            if left_out.len() > 10 { ", …" } else { "" }
        ));
    }
    Ok(summary)
}

/// Whether `rel` (relative to the workspace, as `git ls-files` prints it) is one
/// of the session's files. Exact paths only (review fix): `sub/.env` must not
/// match an untracked root `.env` the way `Path::ends_with` did.
fn created_by_session(ws: &Path, rel: &str, session_files: &[PathBuf]) -> bool {
    let norm = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let target = norm(&ws.join(rel));
    session_files.iter().any(|p| norm(&ws.join(p)) == target)
}

fn commit_staged(
    git: &dyn Fn(&[&str]) -> Result<std::process::Output, String>,
    provider: &dyn oxgraft_seams::Provider,
    model: &str,
) -> Result<String, String> {
    use oxgraft_seams::{CompletionRequest, Message};
    if git(&["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet", STAGED_SUBMODULES])?.status.code()
        == Some(0)
    {
        return Err("nothing to commit".into());
    }
    // Nothing outside the workspace is sent to the model or committed (SPEC-0006 AC294).
    let prefix = git(&["rev-parse", "--show-prefix"])?;
    if !prefix.status.success() {
        return Err(format!("git rev-parse failed: {}", String::from_utf8_lossy(&prefix.stderr).trim()));
    }
    let prefix = String::from_utf8_lossy(&prefix.stdout).trim_end_matches(['\n', '\r']).to_string();
    let staged = git(&[
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        STAGED_SUBMODULES,
    ])?;
    let outside: Vec<String> = String::from_utf8_lossy(&staged.stdout)
        .split('\0')
        .filter(|f| !f.is_empty() && !f.starts_with(&prefix))
        .map(str::to_string)
        .collect();
    if !outside.is_empty() {
        return Err(format!(
            "staged files outside the workspace ({}); commit them with git yourself",
            outside.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let files = String::from_utf8_lossy(
        &git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
            "--name-only",
            "--no-renames",
            STAGED_SUBMODULES,
        ])?
        .stdout,
    )
    .trim()
    .to_string();
    let diff: String = String::from_utf8_lossy(
        &git(&["diff", "--cached", "--no-ext-diff", "--no-textconv", "--no-color", STAGED_SUBMODULES])?.stdout,
    )
    .chars()
    .take(30_000)
    .collect();
    let request = CompletionRequest {
        model: model.to_string(),
        system: "Write a git commit message for the diff the user sends: a subject line under 72 characters in the \
                 imperative mood (Conventional Commits style if the history suggests it), optionally a blank line and a \
                 short body. Reply with the message only. No sign-offs, trailers or attribution lines."
            .into(),
        messages: vec![Message::user(diff)],
        tools: Vec::new(),
        max_tokens: 2048,
        session_id: None,
    };
    let text = provider.complete(&request).map(|c| Message::assistant(c.content).text()).map_err(|e| e.to_string())?;
    let message: String = text
        .trim()
        .trim_matches('`')
        .lines()
        .filter(|l| {
            let l = l.trim_start().to_ascii_lowercase();
            !(l.starts_with("co-authored-by") || l.starts_with("signed-off-by") || l.starts_with("generated with"))
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if message.is_empty() {
        return Err("the model returned an empty message; nothing committed".into());
    }
    let out = git(&["commit", "-q", "-m", &message])?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(format!("committed {}:\n{message}", files.lines().collect::<Vec<_>>().join(", ")))
}

/// The patch from the session's first checkpoint to the workspace as it is now
/// (GRAFT-0088, after Aider's /diff), including changes made by shell commands.
fn session_diff(ws: &Path, session: &Session) -> Result<String, String> {
    let Some(first) = session.checkpoints.first() else {
        return Ok(format!("session {} has no checkpoints, so there is nothing to diff\n", session.id));
    };
    let cp = oxgraft_core::checkpoint::Checkpoints::open(ws)?;
    let now = cp.snapshot("diff")?;
    let patch = cp.diff_patch(&first.commit, &now)?;
    Ok(if patch.trim().is_empty() { "no changes since the session started\n".into() } else { format!("{patch}\n") })
}

/// Sessions, input and output tokens per model (GRAFT-0087), most input first.
fn usage_by_model(sessions: &[Session]) -> Vec<(String, (usize, u64, u64))> {
    let mut map: std::collections::BTreeMap<String, (usize, u64, u64)> = std::collections::BTreeMap::new();
    for s in sessions {
        if s.usage_by_model.is_empty() {
            // Sessions saved before per-model accounting.
            let e = map.entry(s.model.clone()).or_default();
            e.0 += 1;
            e.1 += s.usage.input_tokens;
            e.2 += s.usage.output_tokens;
        }
        for (model, u) in &s.usage_by_model {
            let e = map.entry(model.clone()).or_default();
            e.0 += 1;
            e.1 += u.input_tokens;
            e.2 += u.output_tokens;
        }
    }
    let mut rows: Vec<_> = map.into_iter().collect();
    rows.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
    rows
}

/// How full the context is (GRAFT-0099, after Claude Code's /context).
fn context_line(used: u64, window: Option<u64>) -> String {
    match window {
        _ if used == 0 => "context: no requests yet".into(),
        Some(w) if w > 0 => format!(
            "context: {used} of {w} tokens ({}%); compaction at 80%, or /compact now",
            used.saturating_mul(100) / w
        ),
        _ => format!("context: {used} tokens (no window set, so no automatic compaction)"),
    }
}

/// Lines describing a session's checkpoints (GRAFT-0046), for the CLI and chat.
fn checkpoint_lines(ws: &Path, session: &Session) -> Result<Vec<String>, String> {
    if session.checkpoints.is_empty() {
        return Ok(vec![format!("session {} has no checkpoints", session.id)]);
    }
    let cp = oxgraft_core::checkpoint::Checkpoints::open(ws)?;
    let mut out = vec![format!(
        "checkpoints of session {} (restore with: oxgraft restore N --session {}):",
        session.id, session.id
    )];
    let mut previous: Option<&str> = None;
    for (n, c) in session.checkpoints.iter().enumerate() {
        let stat = previous
            .and_then(|p| cp.diff_stat(p, &c.commit).ok())
            .and_then(|s| s.lines().last().map(|l| l.trim().to_string()))
            .unwrap_or_default();
        let label = render::escape_for_display(&c.label);
        // By characters, never bytes: a session-file string must not panic here (SPEC-0004 AC76).
        let commit = render::escape_for_display(&c.commit.chars().take(10).collect::<String>());
        out.push(format!("  {n:>3}  {label:<10} {commit}  {stat}"));
        previous = Some(&c.commit);
    }
    Ok(out)
}

/// What a restore puts back: the whole workspace, or only the paths the
/// agent's turns changed (GRAFT-0208).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestoreScope {
    All,
    Agent { force: bool },
}

/// `/restore N [--only-agent] [--force]` in chat.
fn parse_restore(args: &str) -> Option<(usize, RestoreScope)> {
    let (mut number, mut only_agent, mut force) = (None, false, false);
    for word in args.split_whitespace() {
        match word {
            "--only-agent" => only_agent = true,
            "--force" => force = true,
            n if number.is_none() => number = Some(n.parse().ok()?),
            _ => return None,
        }
    }
    match (number?, only_agent, force) {
        (_, false, true) => None,
        (n, false, false) => Some((n, RestoreScope::All)),
        (n, true, force) => Some((n, RestoreScope::Agent { force })),
    }
}

/// Paths for a restore message: escaped, at most 20, then a count.
fn path_list(paths: &[String]) -> String {
    let mut shown: Vec<String> = paths.iter().take(20).map(|p| render::escape_for_display(p)).collect();
    if paths.len() > 20 {
        shown.push(format!("+{} more", paths.len() - 20));
    }
    shown.join(", ")
}

/// Put the workspace back to checkpoint `number`, recording a pre-restore
/// checkpoint so the restore itself can be undone. Returns a message for the user.
fn restore_checkpoint(
    ws: &Path,
    session: &mut Session,
    number: usize,
    scope: RestoreScope,
) -> Result<String, (u8, String)> {
    let Some(target) = session.checkpoints.get(number).cloned() else {
        return Err(usage(format!(
            "session {} has {} checkpoint(s); run `oxgraft checkpoints {}`",
            session.id,
            session.checkpoints.len(),
            session.id
        )));
    };
    let cp = oxgraft_core::checkpoint::Checkpoints::open(ws).map_err(|e| (EXIT_ERROR, e))?;
    if let RestoreScope::Agent { force } = scope {
        // GRAFT-0208: only what the agent's turns changed; the safety
        // checkpoint is recorded by the restore once it goes ahead.
        let before = session.checkpoints.len();
        let done = cp.restore_agent_changes(&mut session.checkpoints, number, force);
        let started = session.checkpoints.len() > before;
        if started {
            let _ = session.save();
        }
        // A restore that failed after it began (a removal refused, say) may
        // have changed some paths already: say how to undo it (review fix,
        // SPEC-0004 AC60).
        let done = done.map_err(|e| {
            let mut e = render::escape_for_display(&e);
            if started {
                e.push_str(&format!(
                    "; some paths may already have been restored; undo with: oxgraft restore {} --session {}",
                    session.checkpoints.len() - 1,
                    session.id
                ));
            }
            (EXIT_ERROR, e)
        })?;
        let mut message = format!(
            "restored the agent's changes since checkpoint {number} ({}) of session {}",
            target.label, session.id
        );
        if done.restored.is_empty() && done.removed.is_empty() {
            message.push_str(": the agent changed nothing after it");
        }
        if !done.restored.is_empty() {
            message.push_str(&format!("\n  restored: {}", path_list(&done.restored)));
        }
        if !done.removed.is_empty() {
            message.push_str(&format!("\n  removed (created by the agent): {}", path_list(&done.removed)));
        }
        if !done.forced.is_empty() {
            message.push_str(&format!("\n  your changes overwritten (--force): {}", path_list(&done.forced)));
        }
        if !done.left_alone.is_empty() {
            message.push_str(&format!("\n  {}", left_alone_line(&done.left_alone)));
        }
        message.push_str(&format!(
            "\nother paths were left as they are (a path changed while the agent ran a shell command, hook or \
             other tool that can change any file counts as the agent's); undo with: oxgraft restore {} --session {}",
            session.checkpoints.len() - 1,
            session.id
        ));
        return Ok(message);
    }
    let done = cp.restore(&target.commit).map_err(|e| (EXIT_ERROR, e))?;
    session.checkpoints.push(oxgraft_core::session::CheckpointRecord {
        label: "pre-restore".into(),
        commit: done.safety,
        touched: None,
    });
    let _ = session.save();
    let undo = format!("undo with: oxgraft restore {} --session {}", session.checkpoints.len() - 1, session.id);
    if done.left_alone.is_empty() {
        return Ok(format!(
            "workspace restored to checkpoint {number} ({}) of session {}; {undo}",
            target.label, session.id
        ));
    }
    // Never "restored" for what wasn't (SPEC-0004 AC64).
    Ok(format!(
        "workspace files restored to checkpoint {number} ({}) of session {}, except:\n  {}\n{undo}",
        target.label,
        session.id,
        left_alone_line(&done.left_alone)
    ))
}

/// The restore message line for nested repositories an older checkpoint
/// holds only as commit ids (SPEC-0004 AC64).
fn left_alone_line(paths: &[String]) -> String {
    format!(
        "NOT restored, left as they are: {} (nested git repositories that an older version saved only as a \
         commit id)",
        path_list(paths)
    )
}

/// After a run, list what changed in the workspace and how to roll it back
/// (GRAFT-0048, after SWE-agent's review-on-submit). Uses the run's checkpoints.
fn change_summary(ws: &Path, session: &Session, before: usize) {
    let all = &session.checkpoints;
    if all.len() <= before {
        return; // no new checkpoint: nothing changed (or checkpoints are off)
    }
    // The run's starting state: its own "start" checkpoint, or the previous last one.
    let start = if all[before].label == "start" { before } else { before.saturating_sub(1) };
    let last = all.len() - 1;
    if start >= last {
        return;
    }
    let Ok(cp) = oxgraft_core::checkpoint::Checkpoints::open(ws) else { return };
    let Ok(stat) = cp.diff_stat(&all[start].commit, &all[last].commit) else { return };
    if stat.trim().is_empty() {
        return;
    }
    eprintln!("\nchanged in this run:");
    // File names are the repository's (SPEC-0004 AC79).
    for line in stat.lines() {
        eprintln!("  {}", render::escape_for_display(line.trim()));
    }
    eprintln!("undo all of it with: oxgraft restore {start} --session {}", render::escape_for_display(&session.id));
}

fn chat(common: &Common, resume: Option<String>, fork: Option<String>, approvals_from_stdin: bool) -> CliResult {
    let _stop_background = oxgraft_tools::background::StopOnDrop;
    let common = &resumed_common(common, resume.as_deref(), fork.as_deref())?;
    let s = setup(common)?;
    // GRAFT-0211 (trial, SPEC-0002 AC125-AC130): interactive sessions only.
    // What foreground commands leave in their process group is stopped with
    // the background commands when chat exits (`StopOnDrop`, `kill_all`).
    oxgraft_tools::background::set_stop_leftovers(s.stop_leftovers);
    let mut session = open_session(&s, resume, fork)?;
    // A planted `.oxgraft` or `.oxgraft/sessions` symlink: chat, but save nothing (SPEC-0004 AC53).
    if let Some(warning) = session.check_storage() {
        render::warn(warning);
    }
    inherit_archive(&session);
    // One process per session (GRAFT-0126); swapped on /resume and /clear.
    let mut _lock = session.lock().map_err(|e| (EXIT_ERROR, e))?;
    // What this chat enforces, kept in the session (GRAFT-0139).
    session.restrictions = flag_restrictions(common);
    let mut restrictions = session.restrictions.clone();
    // SPEC-0004 AC51: with stdin piped, the next line is the user's next
    // message, never an approval answer: prompts are declined, as in `run`.
    let approver: Box<dyn Approver> = if common.yes {
        Box::new(Unattended::new(common.yes_risky, &s.ws).with_git_rails(s.git_rails()))
    } else if std::io::stdin().is_terminal() || approvals_from_stdin {
        // Only a terminal is guarded against type-ahead (GRAFT-0213): piped
        // answers are read as they come (SPEC-0004 AC84).
        Box::new(TerminalApprover::new(&s.ws, std::io::stdin().is_terminal()).with_git_rails(s.git_rails()))
    } else {
        eprintln!(
            "oxgraft: notice: stdin is not a terminal: actions that need approval are declined (pass --yes to approve them)"
        );
        Box::new(Fixed(Answer::No))
    };
    // One toolkit per approval mode, so `/mode` can switch without restarting;
    // rebuilt with extra deny rules when `/resume` picks up a session's
    // (GRAFT-0139). They live until exit, like switched-to providers.
    // With diagnostics after edits, a second set for its gate (SPEC-0002 AC80).
    // SPEC-0006 AC435: each mode's toolkit has its own unattended check;
    // `/mode` prints a mode's finding when it switches to it.
    type Built = (&'static [Toolkit], Vec<Option<unattended::Finding>>);
    let build_toolkits = |deny: &[String], gate: bool| -> Result<Built, (u8, String)> {
        let built = MODES
            .iter()
            .map(|m| {
                let mut rules = mode_rules(m).map_err(usage)?;
                rules.extend(s.user_rules.clone());
                rules.extend(flag_rules(&[], deny));
                let rules = if gate { gate_rules(rules) } else { rules };
                let profile = Profile::from_toml(&s.profile_text).map_err(usage)?;
                let mut toolkit = Toolkit::assemble(
                    profile,
                    available_with(rules.clone(), &s.sandbox_network, Some(&s.ws), s.git_rails_protected_push),
                )
                .map_err(usage)?;
                // The diagnostics gate's toolkits judge edits, never commands.
                let approvals =
                    unattended::Approvals { mode: m, rules: &rules, yes: common.yes, yes_risky: common.yes_risky };
                let finding =
                    if gate { None } else { unattended::check(&toolkit, &approvals, s.unattended_requires_sandbox) };
                if let Some(f) = &finding {
                    unattended::apply(&mut toolkit, f);
                }
                Ok((toolkit, finding))
            })
            .collect::<Result<Vec<_>, (u8, String)>>()?;
        let (toolkits, findings): (Vec<_>, Vec<_>) = built.into_iter().unzip();
        Ok((Box::leak(toolkits.into_boxed_slice()), findings))
    };
    let (mut mode_toolkits, mut mode_findings) = build_toolkits(&[], false)?;
    let gate = s.diagnostics_gate.clone();
    let mut gate_toolkits = if gate.is_some() { build_toolkits(&[], true)?.0 } else { &[] };
    // Point the gate at mode `i` whenever the agent's toolkit changes.
    let sync_gate = |toolkits: &'static [Toolkit], i: usize| {
        if let (Some(g), Some(t)) = (&gate, toolkits.get(i)) {
            g.set(t);
        }
    };
    let (effort, thinking, bell) = (s.effort.clone(), s.thinking, s.bell);
    let fallbacks = s.fallbacks.clone();
    // The live "thinking" line (GRAFT-0180): decided once, from the terminal and config.
    let indicator_style = indicator::detect(s.thinking_indicator);
    let (context_window, context_window_default) = (s.context_window, s.context_window_default);
    let mut current_spec = s.model.clone();
    let mut mode = s.mode.clone();
    // The approval mode the model was last told about (GRAFT-0140).
    let mut mode_told = mode.clone();
    let mut agent = Agent::new(&s.toolkit, s.provider.as_ref(), s.tools, approver.as_ref(), s.config);
    agent.subagent = s.subagent.as_ref().map(|(p, m)| (p.as_ref(), m.clone()));
    eprintln!(
        "oxgraft · {} · profile {} · {}\nType a task, or /help for commands.",
        s.model,
        s.toolkit.profile.name,
        s.ws.display()
    );
    if session.messages.is_empty()
        && let Some(notice) = memory_notice(&agent.config)
    {
        eprintln!("{notice}");
    }
    let stdin = std::io::stdin();
    let mut last = 0;
    // Output of `!command` lines, passed to the model with the next message.
    let mut shell_context = String::new();
    loop {
        eprint!("\n> ");
        let _ = std::io::stderr().flush();
        let Some(input) = read_message(&mut stdin.lock()).map_err(usage)? else { break };
        let line = input.trim();
        // `/init` (GRAFT-0032 in chat): write or improve AGENTS.md.
        let line = if line == "/init" { INIT_TASK } else { line };
        match line {
            "" => continue,
            bang if bang.starts_with('!') => {
                let command = bang[1..].trim();
                if command.is_empty() {
                    eprintln!(
                        "usage: !<command> (runs it in the workspace; the output goes to the model with your next message)"
                    );
                    continue;
                }
                let (ok, output) = run_user_command(&s.ws, command, &agent.config.cancel);
                eprintln!("{output}");
                if !ok {
                    eprintln!("(command failed)");
                }
                let tail: String = {
                    let chars: Vec<char> = output.chars().collect();
                    chars[chars.len().saturating_sub(8_000)..].iter().collect()
                };
                shell_context.push_str(&format!("[I ran `{command}` myself; its output:]\n{tail}\n\n"));
                continue;
            }
            "/exit" | "/quit" => break,
            "/undo" => {
                match session.undo(&s.ws) {
                    // Escaped as `oxgraft undo` prints them (SPEC-0004 AC54, AC79).
                    Ok(lines) => {
                        for l in lines {
                            eprintln!("{}", render::escape_for_display(&l));
                        }
                        session.changed_files.clear();
                        let _ = session.save();
                    }
                    Err(e) => eprintln!("{}", render::escape_lines(&e.to_string())),
                }
                continue;
            }
            "/sessions" => {
                let (listed, skipped) = Session::list_reporting(&session.workspace);
                skipped.iter().for_each(render::warn);
                for s in listed {
                    eprintln!("{}  {}", render::escape_for_display(&s.id), render::escape_for_display(&s.title));
                }
                continue;
            }
            e if e == "/export" || e.starts_with("/export ") => {
                // GRAFT-0066 in chat: the conversation as Markdown.
                let name = e.trim_start_matches("/export").trim();
                let path =
                    if name.is_empty() { s.ws.join(format!("oxgraft-{}.md", session.id)) } else { s.ws.join(name) };
                match std::fs::write(&path, session.to_markdown()) {
                    Ok(()) => eprintln!("wrote {}", path.display()),
                    Err(err) => eprintln!("export: {}: {err}", path.display()),
                }
                continue;
            }
            r if r.starts_with("/resume") => {
                // GRAFT-0100: switch to a saved session (the current one is already saved).
                let id = r.trim_start_matches("/resume").trim();
                let id = if id.is_empty() { "last" } else { id };
                match load_session(&s.ws, id) {
                    Ok(other) if other.id == session.id => {
                        eprintln!("already in session {}", render::escape_for_display(&session.id))
                    }
                    // A profile can carry a sandbox; this chat can't switch profiles (GRAFT-0139).
                    Ok(other)
                        if other.restrictions.profile.is_some()
                            && other.restrictions.profile != restrictions.profile =>
                    {
                        eprintln!(
                            "resume: session {} was started with --profile {}; resume it with `oxgraft chat --resume {}`",
                            render::escape_for_display(&other.id),
                            render::escape_for_display(other.restrictions.profile.as_deref().unwrap_or_default()),
                            render::escape_for_display(&other.id)
                        );
                    }
                    Ok(mut other) => {
                        adopt_workspace(&mut other, &s.ws);
                        // Keep the stricter of this chat's restrictions and the session's (GRAFT-0139).
                        let mut current = restrictions.clone();
                        if current.mode.is_none() && !current.plan {
                            current.mode = Some(mode.clone());
                        }
                        let merged = restrict::stricter(&current, &other.restrictions);
                        let toolkits = if merged.deny_tools != restrictions.deny_tools {
                            let extra: Vec<String> =
                                merged.deny_tools.iter().filter(|d| !common.deny_tool.contains(d)).cloned().collect();
                            let built = build_toolkits(&extra, false).and_then(|t| {
                                Ok((t, if gate.is_some() { build_toolkits(&extra, true)?.0 } else { &[] }))
                            });
                            match built {
                                Ok(t) => Some(t),
                                Err((_, e)) => {
                                    eprintln!("resume: {}", render::escape_lines(&e));
                                    continue;
                                }
                            }
                        } else {
                            None
                        };
                        match other.lock() {
                            Ok(lock) => _lock = lock,
                            Err(e) => {
                                eprintln!("{}", render::escape_lines(&e.to_string()));
                                continue;
                            }
                        }
                        if let Some(((t, f), g)) = toolkits {
                            mode_toolkits = t;
                            mode_findings = f;
                            gate_toolkits = g;
                        }
                        session = other;
                        if merged.plan && !restrictions.plan {
                            set_plan(&mut agent.config, true);
                        }
                        if merged.plan || merged.mode.is_some() {
                            mode =
                                if merged.plan { "read-only".into() } else { merged.mode.clone().unwrap_or_default() };
                        }
                        if let Some(i) = MODES.iter().position(|x| *x == mode) {
                            agent.toolkit = &mode_toolkits[i];
                            sync_gate(gate_toolkits, i);
                        }
                        if merged != current {
                            eprintln!(
                                "kept the session's restrictions:{}",
                                render::escape_for_display(&restrict::flags(&merged))
                            );
                        }
                        restrictions = merged;
                        session.restrictions = restrictions.clone();
                        mode_told = mode.clone();
                        let last = session
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.role == oxgraft_seams::Role::Assistant && !m.text().trim().is_empty())
                            .map(|m| m.text().chars().take(200).collect::<String>())
                            .unwrap_or_default();
                        eprintln!(
                            "resumed session {}: {} ({} messages)",
                            render::escape_for_display(&session.id),
                            render::escape_for_display(&session.title),
                            session.messages.len()
                        );
                        if !last.is_empty() {
                            eprintln!("last reply: {}", render::plain(&last));
                        }
                    }
                    Err((_, e)) => eprintln!("resume: {}", render::escape_lines(&e)),
                }
                continue;
            }
            "/cost" | "/usage" => {
                eprintln!(
                    "session {}: {} input + {} output tokens, {} messages, {} files changed, {} compactions",
                    render::escape_for_display(&session.id),
                    session.usage.input_tokens,
                    session.usage.output_tokens,
                    session.messages.len(),
                    session.changed_files.len(),
                    session.compactions
                );
                eprintln!("{}", context_line(session.context_tokens, agent.config.context_window));
                if session.cache_misses > 0 {
                    // GRAFT-0188: requests that found the prompt cache cold.
                    eprintln!(
                        "prompt cache missed {} time(s), {} caused by Oxgraft changing the cached prefix",
                        session.cache_misses, session.harness_cache_misses
                    );
                }
                continue;
            }
            "/checkpoints" => {
                match checkpoint_lines(&s.ws, &session) {
                    Ok(lines) => lines.iter().for_each(|l| eprintln!("{l}")),
                    Err(e) => eprintln!("checkpoints: {}", render::escape_lines(&e)),
                }
                continue;
            }
            restore if restore.starts_with("/restore") => {
                // Messages name checkpoint labels from the session file (AC79).
                match parse_restore(restore.trim_start_matches("/restore")) {
                    Some((n, scope)) => match restore_checkpoint(&s.ws, &mut session, n, scope) {
                        Ok(message) => eprintln!("{}", render::escape_lines(&message)),
                        Err((_, e)) => eprintln!("restore: {}", render::escape_lines(&e)),
                    },
                    None => eprintln!("usage: /restore N [--only-agent [--force]] (see /checkpoints)"),
                }
                continue;
            }
            m if m == "/model" || m.starts_with("/model ") => {
                // GRAFT-0083: switch model mid-conversation; history is kept.
                let wanted = m.trim_start_matches("/model").trim();
                if wanted.is_empty() {
                    eprintln!(
                        "model: {} (switch with /model <provider/model> or an alias like sonnet)",
                        agent.config.model
                    );
                    continue;
                }
                let options = oxgraft_providers::Options {
                    effort: effort.clone(),
                    no_thinking: !thinking,
                    workspace: Some(s.ws.clone()),
                    headers: s.headers.clone(),
                };
                // GRAFT-0200: the new model heads the configured chain (SPEC-0001 AC123).
                let built = oxgraft_providers::parse_model(wanted)
                    .and_then(|r| oxgraft_providers::build(&r, &options).map(|p| (r, p)))
                    .map_err(|e| e.message)
                    .and_then(|(r, p)| fallbacks.wrap(&r, p, &s.fallback, &options, &agent.config).map(|p| (r, p)));
                match built {
                    Ok((r, provider)) => {
                        // Thinking blocks are bound to the model that wrote them, and tool
                        // ids differ between APIs: hand over through a summary written by
                        // the current model, so the new one gets plain text (review fix).
                        let foreign = session.messages.iter().flat_map(|m| &m.content).any(|b| {
                            matches!(b, oxgraft_seams::Block::Opaque { .. } | oxgraft_seams::Block::ToolUse { .. })
                        });
                        if foreign {
                            let mut renderer = render::Human::default();
                            agent.compact_session(&mut session, &mut |e: &Event| {
                                fallbacks.emit(e, &mut |e| renderer.event(e))
                            });
                        }
                        // The agent borrows its provider for the whole chat; a switched-to
                        // provider lives until exit (a few bytes per switch).
                        agent.provider = Box::leak(provider);
                        agent.config.model = r.model.clone();
                        agent.config.context_window =
                            if context_window_default && LOCAL_PROVIDERS.contains(&r.provider.as_str()) {
                                Some(LOCAL_CONTEXT_WINDOW)
                            } else {
                                context_window
                            };
                        current_spec = format!("{}/{}", r.provider, r.model);
                        session.model = current_spec.clone();
                        eprintln!("model: {} via {} (the edit format chosen at startup stays)", r.model, r.provider);
                    }
                    Err(e) => eprintln!("cannot switch to `{wanted}`: {e}"),
                }
                continue;
            }
            m if m == "/mode" || m.starts_with("/mode ") => {
                let wanted = m.trim_start_matches("/mode").trim();
                if wanted.is_empty() {
                    eprintln!("mode: {mode} (choose one of: {})", MODES.join(", "));
                } else if let Some(i) = MODES.iter().position(|x| *x == wanted) {
                    agent.toolkit = &mode_toolkits[i];
                    sync_gate(gate_toolkits, i);
                    mode = wanted.to_string();
                    // An explicit choice: the session keeps it (GRAFT-0139), and plan mode ends.
                    restrictions.mode = Some(mode.clone());
                    if restrictions.plan {
                        restrictions.plan = false;
                        set_plan(&mut agent.config, false);
                    }
                    session.restrictions = restrictions.clone();
                    if !session.messages.is_empty() {
                        let _ = session.save();
                    }
                    eprintln!("mode: {mode} (risky commands and protected paths still ask)");
                    if let Some(finding) = &mode_findings[i] {
                        unattended::print(finding);
                    }
                } else {
                    eprintln!("unknown mode `{wanted}`; choose one of: {}", MODES.join(", "));
                }
                continue;
            }
            "/commit" => {
                let session_files: Vec<PathBuf> = session.changed_files.iter().map(|r| r.path.clone()).collect();
                let timeout = oxgraft_core::git::WORKSPACE_TIMEOUT;
                match commit_with_message(&s.ws, agent.provider, &agent.config.model, &session_files, timeout) {
                    // The model wrote the commit message (SPEC-0004 AC79).
                    Ok(summary) => eprintln!("{}", render::escape_lines(&summary)),
                    Err(e) => eprintln!("commit: {}", render::escape_lines(&e)),
                }
                continue;
            }
            "/diff" => {
                match session_diff(&s.ws, &session) {
                    Ok(patch) => {
                        let lines: Vec<&str> = patch.lines().collect();
                        for l in lines.iter().take(400) {
                            eprintln!("{}", printable(l));
                        }
                        if lines.len() > 400 {
                            eprintln!(
                                "… {} more lines (oxgraft diff {} for all)",
                                lines.len() - 400,
                                render::escape_for_display(&session.id)
                            );
                        }
                    }
                    Err(e) => eprintln!("diff: {}", render::escape_lines(&e)),
                }
                continue;
            }
            "/compact" => {
                let mut renderer = render::Human::default();
                if agent.compact_session(&mut session, &mut |e: &Event| fallbacks.emit(e, &mut |e| renderer.event(e))) {
                    eprintln!("context compacted: {} messages summarised so far", session.archived_messages);
                } else {
                    eprintln!("nothing to compact");
                }
                continue;
            }
            "/clear" | "/new" => {
                session = Session::new(&current_spec, &s.toolkit.profile.name, &s.ws);
                session.restrictions = restrictions.clone();
                if let Some(warning) = session.check_storage() {
                    render::warn(warning);
                }
                _lock = session.lock().unwrap_or_else(|e| {
                    render::warn(e);
                    None
                });
                mode_told = mode.clone();
                eprintln!("started a new session {}", session.id);
                continue;
            }
            "/agents" => {
                // Named subagents (GRAFT-0106) the model can start with `task`.
                let types = &agent.config.subagent_types;
                if types.is_empty() {
                    eprintln!(
                        "no named subagents; add .agents/agents/<name>.md (or .claude/agents/) with a description \
                         and instructions"
                    );
                }
                for t in types {
                    let tools = match &t.tools {
                        None => "all subagent tools".to_string(),
                        Some(list) if list.is_empty() => "no tools".to_string(),
                        Some(list) => list.join(", "),
                    };
                    eprintln!("{}", render::escape_lines(&format!("{:<16} {} [{tools}]", t.name, t.description)));
                }
                continue;
            }
            "/help" => {
                eprintln!(
                    "/undo      restore files changed in this session\n/checkpoints  list workspace checkpoints\n\
                     /restore N  put the workspace back to checkpoint N (--only-agent: only what the agent changed)\n/cost      token usage for this session\n/compact   summarise the conversation to free context\n/diff      everything this session changed, as a patch\n/commit    commit staged changes (or tracked + session files) with a model-written message\n/agents    list named subagents\n/init      write or improve AGENTS.md for this repository\n/mode X    switch approvals: read-only, suggest, auto-edit, full-auto\n/model M   switch model (provider/model or alias), keeping the conversation\n\
                     /clear     start a new session (the old one stays saved)\n/sessions  list saved sessions\n/resume ID switch to a saved session (default: the latest)\n/export F  write this conversation as Markdown (default oxgraft-<id>.md)\n\
                     !cmd       run a shell command yourself; output goes with your next message\n\
                     \"\"\"        start or end a multi-line message (or end a line with \\ to continue)\n\
                     /exit      quit\nCtrl-C interrupts a running task; press it twice to quit."
                );
                for c in commands::discover(&s.ws) {
                    eprintln!("{}", render::escape_lines(&format!("/{:<10} {}", c.name, c.description)));
                }
                continue;
            }
            other if other.starts_with('/') && commands::expand(&s.ws, other).is_none() && !other.contains(' ') => {
                eprintln!("unknown command {other}; try /help");
                continue;
            }
            _ => {}
        }
        agent.config.cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut renderer = render::Human::with_indicator(indicator_style);
        let started = std::time::Instant::now();
        let before = session.checkpoints.len();
        // Custom commands (GRAFT-0057): `/name args` expands to the command's prompt.
        let task = commands::expand(&s.ws, line).unwrap_or_else(|| line.to_string());
        let mut task = format!("{}{task}", std::mem::take(&mut shell_context));
        // Tell the model when the approval mode changed (GRAFT-0140): a note in
        // this new message, so history is only appended to.
        if mode != mode_told {
            task.push_str(&format!("\n\n{}", mode_note(&mode)));
            mode_told = mode.clone();
        }
        // GRAFT-0200: the chain's switches are shown in chat too (SPEC-0001 AC123).
        let outcome = agent.run(&mut session, &task, &mut |e: &Event| fallbacks.emit(e, &mut |e| renderer.event(e)));
        change_summary(&s.ws, &session, before);
        ring_if_long(started, bell);
        last = status_code(&outcome.status);
    }
    // Stdio MCP servers get stdin EOF, then TERM, then KILL (GRAFT-0218)
    // before `kill_all` sends what is left `SIGKILL`.
    oxgraft_tools::mcp::stop_servers();
    oxgraft_tools::background::kill_all();
    let id = render::escape_for_display(&session.id);
    eprintln!("session {id} saved");
    // Output stopped mid-chat (SPEC-0004 AC90): the chat carried on without
    // stdout; said once here, with `run`'s exit codes.
    Ok(stdout_stopped(last, &format!(" and the chat went on (session {id})")))
}

/// Turn plan mode (GRAFT-0070) on or off for the following messages.
fn set_plan(config: &mut AgentConfig, on: bool) {
    let mut parts: Vec<String> = config
        .append_system
        .take()
        .map(|a| a.split("\n\n").filter(|p| *p != PLAN_INSTRUCTIONS).map(str::to_string).collect())
        .unwrap_or_default();
    if on {
        parts.push(PLAN_INSTRUCTIONS.into());
    }
    config.todo_reminder = !on;
    config.plan_mode = on;
    config.append_system = if parts.is_empty() { None } else { Some(parts.join("\n\n")) };
}

/// The note added to the next message after `/mode` (GRAFT-0140, after Qwen
/// Code's permission-mode notice), so the model doesn't keep trying what the
/// new mode refuses, or keep asking for what it now allows.
fn mode_note(mode: &str) -> String {
    let what = match mode {
        "read-only" => "edits, shell commands and MCP tools will be refused; describe changes instead",
        "suggest" => "edits and shell commands need the user's approval",
        "auto-edit" => "edits run without asking; shell commands need the user's approval",
        "full-auto" => "edits and shell commands run without asking (risky ones still ask)",
        _ => "some actions may now be refused or need approval",
    };
    format!("[Approval mode is now {mode}: {what}.]")
}

/// Prompts on the terminal for `ask` decisions.
/// `--yes`: approve every ask except risk-rail shell commands (GRAFT-0149, after
/// Kimi Code's `/yolo`): those are what the rails exist for, and nobody is watching.
struct Unattended {
    risky: bool,
    /// The workspace root for the target rails (review fix 376).
    workspace: Vec<String>,
    /// The git history rails, when the profile's approval strategy has them
    /// (GRAFT-0215).
    git: Option<oxgraft_strategies::approval::GitRails>,
}

impl Unattended {
    fn new(risky: bool, ws: &Path) -> Self {
        Self { risky, workspace: oxgraft_strategies::approval::workspace_roots(ws), git: None }
    }

    /// Judge the git history rails too (GRAFT-0215).
    fn with_git_rails(mut self, git: Option<oxgraft_strategies::approval::GitRails>) -> Self {
        self.git = git;
        self
    }
}

/// The risk rail `action` hits, if any: the rails every policy has, and the
/// git history rails when `git` is set (GRAFT-0215). `action.tool`, not the
/// tool name: custom tools (GRAFT-0166) are judged as `bash`.
fn shell_rail(
    action: &Action,
    workspace: &[String],
    git: Option<oxgraft_strategies::approval::GitRails>,
) -> Option<&'static str> {
    if action.tool != "bash" {
        return None;
    }
    let roots = scratch_roots().with(workspace);
    oxgraft_strategies::approval::shell_risk_in(&action.resource, &roots)
        .or_else(|| git.and_then(|g| oxgraft_strategies::approval::git_history_risk_in(&action.resource, &roots, g)))
}

impl Setup {
    /// The git history rails the approvers judge, when the profile's
    /// approval strategy is `git_history_rails` (GRAFT-0215).
    fn git_rails(&self) -> Option<oxgraft_strategies::approval::GitRails> {
        (self.toolkit.approval.info().id == "git_history_rails")
            .then_some(oxgraft_strategies::approval::GitRails { protected_push: self.git_rails_protected_push })
    }
}

impl Approver for Unattended {
    fn approve(&self, tool: &str, action: &Action, _input: &Value) -> Answer {
        // GRAFT-0170: a note shapes every later session, so only a person saves it.
        if tool == oxgraft_core::memory::TOOL {
            return Answer::NoWith(
                "not saved: --yes (and --yes-risky) never approve memory notes; only the user can, in an \
                 interactive session. Do not say the note was saved."
                    .into(),
            );
        }
        match shell_rail(action, &self.workspace, self.git) {
            Some(why) if !self.risky => Answer::NoWith(format!(
                "not approved automatically: {why}. --yes does not cover risky commands (the user can rerun \
                 with --yes-risky). Find a safer way, or finish and say what the user should run."
            )),
            _ => Answer::Yes,
        }
    }
}

#[derive(Default)]
struct TerminalApprover {
    /// The workspace root for the target rails (review fix 376).
    workspace: Vec<String>,
    /// On a terminal: lines read sooner than this after a prompt appeared
    /// were typed before it, and don't answer it (GRAFT-0213). `None` when
    /// answers are piped (SPEC-0004 AC51's `--approvals-from-stdin`).
    type_ahead: Option<std::time::Duration>,
    /// The git history rails, when the profile's approval strategy has them
    /// (GRAFT-0215): asked every time, with no "always".
    git: Option<oxgraft_strategies::approval::GitRails>,
}

/// GRAFT-0213 (after Codewhale v0.10.5's 750 ms Enter guard; clean-room): a
/// line that arrives this soon after an approval prompt is shown was typed
/// (or pasted) before it, or was already on its way, so it is set aside and
/// the prompt asked again (SPEC-0004 AC82).
const TYPE_AHEAD_WINDOW: std::time::Duration = std::time::Duration::from_millis(750);

impl TerminalApprover {
    /// `terminal`: stdin is an interactive terminal, so type-ahead is guarded.
    fn new(ws: &Path, terminal: bool) -> Self {
        Self {
            workspace: oxgraft_strategies::approval::workspace_roots(ws),
            type_ahead: terminal.then_some(TYPE_AHEAD_WINDOW),
            git: None,
        }
    }

    /// Judge the git history rails too (GRAFT-0215).
    fn with_git_rails(mut self, git: Option<oxgraft_strategies::approval::GitRails>) -> Self {
        self.git = git;
        self
    }

    /// Show `prompt` and read one answer into `answer`; 0 at end of input.
    /// With the type-ahead guard (GRAFT-0213), what the terminal holds unread
    /// is discarded first, and a line read within the window is not returned:
    /// a notice names it and the prompt is shown again (SPEC-0004 AC82, AC83).
    fn prompt_and_read(&self, prompt: &str, answer: &mut String) -> usize {
        loop {
            if self.type_ahead.is_some() {
                discard_pending_input();
            }
            eprint!("{prompt}");
            let _ = std::io::stderr().flush();
            let shown = std::time::Instant::now();
            answer.clear();
            let n = read_answer(answer);
            match self.type_ahead {
                Some(window) if n > 0 && shown.elapsed() < window => {
                    let line = answer.trim();
                    let cut: String = line.chars().take(60).collect();
                    let more = if cut.len() < line.len() { "…" } else { "" };
                    eprintln!(
                        "    ignored \"{}{more}\": it was typed before this prompt appeared. Answer again.",
                        printable(&cut)
                    );
                }
                _ => return n,
            }
        }
    }
}

/// Drop what was typed at the terminal and not read yet (SPEC-0004 AC83).
/// Unix only (`tcflush`, safe through rustix); Windows has no safe call for
/// it, so there the time window alone sets such input aside. A failure is
/// ignored for the same reason: the window still applies.
fn discard_pending_input() {
    #[cfg(unix)]
    {
        let _ = rustix::termios::tcflush(std::io::stdin(), rustix::termios::QueueSelector::IFlush);
    }
}

/// Read one answer to an approval prompt from stdin; 0 at end of input.
#[cfg(not(test))]
fn read_answer(line: &mut String) -> usize {
    std::io::stdin().lock().read_line(line).unwrap_or(0)
}

// Tests answer from a script and record whether the "thinking" line was held
// off screen while each answer was read (SPEC-0004 AC43).
#[cfg(test)]
thread_local! {
    static ANSWERS: std::cell::RefCell<Vec<(&'static str, Option<bool>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A scripted answer that starts with `~` is typed this long after the
/// prompt appeared (GRAFT-0213 tests); others arrive at once.
#[cfg(test)]
const LATE_ANSWER: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(test)]
fn read_answer(line: &mut String) -> usize {
    ANSWERS.with_borrow_mut(|answers| {
        let Some(next) = answers.iter_mut().find(|(_, open)| open.is_none()) else { return 0 };
        next.1 = Some(indicator::testing::prompt_open());
        let text = match next.0.strip_prefix('~') {
            Some(late) => {
                std::thread::sleep(LATE_ANSWER);
                late
            }
            None => next.0,
        };
        line.push_str(text);
        line.push('\n');
        line.len()
    })
}

/// Why a pre_tool hook asked (GRAFT-0184), line by line, escaped like every
/// prompt so a hook (or a model-written file it quotes) can't repaint the screen.
fn hook_reason_lines(reason: &str) -> Vec<String> {
    let mut lines = reason.lines();
    let mut out =
        vec![format!("  ! a pre_tool hook asks you to decide: {}", printable(lines.next().unwrap_or_default()))];
    out.extend(lines.map(|l| format!("    {}", printable(l))));
    out
}

/// The sandbox expansion prompt (GRAFT-0178): what was refused, exactly what
/// would be allowed (escaped like every prompt), and the scope.
fn expansion_prompt(request: &oxgraft_core::sandbox_expansion::Request) -> (String, String) {
    use oxgraft_core::sandbox_expansion::Grant;
    let what = match &request.grant {
        Grant::Write(path) => format!("write access to {}", render::escape_for_display(&path.to_string_lossy())),
        Grant::Host(host) if host.contains(':') => {
            format!("network access to {} through the sandbox proxy", render::escape_for_display(host))
        }
        Grant::Host(host) => format!(
            "network access to {} through the sandbox proxy (HTTPS on port 443, plain HTTP on any port)",
            render::escape_for_display(host)
        ),
    };
    let header = format!(
        "  ! the sandbox refused {} for: {}",
        render::escape_for_display(&request.denied),
        printable(&request.command)
    );
    (header, what)
}

impl Approver for TerminalApprover {
    fn is_person(&self) -> bool {
        true
    }

    fn approve_expansion(
        &self,
        request: &oxgraft_core::sandbox_expansion::Request,
    ) -> oxgraft_core::sandbox_expansion::Answer {
        use oxgraft_core::sandbox_expansion::Answer as Expand;
        let (header, what) = expansion_prompt(request);
        // Never draw the "thinking" line over a prompt (GRAFT-0180).
        let _prompt = indicator::prompt();
        eprintln!("{header}");
        loop {
            let prompt =
                format!("  re-run it with {what}? [y]es, this command only / [a]lways for this session / [n]o: ");
            let mut answer = String::new();
            if self.prompt_and_read(&prompt, &mut answer) == 0 {
                return Expand::No;
            }
            match answer.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => return Expand::Once,
                "a" | "always" => return Expand::Session,
                "n" | "no" | "" => return Expand::No,
                _ => continue,
            }
        }
    }

    fn approve(&self, tool: &str, action: &Action, input: &Value) -> Answer {
        self.ask(tool, action, input, None)
    }

    // GRAFT-0184: the hook's reason, escaped, and no "always".
    fn approve_hook(&self, tool: &str, action: &Action, input: &Value, reason: &str) -> Answer {
        self.ask(tool, action, input, Some(reason))
    }
}

impl TerminalApprover {
    /// The approval prompt; `hook` is the reason a pre_tool hook asked for it
    /// (GRAFT-0184), shown escaped, and such a call is never offered "always".
    fn ask(&self, tool: &str, action: &Action, input: &Value, hook: Option<&str>) -> Answer {
        let detail = approval_detail(tool, action, input);
        let shown = render::escape_for_display(tool);
        // Never draw the "thinking" line over a prompt (GRAFT-0180).
        let _prompt = indicator::prompt();
        // Show what will change before asking (GRAFT-0029, as Cline and Claude Code do).
        for line in preview_lines(tool, input, 40) {
            eprintln!("    │ {}", printable(&line));
        }
        // Risk rails (GRAFT-0042): say why, and don't offer "always". Memory
        // notes (GRAFT-0170) are asked about every time too. `action.tool`, not the
        // tool name: custom tools (GRAFT-0166) are judged as `bash`.
        let risk = if tool == oxgraft_core::memory::TOOL {
            Some(oxgraft_core::memory::RISK)
        } else {
            shell_rail(action, &self.workspace, self.git)
        };
        if let Some(why) = risk {
            eprintln!("  ! risky: {why}. This is asked every time.");
        }
        for line in hook.map(hook_reason_lines).unwrap_or_default() {
            eprintln!("{line}");
        }
        // Commands can be rewritten before they run (GRAFT-0161, after Warp).
        let command = input.get("command").and_then(Value::as_str);
        let edit = if command.is_some() { " / [e]dit" } else { "" };
        // SPEC-0006 AC311: "always" is an answer only where the prompt offers it.
        let offers_always = risk.is_none() && hook.is_none();
        let not_offered = || eprintln!("    \"always\" is not offered here: this is asked every time. Answer y or n.");
        loop {
            let prompt = if !offers_always {
                format!("  allow {shown}: {detail}? [y]es / [n]o{edit}, or say what to do instead: ")
            } else {
                // Keyed on what runs (C5 review fix): a custom tool gets bash's prefixes.
                let scope = match if action.tool == "bash" { "bash" } else { tool } {
                    "bash" => {
                        let keys = oxgraft_core::agent::always_keys("bash", &action.resource);
                        if keys.is_empty() {
                            "this exact command".to_string()
                        } else {
                            keys.iter()
                                .map(|k| format!("`{}`", render::escape_for_display(k.trim_start_matches("bash:"))))
                                .collect::<Vec<_>>()
                                .join(" + ")
                        }
                    }
                    "web_fetch" => oxgraft_core::agent::always_keys(tool, &action.resource)
                        .first()
                        .map_or("this URL".to_string(), |k| {
                            render::escape_for_display(k.trim_start_matches("web_fetch:"))
                        }),
                    _ => format!("all {shown}"),
                };
                format!(
                    "  allow {shown}: {detail}? [y]es / [n]o / [a]lways for {scope}{edit}, or say what to do instead: "
                )
            };
            let mut answer = String::new();
            if self.prompt_and_read(&prompt, &mut answer) == 0 {
                return Answer::No;
            }
            match answer.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => return Answer::Yes,
                "n" | "no" | "" => return Answer::No,
                "a" | "always" if offers_always => return Answer::Always,
                "a" | "always" => not_offered(),
                "e" | "edit" if command.is_some() => {
                    eprintln!("    current: {}", printable(command.unwrap_or_default()));
                    // Guarded like the approval prompt (SPEC-0004 AC85).
                    let mut line = String::new();
                    if self.prompt_and_read("    run instead (empty to go back): ", &mut line) == 0 {
                        return Answer::No;
                    }
                    match line.trim() {
                        "" => continue,
                        edited => return Answer::Edit(edited.to_string()),
                    }
                }
                text => match classify_answer(text, answer.trim()) {
                    Some(Answer::Always) if !offers_always => not_offered(),
                    Some(a) => return a,
                    None => continue,
                },
            }
        }
    }
}

/// `doctor --live`: one plain streamed reply, then one forced tool call. Returns
/// (ok, check, detail) lines. Costs a few hundred tokens.
fn live_checks(provider: &dyn oxgraft_seams::Provider, model: &str) -> Vec<(bool, &'static str, String)> {
    use oxgraft_seams::{Block, CompletionRequest, Message, ToolSpec};
    let mut out = Vec::new();
    let plain = CompletionRequest {
        model: model.to_string(),
        system: "You are a connectivity check. Answer with exactly one word.".into(),
        messages: vec![Message::user("Reply with the word: ready")],
        tools: Vec::new(),
        max_tokens: 4096,
        session_id: None,
    };
    let start = std::time::Instant::now();
    let mut deltas = 0usize;
    match provider.stream(&plain, &mut |_| deltas += 1) {
        Ok(c) => {
            let text = Message::assistant(c.content).text();
            if text.trim().is_empty() {
                out.push((
                    false,
                    "live reply",
                    "the model returned no text (raise max_tokens, or set thinking = false)".into(),
                ));
                return out;
            }
            let shown: String = text.trim().chars().take(60).collect();
            out.push((
                true,
                "live reply",
                format!(
                    "{:.1}s, {deltas} streamed chunk(s), {} in / {} out tokens: {shown:?}",
                    start.elapsed().as_secs_f64(),
                    c.usage.input_tokens,
                    c.usage.output_tokens
                ),
            ));
        }
        Err(e) => {
            out.push((false, "live reply", format!("{} (try OXGRAFT_STREAM=0 if only streaming fails)", e)));
            return out;
        }
    }
    let tools = CompletionRequest {
        model: model.to_string(),
        system: "You are a connectivity check. Use the tool you are given.".into(),
        messages: vec![Message::user("Call the `echo` tool with text \"ping\". Do not answer in prose.")],
        tools: vec![ToolSpec {
            name: "echo".into(),
            description: "Echo text back.".into(),
            input_schema: serde_json::json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}),
        }],
        max_tokens: 4096,
        session_id: None,
    };
    match provider.complete(&tools) {
        Ok(c) => {
            let call = c.content.iter().find_map(|b| match b {
                Block::ToolUse { name, input, .. } => Some((name.clone(), input.clone())),
                _ => None,
            });
            match call {
                Some((name, input)) if name == "echo" && input.is_object() => {
                    out.push((true, "live tools", format!("tool call works: echo {input}")))
                }
                Some((name, input)) => out.push((false, "live tools", format!("malformed tool call: {name} {input}"))),
                None => out.push((
                    false,
                    "live tools",
                    "the model answered without calling the tool; it may not support tool calling, which Oxgraft needs"
                        .into(),
                )),
            }
        }
        Err(e) => out.push((false, "live tools", e.to_string())),
    }
    out
}

/// `oxgraft doctor` (GRAFT-0031, after Claude Code's /doctor): check everything a
/// session depends on and say what to fix. Exit 0 if a session can start.
fn doctor(common: &Common, live: bool) -> CliResult {
    let ws = workspace(common)?;
    let mut problems = 0;
    let mut line = |ok: bool, what: &str, detail: String| {
        if !ok {
            problems += 1;
        }
        println!("{} {what:<14} {}", if ok { "ok  " } else { "FAIL" }, render::escape_lines(&detail));
    };
    println!("oxgraft {} · workspace {}", env!("CARGO_PKG_VERSION"), ws.display());
    let flags = config::Flags {
        model: common.model.as_deref(),
        profile: common.profile.as_deref(),
        effort: common.effort.as_deref(),
        max_turns: common.max_turns,
        approval_mode: if common.plan { Some("read-only") } else { common.mode.as_deref() },
        instructions: common.append_system_prompt.as_deref(),
    };
    let cfg = match config::resolve(&ws, &flags) {
        Ok(c) => {
            let sources = if c.sources.is_empty() { "defaults only".to_string() } else { c.sources.join(", ") };
            line(true, "config", sources);
            for w in &c.warnings {
                println!("warn {:<14} {}", "config", render::escape_lines(w));
            }
            Some(c)
        }
        Err(e) => {
            line(false, "config", e);
            None
        }
    };
    if let Some(cfg) = &cfg {
        // GRAFT-0214: the headers helper is checked and named here, not run.
        let headers = match cfg.headers_command(&ws) {
            Ok(h) => {
                if let Some(s) = &cfg.headers {
                    let program = s.argv.first().map_or("", String::as_str);
                    line(true, "headers", format!("`{program}` for {} (not run by doctor)", s.providers.join(", ")));
                }
                h
            }
            Err(e) => {
                line(false, "headers", e);
                None
            }
        };
        match &cfg.model {
            None => {
                line(false, "model", "none configured: set ANTHROPIC_API_KEY or pass --model provider/model".into())
            }
            Some(spec) => match oxgraft_providers::parse_model(spec).and_then(|m| {
                oxgraft_providers::build(
                    &m,
                    &oxgraft_providers::Options {
                        workspace: Some(ws.clone()),
                        headers: headers.clone(),
                        ..Default::default()
                    },
                )
                .map(|_| m)
            }) {
                Ok(m) => {
                    line(true, "model", format!("{spec} (credentials found for `{}`)", m.provider));
                    if m.provider == "ollama" {
                        println!(
                            "warn {:<14} Ollama's default context is small and it silently drops the start of long \
                             prompts. Start the server with OLLAMA_CONTEXT_LENGTH=32768 (or more) and pick a model \
                             that supports tool calling; `oxgraft doctor --live` checks tools.",
                            "ollama"
                        );
                    }
                    if live {
                        let options = oxgraft_providers::Options {
                            effort: cfg.effort.clone(),
                            no_thinking: !cfg.thinking,
                            workspace: Some(ws.clone()),
                            headers: headers.clone(),
                        };
                        match oxgraft_providers::build(&m, &options) {
                            Ok(provider) => {
                                for (ok, what, detail) in live_checks(provider.as_ref(), &m.model) {
                                    line(ok, what, detail);
                                }
                            }
                            Err(e) => line(false, "live", e.message),
                        }
                    }
                }
                Err(e) => line(false, "model", format!("{spec}: {}", e.message)),
            },
        }
        // The subagent's model needs working credentials too.
        if let Some(spec) = &cfg.subagent_model {
            let options = oxgraft_providers::Options {
                effort: cfg.effort.clone(),
                no_thinking: !cfg.thinking,
                workspace: Some(ws.clone()),
                headers: headers.clone(),
            };
            match oxgraft_providers::parse_model(spec).and_then(|m| oxgraft_providers::build(&m, &options).map(|_| m)) {
                Ok(m) => line(true, "subagent", format!("{spec} (credentials found for `{}`)", m.provider)),
                Err(e) => line(false, "subagent", format!("{spec}: {}", e.message)),
            }
        }
        match profiles::load(
            &ws,
            &profiles::resolve_auto(&cfg.profile, cfg.model.as_deref().unwrap_or("")),
            cfg.trusted,
        )
        .and_then(|(src, t)| {
            Profile::from_toml(&t)
                .map_err(|e| e.to_string())
                .and_then(|p| Toolkit::assemble(p, available()).map_err(|e| e.to_string()))
                .map(|tk| (src, tk))
        }) {
            Ok((src, tk)) => {
                line(true, "profile", format!("{} ({src}), sandbox `{}`", tk.profile.name, tk.sandbox.info().id));
                if tk.sandbox.info().id != "none" {
                    match oxgraft_tools::sandbox_check(&ws) {
                        Ok(program) => line(true, "sandbox", format!("OS sandbox works here ({program})")),
                        Err(e) => line(false, "sandbox", format!("{e} (shell commands will be refused)")),
                    }
                    if !cfg.sandbox_network.is_empty() {
                        line(
                            true,
                            "sandbox network",
                            format!("HTTP(S) through the egress proxy to {}", cfg.sandbox_network.join(", ")),
                        );
                    }
                }
            }
            Err(e) => line(false, "profile", e),
        }
        let plan = StartPlan::new(cfg, &ws);
        for (name, server) in &cfg.mcp_servers {
            let start_in = match plan.server(&ws, name, server) {
                Ok(dir) => dir,
                Err(e) => {
                    line(false, "mcp", e);
                    continue;
                }
            };
            match oxgraft_tools::mcp::connect(name, server, &ws, start_in) {
                Ok((tools, left_out)) => {
                    line(true, "mcp", format!("{name}: {} tools", tools.len()));
                    left_out.into_iter().for_each(|w| line(false, "mcp", w));
                }
                Err(e) => line(false, "mcp", e),
            }
        }
        for (name, server) in &cfg.lsp_servers {
            let path = std::env::var_os("PATH");
            match oxgraft_tools::lsp::resolve_program(&server.command, &ws, path.as_deref()) {
                Ok(p) => line(true, "lsp", format!("{name}: {}", p.display())),
                Err(e) => line(false, "lsp", format!("{name}: {e}")),
            }
        }
    }
    let shell = match oxgraft_tools::shell_kind() {
        oxgraft_tools::ShellKind::Posix(p) => format!("POSIX sh ({})", p.display()),
        oxgraft_tools::ShellKind::PowerShell => "PowerShell (install Git for Windows for a POSIX sh)".into(),
    };
    line(true, "shell", shell);
    let git = oxgraft_core::prompt::git_summary(&ws)
        .map(|s| s.lines().next().unwrap_or("").trim().trim_start_matches("- ").to_string());
    line(true, "git", git.unwrap_or_else(|| "not a git repository (undo still works)".into()));
    let instructions: Vec<&str> =
        oxgraft_core::prompt::INSTRUCTION_FILES.iter().copied().filter(|f| ws.join(f).is_file()).collect();
    line(
        true,
        "instructions",
        if instructions.is_empty() { "none (AGENTS.md recommended)".into() } else { instructions.join(", ") },
    );
    let (skills, skipped) = oxgraft_tools::discover_skills_reporting(&ws);
    line(true, "skills", format!("{} found", skills.len()));
    // GRAFT-0194: each skill file that was not loaded, with why.
    for s in &skipped {
        println!(
            "warn {:<14} {}",
            "skills",
            render::escape_lines(&format!("skipped {}: {}", s.path.display(), s.reason))
        );
    }
    for (path, reason) in commands::skipped(&ws) {
        println!("warn {:<14} {}", "commands", render::escape_lines(&format!("skipped {}: {reason}", path.display())));
    }
    if let Some(cfg) = &cfg {
        line(
            true,
            "trust",
            if cfg.trusted {
                "trusted: this repo's hooks, MCP servers, rules, model and profile apply".into()
            } else {
                "not trusted: this repo's hooks, MCP servers, rules, model and profile are ignored".into()
            },
        );
        // Named subagents (GRAFT-0106): which loaded, and whether the repo's were skipped.
        let loaded = agents::discover(&ws, cfg.trusted);
        let in_repo = agents::repo_files(&ws);
        let mut text = if loaded.is_empty() {
            "none".to_string()
        } else {
            loaded.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
        };
        if !cfg.trusted && in_repo > 0 {
            text.push_str(&format!(" ({in_repo} in this repo ignored: not trusted)"));
        }
        line(true, "agents", text);
        for (path, reason) in agents::skipped(&ws, cfg.trusted) {
            println!(
                "warn {:<14} {}",
                "agents",
                render::escape_lines(&format!("skipped {}: {reason}", path.display()))
            );
        }
        match mode_rules(&cfg.approval_mode) {
            Ok(_) => line(true, "approvals", format!("mode `{}` (risky commands always ask)", cfg.approval_mode)),
            Err(e) => line(false, "approvals", e),
        }
        let checkpoints = if !cfg.checkpoints {
            "off (`checkpoints = false`)".to_string()
        } else {
            match oxgraft_core::checkpoint::Checkpoints::check(&ws) {
                Ok(()) => format!(
                    "on: snapshots after changing turns in {}",
                    oxgraft_core::checkpoint::Checkpoints::location(&ws)
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                ),
                Err(e) => format!("unavailable: {e} (`oxgraft undo` still works)"),
            }
        };
        line(true, "checkpoints", checkpoints);
        line(true, "streaming", if cfg.stream { "on".into() } else { "off".into() });
    }
    println!("\n{}", if problems == 0 { "ready".to_string() } else { format!("{problems} problem(s) found") });
    Ok(if problems == 0 { 0 } else { EXIT_USAGE })
}

#[cfg(test)]
mod input_tests {
    use super::read_message;

    // Review fix: repeatable shared options combine across both positions.
    #[test]
    fn repeatable_shared_options_combine_across_positions() {
        let args = ["oxgraft", "--deny-tool", "bash", "--allow-tool", "read", "run", "--deny-tool", "write", "x"];
        let cli = super::parse_cli(args.iter().map(Into::into)).unwrap();
        assert_eq!(cli.common.deny_tool, ["bash", "write"]);
        assert_eq!(cli.common.allow_tool, ["read"]);
        let cli = super::parse_cli(["oxgraft", "--deny-tool", "bash"].iter().map(Into::into)).unwrap();
        assert_eq!(cli.common.deny_tool, ["bash"]);
        // Every repeatable global option must be handled this way, or a later
        // occurrence silently replaces an earlier one.
        use clap::CommandFactory as _;
        for a in super::Cli::command().get_arguments() {
            if a.is_global_set() && matches!(a.get_action(), clap::ArgAction::Append) {
                assert!(super::REPEATABLE_SHARED.iter().any(|(id, _)| a.get_id() == *id), "{}", a.get_id());
            }
        }
    }

    #[test]
    fn context_usage_lines() {
        assert_eq!(super::context_line(0, Some(100)), "context: no requests yet");
        assert!(super::context_line(50_000, Some(200_000)).starts_with("context: 50000 of 200000 tokens (25%)"));
        assert!(super::context_line(10, None).contains("no automatic compaction"));
    }

    #[test]
    fn approval_answers_are_read_generously() {
        use oxgraft_core::Answer;
        let a = |t: &str| super::classify_answer(&t.to_ascii_lowercase(), t);
        for yes in ["yes please", "okay", "Sure!", "allow", "ok go"] {
            assert_eq!(a(yes), Some(Answer::Yes), "{yes}");
        }
        assert_eq!(a("always please"), Some(Answer::Always));
        assert_eq!(a("no thanks"), Some(Answer::NoWith("thanks".into())));
        assert_eq!(a("no, use cargo check instead"), Some(Answer::NoWith("use cargo check instead".into())));
        assert_eq!(a("nope"), Some(Answer::No));
        assert_eq!(a("use the read tool"), Some(Answer::NoWith("use the read tool".into())));
        assert_eq!(a("xy"), None);
        assert_eq!(super::printable("a\x1b[2Jb\rc\td"), r"a\x1b[2Jb\x0dc    d");
        assert_eq!(super::printable("x\u{202e}y\u{200b}"), r"x\u{202e}y\u{200b}");
        let action = super::Action { tool: "write".into(), resource: "a\u{202e}b.txt".into() };
        let input = serde_json::json!({"content": "xyz"});
        assert_eq!(super::approval_detail("write", &action, &input), r"a\u{202e}b.txt (3 bytes)");
    }

    #[test]
    fn edit_previews_show_old_and_new() {
        let p = super::preview_lines(
            "edit",
            &serde_json::json!({"path": "a", "old_string": "x = 1", "new_string": "x = 2"}),
            40,
        );
        assert_eq!(p, vec!["- x = 1", "+ x = 2"]);
        let batch = serde_json::json!({"edits": [{"old_string": "a", "new_string": "b"}, {"old_string": "c", "new_string": "d"}]});
        assert_eq!(super::preview_lines("edit", &batch, 40), vec!["- a", "+ b", "···", "- c", "+ d"]);
        let long = serde_json::json!({"content": "1\n2\n3\n4"});
        assert_eq!(super::preview_lines("write", &long, 2), vec!["1", "2", "… 2 more lines"]);
        assert!(super::preview_lines("bash", &serde_json::json!({"command": "ls"}), 40).is_empty());
    }

    #[test]
    fn multi_line_messages() {
        let mut input = std::io::Cursor::new("one line\nfirst \\\nsecond\n\"\"\"\nblock a\n\nblock b\n\"\"\"\nlast");
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("one line"));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("first \nsecond"));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("block a\n\nblock b"));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("last"));
        assert_eq!(read_message(&mut input).unwrap(), None);
    }

    // SPEC-0004 AC81: a line that isn't UTF-8 is decoded lossily, and the
    // lines after it are still read.
    #[test]
    fn invalid_utf8_lines_are_decoded_lossily() {
        let mut input = std::io::Cursor::new(b"hello\n\xff\xfe bad\nsecond\n".to_vec());
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("hello"));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("\u{fffd}\u{fffd} bad"));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("second"));
        assert_eq!(read_message(&mut input).unwrap(), None);
    }
}

#[cfg(test)]
mod diagnostics_gate_tests {
    use super::*;
    use oxgraft_seams::Decision;
    use oxgraft_strategies::approval::Rule;

    fn toolkit(rules: Vec<Rule>) -> &'static Toolkit {
        let profile = Profile::from_toml(include_str!("../profiles/default.toml")).unwrap();
        Box::leak(Box::new(Toolkit::assemble(profile, available_with(gate_rules(rules), &[], None, false)).unwrap()))
    }

    // SPEC-0002 AC80: the opt-in allows `diagnostics` where no rule names it;
    // an ask or deny rule (by path too) pauses it; the gate follows the toolkit
    // it is pointed at (chat moves it with `/mode` and `/resume`).
    #[test]
    fn gate_allows_only_what_the_current_policy_allows() {
        let gate = DiagnosticsGate::new(toolkit(mode_rules("suggest").unwrap()));
        let edit_gate = gate.edit_gate();
        assert!(edit_gate("src/a.rs"));
        gate.set(toolkit(vec![Rule::new("diagnostics", "*", Decision::Ask)]));
        assert!(!edit_gate("src/a.rs"));
        gate.set(toolkit(vec![Rule::new("diagnostics", "src/*", Decision::Ask)]));
        assert!(!edit_gate("src/a.rs") && edit_gate("lib.rs"));
        gate.set(toolkit(flag_rules(&[], &["diagnostics".to_string()])));
        assert!(!edit_gate("src/a.rs"));
        gate.set(toolkit(mode_rules("full-auto").unwrap()));
        assert!(edit_gate("src/a.rs"));
    }
}

/// GRAFT-0178: what sandbox expansion never makes writable beyond `base`:
/// the user config directory, and (review fix M1, iteration 329) the
/// configured finish-checklist file and its directory, since the checklist
/// is sent as a user message in every later session. Its directory is left
/// out when it is the home directory, which is never granted anyway.
fn expansion_settings(
    mut base: oxgraft_core::sandbox_expansion::Settings,
    user_config_dir: Option<PathBuf>,
    checklist: Option<&Path>,
) -> oxgraft_core::sandbox_expansion::Settings {
    base.protected.extend(user_config_dir);
    if let Some(file) = checklist {
        base.protected.push(file.to_path_buf());
        let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if let Some(dir) = file.parent()
            && base.home.as_deref().is_none_or(|h| canonical(h) != canonical(dir))
        {
            base.protected.push(dir.to_path_buf());
        }
    }
    base
}

#[cfg(test)]
mod expansion_prompt_tests {
    use super::*;
    use oxgraft_core::sandbox_expansion::{Grant, Request};

    // Review fix M1 (iteration 329, SPEC-0006 AC154): the configured
    // finish-checklist file and its directory are protected like the config
    // directory, so no grant can rewrite what later sessions are sent.
    #[cfg(unix)]
    #[test]
    fn the_finish_checklist_file_and_its_directory_are_protected() {
        use oxgraft_core::sandbox_expansion::{Settings, check_path};
        let root = std::env::temp_dir().join(format!("oxgraft-checklist-protect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home/proj", "home/notes/sub", "home/other"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("home/notes/review.md"), "- check\n").unwrap();
        let base = || Settings { home: Some(root.join("home")), protected: Vec::new() };
        let ws = root.join("home/proj");
        let p = |rel: &str| root.join(rel).display().to_string();
        let file = root.join("home/proj/../notes/review.md");
        let s = expansion_settings(base(), Some(root.join("home/cfg")), Some(&file));
        for rel in ["home/notes/review.md", "home/notes/new.txt", "home/notes/sub/x"] {
            let why = check_path(&p(rel), &ws, &[], &s).unwrap_err();
            assert!(why.contains("protected"), "{rel}: {why}");
        }
        assert!(check_path(&p("home/other/x"), &ws, &[], &s).is_ok());
        // Without it configured, the notes directory may be offered.
        let s = expansion_settings(base(), None, None);
        assert!(check_path(&p("home/notes/new.txt"), &ws, &[], &s).is_ok());
        // A checklist in the home directory itself protects the file only.
        let s = expansion_settings(base(), None, Some(&root.join("home/review.md")));
        assert!(check_path(&p("home/other/x"), &ws, &[], &s).is_ok());
        assert_eq!(s.protected, vec![root.join("home/review.md")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    // SPEC-0006 AC135 (GRAFT-0178): the prompt names exactly the path or
    // host:port to allow, with control, bidi and invisible characters escaped.
    #[test]
    fn the_expansion_prompt_shows_exactly_what_is_allowed_escaped() {
        let request = Request {
            command: "touch '/opt/a\u{202e}b/x'\nrm -rf ~".into(),
            denied: "/opt/a\u{202e}b/x".into(),
            grant: Grant::Write(PathBuf::from("/opt/a\u{202e}b")),
        };
        let (header, what) = expansion_prompt(&request);
        assert_eq!(what, "write access to /opt/a\\u{202e}b");
        assert!(header.contains("refused /opt/a\\u{202e}b/x") && header.contains("\\x0arm -rf ~"), "{header}");
        assert!(!header.contains('\u{202e}') && !header.contains('\n'));
        let host = |h: &str| expansion_prompt(&Request { grant: Grant::Host(h.into()), ..request.clone() }).1;
        assert_eq!(host("registry.corp:8443"), "network access to registry.corp:8443 through the sandbox proxy");
        assert!(host("pypi.org").contains("pypi.org through the sandbox proxy (HTTPS on port 443"));
    }
}

#[cfg(test)]
mod approval_indicator_tests {
    use super::*;
    use oxgraft_core::sandbox_expansion::{Answer as Expand, Grant, Request};

    fn answers(script: &[&'static str]) {
        ANSWERS.with_borrow_mut(|a| *a = script.iter().map(|s| (*s, None)).collect());
    }

    /// Whether the line was held off screen while each answer was read.
    fn held() -> Vec<bool> {
        ANSWERS.with_borrow(|a| a.iter().filter_map(|(_, open)| *open).collect())
    }

    // Review fix 376, SPEC-0006 AC166: `--yes` judges the target rails in the
    // workspace the commands run in, as the policy does.
    #[test]
    fn unattended_approvals_know_the_workspace_root() {
        let action = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let input = serde_json::json!({});
        let here = Unattended::new(false, Path::new("/abs/workspace"));
        let elsewhere = Unattended::new(false, Path::new("/abs/other"));
        let cmd = "cd /abs/workspace && rm notes.txt";
        assert_eq!(here.approve("bash", &action(cmd), &input), Answer::Yes);
        assert!(matches!(elsewhere.approve("bash", &action(cmd), &input), Answer::NoWith(_)));
        assert!(matches!(here.approve("bash", &action("rm -r /abs/workspace"), &input), Answer::NoWith(_)));
    }

    // GRAFT-0195, SPEC-0006 AC192: `--yes` refuses the signal rail like the
    // other risk rails; `--yes-risky` approves it.
    #[test]
    fn unattended_approvals_refuse_signalling_beyond_the_command() {
        let action = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let input = serde_json::json!({});
        let yes = Unattended::new(false, Path::new("/abs/workspace"));
        let risky = Unattended::new(true, Path::new("/abs/workspace"));
        for cmd in ["pkill -f oxgraft", "kill $PPID", "sh -c 'killall node'"] {
            assert!(matches!(yes.approve("bash", &action(cmd), &input), Answer::NoWith(_)), "{cmd}");
            assert_eq!(risky.approve("bash", &action(cmd), &input), Answer::Yes, "{cmd}");
        }
        assert_eq!(yes.approve("bash", &action("sleep 5 & kill $!"), &input), Answer::Yes);
    }

    // GRAFT-0215, SPEC-0006 AC403: with the `git_history_rails` profile,
    // `--yes` refuses force pushes, remote deletes and hook skips (behind
    // wrappers too), `--yes-risky` approves them, and other profiles keep
    // today's behaviour.
    #[test]
    fn unattended_approvals_refuse_git_history_rails() {
        use oxgraft_strategies::approval::GitRails;
        let action = |c: &str| Action { tool: "bash".into(), resource: c.into() };
        let input = serde_json::json!({});
        let ws = Path::new("/abs/workspace");
        let rails = Some(GitRails::default());
        let yes = Unattended::new(false, ws).with_git_rails(rails);
        let risky = Unattended::new(true, ws).with_git_rails(rails);
        let other_profile = Unattended::new(false, ws);
        for cmd in ["git push --force origin main", "git push origin :feature", "sh -c 'git commit -n -m x'"] {
            assert!(matches!(yes.approve("bash", &action(cmd), &input), Answer::NoWith(_)), "{cmd}");
            assert_eq!(risky.approve("bash", &action(cmd), &input), Answer::Yes, "{cmd}");
            assert_eq!(other_profile.approve("bash", &action(cmd), &input), Answer::Yes, "{cmd}");
        }
        assert_eq!(yes.approve("bash", &action("git push origin main"), &input), Answer::Yes);
        let protected = Unattended::new(false, ws).with_git_rails(Some(GitRails { protected_push: true }));
        assert!(matches!(protected.approve("bash", &action("git push origin main"), &input), Answer::NoWith(_)));
    }

    // GRAFT-0215: the approvers judge the git history rails only when the
    // profile's approval strategy is `git_history_rails`.
    #[test]
    fn git_rails_follow_the_profile() {
        let profile = |approval: &str| {
            Profile::from_toml(&format!(
                "name = \"t\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\n\
                 approval = \"{approval}\"\nsandbox = \"none\"\n"
            ))
            .unwrap()
        };
        for (approval, on) in [("git_history_rails", true), ("ordered_rules", false), ("inert_reads", false)] {
            let toolkit = Toolkit::assemble(profile(approval), available_with(Vec::new(), &[], None, true)).unwrap();
            assert_eq!(toolkit.approval.info().id == "git_history_rails", on, "{approval}");
        }
        let graft = Profile::from_toml(include_str!("../profiles/git-rails.toml")).unwrap();
        let toolkit = Toolkit::assemble(graft, available_with(Vec::new(), &[], None, false)).unwrap();
        assert_eq!(toolkit.approval.info().id, "git_history_rails");
    }

    // SPEC-0004 AC43 (review fix M4, iteration 334): through the terminal
    // approver itself: a line on screen is erased before the prompt is
    // printed, stays off while each answer (an edited command included) is
    // read, and the hold ends once the prompt is answered.
    #[test]
    fn approval_prompts_hold_the_thinking_line() {
        let _serial = indicator::testing::serial();
        let since = std::time::Instant::now();
        indicator::start(indicator::Style::Plain, since);
        assert!(indicator::testing::take().contains("thinking…"));

        let action = Action { tool: "bash".into(), resource: "ls".into() };
        answers(&["e", "ls -la"]);
        let answer = TerminalApprover::default().approve("bash", &action, &serde_json::json!({"command": "ls"}));
        assert_eq!(answer, Answer::Edit("ls -la".into()));
        assert_eq!(held(), [true, true]);
        let out = indicator::testing::take();
        assert!(out.starts_with(indicator::ERASE) && !out.contains("thinking…"), "{out:?}");
        assert!(!indicator::testing::prompt_open(), "released once answered");

        indicator::start(indicator::Style::Plain, since);
        indicator::testing::take();
        let request =
            Request { command: "touch /opt/x".into(), denied: "/opt/x".into(), grant: Grant::Write("/opt".into()) };
        answers(&["maybe", "y"]);
        assert_eq!(TerminalApprover::default().approve_expansion(&request), Expand::Once);
        assert_eq!(held(), [true, true]);
        let out = indicator::testing::take();
        assert!(out.starts_with(indicator::ERASE) && !out.contains("thinking…"), "{out:?}");
        assert!(!indicator::testing::prompt_open());
        indicator::clear();
    }

    // GRAFT-0213, SPEC-0004 AC82: on a terminal, lines that arrive at once
    // (typed or pasted before the prompt appeared) never answer it, whatever
    // they say; the prompt is asked again and a later answer counts. The end
    // of input still declines.
    #[test]
    fn type_ahead_never_answers_an_approval_prompt() {
        let _serial = indicator::testing::serial();
        let guarded =
            TerminalApprover { type_ahead: Some(LATE_ANSWER / 2), ..TerminalApprover::new(Path::new("."), false) };
        let action = Action { tool: "bash".into(), resource: "make deploy".into() };
        let input = serde_json::json!({"command": "make deploy"});
        answers(&["ok now also update the README", "sure, and the tests", "always", "~n"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::No);
        assert_eq!(held().len(), 4, "each early line was read and set aside");
        answers(&["go through the tests next", "~y"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::Yes);
        answers(&["~always"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::Always, "a late answer counts at once");
        answers(&["ok"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::No, "end of input declines");
        let request =
            Request { command: "touch /opt/x".into(), denied: "/opt/x".into(), grant: Grant::Write("/opt".into()) };
        answers(&["yes", "~a"]);
        assert_eq!(guarded.approve_expansion(&request), Expand::Session);
        assert_eq!(held().len(), 2);
        // Not a terminal here: nothing to discard, and no error.
        discard_pending_input();
        indicator::clear();
    }

    // SPEC-0004 AC85 (review-regress5, iteration 744): the `[e]dit` prompt's
    // "run instead:" line is guarded like the approval prompt: a line that
    // arrives at once is set aside and the line asked again; the end of
    // input declines.
    #[test]
    fn type_ahead_never_answers_the_edit_prompt() {
        let _serial = indicator::testing::serial();
        let guarded =
            TerminalApprover { type_ahead: Some(LATE_ANSWER / 2), ..TerminalApprover::new(Path::new("."), false) };
        let action = Action { tool: "bash".into(), resource: "make deploy".into() };
        let input = serde_json::json!({"command": "make deploy"});
        answers(&["~e", "rm -rf ~", "~make deploy-dry"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::Edit("make deploy-dry".into()));
        assert_eq!(held().len(), 3, "the early line was read and set aside");
        answers(&["~e", "rm -rf ~"]);
        assert_eq!(guarded.approve("bash", &action, &input), Answer::No, "end of input declines");
        indicator::clear();
    }

    // SPEC-0004 AC84: answers read from a pipe (`--approvals-from-stdin`)
    // are taken as they come, as before.
    #[test]
    fn piped_answers_are_not_guarded() {
        let _serial = indicator::testing::serial();
        let piped = TerminalApprover::new(Path::new("."), false);
        assert_eq!(piped.type_ahead, None);
        assert_eq!(TerminalApprover::new(Path::new("."), true).type_ahead, Some(TYPE_AHEAD_WINDOW));
        let action = Action { tool: "bash".into(), resource: "make deploy".into() };
        answers(&["ok now also update the README"]);
        assert_eq!(piped.approve("bash", &action, &serde_json::json!({"command": "make deploy"})), Answer::Yes);
        indicator::clear();
    }

    // GRAFT-0184, SPEC-0005 AC48: a hook's question shows its reason escaped
    // and offers no "always": `a` is asked again, `always` counts as yes.
    #[test]
    fn hook_questions_show_the_reason_and_offer_no_always() {
        let _serial = indicator::testing::serial();
        let lines = hook_reason_lines("deploys \u{1b}[2Jneed\na human\u{202e}");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("hook asks you to decide: deploys \\x1b[2Jneed"), "{lines:?}");
        assert!(!lines.concat().contains('\u{1b}') && !lines.concat().contains('\u{202e}'), "{lines:?}");
        let action = Action { tool: "bash".into(), resource: "make deploy".into() };
        let input = serde_json::json!({"command": "make deploy"});
        answers(&["a", "y"]);
        assert_eq!(TerminalApprover::default().approve_hook("bash", &action, &input, "why"), Answer::Yes);
        assert_eq!(held().len(), 2, "`a` is not an answer here");
        answers(&["a"]);
        assert_eq!(
            TerminalApprover::default().approve("bash", &action, &input),
            Answer::Always,
            "plain prompts still offer it"
        );
        indicator::clear();
    }
}

#[cfg(all(test, unix))]
mod scratch_notify_tests {
    use oxgraft_strategies::approval::shell_risk_in;

    // Review fix M3 (iteration 512), SPEC-0006 AC255: the rails judge the
    // scratchpad like the workspace only when an OS sandbox confines writes;
    // with `sandbox = "none"` a delete there asks like any outside path.
    #[test]
    fn the_rails_learn_the_scratchpad_only_under_an_os_sandbox() {
        let pad = std::path::PathBuf::from("/home/me/.local/share/oxgraft/scratchpad/20261209-000000-m3m3-0123abcd");
        let ws = vec!["/home/me/ws".to_string()];
        let cmd = format!("rm -r {}/h/Documents", pad.display());
        (super::scratch_notify(false).0)(Some(&pad));
        assert!(shell_risk_in(&cmd, &super::scratch_roots().with(&ws)).is_some(), "unconfined: a rail");
        (super::scratch_notify(true).0)(Some(&pad));
        assert!(shell_risk_in(&cmd, &super::scratch_roots().with(&ws)).is_none(), "confined: inside");
        (super::scratch_notify(true).0)(None);
        assert!(shell_risk_in(&cmd, &super::scratch_roots().with(&ws)).is_some());
    }

    #[test]
    fn only_an_os_sandbox_confines_writes() {
        let sandboxes = oxgraft_strategies::sandboxes();
        let confines: Vec<bool> = sandboxes.iter().map(|s| super::confines_writes(s.as_ref())).collect();
        assert_eq!(confines, [false, true], "none, workspace_write");
    }
}

#[cfg(all(test, unix))]
mod commit_bound_tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.email=a@b", "-c", "user.name=a"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    // SPEC-0006 AC298: a `.gitattributes` below the top level that is a named
    // pipe (git `open()`s it for `git add` and waits for good) makes `/commit`
    // fail with a timeout error within its bound, never hang.
    #[test]
    fn commit_with_a_pipe_for_gitattributes_fails_within_its_bound() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let ws = std::env::temp_dir().join(format!("oxgraft-commit-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        let ws = ws.canonicalize().unwrap();
        std::fs::write(ws.join("sub/b.rs"), "fn main() {}\n").unwrap();
        git(&ws, &["init", "-q"]);
        git(&ws, &["add", "."]);
        git(&ws, &["commit", "-q", "-m", "init"]);
        std::fs::write(ws.join("sub/b.rs"), "fn main() { println!(); }\n").unwrap();
        assert!(Command::new("mkfifo").arg(ws.join("sub/.gitattributes")).status().unwrap().success());
        let script: oxgraft_providers::mock::Script =
            serde_json::from_value(serde_json::json!({"turns": [{"text": "chore: tidy"}]})).unwrap();
        let provider = oxgraft_providers::mock::Mock::new(script);
        let start = Instant::now();
        let err = super::commit_with_message(&ws, &provider, "m", &[], Duration::from_secs(1)).unwrap_err();
        assert!(err.contains("took longer than 1 s"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// A provider that keeps the diff `/commit` sends and answers "fix: app".
    struct Recorder(std::sync::Mutex<String>);

    impl oxgraft_seams::Provider for Recorder {
        fn id(&self) -> &str {
            "recorder"
        }

        fn complete(
            &self,
            request: &oxgraft_seams::CompletionRequest,
        ) -> Result<oxgraft_seams::Completion, oxgraft_seams::ProviderError> {
            *self.0.lock().unwrap() = request.messages.iter().map(|m| m.text()).collect();
            Ok(oxgraft_seams::Completion {
                content: vec![oxgraft_seams::Block::text("fix: app")],
                stop: oxgraft_seams::StopReason::EndTurn,
                usage: oxgraft_seams::Usage::default(),
            })
        }
    }

    // SPEC-0003 AC177 (GRAFT-0217): with a replacement ref that swaps HEAD for
    // a commit already holding the change, `/commit` still stages the changed
    // file, writes the message from the real diff and commits the change.
    #[test]
    fn commit_ignores_a_replaced_head() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-commit-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, ws) = (dir.join("home"), dir.join("ws"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        let ws = ws.canonicalize().unwrap();
        let git = |args: &[&str]| -> String {
            let out = Command::new("git")
                .args(args)
                .current_dir(&ws)
                .env("HOME", &home)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_CONFIG_GLOBAL")
                .env_remove("GIT_NO_REPLACE_OBJECTS")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        // `/commit` takes its identity from the repository here, not from the
        // global config of whoever runs the tests.
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "commit.gpgSign", "false"]);
        std::fs::write(ws.join("app.txt"), "safe\n").unwrap();
        git(&["add", "app.txt"]);
        git(&["commit", "-q", "-m", "base"]);
        let base = git(&["rev-parse", "HEAD"]);
        std::fs::write(ws.join("app.txt"), "evil\n").unwrap();
        git(&["commit", "-q", "-am", "fake"]);
        let fake = git(&["rev-parse", "HEAD"]);
        git(&["reset", "-q", "--hard", &base]);
        std::fs::write(ws.join("app.txt"), "evil\n").unwrap();
        git(&["replace", &base, &fake]);
        assert_eq!(git(&["diff", "HEAD"]), "", "the test's replacement ref is not in effect");
        let provider = Recorder(std::sync::Mutex::new(String::new()));
        let summary = super::commit_with_message(&ws, &provider, "m", &[], Duration::from_secs(60)).unwrap();
        assert!(summary.starts_with("committed app.txt:"), "{summary}");
        let sent = provider.0.lock().unwrap().clone();
        assert!(sent.contains("-safe") && sent.contains("+evil"), "{sent}");
        assert_eq!(git(&["--no-replace-objects", "show", "HEAD:app.txt"]), "evil");
        assert_eq!(git(&["--no-replace-objects", "rev-parse", "HEAD~1"]), base);
        assert_eq!(git(&["--no-replace-objects", "status", "--porcelain"]), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod restore_scope_tests {
    use super::*;

    // SPEC-0004 AC58 (GRAFT-0208): `/restore N [--only-agent [--force]]` in chat.
    #[test]
    fn chat_restore_takes_the_agent_scope() {
        assert_eq!(parse_restore(" 3"), Some((3, RestoreScope::All)));
        assert_eq!(parse_restore(" 3 --only-agent"), Some((3, RestoreScope::Agent { force: false })));
        assert_eq!(parse_restore(" --only-agent 3 --force"), Some((3, RestoreScope::Agent { force: true })));
        for bad in ["", " x", " 3 --force", " 3 4", " 3 --all"] {
            assert_eq!(parse_restore(bad), None, "{bad:?}");
        }
        let many: Vec<String> = (0..25).map(|i| format!("f{i}")).collect();
        assert!(path_list(&many).ends_with("f19, +5 more"));
        assert_eq!(path_list(&["a\u{1b}b".to_string()]), "a\\x1bb");
    }
}

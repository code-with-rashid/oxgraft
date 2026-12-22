//! The agent loop (SPEC-0003).

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::hooks::{Hook, HookEvent, HookResult};

use oxgraft_protocol::{Event, PROTOCOL_VERSION, Role as EventRole};
use oxgraft_seams::{
    Action, Block, CompletionRequest, Decision, FileSnapshot, Message, Provider, Role, StopReason, Tool, ToolContext,
    ToolErrorKind, ToolOutput, ToolSpec, Usage,
};
use serde_json::Value;

use crate::Toolkit;
use crate::retry::{RetryPolicy, complete_with_retries, stream_with_retries};
use crate::session::Session;

/// Answer to an approval prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// Yes, and don't ask again for this tool in this session.
    Always,
    /// No, and here is what to do instead (GRAFT-0078).
    NoWith(String),
    /// Run this command instead (GRAFT-0161, after Warp): only for calls whose
    /// input has a `command` string. The edited call goes through every check
    /// again (hooks, deny rules, risk rails); a plain `ask` for it counts as
    /// answered, because the user wrote it.
    Edit(String),
}

/// Asks the user about actions the approval policy marks `ask`.
pub trait Approver {
    fn approve(&self, tool: &str, action: &Action, input: &Value) -> Answer;
    /// Whether a person answers (an interactive prompt), not a fixed rule such
    /// as `--yes`. Only a person's approvals are recorded as "by hand"
    /// (GRAFT-0164, C6 review fix). Additive default: not a person.
    fn is_person(&self) -> bool {
        false
    }
    /// Whether to re-run a command the sandbox refused with the sandbox
    /// expanded by `request.grant` (GRAFT-0178). Only asked when
    /// [`Approver::is_person`] is true; the additive default declines, so no
    /// fixed rule (`--yes`, `--yes-risky`) ever approves an expansion.
    fn approve_expansion(&self, _request: &crate::sandbox_expansion::Request) -> crate::sandbox_expansion::Answer {
        crate::sandbox_expansion::Answer::No
    }
    /// A call a pre_tool hook asked a person about, with the hook's `reason`
    /// (GRAFT-0184). Only asked when [`Approver::is_person`] is true; the
    /// additive default declines, so no fixed rule (`--yes`, `--yes-risky`)
    /// ever approves it. An `Always` answer counts as `Yes`: nothing is
    /// remembered for a hook's question.
    fn approve_hook(&self, _tool: &str, _action: &Action, _input: &Value, _reason: &str) -> Answer {
        Answer::No
    }
}

/// An `approval_resolved` event naming who decided (GRAFT-0158).
fn resolved(id: &str, decision: &str, by: &str) -> Event {
    Event::ApprovalResolved { id: id.into(), decision: decision.into(), decided_by: Some(by.into()), expansion: None }
}

/// An `approval_resolved` event about a sandbox expansion (GRAFT-0178).
fn resolved_expansion(id: &str, decision: &str, by: &str, expansion: &str) -> Event {
    Event::ApprovalResolved {
        id: id.into(),
        decision: decision.into(),
        decided_by: Some(by.into()),
        expansion: Some(expansion.into()),
    }
}

/// Headless approver: answers every `ask` the same way.
#[derive(Debug, Clone)]
pub struct Fixed(pub Answer);

impl Approver for Fixed {
    fn approve(&self, _: &str, _: &Action, _: &Value) -> Answer {
        self.0.clone()
    }
}

/// A named subagent (GRAFT-0106, after OpenCode's agents and Claude Code's
/// `.claude/agents`): its own instructions and, optionally, the tools it is
/// limited to (within the subagent tools: read-only ones, or a writing
/// subagent's). `None`: no limit; `Some` of an empty list: no tools at all
/// (review fix, iteration 706, SPEC-0005 AC117).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentType {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub tools: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub model: String,
    pub workspace: PathBuf,
    pub max_turns: u32,
    pub max_tokens: u32,
    pub max_output_chars: usize,
    pub retry: RetryPolicy,
    /// Extra system prompt text appended after the generated one.
    pub append_system: Option<String>,
    /// Set by the UI (e.g. Ctrl-C) to interrupt the current run.
    pub cancel: Arc<AtomicBool>,
    /// Set by whoever restarts a streamed answer inside one provider call (the
    /// `[provider] fallback` chain, GRAFT-0200, when it moves a request to the
    /// next model): the text the secret masker still holds belonged to the
    /// abandoned attempt and is dropped before the next text (SPEC-0001 AC122).
    pub stream_restart: Arc<AtomicBool>,
    /// Stop when input + output tokens for one run exceed this.
    pub max_session_tokens: Option<u64>,
    pub hooks: Vec<Hook>,
    /// The content of the files hooks run that the agent could write, taken
    /// when the configuration loaded: a hook whose file changed since is
    /// refused (SPEC-0005 AC113). Empty: nothing is checked.
    pub hook_pins: Arc<crate::hooks::Pins>,
    /// Where hooks without their own start directory start instead of the
    /// workspace: a writing subagent's parent workspace (SPEC-0005 AC112).
    pub hook_start: Option<PathBuf>,
    /// Hide secret-looking environment variables from hooks, as checks do (a
    /// writing subagent's hooks, SPEC-0005 AC112).
    pub hook_hide_secrets: bool,
    /// Model context window in tokens; compaction runs above 80% of it. `None` disables it.
    pub context_window: Option<u64>,
    /// Offer the read-only `task` subagent tool.
    pub subagents: bool,
    /// Command run after any turn that changed files; failures go back to the model.
    pub verify_command: Option<String>,
    /// After this many file changes with no test or build run, nudge the model and
    /// refuse further changes until it verifies (GRAFT-0162). `None`: off.
    pub verify_gate: Option<u32>,
    /// Stream model output as `text_delta` events (ADR 0007).
    pub stream: bool,
    /// Snapshot the workspace into a private git repo after turns that may have
    /// changed files (GRAFT-0046). Off in core by default; the CLI turns it on.
    pub checkpoints: bool,
    /// Shell for hooks and `verify_command`.
    pub shell: crate::hooks::Shell,
    /// Command that must pass before the run may finish (`oxgraft run --until`).
    pub finish_check: Option<String>,
    /// Criteria a grader model checks before the run may finish (`run --rubric`, GRAFT-0163).
    pub rubric: Option<crate::rubric::Rubric>,
    /// Remind the model of unfinished todo items before finishing (off in plan mode).
    pub todo_reminder: bool,
    /// JSON schema the final answer must match (`run --output-schema`, GRAFT-0101).
    pub output_schema: Option<Value>,
    /// Named subagents the `task` tool can start (GRAFT-0106).
    pub subagent_types: Vec<SubagentType>,
    /// Secret values masked out of tool results and streamed text (GRAFT-0145).
    /// Read each time output is masked, so rotated keys are covered.
    pub secrets: crate::secrets::Secrets,
    /// Keep the system prompt byte-stable across the user turns of a session
    /// (GRAFT-0160, after Codewhale's pinned prefix): it is built once and saved
    /// in the session; changed project instructions arrive as a `<context_update>`
    /// diff at the start of the next user turn. Off by default (trial).
    pub pin_system_prompt: bool,
    /// Keep MCP tool schemas out of requests until `tool_search` finds them
    /// (GRAFT-0167, after Hermes Agent and VT Code). Off by default (trial).
    pub defer_mcp_tools: bool,
    /// With `defer_mcp_tools`: a catalog of at most
    /// [`crate::deferred::EAGER_MAX_TOOLS`] MCP tools whose schemas total at
    /// most this many bytes is sent whole, without `tool_search`, decided once
    /// per session (GRAFT-0203, after Deep Agents' Talon). 0 always defers.
    pub defer_mcp_tools_eager_bytes: u64,
    /// Let `read` return PNG, JPEG, GIF and WebP files as images the model sees
    /// (GRAFT-0181, ADR 0016, after Claude Code's Read). Core still checks each
    /// image against the caps and the model; a refused one becomes a text note.
    /// Off by default (trial): the file is then refused as binary, as before.
    pub read_images: bool,
    /// Compact once a request uses this many tokens, even when 80% of the
    /// window is further away (GRAFT-0168, after Claude Code's ~400K point on
    /// 1M-token models: compact for quality, not only to fit). `None`: 80% only.
    pub compact_at: Option<u64>,
    /// Ask the model to verify by running things from a clean state before it
    /// claims success, when no `verify_command` checks its work (GRAFT-0171,
    /// after deepagents). Off by default (trial; needs an A/B).
    pub verify_prompt: bool,
    /// Archive the messages compaction replaces and give the model a `recall`
    /// tool to search them (GRAFT-0169, after Hermes Agent and Codewhale). A
    /// failed archive write cancels the compaction. Off by default (trial).
    pub recall: bool,
    /// Carry cumulative lists of the files read and modified (shell changes
    /// included, from the checkpoints of the agent's turns) across every
    /// compaction, appended to the summary (GRAFT-0209, after Pi). Off by
    /// default (trial).
    pub compaction_file_lists: bool,
    /// Bounded, reviewed memory (GRAFT-0170): offers the `remember` tool (every
    /// call needs the user's explicit yes) and shows saved notes at the start of
    /// new sessions. `None`: off (the default).
    pub memory: Option<crate::memory::Memory>,
    /// Run consecutive read-only calls of one reply (`read`, `ls`, `glob`,
    /// `grep`, `map`) concurrently when none needs an approval prompt
    /// (GRAFT-0173, after Claude Code). Checks, results and events keep the
    /// model's call order. Off by default (trial).
    pub parallel_reads: bool,
    /// After a `bash` command, a custom command tool or a `post_tool` hook,
    /// name the files the model read that changed on disk in the tool result
    /// (GRAFT-0185, after vtcode's "avoid" note). Off by default (trial).
    pub report_changed_files: bool,
    /// Let `task` run a writing subagent in its own git worktree with
    /// `isolation: "worktree"` (GRAFT-0176, after Claude Code's worktree
    /// subagents). Its changes are kept there, never merged automatically.
    /// Off by default (trial).
    pub writing_subagents: bool,
    /// When a sandboxed `bash` command fails because the sandbox refused a
    /// write or a host, offer the user to re-run it with the sandbox expanded
    /// by exactly that path or host, once or for the session (GRAFT-0178,
    /// after Gemini CLI). Only a person can approve. `None`: off (the default;
    /// trial).
    pub sandbox_expansion: Option<crate::sandbox_expansion::Settings>,
    /// Once per user turn, when the model tries to finish after changing
    /// files, send it a short self-review checklist and let it continue
    /// (GRAFT-0179, after SWE-agent's review on submit). `None`: off (the
    /// default; trial).
    pub finish_checklist: Option<crate::finish_checklist::Checklist>,
    /// Plan mode is on (GRAFT-0070; set by the CLI). The pre-finish checklist
    /// is not sent in plan mode.
    pub plan_mode: bool,
    /// When the token budget or the turn limit stops a run, ask the model once
    /// more, with no tool run, for a short wrap-up answer (GRAFT-0191, after
    /// DeepCode). The run stays stopped. Off by default (trial).
    pub wrap_up_on_limit: bool,
    /// Warn the model, then stop the run, when this many tool results in a
    /// row repeat results already seen in the run (GRAFT-0192, after
    /// DeepCode's evidence ledger; see `stale_results`). Each run, subagents
    /// included, has its own count. `None`: off (the default; trial).
    pub stale_results_stop: Option<u32>,
    /// After the tool results of each top-level turn, append one `[meter]`
    /// line the model reads: turn, context, tokens, budget, cost, elapsed
    /// (GRAFT-0197, after Freehand). Off by default (trial).
    pub turn_meter: bool,
    /// Price used for the meter's cost; `None`: the cost is left out.
    pub price: Option<crate::turn_meter::Price>,
    /// Offer the top-level model only these tools, by name (GRAFT-0199, from
    /// a profile's `tools`). Others are neither listed nor run; approvals and
    /// the sandbox still apply to the ones offered. `None`: every tool.
    pub tool_allowlist: Option<Vec<String>>,
    /// Replaces the base instructions at the top of the system prompt
    /// (GRAFT-0199, from a profile's `system_prompt`). `None`: Oxgraft's own.
    pub base_prompt: Option<String>,
    /// Repair unambiguous argument slips before a call is checked and run
    /// (GRAFT-0204, after Command Code): a JSON string for an array or object
    /// parameter, a numeric or boolean string, a lone value for an array, and
    /// a few aliases of built-in tools' parameters (`cmd` for `command`). The
    /// result starts with a note naming each repair. Off by default (trial).
    pub argument_repair: bool,
    /// Give each session a scratchpad directory outside the workspace, named
    /// in the system prompt, writable by sandboxed commands, shared with
    /// writing subagents and listed after a compaction (GRAFT-0205, after
    /// Command Code; see `scratchpad`). `None`: off (the default; trial).
    pub scratchpad: Option<crate::scratchpad::Settings>,
    /// Told the session's scratchpad each time a top-level run plans it
    /// (`None`: it has none), so the binary's approval rails can judge paths
    /// in it like the workspace (review fix M2, iteration 503).
    pub scratchpad_notify: Option<crate::scratchpad::Notify>,
    /// The user's workspace, which the scratchpad's marker names when a
    /// writing subagent (rooted in its worktree) is the first to use it
    /// (review fix C2, iteration 515). `None`: [`Self::workspace`].
    pub scratchpad_workspace: Option<PathBuf>,
}

impl AgentConfig {
    /// The workspace the session's scratchpad belongs to: the user's, also
    /// in a writing subagent's worktree.
    pub fn scratchpad_workspace(&self) -> &std::path::Path {
        self.scratchpad_workspace.as_deref().unwrap_or(&self.workspace)
    }

    pub fn new(model: &str, workspace: PathBuf) -> Self {
        Self {
            model: model.into(),
            workspace,
            max_turns: 50,
            max_tokens: 16_000,
            max_output_chars: 30_000,
            retry: RetryPolicy::default(),
            append_system: None,
            cancel: Arc::new(AtomicBool::new(false)),
            stream_restart: Arc::new(AtomicBool::new(false)),
            max_session_tokens: None,
            hooks: Vec::new(),
            hook_pins: Arc::default(),
            hook_start: None,
            hook_hide_secrets: false,
            context_window: Some(200_000),
            subagents: true,
            verify_command: None,
            verify_gate: None,
            stream: true,
            checkpoints: false,
            shell: crate::hooks::Shell::default(),
            finish_check: None,
            rubric: None,
            todo_reminder: true,
            output_schema: None,
            subagent_types: Vec::new(),
            secrets: crate::secrets::Secrets::default(),
            pin_system_prompt: false,
            defer_mcp_tools: false,
            defer_mcp_tools_eager_bytes: crate::deferred::EAGER_MAX_BYTES,
            read_images: false,
            compact_at: None,
            verify_prompt: false,
            recall: false,
            compaction_file_lists: false,
            memory: None,
            parallel_reads: false,
            report_changed_files: false,
            writing_subagents: false,
            sandbox_expansion: None,
            finish_checklist: None,
            plan_mode: false,
            wrap_up_on_limit: false,
            stale_results_stop: None,
            turn_meter: false,
            price: None,
            tool_allowlist: None,
            base_prompt: None,
            argument_repair: false,
            scratchpad: None,
            scratchpad_notify: None,
            scratchpad_workspace: None,
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

const INTERRUPTED: &str = "Not executed: the user interrupted the session.";
/// The result of each tool call in a refused reply (SPEC-0001 AC142).
const REFUSED: &str = "Not executed: the reply that made this call was a refusal.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// The model finished its turn without asking for more tools.
    Done,
    /// A guard stopped the session (max turns, refusal, …).
    Stopped(String),
    /// A provider or internal error ended the session.
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub status: Status,
    pub turns: u32,
    pub usage: Usage,
    /// The final assistant text, if any.
    pub final_text: String,
}

const MAX_CONTINUATIONS: u32 = 3;
/// Room `compact_at` must leave above the fixed prompt (system prompt and tool
/// definitions) for the summary and the task, in tokens (M6 review fix).
pub const COMPACT_AT_HEADROOM: u64 = 2_000;
/// A compaction about to happen: the summary or trace, where the kept
/// messages start, and the history's estimated size afterwards.
struct Shaped {
    summary: String,
    keep_from: usize,
    by_model: bool,
    /// The file lists after this compaction (GRAFT-0209), stored only if it happens.
    files: Option<crate::compaction_files::CompactionFiles>,
    estimate: u64,
}

impl Shaped {
    /// The summary or trace, with the file lists after it.
    fn text(&self) -> String {
        match &self.files {
            Some(files) => format!("{}{}", self.summary, files.render()),
            None => self.summary.clone(),
        }
    }
}

/// How a compacted history's first message ends.
const CONTINUE: &str = "Continue the task from where you left off.";
/// What a manual `/compact` puts before the task (review fix, SPEC-0006 AC323).
const LATEST_REQUEST: &str = "[The latest request in this session (it may already be done):]\n";
/// What the strategy's trace shows instead of the task, which core puts in
/// front of it (review fix, SPEC-0006 AC320).
const TASK_ABOVE: &str = "(the request stated at the top of this message)";

/// The first message of a compacted history. A manual `/compact` names the
/// latest request as such and says not to start it again if it is done
/// (review fix, SPEC-0006 AC323).
fn compacted_first(
    task: &str,
    manual: bool,
    summary: &str,
    recall_note: &str,
    scratch: &str,
    by_model: bool,
    nothing_kept: bool,
) -> String {
    let task = if manual && !task.trim().is_empty() { format!("{LATEST_REQUEST}{task}") } else { task.to_string() };
    let close = if manual {
        format!("{CONTINUE} If that request is already done, do not start it again: wait for the user's next message.")
    } else {
        CONTINUE.to_string()
    };
    if by_model {
        format!(
            "{task}\n\n[Context was compacted. Your handover summary of the work so far:]\n{summary}{recall_note}\
             {scratch}\n\n{close}"
        )
    } else {
        let after = if nothing_kept { "" } else { " The most recent messages follow unchanged." };
        let scratch = if scratch.is_empty() { String::new() } else { format!("{}\n", scratch.trim_start()) };
        format!(
            "{task}\n\n[Context was compacted. The earlier work, as a trace:]\n{summary}{recall_note}\n{scratch}\
             {close}{after}"
        )
    }
}

/// The history as a context strategy traces it: the opening notes block
/// left out when core carries it on its own, and the task's text, which
/// core puts in front of the trace, shown as a pointer to it (review fix,
/// SPEC-0006 AC320). The history itself is not changed.
fn trace_input(messages: &[Message], task: &str, without_notes: bool) -> Vec<Message> {
    let mut input = messages.to_vec();
    if without_notes && opening_notes(&input).is_some() {
        input[0].content.remove(0);
    }
    let task = task.trim();
    if task.is_empty() {
        return input;
    }
    for message in &mut input {
        if message.role != Role::User || message.content.iter().any(|b| matches!(b, Block::ToolResult { .. })) {
            continue;
        }
        for block in &mut message.content {
            let Block::Text { text } = block else { continue };
            if text.contains(COMPACTED) {
                continue;
            }
            let rest = text.trim_start().strip_prefix(task).filter(|rest| rest.is_empty() || rest.starts_with('\n'));
            if let Some(rest) = rest {
                *text = format!("{TASK_ABOVE}{rest}");
            }
        }
    }
    input
}

/// How core joins the task and the summary in a compacted first message.
const COMPACTED: &str = "\n\n[Context was compacted.";

/// The latest user request in `messages` (its text, without the notes or
/// instruction blocks before it, or an earlier compaction's summary after
/// it), for a session saved before `latest_task` was kept.
fn latest_request(messages: &[Message]) -> String {
    let text = messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::User && !m.content.iter().any(|b| matches!(b, Block::ToolResult { .. })))
        .find_map(|m| {
            m.content.iter().rev().find_map(|b| match b {
                Block::Text { text } if !text.starts_with("<user_notes") => Some(text.as_str()),
                _ => None,
            })
        })
        .unwrap_or_default();
    let text = text.find(COMPACTED).map_or(text, |at| &text[..at]);
    text.strip_prefix(LATEST_REQUEST).unwrap_or(text).to_string()
}

/// The `<user_notes>` block that opens the session (the first block of the
/// first message), if any (GRAFT-0170).
fn opening_notes(messages: &[Message]) -> Option<String> {
    match messages.first()?.content.first()? {
        Block::Text { text } if text.starts_with("<user_notes") => Some(text.clone()),
        _ => None,
    }
}

/// What an "always" answer approves (GRAFT-0069, after Claude Code's per-command
/// "don't ask again"): the whole tool, except for `bash`, where it is the command
/// prefix of each part (`cargo test`, `npm run build`), so approving `cargo test`
/// never approves `rm`. Lines with command substitution give no keys.
pub fn always_keys(tool: &str, resource: &str) -> Vec<String> {
    if tool == "web_fetch" {
        // Per host: approving docs.rs doesn't approve every site.
        return url_host(resource).map(|h| vec![format!("web_fetch:{h}")]).unwrap_or_default();
    }
    if tool != "bash" {
        return vec![tool.to_string()];
    }
    // Anything that can write or run more than the visible command gives no key, so
    // "always" is just "yes" for it: substitution, redirection, process substitution,
    // PowerShell subexpressions, escapes and quotes (GRAFT-0069 revision).
    if resource.contains(['$', '`', '>', '<', '(', ')', '{', '}', '\\', '"', '\'', '@']) {
        return Vec::new();
    }
    let parts = shell_parts(resource);
    let keys: Vec<String> = parts.iter().filter_map(|p| command_prefix(p)).map(|p| format!("bash:{p}")).collect();
    // All or nothing: a part without a key makes the whole line keyless.
    if keys.len() == parts.len() { keys } else { Vec::new() }
}

/// Whether earlier "always" answers cover this action: for `bash`, every part.
fn always_covers(always: &HashSet<String>, tool: &str, resource: &str) -> bool {
    if tool == "web_fetch" {
        let keys = always_keys(tool, resource);
        return !keys.is_empty() && keys.iter().all(|k| always.contains(k));
    }
    if tool != "bash" {
        return always.contains(tool);
    }
    let keys = always_keys(tool, resource);
    let parts = shell_parts(resource).len();
    !keys.is_empty() && keys.len() == parts && keys.iter().all(|k| always.contains(k))
}

/// Lowercased host of an http(s) URL, parsed the way the HTTP client parses it
/// (so `https://evil.com\\@docs.rs/` is evil.com, not docs.rs).
fn url_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// Split on `;`, `&`, `|` and newlines (conservative: quotes are not honoured).
fn shell_parts(command: &str) -> Vec<&str> {
    command.split([';', '&', '|', '\n']).map(str::trim).filter(|p| !p.is_empty()).collect()
}

/// `cargo test --release` → `cargo test`; `ls -la` → `ls`; `FOO=1 make` → none.
fn command_prefix(part: &str) -> Option<String> {
    // Commands that run other commands or code: approving them approves anything.
    const WRAPPERS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "dash",
        "fish",
        "pwsh",
        "powershell",
        "cmd",
        "python",
        "python3",
        "node",
        "deno",
        "perl",
        "ruby",
        "php",
        "env",
        "xargs",
        "find",
        "timeout",
        "nohup",
        "nice",
        "time",
        "watch",
        "exec",
        "eval",
        "source",
        ".",
        "command",
        "builtin",
        "trap",
        "sudo",
        "doas",
        "su",
        "ssh",
        "npx",
        "bunx",
        "iex",
        "invoke-expression",
        "start-process",
        "awk",
        "sed",
    ];
    let mut words = part.split_whitespace();
    let first = words.next()?;
    if first.contains('=') || first.contains(['(', ')', '{', '}', '<', '>']) {
        return None;
    }
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    // Shell keywords run whatever follows them (`then git push`, `function f if …`),
    // so approving one would approve any command after it (review fix 232).
    const KEYWORDS: &[&str] = &[
        "if", "then", "else", "elif", "fi", "do", "done", "while", "until", "for", "select", "case", "esac", "in",
        "function", "coproc", "!", "[[", "]]",
    ];
    if WRAPPERS.contains(&name) || KEYWORDS.contains(&name) {
        return None;
    }
    // Tools whose second word picks a subcommand: `git status` and `git push` differ.
    const SUBCOMMANDS: &[&str] = &[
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
    // A path-qualified, `.exe` or glob command word (`/usr/bin/git status`,
    // `git.exe status`, `gi[t] status`) gives no key: `bash:/usr/bin/git` would
    // approve every subcommand, `push` included (review fix 271).
    if first.contains(['*', '?', '[']) || (name != first && SUBCOMMANDS.contains(&name)) {
        return None;
    }
    match words.next() {
        Some(second) if SUBCOMMANDS.contains(&first) => {
            let plain = !second.starts_with(['-', '+'])
                && second.chars().all(|c| c.is_ascii_alphanumeric() || "-_:.".contains(c));
            plain.then(|| format!("{first} {second}"))
        }
        None if SUBCOMMANDS.contains(&first) => None,
        _ => Some(first.to_string()),
    }
}

/// Private re-asks for malformed tool calls per turn (GRAFT-0044).
/// Ceiling when raising `max_tokens` after a reasoning-only reply (GRAFT-0138).
const MAX_RAISED_TOKENS: u32 = 64_000;
const MAX_REQUERIES: u32 = 2;

/// Tool calls in `reply` that cannot run at all: unknown tool, input that is not a
/// JSON object (e.g. unparseable arguments), or a missing required field.
/// `eager_mcp`: the session sends its MCP catalog whole, so `tool_search` is
/// explained rather than called unknown (GRAFT-0203 review fix C7).
/// `repair`: judge each call as `argument_repair` will hand it to the tool
/// (GRAFT-0204), so a slip the repair fixes is not re-asked.
fn malformed_calls(reply: &Message, specs: &[ToolSpec], eager_mcp: bool, repair: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (id, name, sent) in reply.tool_uses() {
        if eager_mcp && name == crate::deferred::TOOL_SEARCH && !specs.iter().any(|s| s.name == name) {
            out.push((id.to_string(), crate::deferred::NOT_NEEDED.to_string()));
            continue;
        }
        let Some(spec) = specs.iter().find(|s| s.name == name) else {
            let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
            out.push((id.to_string(), format!("unknown tool `{name}`; available tools: {}", names.join(", "))));
            continue;
        };
        let repaired = repair.then(|| crate::tool_input::repair(name, sent, &spec.input_schema)).flatten();
        let input = repaired.as_ref().map_or(sent, |(v, _)| v);
        let Some(object) = input.as_object() else {
            out.push((id.to_string(), format!("the input for `{name}` is not a valid JSON object")));
            continue;
        };
        // `edit` also accepts old_string/new_string in place of `edit` (GRAFT-0035).
        let alternative = name == "edit" && (object.contains_key("old_string") || object.contains_key("edits"));
        // A required field sent as `null` its schema rejects counts as missing (GRAFT-0044, AC96).
        let nulls = crate::tool_input::null_required(input, &spec.input_schema);
        let missing: Vec<&str> = spec.input_schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|field| !object.contains_key(*field) || nulls.contains(field))
            .filter(|field| !(alternative && *field == "edit"))
            .collect();
        if !missing.is_empty() {
            let fields: Vec<String> = missing
                .iter()
                .map(|f| if nulls.contains(f) { format!("{f} (sent as null)") } else { f.to_string() })
                .collect();
            out.push((id.to_string(), format!("`{name}` is missing required field(s): {}", fields.join(", "))));
        }
    }
    out
}
const LOOP_LIMIT: usize = 3;
/// Cycle lengths the loop guard looks for (GRAFT-0151), and how many times a cycle
/// may run before the call completing its last repeat is blocked.
const CYCLE_PERIODS: std::ops::RangeInclusive<usize> = 2..=4;
const CYCLE_REPEATS: usize = 3;
/// Recent (tool, input) pairs kept for the loop guards; enough for the longest cycle.
const RECENT_CALLS: usize = 20;
const _: () = assert!(RECENT_CALLS >= 4 * CYCLE_REPEATS);

/// The period of a repeating cycle (2-4 calls, not all the same, repeated
/// [`CYCLE_REPEATS`] times) that `next` would complete at the end of `recent`
/// (GRAFT-0151, after Forge's doom-loop hook; behaviour only). A run of one
/// identical call is left to the identical-call guard.
fn repeating_cycle<T: PartialEq>(recent: &[T], next: &T) -> Option<usize> {
    let at = |i: usize| if i == recent.len() { next } else { &recent[i] };
    let n = recent.len() + 1;
    CYCLE_PERIODS.into_iter().find(|&p| {
        let len = p * CYCLE_REPEATS;
        if n < len {
            return false;
        }
        let start = n - len;
        let periodic = (start + p..n).all(|i| at(i) == at(i - p));
        let one_call = (start + 1..start + p).all(|i| at(i) == at(start));
        periodic && !one_call
    })
}
/// The verify-from-clean-state block (GRAFT-0171, after deepagents' finalize
/// nudge: its trace analysis found confident "verified" summaries that were
/// wrong, often because the check ran against inputs the agent had changed).
const VERIFY_PROMPT: &str = "\n\nVERIFYING YOUR WORK: nothing checks your work automatically here, so before you say \
     the task is done, check it empirically: run the tests, the build or the program itself and read the output. \
     If you changed inputs, fixtures or data files to try something out, restore them first and run the check \
     again from that clean state. Report what you ran and what it printed; if you could not check something, say \
     so instead of calling it verified.";

/// Added to the system prompt when `read_images` is on and the model takes
/// images (GRAFT-0181): the `read` tool's own description stays the same.
const READ_IMAGES_PROMPT: &str = "\n\nIMAGES: `read` returns PNG, JPEG, GIF and WebP files (up to 3.75 MiB and 8000 px a side) as images \
     you can see; read a screenshot, diagram or mockup to look at it.";

/// Tool calls executed per model turn; extra calls get an error result (stability).
const MAX_CALLS_PER_TURN: usize = 32;
/// Consecutive failing verify rounds before automatic checks pause (Aider uses 3).
const MAX_VERIFY_ROUNDS: u32 = 3;
/// Times a failing finish check is sent back before the run stops (GRAFT-0054).
const MAX_FINISH_ROUNDS: u32 = 3;
/// Times stop hooks may send the model back before finishing is accepted (GRAFT-0062).
const MAX_STOP_ROUNDS: u32 = 3;
const MISTAKE_NUDGE: u32 = 6;
const MISTAKE_STOP: u32 = 12;

pub struct Agent<'a> {
    pub toolkit: &'a Toolkit,
    pub provider: &'a dyn Provider,
    pub tools: Vec<Box<dyn Tool>>,
    pub approver: &'a dyn Approver,
    pub config: AgentConfig,
    /// Sleep used between retries; tests replace it.
    pub sleep: fn(Duration),
    /// Provider and model for the read-only `task` subagent (GRAFT-0081); the main
    /// ones when `None`.
    pub subagent: Option<(&'a dyn Provider, String)>,
    /// A writing subagent's agent uses its parent's tools (GRAFT-0176).
    lent: Option<&'a [Box<dyn Tool>]>,
}

impl std::fmt::Debug for Agent<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agent").field("config", &self.config).finish_non_exhaustive()
    }
}

/// What a run that is stopping carries to [`Agent::stop`]: the checklist
/// answer that may stand (AC92) and what the wrap-up needs (GRAFT-0191).
struct Stopped<'a> {
    checklist_answer: &'a mut Option<String>,
    /// The limit that stopped the run; `None` for Ctrl-C.
    limit: Option<crate::wrap_up::Limit>,
    /// The next request's estimated context: the last request's (input +
    /// output) plus what was appended since (tool results); 0 before the
    /// run's first request (review fix 378).
    last_context: u64,
    /// The output limit the turns use now (raised after a cut-off reply).
    max_tokens: u32,
    tools: &'a [ToolSpec],
    system: &'a str,
    /// `wrap_up_on_limit` is on and this is the top-level run, not a subagent.
    wrap_up: bool,
}

struct RunState {
    always: HashSet<String>,
    recent: Vec<(String, Value)>,
    depth: u32,
    /// Files the model has read (or written) this run, with the stamp it saw
    /// (mtime, size, inode: review fix 347).
    seen: HashMap<PathBuf, Option<crate::changed_reads::Stamp>>,
    /// Subdirectory instruction files already shown this run.
    instructions: HashSet<String>,
    /// Checkpoint repo, when enabled and working.
    checkpoints: Option<crate::checkpoint::Checkpoints>,
    /// Checkpoints that failed in a row since the last one that worked
    /// (SPEC-0004 AC73): at [`CHECKPOINT_FAILURES_OFF`] they are switched off.
    checkpoint_failures: u32,
    /// The `start` checkpoint failed, so the run's first checkpoint that
    /// works marks where the run started (SPEC-0004 AC73).
    run_start_pending: bool,
    /// The model's latest `todo` list, for the unfinished-plan reminder (GRAFT-0059).
    todo: Vec<(String, String)>,
    todo_reminded: bool,
    /// Tools a named subagent is limited to (within `SUBAGENT_TOOLS`).
    tools: Option<Vec<String>>,
    /// A writing subagent in its own worktree (GRAFT-0176): `WRITER_TOOLS`.
    writer: bool,
    /// A call the user just rewrote at the approval prompt (GRAFT-0161).
    user_edited: Option<Value>,
    /// Deferred tools `tool_search` has found this run (GRAFT-0167).
    found_tools: HashSet<String>,
    /// Loop-guard keys pushed to `recent` so far, evicted ones included, so a
    /// batch can take back the keys of calls that never ran (review fix 279).
    pushed: usize,
    /// The next check is for a sandbox expansion's re-run (GRAFT-0178): the
    /// same call, already counted, so the loop guard is skipped (review fix C3).
    rerun: bool,
    /// The run's token budget (`max_session_tokens`; for a subagent, what
    /// its parent run had left), the tokens the run had spent when this
    /// turn's calls started, and what its subagents spent since: added to
    /// the run's usage after the calls (SPEC-0006 AC305).
    budget: Option<u64>,
    spent: u64,
    sub_usage: Usage,
    /// A sandbox expansion's re-run is being checked and run (GRAFT-0178):
    /// a command edited at its prompt is a new call that runs without the
    /// expansion and is never offered one of its own (review fix C2,
    /// iteration 327).
    in_rerun: bool,
}

/// Failed checkpoints in a row that switch checkpoints off for the rest of
/// a run (SPEC-0004 AC73): one failure (a stale lock) is retried at the
/// next checkpoint instead. A git killed at its timeout switches them off
/// at once (SPEC-0006 AC352, [`checkpoints_off`]).
const CHECKPOINT_FAILURES_OFF: u32 = 3;

/// Whether checkpoints are switched off after `failures` failed in a row,
/// the latest one `timed_out` (review-regress3 6, iteration 697, SPEC-0006
/// AC352): a snapshot that ran past its 10-minute timeout will do so again
/// (a huge untracked tree), so retrying it stalled the run three times, up
/// to 30 minutes, where it used to stall once.
fn checkpoints_off(failures: u32, timed_out: bool) -> bool {
    timed_out || failures >= CHECKPOINT_FAILURES_OFF
}

/// Tools that can't change the workspace, so a turn using only these needs no checkpoint.
const READ_ONLY_TOOLS: &[&str] =
    &["read", "ls", "glob", "grep", "map", "skill", "todo", "task", "web_fetch", "bash_output", "recall", "remember"];

/// Tools that may run concurrently with `parallel_reads` (GRAFT-0173): a subset
/// of [`READ_ONLY_TOOLS`] that only reads the workspace and keeps no state
/// between calls. Left out on purpose: `task` (a whole subagent run, with its
/// own approvals), `web_fetch` (network, approval prompts per host),
/// `bash_output` (consumes a background command's output), `todo` (session
/// state), `skill`, `recall` and `remember` (not plain workspace reads),
/// and every MCP or custom tool (side effects unknown).
const PARALLEL_TOOLS: &[&str] = &["read", "ls", "glob", "grep", "map"];

/// Most tool calls of one batch running at the same time (GRAFT-0173).
const MAX_PARALLEL: usize = 8;

/// A call after its checks: finished already, or ready to run its tool.
enum Prepared<'t> {
    Done(ToolOutput),
    Run(Ready<'t>),
}

/// A call that passed every check, with what its completion needs.
struct Ready<'t> {
    tool: &'t dyn Tool,
    file: Option<PathBuf>,
    input_json: String,
    /// With `report_changed_files`: what ran besides the tool's own write
    /// ("this command", "a post_tool hook"), and the read files unchanged
    /// just before it (GRAFT-0185).
    watch: Option<(&'static str, crate::changed_reads::Fresh)>,
}

/// What [`run_tool`] needs; every part is `Sync`, so batches can share it.
struct ToolEnv<'a> {
    workspace: &'a std::path::Path,
    edit_format: &'a dyn oxgraft_seams::EditFormat,
    sandbox: &'a dyn oxgraft_seams::Sandbox,
    max_output_chars: usize,
    save_outputs: bool,
    read_images: bool,
    cancel: &'a AtomicBool,
    /// Known secrets, hidden by tools before they cut or save output (ADR 0021).
    mask: &'a dyn oxgraft_seams::SecretMask,
}

/// A tool's output, the undo snapshots it took, and the modification time of
/// the file it read or wrote, as read-before-edit tracking records it.
struct Ran {
    output: ToolOutput,
    snapshots: Vec<FileSnapshot>,
    mtime: Option<crate::changed_reads::Stamp>,
}

/// Run one tool. A panic becomes this call's error result.
///
/// `file` is the path read-before-edit tracks for this call (GRAFT-0028). Its
/// modification time is taken here, when the tool runs, not when the call is
/// completed: in a parallel batch that happens only after every call of the
/// batch and the earlier `post_tool` hooks (review fix 272). For `read` it is
/// taken just before the file is read, so a change during or after the read
/// shows up as a stale file; for `edit` and `write`, right after their own write.
fn run_tool(tool: &dyn Tool, name: &str, input: &Value, file: Option<&std::path::Path>, env: &ToolEnv<'_>) -> Ran {
    let mtime_of = crate::changed_reads::stamp;
    let before = if name == "read" { file.and_then(mtime_of) } else { None };
    let snapshots = Mutex::new(Vec::<FileSnapshot>::new());
    let ctx = ToolContext {
        workspace: env.workspace,
        edit_format: env.edit_format,
        sandbox: env.sandbox,
        snapshots: &snapshots,
        max_output_chars: env.max_output_chars,
        save_outputs: env.save_outputs,
        read_images: env.read_images,
        cancel: env.cancel,
        mask: Some(env.mask),
    };
    let output = catch_unwind(AssertUnwindSafe(|| tool.run(input, &ctx))).unwrap_or_else(|_| {
        ToolOutput::error(format!("internal error: the `{name}` tool panicked; the session continues"))
    });
    let mtime = if name == "read" { before } else { file.and_then(mtime_of) };
    Ran { output, snapshots: snapshots.into_inner().unwrap_or_else(|e| e.into_inner()), mtime }
}

/// One call of a parallel batch: its tool, name, input and tracked file.
type Job<'a> = (&'a dyn Tool, &'a str, &'a Value, Option<&'a std::path::Path>);

/// Take back loop-guard keys from `recent` (review fix 279): `numbers` are
/// their push numbers (0-based, in push order), `total` the pushes so far. A key
/// already evicted from `recent` is left alone.
fn forget_pushes(recent: &mut Vec<(String, Value)>, total: usize, numbers: &[usize]) {
    let len = recent.len();
    let mut at: Vec<usize> =
        numbers.iter().filter(|&&n| n < total).filter_map(|&n| (len + n).checked_sub(total)).collect();
    at.sort_unstable();
    at.dedup();
    for i in at.into_iter().rev() {
        recent.remove(i);
    }
}

/// Run `jobs` on up to [`MAX_PARALLEL`] threads (this one included) and return
/// their results in job order (GRAFT-0173). A job not yet started when the user
/// interrupts is not run (`None`).
fn run_parallel(jobs: &[Job<'_>], env: &ToolEnv<'_>) -> Vec<Option<Ran>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Ran>>> = Mutex::new(std::iter::repeat_with(|| None).take(jobs.len()).collect());
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            let Some(&(tool, name, input, file)) = jobs.get(i) else { break };
            if env.cancel.load(Ordering::Relaxed) {
                continue;
            }
            let result = run_tool(tool, name, input, file, env);
            results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(result);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..jobs.len().min(MAX_PARALLEL) {
            // A thread that can't be started just leaves its share to the others.
            let _ = std::thread::Builder::new().name("oxgraft-read".into()).spawn_scoped(scope, work);
        }
        work();
    });
    results.into_inner().unwrap_or_else(|e| e.into_inner())
}

/// Command and tool output with each NUL byte written as `\0` (SPEC-0003
/// AC185): `find -print0` output kept raw goes to every later request as
/// `\u0000`, which some gateways reject (claude-code 2.1.354).
fn without_nul(text: String) -> String {
    if text.contains('\0') { text.replace('\0', "\\0") } else { text }
}

/// What the model is told about shell confinement (GRAFT-0147, after Codex): a
/// sandboxed command that fails with "permission denied" or a network error is
/// otherwise retried or worked around blindly. Nothing is added when commands run
/// unconfined, so profiles without a sandbox keep their prompt unchanged.
fn sandbox_note(sandbox: &dyn oxgraft_seams::Sandbox) -> Option<String> {
    let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![String::new()] };
    let oxgraft_seams::Confinement::Restricted { writable, network, allowed_hosts } = sandbox.confinement(&probe)
    else {
        return None;
    };
    let mut places = vec!["the workspace".to_string(), "the temp directory".to_string()];
    places.extend(writable.iter().map(|w| format!("`{w}`")));
    // GRAFT-0174: name the hosts the egress proxy lets through, so the model
    // neither gives up on `cargo fetch` nor keeps retrying other downloads.
    let proxied;
    let net = if network {
        "allowed"
    } else if allowed_hosts.is_empty() {
        "blocked (no downloads, package installs or git fetch/push)"
    } else {
        let hosts: Vec<String> = allowed_hosts.iter().map(|h| format!("`{h}`")).collect();
        proxied = format!(
            "limited to HTTP(S) through a proxy (already set in HTTP_PROXY/HTTPS_PROXY) to {}; every other host, \
             IP addresses and non-HTTP protocols (e.g. git over ssh) are refused",
            hosts.join(", ")
        );
        proxied.as_str()
    };
    // Review fix S2 of iterations 265-281: the host's unix sockets are out of
    // reach too, so an ssh-agent `git push` or a `docker` call fails. Review
    // C4 of iterations 282-296: so are a command's own (Linux, with or without
    // network: the seccomp filter can't tell them apart).
    let local = if network && !cfg!(target_os = "linux") {
        ""
    } else {
        " Unix sockets can't be used at all: neither the host's local services (unix sockets: ssh agent, \
         docker, D-Bus) nor ones a command makes itself (a server on a socket file, Python multiprocessing's \
         `forkserver` start method; use pipes or the `spawn` start method)."
    };
    Some(format!(
        "\nSandbox: bash commands run in an OS sandbox. They can write only to {}; .git, agent config \
         (.agents, .claude, .oxgraft, .github/workflows, AGENTS.md, .mcp.json …) and everything outside are \
         read-only, so `git commit` from bash fails. Network access is {net}.{local} If a command fails because of \
         these limits, do not retry it or look for a way around them: finish what you can and say what needs \
         to be run outside the sandbox.\n",
        places.join(", ")
    ))
}

/// What a file path pointed at when an approval prompt opened (GRAFT-0148): where
/// it resolves, whether it is a symlink, its size, modification time and (up to
/// 8 MiB) its bytes, so a same-size rewrite within one mtime tick is still seen.
#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    resolved: Option<PathBuf>,
    symlink: bool,
    meta: Option<(u64, Option<std::time::SystemTime>)>,
    content: Option<Vec<u8>>,
}

impl FileIdentity {
    const MAX_CONTENT: u64 = 8 * 1024 * 1024;

    fn of(path: &std::path::Path) -> Self {
        let meta = std::fs::metadata(path).ok();
        let content = meta
            .as_ref()
            .filter(|m| m.is_file() && m.len() <= Self::MAX_CONTENT)
            .and_then(|_| std::fs::read(path).ok());
        Self {
            resolved: path.canonicalize().ok(),
            symlink: std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()),
            meta: meta.map(|m| (m.len(), m.modified().ok())),
            content,
        }
    }
}

/// Tools a subagent may use: read-only, so its work never needs undo.
const SUBAGENT_TOOLS: &[&str] = &["read", "ls", "glob", "grep", "map", "skill"];

/// Input field the `bash` tool reads (set by the agent, never by the model):
/// the command must not move to the background at its timeout, and whatever
/// it started is stopped when it ends (review fix C1 of iterations 282-296).
/// The same name is read in `oxgraft-tools` (`bash.rs`).
const FOREGROUND_ONLY: &str = "_oxgraft_foreground_only";

/// Tools a writing subagent may use, in its own worktree (GRAFT-0176): the
/// read-only ones plus the file and shell tools. No `task` (no nesting), no
/// background-command output, memory, MCP or custom tools.
const WRITER_TOOLS: &[&str] = &["read", "ls", "glob", "grep", "map", "skill", "edit", "write", "bash"];

/// Whether a subagent may use `name`: read-only (or, for a writer, a
/// [`WRITER_TOOLS`] tool), and in its agent's tool list if it has one.
fn subagent_may_use(name: &str, allowed: Option<&[String]>, writer: bool) -> bool {
    let set = if writer { WRITER_TOOLS } else { SUBAGENT_TOOLS };
    set.contains(&name) && allowed.is_none_or(|a| a.iter().any(|t| t == name))
}

/// The parent's approver as a writing subagent sees it (GRAFT-0176, SPEC-0003
/// AC20): every prompt goes to the parent's approver, and when no person
/// answers it (`--yes`, a fixed answer) an `ask` is a `deny`.
struct WriterApprover<'p> {
    parent: &'p dyn Approver,
}

impl Approver for WriterApprover<'_> {
    fn approve(&self, tool: &str, action: &Action, input: &Value) -> Answer {
        if self.parent.is_person() {
            return self.parent.approve(tool, action, input);
        }
        Answer::NoWith(
            "not approved: a writing subagent's actions need a person at the approval prompt, and no one is \
             answering prompts in this session. Finish with what you could do and say what still needs approval."
                .into(),
        )
    }

    fn is_person(&self) -> bool {
        self.parent.is_person()
    }

    // GRAFT-0184: a hook's question reaches the person too; without one the
    // agent denies it before asking.
    fn approve_hook(&self, tool: &str, action: &Action, input: &Value, reason: &str) -> Answer {
        if self.parent.is_person() { self.parent.approve_hook(tool, action, input, reason) } else { Answer::No }
    }
}

impl<'a> Agent<'a> {
    pub fn new(
        toolkit: &'a Toolkit,
        provider: &'a dyn Provider,
        tools: Vec<Box<dyn Tool>>,
        approver: &'a dyn Approver,
        config: AgentConfig,
    ) -> Self {
        let mut tools = tools;
        // GRAFT-0170: the `remember` tool, when memory is on (top level only:
        // subagents never see it).
        if let Some(memory) = &config.memory {
            tools.retain(|t| t.spec(toolkit.edit_format.as_ref()).name != crate::memory::TOOL);
            tools.push(Box::new(crate::memory::RememberTool {
                memory: memory.clone(),
                secrets: config.secrets.clone(),
            }));
        }
        Self { toolkit, provider, tools, approver, config, sleep: std::thread::sleep, subagent: None, lent: None }
    }

    /// The tools this agent runs: its own, or its parent's for a writing subagent.
    fn all_tools(&self) -> &[Box<dyn Tool>] {
        self.lent.unwrap_or(&self.tools)
    }

    /// Whether this top-level request defers MCP schemas behind `tool_search`
    /// (GRAFT-0167). With `defer_mcp_tools`, the first request that has MCP
    /// tools decides whether the catalog is small enough to send whole
    /// (GRAFT-0203), and the decision is saved with the session. Deferring is
    /// final. An eager session is re-checked on every top-level request and
    /// switches to deferring, once, when its current catalog no longer fits
    /// (review fix C6), so the tool list (and the prompt cache prefix) changes
    /// at most once per session; servers that drop don't make it eager again.
    /// An undecided session whose history already called `tool_search` (saved
    /// before the field existed) defers, so the tool stays (review fix C7).
    fn deferring(&self, session: &mut Session, specs: &[ToolSpec], depth: u32) -> bool {
        if depth > 0 || !self.config.defer_mcp_tools {
            return false;
        }
        if session.mcp_tools_eager != Some(false) {
            let offered: Vec<ToolSpec> = specs.iter().filter(|s| self.offered(&s.name, depth)).cloned().collect();
            let fits = crate::deferred::eager(&offered, self.config.defer_mcp_tools_eager_bytes);
            session.mcp_tools_eager = match (session.mcp_tools_eager, fits) {
                (None, Some(true)) if crate::deferred::searched_in(&session.messages) => Some(false),
                (None, fits) => fits,
                (_, Some(false)) => Some(false),
                (eager, _) => eager,
            };
        }
        session.mcp_tools_eager != Some(true)
    }

    /// Whether a model may use the tool `name` (GRAFT-0199): the profile's
    /// allowlist, if any, names it. It bounds subagents too, on top of their
    /// own lists (SPEC-0003 AC151): a profile that cuts a tool cuts it for
    /// every model of the run (fail closed).
    fn offered(&self, name: &str, _depth: u32) -> bool {
        self.config.tool_allowlist.as_ref().is_none_or(|list| list.iter().any(|t| t == name))
            && !self.internal_denied(name)
    }

    /// Tools visible at a nesting depth: everything at the top level (plus `task`
    /// when subagents are enabled); read-only tools inside a subagent.
    fn specs(&self, depth: u32, allowed: Option<&[String]>, writer: bool) -> Vec<ToolSpec> {
        let mut specs: Vec<ToolSpec> = self
            .all_tools()
            .iter()
            .map(|t| t.spec(self.toolkit.edit_format.as_ref()))
            .filter(|s| depth == 0 || subagent_may_use(&s.name, allowed, writer))
            .filter(|s| self.offered(&s.name, depth))
            .collect();
        if depth == 0 && self.config.subagents && self.offered("task", depth) {
            let mut description = "Delegate a self-contained exploration or research question to a subagent with a \
                fresh context. It can read, list, glob and grep (no edits or commands) and returns a concise report. \
                Use it to search large codebases without filling your own context; give it a precise prompt."
                .to_string();
            let mut properties = serde_json::json!({
                "description": {"type": "string", "description": "3-5 word label"},
                "prompt": {"type": "string", "description": "What to find out, and what to report back"}
            });
            let types = &self.config.subagent_types;
            if !types.is_empty() {
                description.push_str("\n\nSpecialised agents (set `agent`):");
                for t in types {
                    description.push_str(&format!("\n- {}: {}", t.name, t.description));
                }
                let names: Vec<&str> = types.iter().map(|t| t.name.as_str()).collect();
                properties["agent"] = serde_json::json!({
                    "type": "string",
                    "enum": names,
                    "description": "Named agent to use (optional)"
                });
            }
            if self.config.writing_subagents && self.writer_refusal().is_none() {
                description.push_str(
                    "\n\nWith `isolation: \"worktree\"` the subagent may also edit, write and run commands, in a \
                     separate git worktree of the workspace (HEAD plus your uncommitted changes). Its changes stay \
                     there: the result lists the files changed, and the user applies or discards them. Use it for a \
                     self-contained change you want kept apart from the workspace.",
                );
                properties["isolation"] = serde_json::json!({
                    "type": "string",
                    "enum": ["worktree"],
                    "description": "Run a writing subagent in its own git worktree (optional)"
                });
            }
            specs.push(ToolSpec {
                name: "task".into(),
                description,
                input_schema: serde_json::json!({"type": "object", "properties": properties, "required": ["prompt"]}),
            });
        }
        specs
    }

    /// Whether compaction archives at this depth: top level, saved sessions,
    /// `recall` on (GRAFT-0169).
    fn archives(&self, session: &Session, depth: u32) -> bool {
        self.config.recall && depth == 0 && !session.ephemeral
    }

    /// Whether `recall` is offered: archiving is on and something was archived.
    fn recall_listed(&self, session: &Session, depth: u32) -> bool {
        self.archives(session, depth)
            && std::fs::metadata(crate::archive::path(session)).is_ok_and(|m| m.is_file() && m.len() > 0)
    }

    /// Self-modification and persistence paths (after Qwen Code's protected list).
    /// Judged on the file the tool will actually touch (review fix, SPEC-0006
    /// AC295): `path` as the model wrote it, normalised (`./.git/…`,
    /// `src/../.oxgraft/…`) and resolved through symlinks as far as it exists;
    /// a path that can't be resolved inside the workspace (a dangling link)
    /// counts as protected, so it is asked about.
    fn is_protected(&self, path: &str) -> bool {
        let root = self.config.workspace.canonicalize().unwrap_or_else(|_| self.config.workspace.clone());
        let Ok(real) = crate::session::inside(&root, std::path::Path::new(path)) else { return true };
        // GRAFT-0127: macOS and Windows file systems ignore case, so `.GIT/config` is `.git/config`.
        Self::protected_path(&root, &real, cfg!(any(target_os = "macos", windows)))
    }

    fn protected_path(root: &std::path::Path, path: &std::path::Path, fold: bool) -> bool {
        let norm = |p: &std::path::Path| {
            let s = p.to_string_lossy().replace('\\', "/");
            if fold { s.to_lowercase() } else { s }
        };
        let (root, path) = (norm(root), norm(path));
        let rel = path.strip_prefix(&format!("{}/", root.trim_end_matches('/'))).unwrap_or(&path);
        const DIRS: &[&str] = &[".oxgraft/", ".github/workflows/", ".agents/", ".claude/", ".gemini/"];
        // `.git` at any depth, as a directory (a nested repository's config and
        // hooks, SPEC-0006 AC295) or a file (a worktree's pointer, GRAFT-0176).
        const FILES: &[&str] = &[".mcp.json", "AGENTS.md", "CLAUDE.md", "GEMINI.md"];
        let files = FILES.iter().map(|f| if fold { f.to_lowercase() } else { f.to_string() });
        rel.split('/').any(|c| c == ".git")
            || DIRS.iter().any(|d| rel.starts_with(d))
            || files.into_iter().any(|f| rel == f || rel.ends_with(&format!("/{f}")))
    }

    /// Run a read-only subagent (GRAFT-0026), or a writing one in its own
    /// worktree (GRAFT-0176), and return its final report.
    fn subagent(
        &self,
        session: &mut Session,
        state: &mut RunState,
        input: &Value,
        emit: &mut dyn FnMut(&Event),
    ) -> ToolOutput {
        let Some(prompt) = input.get("prompt").and_then(Value::as_str).filter(|p| !p.trim().is_empty()) else {
            return ToolOutput::error("missing required field `prompt`");
        };
        let kind = match input.get("agent").and_then(Value::as_str).filter(|a| !a.is_empty()) {
            None => None,
            Some(name) => match self.config.subagent_types.iter().find(|t| t.name == name) {
                Some(t) => Some(t),
                None => {
                    let names: Vec<&str> = self.config.subagent_types.iter().map(|t| t.name.as_str()).collect();
                    let names = if names.is_empty() { "none".to_string() } else { names.join(", ") };
                    return ToolOutput::error(format!("unknown agent `{name}`; available agents: {names}"));
                }
            },
        };
        let writer = match input.get("isolation") {
            None | Some(Value::Null) => false,
            Some(Value::String(i)) if i == "worktree" && self.config.writing_subagents => {
                // Review fix C2 of iterations 282-296: fail closed without an
                // OS sandbox that keeps its commands in the worktree.
                if let Some(why) = self.writer_refusal() {
                    return ToolOutput::error(format!(
                        "could not start a writing subagent: {why}. Nothing was changed. Run it without \
                         `isolation` (read-only), or make the change yourself."
                    ));
                }
                true
            }
            Some(Value::String(i)) if i == "worktree" => {
                return ToolOutput::error(
                    "writing subagents are off: subagents are read-only here (the user can enable them with \
                     `writing_subagents = true`). Run the task without `isolation`, or make the change yourself.",
                );
            }
            Some(other) => {
                return ToolOutput::error(format!("unknown isolation {other}; the only one is \"worktree\""));
            }
        };
        // The subagent spends from its parent run's budget: it gets what is
        // left of it (SPEC-0006 AC305).
        let spent = state.spent + state.sub_usage.input_tokens + state.sub_usage.output_tokens;
        let budget = state.budget.map(|b| b.saturating_sub(spent));
        let mut sub = Session::new(self.backend(1).1, "subagent", &self.config.workspace);
        sub.ephemeral = session.ephemeral;
        let label = input.get("description").and_then(Value::as_str).unwrap_or("subagent");
        sub.title = format!("[subagent] {label}");
        let role = kind.map(|t| format!("{}\n\nTask:\n", t.instructions.trim())).unwrap_or_default();
        let allowed = kind.and_then(|t| t.tools.clone());
        let (outcome, changes) = if writer {
            // GRAFT-0205: a writing subagent shares its parent's scratchpad (a
            // read-only one has no shell to use it with).
            sub.scratchpad.clone_from(&session.scratchpad);
            match self.run_writer(&mut sub, &role, prompt, label, allowed, budget, emit) {
                Ok(done) => done,
                Err(output) => return output,
            }
        } else {
            let task = format!(
                "{role}{prompt}\n\nYou are a read-only subagent: investigate with the available tools, then reply \
                 with a concise, specific report (file paths, line numbers, findings). Do not ask questions."
            );
            (self.run_at(&mut sub, &task, Vec::new(), &mut |_| {}, 1, allowed, false, budget), String::new())
        };
        // Book the subagent's tokens to the model(s) it actually used, and to
        // its parent run's usage (budget, turn meter, `session_finished`):
        // the session's totals are booked here only (SPEC-0006 AC305).
        for (model, usage) in &sub.usage_by_model {
            session.add_usage(model, *usage);
        }
        state.sub_usage.add(outcome.usage);
        match outcome.status {
            Status::Done if !outcome.final_text.trim().is_empty() => {
                ToolOutput::ok(format!("{}{changes}", outcome.final_text))
            }
            Status::Done if !changes.is_empty() => ToolOutput::ok(format!("(no report){changes}")),
            Status::Done => ToolOutput::error("the subagent finished without a report"),
            Status::Stopped(r) | Status::Failed(r) => ToolOutput::error(format!(
                "the subagent stopped early ({r}). Partial report:\n{}{changes}",
                outcome.final_text
            )),
        }
    }

    /// A writing subagent (GRAFT-0176): a fresh git worktree of the workspace,
    /// an agent rooted there with the parent's toolkit (approval policy, risk
    /// rails, sandbox), hooks and approver (`ask` is `deny` without a person),
    /// lent the parent's [`WRITER_TOOLS`]. Returns its outcome and the note on
    /// what it changed; nothing is merged into the workspace. `Err`: the
    /// worktree could not be made (fail closed).
    #[allow(clippy::too_many_arguments)]
    fn run_writer(
        &self,
        sub: &mut Session,
        role: &str,
        prompt: &str,
        label: &str,
        allowed: Option<Vec<String>>,
        budget: Option<u64>,
        emit: &mut dyn FnMut(&Event),
    ) -> Result<(Outcome, String), ToolOutput> {
        let ws = &self.config.workspace;
        let (path, record) = crate::worktree::create_for_subagent(ws, label).map_err(|e| {
            ToolOutput::error(format!(
                "could not start a writing subagent: {e}. Nothing was changed. Run it without `isolation` \
                 (read-only), or make the change yourself."
            ))
        })?;
        let plain = crate::checkpoint::plain_path(ws);
        let shown = path.strip_prefix(&plain).unwrap_or(&path).display().to_string();
        emit(&Event::Warning {
            message: format!(
                "writing subagent `{label}` works in worktree {shown} (branch {}); approval prompts until it \
                 finishes are for files there",
                record.branch
            ),
        });
        let mut config = self.config.clone();
        config.scratchpad_workspace = Some(self.config.scratchpad_workspace().to_path_buf());
        // The worktree holds the whole repository; a workspace that is a
        // subdirectory of it confines the subagent to that subdirectory there
        // (SPEC-0003 AC172).
        let prefix = crate::worktree::prefix(ws).map_err(|e| {
            let _ = crate::worktree::discard(ws, &record.id);
            ToolOutput::error(format!("could not start a writing subagent: {e}. Nothing was changed."))
        })?;
        config.workspace = crate::worktree::workspace_in(&path, &prefix);
        config.model = self.backend(1).1.to_string();
        config.subagents = false;
        config.writing_subagents = false;
        config.subagent_types = Vec::new();
        config.checkpoints = false;
        config.finish_check = None;
        // Commands from config run outside the sandbox, so none may run code
        // the subagent wrote in its worktree (review fix, iteration 700,
        // SPEC-0003 AC174): no `verify_command`, and hooks start in the
        // parent's workspace, without secrets, their scripts pinned there.
        config.verify_command = None;
        if config.hook_start.is_none() {
            config.hook_start = Some(ws.clone());
        }
        config.hook_hide_secrets = true;
        config.rubric = None;
        config.output_schema = None;
        config.memory = None;
        config.recall = false;
        config.pin_system_prompt = false;
        config.defer_mcp_tools = false;
        config.todo_reminder = false;
        config.finish_checklist = None;
        config.wrap_up_on_limit = false;
        let approver = WriterApprover { parent: self.approver };
        // Its own tool list stays empty, so the parent's tool notices (a
        // background command exiting) are not taken by the child.
        let child = Agent {
            toolkit: self.toolkit,
            provider: self.backend(1).0,
            tools: Vec::new(),
            approver: &approver,
            config,
            sleep: self.sleep,
            subagent: None,
            lent: Some(self.all_tools()),
        };
        let task = format!(
            "{role}{prompt}\n\nYou are a subagent working in your own git worktree, a copy of the user's workspace: \
             you may edit, write and run commands there; nothing you change reaches the user's workspace until \
             they apply it. Do the task, check your work, then reply with a concise report of what you changed and \
             why. Do not ask questions."
        );
        let outcome = child.run_at(sub, &task, Vec::new(), &mut |_| {}, 1, allowed, true, budget);
        let note = match crate::worktree::finish(ws, &path, &record) {
            Ok(None) => "\n\n[Worktree: no files changed; it was removed.]".to_string(),
            Ok(Some(changes)) => format!(
                "\n\n[Worktree {shown} on branch {branch} (id {id}): {summary}\nNothing was applied to the \
                 workspace. The user applies it with `oxgraft worktree apply {id}` or discards it with \
                 `oxgraft worktree discard {id}`; you can read the changed files under {shown}.]",
                branch = record.branch,
                id = record.id,
                summary = changes.summary()
            ),
            Err(e) => format!(
                "\n\n[Worktree {shown} (id {id}): could not summarise its changes: {e}. It was kept; \
                 `oxgraft worktree list` shows it.]",
                id = record.id
            ),
        };
        Ok((outcome, note))
    }

    /// Why a writing subagent can't start with this toolkit's sandbox, if it
    /// can't (SPEC-0003 AC72).
    fn writer_refusal(&self) -> Option<String> {
        crate::worktree::sandbox_refusal(self.toolkit.sandbox.as_ref(), &self.config.workspace)
    }

    /// Provider and model for a run at `depth` (subagents may use a cheaper model).
    fn backend(&self, depth: u32) -> (&dyn Provider, &str) {
        match (&self.subagent, depth) {
            (Some((provider, model)), d) if d > 0 => (*provider, model.as_str()),
            _ => (self.provider, self.config.model.as_str()),
        }
    }

    pub fn system_prompt(&self) -> String {
        self.system_prompt_at(0)
    }

    /// The system prompt for a run at `depth`: the output-schema instruction is for
    /// the final answer only, so subagents don't get it.
    fn system_prompt_at(&self, depth: u32) -> String {
        let workspace = &self.config.workspace;
        let base = match &self.config.base_prompt {
            Some(own) => crate::prompt::system_prompt_from(
                own,
                workspace,
                &crate::prompt::today(),
                &crate::prompt::project_instructions(workspace),
            ),
            None => crate::prompt::system_prompt(workspace, &crate::prompt::today()),
        };
        self.with_settings(base, depth)
    }

    /// The base prompt with `instructions`, for pinning (GRAFT-0160).
    fn pinned_base(&self, instructions: &str) -> String {
        let (workspace, today) = (&self.config.workspace, crate::prompt::today());
        match &self.config.base_prompt {
            Some(own) => crate::prompt::system_prompt_from(own, workspace, &today, instructions),
            None => crate::prompt::system_prompt_with(workspace, &today, instructions),
        }
    }

    /// The system prompt for a top-level turn of `session`: its pinned prompt
    /// when `pin_system_prompt` is on and one is saved (GRAFT-0160), else a fresh one.
    fn session_system_prompt(&self, session: &Session, depth: u32) -> String {
        let mut prompt = match session.pinned_prompt.clone().filter(|_| self.config.pin_system_prompt && depth == 0) {
            Some(pinned) => self.with_settings(pinned, depth),
            None => self.system_prompt_at(depth),
        };
        // GRAFT-0205: the session's scratchpad, the same text every turn.
        if let Some(dir) = &session.scratchpad {
            prompt.push_str(&crate::scratchpad::prompt_note(dir));
        }
        prompt
    }

    /// GRAFT-0205: plan the session's scratchpad at the start of a top-level
    /// run, or say why it runs without one (fail closed).
    fn plan_scratchpad(&self, session: &mut Session, emit: &mut dyn FnMut(&Event)) {
        if let Some(settings) = &self.config.scratchpad
            && session.scratchpad.is_none()
        {
            let planned = if session.ephemeral {
                Err("an ephemeral run writes nothing".to_string())
            } else {
                crate::scratchpad::plan(settings, &session.id, &self.config.workspace, self.toolkit.sandbox.as_ref())
            };
            match planned {
                Ok(dir) => session.scratchpad = Some(dir),
                Err(why) => emit(&Event::Warning { message: format!("no scratchpad in this session: {why}") }),
            }
        }
        // Review fix M2 (iteration 503): the rails learn this session's.
        if let Some(notify) = &self.config.scratchpad_notify {
            (notify.0)(session.scratchpad.as_deref());
        }
    }

    /// GRAFT-0205: the sandbox grants for a call: the session's expansions
    /// when `expanding`, plus the scratchpad, created by the first call that
    /// names it. `Err`: the call names a scratchpad that is not safe to use
    /// (replaced by a link, open to others), so it must not run (fail closed).
    fn call_grants(
        &self,
        session: &Session,
        input: &Value,
        expanding: bool,
    ) -> Result<crate::sandbox_expansion::Grants, String> {
        let mut grants = if expanding { session.sandbox_grants.clone() } else { Default::default() };
        let Some(dir) = &session.scratchpad else { return Ok(grants) };
        let named = crate::scratchpad::mentioned(input, dir);
        if !named && std::fs::symlink_metadata(dir).is_err() {
            return Ok(grants);
        }
        match crate::scratchpad::ensure(dir, self.config.scratchpad_workspace()) {
            Ok(()) => grants.writable.push(dir.to_string_lossy().to_string()),
            Err(why) if named => return Err(why),
            Err(_) => {}
        }
        Ok(grants)
    }

    /// With `pin_system_prompt` (GRAFT-0160): pin the system prompt at the
    /// session's first turn (or after a compaction), and on later turns return a
    /// `<context_update>` diff of the project instructions if they changed since
    /// the model last saw them. Each change is reported once (the snapshot moves).
    fn instruction_update(&self, session: &mut Session, emit: &mut dyn FnMut(&Event)) -> Option<String> {
        let workspace = &self.config.workspace;
        let current = crate::prompt::project_instructions(workspace);
        // A session pinned under other base instructions (resumed with another
        // profile's `system_prompt`) is pinned again, with a warning: the
        // profile in use decides the instructions, and its safety rule holds
        // (SPEC-0003 AC153). That costs the prompt cache once.
        if let Some(pinned) = &session.pinned_prompt
            && !crate::prompt::pinned_under(pinned, self.config.base_prompt.as_deref())
        {
            // Say which changed: a profile, or Oxgraft's own base after an
            // upgrade (review fix 447).
            let reason = crate::prompt::repin_reason(pinned, self.config.base_prompt.as_deref());
            emit(&Event::Warning {
                message: format!(
                    "this session's system prompt was pinned with other base instructions: {reason}; pinned again \
                     with the current ones, so the prompt cache starts over once"
                ),
            });
            session.pinned_prompt = None;
        }
        let (Some(_), Some(shown)) = (&session.pinned_prompt, &session.shown_instructions) else {
            session.pinned_prompt = Some(self.pinned_base(&current));
            session.shown_instructions = Some(current);
            return None;
        };
        let update = crate::prompt::instruction_update(shown, &current);
        session.shown_instructions = Some(current);
        let update = update?;
        emit(&Event::InstructionsUpdated { files: update.files, added: update.added, removed: update.removed });
        Some(update.text)
    }

    /// Append the per-run settings (output schema, sandbox note, configured
    /// extra instructions) to a base system prompt.
    fn with_settings(&self, mut p: String, depth: u32) -> String {
        if let Some(schema) = self.config.output_schema.as_ref().filter(|_| depth == 0) {
            p.push_str(&format!(
                "\n\nOUTPUT FORMAT: when you finish, reply with only a JSON object (no prose, no code fence) matching \
                 this JSON schema:\n{}",
                serde_json::to_string_pretty(schema).unwrap_or_default()
            ));
        }
        if let Some(note) = sandbox_note(self.toolkit.sandbox.as_ref()) {
            p.push_str(&note);
        }
        if self.config.verify_prompt && self.config.verify_command.is_none() && depth == 0 {
            p.push_str(VERIFY_PROMPT);
        }
        // GRAFT-0181: say so only when it is on and this model can see images,
        // so the prompt of every other run is unchanged.
        let (provider, model) = self.backend(depth);
        if self.config.read_images && provider.accepts_images(model) {
            p.push_str(READ_IMAGES_PROMPT);
        }
        if self.config.turn_meter && depth == 0 {
            p.push_str(crate::turn_meter::PROMPT);
        }
        if let Some(extra) = &self.config.append_system {
            p.push_str("\n\n");
            p.push_str(extra);
        }
        p
    }

    /// Run one user task to completion. `emit` receives every protocol event;
    /// `session` is saved after every turn.
    pub fn run(&self, session: &mut Session, task: &str, emit: &mut dyn FnMut(&Event)) -> Outcome {
        self.run_at(session, task, Vec::new(), emit, 0, None, false, self.config.max_session_tokens)
    }

    /// `run` with images (from [`Agent::attach_images`]) attached to the task's
    /// message, before its text (ADR 0014, GRAFT-0177).
    pub fn run_with_images(
        &self,
        session: &mut Session,
        task: &str,
        images: Vec<Block>,
        emit: &mut dyn FnMut(&Event),
    ) -> Outcome {
        self.run_at(session, task, images, emit, 0, None, false, self.config.max_session_tokens)
    }

    /// Whether the approval policy lets the model `read` this path; attached files
    /// and images follow the same rule (a denied path is never attached).
    fn may_read(&self, rel: &str) -> bool {
        self.toolkit.approval.decide(&Action { tool: "read".into(), resource: rel.into() }) != Decision::Deny
    }

    /// Load image files for `run --image` (GRAFT-0177): workspace files only, the
    /// `read` approval rules apply, at most 3.75 MiB (5 MiB base64) and 8000 px a side each,
    /// PNG/JPEG/GIF/WebP by content.
    pub fn attach_images(&self, paths: &[String]) -> Result<Vec<Block>, crate::image::ImageError> {
        crate::image::load_all(&self.config.workspace, paths, &|p| self.may_read(p))
    }

    /// The error for images the current model can't take, or `None` if it can.
    fn images_refused(&self, depth: u32) -> Option<String> {
        let (provider, model) = self.backend(depth);
        (!provider.accepts_images(model)).then(|| {
            format!(
                "{}/{model} does not accept image input; pick a model that does (e.g. with --model), \
                 or drop the images (`/compact` or `/clear` in chat)",
                provider.id()
            )
        })
    }

    /// Check the images a tool returned (GRAFT-0181, ADR 0016) against the
    /// opt-in, the model and the caps, counting every image in the history and
    /// in this turn's earlier `results`; refused ones become text notes.
    fn admit_tool_images(&self, session: &Session, results: &[Block], output: ToolOutput, depth: u32) -> ToolOutput {
        if output.images.is_empty() {
            return output;
        }
        let (provider, model) = self.backend(depth);
        let budget = crate::image::ToolImageBudget {
            enabled: self.config.read_images,
            model_refusal: (!provider.accepts_images(model))
                .then(|| format!("{}/{model} does not accept image input", provider.id())),
            in_message: results.iter().map(crate::image::image_count).sum(),
            bytes: crate::image::total_bytes(session.messages.iter().flat_map(|m| &m.content).chain(results)),
            // Review fix C2 (iteration 337): images the request carries, as sent.
            in_request: crate::context::view(&session.messages, &session.elided_outputs)
                .iter()
                .flat_map(|m| &m.content)
                .chain(results)
                .map(crate::image::image_count)
                .sum(),
        };
        crate::image::admit_tool_images(output, &budget)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_at(
        &self,
        session: &mut Session,
        task: &str,
        mut images: Vec<Block>,
        emit: &mut dyn FnMut(&Event),
        depth: u32,
        tools: Option<Vec<String>>,
        writer: bool,
        budget: Option<u64>,
    ) -> Outcome {
        emit(&Event::SessionStarted {
            protocol: PROTOCOL_VERSION,
            profile: self.toolkit.profile.name.clone(),
            session_id: Some(session.id.clone()),
            model: Some(self.backend(depth).1.to_string()),
        });
        for e in self.toolkit.session_preamble().into_iter().skip(1) {
            emit(&e);
        }
        if session.title.is_empty() {
            session.title = task.lines().next().unwrap_or("").chars().take(80).collect();
        }
        // What a manual `/compact` puts in front (review fix, SPEC-0006 AC323).
        if depth == 0 {
            session.latest_task = Some(task.to_string());
        }
        let repaired = session.repair();
        if repaired > 0 {
            emit(&Event::Warning {
                message: format!("closed {repaired} unanswered tool call(s) left by an interrupted run"),
            });
        }
        if depth == 0 {
            self.plan_scratchpad(session, emit);
        }
        // Image bytes the request will carry besides this message's (review
        // fix M2 of iterations 282-296): every image still in the history.
        let history_bytes = crate::image::total_bytes(session.messages.iter().flat_map(|m| &m.content));
        let (mut task_text, attached) = if depth == 0 {
            let may_read = |rel: &str| self.may_read(rel);
            // `@shot.png` attaches the image itself (GRAFT-0177), within the
            // caps `--image` images count toward too (review fix M5).
            let (mentioned, warnings) = crate::image::attach_mentions(
                &self.config.workspace,
                task,
                &may_read,
                images.len(),
                history_bytes + crate::image::total_bytes(&images),
            );
            for message in warnings {
                emit(&Event::Warning { message });
            }
            images.extend(mentioned);
            crate::prompt::expand_mentions(&self.config.workspace, task, &may_read)
        } else {
            (task.to_string(), Vec::new())
        };
        // Fail closed: images are refused up front rather than dropped (ADR 0014).
        if !images.is_empty() || history_bytes > crate::image::MAX_TOTAL_IMAGE_BYTES {
            let total = history_bytes + crate::image::total_bytes(&images);
            // Review fix C2 (iteration 337): past 20 images in the request,
            // counting the history as sent, each new one must be at most 2000 px.
            let in_request = images.len()
                + crate::context::view(&session.messages, &session.elided_outputs)
                    .iter()
                    .flat_map(|m| &m.content)
                    .map(crate::image::image_count)
                    .sum::<usize>();
            let too_big_for_many = (in_request > crate::image::MANY_IMAGES)
                .then(|| {
                    images.iter().enumerate().find_map(|(i, block)| match block {
                        Block::Image { data, .. } => crate::image::encoded_dimensions(data)
                            .filter(|(w, h)| *w.max(h) > crate::image::MAX_DIMENSION_MANY)
                            .map(|(width, height)| crate::image::ImageError::TooLargeForMany {
                                path: format!("#{}", i + 1),
                                width,
                                height,
                            }),
                        _ => None,
                    })
                })
                .flatten();
            let refusal = if images.len() > crate::image::MAX_IMAGES {
                Some(crate::image::ImageError::TooMany(images.len()).to_string())
            } else if let Some(e) = too_big_for_many {
                Some(e.to_string())
            } else if let Err(e) = crate::image::check_total(total) {
                Some(e.to_string())
            } else {
                self.images_refused(depth)
            };
            if let Some(reason) = refusal {
                return self.finish(session, depth, emit, Status::Failed(reason), 0, Usage::default(), String::new());
            }
        }
        // session_start hooks (GRAFT-0098) for a new session, then user_prompt hooks
        // (GRAFT-0062): add context, or block the task.
        if depth == 0 {
            let new_session = session.messages.is_empty();
            let events: &[HookEvent] =
                if new_session { &[HookEvent::SessionStart, HookEvent::UserPrompt] } else { &[HookEvent::UserPrompt] };
            for hook in self.config.hooks.iter().filter(|h| events.contains(&h.event)) {
                let event = hook.event;
                let name = if event == HookEvent::SessionStart { "session_start" } else { "user_prompt" };
                match hook.run_in(
                    &self.hook_env(),
                    &self.config.shell,
                    &self.config.workspace,
                    event,
                    "",
                    task,
                    None,
                    &self.config.cancel,
                ) {
                    HookResult::Ok | HookResult::Ask(_) => {}
                    HookResult::Context(extra) => {
                        task_text.push_str(&format!("\n\n[Context added by a {name} hook:]\n{extra}"));
                    }
                    HookResult::Feedback(reason) => {
                        let status = Status::Stopped(format!("blocked by a {name} hook: {reason}"));
                        return self.finish(session, depth, emit, status, 0, Usage::default(), String::new());
                    }
                    HookResult::Failed(msg) => emit(&Event::Warning { message: msg }),
                }
            }
        }
        // GRAFT-0160: with a pinned system prompt, changed instructions travel in
        // this user turn (a block before the task), never by rewriting the prompt.
        let update =
            if depth == 0 && self.config.pin_system_prompt { self.instruction_update(session, emit) } else { None };
        let mut user = Message::user(task_text);
        // Images go before the text, as the Anthropic docs recommend.
        user.content.splice(0..0, images);
        if let Some(update) = update {
            user.content.insert(0, Block::text(update));
        }
        // GRAFT-0170: saved notes open a new session, as a labelled block in the
        // user's message (not the system prompt). Notes saved during a session
        // apply from the next one.
        if depth == 0
            && session.messages.is_empty()
            && let Some(notes) = self.memory_notes(emit)
        {
            user.content.insert(0, Block::text(notes));
        }
        session.messages.push(user);
        self.save(session, emit);

        let system = self.session_system_prompt(session, depth);
        let specs = self.specs(depth, tools.as_deref(), writer);
        let mut state = RunState {
            always: HashSet::new(),
            recent: Vec::new(),
            depth,
            seen: HashMap::new(),
            instructions: HashSet::new(),
            checkpoints: None,
            checkpoint_failures: 0,
            run_start_pending: false,
            todo: Vec::new(),
            todo_reminded: false,
            tools,
            writer,
            user_edited: None,
            found_tools: HashSet::new(),
            pushed: 0,
            rerun: false,
            in_rerun: false,
            budget,
            spent: 0,
            sub_usage: Usage::default(),
        };
        // Attached files count as read, so the model can edit them straight away.
        for path in attached {
            let mtime = crate::changed_reads::stamp(&path);
            state.seen.insert(path, mtime);
        }
        if self.config.checkpoints && depth == 0 {
            match crate::checkpoint::Checkpoints::open(&self.config.workspace) {
                Ok(cp) => {
                    state.checkpoints = Some(cp);
                    self.checkpoint(session, &mut state, "start", None, emit);
                    if state.checkpoint_failures == 0 {
                        session.run_start = session.checkpoints.len().checked_sub(1);
                    } else {
                        // Not the previous run's last checkpoint: what the
                        // user changed between runs is not this run's.
                        session.run_start = None;
                        state.run_start_pending = true;
                    }
                }
                Err(e) => emit(&Event::Warning { message: format!("checkpoints off: {e}") }),
            }
        }
        let mut usage = Usage::default();
        let mut continuations = 0;
        let mut changed_files = false;
        // GRAFT-0179: a call this run made that changed files (as the verify gate
        // counts changes), and whether the pre-finish checklist was sent.
        let mut run_changed = false;
        let mut checklist_sent = false;
        // The answer the checklist was sent after, while nothing has changed
        // since (AC92): if the run is stopped before the model answers again,
        // that answer stands.
        let mut checklist_answer: Option<String> = None;
        let mut verify_failures = 0;
        let mut gate = crate::verify_gate::VerifyGate::new(self.config.verify_gate)
            .with_command(self.config.verify_command.as_deref().or(self.config.finish_check.as_deref()));
        let checks: Vec<&str> = [&self.config.verify_command, &self.config.finish_check]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        let mut finish_failures = 0;
        let mut schema_failures = 0;
        let mut stop_rounds = 0;
        let mut rubric_rounds = 0;
        let mut consecutive_errors = 0u32;
        let mut stale = crate::stale_results::StaleResults::new(self.config.stale_results_stop);
        let mut final_text = String::new();
        let mut overflow_retried = false;
        let mut max_tokens = self.config.max_tokens;
        let mut raised_budget = false;
        let mut failed_compactions = 0u32;
        let mut back_to_back = 0u32;
        let mut last_compaction: Option<u32> = None;
        let mut compact_at_warned = false;
        let mut fixed_part_warned = false;
        let mut images_fitted_warned = false;
        // GRAFT-0191: the last request's context (input + output), the
        // estimate of the next request's size, and the tools it offered.
        let mut last_context = 0u64;
        // How many messages the history held once the last reply was added:
        // what came after (tool results) is in the next request too.
        let mut sent = 0usize;
        let mut last_tools: Vec<ToolSpec> = Vec::new();
        let wrap_up = self.config.wrap_up_on_limit && depth == 0;
        let run_started = std::time::Instant::now();

        // A turn is a model reply received: a request retried after the provider
        // rejected it (context overflow, a raised output limit) is sent again
        // within the same turn, also on the last one (SPEC-0006 AC307).
        let mut turn = 0;
        while turn < self.config.max_turns {
            turn += 1;
            let next_context = crate::wrap_up::next_context(
                last_context,
                &session.messages[sent.min(session.messages.len())..],
                &session.elided_outputs,
            );
            let mut stopped = Stopped {
                checklist_answer: &mut checklist_answer,
                limit: None,
                last_context: next_context,
                max_tokens,
                tools: &last_tools,
                system: &system,
                wrap_up,
            };
            if self.config.cancelled() {
                let status = Status::Stopped("interrupted by the user".into());
                return self.stop(session, depth, emit, &mut stopped, status, turn - 1, usage, final_text);
            }
            // With the wrap-up on, the run stops while the next turn and the
            // wrap-up would still both fit, so the wrap-up isn't priced out
            // (SPEC-0003 AC121), but only when the wrap-up then fits: else the
            // turn runs as it would with the wrap-up off (review fix 378, AC127).
            // Off, this is the plain budget check.
            if let Some(budget) = state.budget
                && crate::wrap_up::stop_before_turn(
                    budget,
                    usage.input_tokens + usage.output_tokens,
                    wrap_up,
                    next_context,
                )
            {
                let status = Status::Stopped(format!("token budget exhausted ({budget} tokens)"));
                stopped.limit = Some(crate::wrap_up::Limit::TokenBudget);
                return self.stop(session, depth, emit, &mut stopped, status, turn - 1, usage, final_text);
            }
            if depth == 0 {
                emit(&Event::TurnStarted { turn });
            }
            self.prune_context(session, emit);
            // History from a resumed session, or kept across `/model`, may hold
            // images this model can't take: refuse, never strip them (ADR 0014).
            // Images tools returned (GRAFT-0181) are named in text instead for
            // such a model: the tool's own text already says what it returned.
            let mut messages = crate::context::view(&session.messages, &session.elided_outputs);
            // Review fix C2 (iteration 337): images that would make the API
            // reject the request (over 100, or over 2000 px past 20, or saved
            // before those checks) are named in text in it; history keeps them.
            if messages.iter().any(|m| m.has_images() || m.has_tool_images()) {
                let (fitted, named) = crate::image::fit_request(messages);
                messages = fitted;
                if named > 0 && !images_fitted_warned {
                    images_fitted_warned = true;
                    emit(&Event::Warning {
                        message: format!(
                            "{named} earlier image(s) are named in text instead of sent: the request would be \
                             over the API's image limits (`/compact` or `/clear` in chat drops them)"
                        ),
                    });
                }
            }
            let user_images = messages.iter().any(Message::has_images);
            let tool_images = messages.iter().any(Message::has_tool_images);
            if (user_images || tool_images)
                && let Some(reason) = user_images.then(|| self.images_refused(depth)).flatten().or_else(|| {
                    let total = crate::image::total_bytes(messages.iter().flat_map(|m| &m.content));
                    crate::image::check_total(total).err().map(|e| e.to_string())
                })
            {
                return self.finish(session, depth, emit, Status::Failed(reason), turn - 1, usage, final_text);
            }
            if tool_images && !self.backend(depth).0.accepts_images(self.backend(depth).1) {
                messages = crate::context::tool_images_as_text(messages);
            }
            let deferring = self.deferring(session, &specs, depth);
            let request = CompletionRequest {
                model: self.backend(depth).1.to_string(),
                system: system.clone(),
                messages,
                tools: {
                    let mut tools = if deferring {
                        let mut found = crate::deferred::used_in(&session.messages);
                        found.extend(state.found_tools.iter().cloned());
                        crate::deferred::visible(&specs, &found)
                    } else {
                        specs.clone()
                    };
                    // Listed once there is an archive to search (GRAFT-0169).
                    if self.recall_listed(session, depth) {
                        tools.push(crate::archive::spec());
                    }
                    // GRAFT-0199: `tool_search` and `recall` too only when offered.
                    tools.retain(|t| self.offered(&t.name, depth));
                    tools
                },
                max_tokens,
                // Keeps this session on one provider prompt cache (GRAFT-0146).
                session_id: Some(session.id.clone()),
            };
            // GRAFT-0224 (SPEC-0006 AC440): warn once when the system prompt
            // and tool definitions alone fill half the known window.
            if depth == 0
                && !fixed_part_warned
                && let Some(window) = self.config.context_window
            {
                let fixed = crate::context::fixed_tokens(&request.system, &request.tools) as u64;
                if fixed.saturating_mul(100) >= window.saturating_mul(crate::context::FIXED_PART_WARN_SHARE) {
                    fixed_part_warned = true;
                    emit(&Event::Warning {
                        message: format!(
                            "the system prompt and tool definitions alone are ~{fixed} tokens, {}% of the \
                             {window}-token context window, and compacting can't shrink them; largest parts: {}. \
                             Fewer or deferred MCP tools (`defer_mcp_tools = true`), shorter instruction files or a \
                             larger window leave room for the work",
                            fixed * 100 / window.max(1),
                            crate::context::describe_parts(&crate::context::fixed_parts(
                                &request.system,
                                &request.tools
                            ))
                        ),
                    });
                }
            }
            let sent_at = std::time::Instant::now();
            let completion = if self.config.stream {
                // Both closures need `emit`; route retries through a cell (ADR 0007).
                let emit_cell = std::cell::RefCell::new(&mut *emit);
                // Streamed text is masked too, holding back a possibly split secret (GRAFT-0145).
                let masker = std::cell::RefCell::new(self.config.secrets.stream());
                // A restarted answer (a retry, or a fallback model taking over)
                // starts afresh: what the masker held of the failed attempt was
                // never shown and is not merged into the new one (SPEC-0001 AC122).
                self.config.stream_restart.store(false, Ordering::Relaxed);
                let result = stream_with_retries(
                    self.backend(depth).0,
                    &request,
                    &self.config.retry,
                    &|d| (self.sleep)(d),
                    &self.config.cancel,
                    &mut |attempt, wait, err| {
                        masker.borrow_mut().discard();
                        (emit_cell.borrow_mut())(&Event::Retrying {
                            attempt,
                            wait_ms: wait.as_millis() as u64,
                            message: err.to_string(),
                        })
                    },
                    &mut |text| {
                        if self.config.stream_restart.swap(false, Ordering::Relaxed) {
                            masker.borrow_mut().discard();
                        }
                        let text = masker.borrow_mut().push(text);
                        if !text.is_empty() {
                            (emit_cell.borrow_mut())(&Event::TextDelta { text })
                        }
                    },
                );
                if self.config.stream_restart.swap(false, Ordering::Relaxed) {
                    masker.borrow_mut().discard();
                }
                let rest = masker.borrow_mut().finish();
                if !rest.is_empty() {
                    (emit_cell.borrow_mut())(&Event::TextDelta { text: rest });
                }
                result
            } else {
                complete_with_retries(
                    self.backend(depth).0,
                    &request,
                    &self.config.retry,
                    &|d| (self.sleep)(d),
                    &self.config.cancel,
                    &mut |attempt, wait, err| {
                        emit(&Event::Retrying { attempt, wait_ms: wait.as_millis() as u64, message: err.to_string() })
                    },
                )
            };
            let mut completion = match completion {
                Ok(c) => c,
                // Ctrl-C while the request was failing: the retries stopped, and
                // the run stops as interrupted, not failed (SPEC-0006 AC300).
                Err(_) if self.config.cancelled() => {
                    return self.interrupted(session, depth, emit, &mut checklist_answer, turn - 1, usage, final_text);
                }
                // GRAFT-0138 review fix: the raised limit may be more than the model
                // allows ("max_tokens too large"). Go back to the configured limit,
                // once; the raise never ends a run on its own.
                Err(e) if e.kind == oxgraft_seams::ErrorKind::BadRequest && max_tokens != self.config.max_tokens => {
                    max_tokens = self.config.max_tokens;
                    emit(&Event::Warning {
                        message: format!(
                            "the raised output limit was rejected ({e}); retrying with max_tokens {max_tokens}"
                        ),
                    });
                    turn -= 1;
                    continue;
                }
                // GRAFT-0131 (after pi, OpenCode, Qwen Code): the provider says the request
                // is larger than the window, which the configured size can't always
                // predict. Compact and try again, once per run.
                Err(e)
                    if crate::context::is_context_overflow(
                        &e,
                        crate::context::near_window(&request, self.config.context_window),
                    ) && !overflow_retried =>
                {
                    overflow_retried = true;
                    // GRAFT-0224 (SPEC-0006 AC438): with no model reply yet there
                    // is nothing to summarise (a compaction keeps the task as
                    // written), so a summary request would be paid for in vain.
                    // Fail at once, naming what is large.
                    if crate::context::nothing_to_compact(&session.messages) {
                        let reason = format!("{e}; {}", crate::context::nothing_to_compact_reason(&request));
                        return self.finish(session, depth, emit, Status::Failed(reason), turn, usage, final_text);
                    }
                    emit(&Event::Warning {
                        message: "the request is too large for the model's context window; compacting and retrying"
                            .into(),
                    });
                    if self.compact(session, task, &system, &specs, &mut usage, emit, depth, "overflow") {
                        stale.forget();
                        // Review fix 384: the wrap-up estimate is the compacted request's.
                        last_context = crate::wrap_up::after_compaction(
                            last_context,
                            &system,
                            &request.tools,
                            &session.messages,
                            &session.elided_outputs,
                        );
                        sent = session.messages.len();
                        turn -= 1;
                        continue;
                    }
                    // Ctrl-C during the compaction: interrupted, not failed
                    // (review fix, SPEC-0006 AC322, with AC300).
                    if self.config.cancelled() {
                        return self.interrupted(
                            session,
                            depth,
                            emit,
                            &mut checklist_answer,
                            turn - 1,
                            usage,
                            final_text,
                        );
                    }
                    let mut reason = format!("{e} (and compacting the context failed)");
                    // GRAFT-0224 (SPEC-0006 AC439): name the part compaction can't shrink.
                    if let Some(fixed) = crate::context::fixed_part_reason(&request) {
                        reason = format!("{reason}; {fixed}");
                    }
                    return self.finish(session, depth, emit, Status::Failed(reason), turn, usage, final_text);
                }
                Err(e) => {
                    let mut reason = e.to_string();
                    // GRAFT-0224 (SPEC-0006 AC439): an overflow after the one
                    // compaction, where the fixed part is most of the request.
                    if crate::context::is_context_overflow(
                        &e,
                        crate::context::near_window(&request, self.config.context_window),
                    ) && let Some(fixed) = crate::context::fixed_part_reason(&request)
                    {
                        reason = format!("{reason}; {fixed}");
                    }
                    return self.finish(session, depth, emit, Status::Failed(reason), turn, usage, final_text);
                }
            };
            usage.add(completion.usage);
            session.add_usage(self.backend(depth).1, completion.usage);
            if depth == 0 {
                session.context_tokens = completion.usage.input_tokens + completion.usage.output_tokens;
                // GRAFT-0188: name the cause when the prompt cache went cold.
                let provider = self.backend(depth).0.id();
                if let Some(miss) = crate::cache_watch::observe(session, provider, &request, sent_at, completion.usage)
                {
                    emit(&miss);
                }
            }
            last_context = completion.usage.input_tokens + completion.usage.output_tokens;
            if wrap_up {
                last_tools.clone_from(&request.tools);
            }

            // Re-query malformed tool calls (GRAFT-0044, after SWE-agent's format-error
            // requery): the bad attempt and its error stay out of the history, so later
            // turns don't learn from it. If the corrected reply carries provider-signed
            // blocks (thinking), they were produced after the bad attempt, so the whole
            // trail is kept instead: history stays truthful and append-only.
            let mut trail: Vec<Message> = Vec::new();
            let mut requeries = 0;
            while requeries < MAX_REQUERIES && completion.stop != StopReason::MaxTokens {
                let bad = Message::assistant(completion.content.clone());
                let mut checked = specs.clone();
                if deferring {
                    checked.push(crate::deferred::search_spec(0));
                }
                if self.recall_listed(session, depth) {
                    checked.push(crate::archive::spec());
                }
                checked.retain(|t| self.offered(&t.name, depth));
                let eager_mcp = depth == 0 && self.config.defer_mcp_tools && !deferring;
                let errors = malformed_calls(&bad, &checked, eager_mcp, self.config.argument_repair);
                if errors.is_empty() {
                    break;
                }
                requeries += 1;
                emit(&Event::Warning {
                    message: format!("malformed tool call ({}); asking the model again", errors[0].1),
                });
                let results: Vec<Block> = bad
                    .tool_uses()
                    .into_iter()
                    .map(|(id, _, _)| {
                        let why = errors.iter().find(|(e, _)| e == id).map_or(
                            "Not executed: another call in this reply was malformed. Send all calls again.".to_string(),
                            |(_, w)| format!("Not executed: {w}. Send a corrected call."),
                        );
                        Block::tool_result(id, why, true)
                    })
                    .collect();
                trail.push(bad);
                trail.push(Message { role: Role::User, content: results });
                let mut messages = request.messages.clone();
                messages.extend(trail.iter().cloned());
                let retry = CompletionRequest { messages, ..request.clone() };
                match complete_with_retries(
                    self.backend(depth).0,
                    &retry,
                    &self.config.retry,
                    &|d| (self.sleep)(d),
                    &self.config.cancel,
                    &mut |_, _, _| {},
                ) {
                    Ok(c) => {
                        usage.add(c.usage);
                        session.add_usage(self.backend(depth).1, c.usage);
                        completion = c;
                    }
                    Err(_) => {
                        // Keep the last malformed reply; its calls fail normally below.
                        trail.truncate(trail.len() - 2);
                        break;
                    }
                }
            }
            if completion.content.iter().any(|b| matches!(b, Block::Opaque { .. })) {
                session.messages.append(&mut trail);
            }

            let assistant = Message::assistant(completion.content);
            // Shown and returned masked; the history keeps the reply as sent (GRAFT-0145).
            let text = self.config.secrets.mask(&assistant.text());
            if !text.trim().is_empty() {
                final_text = text.clone();
                emit(&Event::Message { role: EventRole::Assistant, text });
            }
            // GRAFT-0044 (AC95): optional nulls the schema rejects are dropped from what
            // the tool receives (and the `tool_call` event shows); the history keeps the
            // call as the model sent it. GRAFT-0204 (AC162): with `argument_repair`
            // the same holds for repaired arguments; `repairs` keeps the notes by call id.
            let mut repairs: HashMap<String, Vec<String>> = HashMap::new();
            let calls: Vec<(String, String, Value)> = assistant
                .tool_uses()
                .into_iter()
                .map(|(i, n, v)| {
                    let repaired = specs
                        .iter()
                        .find(|s| s.name == n)
                        .and_then(|s| crate::tool_input::preflight(n, v, &s.input_schema, self.config.argument_repair));
                    let input = match repaired {
                        Some((input, notes)) => {
                            if !notes.is_empty() {
                                repairs.insert(i.to_string(), notes);
                            }
                            input
                        }
                        None => v.clone(),
                    };
                    (i.to_string(), n.to_string(), input)
                })
                .collect();
            session.messages.push(assistant);
            // A refused reply's tool calls never run, but every call in the
            // history gets its result, so the saved session stays valid for
            // the next request or a resume (SPEC-0001 AC142).
            if completion.stop == StopReason::Refusal && !calls.is_empty() {
                let results = calls.iter().map(|(id, _, _)| Block::tool_result(id, REFUSED, true)).collect();
                session.messages.push(Message { role: Role::User, content: results });
            }
            sent = session.messages.len();
            self.save(session, emit);

            if completion.stop == StopReason::Refusal {
                return self.finish(
                    session,
                    depth,
                    emit,
                    Status::Stopped("the model refused".into()),
                    turn,
                    usage,
                    final_text,
                );
            }

            if calls.is_empty() {
                // Ctrl-C while the reply arrived (SPEC-0006 AC302): nothing more is
                // asked of the model and nothing it would never see is appended. A
                // reply cut off at max_tokens, or with no text, is no answer: the
                // run stops interrupted. A complete answer stands as with the
                // pre-finish checklist (SPEC-0003 AC91), unless a check that must
                // pass first (output schema, `--until`, rubric) can't be run.
                let interrupted = self.config.cancelled();
                if interrupted
                    && (completion.stop == StopReason::MaxTokens
                        || session.messages.last().is_some_and(|m| m.text().trim().is_empty()))
                {
                    return self.interrupted(session, depth, emit, &mut checklist_answer, turn, usage, final_text);
                }
                // Reasoning used the whole output budget and nothing visible came out
                // (GRAFT-0138, after goose): continuing at the same limit hits the same
                // wall, so raise the limit once (doubled, at most 64k tokens).
                if completion.stop == StopReason::MaxTokens
                    && !raised_budget
                    && session.messages.last().is_some_and(|m| m.text().trim().is_empty())
                {
                    raised_budget = true;
                    max_tokens = max_tokens.saturating_mul(2).min(MAX_RAISED_TOKENS).max(max_tokens);
                    emit(&Event::Warning {
                        message: format!(
                            "the model used its whole output budget before answering; retrying with max_tokens {max_tokens}"
                        ),
                    });
                    session.messages.push(Message::user(
                        "Your previous reply used the whole output limit before any answer. Think more briefly and answer.",
                    ));
                    continue;
                }
                if completion.stop == StopReason::MaxTokens && continuations < MAX_CONTINUATIONS {
                    continuations += 1;
                    emit(&Event::Warning { message: "output hit max_tokens; asking the model to continue".into() });
                    session.messages.push(Message::user(
                        "Your reply was cut off by the output limit. Continue exactly where you stopped.",
                    ));
                    continue;
                }
                // A reply with no text and no tool calls (only thinking, or nothing) is
                // not an answer: ask once more instead of ending silently (GRAFT-0090,
                // after goose 1.61's recovery from thinking-only turns).
                if session.messages.last().is_some_and(|m| m.text().trim().is_empty())
                    && completion.stop != StopReason::Refusal
                    && continuations < MAX_CONTINUATIONS
                {
                    continuations += 1;
                    emit(&Event::Warning {
                        message: "the model replied without text or tool calls; asking it to continue".into(),
                    });
                    session.messages.push(Message::user(
                        "Your last reply had no visible text and no tool calls. Continue the task: call a tool, or give your final answer.",
                    ));
                    continue;
                }
                // Unfinished plan (GRAFT-0059, after OpenCode's and Claude Code's todo
                // reminders): once per run, point out items not marked done.
                let open: Vec<&str> =
                    state.todo.iter().filter(|(_, st)| st != "done").map(|(t, _)| t.as_str()).collect();
                let last_turn = turn == self.config.max_turns;
                if !open.is_empty() && !state.todo_reminded && self.config.todo_reminder && !last_turn && !interrupted {
                    state.todo_reminded = true;
                    emit(&Event::Warning {
                        message: format!("{} todo item(s) not done; reminding the model", open.len()),
                    });
                    session.messages.push(Message::user(format!(
                        "[Your todo list still has {} item(s) not marked done: {}. Finish them, or update the list \
                         (mark them done, or remove ones that no longer apply) and say why, then finish.]",
                        open.len(),
                        open.join("; ")
                    )));
                    self.save(session, emit);
                    continue;
                }
                // Pre-finish checklist (GRAFT-0179, after SWE-agent's review on
                // submit): once per user turn, when this run changed files, ask the
                // model to check its work before "done" is accepted. It comes before
                // the schema, `--until`, rubric and stop-hook checks, so those judge
                // the reviewed work; the answer after it is not sent the list again.
                // Only with room to act on it and answer (AC90), never after
                // Ctrl-C, and only while the token budget still covers the next
                // request, which sends at least this context again (AC91).
                let used = usage.input_tokens + usage.output_tokens;
                let context = completion.usage.input_tokens + completion.usage.output_tokens;
                if let Some(checklist) = &self.config.finish_checklist
                    && depth == 0
                    && run_changed
                    && !checklist_sent
                    && !self.config.plan_mode
                    && self.config.max_turns.saturating_sub(turn) >= crate::finish_checklist::MIN_TURNS_LEFT
                    && !self.config.cancelled()
                    && state.budget.is_none_or(|budget| used.saturating_add(context) <= budget)
                {
                    checklist_sent = true;
                    // The earlier answer can stand only if no later finish check
                    // would have judged it (AC92).
                    let later_checks = self.config.output_schema.is_some()
                        || self.config.finish_check.is_some()
                        || self.config.rubric.is_some()
                        || self.config.hooks.iter().any(|h| h.event == HookEvent::Stop);
                    checklist_answer = (!later_checks).then(|| final_text.clone());
                    emit(&Event::FinishChecklist { source: checklist.source().into() });
                    session.messages.push(Message::user(checklist.message(&checks)));
                    self.save(session, emit);
                    continue;
                }
                // Structured output (GRAFT-0101, after Codex's `exec --output-schema`):
                // the final answer must be a JSON object matching the schema.
                if let Some(schema) = &self.config.output_schema
                    && depth == 0
                {
                    let problems = crate::schema::check_answer(&final_text, schema);
                    if !problems.is_empty() && (last_turn || interrupted || schema_failures >= MAX_FINISH_ROUNDS) {
                        // Never report success with output a script can't use (review fix).
                        let reason = format!("final answer doesn't match the output schema: {}", problems.join("; "));
                        return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
                    }
                    if !problems.is_empty() {
                        schema_failures += 1;
                        emit(&Event::Warning {
                            message: "final answer doesn't match the output schema; asking again".into(),
                        });
                        session.messages.push(Message::user(format!(
                            "[Your final answer must be only a JSON object matching the schema. Problems: {}]",
                            problems.join("; ")
                        )));
                        self.save(session, emit);
                        continue;
                    }
                }
                // Finish check (GRAFT-0054, after Qwen Code's /goal verifier): "done" only
                // counts once an independent check passes; failures go back to the model.
                if let Some(check) = &self.config.finish_check
                    && depth == 0
                {
                    if interrupted {
                        return self.interrupted(session, depth, emit, &mut checklist_answer, turn, usage, final_text);
                    }
                    // GRAFT-0193, SPEC-0003 AC113.
                    if let Some(message) = crate::hooks::pipeline_warning(&self.config.shell, check) {
                        emit(&Event::Warning { message });
                    }
                    let (ok, out) = crate::hooks::run_check(
                        &self.config.shell,
                        check,
                        &self.config.workspace,
                        600,
                        crate::hooks::CheckKind::Check,
                        &self.config.cancel,
                    );
                    if !ok {
                        if finish_failures >= MAX_FINISH_ROUNDS || last_turn {
                            let reason = if last_turn {
                                format!("finish check `{check}` failed and no turns are left")
                            } else {
                                format!("finish check `{check}` still failing after {MAX_FINISH_ROUNDS} rounds")
                            };
                            return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
                        }
                        finish_failures += 1;
                        let out = without_nul(self.config.secrets.mask(&out));
                        emit(&Event::Warning { message: format!("finish check `{check}` failed; continuing") });
                        session.messages.push(Message::user(format!(
                            "[The task is not done: the check `{check}` failed. Fix the problems below, then finish \
                             again.]\n{out}"
                        )));
                        self.save(session, emit);
                        continue;
                    }
                }
                // Rubric grader (GRAFT-0163, after deepagents): see `crate::rubric`.
                if self.config.rubric.is_some() && depth == 0 {
                    if interrupted {
                        return self.interrupted(session, depth, emit, &mut checklist_answer, turn, usage, final_text);
                    }
                    self.checkpoint(session, &mut state, "rubric", None, emit);
                    rubric_rounds += 1;
                    let cp = state.checkpoints.as_ref();
                    match self.rubric_round(session, cp, task, &final_text, rubric_rounds, &mut usage, emit) {
                        crate::rubric::Round::Pass => {}
                        crate::rubric::Round::Error(reason) => {
                            return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
                        }
                        crate::rubric::Round::Fail(feedback) => {
                            if rubric_rounds > MAX_FINISH_ROUNDS || last_turn {
                                let reason = if last_turn {
                                    "rubric criteria failed and no turns are left".to_string()
                                } else {
                                    format!("rubric criteria still failing after {MAX_FINISH_ROUNDS} rounds")
                                };
                                return self.finish(
                                    session,
                                    depth,
                                    emit,
                                    Status::Stopped(reason),
                                    turn,
                                    usage,
                                    final_text,
                                );
                            }
                            session.messages.push(Message::user(feedback));
                            self.save(session, emit);
                            continue;
                        }
                    }
                }
                // stop hooks (GRAFT-0062): exit 2 sends feedback and the run goes on.
                if depth == 0 && stop_rounds < MAX_STOP_ROUNDS && !last_turn && !interrupted {
                    let mut feedback = Vec::new();
                    for hook in self.config.hooks.iter().filter(|h| h.event == HookEvent::Stop) {
                        match hook.run_in(
                            &self.hook_env(),
                            &self.config.shell,
                            &self.config.workspace,
                            HookEvent::Stop,
                            "",
                            &final_text,
                            None,
                            &self.config.cancel,
                        ) {
                            HookResult::Feedback(msg) => feedback.push(msg),
                            HookResult::Failed(msg) => emit(&Event::Warning { message: msg }),
                            HookResult::Ok | HookResult::Context(_) | HookResult::Ask(_) => {}
                        }
                    }
                    if !feedback.is_empty() {
                        stop_rounds += 1;
                        emit(&Event::Warning { message: "a stop hook asked the model to continue".into() });
                        session.messages.push(Message::user(format!(
                            "[A stop hook did not accept finishing yet:]\n{}",
                            feedback.join("\n")
                        )));
                        self.save(session, emit);
                        continue;
                    }
                }
                return self.finish(session, depth, emit, Status::Done, turn, usage, final_text);
            }

            let truncated = completion.stop == StopReason::MaxTokens;
            let may_change = calls.iter().any(|(_, name, _)| !READ_ONLY_TOOLS.contains(&name.as_str()));
            // The state just before the tools run, so the `turn N` interval
            // holds only what happened while they ran: what the user changed
            // while the model was thinking stays the user's for an agent-only
            // restore (review fix, SPEC-0004 AC60). Taken only for a turn that
            // gets a `turn N` checkpoint; recorded only if something changed.
            if may_change {
                self.checkpoint(session, &mut state, &format!("pre-turn {turn}"), None, emit);
            }
            // Whether a call that can change any path ran (SPEC-0004 AC60).
            let mut any_path = false;
            let tool_hooks = self
                .config
                .hooks
                .iter()
                .any(|h| matches!(h.event, crate::hooks::HookEvent::PreTool | crate::hooks::HookEvent::PostTool));
            let mut results = Vec::with_capacity(calls.len());
            let auto_check = self.config.verify_command.is_some() && verify_failures < MAX_VERIFY_ROUNDS;
            // The model acted on the checklist: any call, even a check that
            // only reads or fails, may have shown the earlier answer wrong, so
            // it no longer stands if the run is stopped (review fix C1,
            // iteration 336; SPEC-0003 AC92, AC99). Calls in a parallel batch
            // count too (SPEC-0006 AC304).
            checklist_answer = None;
            state.spent = usage.input_tokens + usage.output_tokens;
            let mut index = 0;
            while index < calls.len() {
                // GRAFT-0173: a run of 2+ consecutive pure reads that need no prompt
                // runs concurrently; its events and results keep the call order.
                let end = if self.config.parallel_reads && !truncated {
                    let limit = calls.len().min(MAX_CALLS_PER_TURN);
                    (index..limit).find(|&i| !self.parallel_eligible(&state, &calls[i].1, &calls[i].2)).unwrap_or(limit)
                } else {
                    index
                };
                if end >= index + 2 {
                    // Reads change no files, so `changed_files` stays as it is.
                    let covered = auto_check && changed_files;
                    let batch = &calls[index..end];
                    any_path |= tool_hooks;
                    for ((id, name, _), (events, mut output, ran)) in
                        batch.iter().zip(self.run_batch(session, &mut state, batch, &mut gate, &checks, covered))
                    {
                        if let Some(notes) = repairs.get(id) {
                            emit(&Event::ToolInputRepaired {
                                id: id.clone(),
                                tool: name.clone(),
                                repairs: notes.clone(),
                            });
                            output.content.insert_str(0, &crate::tool_input::repair_note(notes));
                        }
                        for event in &events {
                            emit(event);
                        }
                        let output =
                            ToolOutput { content: without_nul(self.config.secrets.mask(&output.content)), ..output };
                        let output = self.admit_tool_images(session, &results, output, depth);
                        emit(&Event::ToolResult {
                            id: id.clone(),
                            ok: !output.is_error,
                            output: output.content.clone(),
                            error_kind: output.error_kind.map(|k| k.as_str().to_string()),
                        });
                        // Calls the harness refused are not the model's mistakes (SPEC-0006 AC303).
                        if ran {
                            consecutive_errors = if output.is_error { consecutive_errors + 1 } else { 0 };
                        }
                        // GRAFT-0192: concurrent calls are pure reads, never changes.
                        stale.record(name, &output.content, &output.images, output.is_error, false);
                        results.push(Block::ToolResult {
                            tool_use_id: id.clone(),
                            content: output.content,
                            is_error: output.is_error,
                            images: output.images,
                        });
                    }
                    index = end;
                    continue;
                }
                let (id, name, input) = calls[index].clone();
                index += 1;
                let index = index - 1;
                // GRAFT-0162: changes the automatic check will verify after this turn pass the gate.
                let kind = self.gate_kind(&name, &input, &checks);
                let covered = auto_check && (changed_files || matches!(name.as_str(), "edit" | "write"));
                let repaired = repairs.get(&id);
                if let Some(notes) = repaired {
                    emit(&Event::ToolInputRepaired { id: id.clone(), tool: name.clone(), repairs: notes.clone() });
                }
                emit(&Event::ToolCall { id: id.clone(), tool: name.clone(), input: input.clone() });
                if name == "todo"
                    && let Some(items) = input["items"].as_array()
                {
                    state.todo = items
                        .iter()
                        .map(|i| {
                            let text = i["text"].as_str().unwrap_or("").to_string();
                            (text, i["status"].as_str().unwrap_or("pending").to_string())
                        })
                        .collect();
                }
                // Harness refusals (the per-turn cap, Ctrl-C, a cut-off reply,
                // the verify gate) are not the model's failing calls: they leave
                // the consecutive-mistake breaker as it is (SPEC-0006 AC303).
                let mut ran = false;
                let output = if index >= MAX_CALLS_PER_TURN {
                    ToolOutput::error(format!(
                        "Not executed: at most {MAX_CALLS_PER_TURN} tool calls run per turn. Repeat the remaining calls in your next turn."
                    ))
                } else if self.config.cancelled() {
                    ToolOutput::error(INTERRUPTED)
                } else if truncated {
                    ToolOutput::error(
                        "Not executed: your response hit the output token limit, so this tool call may be incomplete. \
                         Retry with a smaller step (e.g. several smaller edits instead of one large write).",
                    )
                } else if let Some(why) = gate.refusal(kind, covered) {
                    ToolOutput::error(why)
                } else {
                    ran = true;
                    any_path |= tool_hooks
                        || !matches!(name.as_str(), "edit" | "write") && !READ_ONLY_TOOLS.contains(&name.as_str());
                    let output = self.execute(session, &mut state, &id, &name, &input, emit);
                    gate.record(kind, output.is_error, &output.content);
                    run_changed |= kind == crate::verify_gate::Kind::Mutation && !output.is_error;
                    output
                };
                // GRAFT-0204 (AC162): the model sees what was repaired, whatever the outcome.
                let mut output = output;
                if let Some(notes) = repaired {
                    output.content.insert_str(0, &crate::tool_input::repair_note(notes));
                }
                // Known secret values never enter the history or the event stream (GRAFT-0145).
                let output = ToolOutput { content: without_nul(self.config.secrets.mask(&output.content)), ..output };
                let output = self.admit_tool_images(session, &results, output, depth);
                emit(&Event::ToolResult {
                    id: id.clone(),
                    ok: !output.is_error,
                    output: output.content.clone(),
                    error_kind: output.error_kind.map(|k| k.as_str().to_string()),
                });
                if matches!(name.as_str(), "edit" | "write") && !output.is_error {
                    changed_files = true;
                }
                if ran {
                    consecutive_errors = if output.is_error { consecutive_errors + 1 } else { 0 };
                }
                // GRAFT-0192: judged by what the model sees; a change starts over.
                let changed = matches!(kind, crate::verify_gate::Kind::Mutation | crate::verify_gate::Kind::External);
                stale.record(&name, &output.content, &output.images, output.is_error, changed);
                results.push(Block::ToolResult {
                    tool_use_id: id,
                    content: output.content,
                    is_error: output.is_error,
                    images: output.images,
                });
            }
            // What this turn's subagents spent is the run's too (SPEC-0006 AC305).
            usage.add(std::mem::take(&mut state.sub_usage));
            // Ctrl-C during this turn's calls (SPEC-0006 AC301): the results are
            // kept and saved, but no automatic check runs, no nudge is added and
            // nothing is compacted; the run stops interrupted.
            let interrupted = self.config.cancelled();
            // Automatic verification after edits (GRAFT-0039, Aider's lint/test-and-fix loop).
            if changed_files
                && !interrupted
                && let Some(command) = &self.config.verify_command
                && verify_failures < MAX_VERIFY_ROUNDS
            {
                // GRAFT-0193, SPEC-0003 AC113.
                if let Some(message) = crate::hooks::pipeline_warning(&self.config.shell, command) {
                    emit(&Event::Warning { message });
                }
                let (ok, out) = crate::hooks::run_check(
                    &self.config.shell,
                    command,
                    &self.config.workspace,
                    300,
                    crate::hooks::CheckKind::Check,
                    &self.config.cancel,
                );
                gate.verified();
                any_path = true; // the verify command may change files (a formatter, say)
                if ok {
                    verify_failures = 0;
                } else {
                    verify_failures += 1;
                    emit(&Event::Warning { message: format!("verify command `{command}` failed") });
                    let out = without_nul(self.config.secrets.mask(&out));
                    results.push(Block::text(format!(
                        "[Automatic check `{command}` failed after your changes. Fix the problems below.]\n{out}"
                    )));
                }
            }
            changed_files = false;
            // Verify gate (GRAFT-0162, after VT Code's anti-blind-editing).
            if !interrupted && let Some(nudge) = gate.nudge() {
                emit(&Event::Warning { message: "unverified file changes; asking the model to run checks".into() });
                results.push(Block::text(nudge));
            }
            // Consecutive-mistake breaker (GRAFT-0041, after Cline's mistake tracker):
            // nudge at 6 failed tool calls in a row, stop at 12.
            if consecutive_errors == MISTAKE_NUDGE && !interrupted {
                results.push(Block::text(format!(
                    "[{MISTAKE_NUDGE} tool calls in a row have failed. Stop and reconsider: re-read the relevant files, \
                     check your assumptions, and try a different approach.]"
                )));
            }
            // Stale-results guard (GRAFT-0192, after DeepCode): warn, then stop a
            // later turn, when results keep repeating ones already seen.
            let verdict = if interrupted { crate::stale_results::Verdict::Fine } else { stale.end_turn() };
            let stale_stop = match verdict {
                crate::stale_results::Verdict::Fine => None,
                crate::stale_results::Verdict::Warn(note) => {
                    emit(&Event::Warning {
                        message: "tool results keep repeating; asking the model to change approach".into(),
                    });
                    results.push(Block::text(note));
                    None
                }
                crate::stale_results::Verdict::Stop(reason) => Some(reason),
            };
            // What happened between calls, e.g. a background command exited (GRAFT-0142).
            if depth == 0 {
                results.extend(self.tools.iter().flat_map(|t| t.notices()).map(Block::text));
            }
            // Turn meter (GRAFT-0197): last, after the results and notes of
            // this turn, in the new message only (append-only, AC140).
            if self.config.turn_meter && depth == 0 {
                let reading = crate::turn_meter::Reading {
                    turn,
                    max_turns: self.config.max_turns,
                    context: completion.usage.input_tokens + completion.usage.output_tokens,
                    window: self.config.context_window,
                    usage,
                    budget: state.budget,
                    price: self.config.price,
                    elapsed: run_started.elapsed(),
                };
                results.push(Block::text(reading.line()));
            }
            let stop = consecutive_errors >= MISTAKE_STOP;
            session.messages.push(Message { role: Role::User, content: results });
            if may_change {
                let touched =
                    crate::session::Touched { paths: self.changed_paths(&calls, &session.messages), any: any_path };
                self.checkpoint(session, &mut state, &format!("turn {turn}"), Some(touched), emit);
            }
            self.save(session, emit);
            if interrupted {
                return self.interrupted(session, depth, emit, &mut checklist_answer, turn, usage, final_text);
            }
            if stop {
                let reason = format!("{MISTAKE_STOP} consecutive tool errors");
                return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
            }
            if let Some(reason) = stale_stop {
                return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
            }

            let context_used = completion.usage.input_tokens + completion.usage.output_tokens;
            // Judged against the tools this turn sent, which grow during a run
            // (deferred tools found, `recall` after a compaction; review fix 278).
            let compact_at = self.effective_compact_at(&system, &request.tools, depth, &mut compact_at_warned, emit);
            if let Some(window) = self.config.context_window
                && context_used > compact_at.map_or(window * 8 / 10, |cap| cap.min(window * 8 / 10))
            {
                // Compaction thrash breaker (GRAFT-0119, after Claude Code): a context that
                // is still full right after compacting, or compaction failing twice in a
                // row, would cost a model call every turn for nothing.
                if self.compact(session, task, &system, &specs, &mut usage, emit, depth, "threshold") {
                    stale.forget();
                    // Review fix 384: the wrap-up estimate is the compacted request's.
                    last_context = crate::wrap_up::after_compaction(
                        last_context,
                        &system,
                        &request.tools,
                        &session.messages,
                        &session.elided_outputs,
                    );
                    sent = session.messages.len();
                    failed_compactions = 0;
                    back_to_back = if last_compaction == Some(turn - 1) { back_to_back + 1 } else { 0 };
                    last_compaction = Some(turn);
                } else {
                    failed_compactions += 1;
                }
                if failed_compactions >= 2 || back_to_back >= 2 {
                    let reason = self.context_diagnosis(session, &system, window, failed_compactions >= 2);
                    return self.finish(session, depth, emit, Status::Stopped(reason), turn, usage, final_text);
                }
            }
        }
        let turns = self.config.max_turns;
        let status = Status::Stopped(format!("reached max turns ({turns})"));
        let mut stopped = Stopped {
            checklist_answer: &mut checklist_answer,
            limit: Some(crate::wrap_up::Limit::MaxTurns),
            last_context: crate::wrap_up::next_context(
                last_context,
                &session.messages[sent.min(session.messages.len())..],
                &session.elided_outputs,
            ),
            max_tokens,
            tools: &last_tools,
            system: &system,
            wrap_up,
        };
        self.stop(session, depth, emit, &mut stopped, status, turns, usage, final_text)
    }

    /// End a run stopped by Ctrl-C mid-turn: the pre-finish checklist rule
    /// (AC92) applies as at the start of a turn; no wrap-up is asked for.
    #[allow(clippy::too_many_arguments)]
    fn interrupted(
        &self,
        session: &mut Session,
        depth: u32,
        emit: &mut dyn FnMut(&Event),
        checklist_answer: &mut Option<String>,
        turns: u32,
        usage: Usage,
        final_text: String,
    ) -> Outcome {
        let mut stopped = Stopped {
            checklist_answer,
            limit: None,
            last_context: 0,
            max_tokens: self.config.max_tokens,
            tools: &[],
            system: "",
            wrap_up: false,
        };
        let status = Status::Stopped("interrupted by the user".into());
        self.stop(session, depth, emit, &mut stopped, status, turns, usage, final_text)
    }

    /// End a run stopped by Ctrl-C, the token budget or the turn limit. If the
    /// pre-finish checklist was the last thing sent and the model made no tool
    /// call since (AC99), the answer it was sent after stands: the run is done
    /// with that answer, and a warning says the checklist was not acted on
    /// (SPEC-0003 AC92). The checklist message stays in the history.
    ///
    /// Otherwise, with `wrap_up_on_limit` on and a limit (not Ctrl-C) the
    /// reason, the model is asked once for a wrap-up answer, which becomes
    /// the final text; the status stays stopped (GRAFT-0191, AC120-AC126).
    #[allow(clippy::too_many_arguments)]
    fn stop(
        &self,
        session: &mut Session,
        depth: u32,
        emit: &mut dyn FnMut(&Event),
        stopped: &mut Stopped<'_>,
        status: Status,
        turns: u32,
        mut usage: Usage,
        mut final_text: String,
    ) -> Outcome {
        if let (Status::Stopped(reason), Some(answer)) = (&status, stopped.checklist_answer.take()) {
            emit(&Event::Warning {
                message: format!(
                    "{reason} before the model acted on the pre-finish checklist; it made no tool call since its \
                     earlier answer, which stands"
                ),
            });
            return self.finish(session, depth, emit, Status::Done, turns, usage, answer);
        }
        if let (Status::Stopped(reason), Some(limit)) = (&status, stopped.limit)
            && stopped.wrap_up
            && let Some(text) = self.wrap_up(session, emit, stopped, limit, reason, &mut usage)
        {
            final_text = text;
        }
        self.finish(session, depth, emit, status, turns, usage, final_text)
    }

    /// Ask for the wrap-up answer (GRAFT-0191). Only at the top level, never
    /// after Ctrl-C, after at least one request this run, and only while the
    /// budget covers one more request (AC122, AC123). The request offers the
    /// tools the last turn offered (providers reject a history holding tool
    /// calls when no tools are defined, and the prompt cache prefix stays the
    /// same), but no call in the reply runs: a reply that calls a tool, fails
    /// or is blank is no wrap-up, a warning says so, and nothing is added to the
    /// history (AC124). A wrap-up adds its instruction and the reply to the
    /// history (append-only) and is shown as the final assistant message,
    /// after a `wrap_up` event (AC125).
    fn wrap_up(
        &self,
        session: &mut Session,
        emit: &mut dyn FnMut(&Event),
        stopped: &Stopped<'_>,
        limit: crate::wrap_up::Limit,
        reason: &str,
        usage: &mut Usage,
    ) -> Option<String> {
        if self.config.cancelled() || stopped.last_context == 0 {
            return None;
        }
        let used = usage.input_tokens + usage.output_tokens;
        if !crate::wrap_up::fits(self.config.max_session_tokens, used, stopped.last_context) {
            emit(&Event::Warning {
                message: format!("no wrap-up answer: the token budget can't cover another request ({reason})"),
            });
            return None;
        }
        emit(&Event::WrapUp { limit: limit.as_str().into() });
        let (provider, model) = self.backend(0);
        let instruction = Message::user(crate::wrap_up::message(reason));
        let mut messages = crate::context::view(&session.messages, &session.elided_outputs);
        if messages.iter().any(|m| m.has_images() || m.has_tool_images()) {
            messages = crate::image::fit_request(messages).0;
        }
        if messages.iter().any(Message::has_tool_images) && !provider.accepts_images(model) {
            messages = crate::context::tool_images_as_text(messages);
        }
        messages.push(instruction.clone());
        let request = CompletionRequest {
            model: model.to_string(),
            system: stopped.system.to_string(),
            messages,
            tools: stopped.tools.to_vec(),
            // The limit the turns use now: raised after a cut-off reply (review fix 378, AC128).
            max_tokens: stopped.max_tokens,
            // Same prefix as the turn requests, so the same cache key (GRAFT-0146).
            session_id: Some(session.id.clone()),
        };
        let completion = complete_with_retries(
            provider,
            &request,
            &self.config.retry,
            &|d| (self.sleep)(d),
            &self.config.cancel,
            &mut |attempt, wait, err| {
                emit(&Event::Retrying { attempt, wait_ms: wait.as_millis() as u64, message: err.to_string() })
            },
        );
        let why = match completion {
            Err(e) => e.to_string(),
            Ok(completion) => {
                usage.add(completion.usage);
                session.add_usage(model, completion.usage);
                session.context_tokens = completion.usage.input_tokens + completion.usage.output_tokens;
                let reply = Message::assistant(completion.content);
                let text = self.config.secrets.mask(&reply.text());
                if completion.stop == StopReason::ToolUse || !reply.tool_uses().is_empty() {
                    "the model called a tool (not run)".to_string()
                } else if text.trim().is_empty() {
                    "the reply was empty".to_string()
                } else {
                    session.messages.push(instruction);
                    session.messages.push(reply);
                    emit(&Event::Message { role: EventRole::Assistant, text: text.clone() });
                    return Some(text);
                }
            }
        };
        emit(&Event::Warning { message: format!("no wrap-up answer: {why}") });
        None
    }

    /// Take a checkpoint and record it if the workspace changed. A failing
    /// checkpoint never stops the session: each failure is reported, the next
    /// checkpoint is tried again (a stale git lock is cleared then, SPEC-0004
    /// AC72), and only [`CHECKPOINT_FAILURES_OFF`] failures in a row switch
    /// them off for the run (SPEC-0004 AC73, GRAFT-0210), or one that timed
    /// out (SPEC-0006 AC352).
    ///
    /// The first checkpoint that works after a failure covers what happened
    /// since the last one that worked, some of it possibly while the model
    /// was thinking: it is recorded without the turn's tool list, so an
    /// agent-only restore treats every path it changed as a conflict rather
    /// than as only the agent's (fail closed, AC60).
    fn checkpoint(
        &self,
        session: &mut Session,
        state: &mut RunState,
        label: &str,
        touched: Option<crate::session::Touched>,
        emit: &mut dyn FnMut(&Event),
    ) {
        let Some(cp) = &state.checkpoints else { return };
        match cp.snapshot(&format!("{} {label}", session.id)) {
            Ok(commit) => {
                let failed = std::mem::take(&mut state.checkpoint_failures);
                let touched = if failed > 0 { None } else { touched };
                if session.checkpoints.last().is_none_or(|c| c.commit != commit) {
                    session.checkpoints.push(crate::session::CheckpointRecord { label: label.into(), commit, touched });
                }
                if std::mem::take(&mut state.run_start_pending) {
                    session.run_start = session.checkpoints.len().checked_sub(1);
                }
                if failed > 0 {
                    emit(&Event::Warning {
                        message: format!(
                            "checkpoints working again: `{label}` was saved after {failed} failed checkpoint(s)"
                        ),
                    });
                }
            }
            Err(e) => {
                state.checkpoint_failures += 1;
                let n = state.checkpoint_failures;
                let timed_out = cp.snapshot_timed_out();
                if checkpoints_off(n, timed_out) {
                    let message = if timed_out {
                        format!("checkpoints off for this run: `{label}` timed out, and would again: {e}")
                    } else {
                        format!("checkpoints off for this run after {n} failed checkpoints in a row: {e}")
                    };
                    emit(&Event::Warning { message });
                    state.checkpoints = None;
                } else {
                    emit(&Event::Warning {
                        message: format!(
                            "checkpoint `{label}` failed ({n} of {CHECKPOINT_FAILURES_OFF} in a row before \
                             checkpoints are switched off for this run; the next one is tried again): {e}"
                        ),
                    });
                }
            }
        }
    }

    /// Ask the context strategy which older tool results to send as stubs
    /// (ADR 0008, GRAFT-0111). Only acts once the request would pass
    /// [`crate::context::PRUNE_TRIGGER`] percent of the context window.
    fn prune_context(&self, session: &mut Session, emit: &mut dyn FnMut(&Event)) {
        let Some(window) = self.config.context_window else { return };
        let newly = crate::context::plan(&*self.toolkit.context, &session.messages, &session.elided_outputs, window);
        if newly.is_empty() {
            return;
        }
        let before = crate::context::view_tokens(&session.messages, &session.elided_outputs);
        session.elided_outputs.extend(newly.iter().cloned());
        let after = crate::context::view_tokens(&session.messages, &session.elided_outputs);
        emit(&Event::Warning {
            message: format!(
                "elided {} older tool outputs from the request (~{} → ~{} tokens); the history keeps them",
                newly.len(),
                before,
                after
            ),
        });
    }

    /// Why the context can't be kept under the window, naming the biggest parts.
    fn context_diagnosis(&self, session: &Session, system: &str, window: u64, failing: bool) -> String {
        let est = crate::context::estimate_tokens;
        let largest = session
            .messages
            .iter()
            .map(|m| m.content.iter().map(|b| est(&serde_json::to_string(b).unwrap_or_default())).sum::<usize>())
            .max()
            .unwrap_or(0);
        let what = if failing {
            "compaction failed twice in a row"
        } else {
            "the context is still full right after compacting"
        };
        format!(
            "{what}: the window is {window} tokens, the system prompt and instructions are ~{} tokens and the \
             largest message ~{largest}; shorten AGENTS.md or other instructions, or raise `context_window` if the \
             model allows it",
            est(system)
        )
    }

    /// Compact now, at the user's request (GRAFT-0076, after Claude Code's `/compact`).
    /// Returns false if there was nothing to compact or the summary failed.
    pub fn compact_session(&self, session: &mut Session, emit: &mut dyn FnMut(&Event)) -> bool {
        if session.messages.len() < 2 {
            return false;
        }
        // A resumed session may end with tool calls an interrupted run never
        // answered; the summary request must not carry them (review fix,
        // SPEC-0006 AC326).
        let repaired = session.repair();
        if repaired > 0 {
            emit(&Event::Warning {
                message: format!("closed {repaired} unanswered tool call(s) left by an interrupted run"),
            });
        }
        // The latest run's task, not the first one's (review fix, SPEC-0006
        // AC323); sessions saved without it use the latest user request.
        let task = session.latest_task.clone().unwrap_or_else(|| latest_request(&session.messages));
        let before = session.compactions;
        let mut usage = Usage::default();
        let tools = self.specs(0, None, false);
        // The prompt the turns used, pinned or not, so the cache still matches.
        let system = self.session_system_prompt(session, 0);
        self.compact(session, &task, &system, &tools, &mut usage, emit, 0, "manual");
        session.compactions > before
    }

    /// Context compaction (GRAFT-0023, after Pi, OpenCode and Claude Code): ask the model
    /// for a handover summary, archive the old messages, and continue from the summary.
    /// The history is never edited in place, so provider-specific blocks stay valid.
    ///
    /// GRAFT-0119: the summary request reuses the run's system prompt and tools so
    /// the provider's prompt cache still matches (after DeepSeek Harness); a summary
    /// cut off at `max_tokens` or made of tool calls is a failure (after OpenHands);
    /// if the summary request itself overflows, older tool output is stubbed and it
    /// is tried once more (after Qwen Code).
    ///
    /// ADR 0012 (GRAFT-0159, after Forge Code): a context strategy may offer a
    /// compaction made without a model call, used instead of the summary or when
    /// the summary fails. It replaces only the oldest messages; the rest are kept
    /// unchanged. Returns whether the history was replaced.
    #[allow(clippy::too_many_arguments)]
    fn compact(
        &self,
        session: &mut Session,
        task: &str,
        system: &str,
        tools: &[ToolSpec],
        usage: &mut Usage,
        emit: &mut dyn FnMut(&Event),
        depth: u32,
        reason: &str,
    ) -> bool {
        // GRAFT-0169: a compaction that can't be archived doesn't happen (fail
        // closed), checked before the summary is paid for.
        let archive = self.archives(session, depth).then(|| crate::archive::path(session));
        if let Some(path) = &archive
            && let Err(e) = crate::archive::writable(path)
        {
            emit(&Event::Warning {
                message: format!(
                    "context compaction skipped: could not write the archive {} ({e}); continuing with the full history",
                    path.display()
                ),
            });
            return false;
        }
        let context = &*self.toolkit.context;
        // GRAFT-0170: the notes block the session opened with, carried forward
        // verbatim (C2 review fix): re-reading the store here would show notes
        // saved or forgotten during this session before the next one.
        let notes = if depth == 0 && self.config.memory.is_some() { opening_notes(&session.messages) } else { None };
        let manual = reason == "manual";
        let tokens_before = crate::context::view_tokens(&session.messages, &session.elided_outputs) as u64;
        // GRAFT-0205: what the scratchpad still holds (names and sizes, capped).
        let scratch = session.scratchpad.as_deref().and_then(crate::scratchpad::manifest).unwrap_or_default();
        let model_free = |session: &Session, emit: &mut dyn FnMut(&Event)| {
            // The task goes in front of the trace and the notes block is carried
            // on its own: the strategy sees neither, so each appears once
            // (review fix, SPEC-0006 AC320).
            let input = trace_input(&session.messages, task, notes.is_some());
            let c = context.compact_without_model(&input)?;
            let n = session.messages.len();
            let valid = c.keep_from > 0
                && (c.keep_from == n || (c.keep_from < n && session.messages[c.keep_from].role == Role::Assistant));
            if !valid {
                emit(&Event::Warning {
                    message: format!(
                        "ignored a model-free compaction that would keep messages from {} of {n}",
                        c.keep_from
                    ),
                });
                return None;
            }
            Some(c)
        };
        let shape = |session: &Session, summary: String, keep_from: usize, by_model: bool| {
            let files =
                self.config.compaction_file_lists.then(|| self.compaction_files_after(session, keep_from, depth));
            let shaped = Shaped { summary, keep_from, by_model, files, estimate: 0 };
            let first = compacted_first(
                task,
                manual,
                &shaped.text(),
                "",
                &scratch,
                by_model,
                keep_from == session.messages.len(),
            );
            let estimate = crate::context::estimate_tokens(&first)
                + notes.as_deref().map_or(0, crate::context::estimate_tokens)
                + crate::context::view_tokens(&session.messages[keep_from..], &session.elided_outputs);
            Shaped { estimate: estimate as u64, ..shaped }
        };
        // A trace made without a model call that would not make the history
        // smaller has failed (review fix, SPEC-0006 AC320): the model summary
        // is asked for instead, or the compaction fails and the thrash breaker
        // acts. A model summary replaces the whole history and is bounded by
        // `max_tokens`; it can only be larger than a short history, so it is
        // not checked.
        let not_smaller =
            |s: &Shaped| format!("it would not make the history smaller (~{tokens_before} -> ~{} tokens)", s.estimate);
        let summary_shaped = |session: &Session, summary: String| shape(session, summary, session.messages.len(), true);
        let compaction = if context.prefers_model_free_compaction() {
            match model_free(session, emit).map(|c| shape(session, c.summary, c.keep_from, false)) {
                Some(s) if s.estimate < tokens_before => Ok(s),
                traced => {
                    if let Some(s) = &traced {
                        emit(&Event::Warning {
                            message: format!(
                                "ignored a model-free compaction: {}; asking the model for a summary",
                                not_smaller(s)
                            ),
                        });
                    }
                    self.model_summary(session, system, tools, usage, depth)
                        .map(|summary| summary_shaped(session, summary))
                }
            }
        } else {
            let summary = self
                .model_summary(session, system, tools, usage, depth)
                .map(|summary| summary_shaped(session, summary));
            match summary {
                Ok(s) => Ok(s),
                // Ctrl-C during the summary: no compaction at all (review fix,
                // SPEC-0006 AC325, with AC301).
                Err(why) if self.config.cancelled() => Err(why),
                Err(why) => match model_free(session, emit).map(|c| shape(session, c.summary, c.keep_from, false)) {
                    Some(s) if s.estimate < tokens_before => {
                        emit(&Event::Warning {
                            message: format!(
                                "the model summary failed ({why}); using a trace made without a model call"
                            ),
                        });
                        Ok(s)
                    }
                    Some(s) => Err(format!("{why}; the trace made without a model call: {}", not_smaller(&s))),
                    None => Err(why),
                },
            }
        };
        let shaped = match compaction {
            Ok(c) => c,
            Err(why) => {
                emit(&Event::Warning {
                    message: format!("context compaction failed ({why}); continuing with the full history"),
                });
                return false;
            }
        };
        let (keep_from, by_model) = (shaped.keep_from, shaped.by_model);
        // GRAFT-0169: archive what is about to be replaced; if that fails, keep the history.
        let recall_note = match &archive {
            None => String::new(),
            Some(path) => match crate::archive::append(path, &session.messages[..keep_from]) {
                Ok(first) => {
                    let last = first + keep_from - 1;
                    let anchors = crate::archive::anchors(first, &session.messages[..keep_from]);
                    let anchors = if anchors.is_empty() { anchors } else { format!("\n{anchors}") };
                    format!(
                        "\n\n[The {keep_from} messages this replaced are archived as #{first}-#{last}. Call `recall` \
                         with search words to recover exact details the summary dropped (errors, command output, \
                         file contents, decisions), or with `from`/`to` to read archived messages by number.]{anchors}"
                    )
                }
                Err(e) => {
                    emit(&Event::Warning {
                        message: format!(
                            "context compaction skipped: could not write the archive {} ({e}); continuing with the \
                             full history",
                            path.display()
                        ),
                    });
                    return false;
                }
            },
        };
        // GRAFT-0209: the files read and modified so far, built up over every compaction.
        let summary = shaped.text();
        if let Some(files) = shaped.files {
            session.compaction_files = files;
        }
        // The whole history is replaced: a new first message, then the kept
        // messages exactly as they were (append-only; provider blocks round-trip).
        let mut old = std::mem::take(&mut session.messages);
        let kept = old.split_off(keep_from);
        let kept_ids: std::collections::BTreeSet<&str> = kept
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|b| match b {
                Block::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
                _ => None,
            })
            .collect();
        session.elided_outputs.retain(|id| kept_ids.contains(id.as_str()));
        session.archived_messages += old.len();
        session.compactions += 1;
        // GRAFT-0160: instruction updates sent so far were summarised or traced
        // away, so the next user turn pins a fresh prompt holding the current
        // instructions.
        if depth == 0 {
            session.pinned_prompt = None;
            session.shown_instructions = None;
        }
        let first = compacted_first(task, manual, &summary, &recall_note, &scratch, by_model, kept.is_empty());
        let mut first = Message::user(first);
        // GRAFT-0170: the notes opened the session; keep them past compaction.
        if let Some(notes) = notes {
            first.content.insert(0, Block::text(notes));
        }
        session.messages.push(first);
        session.messages.extend(kept);
        let how = if by_model { "summarised" } else { "traced without a model call" };
        emit(&Event::Warning { message: format!("context compacted ({} messages {how})", old.len()) });
        // A typed event too, so clients and evals need not match the warning (GRAFT-0154).
        emit(&Event::ContextCompacted {
            reason: reason.to_string(),
            messages: old.len() as u64,
            tokens_before,
            tokens_after: crate::context::view_tokens(&session.messages, &session.elided_outputs) as u64,
        });
        self.save(session, emit);
        true
    }

    /// The workspace-relative paths this turn's `write` and `edit` calls
    /// changed (results not errors), from the last message (the turn's
    /// results) and `calls` (SPEC-0004 AC60).
    fn changed_paths(&self, calls: &[(String, String, Value)], messages: &[Message]) -> Vec<String> {
        let uses: Vec<Block> = calls
            .iter()
            .filter(|(_, name, _)| matches!(name.as_str(), "edit" | "write"))
            .map(|(id, name, input)| Block::ToolUse { id: id.clone(), name: name.clone(), input: input.clone() })
            .collect();
        let call = Message { role: Role::Assistant, content: uses };
        let results = messages.last().cloned().into_iter();
        let both: Vec<Message> = std::iter::once(call).chain(results).collect();
        crate::compaction_files::collect(&both, &self.config.workspace).1
    }

    /// `session.compaction_files` with the files the messages about to be
    /// replaced read and modified, and the paths the agent's own turns changed
    /// in the workspace since the last compaction (from the checkpoints, so
    /// shell-made changes count; the user's changes between runs do not).
    /// GRAFT-0209.
    fn compaction_files_after(
        &self,
        session: &Session,
        keep_from: usize,
        depth: u32,
    ) -> crate::compaction_files::CompactionFiles {
        let (read, mut modified) =
            crate::compaction_files::collect(&session.messages[..keep_from], &self.config.workspace);
        let records = &session.checkpoints;
        let seen = session.compaction_files.checkpoints_seen.min(records.len());
        let mut by_shell = Vec::new();
        if depth == 0
            && self.config.checkpoints
            && records.len() > seen.max(1)
            && let Ok(cp) = crate::checkpoint::Checkpoints::open(&self.config.workspace)
        {
            for i in seen.max(1)..records.len() {
                if crate::checkpoint::is_agent_label(&records[i].label)
                    && let Ok(paths) = cp.changed_files(&records[i - 1].commit, &records[i].commit)
                {
                    by_shell.extend(paths);
                }
            }
        }
        let mut files = session.compaction_files.clone();
        files.checkpoints_seen = records.len();
        by_shell.append(&mut modified);
        files.merge(&read, &by_shell);
        files
    }

    /// Ask the model for a handover summary of the whole history (GRAFT-0023, GRAFT-0119).
    fn model_summary(
        &self,
        session: &mut Session,
        system: &str,
        tools: &[ToolSpec],
        usage: &mut Usage,
        depth: u32,
    ) -> Result<String, String> {
        // Summarise with the model that produced this history (review fix).
        let (provider, model) = self.backend(depth);
        let instruction = Message::user(
            "Context is nearly full. Write a handover summary for yourself so you can continue in a fresh context: \
             the task, what you have done (files changed and why), what you verified, the current state, open \
             problems, and the exact next steps. Do not call tools; answer with the summary text only.",
        );
        let mut elided = session.elided_outputs.clone();
        // Review fix (SPEC-0006 AC321): when stubbing older output is not
        // enough (the newest results caused the overflow), this request cuts
        // every tool result short; the history keeps them until the summary
        // replaces it.
        let mut cut = false;
        loop {
            let mut messages = crate::context::view(&session.messages, &elided);
            if cut {
                messages = crate::context::cut_results(messages, crate::context::SUMMARY_RESULT_CHARS);
            }
            // A model that can't take images still summarises a history holding
            // some: this request names them instead (the history keeps them).
            if !provider.accepts_images(model) {
                messages = crate::context::images_as_text(messages);
            }
            messages.push(instruction.clone());
            let request = CompletionRequest {
                model: model.to_string(),
                system: system.to_string(),
                messages,
                tools: tools.to_vec(),
                max_tokens: self.config.max_tokens,
                // Same prefix as the turn requests, so the same cache key (GRAFT-0146).
                session_id: Some(session.id.clone()),
            };
            match complete_with_retries(
                provider,
                &request,
                &self.config.retry,
                &|d| (self.sleep)(d),
                &self.config.cancel,
                &mut |_, _, _| {},
            ) {
                Ok(c) => {
                    usage.add(c.usage);
                    session.add_usage(model, c.usage);
                    let truncated = c.stop == StopReason::MaxTokens;
                    // A tool call is not a summary, whatever text came with it (review fix).
                    let called =
                        c.stop == StopReason::ToolUse || c.content.iter().any(|b| matches!(b, Block::ToolUse { .. }));
                    let text = Message::assistant(c.content).text();
                    break if truncated {
                        Err("the summary was cut off at max_tokens".to_string())
                    } else if called {
                        Err("the model called a tool instead of writing the summary".to_string())
                    } else if text.trim().is_empty() {
                        Err("the summary was empty".to_string())
                    } else {
                        Ok(text)
                    };
                }
                Err(e)
                    if !cut
                        && crate::context::is_context_overflow(
                            &e,
                            crate::context::near_window(&request, self.config.context_window),
                        ) =>
                {
                    let more = crate::context::all_but_recent(&session.messages);
                    if more.is_subset(&elided) {
                        cut = true;
                    } else {
                        elided.extend(more);
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        }
    }

    fn execute(
        &self,
        session: &mut Session,
        state: &mut RunState,
        id: &str,
        name: &str,
        input: &Value,
        emit: &mut dyn FnMut(&Event),
    ) -> ToolOutput {
        let output = self.execute_call(session, state, id, name, input, emit);
        self.annotate(name, output)
    }

    /// GRAFT-0170: a `remember` call that failed for any reason (declined,
    /// denied, hook, loop guard) says plainly that nothing was saved.
    fn annotate(&self, name: &str, mut output: ToolOutput) -> ToolOutput {
        if name == crate::memory::TOOL
            && self.config.memory.is_some()
            && output.is_error
            && !output.content.starts_with("Not saved")
        {
            output.content = format!("Not saved: nothing was written to memory. {}", output.content);
        }
        output
    }

    fn execute_call(
        &self,
        session: &mut Session,
        state: &mut RunState,
        id: &str,
        name: &str,
        input: &Value,
        emit: &mut dyn FnMut(&Event),
    ) -> ToolOutput {
        match self.prepare_call(session, state, id, name, input, emit) {
            Prepared::Done(output) => output,
            Prepared::Run(ready) => {
                // Review fix C1 of iterations 282-296 (SPEC-0003 AC71): a writing
                // subagent's command never moves to the background at its
                // timeout, and nothing it started outlives it, so nothing
                // writes to the worktree after it is summarised or removed.
                let foreground;
                let input = if state.writer && name == "bash" {
                    let mut marked = input.clone();
                    if let Some(map) = marked.as_object_mut() {
                        map.insert(FOREGROUND_ONLY.into(), Value::Bool(true));
                    }
                    foreground = marked;
                    &foreground
                } else {
                    input
                };
                let expanding = self.expansion_applies(state, name);
                let dropped = if expanding { self.recheck_grants(session, input, emit) } else { String::new() };
                // GRAFT-0205 (SPEC-0006 AC241): the scratchpad joins the writable
                // paths through the same wrapper as a sandbox expansion.
                let grants = match self.call_grants(session, input, expanding) {
                    Ok(grants) => grants,
                    Err(why) => {
                        emit(&Event::Warning { message: format!("scratchpad not used: {why}") });
                        return ToolOutput::error(format!(
                            "Not executed: this call uses the scratchpad, which is not safe to use ({why}). Work \
                             in the workspace instead."
                        ));
                    }
                };
                let env = self.tool_env(session);
                let widened;
                let env = if grants.is_empty() {
                    env
                } else {
                    widened = crate::sandbox_expansion::Expanded::new(env.sandbox, grants);
                    ToolEnv { sandbox: &widened, ..env }
                };
                let ran = run_tool(ready.tool, name, input, ready.file.as_deref(), &env);
                let output = self.complete_call(session, state, name, ready, ran, emit);
                // Never inside a re-run (review fix C2): one expansion per call.
                let mut output =
                    if expanding && !state.in_rerun && output.sandbox_denial.as_ref().is_some_and(|d| !d.is_empty()) {
                        self.offer_expansion(session, state, id, name, input, output, emit)
                    } else {
                        output
                    };
                output.content.insert_str(0, &dropped);
                output
            }
        }
    }

    /// Review fix M2 (iteration 330, SPEC-0006 AC155): a session grant was
    /// checked when it was offered, but a repository (or another protected
    /// name) can appear in it later. Before each use every writable grant is
    /// checked again from the start; one that no longer passes, or now
    /// resolves elsewhere, is dropped with a warning. Returns the notes for
    /// the call's result.
    fn recheck_grants(&self, session: &mut Session, input: &Value, emit: &mut dyn FnMut(&Event)) -> String {
        use crate::sandbox_expansion::{Grant, check_path};
        let Some(settings) = &self.config.sandbox_expansion else { return String::new() };
        if session.sandbox_grants.writable.is_empty() {
            return String::new();
        }
        let command = input.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![command] };
        let oxgraft_seams::Confinement::Restricted { writable: base, .. } = self.toolkit.sandbox.confinement(&probe)
        else {
            return String::new();
        };
        let mut notes = String::new();
        session.sandbox_grants.writable.retain(|w| {
            let why = match check_path(w, &self.config.workspace, &base, settings) {
                Ok(Grant::Write(p)) if p.to_string_lossy() == *w => return true,
                Ok(_) => "it no longer resolves to the same path".to_string(),
                Err(why) => why,
            };
            emit(&Event::Warning {
                message: format!("dropped the sandbox expansion `write {w}` kept for this session: {why}"),
            });
            notes.push_str(&format!(
                "[note: the sandbox expansion `write {w}` the user allowed for this session was dropped before \
                 this command ran: {why}. The command ran without it.]\n"
            ));
            false
        });
        notes
    }

    /// Whether sandbox expansion (GRAFT-0178) applies to this call: the trial
    /// is on and the call is the top-level agent's own `bash` (never a
    /// subagent's, whose sandbox is its worktree).
    fn expansion_applies(&self, state: &RunState, name: &str) -> bool {
        self.config.sandbox_expansion.is_some() && state.depth == 0 && !state.writer && name == "bash"
    }

    /// GRAFT-0178 (SPEC-0006 AC130-AC139): `first` failed because the sandbox
    /// refused a path or host. Check what was refused; when an expansion may
    /// be offered and a person answers prompts, ask whether to re-run the
    /// command with the sandbox expanded by exactly that, once or for the
    /// session. The re-run goes through every check again. Without a yes,
    /// `first` stands, with a note saying why nothing was expanded.
    #[allow(clippy::too_many_arguments)]
    fn offer_expansion(
        &self,
        session: &mut Session,
        state: &mut RunState,
        id: &str,
        name: &str,
        input: &Value,
        mut first: ToolOutput,
        emit: &mut dyn FnMut(&Event),
    ) -> ToolOutput {
        use crate::sandbox_expansion::{Answer as Expand, Expanded, Request, pick};
        use oxgraft_seams::Sandbox as _;
        let Some(settings) = &self.config.sandbox_expansion else { return first };
        let Some(denial) = first.sandbox_denial.take() else { return first };
        let command = input.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
        let base = Expanded::new(self.toolkit.sandbox.as_ref(), session.sandbox_grants.clone());
        let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![command.clone()] };
        let (offer, refused) = pick(&denial, &self.config.workspace, &base.confinement(&probe), settings);
        // Review fix M2 (SPEC-0006 AC146): each expansion decision is an
        // approval of its own, `<call id>:expansion-<n>` (n from 1, in the
        // order the entries are looked at), so one approval id gets exactly
        // one `approval_resolved`; the call's own id keeps its own.
        let expansion_id = |n: usize| format!("{id}:expansion-{n}");
        for (n, refusal) in refused.iter().enumerate() {
            emit(&resolved_expansion(&expansion_id(n + 1), "deny", "policy", &refusal.describe()));
            first.content.push_str(&format!(
                "[note: the sandbox can't be expanded for `{}`: {}. Don't retry; tell the user what needs to run \
                 outside the sandbox.]\n",
                refusal.entry, refusal.why
            ));
        }
        let Some((denied, grant)) = offer else { return first };
        let described = grant.describe();
        let offer_id = expansion_id(refused.len() + 1);
        // SPEC-0005 AC133: hook files were pinned where the agent could write
        // when the session started. A path made writable now (even for one
        // command) that reaches a file a hook runs, unpinned, would let the
        // agent rewrite what runs outside the sandbox: refused, not offered.
        if let crate::sandbox_expansion::Grant::Write(dir) = &grant
            && let Some((hook, file)) = self.config.hook_pins.unpinned_in(dir)
        {
            emit(&resolved_expansion(&offer_id, "deny", "policy", &described));
            first.content.push_str(&format!(
                "[note: the sandbox can't be expanded for `{denied}`: the hook `{hook}` runs {}, which Oxgraft did \
                 not pin because the agent couldn't write it when the session started, and hooks run outside the \
                 sandbox. Don't retry; tell the user what needs to run outside the sandbox.]\n",
                file.display()
            ));
            return first;
        }
        if !self.approver.is_person() {
            emit(&resolved_expansion(&offer_id, "deny", "policy", &described));
            first.content.push_str(&format!(
                "[note: re-running this command with the sandbox expanded ({described}) needs a person's yes at \
                 the approval prompt, and no one is answering prompts here (--yes never approves it). Don't retry; \
                 tell the user what needs this access.]\n"
            ));
            return first;
        }
        emit(&Event::ApprovalRequested {
            id: offer_id.clone(),
            tool: name.into(),
            resource: command.clone(),
            risk: None,
            expansion: Some(described.clone()),
            asked_by: None,
        });
        let request = Request { command, denied: denied.clone(), grant: grant.clone() };
        let (scope, keep) = match self.approver.approve_expansion(&request) {
            Expand::No => {
                emit(&resolved_expansion(&offer_id, "ask_declined", "user", &described));
                first.content.push_str(&format!(
                    "[note: the user declined re-running this command with the sandbox expanded ({described}). \
                     Don't retry it; choose another approach or explain what you need.]\n"
                ));
                return first;
            }
            Expand::Once => ("for this command only", false),
            Expand::Session => ("for the rest of this session", true),
        };
        // Review fix M2 (iteration 330, SPEC-0006 AC155): checked again once
        // the prompt has closed: a repository moved in while it was open
        // (or the path re-pointed) refuses the grant.
        if let crate::sandbox_expansion::Grant::Write(_) = &grant {
            let now = match base.confinement(&probe) {
                oxgraft_seams::Confinement::Restricted { writable, .. } => {
                    crate::sandbox_expansion::check_path(&denied, &self.config.workspace, &writable, settings)
                }
                oxgraft_seams::Confinement::None => Err("the sandbox is off".into()),
            };
            let why = match now {
                Ok(g) if g == grant => None,
                Ok(_) => Some("it no longer resolves to the same path".to_string()),
                Err(why) => Some(why),
            };
            if let Some(why) = why {
                emit(&resolved_expansion(&offer_id, "deny", "guard", &described));
                first.content.push_str(&format!(
                    "[note: the user allowed expanding the sandbox ({described}), but it changed while the prompt \
                     was open and can't be expanded now: {why}. Nothing was re-run or kept. Don't retry; tell the \
                     user what needs to run outside the sandbox.]\n"
                ));
                return first;
            }
        }
        emit(&resolved_expansion(&offer_id, "allow", "user", &described));
        let mut grants = session.sandbox_grants.clone();
        grants.add(&grant);
        // GRAFT-0205: the re-run keeps the scratchpad the first run had.
        if let Some(dir) = session
            .scratchpad
            .as_ref()
            .filter(|d| d.exists() && crate::scratchpad::ensure(d, self.config.scratchpad_workspace()).is_ok())
        {
            grants.writable.push(dir.to_string_lossy().to_string());
        }
        // Every check again (hooks, rules, risk rails, prompts) but the loop
        // guard, which already counted this call (review fix C3).
        // Its approval events carry `<call id>:rerun` (review fix M2).
        // Review fix C2 (iteration 327, SPEC-0006 AC152): a command edited at
        // the re-run's prompt runs there as a new call, without this
        // expansion and never offered another; seen by its `edited` answer.
        let rerun_id = format!("{id}:rerun");
        let mut edited = false;
        state.rerun = true;
        state.in_rerun = true;
        let prepared = self.prepare_call(session, state, &rerun_id, name, input, &mut |e: &Event| {
            if let Event::ApprovalResolved { id, decision, .. } = e
                && *id == rerun_id
                && decision == "edited"
            {
                edited = true;
            }
            emit(e)
        });
        state.rerun = false;
        state.in_rerun = false;
        let (ran, mut output) = match prepared {
            Prepared::Done(output) => (false, output),
            Prepared::Run(ready) => {
                let widened = Expanded::new(self.toolkit.sandbox.as_ref(), grants);
                let env = ToolEnv { sandbox: &widened, ..self.tool_env(session) };
                let ran = run_tool(ready.tool, name, input, ready.file.as_deref(), &env);
                // Review fix C1 (iteration 326, SPEC-0006 AC151): a sandbox
                // that couldn't be set up with the grant means the command
                // never ran.
                let output = self.complete_call(session, state, name, ready, ran, emit);
                (output.error_kind != Some(ToolErrorKind::SandboxUnavailable), output)
            }
        };
        // Review fix M1 (SPEC-0006 AC145): "always for this session" is kept
        // only when the re-run actually ran with it.
        let note = if ran {
            if keep {
                session.sandbox_grants.add(&grant);
            }
            format!(
                "[The sandbox refused `{denied}`. The user allowed re-running the command with the sandbox \
                 expanded ({described}) {scope}. Result of the re-run:]\n"
            )
        } else if edited {
            format!(
                "[The sandbox refused `{denied}`. The user allowed expanding the sandbox ({described}), but then \
                 edited the command at the re-run's approval prompt. The edited command was handled as a new call \
                 without the expansion, and nothing was kept:]\n"
            )
        } else if output.error_kind == Some(ToolErrorKind::SandboxUnavailable) {
            format!(
                "[The sandbox refused `{denied}`. The user allowed expanding the sandbox ({described}), but the \
                 sandbox could not be set up with it, so the command did not run and nothing was kept:]\n"
            )
        } else {
            format!(
                "[The sandbox refused `{denied}`. The user allowed expanding the sandbox ({described}), but the \
                 re-run was refused, so it did not run with the expansion and nothing was kept:]\n"
            )
        };
        // One expansion per call: a second refusal is reported, not offered.
        output.sandbox_denial = None;
        output.content = format!("{note}{}", output.content);
        output
    }

    /// Run a batch of parallel-eligible calls (GRAFT-0173, after Claude Code's
    /// concurrent read-only tools). Every check runs on this thread in call
    /// order, exactly as for a single call; only the tools themselves overlap.
    /// Completion (post_tool hooks, read tracking, undo snapshots) runs in call
    /// order again. Returns, per call, the events a sequential run would have
    /// emitted before its `tool_result` (buffered, in the same order) and its
    /// output.
    fn run_batch(
        &self,
        session: &mut Session,
        state: &mut RunState,
        calls: &[(String, String, Value)],
        gate: &mut crate::verify_gate::VerifyGate,
        checks: &[&str],
        covered: bool,
    ) -> Vec<(Vec<Event>, ToolOutput, bool)> {
        let mut events: Vec<Vec<Event>> = Vec::with_capacity(calls.len());
        let mut prepared = Vec::with_capacity(calls.len());
        // Per prepared call, the loop-guard push number its key got.
        let mut pushes = Vec::with_capacity(calls.len());
        for (id, name, input) in calls {
            let mut buffer = vec![Event::ToolCall { id: id.clone(), tool: name.clone(), input: input.clone() }];
            let kind = crate::verify_gate::classify(name, input, checks);
            // `Err`: not run and not counted by the verify gate, as in the sequential loop.
            let step = if self.config.cancelled() {
                Err(ToolOutput::error(INTERRUPTED))
            } else if let Some(why) = gate.refusal(kind, covered) {
                Err(ToolOutput::error(why))
            } else {
                pushes.push(state.pushed);
                Ok(self.prepare_call(session, state, id, name, input, &mut |e| buffer.push(e.clone())))
            };
            events.push(buffer);
            prepared.push((kind, step));
        }
        let jobs: Vec<Job<'_>> = calls
            .iter()
            .zip(&prepared)
            .filter_map(|((_, name, input), (_, step))| match step {
                Ok(Prepared::Run(ready)) => Some((ready.tool, name.as_str(), input, ready.file.as_deref())),
                _ => None,
            })
            .collect();
        let mut ran = run_parallel(&jobs, &self.tool_env(session)).into_iter();
        let mut out = Vec::with_capacity(calls.len());
        let mut never_ran = Vec::new();
        let mut pushes = pushes.into_iter();
        for (((_, name, _), (kind, step)), mut buffer) in calls.iter().zip(prepared).zip(events) {
            let push = if step.is_ok() { pushes.next() } else { None };
            // `false`: refused by the harness (Ctrl-C, the verify gate) and never run.
            let mut executed = true;
            let output = match step {
                Err(output) => {
                    executed = false;
                    output
                }
                Ok(Prepared::Done(output)) => {
                    let output = self.annotate(name, output);
                    gate.record(kind, output.is_error, &output.content);
                    output
                }
                Ok(Prepared::Run(ready)) => match ran.next().flatten() {
                    // Checked, but the user interrupted before it started: like
                    // an interrupted sequential call, it doesn't count for the
                    // loop guard (review fix 279).
                    None => {
                        never_ran.extend(push);
                        executed = false;
                        ToolOutput::error(INTERRUPTED)
                    }
                    Some(ran) => {
                        let output =
                            self.complete_call(session, state, name, ready, ran, &mut |e| buffer.push(e.clone()));
                        let output = self.annotate(name, output);
                        gate.record(kind, output.is_error, &output.content);
                        output
                    }
                },
            };
            out.push((buffer, output, executed));
        }
        forget_pushes(&mut state.recent, state.pushed, &never_ran);
        out
    }

    /// What a tool needs to run, shareable across threads (GRAFT-0173).
    fn tool_env(&self, session: &Session) -> ToolEnv<'_> {
        ToolEnv {
            workspace: &self.config.workspace,
            edit_format: self.toolkit.edit_format.as_ref(),
            sandbox: self.toolkit.sandbox.as_ref(),
            max_output_chars: self.config.max_output_chars,
            save_outputs: !session.ephemeral,
            read_images: self.config.read_images,
            cancel: &self.config.cancel,
            mask: &self.config.secrets,
        }
    }

    /// The tool a call names, if it is visible at this depth.
    fn find_tool(&self, state: &RunState, name: &str) -> Option<&dyn Tool> {
        let edit = self.toolkit.edit_format.as_ref();
        let visible = state.depth == 0 || subagent_may_use(name, state.tools.as_deref(), state.writer);
        self.all_tools().iter().find(|t| visible && t.spec(edit).name == name).map(|t| t.as_ref())
    }

    /// Whether a call may join a parallel batch (GRAFT-0173): a tool known to
    /// be pure, found at this depth, whose approval decision needs no prompt
    /// (allowed, covered by an earlier "always", or denied outright). Anything
    /// else runs on its own, in order.
    fn parallel_eligible(&self, state: &RunState, name: &str, input: &Value) -> bool {
        if !PARALLEL_TOOLS.contains(&name) {
            return false;
        }
        let Some(tool) = self.find_tool(state, name) else { return false };
        let action = tool.action(input);
        let fresh = self.toolkit.approval.needs_fresh_yes(&action);
        match self.toolkit.approval.decide(&action) {
            Decision::Allow | Decision::Deny => fresh.is_none(),
            Decision::Ask => fresh.is_none() && always_covers(&state.always, name, &action.resource),
        }
    }

    /// Everything that runs before a tool does: special tools, loop guard,
    /// pre_tool hooks, read-before-edit guards and the approval decision
    /// (prompting if needed). `Done` holds the result of a call that is
    /// finished already (refused, or handled without a tool).
    fn prepare_call<'t>(
        &'t self,
        session: &mut Session,
        state: &mut RunState,
        id: &str,
        name: &str,
        input: &Value,
        emit: &mut dyn FnMut(&Event),
    ) -> Prepared<'t> {
        // GRAFT-0199: a tool the profile does not offer never runs (fail closed).
        // Nor does `task`, `tool_search` or `recall` when a deny rule names it
        // (SPEC-0005 AC114): it is not offered, so the call is refused here
        // as an unknown tool (review fix, iteration 729; the provider's reply
        // parser already turns such a call into a malformed-call retry).
        if !self.offered(name, state.depth) {
            let names: Vec<String> =
                self.specs(state.depth, state.tools.as_deref(), state.writer).into_iter().map(|s| s.name).collect();
            return Prepared::Done(ToolOutput::failed(
                ToolErrorKind::UnknownTool,
                format!("unknown tool `{name}`; available tools: {}", names.join(", ")),
            ));
        }
        // Tools the agent runs itself (`task`, `tool_search`, `recall`) meet
        // deny rules by name and pre_tool/post_tool hooks like any other
        // (review fix, iteration 702, SPEC-0005 AC114).
        let internal = (name == "task" && state.depth == 0 && self.config.subagents)
            || (name == crate::deferred::TOOL_SEARCH && state.depth == 0 && self.config.defer_mcp_tools)
            || (name == crate::archive::RECALL && self.recall_listed(session, state.depth));
        if internal {
            let input_json = match self.guard_internal(state, id, name, input, emit) {
                Ok(json) => json,
                Err(output) => return Prepared::Done(output),
            };
            let mut output = if name == "task" {
                self.subagent(session, state, input, emit)
            } else if name == crate::deferred::TOOL_SEARCH && session.mcp_tools_eager != Some(true) {
                let all = self.specs(0, None, false);
                ToolOutput::ok(crate::deferred::search(&all, input, &mut state.found_tools))
            } else if name == crate::deferred::TOOL_SEARCH {
                // GRAFT-0203 review fix C7: an eager session lists every MCP tool, so
                // a stray `tool_search` call is told so rather than "unknown tool".
                ToolOutput::error(crate::deferred::NOT_NEEDED)
            } else {
                match crate::archive::run(&crate::archive::path(session), input) {
                    Ok(text) => ToolOutput::ok(text),
                    Err(e) => ToolOutput::error(e),
                }
            };
            self.post_tool_hooks(name, &input_json, &mut output, emit);
            return Prepared::Done(output);
        }
        let Some(tool) = self.find_tool(state, name) else {
            let names: Vec<String> =
                self.specs(state.depth, state.tools.as_deref(), state.writer).into_iter().map(|s| s.name).collect();
            return Prepared::Done(ToolOutput::failed(
                ToolErrorKind::UnknownTool,
                format!("unknown tool `{name}`; available tools: {}", names.join(", ")),
            ));
        };
        // GRAFT-0176: a writing subagent has no `bash_output` to read a
        // background command with, and the command would outlive it.
        if state.writer && name == "bash" && input.get("background").and_then(Value::as_bool) == Some(true) {
            return Prepared::Done(ToolOutput::error(
                "a writing subagent can't start background commands; run the command in the foreground",
            ));
        }
        match self.guard_call(session, state, id, name, input, tool, emit) {
            Ok((file, input_json)) => {
                let watch = self.watch_reads(state, name, input, tool);
                Prepared::Run(Ready { tool, file, input_json, watch })
            }
            Err(output) => Prepared::Done(output),
        }
    }

    /// The checks of [`Self::prepare_call`] for a tool the agent runs itself
    /// (`task`, `tool_search`, `recall`; review fix, iteration 702, SPEC-0005
    /// AC114): its pre_tool hooks, whose question goes to a person as for any
    /// tool. A deny rule naming it was judged before (the tool is not
    /// offered, [`Self::internal_denied`]); rules that `ask` or `allow` change
    /// nothing: what a subagent does is approved call by call. `Ok` holds the
    /// input as JSON for the post_tool hooks.
    fn guard_internal(
        &self,
        state: &RunState,
        id: &str,
        name: &str,
        input: &Value,
        emit: &mut dyn FnMut(&Event),
    ) -> Result<String, ToolOutput> {
        let input_json = input.to_string();
        let asks = self.pre_tool_hooks(id, name, &input_json, emit)?;
        if asks.is_empty() {
            return Ok(input_json);
        }
        let reason = asks.join("\n");
        let shown = ["prompt", "query", "description"]
            .iter()
            .find_map(|k| input.get(*k).and_then(Value::as_str))
            .unwrap_or_default();
        let action = Action { tool: name.into(), resource: shown.into() };
        emit(&Event::ApprovalRequested {
            id: id.into(),
            tool: name.into(),
            resource: action.resource.clone(),
            risk: None,
            expansion: None,
            asked_by: Some("hook".into()),
        });
        let answer = if !self.approver.is_person() || (state.depth > 0 && !state.writer) {
            None
        } else {
            Some(self.approver.approve_hook(name, &action, input, &reason))
        };
        match answer {
            Some(Answer::Yes | Answer::Always) => {
                emit(&resolved(id, "allow", "user"));
                Ok(input_json)
            }
            None => {
                emit(&resolved(id, "deny", "policy"));
                Err(ToolOutput::failed(
                    ToolErrorKind::Denied,
                    format!(
                        "Not run: a pre_tool hook asked for the user's approval ({reason}), and the user can't be \
                         asked here. Don't retry; choose another approach."
                    ),
                ))
            }
            Some(_) => {
                emit(&resolved(id, "ask_declined", "user"));
                Err(ToolOutput::failed(
                    ToolErrorKind::Denied,
                    "The user declined this action. Do not retry it; choose another approach or explain what you need.",
                ))
            }
        }
    }

    /// Whether the approval policy denies the agent's own tool `name` by
    /// name (`--deny-tool task`, a `[[rules]]` deny): such a tool is neither
    /// listed nor run (review fix, iteration 702, SPEC-0005 AC114).
    fn internal_denied(&self, name: &str) -> bool {
        ["task", crate::deferred::TOOL_SEARCH, crate::archive::RECALL].contains(&name)
            && self.toolkit.approval.decide(&Action { tool: name.into(), resource: String::new() }) == Decision::Deny
    }

    /// How hooks run in this agent (SPEC-0005 AC112-AC113).
    fn hook_env(&self) -> crate::hooks::HookEnv<'_> {
        crate::hooks::HookEnv {
            start: self.config.hook_start.as_deref(),
            hide_secrets: self.config.hook_hide_secrets,
            pins: Some(&self.config.hook_pins),
        }
    }

    /// The checks of [`Self::prepare_call`] for a found tool: `Ok` with the
    /// tracked file and the input as JSON when the call may run.
    #[allow(clippy::too_many_arguments)]
    fn guard_call(
        &self,
        session: &mut Session,
        state: &mut RunState,
        id: &str,
        name: &str,
        input: &Value,
        tool: &dyn Tool,
        emit: &mut dyn FnMut(&Event),
    ) -> Result<(Option<PathBuf>, String), ToolOutput> {
        // Loop guard (SPEC-0003 AC2): block a 4th identical consecutive call.
        // A sandbox expansion's re-run is the call just checked, so it is
        // neither blocked nor counted again (review fix C3, SPEC-0006 AC144).
        let rerun = std::mem::take(&mut state.rerun);
        let key = (name.to_string(), input.clone());
        let repeats = state.recent.iter().rev().take_while(|k| **k == key).count();
        if !rerun && repeats >= LOOP_LIMIT {
            emit(&Event::Warning { message: format!("blocked repeated `{name}` call (loop guard)") });
            return Err(ToolOutput::failed(
                ToolErrorKind::LoopGuard,
                format!(
                    "Blocked: you have made this exact `{name}` call {repeats} times in a row with the same input. \
                 It will not change the result. Try a different approach."
                ),
            ));
        }
        // Repeating cycles too (GRAFT-0151): [A, B] x 3 or [A, B, C] x 3.
        // Polling a background command (`sleep`, then `bash_output`) repeats by
        // design while its output changes, so such cycles are not loops.
        if let Some(period) = repeating_cycle(&state.recent, &key).filter(|&p| {
            !rerun
                && key.0 != "bash_output"
                && !state.recent[state.recent.len() + 1 - p..].iter().any(|(tool, _)| tool == "bash_output")
        }) {
            let start = state.recent.len() + 1 - period;
            let steps: Vec<String> =
                state.recent[start..].iter().chain([&key]).map(|(tool, _)| format!("`{tool}`")).collect();
            let steps = steps.join(" -> ");
            emit(&Event::Warning { message: format!("blocked a repeating cycle of calls ({steps}) (loop guard)") });
            return Err(ToolOutput::failed(
                ToolErrorKind::LoopGuard,
                format!(
                    "Blocked: this call would complete the same cycle of calls ({steps}, with the same \
                 inputs) {CYCLE_REPEATS} times in a row. Repeating it will not change the result. Step back \
                 and try a different approach, or explain what is blocking you."
                ),
            ));
        }
        if !rerun {
            state.recent.push(key);
            state.pushed += 1;
            if state.recent.len() > RECENT_CALLS {
                state.recent.remove(0);
            }
        }

        let input_json = input.to_string();
        // GRAFT-0184: hooks that ask a person; a later hook's block still wins.
        let hook_asks = self.pre_tool_hooks(id, name, &input_json, emit)?;

        // Read-before-edit and stale-file guards (GRAFT-0028).
        let file = matches!(name, "read" | "edit" | "write")
            .then(|| input.get("path").and_then(Value::as_str))
            .flatten()
            .map(|p| {
                let joined = self.config.workspace.join(p);
                joined.canonicalize().unwrap_or(joined)
            });
        if let Some(path) = &file
            && matches!(name, "edit" | "write")
            && path.is_file()
        {
            let current = crate::changed_reads::stamp(path);
            match state.seen.get(path) {
                None => {
                    return Err(ToolOutput::failed(
                        ToolErrorKind::NotRead,
                        format!(
                            "Read `{}` before changing it, so your change is based on its current content.",
                            input["path"].as_str().unwrap_or("")
                        ),
                    ));
                }
                Some(seen) if *seen != current => {
                    return Err(ToolOutput::failed(
                        ToolErrorKind::StaleFile,
                        format!(
                            "`{}` changed on disk since you last read it. Read it again before changing it.",
                            input["path"].as_str().unwrap_or("")
                        ),
                    ));
                }
                Some(_) => {}
            }
        }

        // GRAFT-0170: a note that could not be saved is refused before the user
        // is asked about it.
        let memory_write = name == crate::memory::TOOL && self.config.memory.is_some();
        if memory_write
            && let Some(memory) = &self.config.memory
            && let Err(why) =
                (crate::memory::RememberTool { memory: memory.clone(), secrets: self.config.secrets.clone() })
                    .precheck(input)
        {
            return Err(ToolOutput::error(format!("Not saved: {why}.")));
        }
        let action = tool.action(input);
        // "Always" answers are keyed on what runs (C5 review fix): a custom tool
        // that runs a shell command gets bash's per-command-prefix keys for the
        // expanded command, never a key for every future value of its parameters.
        let always_tool = if action.tool == "bash" { "bash" } else { name };
        let protected = matches!(name, "edit" | "write")
            && input.get("path").and_then(Value::as_str).is_some_and(|p| self.is_protected(p));
        // Memory writes are asked about every time, like risk rails: no rule,
        // mode or "always" answer saves a note without the user's yes.
        let fresh = if memory_write {
            Some(crate::memory::RISK.to_string())
        } else {
            self.toolkit.approval.needs_fresh_yes(&action)
        };
        let hook_ask = (!hook_asks.is_empty()).then(|| hook_asks.join("\n"));
        let mut by = "policy";
        let decision = match self.toolkit.approval.decide(&action) {
            // A hook's ask (GRAFT-0184, SPEC-0005 AC48) goes to a person whatever
            // the mode, allow rules or earlier "always" answers say; deny still wins.
            Decision::Allow | Decision::Ask if hook_ask.is_some() => Decision::Ask,
            // Protected paths (GRAFT-0040) always need an explicit yes: no rule or
            // "always" answer can fast-path changes to agent config, CI or git internals.
            Decision::Allow | Decision::Ask if protected || memory_write => Decision::Ask,
            // Risky commands (GRAFT-0042) are asked about every time.
            Decision::Ask if fresh.is_none() && always_covers(&state.always, always_tool, &action.resource) => {
                by = "session";
                Decision::Allow
            }
            d => d,
        };
        match decision {
            Decision::Deny => {
                emit(&resolved(id, "deny", "policy"));
                let why = self.toolkit.approval.explain(&action).map(|w| format!(" Reason: {w}.")).unwrap_or_default();
                return Err(ToolOutput::failed(
                    ToolErrorKind::Denied,
                    format!(
                        "Denied by the approval policy: `{name}` on `{}` is not allowed.{why} Choose another approach.",
                        action.resource
                    ),
                ));
            }
            // The user wrote this command at the prompt (GRAFT-0161): a plain `ask`
            // is already answered. Deny rules, hooks and risk rails still apply.
            Decision::Ask if hook_ask.is_none() && fresh.is_none() && state.user_edited.as_ref() == Some(input) => {
                state.user_edited = None;
                emit(&resolved(id, "allow", "user"));
            }
            Decision::Ask => {
                emit(&Event::ApprovalRequested {
                    id: id.into(),
                    tool: name.into(),
                    resource: action.resource.clone(),
                    risk: fresh.clone(),
                    expansion: None,
                    asked_by: hook_ask.as_ref().map(|_| "hook".into()),
                });
                // Only a person answers a hook's question (GRAFT-0184, SPEC-0005
                // AC49): without one (headless, `--yes`, or a read-only subagent,
                // which never prompts) it is denied, never approved automatically.
                if let Some(reason) = &hook_ask
                    && (!self.approver.is_person() || (state.depth > 0 && !state.writer))
                {
                    emit(&resolved(id, "deny", "policy"));
                    return Err(ToolOutput::failed(
                        ToolErrorKind::Denied,
                        format!(
                            "Not run: a pre_tool hook asked for the user's approval ({reason}), and the user can't \
                             be asked here (no one is answering approval prompts, and --yes never approves this). \
                             Don't retry; choose another approach, or finish and say what needs the user's approval."
                        ),
                    ));
                }
                // Bind the approval to what the user was shown (GRAFT-0148, after Kilo Code):
                // a file that appears, disappears, is replaced or is re-pointed by a
                // symlink while the prompt is open is not written.
                let target = file
                    .as_ref()
                    .filter(|_| matches!(name, "edit" | "write"))
                    .and_then(|_| input.get("path").and_then(Value::as_str).map(|p| self.config.workspace.join(p)));
                let before = target.as_deref().map(FileIdentity::of);
                let answer = match &hook_ask {
                    Some(reason) => self.approver.approve_hook(name, &action, input, reason),
                    None => self.approver.approve(name, &action, input),
                };
                if let (Some(path), Some(before)) = (&target, &before)
                    && !matches!(answer, Answer::No | Answer::NoWith(_) | Answer::Edit(_))
                    && FileIdentity::of(path) != *before
                {
                    emit(&resolved(id, "deny", "guard"));
                    return Err(ToolOutput::failed(
                        ToolErrorKind::StaleFile,
                        format!(
                            "`{}` changed on disk while the approval prompt was open, so nothing was written. \
                         Read it again and make the change against its current content.",
                            input["path"].as_str().unwrap_or("")
                        ),
                    ));
                }
                match answer {
                    Answer::No => {
                        emit(&resolved(id, "ask_declined", "user"));
                        return Err(ToolOutput::failed(
                            ToolErrorKind::Denied,
                            "The user declined this action. Do not retry it; choose another approach or explain what you need.",
                        ));
                    }
                    Answer::NoWith(feedback) => {
                        emit(&resolved(id, "ask_declined", "user"));
                        return Err(ToolOutput::failed(
                            ToolErrorKind::Denied,
                            format!(
                                "The user declined this action and said: {feedback}\nFollow their guidance; do not retry the same action."
                            ),
                        ));
                    }
                    Answer::Edit(command) => {
                        let Some(edited) = input
                            .get("command")
                            .and_then(Value::as_str)
                            .map(|_| {
                                let mut edited = input.clone();
                                edited["command"] = Value::String(command.clone());
                                edited
                            })
                            .filter(|e| e != input)
                        else {
                            emit(&resolved(id, "ask_declined", "user"));
                            return Err(ToolOutput::failed(
                                ToolErrorKind::Denied,
                                "The user declined this action. Do not retry it; choose another approach or explain what you need.",
                            ));
                        };
                        emit(&resolved(id, "edited", "user"));
                        // The model's own call never ran: only the edited one counts
                        // for the loop guard.
                        if !rerun && state.recent.last() == Some(&(name.to_string(), input.clone())) {
                            state.recent.pop();
                        }
                        state.user_edited = Some(edited.clone());
                        let mut output = self.execute(session, state, id, name, &edited, emit);
                        state.user_edited = None;
                        let ran = !matches!(
                            output.error_kind,
                            Some(ToolErrorKind::Denied | ToolErrorKind::LoopGuard | ToolErrorKind::StaleFile)
                        );
                        let note = if ran {
                            "[The user edited your command before it ran. What ran instead:]"
                        } else {
                            "[The user edited your command, but the edited command was not run:]"
                        };
                        output.content = format!("{note}\n{command}\n\n{}", output.content);
                        return Err(output);
                    }
                    // A hook's question is asked every time (GRAFT-0184), and so
                    // are risk rails (GRAFT-0042) and memory notes (GRAFT-0170):
                    // an "always" there is a plain yes and records nothing
                    // (SPEC-0006 AC311).
                    Answer::Always if hook_ask.is_none() && fresh.is_none() => {
                        state.always.extend(always_keys(always_tool, &action.resource));
                    }
                    Answer::Always => {}
                    Answer::Yes => {}
                }
                emit(&resolved(id, "allow", "user"));
                // Recorded so `approvals suggest` counts only calls a person
                // approved at a prompt (GRAFT-0164, C6 review fix).
                if self.approver.is_person() {
                    session.approved_by_hand.push(id.to_string());
                }
            }
            // Report what ran without asking, and why (GRAFT-0158).
            Decision::Allow => emit(&resolved(id, "allow", by)),
        }

        Ok((file, input_json))
    }

    /// `pre_tool` hooks for a call (GRAFT-0018): `Err` when one blocks it or
    /// fails (fail closed, GRAFT-0033), else the reasons of hooks that ask a
    /// person (GRAFT-0184); a later hook's block still wins.
    fn pre_tool_hooks(
        &self,
        id: &str,
        name: &str,
        input_json: &str,
        emit: &mut dyn FnMut(&Event),
    ) -> Result<Vec<String>, ToolOutput> {
        let mut hook_asks: Vec<String> = Vec::new();
        for hook in self.config.hooks.iter().filter(|h| h.matches(HookEvent::PreTool, name)) {
            match hook.run_in(
                &self.hook_env(),
                &self.config.shell,
                &self.config.workspace,
                HookEvent::PreTool,
                name,
                input_json,
                None,
                &self.config.cancel,
            ) {
                HookResult::Ok | HookResult::Context(_) => {}
                HookResult::Ask(reason) => hook_asks.push(reason),
                HookResult::Feedback(reason) => {
                    emit(&resolved(id, "deny", "hook"));
                    return Err(ToolOutput::failed(
                        ToolErrorKind::Denied,
                        format!("Blocked by a pre_tool hook: {reason}"),
                    ));
                }
                // Fail closed (GRAFT-0033): a guard that cannot run must not wave the call through.
                HookResult::Failed(msg) => {
                    emit(&Event::Warning { message: msg.clone() });
                    emit(&resolved(id, "deny", "hook"));
                    return Err(ToolOutput::failed(
                        ToolErrorKind::Denied,
                        format!("Blocked: a pre_tool hook failed ({msg}), so the call was not run."),
                    ));
                }
            }
        }
        Ok(hook_asks)
    }

    /// `post_tool` hooks for a call (GRAFT-0018): exit 2 appends feedback to
    /// `output`; other failures are warnings.
    fn post_tool_hooks(&self, name: &str, input_json: &str, output: &mut ToolOutput, emit: &mut dyn FnMut(&Event)) {
        for hook in self.config.hooks.iter().filter(|h| h.matches(HookEvent::PostTool, name)) {
            match hook.run_in(
                &self.hook_env(),
                &self.config.shell,
                &self.config.workspace,
                HookEvent::PostTool,
                name,
                input_json,
                Some(&output.content),
                &self.config.cancel,
            ) {
                HookResult::Ok | HookResult::Context(_) | HookResult::Ask(_) => {}
                HookResult::Feedback(feedback) => {
                    output.content.push_str(&format!("\n\nFeedback from a post_tool hook:\n{feedback}"));
                }
                HookResult::Failed(msg) => emit(&Event::Warning { message: msg }),
            }
        }
    }

    /// Everything that runs after a tool did, in call order: post_tool hooks,
    /// read-before-edit tracking, nested instructions and undo snapshots.
    #[allow(clippy::too_many_arguments)]
    fn complete_call(
        &self,
        session: &mut Session,
        state: &mut RunState,
        name: &str,
        ready: Ready<'_>,
        ran: Ran,
        emit: &mut dyn FnMut(&Event),
    ) -> ToolOutput {
        let Ready { file, input_json, watch, .. } = ready;
        let Ran { mut output, snapshots, mtime } = ran;
        let own = file.as_ref().map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()));
        self.post_tool_hooks(name, &input_json, &mut output, emit);
        if let Some(path) = file
            && !output.is_error
        {
            // After a read, or after our own write, the model's view matches the
            // disk as it was when the tool ran (review fix 272).
            let path = path.canonicalize().unwrap_or(path);
            if let Some(extra) =
                crate::prompt::nested_instructions(&self.config.workspace, &path, &mut state.instructions)
            {
                output.content.push_str(&extra);
            }
            state.seen.insert(path, mtime);
        }
        if let Some((by, mut before)) = watch {
            // The call's own file is judged against its mtime right after the tool
            // ran, so only a hook's rewrite of it counts (GRAFT-0185).
            before.retain(|(p, _)| Some(p) != own.as_ref());
            let own = own.as_deref().filter(|_| !output.is_error).map(|p| (p, mtime));
            if let Some(note) = crate::changed_reads::note(&before, own, &self.config.workspace, by) {
                output.content.push_str(&note);
            }
        }
        for snap in snapshots {
            if let Err(e) = session.record_original(&snap.path, snap.original.as_deref()) {
                emit(&Event::Warning { message: format!("could not back up {} for undo: {e}", snap.path.display()) });
            }
        }
        output
    }

    /// `compact_at` (GRAFT-0168) as this turn uses it. A value no compaction can
    /// get under (the system prompt and tool definitions alone, plus
    /// [`COMPACT_AT_HEADROOM`]) would compact every turn until the thrash
    /// breaker stops the run (M6 review fix), so it is ignored with one
    /// warning per run (`warned`) and the window rule applies. `specs` are the
    /// tools the turn sent, so the floor follows tools added during the run.
    fn effective_compact_at(
        &self,
        system: &str,
        specs: &[ToolSpec],
        depth: u32,
        warned: &mut bool,
        emit: &mut dyn FnMut(&Event),
    ) -> Option<u64> {
        let cap = self.config.compact_at?;
        self.config.context_window?;
        let est = crate::context::estimate_tokens;
        let fixed = (est(system) + est(&serde_json::to_string(specs).unwrap_or_default())) as u64;
        let floor = fixed + COMPACT_AT_HEADROOM;
        if cap >= floor {
            return Some(cap);
        }
        if depth == 0 && !std::mem::replace(warned, true) {
            emit(&Event::Warning {
                message: format!(
                    "compact_at = {cap} is ignored: the system prompt and tool definitions alone use ~{fixed} \
                     tokens, so every turn would compact; set it to at least {floor}. Compacting at 80% of the \
                     context window instead"
                ),
            });
        }
        None
    }

    /// What [`Ready::watch`] holds for this call (GRAFT-0185): `None` unless
    /// `report_changed_files` is on and the call runs a shell command (`bash`,
    /// a custom command tool) or a `post_tool` hook matches it.
    fn watch_reads(
        &self,
        state: &RunState,
        name: &str,
        input: &Value,
        tool: &dyn Tool,
    ) -> Option<(&'static str, crate::changed_reads::Fresh)> {
        if !self.config.report_changed_files {
            return None;
        }
        let shell = name == "bash" || tool.action(input).tool == "bash";
        let hook = self.config.hooks.iter().any(|h| h.matches(HookEvent::PostTool, name));
        let by = match (shell, hook) {
            (true, true) => "this command or a post_tool hook",
            (true, false) => "this command",
            (false, true) => "a post_tool hook",
            (false, false) => return None,
        };
        Some((by, crate::changed_reads::fresh(&state.seen)))
    }

    /// What a call means to the verify gate (GRAFT-0162), judged on what the
    /// tool does, not its name (C3 review fix): a custom `[[tools]]` tool runs
    /// its expanded command with bash semantics, so it is classified as that
    /// command; an MCP tool's effects are unknown, so it counts as a change
    /// (fail closed) and never as a verification.
    fn gate_kind(&self, name: &str, input: &Value, known: &[&str]) -> crate::verify_gate::Kind {
        if name.starts_with("mcp__") {
            return crate::verify_gate::Kind::External;
        }
        if name != "bash" {
            let edit = self.toolkit.edit_format.as_ref();
            if let Some(tool) = self.all_tools().iter().find(|t| t.spec(edit).name == name) {
                let action = tool.action(input);
                if action.tool == "bash" {
                    let command = serde_json::json!({ "command": action.resource });
                    return crate::verify_gate::classify("bash", &command, known);
                }
            }
        }
        crate::verify_gate::classify(name, input, known)
    }

    /// The saved-notes block, when memory is on and has notes (GRAFT-0170). A
    /// store that can't be read is a warning: the session goes on without notes.
    fn memory_notes(&self, emit: &mut dyn FnMut(&Event)) -> Option<String> {
        match self.config.memory.as_ref()?.notes_block() {
            Ok(notes) => notes,
            Err(e) => {
                emit(&Event::Warning { message: format!("saved notes not shown: {e}") });
                None
            }
        }
    }

    fn save(&self, session: &mut Session, emit: &mut dyn FnMut(&Event)) {
        match session.save() {
            Ok(()) => session.too_large_to_save = false,
            // Too large to resume: said once, not after every turn (SPEC-0004 AC63).
            Err(e) if e.kind() == std::io::ErrorKind::FileTooLarge => {
                if !std::mem::replace(&mut session.too_large_to_save, true) {
                    emit(&Event::Warning { message: format!("could not save session: {e}") });
                }
            }
            Err(e) => emit(&Event::Warning { message: format!("could not save session: {e}") }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        session: &mut Session,
        depth: u32,
        emit: &mut dyn FnMut(&Event),
        status: Status,
        turns: u32,
        usage: Usage,
        final_text: String,
    ) -> Outcome {
        self.save(session, emit);
        // A subagent's end is not the session's: session_end hooks run once,
        // when the top-level run ends (review fix, iteration 704, SPEC-0005 AC115).
        for hook in self.config.hooks.iter().filter(|h| depth == 0 && h.event == HookEvent::SessionEnd) {
            if let HookResult::Failed(msg) = hook.run_in(
                &self.hook_env(),
                &self.config.shell,
                &self.config.workspace,
                HookEvent::SessionEnd,
                "",
                "{}",
                None,
                &self.config.cancel,
            ) {
                emit(&Event::Warning { message: msg });
            }
        }
        // What the run changed (GRAFT-0063), for headless consumers and evaluations.
        if let Some(start) = session.run_start.take()
            && let (Some(first), Some(last)) = (session.checkpoints.get(start), session.checkpoints.last())
            && first.commit != last.commit
            && let Ok(cp) = crate::checkpoint::Checkpoints::open(&self.config.workspace)
            && let Ok(files) = cp.changed_files(&first.commit, &last.commit)
        {
            emit(&Event::FilesChanged { files });
        }
        let (ok, reason) = match &status {
            Status::Done => (true, None),
            Status::Stopped(r) | Status::Failed(r) => (false, Some(r.clone())),
        };
        emit(&Event::SessionFinished {
            ok,
            reason,
            turns,
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cached_input_tokens: usage.cached_input_tokens,
        });
        Outcome { status, turns, usage, final_text }
    }
}

#[cfg(test)]
mod protected_path_tests {
    use super::Agent;
    use std::path::Path;

    // GRAFT-0127: protected paths ignore case where the file system does.
    #[test]
    fn protected_paths_fold_case_when_the_file_system_does() {
        let root = Path::new("/w/Repo");
        for p in
            ["/w/Repo/.GIT/config", "/w/repo/.Github/Workflows/ci.yml", "/w/Repo/src/agents.md", "/w/Repo/.MCP.json"]
        {
            assert!(Agent::protected_path(root, Path::new(p), true), "{p}");
            assert!(!Agent::protected_path(root, Path::new(p), false), "{p} is a different file on Linux");
        }
        assert!(Agent::protected_path(root, Path::new("/w/Repo/.git/config"), false));
        // GRAFT-0176: a worktree's `.git` pointer file.
        assert!(Agent::protected_path(root, Path::new("/w/Repo/.git"), false));
        assert!(Agent::protected_path(root, Path::new("/w/Repo/docs/AGENTS.md"), false));
        assert!(!Agent::protected_path(root, Path::new("/w/Repo/src/main.rs"), true));
        // Windows separators.
        assert!(Agent::protected_path(Path::new("C:\\w\\Repo"), Path::new("C:\\w\\repo\\.Claude\\x.json"), true));
    }

    // SPEC-0006 AC295: `.git` is protected at any depth (a nested repository),
    // `.oxgraft` only at the root.
    #[test]
    fn nested_git_directories_are_protected() {
        let root = Path::new("/w/Repo");
        for p in ["/w/Repo/vendor/lib/.git/config", "/w/Repo/a/b/.git/hooks/pre-commit", "/w/Repo/sub/.git"] {
            assert!(Agent::protected_path(root, Path::new(p), false), "{p}");
        }
        for p in ["/w/Repo/src/.oxgraft/x", "/w/Repo/a.git/config", "/w/Repo/.gitignore", "/w/Repo/x/.github/y"] {
            assert!(!Agent::protected_path(root, Path::new(p), false), "{p}");
        }
    }
}

#[cfg(test)]
mod loop_guard_tests {
    use super::{forget_pushes, repeating_cycle};
    use serde_json::Value;

    fn check(seq: &str) -> Option<usize> {
        let calls: Vec<char> = seq.chars().collect();
        let (next, recent) = calls.split_last().unwrap();
        repeating_cycle(recent, next)
    }

    // SPEC-0003 AC51 (review fix 279): the keys of batch calls that never ran
    // are taken back; evicted ones are left alone.
    #[test]
    fn forgets_the_keys_of_calls_that_never_ran() {
        let key = |i: u64| ("read".to_string(), serde_json::json!(i));
        // Pushes 0..6, the window holds the last four (2, 3, 4, 5).
        let mut recent: Vec<(String, Value)> = (2..6).map(key).collect();
        forget_pushes(&mut recent, 6, &[5, 3, 1]);
        assert_eq!(recent, vec![key(2), key(4)]);
        forget_pushes(&mut recent, 6, &[]);
        assert_eq!(recent.len(), 2);
    }

    // GRAFT-0151, SPEC-0003 AC2: cycles of 2-4 calls repeated three times.
    #[test]
    fn finds_repeating_cycles() {
        assert_eq!(check("ababab"), Some(2));
        assert_eq!(check("xyababab"), Some(2), "only the tail counts");
        assert_eq!(check("abcabcabc"), Some(3));
        assert_eq!(check("aabbaabbaabb"), Some(4));
        assert_eq!(check("abcdabcdabcd"), Some(4));
        assert_eq!(check("ababa"), None, "two and a half repeats");
        assert_eq!(check("ababac"), None);
        assert_eq!(check("abcabcabd"), None);
        assert_eq!(check("aaaaaa"), None, "identical calls are the other guard's job");
        assert_eq!(check("abcdeabcdeabcde"), None, "period 5 is not checked");
        assert_eq!(check("a"), None);
    }
}

#[cfg(test)]
mod hook_ask_tests {
    use super::*;

    struct Person;

    impl Approver for Person {
        fn approve(&self, _: &str, _: &Action, _: &Value) -> Answer {
            Answer::No
        }
        fn approve_hook(&self, _: &str, _: &Action, _: &Value, reason: &str) -> Answer {
            if reason == "ok" { Answer::Yes } else { Answer::No }
        }
        fn is_person(&self) -> bool {
            true
        }
    }

    // GRAFT-0184, SPEC-0005 AC49: a writing subagent's hook questions go to the
    // person answering the parent's prompts; no fixed rule approves them.
    #[test]
    fn writing_subagents_pass_a_hooks_question_to_the_person() {
        let action = Action { tool: "bash".into(), resource: "deploy".into() };
        let input = serde_json::json!({"command": "deploy"});
        let writer = WriterApprover { parent: &Person };
        assert_eq!(writer.approve_hook("bash", &action, &input, "ok"), Answer::Yes);
        let unattended = Fixed(Answer::Yes);
        let writer = WriterApprover { parent: &unattended };
        assert_eq!(writer.approve_hook("bash", &action, &input, "ok"), Answer::No);
        assert_eq!(Fixed(Answer::Yes).approve_hook("bash", &action, &input, "ok"), Answer::No);
    }
}

#[cfg(test)]
mod checkpoint_off_tests {
    use super::*;

    // SPEC-0006 AC352 (review-regress3 6, iteration 697): a checkpoint that
    // timed out switches checkpoints off at once; other failures are still
    // retried until three in a row (SPEC-0004 AC73).
    #[test]
    fn a_timed_out_checkpoint_switches_checkpoints_off_at_once() {
        assert!(checkpoints_off(1, true));
        assert!(!checkpoints_off(1, false) && !checkpoints_off(2, false));
        assert!(checkpoints_off(CHECKPOINT_FAILURES_OFF, false));
    }
}

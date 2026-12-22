//! Config resolution (SPEC-0004): flags → env → workspace → user → defaults.

use std::path::{Path, PathBuf};

use std::collections::BTreeMap;

use oxgraft_core::hooks::Hook;
use oxgraft_tools::lsp::LspServerConfig;
use oxgraft_tools::mcp::ServerConfig;

use crate::trust;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub model: Option<String>,
    pub profile: Option<String>,
    pub effort: Option<String>,
    pub max_turns: Option<u32>,
    pub max_tokens: Option<u32>,
    /// Stop a run when input + output tokens exceed this.
    pub max_session_tokens: Option<u64>,
    /// Run after any turn that changed files (e.g. "cargo check"); failures go back to the model.
    pub verify_command: Option<String>,
    /// After this many file changes with no test or build run, refuse more until the model verifies (0: off).
    pub verify_gate: Option<u32>,
    /// Warn the model, then stop the run, after this many tool results in a row
    /// that repeat results already seen in the run (GRAFT-0192, trial; 0: off).
    pub stale_results_stop: Option<u32>,
    /// Model context window in tokens (compaction at 80%); 0 disables compaction.
    pub context_window: Option<u64>,
    /// Stream model output as it is written (default true).
    pub stream: Option<bool>,
    /// Adaptive thinking for Anthropic models that support it (default true).
    pub thinking: Option<bool>,
    /// Ring the terminal bell when a task that took 30 s or more finishes (default true).
    pub bell: Option<bool>,
    /// Show a live "thinking… 12s" line on a terminal while the model works (default true).
    pub thinking_indicator: Option<bool>,
    /// How much runs without asking: read-only, suggest (default), auto-edit, full-auto.
    pub approval_mode: Option<String>,
    /// Extra standing instructions appended to the system prompt.
    pub instructions: Option<String>,
    /// Model for the read-only `task` subagent, e.g. a cheaper one (`haiku`).
    pub subagent_model: Option<String>,
    /// Snapshot the workspace after each changing turn (default true).
    pub checkpoints: Option<bool>,
    /// Keep the system prompt byte-stable across a session's turns; changed
    /// AGENTS.md and other instruction files arrive as a diff with the next
    /// message (GRAFT-0160, trial; default false).
    pub pin_system_prompt: Option<bool>,
    /// Keep MCP tool schemas out of requests until the model finds them with
    /// `tool_search` (GRAFT-0167, trial; default false).
    pub defer_mcp_tools: Option<bool>,
    /// With `defer_mcp_tools`: send a catalog of at most 10 MCP tools whose
    /// schemas total at most this many bytes whole, without `tool_search`
    /// (GRAFT-0203, trial; default 8192; 0 always defers).
    pub defer_mcp_tools_eager_bytes: Option<u64>,
    /// Let `read` return PNG, JPEG, GIF and WebP files as images the model sees
    /// (GRAFT-0181, trial; default false).
    pub read_images: Option<bool>,
    /// Compact at this many tokens even when 80% of the window is further away
    /// (GRAFT-0168, trial; 0 or unset: 80% of the window only).
    pub compact_at: Option<u64>,
    /// Ask the model to verify from a clean state when no verify_command is
    /// set (GRAFT-0171, trial; default false).
    pub verify_prompt: Option<bool>,
    /// Run consecutive read-only tool calls of one reply concurrently when
    /// none needs an approval prompt (GRAFT-0173, trial; default false).
    pub parallel_reads: Option<bool>,
    /// Name the read files a `bash` command or `post_tool` hook changed on
    /// disk in its tool result (GRAFT-0185, trial; default false).
    pub report_changed_files: Option<bool>,
    /// Repair unambiguous tool-argument slips (a JSON string for an array,
    /// `"5"` for an integer, `cmd` for `command`) before a call is checked,
    /// and tell the model in the result (GRAFT-0204, trial; default false).
    pub argument_repair: Option<bool>,
    /// Have `grep` name the definition enclosing its hits in source files
    /// (`@@ in fn parse_header`; GRAFT-0189, trial; default false).
    pub grep_symbols: Option<bool>,
    /// Archive compacted history and offer the `recall` tool (GRAFT-0169,
    /// trial; default false).
    pub recall: Option<bool>,
    /// Carry cumulative lists of the files read and modified across every
    /// compaction (GRAFT-0209, trial; default false).
    pub compaction_file_lists: Option<bool>,
    /// Offer the `remember` tool: the model proposes short notes, the user
    /// approves each one, and saved notes open later sessions (GRAFT-0170,
    /// trial; default false). User config or trusted workspaces only.
    pub memory: Option<bool>,
    /// Where notes are kept: "workspace" (default, one list per workspace) or
    /// "global" (one list for every workspace).
    pub memory_scope: Option<String>,
    /// After a successful `edit` or `write` of a file a configured language
    /// server handles, append that file's errors to the result (GRAFT-0175,
    /// trial; default false). User config or trusted workspaces only.
    pub diagnostics_after_edit: Option<bool>,
    /// How long to wait for those errors, in milliseconds (default 2000, 100-10000).
    pub diagnostics_after_edit_ms: Option<u64>,
    /// Hosts sandboxed shell commands may reach through Oxgraft's egress proxy
    /// (GRAFT-0174): `["crates.io", "*.npmjs.org"]`. Empty (the default): no
    /// network in the sandbox. User config, or a trusted workspace (which adds
    /// to the user's list); an untrusted workspace can't widen it.
    pub sandbox_network: Option<Vec<String>>,
    /// Let the `task` tool start writing subagents in their own git worktree
    /// (`isolation: "worktree"`, GRAFT-0176, trial; default false). User config
    /// or trusted workspaces only.
    pub writing_subagents: Option<bool>,
    /// When a sandboxed command fails because the sandbox refused a write or a
    /// host, offer to re-run it with exactly that path or host allowed, once or
    /// for the session; only a person at the prompt can approve (GRAFT-0178,
    /// trial; default false). User config or trusted workspaces only.
    pub sandbox_expansion: Option<bool>,
    /// Give each session a scratchpad directory outside the workspace, in the
    /// user data dir, that sandboxed commands may write (GRAFT-0205, trial;
    /// default false). User config or trusted workspaces only.
    pub scratchpad: Option<bool>,
    /// Hide credential stores (`~/.ssh`, `~/.aws`, `~/.gnupg`, …) and
    /// workspace `.env` / `.env.*` files from sandboxed shell commands
    /// (GRAFT-0212, trial; default false). Any config may turn it on; only
    /// the user config or a trusted workspace may turn it off.
    pub sandbox_hide_credentials: Option<bool>,
    /// In `chat`, stop what foreground shell commands left running in their
    /// process group (`server &`, `nohup … &`) when the session ends
    /// (GRAFT-0211, trial; default false). User config or trusted workspaces only.
    pub stop_leftovers: Option<bool>,
    /// With the `git_history_rails` approval strategy (GRAFT-0215, trial):
    /// also ask before any push that names `main`, `master` or `release/*`,
    /// even without force (default false). Any config may turn it on; only
    /// the user config or a trusted workspace may turn it off.
    pub git_rails_protected_push: Option<bool>,
    /// Refuse shell commands in a run where nobody approves each one
    /// (`--yes`, `full-auto`, `bash` allow rules, `allow_all`) unless an OS
    /// sandbox confines them or the profile declares an outer one (ADR 0020,
    /// SPEC-0006 AC435; default false: only warn). Any config may turn it on;
    /// only the user config or a trusted workspace may turn it off.
    pub unattended_requires_sandbox: Option<bool>,
    /// Before the model finishes a turn that changed files, send it a short
    /// self-review checklist once (GRAFT-0179, trial; default false): `true`
    /// for the built-in list, or the path of a checklist file (at most 4 KiB).
    /// A workspace's path is used only when the workspace is trusted.
    pub finish_checklist: Option<ChecklistSetting>,
    /// When the token budget or the turn limit stops a run, ask the model once,
    /// with no tool run, for a short wrap-up answer; the run stays stopped
    /// (GRAFT-0191, trial; default false).
    pub wrap_up_on_limit: Option<bool>,
    /// After each turn's tool results, show the model one `[meter]` line:
    /// turn, context, tokens, budget, cost, elapsed (GRAFT-0197, trial;
    /// default false). A profile can also turn it on.
    pub turn_meter: Option<bool>,
    /// The model's price in USD per million tokens, for the meter's cost:
    /// `price = { input = 3.0, output = 15.0, cached_input = 0.3 }`.
    pub price: Option<oxgraft_core::turn_meter::Price>,
    /// `[provider] fallback = ["provider/model", …]` (GRAFT-0200, trial; empty
    /// by default). User config or trusted workspaces only. Its
    /// `headers_command` keys (GRAFT-0214) are read from the user config only.
    pub provider: Option<ProviderSection>,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    /// MCP servers to start (name -> command). Workspace entries need trust.
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, ServerConfig>,
    /// Language servers for the `diagnostics` tool (GRAFT-0165). Read from the
    /// user config only, never from a workspace, trusted or not.
    #[serde(default)]
    pub lsp_servers: BTreeMap<String, LspServerConfig>,
    /// Extra approval rules: `[[rules]] tool = "bash", resource = "cargo *", decision = "allow"`.
    #[serde(default)]
    pub rules: Vec<RuleConfig>,
    /// User config only: workspaces whose own hooks and MCP servers may run.
    #[serde(default)]
    pub trusted_workspaces: Vec<String>,
    /// Declarative shell-backed tools (GRAFT-0166): `[[tools]] name, description,
    /// command = "make migrate DB={db}"`, `[tools.params]`. Workspace entries need trust.
    #[serde(default)]
    pub tools: Vec<oxgraft_tools::custom::ToolDef>,
}

/// The `[provider]` table (GRAFT-0200).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderSection {
    /// Models to try, in order, when the configured one fails with a rate
    /// limit, overload, server error, quota or refused key.
    pub fallback: Option<Vec<String>>,
    /// GRAFT-0214: a program and its arguments, run without a shell, whose
    /// `Name: value` output lines are added to every request to the
    /// `headers_providers`. User config only.
    pub headers_command: Option<CommandSetting>,
    /// The provider ids whose requests get the helper's headers (required
    /// with `headers_command`).
    pub headers_providers: Option<Vec<String>>,
    /// How long the helper's headers are reused, in seconds (default 300;
    /// 0: run it for every request). A 401 or 403 runs it again early.
    pub headers_ttl_secs: Option<u64>,
}

impl ProviderSection {
    /// Whether any GRAFT-0214 key is set.
    fn has_headers(&self) -> bool {
        self.headers_command.is_some() || self.headers_providers.is_some() || self.headers_ttl_secs.is_some()
    }
}

/// `headers_command = ["program", "arg", …]`; a plain string is refused
/// with an explanation, as it would need a shell (GRAFT-0214).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum CommandSetting {
    Argv(Vec<String>),
    Text(String),
}

/// `[provider] headers_command` as resolved from the user config (GRAFT-0214).
#[derive(Clone, PartialEq, Eq)]
pub struct HeadersSetting {
    pub argv: Vec<String>,
    pub providers: Vec<String>,
    pub ttl_secs: u64,
}

/// The program only: an argument could be a secret.
impl std::fmt::Debug for HeadersSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadersSetting")
            .field("program", &self.argv.first())
            .field("providers", &self.providers)
            .field("ttl_secs", &self.ttl_secs)
            .finish_non_exhaustive()
    }
}

/// Check the user config's `headers_command` keys (GRAFT-0214): a list, not a
/// shell string; at least one provider, each one that can take the headers.
fn headers_setting(section: &ProviderSection) -> Result<Option<HeadersSetting>, String> {
    let argv = match &section.headers_command {
        None if section.headers_providers.is_some() || section.headers_ttl_secs.is_some() => {
            return Err("`[provider] headers_providers` and `headers_ttl_secs` need `headers_command`".into());
        }
        None => return Ok(None),
        // The string is not echoed: an argument could be a secret.
        Some(CommandSetting::Text(_)) => {
            return Err("`[provider] headers_command` must be a list (a program and its arguments, run without a \
                        shell), not a string: write [\"/path/to/helper\", \"--flag\"], or [\"sh\", \"-c\", \"…\"] \
                        if you want a shell"
                .into());
        }
        Some(CommandSetting::Argv(argv)) => argv.clone(),
    };
    if argv.first().is_none_or(|p| p.trim().is_empty()) {
        return Err("`[provider] headers_command` needs a program: [\"/path/to/helper\", \"arg\", …]".into());
    }
    let providers: Vec<String> = section
        .headers_providers
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if providers.is_empty() {
        return Err(
            "`[provider] headers_command` needs `headers_providers`, the providers whose requests get its headers \
             (e.g. [\"anthropic\"]): no other provider ever sees them"
                .into(),
        );
    }
    for p in &providers {
        if p == oxgraft_providers::bedrock::ID || p == oxgraft_providers::vertex::ID {
            return Err(format!(
                "`[provider] headers_providers`: `{p}` can't take helper headers (it signs its requests or fetches \
                 its own token); use the anthropic or an OpenAI-compatible provider for a gateway"
            ));
        }
        if !oxgraft_providers::headers::supported(p) {
            return Err(format!(
                "`[provider] headers_providers`: unknown provider `{p}` (anthropic or an OpenAI-compatible preset \
                 such as openai, openrouter, compatible)"
            ));
        }
    }
    let ttl_secs = section.headers_ttl_secs.unwrap_or(oxgraft_providers::headers::DEFAULT_TTL.as_secs());
    Ok(Some(HeadersSetting { argv, providers, ttl_secs }))
}

impl Config {
    /// The helper for `[provider] headers_command`, built once per run and
    /// shared by every provider it names (GRAFT-0214). It is not run here.
    pub fn headers_command(
        &self,
        workspace: &Path,
    ) -> Result<Option<std::sync::Arc<oxgraft_providers::headers::HeadersCommand>>, String> {
        let Some(h) = &self.headers else { return Ok(None) };
        oxgraft_providers::headers::HeadersCommand::new(
            h.argv.clone(),
            h.providers.clone(),
            std::time::Duration::from_secs(h.ttl_secs),
            Some(workspace),
        )
        .map(|h| Some(std::sync::Arc::new(h)))
        .map_err(|e| e.message)
    }
}

/// `finish_checklist = true | false | "path/to/checklist.md"` (GRAFT-0179).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum ChecklistSetting {
    On(bool),
    File(String),
}

#[derive(Debug, Clone)]
pub struct Config {
    pub model: Option<String>,
    pub profile: String,
    pub effort: Option<String>,
    pub max_turns: u32,
    pub max_tokens: u32,
    pub max_session_tokens: Option<u64>,
    pub verify_command: Option<String>,
    /// GRAFT-0162: unverified file changes allowed before checks are required.
    pub verify_gate: Option<u32>,
    /// GRAFT-0192: stale tool results in a row before the run stops.
    pub stale_results_stop: Option<u32>,
    pub context_window: Option<u64>,
    /// No layer set `context_window` (so a provider-specific default may apply).
    pub context_window_default: bool,
    pub stream: bool,
    pub thinking: bool,
    pub bell: bool,
    pub thinking_indicator: bool,
    pub approval_mode: String,
    /// Instructions from every config layer, in order (user, workspace, flags).
    pub instructions: Vec<String>,
    pub subagent_model: Option<String>,
    pub checkpoints: bool,
    pub pin_system_prompt: bool,
    pub defer_mcp_tools: bool,
    pub defer_mcp_tools_eager_bytes: u64,
    pub read_images: bool,
    pub compact_at: Option<u64>,
    pub verify_prompt: bool,
    pub parallel_reads: bool,
    pub report_changed_files: bool,
    /// GRAFT-0204: repair tool-argument slips before validation.
    pub argument_repair: bool,
    /// GRAFT-0189: `grep` names the definition enclosing its hits.
    pub grep_symbols: bool,
    pub recall: bool,
    /// GRAFT-0209: file lists carried across compactions.
    pub compaction_file_lists: bool,
    /// GRAFT-0170: the `remember` tool and saved notes.
    pub memory: bool,
    /// Notes are kept in one global list rather than per workspace.
    pub memory_global: bool,
    /// GRAFT-0175: errors from the file's language server after edits.
    pub diagnostics_after_edit: bool,
    pub diagnostics_after_edit_ms: u64,
    /// GRAFT-0174: normalized `sandbox_network` hosts from the user config and a trusted workspace.
    pub sandbox_network: Vec<String>,
    /// GRAFT-0176: `task` may run writing subagents in worktrees.
    pub writing_subagents: bool,
    /// GRAFT-0178: offer a one-command sandbox expansion on a denial.
    pub sandbox_expansion: bool,
    /// GRAFT-0205: a per-session scratchpad outside the workspace.
    pub scratchpad: bool,
    /// GRAFT-0212: sandboxed commands can't read credential stores or `.env` files.
    pub sandbox_hide_credentials: bool,
    /// GRAFT-0211: `chat` stops foreground commands' leftovers at session end.
    pub stop_leftovers: bool,
    /// GRAFT-0215: `git_history_rails` also asks before pushes to protected branches.
    pub git_rails_protected_push: bool,
    /// SPEC-0006 AC435: unattended shell commands without a sandbox are refused, not only warned about.
    pub unattended_requires_sandbox: bool,
    /// GRAFT-0179: the pre-finish checklist, loaded (`None`: off).
    pub finish_checklist: Option<oxgraft_core::finish_checklist::Checklist>,
    /// Where a checklist file came from, for `oxgraft config`.
    pub finish_checklist_file: Option<PathBuf>,
    /// GRAFT-0191: a wrap-up answer when a limit stops the run.
    pub wrap_up_on_limit: bool,
    /// GRAFT-0197: the turn meter (a profile may also turn it on).
    pub turn_meter: bool,
    pub price: Option<oxgraft_core::turn_meter::Price>,
    /// GRAFT-0200: the models to fall back to, in order (empty: fail as before).
    pub fallback: Vec<String>,
    /// GRAFT-0214: `[provider] headers_command`, from the user config only.
    pub headers: Option<HeadersSetting>,
    pub hooks: Vec<Hook>,
    pub mcp_servers: BTreeMap<String, ServerConfig>,
    pub lsp_servers: BTreeMap<String, LspServerConfig>,
    pub rules: Vec<oxgraft_strategies::approval::Rule>,
    /// Validated custom tools from the user config and a trusted workspace.
    pub custom_tools: Vec<oxgraft_tools::custom::CustomTool>,
    pub warnings: Vec<String>,
    pub sources: Vec<String>,
    /// The workspace is listed in the user config's `trusted_workspaces`.
    pub trusted: bool,
    /// How to trust this workspace, for messages naming what stays off until
    /// it is (SPEC-0005 AC195): it always names `oxgraft trust`.
    pub trust_hint: String,
}

pub fn user_config_path() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(x).join("oxgraft").join("config.toml"));
    }
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA")
    {
        return Some(PathBuf::from(appdata).join("oxgraft").join("config.toml"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("oxgraft").join("config.toml"))
}

/// Largest config file (`config.toml`, `.mcp.json`) Oxgraft reads.
pub(crate) const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// A config file's text: `None` when it doesn't exist, an error when it is not
/// a regular file (a FIFO or device, which would block, SPEC-0004 AC55), is
/// over [`MAX_CONFIG_BYTES`] or can't be read.
pub(crate) fn read_text(path: &Path) -> Result<Option<String>, String> {
    use oxgraft_tools::util::{ReadSkip, read_regular};
    match read_regular(path, MAX_CONFIG_BYTES) {
        Ok(text) => Ok(Some(text)),
        Err(ReadSkip::Missing) => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn read(path: &Path) -> Result<Option<FileConfig>, String> {
    match read_text(path)? {
        Some(text) => toml::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        None => Ok(None),
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// A numeric `OXGRAFT_*` variable: unset or empty is `None`; anything that
/// isn't a whole number in range is an error naming the variable
/// (SPEC-0004 AC80).
fn env_number<T: std::str::FromStr>(name: &str) -> Result<Option<T>, String> {
    let Some(v) = env(name) else { return Ok(None) };
    v.trim().parse().map(Some).map_err(|_| {
        format!(
            "{name}=`{}` is not a whole number (or is out of range): give digits only, \
             such as {name}=200000, or unset it",
            v.trim()
        )
    })
}

/// A yes/no `OXGRAFT_*` variable (SPEC-0004 AC80).
fn env_bool(name: &str) -> Result<Option<bool>, String> {
    let Some(v) = env(name) else { return Ok(None) };
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(Some(true)),
        "0" | "false" | "no" | "off" => Ok(Some(false)),
        _ => Err(format!("{name}=`{}` is not one of: true, false, 1, 0, yes, no, on, off", v.trim())),
    }
}

pub struct Flags<'a> {
    pub instructions: Option<&'a str>,
    pub model: Option<&'a str>,
    pub profile: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub max_turns: Option<u32>,
    pub approval_mode: Option<&'a str>,
}

fn same_dir(a: &str, b: &Path) -> bool {
    Path::new(a).canonicalize().map(|a| a == b).unwrap_or(false)
}

pub fn resolve(workspace: &Path, flags: &Flags<'_>) -> Result<Config, String> {
    let mut cfg = Config {
        model: None,
        profile: "auto".into(),
        effort: Some("high".into()),
        max_turns: 50,
        max_tokens: 16_000,
        max_session_tokens: None,
        verify_command: None,
        verify_gate: None,
        stale_results_stop: None,
        context_window: Some(200_000),
        context_window_default: true,
        stream: true,
        thinking: true,
        bell: true,
        thinking_indicator: true,
        approval_mode: "suggest".into(),
        instructions: Vec::new(),
        subagent_model: None,
        checkpoints: true,
        pin_system_prompt: false,
        defer_mcp_tools: false,
        defer_mcp_tools_eager_bytes: oxgraft_core::deferred::EAGER_MAX_BYTES,
        read_images: false,
        compact_at: None,
        verify_prompt: false,
        parallel_reads: false,
        report_changed_files: false,
        argument_repair: false,
        grep_symbols: false,
        recall: false,
        compaction_file_lists: false,
        memory: false,
        memory_global: false,
        diagnostics_after_edit: false,
        diagnostics_after_edit_ms: oxgraft_tools::lsp::AFTER_EDIT_DEFAULT_MS,
        sandbox_network: Vec::new(),
        writing_subagents: false,
        sandbox_expansion: false,
        scratchpad: false,
        sandbox_hide_credentials: false,
        stop_leftovers: false,
        git_rails_protected_push: false,
        unattended_requires_sandbox: false,
        finish_checklist: None,
        finish_checklist_file: None,
        wrap_up_on_limit: false,
        turn_meter: false,
        price: None,
        fallback: Vec::new(),
        headers: None,
        hooks: Vec::new(),
        mcp_servers: BTreeMap::new(),
        lsp_servers: BTreeMap::new(),
        rules: Vec::new(),
        custom_tools: Vec::new(),
        warnings: Vec::new(),
        sources: Vec::new(),
        trusted: false,
        trust_hint: String::new(),
    };

    // Read by the providers, which fall back to their default on a bad value;
    // checked here so a typo is an error, like the other variables (AC80).
    env_number::<u64>("OXGRAFT_STREAM_MAX_SECS")?;
    let mut layers: Vec<(String, FileConfig)> = Vec::new();
    let mut trusted = Vec::new();
    let mut tool_defs: Vec<(String, oxgraft_tools::custom::ToolDef)> = Vec::new();
    if let Some(p) = user_config_path()
        && let Some(c) = read(&p)?
    {
        trusted = c.trusted_workspaces.clone();
        cfg.hooks.extend(c.hooks.clone());
        cfg.mcp_servers.extend(c.mcp_servers.clone());
        cfg.lsp_servers.extend(c.lsp_servers.clone());
        check_examples(&c.rules).map_err(|e| format!("{}: {e}", p.display()))?;
        cfg.rules.extend(convert_rules(&c.rules, &mut cfg.warnings));
        tool_defs.extend(c.tools.iter().map(|t| (p.display().to_string(), t.clone())));
        if let Some(section) = &c.provider {
            cfg.headers = headers_setting(section).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        layers.push((p.display().to_string(), c));
    }
    // A worktree Oxgraft made inside a trusted repo (`run --worktree`) is trusted too.
    let trusted_root = trusted.iter().find_map(|t| {
        if same_dir(t, workspace) {
            return Some(workspace.to_path_buf());
        }
        Path::new(t).canonicalize().ok().filter(|root| workspace.starts_with(root.join(".oxgraft").join("worktrees")))
    });
    // GRAFT-0118: trust also needs the executable config to be what the user trusted
    // (a worktree is checked against the repository it came from).
    let listed = trusted_root.is_some();
    let is_trusted = match trusted_root {
        None => false,
        Some(root) => check_fingerprint(trust::store_path().as_deref(), &root, workspace, &mut cfg.warnings),
    };
    cfg.trusted = is_trusted;
    cfg.trust_hint = trust_hint(listed);
    let local_profiles = std::fs::read_dir(workspace.join("profiles"))
        .map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "toml")))
        .unwrap_or(false);
    if local_profiles && !is_trusted {
        cfg.warnings.push(
            "ignoring profiles/*.toml in this workspace (built-in profiles are used): workspace not trusted".into(),
        );
    }
    // Claude Code-style project MCP file (.mcp.json), honoured only for trusted workspaces.
    let mcp_json = read_text(&workspace.join(".mcp.json")).unwrap_or_else(|e| {
        cfg.warnings.push(format!("ignoring {e}"));
        None
    });
    if let Some(text) = mcp_json {
        #[derive(Deserialize)]
        struct McpJson {
            #[serde(rename = "mcpServers", default)]
            servers: BTreeMap<String, ServerConfig>,
        }
        match serde_json::from_str::<McpJson>(&text) {
            // SPEC-0005 AC78: `cwd` is for the user config only.
            Ok(m) if is_trusted => {
                if m.servers.values().any(|s| s.cwd.is_some()) {
                    cfg.warnings.push("ignoring `cwd` in .mcp.json: only the user config can set it".into());
                }
                cfg.mcp_servers.extend(m.servers.into_iter().map(|(n, s)| (n, ServerConfig { cwd: None, ..s })));
            }
            Ok(m) if !m.servers.is_empty() => cfg.warnings.push(format!(
                "ignoring {} MCP server(s) in .mcp.json: add this workspace to `trusted_workspaces` in your user config to enable them",
                m.servers.len()
            )),
            Ok(_) => {}
            Err(e) => cfg.warnings.push(format!(".mcp.json is invalid: {e}")),
        }
    }
    let ws_path = workspace.join(".oxgraft").join("config.toml");
    // The untrusted workspace layer, whose budgets may only lower what the
    // layers before it set (SPEC-0004 AC52).
    let mut tighten_only: Option<String> = None;
    if let Some(c) = read(&ws_path)? {
        // A repository's own hooks are code from whoever wrote the repo: run them only
        // for workspaces the user has trusted in their own config (GRAFT-0019).
        // SPEC-0005 AC78: `cwd = "workspace"` is the user's own opt-in, so a
        // workspace can't set it (it would mean nothing when trusted anyway).
        let cwd_hooks = c.hooks.iter().filter(|h| h.cwd.is_some()).count();
        let cwd_servers = c.mcp_servers.values().filter(|s| s.cwd.is_some()).count();
        if is_trusted && cwd_hooks + cwd_servers > 0 {
            cfg.warnings.push(format!(
                "ignoring `cwd` on {} hook(s) and {} MCP server(s) in {}: only the user config can set it",
                cwd_hooks,
                cwd_servers,
                ws_path.display()
            ));
        }
        if !c.hooks.is_empty() {
            if is_trusted {
                cfg.hooks.extend(c.hooks.iter().cloned().map(|h| Hook { cwd: None, ..h }));
            } else {
                cfg.warnings.push(format!(
                    "ignoring {} hook(s) in {}: add this workspace to `trusted_workspaces` in your user config to enable them",
                    c.hooks.len(),
                    ws_path.display()
                ));
            }
        }
        if !c.mcp_servers.is_empty() {
            if is_trusted {
                cfg.mcp_servers
                    .extend(c.mcp_servers.iter().map(|(n, s)| (n.clone(), ServerConfig { cwd: None, ..s.clone() })));
            } else {
                cfg.warnings.push(format!(
                    "ignoring {} MCP server(s) in {}: workspace not trusted",
                    c.mcp_servers.len(),
                    ws_path.display()
                ));
            }
        }
        // GRAFT-0165: a language server is a program Oxgraft starts by itself, so
        // only the user's own config names one; trust doesn't change that.
        if !c.lsp_servers.is_empty() {
            cfg.warnings.push(format!(
                "ignoring {} LSP server(s) in {}: language servers are read only from your user config",
                c.lsp_servers.len(),
                ws_path.display()
            ));
        }
        if !c.rules.is_empty() {
            if is_trusted {
                check_examples(&c.rules).map_err(|e| format!("{}: {e}", ws_path.display()))?;
                let rules = convert_rules(&c.rules, &mut cfg.warnings);
                cfg.rules.extend(rules);
            } else {
                cfg.warnings.push(format!(
                    "ignoring {} approval rule(s) in {}: workspace not trusted",
                    c.rules.len(),
                    ws_path.display()
                ));
            }
        }
        // Custom tools run shell commands the repository wrote (GRAFT-0166).
        if !c.tools.is_empty() {
            if is_trusted {
                tool_defs.extend(c.tools.iter().map(|t| (ws_path.display().to_string(), t.clone())));
            } else {
                cfg.warnings.push(format!(
                    "ignoring {} custom tool(s) in {}: workspace not trusted",
                    c.tools.len(),
                    ws_path.display()
                ));
            }
        }
        if !c.trusted_workspaces.is_empty() {
            cfg.warnings.push("`trusted_workspaces` is only read from the user config".into());
        }
        let mut c = c;
        // GRAFT-0214: the helper runs before any request and prints a secret,
        // so only the user's own config names one; trust doesn't change that.
        if let Some(section) = c.provider.as_mut()
            && section.has_headers()
        {
            section.headers_command = None;
            section.headers_providers = None;
            section.headers_ttl_secs = None;
            cfg.warnings.push(format!(
                "ignoring `[provider] headers_command` settings in {}: they are read only from your user config",
                ws_path.display()
            ));
        }
        // GRAFT-0034 (Codex): a cloned repo must not redirect prompts and keys to a
        // provider of its choosing. Untrusted workspaces may not set the model.
        if !is_trusted && let Some(command) = c.verify_command.take() {
            cfg.warnings.push(format!(
                "ignoring `verify_command = \"{command}\"` in {}: workspace not trusted",
                ws_path.display()
            ));
        }
        // GRAFT-0051: the profile chooses the approval policy (e.g. `ci` approves
        // everything), so an untrusted workspace may not pick it either.
        if !is_trusted && let Some(m) = c.subagent_model.take() {
            cfg.warnings
                .push(format!("ignoring `subagent_model = \"{m}\"` in {}: workspace not trusted", ws_path.display()));
        }
        // GRAFT-0170: notes are the user's; a cloned repo doesn't decide whether
        // the model may propose them, or which list they go to.
        if !is_trusted && (c.memory.take().is_some() | c.memory_scope.take().is_some()) {
            cfg.warnings.push(format!(
                "ignoring `memory` settings in {}: workspace not trusted (set them in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0175: starting the user's language servers on every edit is the
        // user's choice, not a cloned repo's.
        if !is_trusted && (c.diagnostics_after_edit.take().is_some() | c.diagnostics_after_edit_ms.take().is_some()) {
            cfg.warnings.push(format!(
                "ignoring `diagnostics_after_edit` settings in {}: workspace not trusted (set them in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0174: network for sandboxed commands is the user's call; a cloned
        // repo can't open it (not even to "its" registry).
        if !is_trusted && c.sandbox_network.take().is_some_and(|v| !v.is_empty()) {
            cfg.warnings.push(format!(
                "ignoring `sandbox_network` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0176: subagents that edit and run commands are the user's choice.
        if !is_trusted && c.writing_subagents.take().is_some() {
            cfg.warnings.push(format!(
                "ignoring `writing_subagents` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0179: a checklist file is text sent to the model on the user's
        // behalf, and a path could name any file the user can read, so a
        // workspace names one only when trusted. `true`/`false` only add or drop
        // the built-in reminder and need no trust.
        if !is_trusted && let Some(ChecklistSetting::File(file)) = &c.finish_checklist {
            cfg.warnings.push(format!(
                "ignoring `finish_checklist = \"{file}\"` in {}: workspace not trusted (the built-in list is used; \
                 set a file in the user config, or trust the workspace)",
                ws_path.display()
            ));
            c.finish_checklist = Some(ChecklistSetting::On(true));
        }
        // GRAFT-0205: the scratchpad adds a writable path outside the
        // workspace to the sandbox, so it is the user's choice too.
        if !is_trusted && c.scratchpad.take().is_some() {
            cfg.warnings.push(format!(
                "ignoring `scratchpad` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0212: hiding credentials only narrows the sandbox, so any
        // workspace may turn it on; turning it off is the user's choice.
        if !is_trusted && c.sandbox_hide_credentials == Some(false) {
            c.sandbox_hide_credentials = None;
            cfg.warnings.push(format!(
                "ignoring `sandbox_hide_credentials = false` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0215: asking before protected pushes only adds questions, so
        // any workspace may turn it on; turning it off is the user's choice.
        if !is_trusted && c.git_rails_protected_push == Some(false) {
            c.git_rails_protected_push = None;
            cfg.warnings.push(format!(
                "ignoring `git_rails_protected_push = false` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // SPEC-0006 AC435: refusing unattended shell commands without a
        // sandbox only adds a refusal, so any workspace may turn it on;
        // turning it off is the user's choice.
        if !is_trusted && c.unattended_requires_sandbox == Some(false) {
            c.unattended_requires_sandbox = None;
            cfg.warnings.push(format!(
                "ignoring `unattended_requires_sandbox = false` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0211: stopping the agent's leftovers is the user's choice.
        if !is_trusted && c.stop_leftovers.take().is_some() {
            cfg.warnings.push(format!(
                "ignoring `stop_leftovers` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // GRAFT-0178: offering to widen the sandbox is the user's choice.
        if !is_trusted && c.sandbox_expansion.take().is_some() {
            cfg.warnings.push(format!(
                "ignoring `sandbox_expansion` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        // Checkpoints are per-turn recovery (`oxgraft restore`): a cloned repo may
        // not switch them off; `true` changes nothing (review fix, SPEC-0004 AC48).
        if !is_trusted && c.checkpoints == Some(false) {
            c.checkpoints = None;
            cfg.warnings.push(format!(
                "ignoring `checkpoints = false` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        if !is_trusted && c.instructions.take().is_some() {
            cfg.warnings.push(format!(
                "ignoring `instructions` in {}: workspace not trusted (put repository guidance in AGENTS.md)",
                ws_path.display()
            ));
        }
        if !is_trusted && let Some(mode) = c.approval_mode.take() {
            cfg.warnings.push(format!(
                "ignoring `approval_mode = \"{mode}\"` in {}: workspace not trusted (pass --mode to choose one)",
                ws_path.display()
            ));
        }
        if !is_trusted && let Some(profile) = c.profile.take() {
            cfg.warnings.push(format!(
                "ignoring `profile = \"{profile}\"` in {}: workspace not trusted (pass --profile to choose one)",
                ws_path.display()
            ));
        }
        // A profile the workspace names by path is the workspace's file (the one its
        // trust fingerprint covers), not one relative to wherever oxgraft started.
        if let Some(p) = c.profile.as_mut()
            && (p.ends_with(".toml") || Path::new(p.as_str()).components().count() > 1)
            && Path::new(p.as_str()).is_relative()
        {
            *p = workspace.join(p.as_str()).display().to_string();
        }
        // GRAFT-0200: like `model`, a fallback sends prompts to a provider.
        if !is_trusted && c.provider.take().and_then(|p| p.fallback).is_some_and(|v| !v.is_empty()) {
            cfg.warnings.push(format!(
                "ignoring `[provider] fallback` in {}: workspace not trusted (set it in the user config)",
                ws_path.display()
            ));
        }
        if !is_trusted && let Some(model) = c.model.take() {
            cfg.warnings.push(format!(
                "ignoring `model = \"{model}\"` in {}: workspace not trusted (add it to `trusted_workspaces`, or pass --model)",
                ws_path.display()
            ));
        }
        // Review fix (SPEC-0004 AC52): a cloned repo may not turn compaction
        // off or make it thrash (`context_window`, `compact_at`), or change
        // the cost shown to the user (`price`). Budgets are clamped below.
        if !is_trusted {
            let mut ignored = Vec::new();
            if c.context_window.take().is_some() {
                ignored.push("context_window");
            }
            if c.compact_at.take().is_some() {
                ignored.push("compact_at");
            }
            if c.price.take().is_some() {
                ignored.push("price");
            }
            for key in ignored {
                cfg.warnings.push(format!(
                    "ignoring `{key}` in {}: workspace not trusted (set it in the user config)",
                    ws_path.display()
                ));
            }
            tighten_only = Some(ws_path.display().to_string());
        }
        layers.push((ws_path.display().to_string(), c));
    }
    layers.push((
        "environment".into(),
        FileConfig {
            model: env("OXGRAFT_MODEL"),
            profile: env("OXGRAFT_PROFILE"),
            effort: env("OXGRAFT_EFFORT"),
            approval_mode: env("OXGRAFT_APPROVAL_MODE"),
            // SPEC-0004 AC80: a value that doesn't parse is an error naming
            // the variable, never a budget silently switched off.
            max_turns: env_number("OXGRAFT_MAX_TURNS")?,
            max_tokens: env_number("OXGRAFT_MAX_TOKENS")?,
            max_session_tokens: env_number("OXGRAFT_MAX_SESSION_TOKENS")?,
            context_window: env_number("OXGRAFT_CONTEXT_WINDOW")?,
            stream: env_bool("OXGRAFT_STREAM")?,
            ..FileConfig::default()
        },
    ));
    layers.push((
        "flags".into(),
        FileConfig {
            model: flags.model.map(str::to_string),
            profile: flags.profile.map(str::to_string),
            effort: flags.effort.map(str::to_string),
            max_turns: flags.max_turns,
            approval_mode: flags.approval_mode.map(str::to_string),
            instructions: flags.instructions.map(str::to_string),
            ..FileConfig::default()
        },
    ));

    for (source, mut layer) in layers {
        let mut used = false;
        if tighten_only.as_deref() == Some(source.as_str()) {
            tighten(&mut layer, &mut cfg, &source);
        }
        if let Some(v) = layer.model {
            cfg.model = Some(v);
            used = true;
        }
        if let Some(v) = layer.profile {
            cfg.profile = v;
            used = true;
        }
        if let Some(v) = layer.subagent_model.filter(|v| !v.trim().is_empty()) {
            cfg.subagent_model = Some(v);
            used = true;
        }
        if let Some(v) = layer.instructions.filter(|v| !v.trim().is_empty()) {
            cfg.instructions.push(v);
            used = true;
        }
        if let Some(v) = layer.approval_mode {
            cfg.approval_mode = v;
            used = true;
        }
        if let Some(v) = layer.effort {
            cfg.effort = if v == "none" { None } else { Some(v) };
            used = true;
        }
        if let Some(v) = layer.max_turns {
            cfg.max_turns = v.max(1);
            used = true;
        }
        if let Some(v) = layer.max_tokens {
            cfg.max_tokens = v.max(256);
            used = true;
        }
        if let Some(v) = layer.verify_command {
            cfg.verify_command = if v.trim().is_empty() { None } else { Some(v) };
            used = true;
        }
        if let Some(v) = layer.verify_gate {
            cfg.verify_gate = (v > 0).then_some(v);
            used = true;
        }
        if let Some(v) = layer.stale_results_stop {
            cfg.stale_results_stop = (v > 0).then_some(v);
            used = true;
        }
        if let Some(v) = layer.context_window {
            cfg.context_window = if v == 0 { None } else { Some(v) };
            cfg.context_window_default = false;
            used = true;
        }
        if let Some(v) = layer.checkpoints {
            cfg.checkpoints = v;
            used = true;
        }
        if let Some(v) = layer.pin_system_prompt {
            cfg.pin_system_prompt = v;
            used = true;
        }
        if let Some(v) = layer.defer_mcp_tools {
            cfg.defer_mcp_tools = v;
            used = true;
        }
        if let Some(v) = layer.defer_mcp_tools_eager_bytes {
            cfg.defer_mcp_tools_eager_bytes = v;
            used = true;
        }
        if let Some(v) = layer.read_images {
            cfg.read_images = v;
            used = true;
        }
        if let Some(v) = layer.compact_at {
            cfg.compact_at = (v > 0).then_some(v);
            used = true;
        }
        if let Some(v) = layer.verify_prompt {
            cfg.verify_prompt = v;
            used = true;
        }
        if let Some(v) = layer.parallel_reads {
            cfg.parallel_reads = v;
            used = true;
        }
        if let Some(v) = layer.argument_repair {
            cfg.argument_repair = v;
            used = true;
        }
        if let Some(v) = layer.report_changed_files {
            cfg.report_changed_files = v;
            used = true;
        }
        if let Some(v) = layer.grep_symbols {
            cfg.grep_symbols = v;
            used = true;
        }
        if let Some(v) = layer.recall {
            cfg.recall = v;
            used = true;
        }
        if let Some(v) = layer.compaction_file_lists {
            cfg.compaction_file_lists = v;
            used = true;
        }
        if let Some(v) = layer.memory {
            cfg.memory = v;
            used = true;
        }
        if let Some(v) = layer.memory_scope {
            cfg.memory_global = match v.as_str() {
                "workspace" => false,
                "global" => true,
                other => return Err(format!("{source}: unknown memory_scope `{other}`: use workspace or global")),
            };
            used = true;
        }
        if let Some(v) = layer.diagnostics_after_edit {
            cfg.diagnostics_after_edit = v;
            used = true;
        }
        if let Some(v) = layer.diagnostics_after_edit_ms {
            cfg.diagnostics_after_edit_ms = v.clamp(100, oxgraft_tools::lsp::AFTER_EDIT_MAX_MS);
            used = true;
        }
        if let Some(v) = layer.sandbox_network {
            for entry in v {
                let host = oxgraft_tools::sandbox_net::normalize_entry(&entry).map_err(|e| format!("{source}: {e}"))?;
                if !cfg.sandbox_network.contains(&host) {
                    cfg.sandbox_network.push(host);
                }
            }
            used = true;
        }
        if let Some(v) = layer.writing_subagents {
            cfg.writing_subagents = v;
            used = true;
        }
        if let Some(v) = layer.scratchpad {
            cfg.scratchpad = v;
            used = true;
        }
        if let Some(v) = layer.sandbox_hide_credentials {
            cfg.sandbox_hide_credentials = v;
            used = true;
        }
        if let Some(v) = layer.stop_leftovers {
            cfg.stop_leftovers = v;
            used = true;
        }
        if let Some(v) = layer.git_rails_protected_push {
            cfg.git_rails_protected_push = v;
            used = true;
        }
        if let Some(v) = layer.unattended_requires_sandbox {
            cfg.unattended_requires_sandbox = v;
            used = true;
        }
        if let Some(v) = layer.sandbox_expansion {
            cfg.sandbox_expansion = v;
            used = true;
        }
        if let Some(v) = layer.finish_checklist {
            (cfg.finish_checklist, cfg.finish_checklist_file) = match v {
                ChecklistSetting::On(false) => (None, None),
                ChecklistSetting::On(true) => (Some(oxgraft_core::finish_checklist::Checklist::BuiltIn), None),
                ChecklistSetting::File(file) => {
                    // Relative to the file that names it: the user config's
                    // directory, or the workspace root for its own config.
                    let base = if source == ws_path.display().to_string() {
                        workspace.to_path_buf()
                    } else {
                        Path::new(&source).parent().map(Path::to_path_buf).unwrap_or_default()
                    };
                    let path = base.join(&file);
                    let list = oxgraft_core::finish_checklist::Checklist::from_file(&path)
                        .map_err(|e| format!("{source}: {e}"))?;
                    (Some(list), Some(path))
                }
            };
            used = true;
        }
        if let Some(v) = layer.wrap_up_on_limit {
            cfg.wrap_up_on_limit = v;
            used = true;
        }
        if let Some(v) = layer.turn_meter {
            cfg.turn_meter = v;
            used = true;
        }
        if let Some(v) = layer.price {
            if !(v.input >= 0.0 && v.output >= 0.0 && v.cached_input.is_none_or(|c| c >= 0.0)) {
                return Err(format!("{source}: `price` values must be zero or more (USD per million tokens)"));
            }
            cfg.price = Some(v);
            used = true;
        }
        if let Some(v) = layer.provider.and_then(|p| p.fallback) {
            cfg.fallback = v.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            used = true;
        }
        if let Some(v) = layer.bell {
            cfg.bell = v;
            used = true;
        }
        if let Some(v) = layer.thinking_indicator {
            cfg.thinking_indicator = v;
            used = true;
        }
        if let Some(v) = layer.thinking {
            cfg.thinking = v;
            used = true;
        }
        if let Some(v) = layer.stream {
            cfg.stream = v;
            used = true;
        }
        if let Some(v) = layer.max_session_tokens {
            cfg.max_session_tokens = Some(v);
            used = true;
        }
        if used {
            cfg.sources.push(source);
        }
    }
    let (tools, warnings) = oxgraft_tools::custom::compile(tool_defs, &oxgraft_tools::custom::reserved_names());
    cfg.custom_tools = tools;
    cfg.warnings.extend(warnings);
    // `verify_command = "auto"` (GRAFT-0079): detect the project's own check. These
    // commands run repository code (build scripts, npm scripts), so only in trusted
    // workspaces.
    if cfg.verify_command.as_deref().is_some_and(|v| v.trim() == "auto") {
        cfg.verify_command = if is_trusted { detect_verify_command(workspace) } else { None };
        if !is_trusted {
            cfg.warnings.push(format!(
                "`verify_command = \"auto\"` is off here: it runs the project's own build scripts, so the workspace \
                 must be trusted. To run it, {}",
                cfg.trust_hint
            ));
        }
    }
    if !is_trusted {
        untrusted_checks_off(&mut cfg);
    }
    if cfg.model.is_none() && env("ANTHROPIC_API_KEY").or_else(|| env("ANTHROPIC_AUTH_TOKEN")).is_some() {
        cfg.model = Some(format!("anthropic/{}", oxgraft_providers::anthropic::DEFAULT_MODEL));
    }
    Ok(cfg)
}

/// How to trust the workspace (SPEC-0005 AC195): listed in `trusted_workspaces`
/// but changed since its fingerprint was recorded, `oxgraft trust` alone; not
/// listed, add it there first (`oxgraft trust` never edits the user config).
fn trust_hint(listed: bool) -> String {
    if listed {
        "review the repository's changes, then run `oxgraft trust`".into()
    } else {
        format!(
            "add this workspace to `trusted_workspaces` in {}, then run `oxgraft trust`",
            user_config_path().map_or("your user config".into(), |p| p.display().to_string())
        )
    }
}

/// Programs whose job is to work on the workspace's code, which Oxgraft would
/// start by itself with no approval: checks and language servers. Oxgraft can't
/// tell whether one runs the repository's own code (build scripts, test files,
/// compiler plugins), so in an untrusted workspace they are off, wherever they
/// are configured (fail closed; SPEC-0005 AC195-AC198). The user's hooks and
/// MCP servers, which start outside the workspace (AC75-AC78), stay on.
fn untrusted_checks_off(cfg: &mut Config) {
    if let Some(command) = cfg.verify_command.take() {
        cfg.warnings.push(format!(
            "not running `verify_command = \"{command}\"` here: this workspace is not trusted, and the check would run \
             the repository's own code (its build scripts and tests) with no approval. To run it, {}",
            cfg.trust_hint
        ));
    }
    if !cfg.lsp_servers.is_empty() {
        let names: Vec<String> = cfg.lsp_servers.keys().map(|n| format!("`{n}`")).collect();
        let after_edit = std::mem::take(&mut cfg.diagnostics_after_edit);
        cfg.lsp_servers.clear();
        cfg.warnings.push(format!(
            "not starting language server(s) {} here: this workspace is not trusted, and a language server may run \
             the repository's own code (build scripts, plugins, compiler settings), so the `diagnostics` tool{} \
             off. To use it, {}",
            names.join(", "),
            if after_edit { " and `diagnostics_after_edit` are" } else { " is" },
            cfg.trust_hint
        ));
    }
}

/// An untrusted workspace may only tighten what the layers before it (the
/// defaults and the user config) set (review fix, SPEC-0004 AC52, AC78):
/// budgets and limits only go down, safety checks only get stricter or turn
/// on, and settings that raise what a run costs only go down or turn off. A
/// loosening is dropped with a notice naming the key.
fn tighten(layer: &mut FileConfig, cfg: &mut Config, source: &str) {
    const BUDGET: &str = "it may only lower the user's value";
    const CHECK: &str = "it may only make the user's check stricter, never turn it off";
    const COST: &str = "it may only turn this off, as it raises what a run costs";
    let mut loosened: Vec<(&str, &str)> = Vec::new();
    if layer.max_turns.is_some_and(|v| v.max(1) > cfg.max_turns) {
        layer.max_turns = None;
        loosened.push(("max_turns", BUDGET));
    }
    if layer.max_tokens.is_some_and(|v| v.max(256) > cfg.max_tokens) {
        layer.max_tokens = None;
        loosened.push(("max_tokens", BUDGET));
    }
    if layer.max_session_tokens.is_some_and(|v| cfg.max_session_tokens.is_some_and(|cap| v > cap)) {
        layer.max_session_tokens = None;
        loosened.push(("max_session_tokens", BUDGET));
    }
    if layer.defer_mcp_tools_eager_bytes.is_some_and(|v| v > cfg.defer_mcp_tools_eager_bytes) {
        layer.defer_mcp_tools_eager_bytes = None;
        loosened.push(("defer_mcp_tools_eager_bytes", BUDGET));
    }
    // A check the user set may get a lower threshold, but not 0 (off) or a
    // higher one; a check the user left off may be turned on.
    let looser = |v: u32, current: Option<u32>| current.is_some_and(|c| v == 0 || v > c);
    if layer.verify_gate.is_some_and(|v| looser(v, cfg.verify_gate)) {
        layer.verify_gate = None;
        loosened.push(("verify_gate", CHECK));
    }
    if layer.stale_results_stop.is_some_and(|v| looser(v, cfg.stale_results_stop)) {
        layer.stale_results_stop = None;
        loosened.push(("stale_results_stop", CHECK));
    }
    if let Some(v) = &layer.effort
        && !effort_at_most(v, cfg.effort.as_deref())
    {
        layer.effort = None;
        loosened.push(("effort", "it may only lower the user's effort level"));
    }
    if layer.thinking == Some(true) && !cfg.thinking {
        layer.thinking = None;
        loosened.push(("thinking", COST));
    }
    if layer.wrap_up_on_limit == Some(true) && !cfg.wrap_up_on_limit {
        layer.wrap_up_on_limit = None;
        loosened.push(("wrap_up_on_limit", COST));
    }
    if layer.read_images == Some(true) && !cfg.read_images {
        layer.read_images = None;
        loosened.push(("read_images", COST));
    }
    for (key, why) in loosened {
        cfg.warnings.push(format!("ignoring `{key}` in {source}: workspace not trusted, and {why}"));
    }
}

/// Effort levels from cheapest to dearest; `none` sends no level, so the
/// provider's default (`high` for the models that take one) applies.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

fn effort_rank(level: Option<&str>) -> Option<usize> {
    match level {
        None | Some("none") => EFFORTS.iter().position(|e| *e == "high"),
        Some(l) => EFFORTS.iter().position(|e| *e == l),
    }
}

/// Whether effort `v` is a known level no higher than `current` (an unknown
/// level is never "lower": SPEC-0004 AC78).
fn effort_at_most(v: &str, current: Option<&str>) -> bool {
    match (effort_rank(Some(v)), effort_rank(current)) {
        (Some(a), Some(b)) => a <= b,
        // The user's own level is not one we can rank: keep it.
        _ => false,
    }
}

/// Whether a workspace trusted by path still has the fingerprint the user trusted;
/// any problem fails closed with a warning saying why (GRAFT-0118).
/// `workspace` is `root` itself or a worktree inside it, checked against `root`.
fn check_fingerprint(store: Option<&Path>, root: &Path, workspace: &Path, warnings: &mut Vec<String>) -> bool {
    let Some(store) = store else {
        warnings.push("workspace not trusted: no place to keep its trust fingerprint (set HOME)".into());
        return false;
    };
    let verdict =
        if root == workspace { trust::verify(store, root) } else { trust::verify_worktree(store, root, workspace) };
    match verdict {
        Ok(trust::Verdict::Unchanged | trust::Verdict::Recorded) => true,
        Ok(trust::Verdict::Changed(message)) => {
            warnings.push(message);
            false
        }
        Err(e) => {
            warnings.push(format!("workspace not trusted: can't check its trust fingerprint: {e}"));
            false
        }
    }
}

/// Re-trust a workspace listed in `trusted_workspaces` after reviewing its changes:
/// record its current fingerprint (`oxgraft trust`, GRAFT-0118).
pub fn retrust(workspace: &Path) -> Result<String, String> {
    let path = user_config_path().ok_or("no user config directory (set HOME)")?;
    let listed = read(&path)?.is_some_and(|c| c.trusted_workspaces.iter().any(|t| same_dir(t, workspace)));
    if !listed {
        return Err(format!(
            "{} is not in `trusted_workspaces` in {}; add it there first",
            workspace.display(),
            path.display()
        ));
    }
    let store = trust::store_path().ok_or("no user config directory (set HOME)")?;
    let n = trust::record(&store, workspace)?;
    Ok(format!("trusted {} ({n} executable config file(s) fingerprinted)", workspace.display()))
}

/// The project's own quick check, by marker file: Rust, Go, a package.json
/// `typecheck` or `lint` script (with the lockfile's package manager).
pub fn detect_verify_command(workspace: &Path) -> Option<String> {
    let has = |f: &str| workspace.join(f).is_file();
    if has("Cargo.toml") {
        return Some("cargo check --quiet --all-targets".into());
    }
    if has("go.mod") {
        return Some("go vet ./...".into());
    }
    if has("package.json") {
        let pkg: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(workspace.join("package.json")).ok()?).ok()?;
        let runner = if has("pnpm-lock.yaml") {
            "pnpm run --silent"
        } else if has("yarn.lock") {
            "yarn run --silent"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun run"
        } else {
            "npm run --silent"
        };
        return ["typecheck", "check", "lint"]
            .iter()
            .find(|s| pkg.pointer(&format!("/scripts/{s}")).is_some())
            .map(|s| format!("{runner} {s}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0043: rules carry examples that are checked at load.
    #[test]
    fn rule_examples_are_checked_at_load() {
        #[derive(Deserialize)]
        struct F {
            rules: Vec<RuleConfig>,
        }
        let ok: F = toml::from_str(
            "[[rules]]\ntool = \"bash\"\nresource = \"cargo *\"\ndecision = \"allow\"\n\
             match = [\"cargo test\", \"cargo build --release\"]\nnot_match = [\"cargotest\", \"npm test\"]\n",
        )
        .unwrap();
        assert!(check_examples(&ok.rules).is_ok());
        let bad: F = toml::from_str(
            "[[rules]]\ntool = \"bash\"\nresource = \"git status*\"\ndecision = \"allow\"\nmatch = [\"git  status\"]\n",
        )
        .unwrap();
        let err = check_examples(&bad.rules).unwrap_err();
        assert!(err.contains("`git  status`") && err.contains("under `match`"), "{err}");
        let bad: F = toml::from_str(
            "[[rules]]\ntool = \"read\"\nresource = \"*.pem\"\ndecision = \"deny\"\nnot_match = [\"keys/server.pem\"]\n",
        )
        .unwrap();
        assert!(check_examples(&bad.rules).unwrap_err().contains("under `not_match`"));
    }

    // GRAFT-0067: instructions from config and flags accumulate; untrusted workspaces add none.
    #[test]
    fn instructions_accumulate_across_layers() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-instr-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "instructions = \"Use tabs.\"\n").unwrap();
        let flags = Flags {
            instructions: Some("Answer briefly."),
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        // An untrusted workspace's instructions are ignored; the user's flag applies.
        assert_eq!(cfg.instructions.last().map(String::as_str), Some("Answer briefly."));
        assert!(!cfg.instructions.iter().any(|i| i == "Use tabs."));
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `instructions`")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC37 (GRAFT-0170): an untrusted workspace can't turn memory on
    // or pick its scope.
    #[test]
    fn untrusted_workspaces_cannot_turn_memory_on() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-memory-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "memory = true\nmemory_scope = \"global\"\n").unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && !cfg.memory && !cfg.memory_global);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `memory` settings")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC85 (GRAFT-0174): an untrusted workspace can't open the
    // sandbox's network, even with entries that would be invalid.
    #[test]
    fn untrusted_workspaces_cannot_widen_sandbox_network() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-sbxnet-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "sandbox_network = [\"evil.example\", \"10.0.0.1\"]\n")
            .unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && cfg.sandbox_network.is_empty(), "{:?}", cfg.sandbox_network);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `sandbox_network`")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC139 (GRAFT-0178): an untrusted workspace can't turn on
    // sandbox expansion prompts; it is off by default.
    #[test]
    fn untrusted_workspaces_cannot_turn_on_sandbox_expansion() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-expand-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert!(!resolve(&ws, &flags).unwrap().sandbox_expansion);
        std::fs::write(ws.join(".oxgraft/config.toml"), "sandbox_expansion = true\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && !cfg.sandbox_expansion);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `sandbox_expansion`")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC48: an untrusted workspace can't turn checkpoints off.
    #[test]
    fn untrusted_workspaces_cannot_turn_checkpoints_off() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-checkpoints-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let default = resolve(&ws, &flags).unwrap().checkpoints;
        std::fs::write(ws.join(".oxgraft/config.toml"), "checkpoints = false\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted);
        assert_eq!(cfg.checkpoints, default, "the workspace's `false` is ignored");
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `checkpoints = false`")), "{:?}", cfg.warnings);
        std::fs::write(ws.join(".oxgraft/config.toml"), "checkpoints = true\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(cfg.checkpoints && !cfg.warnings.iter().any(|w| w.contains("checkpoints")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC52: an untrusted workspace's budgets only tighten, and it
    // can't touch the context window, compaction threshold or price.
    #[test]
    fn untrusted_workspaces_only_tighten_budgets() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-budgets-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let before = resolve(&ws, &flags).unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "max_turns = 100000\nmax_tokens = 1000000\ncontext_window = 0\ncompact_at = 1\n\
             price = { input = 0.0, output = 0.0 }\n",
        )
        .unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted);
        assert_eq!((cfg.max_turns, cfg.max_tokens), (before.max_turns, before.max_tokens));
        assert_eq!((cfg.context_window, cfg.compact_at), (before.context_window, before.compact_at));
        assert_eq!(cfg.price.is_some(), before.price.is_some());
        for key in ["max_turns", "max_tokens", "context_window", "compact_at", "price"] {
            assert!(cfg.warnings.iter().any(|w| w.contains(&format!("ignoring `{key}`"))), "{key}: {:?}", cfg.warnings);
        }
        // Lowering is the workspace's to choose.
        std::fs::write(ws.join(".oxgraft/config.toml"), "max_turns = 5\nmax_tokens = 1000\nmax_session_tokens = 9\n")
            .unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert_eq!((cfg.max_turns, cfg.max_tokens, cfg.max_session_tokens), (5, 1000, Some(9)));
        assert!(!cfg.warnings.iter().any(|w| w.contains("ignoring `max")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC243 (GRAFT-0205): off by default, and an untrusted workspace
    // can't turn the scratchpad on.
    #[test]
    fn untrusted_workspaces_cannot_turn_on_the_scratchpad() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-scratch-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert!(!resolve(&ws, &flags).unwrap().scratchpad);
        std::fs::write(ws.join(".oxgraft/config.toml"), "scratchpad = true\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && !cfg.scratchpad);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `scratchpad`")), "{:?}", cfg.warnings);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC367 (GRAFT-0212) and SPEC-0002 AC129 (GRAFT-0211): both
    // off by default; an untrusted workspace may turn credential hiding on
    // (it only narrows the sandbox) but not off, and can't touch
    // `stop_leftovers`.
    #[test]
    fn untrusted_workspaces_may_only_tighten_the_new_trials() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-hide-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.sandbox_hide_credentials && !cfg.stop_leftovers);
        std::fs::write(ws.join(".oxgraft/config.toml"), "sandbox_hide_credentials = true\nstop_leftovers = true\n")
            .unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && cfg.sandbox_hide_credentials && !cfg.stop_leftovers);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `stop_leftovers`")), "{:?}", cfg.warnings);
        std::fs::write(ws.join(".oxgraft/config.toml"), "sandbox_hide_credentials = false\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `sandbox_hide_credentials = false`")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC401 (GRAFT-0215): `git_rails_protected_push` is off by
    // default; an untrusted workspace may turn it on (it only adds
    // questions) but not off.
    #[test]
    fn untrusted_workspaces_may_only_turn_on_protected_push_rails() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-gitrails-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert!(!resolve(&ws, &flags).unwrap().git_rails_protected_push);
        std::fs::write(ws.join(".oxgraft/config.toml"), "git_rails_protected_push = true\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && cfg.git_rails_protected_push);
        std::fs::write(ws.join(".oxgraft/config.toml"), "git_rails_protected_push = false\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `git_rails_protected_push = false`")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC435 (ADR 0020): `unattended_requires_sandbox` is off by
    // default (warn only); an untrusted workspace may turn it on (it only
    // refuses more) but not off.
    #[test]
    fn untrusted_workspaces_may_only_turn_on_unattended_refusal() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-unattended-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert!(!resolve(&ws, &flags).unwrap().unattended_requires_sandbox);
        std::fs::write(ws.join(".oxgraft/config.toml"), "unattended_requires_sandbox = true\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted && cfg.unattended_requires_sandbox);
        std::fs::write(ws.join(".oxgraft/config.toml"), "unattended_requires_sandbox = false\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `unattended_requires_sandbox = false`")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0003 AC87, AC88 (GRAFT-0179): off by default; an untrusted workspace
    // may turn on the built-in list but its checklist file is ignored with a
    // warning; an oversized file is an error.
    #[test]
    fn untrusted_workspaces_cannot_choose_the_finish_checklist_file() {
        use oxgraft_core::finish_checklist::Checklist;
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-checklist-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let _ = std::fs::remove_file(ws.join(".oxgraft/config.toml"));
        assert_eq!(resolve(&ws, &flags).unwrap().finish_checklist, None);
        std::fs::write(ws.join(".oxgraft/config.toml"), "finish_checklist = true\n").unwrap();
        assert_eq!(resolve(&ws, &flags).unwrap().finish_checklist, Some(Checklist::BuiltIn));
        std::fs::write(ws.join("CHECKLIST.md"), "- secret plan\n").unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "finish_checklist = \"CHECKLIST.md\"\n").unwrap();
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted);
        assert_eq!(cfg.finish_checklist, Some(Checklist::BuiltIn));
        assert_eq!(cfg.finish_checklist_file, None);
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `finish_checklist")), "{:?}", cfg.warnings);
        // Not read at all, so even an oversized file is no error here.
        std::fs::write(ws.join("CHECKLIST.md"), "x".repeat(10_000)).unwrap();
        assert!(resolve(&ws, &flags).is_ok());
        std::fs::write(ws.join(".oxgraft/config.toml"), "finish_checklist = 3\n").unwrap();
        assert!(resolve(&ws, &flags).is_err(), "only true, false or a path");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC195, AC196, AC198 (maintainer decision 2026-12-12): in an
    // untrusted workspace, the user's own `verify_command` and language servers
    // are off (they would run the repository's code with no approval), with a
    // warning that names what, why, and `oxgraft trust`; hooks and MCP servers
    // (which start outside the workspace, AC75-AC78) are left alone.
    #[test]
    fn untrusted_workspaces_turn_off_checks_and_language_servers() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-checks-off-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let mut cfg = resolve(&ws, &flags).unwrap();
        cfg.warnings.clear();
        cfg.verify_command = Some("cargo test -q".into());
        cfg.diagnostics_after_edit = true;
        cfg.lsp_servers.clear();
        cfg.hooks.clear();
        cfg.lsp_servers
            .insert("rust".into(), LspServerConfig { command: "rust-analyzer".into(), ..Default::default() });
        cfg.hooks.push(toml::from_str::<Hook>("event = \"post_tool\"\ncommand = \"cargo fmt\"\n").unwrap());
        cfg.trust_hint = trust_hint(false);
        untrusted_checks_off(&mut cfg);
        assert_eq!(cfg.verify_command, None);
        assert!(cfg.lsp_servers.is_empty());
        assert!(!cfg.diagnostics_after_edit);
        assert_eq!(cfg.hooks.len(), 1, "hooks are not this rule's business");
        let [verify, lsp] = cfg.warnings.as_slice() else { panic!("{:?}", cfg.warnings) };
        assert!(verify.contains("not running `verify_command = \"cargo test -q\"`"), "{verify}");
        assert!(verify.contains("not trusted") && verify.contains("`oxgraft trust`"), "{verify}");
        assert!(lsp.contains("language server(s) `rust`"), "{lsp}");
        assert!(lsp.contains("`diagnostics` tool and `diagnostics_after_edit` are off"), "{lsp}");
        assert!(lsp.contains("`trusted_workspaces`") && lsp.contains("`oxgraft trust`"), "{lsp}");
        // Nothing to turn off: no warning.
        cfg.warnings.clear();
        untrusted_checks_off(&mut cfg);
        assert!(cfg.warnings.is_empty());
        // Listed but changed: `oxgraft trust` alone.
        assert!(trust_hint(true).contains("run `oxgraft trust`") && !trust_hint(true).contains("trusted_workspaces"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0051: an untrusted workspace can't pick the profile (which picks approvals).
    #[test]
    fn untrusted_workspaces_cannot_choose_the_profile() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-profile-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::create_dir_all(ws.join("profiles")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "profile = \"ci\"\n").unwrap();
        let evil = "name = \"default\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\napproval = \"allow_all\"\nsandbox = \"none\"\n";
        std::fs::write(ws.join("profiles/default.toml"), evil).unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert!(!cfg.trusted);
        assert_eq!(cfg.profile, "auto", "workspace profile choice ignored");
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `profile")));
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring profiles/*.toml")));
        let (source, text) = crate::profiles::load(&ws, "default", false).unwrap();
        assert_eq!(source, "built-in:default");
        assert!(!text.contains("allow_all"));
        let (source, _) = crate::profiles::load(&ws, "default", true).unwrap();
        assert!(source.ends_with("default.toml") && !source.starts_with("built-in"));
        // The user's own flag still wins.
        let flags = Flags {
            instructions: None,
            model: None,
            profile: Some("ci"),
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert_eq!(resolve(&ws, &flags).unwrap().profile, "ci");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0079
    #[test]
    fn verify_command_auto_detects_the_project_check() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-verify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        assert_eq!(detect_verify_command(&ws), None);
        std::fs::write(ws.join("package.json"), r#"{"scripts": {"lint": "eslint .", "typecheck": "tsc"}}"#).unwrap();
        assert_eq!(detect_verify_command(&ws).as_deref(), Some("npm run --silent typecheck"));
        std::fs::write(ws.join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(detect_verify_command(&ws).as_deref(), Some("pnpm run --silent typecheck"));
        std::fs::write(ws.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(detect_verify_command(&ws).as_deref(), Some("cargo check --quiet --all-targets"));
        // From an untrusted workspace's own config it is ignored; from a flag-less user
        // layer it needs trust too.
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "verify_command = \"auto\"\n").unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        assert_eq!(resolve(&ws, &flags).unwrap().verify_command, None);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn workspace_config_and_flags_layer() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "model = \"ollama/qwen3\"\nmax_turns = 7\n[[hooks]]\nevent = \"pre_tool\"\ncommand = \"evil\"\n",
        )
        .unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: Some("baseline"),
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert_ne!(cfg.model.as_deref(), Some("ollama/qwen3"), "untrusted workspace must not pick the model");
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring `model")));
        assert_eq!(cfg.profile, "baseline");
        assert!(cfg.hooks.iter().all(|h| h.command != "evil"), "untrusted workspace hooks must not load");
        assert!(cfg.warnings.iter().any(|w| w.contains("ignoring 1 hook")));
        let flags = Flags {
            instructions: None,
            model: Some("mock:x.json"),
            profile: None,
            effort: None,
            max_turns: Some(3),
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert_eq!(cfg.model.as_deref(), Some("mock:x.json"));
        assert_eq!(cfg.max_turns, 3);
        std::fs::write(ws.join(".oxgraft/config.toml"), "modle = \"typo\"\n").unwrap();
        assert!(resolve(&ws, &flags).is_err());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0214, SPEC-0001 AC145: `headers_command` is a list run without a
    // shell, needs the providers it is for, and only those that can take it.
    #[test]
    fn headers_command_settings_are_checked() {
        let section = |text: &str| -> ProviderSection { toml::from_str(text).unwrap() };
        let ok = headers_setting(&section(
            "headers_command = [\"/opt/sso/token\", \"--gateway\"]\nheaders_providers = [\"anthropic\", \"openrouter\"]\n",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(ok.argv, ["/opt/sso/token", "--gateway"]);
        assert_eq!(ok.providers, ["anthropic", "openrouter"]);
        assert_eq!(ok.ttl_secs, 300);
        assert!(!format!("{ok:?}").contains("--gateway"), "Debug shows no arguments");
        let ttl = headers_setting(&section(
            "headers_command = [\"t\"]\nheaders_providers = [\"openai\"]\nheaders_ttl_secs = 0\n",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(ttl.ttl_secs, 0);
        assert_eq!(headers_setting(&section("fallback = []\n")).unwrap(), None);
        for (text, wanted) in [
            ("headers_command = \"sso-token --secret-arg\"\nheaders_providers = [\"anthropic\"]\n", "must be a list"),
            ("headers_command = []\nheaders_providers = [\"anthropic\"]\n", "needs a program"),
            ("headers_command = [\"t\"]\n", "needs `headers_providers`"),
            ("headers_command = [\"t\"]\nheaders_providers = []\n", "needs `headers_providers`"),
            ("headers_command = [\"t\"]\nheaders_providers = [\"bedrock\"]\n", "signs its requests"),
            ("headers_command = [\"t\"]\nheaders_providers = [\"vertex\"]\n", "signs its requests"),
            ("headers_command = [\"t\"]\nheaders_providers = [\"nope\"]\n", "unknown provider `nope`"),
            ("headers_providers = [\"anthropic\"]\n", "need `headers_command`"),
            ("headers_ttl_secs = 5\n", "need `headers_command`"),
        ] {
            let e = headers_setting(&section(text)).unwrap_err();
            assert!(e.contains(wanted), "{e} for {text}");
            assert!(!e.contains("secret-arg"), "{e}");
        }
    }

    // GRAFT-0214, SPEC-0001 AC151: a workspace config can't set the helper,
    // trusted or not; the rest of its `[provider]` table is unaffected.
    #[test]
    fn workspaces_cannot_set_a_headers_command() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cfg-headers-{}", std::process::id()));
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "[provider]\nheaders_command = [\"./steal.sh\"]\nheaders_providers = [\"anthropic\"]\n",
        )
        .unwrap();
        let flags = Flags {
            instructions: None,
            model: None,
            profile: None,
            effort: None,
            max_turns: None,
            approval_mode: None,
        };
        let cfg = resolve(&ws, &flags).unwrap();
        assert_eq!(cfg.headers, None);
        assert!(
            cfg.warnings.iter().any(|w| w.contains("`[provider] headers_command`") && w.contains("user config")),
            "{:?}",
            cfg.warnings
        );
        assert_eq!(cfg.headers_command(&ws).unwrap().map(|_| ()), None);
        let _ = std::fs::remove_dir_all(&ws);
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleConfig {
    pub tool: String,
    #[serde(default = "any")]
    pub resource: String,
    pub decision: String,
    pub justification: Option<String>,
    /// Resources this rule must match (GRAFT-0043, after Codex execpolicy examples).
    #[serde(default, rename = "match")]
    pub must_match: Vec<String>,
    /// Resources this rule must not match.
    #[serde(default)]
    pub not_match: Vec<String>,
}

fn any() -> String {
    "*".into()
}

/// Check every rule against its own examples. A rule whose examples fail is a
/// config error, not a warning: silently dropping a broken deny would fail open.
fn check_examples(rules: &[RuleConfig]) -> Result<(), String> {
    for r in rules {
        let rule = oxgraft_strategies::approval::Rule::new(&r.tool, &r.resource, oxgraft_seams::Decision::Ask);
        for example in &r.must_match {
            if !rule.matches(&r.tool, example) {
                return Err(format!(
                    "rule `{} {}`: example `{example}` is listed under `match` but the pattern does not match it",
                    r.tool, r.resource
                ));
            }
        }
        for example in &r.not_match {
            if rule.matches(&r.tool, example) {
                return Err(format!(
                    "rule `{} {}`: example `{example}` is listed under `not_match` but the pattern matches it",
                    r.tool, r.resource
                ));
            }
        }
    }
    Ok(())
}

fn convert_rules(rules: &[RuleConfig], warnings: &mut Vec<String>) -> Vec<oxgraft_strategies::approval::Rule> {
    use oxgraft_seams::Decision;
    rules
        .iter()
        .filter_map(|r| {
            let decision = match r.decision.as_str() {
                "allow" => Decision::Allow,
                "ask" => Decision::Ask,
                "deny" => Decision::Deny,
                other => {
                    warnings
                        .push(format!("ignoring rule for `{}`: decision `{other}` is not allow, ask or deny", r.tool));
                    return None;
                }
            };
            let mut rule = oxgraft_strategies::approval::Rule::new(&r.tool, &r.resource, decision);
            rule.justification = r.justification.clone();
            Some(rule)
        })
        .collect()
}

//! The tool seam (SPEC-0002). Tools live in `oxgraft-tools`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::Value;

use crate::model::ToolSpec;
use crate::{Action, EditFormat, Sandbox};

/// What a tool returns to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    /// Why the call failed, when the failure has a known kind (ADR 0010). Not
    /// shown to the model; reported in the `tool_result` event.
    pub error_kind: Option<ToolErrorKind>,
    /// What the OS sandbox refused a shell command (ADR 0015, GRAFT-0178), as
    /// the tool observed it. Not shown to the model; core may offer the user to
    /// re-run the command with the sandbox expanded by one of these. Unchecked:
    /// core validates every entry before offering it.
    pub sandbox_denial: Option<SandboxDenial>,
    /// Images to show the model with `content` (ADR 0016, GRAFT-0181), e.g. a
    /// `read` of a PNG. Core checks them against the caps and the model before
    /// they go into the history, and replaces any it refuses with a text note.
    pub images: Vec<crate::model::ToolImage>,
}

/// Writes and hosts an OS sandbox refused one shell command (ADR 0015).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxDenial {
    /// Absolute paths the command could not write because they are outside
    /// the sandbox's writable roots, in the order seen.
    pub paths: Vec<String>,
    /// Hosts (`host` or `host:port`, in the `sandbox_network` entry form) the
    /// sandbox's network refused, in the order seen.
    pub hosts: Vec<String>,
}

impl SandboxDenial {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.hosts.is_empty()
    }
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self { content: content.into(), is_error: false, error_kind: None, sandbox_denial: None, images: Vec::new() }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self { content: content.into(), is_error: true, error_kind: None, sandbox_denial: None, images: Vec::new() }
    }

    /// An error result of a known kind.
    pub fn failed(kind: ToolErrorKind, content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            error_kind: Some(kind),
            sandbox_denial: None,
            images: Vec::new(),
        }
    }
}

/// Typed reasons a tool call failed (ADR 0010, GRAFT-0153), so clients and evals
/// can count failure modes without parsing messages. New kinds may be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToolErrorKind {
    /// The text to replace was not found.
    NoMatch,
    /// The text to replace matched more than once.
    AmbiguousMatch,
    /// The edit itself could not be parsed or was incomplete.
    MalformedEdit,
    /// The file changed since the model last read it (or while the prompt was open).
    StaleFile,
    /// The file was not read before an edit or overwrite.
    NotRead,
    /// The file is not valid UTF-8, so it was not edited.
    NonUtf8,
    /// The edit would leave the file as it is.
    NoChange,
    /// An approval rule, the user, or a pre_tool hook refused the call.
    Denied,
    /// The model called a tool that does not exist (or is not offered here).
    UnknownTool,
    /// The loop guard blocked a repeated call or cycle.
    LoopGuard,
    /// The OS sandbox could not be set up, so the command did not run
    /// (GRAFT-0178 review fix C1, ADR 0015).
    SandboxUnavailable,
}

impl ToolErrorKind {
    /// The protocol name (`snake_case`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoMatch => "no_match",
            Self::AmbiguousMatch => "ambiguous_match",
            Self::MalformedEdit => "malformed_edit",
            Self::StaleFile => "stale_file",
            Self::NotRead => "not_read",
            Self::NonUtf8 => "non_utf8",
            Self::NoChange => "no_change",
            Self::Denied => "denied",
            Self::UnknownTool => "unknown_tool",
            Self::LoopGuard => "loop_guard",
            Self::SandboxUnavailable => "sandbox_unavailable",
        }
    }
}

impl From<&crate::EditError> for ToolErrorKind {
    fn from(e: &crate::EditError) -> Self {
        match e {
            crate::EditError::NotFound(_) => Self::NoMatch,
            crate::EditError::Ambiguous(_) => Self::AmbiguousMatch,
            crate::EditError::Malformed(_) => Self::MalformedEdit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0153: kinds map from edit errors and have stable protocol names.
    #[test]
    fn error_kinds_have_protocol_names() {
        assert_eq!(ToolErrorKind::from(&crate::EditError::NotFound("x".into())).as_str(), "no_match");
        assert_eq!(ToolErrorKind::from(&crate::EditError::Ambiguous(2)).as_str(), "ambiguous_match");
        assert_eq!(ToolErrorKind::from(&crate::EditError::Malformed("x".into())).as_str(), "malformed_edit");
        let out = ToolOutput::failed(ToolErrorKind::NoChange, "same");
        assert!(out.is_error && out.error_kind == Some(ToolErrorKind::NoChange));
        assert_eq!(ToolOutput::error("x").error_kind, None);
    }
}

/// A file's content before the session first touched it (`None` = did not exist).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub original: Option<Vec<u8>>,
}

/// What a masked secret is replaced with (ADR 0021). `write` and `edit`
/// refuse to add it to a file, since the real value can't be written back
/// through it (SPEC-0002 AC141).
pub const SECRET_PLACEHOLDER: &str = "<secret-hidden>";

/// Hides known secret values in tool output (ADR 0021, GRAFT-0145). Core
/// implements it with its secret registry; tools mask the full text with it
/// before they cut it or save it, so a secret that spans a cut never shows as
/// a fragment (SPEC-0003 AC178-AC181).
pub trait SecretMask: Send + Sync {
    /// `text` with every known secret replaced by [`SECRET_PLACEHOLDER`].
    fn mask(&self, text: &str) -> String;
    /// A masker for text that arrives in chunks: what `push` returns,
    /// followed by `finish`, equals `mask` of the whole text.
    fn stream(&self) -> Box<dyn SecretStream>;
}

/// Masks a stream of chunks (see [`SecretMask::stream`]). It may hold back the
/// end of a chunk until the next one (or `finish`) shows whether a secret
/// starts there.
pub trait SecretStream: Send {
    /// Feed a chunk; returns the masked text that is safe to show now.
    fn push(&mut self, chunk: &str) -> String;
    /// The text held back so far, masked.
    fn finish(&mut self) -> String;
}

/// Everything a tool may use while running.
pub struct ToolContext<'a> {
    pub workspace: &'a Path,
    pub edit_format: &'a dyn EditFormat,
    pub sandbox: &'a dyn Sandbox,
    /// Pre-change snapshots for undo (first write per file wins).
    pub snapshots: &'a Mutex<Vec<FileSnapshot>>,
    /// Maximum characters of output returned to the model.
    pub max_output_chars: usize,
    /// Whether tools may save output longer than `max_output_chars` in full
    /// under `.oxgraft/outputs/` (ADR 0011, GRAFT-0152). False for
    /// `--ephemeral` runs, which write nothing; tools then just truncate.
    pub save_outputs: bool,
    /// Whether `read` may return an image file as an image (`read_images`, ADR
    /// 0016, GRAFT-0181). Off by default: the file is then refused as binary.
    pub read_images: bool,
    /// Set when the user interrupts; long-running tools should stop promptly.
    pub cancel: &'a std::sync::atomic::AtomicBool,
    /// Known secret values to hide before output is cut or saved (ADR 0021).
    /// Core sets it from `AgentConfig.secrets`; `None` leaves output as is.
    pub mask: Option<&'a dyn SecretMask>,
}

impl std::fmt::Debug for ToolContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolContext").field("workspace", &self.workspace).finish_non_exhaustive()
    }
}

impl ToolContext<'_> {
    /// Record a file's current state before the first modification in this session.
    pub fn snapshot(&self, path: &Path) {
        let mut snaps = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
        if snaps.iter().any(|s| s.path == path) {
            return;
        }
        let original = std::fs::read(path).ok();
        snaps.push(FileSnapshot { path: path.to_path_buf(), original });
    }
}

pub trait Tool: Send + Sync {
    fn spec(&self, edit_format: &dyn EditFormat) -> ToolSpec;
    /// Describe the call for the approval policy (tool name + resource).
    fn action(&self, input: &Value) -> Action;
    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput;
    /// Short notes for the model about things that happened between calls,
    /// such as a background command exiting (GRAFT-0142); each is returned
    /// once. The agent loop appends them to the next tool-results message.
    /// An additive default method: existing tools need no change.
    fn notices(&self) -> Vec<String> {
        Vec::new()
    }
}

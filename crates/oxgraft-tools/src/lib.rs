//! Built-in tools (SPEC-0002). Small and sharp: read, write, edit, ls, glob, grep, bash.

pub mod background;
mod bash;
mod beneath;
pub mod custom;
mod extra;
mod files;
pub mod lsp;
pub mod mcp;
mod repomap;
mod sandbox;
pub mod sandbox_net;
mod search;
mod symbols;
pub mod util;
mod web;

use oxgraft_seams::Tool;

pub use bash::{Bash, ShellKind, shell_kind, shell_program, shell_program_for};
pub use extra::{
    SKILL_FILE_CAP, SKILL_FRONTMATTER_CAP, Skill, SkillInfo, SkippedSkill, Todo, discover_skills,
    discover_skills_reporting, skill_dirs, skills_prompt,
};
pub use files::{Edit, Ls, Read, Write};
pub use repomap::RepoMap;
pub use search::{Glob, Grep};
pub use web::WebFetch;

/// Tell the OS sandbox the session's scratchpad (GRAFT-0205), or `None`: a
/// writable path equal to it gets no protected names (SPEC-0006 AC251).
pub fn set_sandbox_scratchpad(dir: Option<&std::path::Path>) {
    sandbox::set_scratchpad(dir);
}

/// Whether the OS sandbox used by `workspace_write` works in this workspace; on
/// success, the sandbox program it runs (for `doctor`).
pub fn sandbox_check(workspace: &std::path::Path) -> Result<String, String> {
    sandbox::check(workspace)
}

/// The names the OS sandbox keeps read-only at the top of every writable
/// root: directories (`.github/workflows` below `.github`) and files. Kept in
/// step with core's `sandbox_expansion::PROTECTED_NAMES` (SPEC-0006 AC335).
pub use sandbox::{READ_ONLY_DIRS as SANDBOX_READ_ONLY_DIRS, READ_ONLY_FILES as SANDBOX_READ_ONLY_FILES};

/// GRAFT-0212 (trial, SPEC-0006 AC360-AC366): the credential stores and
/// workspace `.env` files the OS sandbox hides when this is on, and what the
/// model is told about them.
pub use sandbox::{
    CREDENTIAL_DIRS as SANDBOX_CREDENTIAL_DIRS, CREDENTIAL_FILES as SANDBOX_CREDENTIAL_FILES,
    hidden_credentials_note as sandbox_hidden_credentials_note, is_env_secret,
    set_hide_credentials as set_sandbox_hide_credentials,
};

/// The writable paths the OS sandbox allows of its own (Seatbelt's
/// temporary directories on macOS, none elsewhere), which hooks pin files
/// in too (SPEC-0006 AC384).
pub use sandbox::os_writable_paths as sandbox_os_writable_paths;

/// Default cap on characters returned to the model per tool call.
pub const DEFAULT_MAX_OUTPUT: usize = 30_000;

/// Every built-in tool, in the order they are advertised.
pub fn builtin() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(Read),
        Box::new(Write),
        Box::new(Edit),
        Box::new(Ls),
        Box::new(Glob),
        Box::new(Grep::default()),
        Box::new(RepoMap),
        Box::new(Bash),
        Box::new(background::BashOutput),
        Box::new(Todo),
        Box::new(WebFetch),
    ]
}

/// Turn on `grep_symbols` (GRAFT-0189, trial): the `grep` tool in `tools`
/// names the definition enclosing its hits. Other tools are left alone.
pub fn use_grep_symbols(tools: &mut [Box<dyn Tool>], edit_format: &dyn oxgraft_seams::EditFormat) {
    for slot in tools.iter_mut() {
        if slot.spec(edit_format).name == "grep" {
            *slot = Box::new(Grep { symbols: true });
        }
    }
}

/// Built-in tools plus the `skill` tool when skills are installed, and the
/// system-prompt section that advertises them, and the skill files skipped as
/// unsafe or unreadable (GRAFT-0194), for a warning.
pub fn for_workspace(workspace: &std::path::Path) -> (Vec<Box<dyn Tool>>, Option<String>, Vec<SkippedSkill>) {
    let mut tools = builtin();
    let (skills, skipped) = discover_skills_reporting(workspace);
    let prompt = skills_prompt(&skills);
    if !skills.is_empty() {
        tools.push(Box::new(Skill { skills }));
    }
    (tools, prompt, skipped)
}

#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use oxgraft_seams::{EditFormat, FileSnapshot, Tool, ToolContext, ToolOutput};
    use oxgraft_strategies::edit::SearchReplace;
    use oxgraft_strategies::sandbox::NoSandbox;
    use serde_json::Value;

    /// Write an executable `#!/bin/sh` script with `body` at `path`.
    ///
    /// A child `sh` writes it, never this process. A write descriptor opened
    /// here is inherited by any child another test thread forks while it is
    /// open, and until that child execs, running the script fails with
    /// "Text file busy" (ETXTBSY). Writing elsewhere and renaming doesn't
    /// help: the busy count belongs to the file, not its name.
    #[cfg(target_os = "linux")] // its only callers are Linux-only tests
    pub fn write_script(path: &std::path::Path, body: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .arg(body)
            .status()
            .unwrap();
        assert!(status.success(), "could not write {}", path.display());
    }

    /// A masker for one secret (ADR 0021), standing in for core's `Secrets`:
    /// tools here can't depend on core.
    pub struct Masker(pub &'static str);

    impl oxgraft_seams::SecretMask for Masker {
        fn mask(&self, text: &str) -> String {
            text.replace(self.0, oxgraft_seams::SECRET_PLACEHOLDER)
        }

        fn stream(&self) -> Box<dyn oxgraft_seams::SecretStream> {
            Box::new(MaskerStream { secret: self.0, pending: String::new() })
        }
    }

    /// Holds back the end of the text that could still begin the secret.
    struct MaskerStream {
        secret: &'static str,
        pending: String,
    }

    impl oxgraft_seams::SecretStream for MaskerStream {
        fn push(&mut self, chunk: &str) -> String {
            self.pending.push_str(chunk);
            let mut out = String::new();
            while let Some(i) = self.pending.find(self.secret) {
                out.push_str(&self.pending[..i]);
                out.push_str(oxgraft_seams::SECRET_PLACEHOLDER);
                self.pending.drain(..i + self.secret.len());
            }
            let len = self.pending.len();
            let cut = (len.saturating_sub(self.secret.len() - 1)..len)
                .find(|&i| self.pending.is_char_boundary(i) && self.secret.starts_with(&self.pending[i..]))
                .unwrap_or(len);
            out.extend(self.pending.drain(..cut));
            out
        }

        fn finish(&mut self) -> String {
            std::mem::take(&mut self.pending).replace(self.secret, oxgraft_seams::SECRET_PLACEHOLDER)
        }
    }

    pub struct Fixture {
        pub dir: PathBuf,
        pub snapshots: Mutex<Vec<FileSnapshot>>,
        pub cancel: std::sync::atomic::AtomicBool,
    }

    impl Fixture {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("oxgraft-tools-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir, snapshots: Mutex::new(Vec::new()), cancel: std::sync::atomic::AtomicBool::new(false) }
        }

        pub fn file(&self, rel: &str, content: &str) {
            let p = self.dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }

        pub fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.dir.join(rel)).unwrap()
        }

        pub fn run(&self, tool: &dyn Tool, input: Value) -> ToolOutput {
            self.run_with(tool, input, &SearchReplace)
        }

        pub fn run_with(&self, tool: &dyn Tool, input: Value, edit_format: &dyn EditFormat) -> ToolOutput {
            self.run_ctx(tool, input, edit_format, false)
        }

        /// Run with a masker for `secret` in the context (ADR 0021) and
        /// output cut at `max_output_chars`.
        pub fn run_masked(
            &self,
            tool: &dyn Tool,
            input: Value,
            secret: &'static str,
            max_output_chars: usize,
        ) -> ToolOutput {
            let mask = Masker(secret);
            let ctx = ToolContext {
                workspace: &self.dir,
                edit_format: &SearchReplace,
                sandbox: &NoSandbox,
                snapshots: &self.snapshots,
                max_output_chars,
                save_outputs: true,
                read_images: false,
                mask: Some(&mask),
                cancel: &self.cancel,
            };
            tool.run(&input, &ctx)
        }

        /// Run with `read_images` on (GRAFT-0181).
        pub fn run_reading_images(&self, tool: &dyn Tool, input: Value) -> ToolOutput {
            self.run_ctx(tool, input, &SearchReplace, true)
        }

        fn run_ctx(
            &self,
            tool: &dyn Tool,
            input: Value,
            edit_format: &dyn EditFormat,
            read_images: bool,
        ) -> ToolOutput {
            let ctx = ToolContext {
                workspace: &self.dir,
                edit_format,
                sandbox: &NoSandbox,
                snapshots: &self.snapshots,
                max_output_chars: 2_000,
                save_outputs: true,
                read_images,
                mask: None,
                cancel: &self.cancel,
            };
            tool.run(&input, &ctx)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_strategies::edit::SearchReplace;

    #[test]
    fn tool_names_are_unique_and_schemas_are_objects() {
        let mut names = std::collections::HashSet::new();
        for tool in builtin() {
            let spec = tool.spec(&SearchReplace);
            assert!(names.insert(spec.name.clone()), "duplicate tool {}", spec.name);
            assert_eq!(spec.input_schema["type"], "object", "{}", spec.name);
            assert!(!spec.description.is_empty());
        }
    }
}

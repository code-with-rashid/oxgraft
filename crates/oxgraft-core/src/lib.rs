//! The Oxgraft core. Knows seams, not strategies: the binary injects every
//! available strategy and a [`Profile`] picks one per seam.

pub mod agent;
pub mod archive;
pub mod cache_watch;
mod changed_reads;
pub mod checkpoint;
pub mod compaction_files;
pub mod context;
pub mod deferred;
pub mod finish_checklist;
pub mod git;
pub mod hook_scan;
pub mod hooks;
pub mod image;
pub mod lock;
pub mod memory;
pub mod prompt;
pub mod restrictions;
pub mod retry;
pub mod rubric;
pub mod sandbox_expansion;
pub mod schema;
pub mod scratchpad;
pub mod secrets;
pub mod session;
mod stale_results;
mod tool_input;
pub mod turn_meter;
mod verify_gate;
pub mod worktree;
pub mod wrap_up;

pub use agent::{Agent, AgentConfig, Answer, Approver, Fixed, Outcome, Status, SubagentType};
pub use restrictions::Restrictions;
pub use rubric::Rubric;
pub use secrets::Secrets;
pub use session::Session;

use oxgraft_protocol::{Event, PROTOCOL_VERSION};
use oxgraft_seams::{ApprovalPolicy, ContextStrategy, EditFormat, Sandbox, Seam, Strategy};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("invalid profile: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("profile selects unknown {seam} strategy `{id}` (available: {available})")]
    UnknownStrategy { seam: Seam, id: String, available: String },
    #[error("invalid profile: {0}")]
    Invalid(String),
}

/// Which strategy to use for each seam. Stored in `profiles/*.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub edit_format: String,
    pub context: String,
    pub approval: String,
    pub sandbox: String,
}

impl Selection {
    pub fn get(&self, seam: Seam) -> &str {
        match seam {
            Seam::EditFormat => &self.edit_format,
            Seam::Context => &self.context,
            Seam::Approval => &self.approval,
            Seam::Sandbox => &self.sandbox,
        }
    }
}

/// A named combination of strategies, plus optional session settings an
/// evaluation profile may pin (GRAFT-0199): which tools the model is offered,
/// the base system prompt, and the turn meter (GRAFT-0197). Core only stores
/// them; the binary applies them to `AgentConfig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Offer only these tools, by name (`None`: every tool). Approval and
    /// sandbox strategies still judge each call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Replaces Oxgraft's base instructions at the top of the system prompt;
    /// the environment, project instructions and run settings still follow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Turn the turn meter on (GRAFT-0197); the config can also turn it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turn_meter: bool,
    /// Something outside Oxgraft (a container, a VM) confines this run
    /// (ADR 0020, SPEC-0006 AC435): an unattended run without an OS sandbox
    /// then neither warns nor refuses shell commands. Not checked: the
    /// profile's word for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outer_sandbox: bool,
    pub strategies: Selection,
}

impl Profile {
    pub fn from_toml(text: &str) -> Result<Self, ProfileError> {
        let profile: Self = toml::from_str(text)?;
        if let Some(tools) = &profile.tools {
            if tools.is_empty() {
                return Err(ProfileError::Invalid("`tools` must name at least one tool".into()));
            }
            if let Some(blank) = tools.iter().find(|t| t.trim().is_empty() || t.trim() != t.as_str()) {
                return Err(ProfileError::Invalid(format!("`tools` has an invalid tool name `{blank}`")));
            }
        }
        if profile.system_prompt.as_deref().is_some_and(|p| p.trim().is_empty()) {
            return Err(ProfileError::Invalid("`system_prompt` is empty".into()));
        }
        Ok(profile)
    }
}

/// Every strategy the binary makes available, per seam.
pub struct Available {
    pub edit_formats: Vec<Box<dyn EditFormat>>,
    pub contexts: Vec<Box<dyn ContextStrategy>>,
    pub approvals: Vec<Box<dyn ApprovalPolicy>>,
    pub sandboxes: Vec<Box<dyn Sandbox>>,
}

/// The strategies a session runs with: exactly one per seam.
pub struct Toolkit {
    pub profile: Profile,
    pub edit_format: Box<dyn EditFormat>,
    pub context: Box<dyn ContextStrategy>,
    pub approval: Box<dyn ApprovalPolicy>,
    pub sandbox: Box<dyn Sandbox>,
}

impl std::fmt::Debug for Toolkit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toolkit")
            .field("profile", &self.profile.name)
            .field("edit_format", &self.edit_format.info().id)
            .field("context", &self.context.info().id)
            .field("approval", &self.approval.info().id)
            .field("sandbox", &self.sandbox.info().id)
            .finish()
    }
}

impl std::fmt::Debug for Available {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Available").finish_non_exhaustive()
    }
}

fn pick<T: ?Sized + Strategy>(items: Vec<Box<T>>, seam: Seam, id: &str) -> Result<Box<T>, ProfileError> {
    let available = items.iter().map(|s| s.info().id).collect::<Vec<_>>().join(", ");
    items.into_iter().find(|s| s.info().id == id).ok_or_else(|| ProfileError::UnknownStrategy {
        seam,
        id: id.to_owned(),
        available,
    })
}

impl Toolkit {
    pub fn assemble(profile: Profile, available: Available) -> Result<Self, ProfileError> {
        let s = &profile.strategies;
        let edit_format = pick(available.edit_formats, Seam::EditFormat, s.get(Seam::EditFormat))?;
        let context = pick(available.contexts, Seam::Context, s.get(Seam::Context))?;
        let approval = pick(available.approvals, Seam::Approval, s.get(Seam::Approval))?;
        let sandbox = pick(available.sandboxes, Seam::Sandbox, s.get(Seam::Sandbox))?;
        Ok(Self { profile, edit_format, context, approval, sandbox })
    }

    /// The opening events of a session: which profile and strategies are in force.
    /// Arena runs record these so every result is tied to an exact configuration.
    pub fn session_preamble(&self) -> Vec<Event> {
        let mut events = vec![Event::SessionStarted {
            protocol: PROTOCOL_VERSION,
            profile: self.profile.name.clone(),
            session_id: None,
            model: None,
        }];
        let ids = [
            (Seam::EditFormat, self.edit_format.info().id),
            (Seam::Context, self.context.info().id),
            (Seam::Approval, self.approval.info().id),
            (Seam::Sandbox, self.sandbox.info().id),
        ];
        events.extend(
            ids.into_iter()
                .map(|(seam, id)| Event::StrategySelected { seam: seam.as_str().into(), strategy: id.into() }),
        );
        events
    }
}

/// Helpers shared by this crate's tests.
#[cfg(all(test, unix))]
pub(crate) mod test_util {
    use std::path::Path;

    /// Write an executable `#!/bin/sh` script with `body` at `path`.
    ///
    /// A child `sh` writes it, never this process. A write descriptor opened
    /// here is inherited by any child another test thread forks while it is
    /// open, and until that child execs, running the script fails with
    /// "Text file busy" (ETXTBSY). Writing elsewhere and renaming doesn't
    /// help: the busy count belongs to the file, not its name.
    pub fn write_script(path: &Path, body: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .arg(body)
            .status()
            .unwrap();
        assert!(status.success(), "could not write {}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::*;

    #[derive(Debug)]
    struct Fake(StrategyInfo);
    impl Strategy for Fake {
        fn info(&self) -> &StrategyInfo {
            &self.0
        }
    }
    impl EditFormat for Fake {
        fn apply(&self, _o: &str, e: &str) -> Result<String, EditError> {
            Ok(e.into())
        }
        fn instructions(&self) -> &'static str {
            ""
        }
    }
    impl ContextStrategy for Fake {
        fn select(&self, _i: &[ContextItem], _b: usize) -> Vec<String> {
            vec![]
        }
    }
    impl ApprovalPolicy for Fake {
        fn decide(&self, _a: &Action) -> Decision {
            Decision::Ask
        }
    }
    impl Sandbox for Fake {
        fn confinement(&self, _c: &Command) -> Confinement {
            Confinement::None
        }
    }

    fn fake(seam: Seam, id: &'static str) -> Fake {
        Fake(StrategyInfo { id, seam, summary: "", provenance: Provenance::original("test") })
    }

    fn available() -> Available {
        Available {
            edit_formats: vec![Box::new(fake(Seam::EditFormat, "e1")), Box::new(fake(Seam::EditFormat, "e2"))],
            contexts: vec![Box::new(fake(Seam::Context, "c1"))],
            approvals: vec![Box::new(fake(Seam::Approval, "a1"))],
            sandboxes: vec![Box::new(fake(Seam::Sandbox, "s1"))],
        }
    }

    const PROFILE: &str = r#"
name = "test"
[strategies]
edit_format = "e2"
context = "c1"
approval = "a1"
sandbox = "s1"
"#;

    #[test]
    fn assembles_the_selected_strategies() {
        let toolkit = Toolkit::assemble(Profile::from_toml(PROFILE).unwrap(), available()).unwrap();
        assert_eq!(toolkit.edit_format.info().id, "e2");
        let preamble = toolkit.session_preamble();
        assert_eq!(preamble.len(), 1 + Seam::ALL.len());
        assert_eq!(
            preamble[0],
            Event::SessionStarted { protocol: PROTOCOL_VERSION, profile: "test".into(), session_id: None, model: None }
        );
    }

    #[test]
    fn unknown_strategy_lists_alternatives() {
        let text = PROFILE.replace("\"e2\"", "\"nope\"");
        let err = Toolkit::assemble(Profile::from_toml(&text).unwrap(), available()).unwrap_err();
        assert!(err.to_string().contains("e1, e2"), "{err}");
    }

    // GRAFT-0199, SPEC-0003 AC144, AC145: the optional session fields parse,
    // are left out of the JSON when unset, and bad values are refused.
    #[test]
    fn session_fields_parse_and_are_validated() {
        let plain = Profile::from_toml(PROFILE).unwrap();
        assert_eq!((plain.tools.as_ref(), plain.system_prompt.as_ref(), plain.turn_meter), (None, None, false));
        assert!(!plain.outer_sandbox);
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("tools") && !json.contains("system_prompt") && !json.contains("turn_meter"), "{json}");
        assert!(!json.contains("outer_sandbox"), "{json}");
        // SPEC-0006 AC435: the outer-sandbox declaration is a profile key.
        let outer = Profile::from_toml(&PROFILE.replace("[strategies]", "outer_sandbox = true\n[strategies]")).unwrap();
        assert!(outer.outer_sandbox);

        let text = PROFILE.replace(
            "[strategies]",
            "tools = [\"bash\"]\nsystem_prompt = \"You work through bash.\"\nturn_meter = true\n[strategies]",
        );
        let p = Profile::from_toml(&text).unwrap();
        assert_eq!(p.tools, Some(vec!["bash".to_string()]));
        assert_eq!(p.system_prompt.as_deref(), Some("You work through bash."));
        assert!(p.turn_meter);

        for bad in ["tools = []", "tools = [\"\"]", "tools = [\" bash\"]", "system_prompt = \"  \""] {
            let text = PROFILE.replace("[strategies]", &format!("{bad}\n[strategies]"));
            let err = Profile::from_toml(&text).unwrap_err();
            assert!(matches!(err, ProfileError::Invalid(_)), "{bad}: {err}");
        }
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let text = format!("{PROFILE}typo = 1\n");
        assert!(Profile::from_toml(&text).is_err());
    }
}

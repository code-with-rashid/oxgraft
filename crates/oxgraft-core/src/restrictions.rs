//! Restrictions a session was started with (GRAFT-0139, after Pi's session
//! arguments): the approval mode, plan mode, per-tool rules and an explicit
//! profile. They are saved with the session so a resumed or forked session
//! keeps them; the binary decides how new flags combine with them.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restrictions {
    /// Approval mode given explicitly (`--mode`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Plan mode (`--plan`): read-only, and the model returns a plan.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    /// `--allow-tool` rules, as given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_tools: Vec<String>,
    /// `--deny-tool` rules, as given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_tools: Vec<String>,
    /// Profile given explicitly (`--profile`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl Restrictions {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

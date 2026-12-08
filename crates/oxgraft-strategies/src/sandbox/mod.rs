use oxgraft_seams::{Command, Confinement, Origin, Provenance, Sandbox, Seam, Strategy, StrategyInfo};

/// No confinement: commands run with the user's authority.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSandbox;

static NONE: StrategyInfo = StrategyInfo {
    id: "none",
    seam: Seam::Sandbox,
    summary: "No confinement. Pair with an approval policy or an outer container.",
    provenance: Provenance::original("Baseline; matches Pi's and Aider's default host authority."),
};

impl Strategy for NoSandbox {
    fn info(&self) -> &StrategyInfo {
        &NONE
    }
}

impl Sandbox for NoSandbox {
    fn confinement(&self, _command: &Command) -> Confinement {
        Confinement::None
    }
}

/// Shell commands may write only inside the workspace (and a private /tmp), with
/// no network. Enforced by bubblewrap on Linux and Seatbelt on macOS; where neither
/// is available the bash tool refuses to run (fails closed).
#[derive(Debug, Clone, Copy, Default)]
pub struct WorkspaceWrite;

static WORKSPACE_WRITE: StrategyInfo = StrategyInfo {
    id: "workspace_write",
    seam: Seam::Sandbox,
    summary: "OS sandbox: writes only inside the workspace, no network (bubblewrap / Seatbelt); fails closed.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("codex"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0025"),
        notes: "Codex's workspace-write sandbox mode; Claude Code also sandboxes bash with bubblewrap / Seatbelt. .git and agent config stay read-only (GRAFT-0133).",
    },
};

impl Strategy for WorkspaceWrite {
    fn info(&self) -> &StrategyInfo {
        &WORKSPACE_WRITE
    }
}

impl Sandbox for WorkspaceWrite {
    fn confinement(&self, _command: &Command) -> Confinement {
        Confinement::Restricted { writable: Vec::new(), network: false, allowed_hosts: Vec::new() }
    }
}

/// A sandbox whose shell commands may reach `hosts` through Oxgraft's egress
/// proxy (ADR 0013, GRAFT-0174, after Claude Code's `allowedDomains`). Wraps the
/// profile's sandbox, keeps its id, and only changes a `Restricted` confinement
/// without network; `None` and full network stay as they are. The hosts come from
/// the `sandbox_network` config key (user config or a trusted workspace).
pub struct NetworkAllowlist {
    inner: Box<dyn Sandbox>,
    hosts: Vec<String>,
}

impl std::fmt::Debug for NetworkAllowlist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkAllowlist").field("inner", &self.inner.info().id).field("hosts", &self.hosts).finish()
    }
}

impl NetworkAllowlist {
    /// `inner` unchanged when `hosts` is empty (no network, exactly as before).
    pub fn wrap(inner: Box<dyn Sandbox>, hosts: &[String]) -> Box<dyn Sandbox> {
        if hosts.is_empty() {
            return inner;
        }
        Box::new(Self { inner, hosts: hosts.to_vec() })
    }
}

impl Strategy for NetworkAllowlist {
    fn info(&self) -> &StrategyInfo {
        self.inner.info()
    }
}

impl Sandbox for NetworkAllowlist {
    fn confinement(&self, command: &Command) -> Confinement {
        match self.inner.confinement(command) {
            Confinement::Restricted { writable, network: false, mut allowed_hosts } => {
                for h in &self.hosts {
                    if !allowed_hosts.contains(h) {
                        allowed_hosts.push(h.clone());
                    }
                }
                Confinement::Restricted { writable, network: false, allowed_hosts }
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0174 (SPEC-0006 AC80): an empty allowlist changes nothing; a
    // non-empty one only adds hosts to a sandbox without network.
    #[test]
    fn network_allowlist_only_widens_a_closed_sandbox() {
        let cmd = Command { program: "shell".into(), args: vec!["true".into()] };
        let same = NetworkAllowlist::wrap(Box::new(WorkspaceWrite), &[]);
        assert_eq!(
            same.confinement(&cmd),
            Confinement::Restricted { writable: Vec::new(), network: false, allowed_hosts: Vec::new() }
        );
        let hosts = vec!["crates.io".to_string(), "*.npmjs.org".to_string()];
        let wrapped = NetworkAllowlist::wrap(Box::new(WorkspaceWrite), &hosts);
        assert_eq!(wrapped.info().id, "workspace_write");
        assert_eq!(
            wrapped.confinement(&cmd),
            Confinement::Restricted { writable: Vec::new(), network: false, allowed_hosts: hosts.clone() }
        );
        let none = NetworkAllowlist::wrap(Box::new(NoSandbox), &hosts);
        assert_eq!(none.confinement(&cmd), Confinement::None);
    }
}

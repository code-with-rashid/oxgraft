//! Named subagents (GRAFT-0106, after OpenCode's agents and Claude Code's
//! `.claude/agents`): `<name>.md` in `.agents/agents/` or `.claude/agents/`
//! with `description` and optional `tools` in YAML front matter; the body is
//! the agent's instructions. Subagents stay read-only whatever `tools` says,
//! unless the model starts one as a writing subagent (`isolation:
//! "worktree"`), which may then use the writer tools its list names.
//! The user's own (home) agents always load and come first; a repository's
//! agents load only when the workspace is trusted, since the model may start
//! them on its own.

use std::path::{Path, PathBuf};

use oxgraft_core::SubagentType;

use crate::commands::{body, front_matter_field, home, read_file};

const DIRS: &[&str] = &[".agents/agents", ".claude/agents"];
/// Tool names an agent file may list, Claude Code's (`Read`, `Edit`,
/// `MultiEdit`, `Bash`, …) and Oxgraft's, matched without case, with the
/// Oxgraft tool each stands for. Others are left out with a warning (review
/// fix, iteration 706, SPEC-0005 AC117).
const TOOL_NAMES: &[(&str, &str)] = &[
    ("read", "read"),
    ("ls", "ls"),
    ("glob", "glob"),
    ("grep", "grep"),
    ("map", "map"),
    ("skill", "skill"),
    ("edit", "edit"),
    ("multiedit", "edit"),
    ("write", "write"),
    ("bash", "bash"),
];
const MAX_INSTRUCTIONS: usize = 8_000;

pub fn discover(workspace: &Path, trusted: bool) -> Vec<SubagentType> {
    scan(workspace, trusted).0
}

/// [`discover`], with warnings about tool names an agent file lists that no
/// subagent tool answers to.
pub fn discover_noting(workspace: &Path, trusted: bool) -> (Vec<SubagentType>, Vec<String>) {
    let (found, _, notes) = scan(workspace, trusted);
    (found, notes)
}

/// The `tools` an agent file lists: a comma list (`tools: Read, Grep`), a
/// flow list (`[Read, Grep]`) or a block list (`- Read` lines). `None` when
/// the key is absent.
fn listed_tools(text: &str) -> Option<Vec<String>> {
    let fm = text.strip_prefix("---").and_then(|rest| rest.find("\n---").map(|end| &rest[..end]))?;
    let mut lines = fm.lines();
    let value = lines.by_ref().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == "tools").then(|| v.trim().to_string())
    })?;
    let clean = |t: &str| t.trim().trim_matches(['[', ']', '"', '\'']).trim().to_string();
    let mut names: Vec<String> = value.split(',').map(clean).filter(|t| !t.is_empty()).collect();
    if value.is_empty() {
        names = lines.map_while(|l| l.trim_start().strip_prefix('-').map(clean)).filter(|t| !t.is_empty()).collect();
    }
    Some(names)
}

/// Agent files not loaded because they are not regular files, are too large or
/// can't be read (GRAFT-0194), for `doctor`.
pub fn skipped(workspace: &Path, trusted: bool) -> Vec<(PathBuf, String)> {
    scan(workspace, trusted).1
}

#[allow(clippy::type_complexity)]
fn scan(workspace: &Path, trusted: bool) -> (Vec<SubagentType>, Vec<(PathBuf, String)>, Vec<String>) {
    let mut skipped = Vec::new();
    let mut notes = Vec::new();
    let mut roots: Vec<PathBuf> = home().filter(|h| h != workspace).into_iter().collect();
    if trusted {
        roots.push(workspace.to_path_buf());
    }
    let mut found: Vec<SubagentType> = Vec::new();
    for root in roots {
        for dir in DIRS {
            let Ok(base) = root.join(dir).canonicalize() else { continue };
            let Ok(entries) = std::fs::read_dir(&base) else { continue };
            let mut paths: Vec<PathBuf> =
                entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
            paths.sort();
            for path in paths {
                // Not `is_file()`: a pipe or device is skipped by `read_file`, which names it (GRAFT-0194).
                if !path.canonicalize().is_ok_and(|real| real.starts_with(&base) && !real.is_dir()) {
                    continue;
                }
                let Some(text) = read_file(&path, &mut skipped) else { continue };
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                let name = front_matter_field(&text, "name").unwrap_or(stem);
                let valid = !name.is_empty()
                    && name.len() <= 64
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !valid || found.iter().any(|a| a.name == name) {
                    continue;
                }
                let instructions: String = body(&text).trim().chars().take(MAX_INSTRUCTIONS).collect();
                if instructions.is_empty() {
                    continue;
                }
                let description: String = front_matter_field(&text, "description")
                    .unwrap_or_else(|| instructions.lines().next().unwrap_or("").to_string())
                    .chars()
                    .take(200)
                    .collect();
                // A list the agent gives bounds it, even when nothing in it is a
                // subagent tool: never "every tool" (fail closed).
                let tools = listed_tools(&text).map(|listed| {
                    let mut tools: Vec<String> = Vec::new();
                    for t in listed {
                        match TOOL_NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(&t)) {
                            Some((_, tool)) if !tools.iter().any(|x| x == tool) => tools.push((*tool).to_string()),
                            Some(_) => {}
                            None => notes.push(format!(
                                "agent `{name}` ({}): tool `{t}` is not a subagent tool; it is left out",
                                path.display()
                            )),
                        }
                    }
                    if tools.is_empty() {
                        notes.push(format!(
                            "agent `{name}` ({}): none of its tools is a subagent tool, so it gets no tools",
                            path.display()
                        ));
                    }
                    tools
                });
                found.push(SubagentType { name, description, instructions, tools });
            }
        }
    }
    (found, skipped, notes)
}

/// Agent files in the workspace itself (loaded or not), for `doctor`.
pub fn repo_files(workspace: &Path) -> usize {
    DIRS.iter()
        .filter_map(|d| std::fs::read_dir(workspace.join(d)).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0106
    #[test]
    fn agents_load_from_trusted_workspaces_only() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".claude/agents")).unwrap();
        std::fs::write(
            ws.join(".claude/agents/reviewer.md"),
            "---\ndescription: Reviews diffs\ntools: Read, Grep, Bash, Edit\n---\nYou review code.\n",
        )
        .unwrap();
        std::fs::write(ws.join(".claude/agents/bad name.md"), "x").unwrap();
        std::fs::write(ws.join(".claude/agents/empty.md"), "---\ndescription: nothing\n---\n").unwrap();
        let ws = ws.canonicalize().unwrap();
        let found = discover(&ws, true);
        let r = found.iter().find(|a| a.name == "reviewer").expect("reviewer loaded");
        assert_eq!(r.description, "Reviews diffs");
        assert_eq!(r.instructions, "You review code.");
        // SPEC-0005 AC117 (review fix, iteration 706): Claude Code names map to
        // Oxgraft's tools, writer tools included (a read-only subagent still
        // gets only the read-only ones, in core).
        assert_eq!(r.tools.as_deref(), Some(&["read", "grep", "bash", "edit"].map(String::from)[..]));
        assert!(!found.iter().any(|a| a.name == "bad name" || a.name == "empty"));
        assert!(!discover(&ws, false).iter().any(|a| a.name == "reviewer"), "untrusted repo agents are ignored");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC117 (review fix, iteration 706): a named agent's `tools`
    // list maps Claude Code's names (`Edit`, `MultiEdit`, `Write`, `Bash`) to
    // Oxgraft's tools, in comma, flow and block form; unknown names are left
    // out with a warning, and a list that maps to nothing gives no tools,
    // never all of them. No `tools` key: all (None).
    #[test]
    fn agent_tool_lists_map_claude_code_names_and_fail_closed() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        let write = |name: &str, fm: &str| {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), format!("---\n{fm}---\nDo it.\n")).unwrap()
        };
        write("editor", "description: edits\ntools: [Read, Edit, MultiEdit, Write, Bash]\n");
        write("block", "description: block\ntools:\n  - Read\n  - Write\n");
        write("web", "description: web\ntools: WebFetch, NotebookEdit\n");
        write("open", "description: open\n");
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        let tools = |n: &str| found.iter().find(|a| a.name == n).unwrap().tools.clone();
        let v = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(tools("editor"), v(&["read", "edit", "write", "bash"]));
        assert_eq!(tools("block"), v(&["read", "write"]));
        assert_eq!(tools("web"), Some(Vec::new()), "nothing maps: no tools, not all");
        assert_eq!(tools("open"), None);
        assert!(notes.iter().any(|n| n.contains("`WebFetch`") && n.contains("left out")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("`web`") && n.contains("gets no tools")), "{notes:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

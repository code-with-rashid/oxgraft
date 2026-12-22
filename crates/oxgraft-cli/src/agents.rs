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

use crate::commands::{body, front_matter, front_matter_field, home, read_file};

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

/// The `tools` an agent file gives, read from its top-level front-matter key
/// (an indented `tools:` belongs to another key).
#[derive(Debug, PartialEq)]
enum Listed {
    /// No `tools` key, or an empty or null value (`tools:`, `tools: null`,
    /// `tools: ~`): every subagent tool, as Claude Code inherits all.
    All,
    /// A comma list (`tools: Read, Grep`), a flow list (`[Read, Grep]`) or a
    /// block list (`- Read` lines).
    List(Vec<String>),
    /// OpenCode's map (`write: false` lines, or a flow map `{write:
    /// false}`): every subagent tool, with the ones set to `false` turned
    /// off, in order (a `*` in a name matches any text). The value is as
    /// written.
    Map(Vec<(String, String)>),
    /// A block that holds something but no valid entry, or mixes forms, or
    /// a value that can't be read as a list or map: no tools, with a
    /// warning saying why (fail closed; SPEC-0005 AC134, AC147).
    Invalid(String),
}

fn listed_tools(text: &str) -> Listed {
    // A leading BOM is skipped, and front matter that can't be read
    // exactly gives no tools (review fix, SPEC-0006 AC393, AC394).
    let fm = match front_matter(text) {
        Ok(Some((fm, _))) => fm,
        Ok(None) => return Listed::All,
        Err(why) => return Listed::Invalid(why),
    };
    // A top-level key written in a form not read here (explicit `? key`,
    // escapes in a double-quoted key, a tag, anchor, alias or merge key, a
    // flow collection) could be `tools`: no tools (AC394). A prose line
    // continuing a value (a markdown bullet or quote) is not one, unless it
    // could make or change `tools` (AC405).
    if let Some(line) = unreadable_line(fm) {
        return Listed::Invalid(format!("its front matter has a key Oxgraft can't read exactly (`{}`)", line.trim()));
    }
    let key = tools_key;
    if fm.lines().filter(|l| key(l).is_some()).count() > 1 {
        return Listed::Invalid("`tools` is set more than once".into());
    }
    let mut lines = fm.lines();
    let Some(value) = lines.by_ref().find_map(key) else { return Listed::All };
    let value = uncomment(&value);
    let null = matches!(value.as_str(), "null" | "Null" | "NULL" | "~");
    // The lines that follow: indented ones, or `- ` lines at the key's own
    // indent (a YAML compact list). Comment and blank lines are dropped
    // before the form is chosen (review-regress5, SPEC-0005 AC134).
    let nested: Vec<String> = lines
        .take_while(|l| l.starts_with([' ', '\t', '-', '#']) || l.trim().is_empty())
        .map(uncomment)
        .filter(|l| !l.is_empty())
        .collect();
    if !value.is_empty() && !null {
        // A YAML form not read here (a block scalar, an anchor or alias, a
        // tag) fails closed rather than being read as tool names (AC147).
        if value.starts_with(['|', '>', '&', '*', '!', '%', '@', '`']) {
            return Listed::Invalid(format!("its `tools` value `{value}` is not a list or map Oxgraft reads"));
        }
        if !nested.is_empty() {
            return Listed::Invalid("`tools` has a value and lines below it".into());
        }
        return inline(&value);
    }
    if nested.is_empty() {
        return Listed::All;
    }
    if null {
        return Listed::Invalid("`tools` is null but lines follow it".into());
    }
    // A flow list or map on the lines below the key (`tools:` then
    // `  {write: false}`), read as on the key's own line (AC146).
    if nested[0].starts_with(['[', '{']) {
        return inline(&nested.join(" "));
    }
    let dashed = nested.iter().filter(|l| l.starts_with('-')).count();
    if dashed == nested.len() {
        let names: Vec<String> = nested.iter().map(|l| clean(&l[1..])).filter(|t| !t.is_empty()).collect();
        if names.is_empty() {
            return Listed::Invalid("its `tools` list names no tool".into());
        }
        if names.iter().any(|n| n.contains([':', '[', ']', '{', '}'])) {
            return Listed::Invalid("its `tools` list holds something other than tool names".into());
        }
        return Listed::List(names);
    }
    if dashed > 0 {
        return Listed::Invalid("its `tools` block mixes list (`- name`) and map (`name: true`) lines".into());
    }
    // A map needs at least one `name: value` line; a value other than true
    // or false turns that tool off (AC119).
    if !nested.iter().any(|l| l.split_once(':').is_some_and(|(k, _)| !clean(k).is_empty())) {
        return Listed::Invalid("its `tools` block has no `name: true|false` entry".into());
    }
    Listed::Map(
        nested
            .iter()
            .map(|l| match l.split_once(':') {
                Some((k, v)) => (clean(k), clean(v)),
                None => (clean(l), String::new()),
            })
            .collect(),
    )
}

/// The value of a top-level `tools` key on this line: no indentation (review
/// fix, iteration 728); quoted or not (`"tools":`, `'tools':`; review fix,
/// SPEC-0005 AC146).
fn tools_key(l: &str) -> Option<String> {
    if l.starts_with([' ', '\t']) {
        return None;
    }
    let (k, v) = l.split_once(':')?;
    let k = k.trim();
    let unquoted = ['"', '\''].iter().find_map(|q| k.strip_prefix(*q).and_then(|k| k.strip_suffix(*q)));
    (unquoted.unwrap_or(k) == "tools").then(|| v.trim().to_string())
}

/// The first top-level front-matter line [`listed_tools`] can't read exactly
/// in a way that matters for `tools`, if any.
///
/// Always refused (SPEC-0006 AC394): a line that starts a key in a form not
/// read here, any of which may stand for `tools`: an explicit key (`? tools`),
/// a double-quoted key with escapes (`"tool\x73"`), an anchor (`&a tools`), a
/// tag (`!!str tools`, `!!binary …`), a merge key (`<<`), a flow mapping or a
/// directive (`%`).
///
/// A line YAML can't start a key with at all (a markdown bullet `* x` or
/// `**bold**`, a quote `> x`, `| x`, a link `[x](y)`, an image `![x](y)`,
/// `` `code` ``, `@name`) is read the way lenient readers read it: as more of
/// the value above it, for instance a long `description` (AC405). Strict YAML
/// rejects every such line, so only a lenient reader matters, and it is
/// refused only when it could make or change `tools` (AC411): it continues
/// the `tools` key's own lines, its key with the markdown around it taken off
/// is `tools` (`* tools: x`, `` `tools`: x ``, `[tools]: x`), it holds an
/// escape (`\`), or it is an alias (`*a`) of an anchor this front matter
/// defines, under any reader's idea of where the name ends (AC410). Merely
/// naming tools in prose (`**Tools:** Read only`, `| Tool | Use |`) is not
/// one: YAML keys are case-sensitive, and `**Tools` is no name a reader
/// takes as `tools`. Any other line with no `:` (and no `- ` list item)
/// right after the `tools` key's own lines is refused the same way, except
/// a bare tag line such as `<example>` after a non-empty value: folding it
/// into the value adds no tool name.
fn unreadable_line(fm: &str) -> Option<&str> {
    let anchors: Vec<&str> = names_after(fm, '&').into_iter().flat_map(name_readings).collect();
    // Within the `tools` key's own lines: `Some(true)` once it has a value.
    let mut tools: Option<bool> = None;
    for line in fm.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some(has_value) = tools.as_mut()
                && !line.trim_start().starts_with('#')
            {
                *has_value = true;
            }
            continue;
        }
        let tag = line.strip_prefix("!!").or_else(|| line.strip_prefix('!'));
        if line.starts_with(['?', '&', '{', '%'])
            || line.starts_with("<<")
            || tag.is_some_and(|t| t.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '<' | '%')))
            || line.strip_prefix('"').is_some_and(|rest| rest.split('"').next().is_some_and(|k| k.contains('\\')))
        {
            return Some(line);
        }
        if line.starts_with(['*', '!', '[', '|', '>', '`', '@']) {
            let markup_key = line.split_once(':').map(|(k, _)| k.trim_matches(MARKUP));
            let could_be_tools = tools.is_some()
                || markup_key == Some("tools")
                || line.contains('\\')
                || names_after(line, '*').into_iter().flat_map(name_readings).any(|a| anchors.contains(&a));
            if could_be_tools {
                return Some(line);
            }
            continue;
        }
        if let Some(has_value) = tools {
            if line.starts_with('-') {
                tools = Some(true);
                continue;
            }
            if !line.contains(':') {
                // Prose right below `tools`: a reader could fold it into the value.
                if has_value && bare_tag(line) {
                    continue;
                }
                return Some(line);
            }
        }
        tools = tools_key(line).map(|v| {
            let v = uncomment(&v);
            !v.is_empty() && !matches!(v.as_str(), "null" | "Null" | "NULL" | "~")
        });
    }
    None
}

/// Markdown around a prose line's would-be key (`* `, `**`, `> `, `` ` ``,
/// `[…]`, quotes), taken off to see whether a lenient reader could take the
/// key as `tools` (SPEC-0006 AC411).
const MARKUP: &[char] = &['*', '>', '|', '`', '!', '@', '[', ']', '(', ')', '_', '~', '"', '\'', ' ', '\t'];

/// A line that is one XML-like tag and nothing else (`<example>`,
/// `</commentary>`), whose name is no tool's (SPEC-0006 AC411).
fn bare_tag(line: &str) -> bool {
    let line = line.trim_end();
    let Some(name) = line.strip_prefix('<').and_then(|l| l.strip_suffix('>')) else { return false };
    let name = name.strip_prefix('/').unwrap_or(name).to_ascii_lowercase();
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        && !name.contains("tool")
        && !TOOL_NAMES.iter().any(|(n, _)| *n == name)
}

/// Anchor (`&`) or alias (`*`) names in `text`: the marker at the start of
/// a line or after a space or flow indicator, followed by a name up to a
/// space or flow indicator (YAML 1.2's reading; see [`name_readings`]).
fn names_after(text: &str, marker: char) -> Vec<&str> {
    let mut names = Vec::new();
    let mut prev = None;
    for (i, c) in text.char_indices() {
        if c == marker && prev.is_none_or(|p: char| p.is_whitespace() || matches!(p, '[' | '{' | ',')) {
            let rest = &text[i + c.len_utf8()..];
            let end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | '[' | ']' | '{' | '}'))
                .unwrap_or(rest.len());
            if end > 0 {
                names.push(&rest[..end]);
            }
        }
        prev = Some(c);
    }
    names
}

/// Every name a YAML reader could take an anchor or alias token for: all of
/// it (YAML 1.2, where `:` may be part of a name), the part before its
/// first `:` (an alias used as a key, `*k: x`), and the leading letters,
/// digits, `-` and `_` (PyYAML and libyaml, which end a name there; `*k-:`
/// is `k-`). An alias that matches an anchor under any of them could stand
/// for that anchor's value, `tools` included (review fix, SPEC-0006 AC410).
fn name_readings(token: &str) -> impl Iterator<Item = &str> {
    let before_colon = token.split(':').next().unwrap_or(token);
    let plain = token.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))).unwrap_or(token.len());
    [token, before_colon, &token[..plain]].into_iter().filter(|n| !n.is_empty())
}

/// A name or value without the spaces, brackets and quotes around it.
fn clean(t: &str) -> String {
    t.trim().trim_matches(['[', ']', '"', '\'']).trim().to_string()
}

/// A YAML comment is not a name: a trailing one, or the whole value.
fn uncomment(t: &str) -> String {
    let t = t.trim();
    if t.starts_with('#') { String::new() } else { t.split(" #").next().unwrap_or("").trim().to_string() }
}

/// A `tools` value written on one line (or a flow collection joined from
/// several): a comma list (`Read, Grep`), a flow list (`[Read, Grep]`) or
/// OpenCode's flow map (`{write: false, bash: false}`, read as the block
/// map is; SPEC-0005 AC146). Anything else, such as an unclosed bracket or
/// a nested collection, gives no tools with a warning (AC147).
fn inline(value: &str) -> Listed {
    let unparsable = || Listed::Invalid(format!("its `tools` value `{value}` can't be read as a list or map"));
    let nests = |t: &str| t.contains(['[', ']', '{', '}']);
    if let Some(rest) = value.strip_prefix('{') {
        let Some(inner) = rest.strip_suffix('}') else { return unparsable() };
        if nests(inner) {
            return unparsable();
        }
        let entries: Vec<(String, String)> = inner
            .split(',')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|e| match e.split_once(':') {
                Some((k, v)) => (clean(k), clean(v)),
                None => (clean(e), String::new()),
            })
            .collect();
        if entries.iter().any(|(k, _)| k.is_empty()) {
            return unparsable();
        }
        return Listed::Map(entries);
    }
    let inner = match value.strip_prefix('[') {
        Some(rest) => match rest.strip_suffix(']') {
            Some(inner) => inner,
            None => return unparsable(),
        },
        None => value,
    };
    if nests(inner) || inner.contains(':') {
        return unparsable();
    }
    Listed::List(inner.split(',').map(clean).filter(|t| !t.is_empty()).collect())
}

/// Whether `name` matches `pattern`, where `*` matches any text.
fn glob_match(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern.eq_ignore_ascii_case(name),
        Some((head, rest)) => {
            let lower = name.to_ascii_lowercase();
            let head = head.to_ascii_lowercase();
            lower.starts_with(&head)
                && (0..=lower.len() - head.len()).any(|i| glob_match(rest, &lower[head.len() + i..]))
        }
    }
}

/// Every subagent tool, in the order [`TOOL_NAMES`] gives them.
fn all_tools() -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for (_, tool) in TOOL_NAMES {
        if !all.iter().any(|t| t == tool) {
            all.push((*tool).to_string());
        }
    }
    all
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
                let tools = match listed_tools(&text) {
                    Listed::All => None,
                    Listed::Invalid(why) => {
                        notes.push(format!("agent `{name}` ({}): {why}, so it gets no tools", path.display()));
                        Some(Vec::new())
                    }
                    // A list the agent gives bounds it, even when nothing in it is a
                    // subagent tool: never "every tool" (fail closed).
                    Listed::List(listed) => {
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
                        Some(tools)
                    }
                    // OpenCode's map: every tool, those set to `false` off. A
                    // value that is not `true` or `false` turns the tool off
                    // too, with a warning (fail closed; review fix, iteration 728).
                    Listed::Map(entries) => {
                        let mut on = all_tools();
                        let mut enabled: Vec<bool> = vec![true; on.len()];
                        for (key, value) in entries {
                            let set = match value.to_ascii_lowercase().as_str() {
                                "true" => true,
                                "false" => false,
                                _ => {
                                    notes.push(format!(
                                        "agent `{name}` ({}): tool `{key}` is set to `{value}`, not true or false; \
                                         it is turned off",
                                        path.display()
                                    ));
                                    false
                                }
                            };
                            let mut matched = false;
                            for (n, tool) in TOOL_NAMES {
                                if glob_match(&key, n) {
                                    matched = true;
                                    if let Some(i) = on.iter().position(|t| t == tool) {
                                        enabled[i] = set;
                                    }
                                }
                            }
                            if !matched && !key.contains('*') {
                                notes.push(format!(
                                    "agent `{name}` ({}): tool `{key}` is not a subagent tool; it is ignored",
                                    path.display()
                                ));
                            }
                        }
                        let mut i = 0;
                        on.retain(|_| {
                            i += 1;
                            enabled[i - 1]
                        });
                        Some(on)
                    }
                };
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

    // SPEC-0005 AC119 (review fix, iteration 728): an empty or null `tools`
    // inherits every subagent tool (as in Claude Code); OpenCode's map form
    // turns tools off by name; only a top-level `tools` key counts.
    #[test]
    fn agent_tool_lists_read_null_maps_and_only_top_level_keys() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-forms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        let write = |name: &str, fm: &str| {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), format!("---\n{fm}---\nDo it.\n")).unwrap()
        };
        write("empty", "description: empty\ntools:\n");
        write("null", "description: null\ntools: null\n");
        write("tilde", "description: tilde\ntools: ~\n");
        write("map", "description: map\ntools:\n  write: false\n  Bash: false\n  edit: true\n  webfetch: false\n");
        write("glob", "description: glob\ntools:\n  \"*\": false\n  read: true\n");
        write("odd", "description: odd\ntools:\n  write: ask\n");
        write("nested", "description: nested\nmetadata:\n  tools: Read\n");
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        let tools = |n: &str| found.iter().find(|a| a.name == n).unwrap().tools.clone();
        let v = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(tools("empty"), None, "an empty value inherits every tool");
        assert_eq!(tools("null"), None);
        assert_eq!(tools("tilde"), None);
        assert_eq!(tools("map"), v(&["read", "ls", "glob", "grep", "map", "skill", "edit"]));
        assert_eq!(tools("glob"), v(&["read"]));
        assert_eq!(tools("odd"), v(&["read", "ls", "glob", "grep", "map", "skill", "edit", "bash"]), "fail closed");
        assert_eq!(tools("nested"), None, "a nested `tools` key is not the agent's list");
        assert!(notes.iter().any(|n| n.contains("`webfetch`") && n.contains("not a subagent tool")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("`odd`") && n.contains("`ask`")), "{notes:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC134 (review-regress5, iteration 743): a YAML block list
    // with no indent, and comment or blank lines inside a block, are read as
    // the list they are; a block mixing list and map lines, or one with
    // content but no valid entry, gives no tools with a warning.
    #[test]
    fn agent_tool_blocks_read_compact_lists_and_comments() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-blocks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        let write = |name: &str, fm: &str| {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), format!("---\n{fm}---\nDo it.\n")).unwrap()
        };
        write("compact", "description: compact\ntools:\n- Read\n- Grep\n");
        write("compact-next", "tools:\n- Read\ndescription: compact then a key\n");
        write("commented", "description: commented\ntools:\n  # read-only\n  - Read\n\n  - Grep # search\n");
        write("map-comment", "description: map\ntools:\n  # no writes\n  write: false\n  edit: false\n");
        write("mixed", "description: mixed\ntools:\n  - Read\n  write: false\n");
        write("junk", "description: junk\ntools:\n  Read Grep\n");
        write("dashes", "description: dashes\ntools:\n  -\n  - \"\"\n");
        write("only-comment", "description: only a comment\ntools: # none yet\n");
        write("null-then-list", "description: odd\ntools: ~\n  - Read\n");
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        let tools = |n: &str| found.iter().find(|a| a.name == n).unwrap().tools.clone();
        let v = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(tools("compact"), v(&["read", "grep"]));
        assert_eq!(tools("compact-next"), v(&["read"]));
        assert_eq!(found.iter().find(|a| a.name == "compact-next").unwrap().description, "compact then a key");
        assert_eq!(tools("commented"), v(&["read", "grep"]));
        assert_eq!(tools("map-comment"), v(&["read", "ls", "glob", "grep", "map", "skill", "bash"]));
        for n in ["mixed", "junk", "dashes", "null-then-list"] {
            assert_eq!(tools(n), Some(Vec::new()), "{n}: no tools, never all");
            assert!(notes.iter().any(|m| m.contains(&format!("`{n}`")) && m.contains("no tools")), "{n}: {notes:?}");
        }
        assert_eq!(tools("only-comment"), None, "a comment is no value: every tool, as for `tools:`");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC146 (review fix 12): a quoted `tools` key is the agent's
    // list (before, it was not seen and the agent got every tool), and
    // OpenCode's flow map is read as the block map is, on the key's line or
    // below it.
    #[test]
    fn agent_tool_lists_read_quoted_keys_and_flow_maps() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        let write = |name: &str, fm: &str| {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), format!("---\n{fm}---\nDo it.\n")).unwrap()
        };
        write("double", "description: double\n\"tools\": [Read]\n");
        write("single", "description: single\n'tools': Read, Grep\n");
        write("quoted-block", "description: quoted block\n\"tools\":\n  - Grep\n");
        write("flow-map", "description: flow map\ntools: {write: false, bash: false, \"edit\": false}\n");
        write("flow-below", "description: flow below\ntools:\n  {write: false,\n   bash: false}\n");
        write("flow-list-below", "description: flow list below\ntools:\n  [Read, Grep]\n");
        write("flow-empty", "description: empty flow map\ntools: {}\n");
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        let tools = |n: &str| found.iter().find(|a| a.name == n).unwrap().tools.clone();
        let v = |t: &[&str]| Some(t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(tools("double"), v(&["read"]));
        assert_eq!(tools("single"), v(&["read", "grep"]));
        assert_eq!(tools("quoted-block"), v(&["grep"]));
        assert_eq!(tools("flow-map"), v(&["read", "ls", "glob", "grep", "map", "skill"]));
        assert_eq!(tools("flow-below"), v(&["read", "ls", "glob", "grep", "map", "skill", "edit"]));
        assert_eq!(tools("flow-list-below"), v(&["read", "grep"]));
        assert_eq!(tools("flow-empty"), v(&["read", "ls", "glob", "grep", "map", "skill", "edit", "write", "bash"]));
        assert!(notes.is_empty(), "{notes:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC147 (review fix 12): a `tools` value that can't be read
    // as a list or map (an unclosed bracket, a nested collection, a block
    // scalar, an alias, a value with lines below it, a key given twice)
    // gives no tools with a warning, never every tool.
    #[test]
    fn unreadable_tool_values_fail_closed() {
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        let write = |name: &str, fm: &str| {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), format!("---\n{fm}---\nDo it.\n")).unwrap()
        };
        let bad = [
            ("unclosed", "tools: [Read, Grep\n"),
            ("unclosed-map", "tools: {write: false\n"),
            ("nested", "tools: [Read, [Grep]]\n"),
            ("nested-map", "tools: {write: {x: 1}}\n"),
            ("map-in-list", "tools: write: false\n"),
            ("scalar", "tools: |\n  Read\n"),
            ("alias", "tools: *all\n"),
            ("value-and-block", "tools: Read\n  - Grep\n"),
            ("twice", "tools: Read\n\"tools\":\n"),
            ("map-item", "tools:\n  - {write: false}\n"),
            ("empty-key", "tools: {: false}\n"),
        ];
        for (name, fm) in bad {
            write(name, &format!("description: {name}\n{fm}"));
        }
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        for (name, _) in bad {
            let tools = found.iter().find(|a| a.name == name).unwrap().tools.clone();
            assert_eq!(tools, Some(Vec::new()), "{name}: no tools, never all");
            assert!(
                notes.iter().any(|m| m.contains(&format!("`{name}`")) && m.contains("no tools")),
                "{name}: {notes:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC393 (review fix, iteration 800): a UTF-8 BOM before the
    // front matter (common from Windows editors) is skipped, so its `tools`,
    // `name` and `description` count and the body is the instructions.
    #[test]
    fn a_byte_order_mark_does_not_hide_agent_front_matter() {
        let fm = "\u{feff}---\nname: bommed\ndescription: has a BOM\ntools: [Read]\n---\nDo it.\n";
        assert_eq!(listed_tools(fm), Listed::List(vec!["Read".into()]));
        assert_eq!(listed_tools("\u{feff}---\r\ntools: Grep\r\n---\r\nDo it.\r\n"), Listed::List(vec!["Grep".into()]));
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-bom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        std::fs::write(ws.join(".agents/agents/file.md"), fm).unwrap();
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        let a = found.iter().find(|a| a.name == "bommed").expect("named from its front matter");
        assert_eq!(a.tools.as_deref(), Some(&["read".to_string()][..]));
        assert_eq!(a.description, "has a BOM");
        assert_eq!(a.instructions, "Do it.");
        assert!(notes.is_empty(), "{notes:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC394 (review fix, iteration 801): a file that starts with
    // `---` but whose front matter can't be read exactly (a first line or a
    // line inside that is not a bare `---` fence, no closing fence, an
    // explicit, escaped, tagged, anchored or merge key) gives the agent no
    // tools with a warning, never every tool.
    #[test]
    fn unreadable_agent_front_matter_fails_closed() {
        let bad = [
            ("fence-x", "---x\ntools: [Read]\n---\nDo it.\n"),
            ("early-end", "---\ndescription: d\n---x\ntools: [Read]\n---\nDo it.\n"),
            ("doc-end", "---\ndescription: d\n...\ntools: [Read]\n---\nDo it.\n"),
            ("unclosed", "---\ntools: [Read]\nDo it.\n"),
            ("escaped", "---\n\"to\\u006fls\": [Read]\n---\nDo it.\n"),
            ("escaped-x", "---\n\"tool\\x73\": [Read]\n---\nDo it.\n"),
            ("explicit", "---\n? tools\n: [Read]\n---\nDo it.\n"),
            ("tagged", "---\n!!str tools: [Read]\n---\nDo it.\n"),
            ("anchored", "---\n&k tools: [Read]\n---\nDo it.\n"),
            ("merge", "---\n<<: {tools: [Read]}\n---\nDo it.\n"),
            ("flow", "---\n{tools: [Read]}\n---\nDo it.\n"),
            ("bom-escaped", "\u{feff}---\n\"tool\\u0073\": [Read]\n---\nDo it.\n"),
        ];
        for (name, text) in bad {
            assert!(matches!(listed_tools(text), Listed::Invalid(_)), "{name}: {:?}", listed_tools(text));
        }
        // What is still read: no front matter, a fence with trailing spaces,
        // a quoted key without escapes, `---` inside an indented value.
        assert_eq!(listed_tools("No front matter.\n"), Listed::All);
        assert_eq!(listed_tools("--- \ntools: [Read]\n---  \nDo it.\n"), Listed::List(vec!["Read".into()]));
        assert_eq!(listed_tools("---\n\"tools\": [Read]\n---\n"), Listed::List(vec!["Read".into()]));
        assert_eq!(
            listed_tools("---\ndescription: |\n  --- a rule\ntools: [Grep]\n---\n"),
            Listed::List(vec!["Grep".into()])
        );
        // An ellipsis that starts a line of prose is not a document end (AC405).
        assert_eq!(
            listed_tools("---\ndescription: d\n...and more\ntools: [Read]\n---\n"),
            Listed::List(vec!["Read".into()])
        );
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-badfm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        for (name, text) in bad {
            std::fs::write(ws.join(format!(".agents/agents/{name}.md")), text).unwrap();
        }
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        for (name, _) in bad {
            let tools = found.iter().find(|a| a.name == name).unwrap().tools.clone();
            assert_eq!(tools, Some(Vec::new()), "{name}: no tools, never all");
            assert!(
                notes.iter().any(|m| m.contains(&format!("`{name}`")) && m.contains("no tools")),
                "{name}: {notes:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Community Claude Code agents whose `description` goes on over
    /// unindented lines (examples, markdown bullets, quotes, tables, links).
    const COMMUNITY: &[(&str, &str)] = &[
        ("code-reviewer", include_str!("../tests/fixtures/agents/code-reviewer.md")),
        ("test-runner", include_str!("../tests/fixtures/agents/test-runner.md")),
        ("docs-writer", include_str!("../tests/fixtures/agents/docs-writer.md")),
        ("security-auditor", include_str!("../tests/fixtures/agents/security-auditor.md")),
        ("release-notes", include_str!("../tests/fixtures/agents/release-notes.md")),
        ("repo-explorer", include_str!("../tests/fixtures/agents/repo-explorer.md")),
        ("planner", include_str!("../tests/fixtures/agents/planner.md")),
    ];

    // SPEC-0006 AC405 (review fix, iteration 824; amends AC394): prose lines
    // that continue a value (bullets, quotes, tables, links, images, code,
    // `@name`, a leading ellipsis) don't take an agent's tools away; a line
    // of that kind that could make or change `tools` still does.
    #[test]
    fn community_agents_with_prose_descriptions_keep_their_tools() {
        let list = |names: &[&str]| Listed::List(names.iter().map(|n| n.to_string()).collect());
        let expected = [
            list(&["Read", "Grep", "Glob"]),
            list(&["Bash", "Read", "Edit"]),
            Listed::All,
            list(&["Read", "Grep"]),
            list(&["Read", "Grep", "Bash"]),
            list(&["Read", "Grep", "Glob"]),
            list(&["Read", "Grep"]),
        ];
        for ((name, text), want) in COMMUNITY.iter().zip(expected) {
            assert_eq!(listed_tools(text), want, "{name}");
        }
        let ws = std::env::temp_dir().join(format!("oxgraft-agents-community-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".claude/agents")).unwrap();
        for (name, text) in COMMUNITY {
            std::fs::write(ws.join(format!(".claude/agents/{name}.md")), text).unwrap();
        }
        let ws = ws.canonicalize().unwrap();
        let (found, notes) = discover_noting(&ws, true);
        assert!(notes.is_empty(), "{notes:?}");
        let tools = |name: &str| found.iter().find(|a| a.name == name).unwrap().tools.clone();
        assert_eq!(tools("code-reviewer"), Some(vec!["read".into(), "grep".into(), "glob".into()]));
        assert_eq!(tools("test-runner"), Some(vec!["bash".into(), "read".into(), "edit".into()]));
        assert_eq!(tools("docs-writer"), None);
        let reviewer = found.iter().find(|a| a.name == "code-reviewer").unwrap();
        assert!(reviewer.description.starts_with("Use this agent right after"), "{}", reviewer.description);
        assert!(reviewer.instructions.starts_with("You are a senior code reviewer."));
        let _ = std::fs::remove_dir_all(&ws);

        // Still refused: such a line that could make or change `tools`.
        let bad = [
            ("bullet-key", "---\ndescription: d\n* tools: [Bash]\n---\n"),
            ("quote-key", "---\ndescription: d\n> tools: Bash\ntools: [Read]\n---\n"),
            ("continues-tools", "---\ntools: Read\n> , Bash\n---\n"),
            ("continues-block", "---\ntools:\n  - Read\n| Bash\n---\n"),
            ("prose-after-tools", "---\ntools: Read\nand Bash\n---\n"),
            ("escape", "---\ndescription: d\n`to\\u006fls`: [Bash]\n---\n"),
            ("alias", "---\nname: &k tools\n*k : [Bash]\n---\n"),
            ("local-tag", "---\n!t x: [Bash]\n---\n"),
            ("binary-tag", "---\n!!binary dG9vbHM=: [Bash]\n---\n"),
            ("doc-end-comment", "---\ndescription: d\n... # end\ntools: [Read]\n---\n"),
            ("doc-end-tools", "---\ndescription: d\n... tools: [Bash]\n---\n"),
        ];
        for (name, text) in bad {
            assert!(matches!(listed_tools(text), Listed::Invalid(_)), "{name}: {:?}", listed_tools(text));
        }
        // An alias with no matching anchor is prose (`**bold**`), and the
        // body of a command keeps a leading-ellipsis line in its front matter.
        assert_eq!(
            listed_tools("---\ndescription: d\n**Note:** be brief\n*k fine\ntools: [Read]\n---\n"),
            list(&["Read"])
        );
        assert_eq!(body("---\ndescription: d\n...more\n---\nBody.\n"), "Body.\n");
    }

    // SPEC-0006 AC410 (review fix, iteration 843; amends AC405): an alias
    // matches an anchor however a reader ends its name: PyYAML reads
    // `name: &k tools` then `*k: [Read]` as `{name: tools, tools: [Read]}`,
    // so such a file gives no tools, never every tool.
    #[test]
    fn an_alias_key_of_a_defined_anchor_fails_closed() {
        let bad = [
            ("colon", "---\nname: &k tools\n*k: [Read]\n---\n"),
            ("dash-colon", "---\nname: &k- tools\n*k-: [Read]\n---\n"),
            ("space", "---\nname: &k tools\n*k : [Read]\n---\n"),
            ("dotted", "---\nname: &k.x tools\n*k.x: [Read]\n---\n"),
            ("flow-anchor", "---\nnames: [&k tools]\n*k: [Read]\n---\n"),
            ("indented-anchor", "---\nmeta:\n  name: &k tools\n*k: [Read]\n---\n"),
        ];
        for (name, text) in bad {
            assert!(matches!(listed_tools(text), Listed::Invalid(_)), "{name}: {:?}", listed_tools(text));
        }
        // No anchor of that name under any reading: an alias YAML rejects,
        // which lenient readers read as prose.
        assert_eq!(
            listed_tools("---\nname: &k tools\n*kx: note\ntools: [Grep]\n---\n"),
            Listed::List(vec!["Grep".into()])
        );
    }

    // SPEC-0006 AC411 (review fix, iteration 844; amends AC405): prose that
    // merely mentions tools (bullets, quotes, bold, table rows) continues
    // the value above it, and a bare tag line such as `<example>` may follow
    // a `tools` value; lines that could make or change `tools` are still
    // refused.
    #[test]
    fn prose_that_mentions_tools_keeps_an_agents_tools() {
        let read = || Listed::List(vec!["Read".into()]);
        let fm = |line: &str| format!("---\ndescription: An agent.\n{line}\ntools: [Read]\n---\n");
        for line in [
            "* Uses the Read tool to look around.",
            "> Its tools are read-only.",
            "**Tools:** Read only",
            "> Tools: Bash",
            "| Tool | Use |",
            "`Tools` are listed below.",
            "[the tools page](docs/tools.md)",
            "*Tools:** Read",
        ] {
            assert_eq!(listed_tools(&fm(line)), read(), "{line}");
        }
        assert_eq!(listed_tools("---\ntools: Read\n<example>\nuser: hi\n</example>\n---\n"), read());
        assert_eq!(listed_tools("---\ntools:\n  - Read\n<example>\nContext: x\n</example>\n---\n"), read());
        let bad = [
            ("bullet-key", fm("* tools: [Bash]")),
            ("bold-key", fm("**tools:** Bash")),
            ("code-key", fm("`tools`: [Bash]")),
            ("link-key", fm("[tools]: [Bash]")),
            // Right after `tools`, a reader could fold the line into it.
            ("after-tools", "---\ntools: Read\n> and the Bash tool\n---\n".into()),
            ("tag-after-empty", "---\ntools:\n<example>\n---\n".into()),
            ("tag-after-null", "---\ntools: ~\n<example>\n---\n".into()),
            ("tool-tag", "---\ntools: Read\n<bash>\n---\n".into()),
            ("tag-then-prose", "---\ntools: Read\n<example>\nand Bash\n---\n".into()),
            ("tag-with-text", "---\ntools: Read\n<b>Bash</b>\n---\n".into()),
        ];
        for (name, text) in &bad {
            assert!(matches!(listed_tools(text), Listed::Invalid(_)), "{name}: {:?}", listed_tools(text));
        }
    }
}

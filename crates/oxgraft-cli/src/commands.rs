//! Custom commands (GRAFT-0057, after Claude Code's and Gemini CLI's prompt-file
//! commands): `<name>.md` in `.agents/commands/` or `.claude/commands/` (workspace,
//! then home) becomes `/name` in chat and `oxgraft run /name …`. `$ARGUMENTS` in
//! the file is replaced by the rest of the line; YAML front matter is dropped.
//! Commands are prompts, not code, so they need no workspace trust.

use std::path::{Path, PathBuf};

const DIRS: &[&str] = &[".agents/commands", ".claude/commands"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCommand {
    pub name: String,
    pub path: PathBuf,
    pub description: String,
}

pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Commands available in `workspace`. The user's own (home) commands come first,
/// so a repository can't shadow them; files that resolve outside their commands
/// directory (symlinks to secrets) are ignored.
pub fn discover(workspace: &Path) -> Vec<CustomCommand> {
    scan(workspace).0
}

/// The largest command or agent file read (GRAFT-0194).
pub(crate) const MAX_FILE: u64 = 1024 * 1024;

/// Command files not loaded because they are not regular files, are over
/// [`MAX_FILE`] or can't be read (GRAFT-0194), for `doctor`.
pub fn skipped(workspace: &Path) -> Vec<(PathBuf, String)> {
    scan(workspace).1
}

/// Read a command or agent file: a regular file of at most [`MAX_FILE`] bytes,
/// never blocking on a pipe or device (GRAFT-0194).
pub(crate) fn read_file(path: &Path, skipped: &mut Vec<(PathBuf, String)>) -> Option<String> {
    oxgraft_tools::util::read_regular(path, MAX_FILE)
        .map_err(|e| skipped.push((path.to_path_buf(), e.to_string())))
        .ok()
}

fn scan(workspace: &Path) -> (Vec<CustomCommand>, Vec<(PathBuf, String)>) {
    let mut skipped = Vec::new();
    let mut roots: Vec<PathBuf> = home().filter(|h| h != workspace).into_iter().collect();
    roots.push(workspace.to_path_buf());
    let mut found: Vec<CustomCommand> = Vec::new();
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
                let Some(name) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if !valid || found.iter().any(|c| c.name == name) {
                    continue;
                }
                let Some(text) = read_file(&path, &mut skipped) else { continue };
                let description = front_matter_field(&text, "description")
                    .or_else(|| body(&text).lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()))
                    .unwrap_or_default()
                    .chars()
                    .take(80)
                    .collect();
                found.push(CustomCommand { name, path, description });
            }
        }
    }
    (found, skipped)
}

fn front_matter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    Some((&rest[..end], rest[end + 4..].trim_start_matches(['-', '\r', '\n'])))
}

pub(crate) fn front_matter_field(text: &str, key: &str) -> Option<String> {
    let (fm, _) = front_matter(text)?;
    fm.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == key).then(|| v.trim().trim_matches(['"', '\'']).to_string())
    })
}

pub(crate) fn body(text: &str) -> &str {
    front_matter(text).map_or(text, |(_, b)| b)
}

/// If `line` is `/name args` for a known command, the expanded prompt.
pub fn expand(workspace: &Path, line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let command = discover(workspace).into_iter().find(|c| c.name == name)?;
    let text = oxgraft_tools::util::read_regular(&command.path, MAX_FILE).ok()?;
    let body = body(&text).trim();
    let args = args.trim();
    Some(if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", args)
    } else if args.is_empty() {
        body.to_string()
    } else {
        format!("{body}\n\n{args}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0004 AC11
    #[test]
    fn commands_expand_with_arguments() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cmds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/commands")).unwrap();
        std::fs::create_dir_all(ws.join(".claude/commands")).unwrap();
        std::fs::write(
            ws.join(".agents/commands/review.md"),
            "---\ndescription: Review a file\n---\nReview $ARGUMENTS for bugs. Be brief.\n",
        )
        .unwrap();
        std::fs::write(ws.join(".claude/commands/review.md"), "shadowed\n").unwrap();
        std::fs::write(ws.join(".claude/commands/tests.md"), "Run the tests and fix failures.\n").unwrap();
        std::fs::write(ws.join(".claude/commands/bad name.md"), "x").unwrap();
        let found = discover(&ws);
        let names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"review") && names.contains(&"tests") && !names.contains(&"bad name"), "{names:?}");
        assert_eq!(found.iter().find(|c| c.name == "review").unwrap().description, "Review a file");
        assert_eq!(expand(&ws, "/review src/lib.rs").unwrap(), "Review src/lib.rs for bugs. Be brief.");
        assert_eq!(expand(&ws, "/tests").unwrap(), "Run the tests and fix failures.");
        assert_eq!(expand(&ws, "/tests only unit").unwrap(), "Run the tests and fix failures.\n\nonly unit");
        assert!(expand(&ws, "/nope").is_none());
        assert!(expand(&ws, "not a command").is_none());
        #[cfg(unix)]
        {
            let secret = ws.with_extension("secret");
            std::fs::write(&secret, "TOP SECRET").unwrap();
            std::os::unix::fs::symlink(&secret, ws.join(".agents/commands/leak.md")).unwrap();
            assert!(expand(&ws, "/leak").is_none(), "symlinks out of the commands dir are ignored");
            let _ = std::fs::remove_file(&secret);
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC113 (GRAFT-0194)
    #[test]
    fn pipes_and_huge_command_and_agent_files_are_skipped_and_named() {
        let ws = std::env::temp_dir().join(format!("oxgraft-cmds-special-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join(".agents/commands")).unwrap();
        std::fs::create_dir_all(ws.join(".agents/agents")).unwrap();
        std::fs::write(ws.join(".agents/commands/ok.md"), "Do it.\n").unwrap();
        std::fs::write(ws.join(".agents/commands/huge.md"), "x".repeat(MAX_FILE as usize + 1)).unwrap();
        std::fs::write(ws.join(".agents/agents/huge.md"), "x".repeat(MAX_FILE as usize + 1)).unwrap();
        #[cfg(unix)]
        for fifo in [".agents/commands/pipe.md", ".agents/agents/pipe.md"] {
            assert!(std::process::Command::new("mkfifo").arg(ws.join(fifo)).status().unwrap().success());
        }
        let ws = ws.canonicalize().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = ws.clone();
        std::thread::spawn(move || {
            let _ = tx.send((discover(&dir), skipped(&dir), crate::agents::skipped(&dir, true)));
        });
        let (found, commands, agents) =
            rx.recv_timeout(std::time::Duration::from_secs(20)).expect("command discovery blocked");
        let names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"ok") && !names.contains(&"huge") && !names.contains(&"pipe"), "{names:?}");
        for skipped in [&commands, &agents] {
            let ours: Vec<_> = skipped.iter().filter(|(p, _)| p.starts_with(&ws)).collect();
            assert_eq!(ours.len(), if cfg!(unix) { 2 } else { 1 }, "{ours:?}");
            assert!(ours.iter().any(|(p, r)| p.ends_with("huge.md") && r.contains("over the 1024 KiB limit")));
            #[cfg(unix)]
            assert!(ours.iter().any(|(p, r)| p.ends_with("pipe.md") && r.contains("not a regular file")));
        }
        let _ = std::fs::remove_dir_all(&ws);
    }
}

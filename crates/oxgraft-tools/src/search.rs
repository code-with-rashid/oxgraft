use std::path::Path;

use globset::GlobBuilder;
use ignore::WalkBuilder;
use oxgraft_seams::{Action, EditFormat, Tool, ToolContext, ToolOutput, ToolSpec};
use regex::Regex;
use serde_json::{Value, json};

use crate::util::{display, looks_binary, opt_str, resolve, str_field};

const MAX_GLOB: usize = 1_000;
const MAX_MATCHES: usize = 500;
const MAX_MATCH_LINE: usize = 300;
/// Files over this size are not searched.
const MAX_GREP_FILE: u64 = 5 * 1024 * 1024;

macro_rules! try_tool {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(msg) => return ToolOutput::error(msg),
        }
    };
}

/// The walk `glob` and `grep` make, guarded against ignore files that would
/// block it (SPEC-0006 AC297): an error for one at or above `root`; below
/// it, the directories left out.
fn walker(root: &Path) -> Result<(ignore::Walk, crate::util::Unwalked), String> {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(true).git_ignore(true).git_global(false).require_git(false);
    let unwalked = crate::util::guarded_walk(&mut builder, root)?;
    Ok((builder.build(), unwalked))
}

/// A parsed glob (GRAFT-0114, after Claude Code 2.1.334/2.1.336): a leading `./`
/// anchors the pattern at the search root, a bare pattern like `*.rs` matches at
/// any depth, and the literal directory prefix (`src` in `src/**/*.rs`) is where
/// the walk starts, instead of walking the whole tree.
struct GlobPattern {
    matcher: globset::GlobMatcher,
    /// True for a pattern with no `/` (and no `./`): also matched against file names.
    bare: bool,
    /// Literal leading directories, e.g. `src/tools` for `src/tools/*.rs`.
    prefix: String,
}

fn glob_pattern(pattern: &str) -> Result<GlobPattern, String> {
    let mut p = pattern.replace('\\', "/");
    let anchored = p.starts_with("./");
    while let Some(rest) = p.strip_prefix("./") {
        p = rest.trim_start_matches('/').to_string();
    }
    if p.split('/').any(|c| c == "..") {
        return Err(format!(
            "glob `{pattern}` can't contain `..`; pass `path` to search another directory inside the workspace"
        ));
    }
    if p.is_empty() {
        return Err(format!("glob `{pattern}` matches no files; add a file pattern such as `./*.rs`"));
    }
    let bare = !anchored && !p.contains('/');
    let full = if bare { format!("**/{p}") } else { p.clone() };
    let matcher = GlobBuilder::new(&full)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| format!("invalid glob `{pattern}`: {e}"))?;
    let parts: Vec<&str> = p.split('/').collect();
    let literal = |c: &&&str| !c.is_empty() && !c.contains(['*', '?', '[', ']', '{', '}', '\\']);
    let prefix = parts[..parts.len() - 1].iter().take_while(literal).copied().collect::<Vec<_>>().join("/");
    Ok(GlobPattern { matcher, bare, prefix })
}

/// Where to walk for a glob: `base` joined with the pattern's literal prefix, when
/// that is a plain directory inside the workspace (no symlinks on the way, so
/// paths stay relative to `base`); otherwise `base` itself, as before.
fn walk_root(workspace: &Path, base: &Path, glob: &GlobPattern) -> std::path::PathBuf {
    if glob.prefix.is_empty() || !base.is_dir() {
        return base.to_path_buf();
    }
    let narrowed = base.join(&glob.prefix);
    match resolve(workspace, &narrowed.to_string_lossy()) {
        Ok(real) if real == narrowed && real.is_dir() => real,
        _ => base.to_path_buf(),
    }
}

// ------------------------------------------------------------------- glob

#[derive(Debug, Clone, Copy, Default)]
pub struct Glob;

impl Tool for Glob {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "glob".into(),
            description: "Find files by glob pattern (e.g. `**/*.rs`, `src/*.ts`; a bare `*.rs` matches at any depth, `./*.rs` only at the top). Respects .gitignore; \
                skips hidden files. Returns workspace-relative paths, most recently modified first."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Glob pattern"},
                    "path": {"type": "string", "description": "Directory to search (default: workspace root)"}
                },
                "required": ["pattern"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        Action { tool: "glob".into(), resource: input.get("pattern").and_then(Value::as_str).unwrap_or("").into() }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let pattern = try_tool!(str_field(input, "pattern"));
        let base = try_tool!(resolve(ctx.workspace, try_tool!(opt_str(input, "path")).unwrap_or(".")));
        let glob = try_tool!(glob_pattern(pattern));
        let matcher = &glob.matcher;
        // Newest first (GRAFT-0096, as Claude Code's Glob): recently touched files are
        // usually the relevant ones. Ties (and unreadable times) sort by path.
        let (walk, _) = try_tool!(walker(&walk_root(ctx.workspace, &base, &glob)));
        let mut entries: Vec<(std::time::SystemTime, String)> = walk
            .filter_map(Result::ok)
            .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
            .filter_map(|e| {
                let rel = e.path().strip_prefix(&base).ok()?.to_string_lossy().replace('\\', "/");
                if !matcher.is_match(&rel) {
                    return None;
                }
                let mtime = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(std::time::UNIX_EPOCH);
                Some((mtime, display(ctx.workspace, e.path())))
            })
            .collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut found: Vec<String> = entries.into_iter().map(|(_, p)| p).collect();
        let total = found.len();
        if total == 0 {
            return ToolOutput::ok(format!("no files match `{pattern}`"));
        }
        found.truncate(MAX_GLOB);
        let mut out = found.join("\n");
        if total > MAX_GLOB {
            out.push_str(&format!("\n… {} more; narrow the pattern", total - MAX_GLOB));
        }
        ToolOutput::ok(crate::util::cap_output(ctx, "glob", &out))
    }
}

// ------------------------------------------------------------------- grep

/// `grep`. With `symbols` (config `grep_symbols`, GRAFT-0189, trial; off by
/// default) a line `@@ in <definition>` goes before each run of hits in a
/// source file whose enclosing definition differs from the previous hit's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Grep {
    pub symbols: bool,
}

impl Tool for Grep {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        let mut description = "Search file contents with a regular expression (Rust regex syntax). Respects \
            .gitignore. Returns `path:line: text`. Use `glob` to limit files (e.g. `*.py`)."
            .to_string();
        if self.symbols {
            description.push_str(
                " In source files a line `@@ in <definition>` (e.g. `@@ in fn parse_header`) before hits names \
                 the function, class or impl enclosing them; `@@ (top level)` when a later hit has none. \
                 Best effort: read the file when it matters.",
            );
        }
        ToolSpec {
            name: "grep".into(),
            description,
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "Regular expression"},
                    "path": {"type": "string", "description": "Directory or file (default: workspace root)"},
                    "glob": {"type": "string", "description": "Only search files matching this glob"},
                    "context": {"type": "integer", "description": "Lines of context before and after each match (0-5, default 0)"}
                },
                "required": ["pattern"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        Action { tool: "grep".into(), resource: input.get("pattern").and_then(Value::as_str).unwrap_or("").into() }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let pattern = try_tool!(str_field(input, "pattern"));
        let re = try_tool!(Regex::new(pattern).map_err(|e| format!("invalid regex: {e}")));
        let base = try_tool!(resolve(ctx.workspace, try_tool!(opt_str(input, "path")).unwrap_or(".")));
        let filter = match try_tool!(opt_str(input, "glob")) {
            Some(g) => Some(try_tool!(glob_pattern(g))),
            None => None,
        };
        let context = input.get("context").and_then(Value::as_u64).unwrap_or(0).min(5) as usize;
        let mut matches = Vec::new();
        let mut total = 0usize;
        // Hits shown, apart from the output lines (`@@` headers, context lines
        // and `--` count toward the cap, not as hits): review fix 385.
        let mut shown_hits = 0usize;
        let mut full = false;
        let root = filter.as_ref().map_or_else(|| base.clone(), |g| walk_root(ctx.workspace, &base, g));
        let mut skipped = Skipped::default();
        let (walk, unwalked) = try_tool!(walker(&root));
        for entry in walk {
            let entry = match entry {
                Ok(entry) => entry,
                // GRAFT-0196: a directory the walk couldn't read leaves the search incomplete.
                // (Errors in ignore files are not about files left unsearched.)
                Err(e) => {
                    if e.io_error().is_some() {
                        skipped.unlisted += 1;
                        skipped.example(e.to_string());
                    }
                    continue;
                }
            };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            if let Some(f) = &filter {
                let rel = entry.path().strip_prefix(&base).unwrap_or(entry.path()).to_string_lossy().replace('\\', "/");
                let name = entry.file_name().to_string_lossy();
                if !f.matcher.is_match(&rel) && !(f.bare && f.matcher.is_match(name.as_ref())) {
                    continue;
                }
            }
            // Skip huge files (logs, data dumps) rather than loading them (stability).
            if entry.metadata().map(|m| m.len() > MAX_GREP_FILE).unwrap_or(false) {
                skipped.large += 1;
                skipped.example(display(ctx.workspace, entry.path()));
                continue;
            }
            // Only a regular file is opened, and never so that it blocks
            // (SPEC-0006 AC297): one swapped for a pipe after the walk listed
            // it is skipped.
            let bytes = match crate::util::read_regular_bytes(entry.path(), MAX_GREP_FILE) {
                Ok(bytes) => bytes,
                Err(crate::util::ReadSkip::TooLarge { .. }) => {
                    skipped.large += 1;
                    skipped.example(display(ctx.workspace, entry.path()));
                    continue;
                }
                Err(_) => {
                    skipped.unreadable += 1;
                    skipped.example(display(ctx.workspace, entry.path()));
                    continue;
                }
            };
            if looks_binary(&bytes) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let shown = display(ctx.workspace, entry.path());
            let lines: Vec<&str> = text.lines().collect();
            // GRAFT-0189: the enclosing definition last announced in this file.
            let ext = entry.path().extension().and_then(|e| e.to_str()).unwrap_or("");
            let symbols = self.symbols && crate::symbols::supported(ext);
            let mut announced: Option<String> = None;
            // With context (GRAFT-0061, like `grep -C`): `path:N:` marks a match,
            // `path-N-` a context line; `--` separates groups.
            let mut last_shown: Option<usize> = None;
            for (i, line) in lines.iter().enumerate() {
                if !re.is_match(line) {
                    continue;
                }
                total += 1;
                if full {
                    continue;
                }
                let from = i.saturating_sub(context);
                let to = (i + context).min(lines.len().saturating_sub(1));
                let separator = context > 0 && last_shown.is_some_and(|l| from > l + 1);
                let symbol = symbols.then(|| crate::symbols::enclosing(ext, &lines, i));
                let header = symbol.as_ref().is_some_and(|s| *s != announced);
                // The hit and what must come before it fit under the cap, or
                // no later hit is shown (review fix 385).
                let before = i - from.max(last_shown.map_or(0, |l| l + 1)).min(i);
                if matches.len() + usize::from(separator) + usize::from(header) + before + 1 > MAX_MATCHES {
                    full = true;
                    continue;
                }
                if separator {
                    matches.push("--".to_string());
                }
                if let Some(symbol) = symbol.filter(|_| header) {
                    if let Some(label) = &symbol {
                        matches.push(format!("@@ in {label}"));
                    } else {
                        matches.push("@@ (top level)".to_string());
                    }
                    announced = symbol;
                }
                for (j, l) in lines.iter().enumerate().take(to + 1).skip(from) {
                    if last_shown.is_some_and(|shown_to| j <= shown_to) {
                        continue;
                    }
                    // Secrets hidden before the line is clipped (ADR 0021, SPEC-0003 AC179).
                    let l: String = crate::util::mask(ctx, l.trim_end()).chars().take(MAX_MATCH_LINE).collect();
                    let is_match = j == i || (j > i && re.is_match(lines[j]));
                    if is_match && j != i {
                        break; // the next match prints itself, with its own context
                    }
                    if j > i && matches.len() >= MAX_MATCHES {
                        break;
                    }
                    shown_hits += usize::from(j == i);
                    matches.push(if j == i {
                        format!("{shown}:{}: {l}", j + 1)
                    } else {
                        format!("{shown}-{}- {l}", j + 1)
                    });
                    last_shown = Some(j);
                }
            }
        }
        for p in unwalked.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            skipped.unlisted += 1;
            skipped.example(format!("{} (not a regular file)", display(ctx.workspace, p)));
        }
        let note = skipped.note();
        if total == 0 {
            return ToolOutput::ok(match note {
                // GRAFT-0196: not a clean negative when files were left unsearched.
                Some(note) => format!("no matches for `{pattern}` in the files searched\n{note}"),
                None => format!("no matches for `{pattern}`"),
            });
        }
        let mut out = matches.join("\n");
        if total > shown_hits {
            out.push_str(&format!("\n… {} more matches; narrow the pattern or path", total - shown_hits));
        }
        let mut out = crate::util::cap_output(ctx, "grep", &out);
        if let Some(note) = note {
            out.push('\n');
            out.push_str(&note);
        }
        ToolOutput::ok(out)
    }
}

/// Files `grep` did not search, by reason (GRAFT-0196). Binary files are not
/// counted: skipping them is what `grep -I` does and what callers expect.
#[derive(Debug, Default)]
struct Skipped {
    large: usize,
    unreadable: usize,
    unlisted: usize,
    examples: Vec<String>,
}

impl Skipped {
    fn example(&mut self, what: String) {
        if self.examples.len() < 3 {
            self.examples.push(what.chars().take(200).collect());
        }
    }

    /// One line saying what was skipped, naming up to three paths, or `None`.
    fn note(&self) -> Option<String> {
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = Vec::new();
        if self.large > 0 {
            parts.push(format!("{} over 5 MB", plural(self.large, "file", "files")));
        }
        if self.unreadable > 0 {
            parts.push(plural(self.unreadable, "unreadable file", "unreadable files"));
        }
        if self.unlisted > 0 {
            parts.push(plural(self.unlisted, "path the walk couldn't read", "paths the walk couldn't read"));
        }
        if parts.is_empty() {
            return None;
        }
        let more = if self.large + self.unreadable + self.unlisted > self.examples.len() { "; …" } else { "" };
        Some(format!("(search incomplete: skipped {}: {}{more})", parts.join(", "), self.examples.join("; ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;

    #[test]
    fn glob_respects_gitignore_and_depth() {
        let f = Fixture::new("glob");
        f.file("src/a.rs", "");
        f.file("src/deep/b.rs", "");
        f.file("target/c.rs", "");
        f.file(".gitignore", "target/\n");
        let out = f.run(&Glob, json!({"pattern": "*.rs"}));
        // Order is newest first (GRAFT-0096); compare as a set here.
        let mut found: Vec<&str> = out.content.lines().collect();
        found.sort();
        assert_eq!(found, vec!["src/a.rs", "src/deep/b.rs"]);
        let out = f.run(&Glob, json!({"pattern": "src/*.rs"}));
        assert_eq!(out.content, "src/a.rs");
        assert!(f.run(&Glob, json!({"pattern": "*.py"})).content.starts_with("no files"));
    }

    // GRAFT-0114: `./` anchors at the root; the literal prefix bounds the walk; `..` can't escape.
    #[test]
    fn glob_anchors_dot_slash_and_walks_only_the_prefix() {
        let f = Fixture::new("globprefix");
        f.file("top.rs", "fn needle() {}\n");
        f.file("src/a.rs", "fn needle() {}\n");
        f.file("src/deep/b.rs", "fn needle() {}\n");
        f.file("other/c.rs", "fn needle() {}\n");
        let sorted = |out: ToolOutput| {
            let mut v: Vec<String> = out.content.lines().map(String::from).collect();
            v.sort();
            v
        };
        assert_eq!(sorted(f.run(&Glob, json!({"pattern": "./*.rs"}))), vec!["top.rs"]);
        assert_eq!(sorted(f.run(&Glob, json!({"pattern": "./src/**/*.rs"}))), vec!["src/a.rs", "src/deep/b.rs"]);
        assert_eq!(sorted(f.run(&Glob, json!({"pattern": "src/**/*.rs"}))), vec!["src/a.rs", "src/deep/b.rs"]);
        assert_eq!(sorted(f.run(&Glob, json!({"pattern": "./src/*.rs", "path": "."}))), vec!["src/a.rs"]);
        let out = f.run(&Grep::default(), json!({"pattern": "needle", "glob": "./*.rs"}));
        assert_eq!(out.content, "top.rs:1: fn needle() {}");
        let out = f.run(&Grep::default(), json!({"pattern": "needle", "glob": "./src/deep/*.rs"}));
        assert_eq!(out.content, "src/deep/b.rs:1: fn needle() {}");
        // The walk starts at the literal prefix: an unreadable sibling is never visited.
        assert_eq!(
            walk_root(&f.dir, &f.dir.canonicalize().unwrap(), &glob_pattern("src/**/*.rs").unwrap()),
            f.dir.canonicalize().unwrap().join("src")
        );
        assert_eq!(glob_pattern("./src/{a,b}/x/*.rs").unwrap().prefix, "src");
        assert_eq!(glob_pattern("*.rs").unwrap().prefix, "");
        // `..` never escapes the workspace.
        for p in ["../*.rs", "./../x/*.rs", "src/../../*.rs"] {
            let out = f.run(&Glob, json!({"pattern": p}));
            assert!(out.is_error && out.content.contains("can't contain `..`"), "{p}: {}", out.content);
            assert!(f.run(&Grep::default(), json!({"pattern": "x", "glob": p})).is_error, "{p}");
        }
        assert!(f.run(&Glob, json!({"pattern": "./"})).is_error);
    }

    // GRAFT-0096
    #[test]
    fn glob_lists_newest_first() {
        let f = Fixture::new("globmtime");
        f.file("old.rs", "");
        f.file("new.rs", "");
        let old = std::fs::File::options().write(true).open(f.dir.join("old.rs")).unwrap();
        old.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
        let out = f.run(&Glob, json!({"pattern": "*.rs"}));
        assert_eq!(out.content, "new.rs\nold.rs");
    }

    #[test]
    fn grep_finds_lines_with_filters() {
        let f = Fixture::new("grep");
        f.file("a.py", "def main():\n    return 1\n");
        f.file("b.rs", "fn main() {}\n");
        let out = f.run(&Grep::default(), json!({"pattern": "main"}));
        assert!(out.content.contains("a.py:1: def main():"));
        assert!(out.content.contains("b.rs:1: fn main() {}"));
        let out = f.run(&Grep::default(), json!({"pattern": "main", "glob": "*.rs"}));
        assert!(!out.content.contains("a.py"));
        assert!(f.run(&Grep::default(), json!({"pattern": "("})).is_error);
    }

    // SPEC-0002 AC85, AC86 (GRAFT-0196)
    #[test]
    fn grep_says_when_files_were_skipped() {
        let f = Fixture::new("grep-skipped");
        f.file("small.txt", "nothing here\n");
        let clean = f.run(&Grep::default(), json!({"pattern": "needle"}));
        assert_eq!(clean.content, "no matches for `needle`", "nothing skipped: unchanged");
        f.file("big.log", &format!("{}needle\n", "x\n".repeat(3 << 20)));
        let out = f.run(&Grep::default(), json!({"pattern": "needle"}));
        assert!(!out.is_error);
        assert_eq!(
            out.content,
            "no matches for `needle` in the files searched\n(search incomplete: skipped 1 file over 5 MB: big.log)"
        );
        let out = f.run(&Grep::default(), json!({"pattern": "nothing"}));
        assert_eq!(out.content, "small.txt:1: nothing here\n(search incomplete: skipped 1 file over 5 MB: big.log)");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.file("secret.txt", "needle\n");
            let secret = f.dir.join("secret.txt");
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
            // Root reads it anyway; the case only exists for other users.
            if std::fs::read(&secret).is_err() {
                let out = f.run(&Grep::default(), json!({"pattern": "needle"}));
                assert!(out.content.contains("skipped 1 file over 5 MB, 1 unreadable file: "), "{}", out.content);
                assert!(out.content.contains("secret.txt"), "{}", out.content);
            }
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let mut many = Skipped { large: 5, ..Default::default() };
        for i in 0..5 {
            many.example(format!("f{i}"));
        }
        assert_eq!(many.note().unwrap(), "(search incomplete: skipped 5 files over 5 MB: f0; f1; f2; …)");
        let walk = Skipped { unlisted: 1, examples: vec!["x: denied".into()], ..Default::default() };
        assert_eq!(walk.note().unwrap(), "(search incomplete: skipped 1 path the walk couldn't read: x: denied)");
    }

    // SPEC-0002 AC14 (GRAFT-0061)
    #[test]
    fn grep_shows_context_lines() {
        let f = Fixture::new("grepctx");
        f.file("a.txt", "one\ntwo\nTARGET three\nfour\nfive\nsix\nseven\nTARGET eight\nTARGET nine\nten\n");
        let out = f.run(&Grep::default(), json!({"pattern": "TARGET", "context": 1}));
        let expect = "a.txt-2- two\na.txt:3: TARGET three\na.txt-4- four\n--\na.txt-7- seven\na.txt:8: TARGET eight\na.txt:9: TARGET nine\na.txt-10- ten";
        assert_eq!(out.content, expect);
        // Matches inside each other's windows all show (review finding).
        f.file("b.txt", "a\nb\nHIT 3\nHIT 4\nc\nd\ne\n");
        let out = f.run(&Grep::default(), json!({"pattern": "HIT", "context": 2, "path": "b.txt"}));
        assert!(out.content.contains(":3: HIT 3") && out.content.contains(":4: HIT 4"), "{}", out.content);
        assert!(out.content.contains("-6- d") && !out.content.contains("-7-"), "{}", out.content);
        let plain = f.run(&Grep::default(), json!({"pattern": "TARGET"}));
        assert_eq!(plain.content.lines().count(), 3);
    }

    // SPEC-0002 AC83 (GRAFT-0189): with `symbols`, a `@@ in <definition>` line goes
    // before each run of hits whose enclosing definition changes; every hit and
    // context line is byte-identical to the plain output; off by default.
    #[test]
    fn grep_names_the_enclosing_definition_when_on() {
        let f = Fixture::new("grepsym");
        f.file(
            "src/lib.rs",
            "use x::HIT;\nimpl Parser {\n    fn parse_header(&self) {\n        HIT one;\n        HIT two;\n    }\n    fn body(&self) {\n        HIT three;\n    }\n}\nconst HIT_TOP: u8 = 0;\n",
        );
        f.file("notes.txt", "fn not_code() {\n    HIT\n}\n");
        let on = Grep { symbols: true };
        let out = f.run(&on, json!({"pattern": "HIT", "path": "src"}));
        assert_eq!(
            out.content,
            "src/lib.rs:1: use x::HIT;\n@@ in fn parse_header\nsrc/lib.rs:4:         HIT one;\nsrc/lib.rs:5:         HIT two;\n\
             @@ in fn body\nsrc/lib.rs:8:         HIT three;\n@@ (top level)\nsrc/lib.rs:11: const HIT_TOP: u8 = 0;"
        );
        // Removing the `@@` lines gives exactly the plain output, with context too.
        for input in [json!({"pattern": "HIT"}), json!({"pattern": "HIT", "context": 1})] {
            let plain = f.run(&Grep::default(), input.clone()).content;
            let with = f.run(&on, input).content;
            assert!(!plain.contains("@@"), "off by default: {plain}");
            let stripped: Vec<&str> = with.lines().filter(|l| !l.starts_with("@@ ")).collect();
            assert_eq!(stripped.join("\n"), plain);
        }
        // Unsupported file types get no header.
        let out = f.run(&on, json!({"pattern": "HIT", "path": "notes.txt"}));
        assert_eq!(out.content, "notes.txt:2:     HIT");
        assert!(on.spec(&oxgraft_strategies::edit::SearchReplace).description.contains("@@ in"));
        assert!(!Grep::default().spec(&oxgraft_strategies::edit::SearchReplace).description.contains("@@"));
    }

    // SPEC-0002 AC84 (review fix 385): `@@` headers (and context lines) count
    // toward the 500-line output cap but not as hits: the "… N more matches"
    // line names exactly the hits not shown.
    #[test]
    fn grep_more_matches_counts_hits_not_output_lines() {
        let f = Fixture::new("grepsym-cap");
        let src: String = (0..600).map(|i| format!("fn f{i}() {{\n    HIT;\n}}\n")).collect();
        f.file("src/lib.rs", &src);
        for (grep, input) in [
            (Grep { symbols: true }, json!({"pattern": "HIT"})),
            (Grep::default(), json!({"pattern": "HIT", "context": 1})),
            (Grep::default(), json!({"pattern": "HIT"})),
        ] {
            let mut input = input;
            input["path"] = json!("src");
            f.run(&grep, input.clone());
            // Past `max_output_chars`, the whole output is saved: read that.
            let saved = f.dir.join(".oxgraft/outputs");
            let mut names: Vec<_> = std::fs::read_dir(&saved).unwrap().map(|e| e.unwrap().path()).collect();
            names.sort();
            let out = std::fs::read_to_string(names.last().unwrap()).unwrap();
            let shown = out.lines().filter(|l| l.starts_with("src/lib.rs:")).count();
            let more: usize = out
                .lines()
                .last()
                .and_then(|l| l.strip_prefix("… "))
                .and_then(|l| l.split(' ').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("{input}: no count line"));
            assert_eq!(shown + more, 600, "{input}: {shown} shown, {more} more");
            assert!(out.lines().count() <= MAX_MATCHES + 1, "{input}: the output cap holds");
        }
    }

    // SPEC-0002 AC2: search never follows symlinks out of the workspace.
    #[cfg(unix)]
    #[test]
    fn search_skips_symlinks_out_of_the_workspace() {
        let f = Fixture::new("symlink");
        let outside = std::env::temp_dir().join(format!("oxgraft-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "needle outside").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), f.dir.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, f.dir.join("linkdir")).unwrap();
        f.file("inside.txt", "needle inside");
        let out = f.run(&Grep::default(), json!({"pattern": "needle"}));
        assert!(out.content.contains("inside.txt"), "{}", out.content);
        assert!(!out.content.contains("outside"), "{}", out.content);
        let out = f.run(&Glob, json!({"pattern": "*.txt"}));
        assert!(!out.content.contains("secret"), "{}", out.content);
        let _ = std::fs::remove_dir_all(&outside);
    }

    // SPEC-0003 AC179 (ADR 0021): a key across the clip of a long grep match
    // line leaves no fragment.
    #[test]
    fn grep_masks_a_secret_before_clipping_a_match_line() {
        const KEY: &str = "QZk-ant-0123456789abcdefghijklmnopqrstuvwx";
        let f = Fixture::new("grep-mask-clip");
        f.file("a.txt", &format!("needle {}{KEY}{}\n", ".".repeat(MAX_MATCH_LINE - 20), ".".repeat(50)));
        let out = f.run_masked(&Grep::default(), json!({"pattern": "needle"}), KEY, 100_000);
        assert!(!out.is_error && out.content.contains("needle"), "{}", out.content);
        for n in 1..=KEY.len() {
            assert!(!out.content.contains(&KEY[..n]), "{n} characters leaked: {}", out.content);
        }
    }
}

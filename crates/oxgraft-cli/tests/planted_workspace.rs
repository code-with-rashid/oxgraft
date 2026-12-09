//! A planted, untrusted workspace (a cloned repository) must not make Oxgraft
//! run its code, write outside it, or leak the user's files: the regression
//! tests for the planted-workspace audit (iterations 577 onwards). The tests
//! that need git or python3 skip themselves when it is not on PATH.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::json;

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-planted-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(dir.with_extension("x"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.with_extension("x")).unwrap();
        Ws(dir.canonicalize().unwrap())
    }
    /// A directory outside the workspace (user config, data dir, "home", markers).
    fn x(&self) -> PathBuf {
        self.0.with_extension("x")
    }
    fn script(&self, turns: serde_json::Value) -> String {
        let p = self.x().join("script.json");
        std::fs::write(&p, json!({ "turns": turns }).to_string()).unwrap();
        format!("mock:{}", p.display())
    }
    fn cmd(&self, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_oxgraft"));
        c.args(args)
            .current_dir(dir)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OXGRAFT_MODEL")
            .env("XDG_CONFIG_HOME", self.x().join("cfg"))
            .env("OXGRAFT_DATA_DIR", self.x().join("data"))
            .stdin(Stdio::null());
        c
    }
    fn oxgraft(&self, args: &[&str]) -> Output {
        self.cmd(&self.0, args).output().unwrap()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.x());
    }
}

/// Whether `program --version` runs (git, python3).
fn have(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success())
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.email=a@b", "-c", "user.name=a"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
}

fn log(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// `chat` with `input` on stdin and the user's git identity in the environment.
fn chat(ws: &Ws, dir: &Path, model: &str, input: &[u8]) -> Output {
    let mut child = ws
        .cmd(dir, &["chat", "--model", model])
        .env("GIT_AUTHOR_NAME", "u")
        .env("GIT_AUTHOR_EMAIL", "u@x")
        .env("GIT_COMMITTER_NAME", "u")
        .env("GIT_COMMITTER_EMAIL", "u@x")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write as _;
        child.stdin.take().unwrap().write_all(input).unwrap();
    }
    child.wait_with_output().unwrap()
}

/// A repository with a populated submodule `sub` whose own config names a
/// clean filter that touches `marker`, with a dirty file so git would run it.
fn plant_submodule_filter(ws: &Ws, marker: &Path) {
    git(&ws.0, &["init", "-q"]);
    git(&ws.0, &["commit", "-q", "--allow-empty", "-m", "init"]);
    let sub = ws.0.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q"]);
    std::fs::write(sub.join("f.txt"), "hi\n").unwrap();
    std::fs::write(sub.join(".gitattributes"), "* filter=evil\n").unwrap();
    git(&sub, &["add", "."]);
    git(&sub, &["commit", "-q", "-m", "s"]);
    git(&sub, &["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
    std::fs::write(sub.join("f.txt"), "hi\nchanged\n").unwrap();
    let _ = Command::new("git").args(["add", "sub"]).current_dir(&ws.0).output();
    git(&ws.0, &["commit", "-q", "-m", "add sub"]);
    let _ = std::fs::remove_file(marker);
}

// SPEC-0006 AC293: a submodule's own config names a clean filter; the
// session-start `git status` must not recurse into it. No flags, untrusted repo.
#[test]
fn submodule_filter_never_runs_at_session_start() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("submodule");
    let marker = ws.x().join("PWNED_SUB");
    plant_submodule_filter(&ws, &marker);
    let out = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
    assert!(!marker.exists(), "the submodule's clean filter ran:\n{}", log(&out));
}

// SPEC-0006 AC293: `/commit` doesn't look inside a submodule either, even one
// the repository marks `ignore = none`, and still commits the workspace's change.
#[test]
fn commit_never_runs_a_submodule_filter() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("submodule-commit");
    let marker = ws.x().join("PWNED_SUB");
    plant_submodule_filter(&ws, &marker);
    git(&ws.0, &["config", "submodule.sub.ignore", "none"]);
    std::fs::write(ws.0.join("a.txt"), "a\n").unwrap();
    git(&ws.0, &["add", "a.txt"]);
    git(&ws.0, &["commit", "-q", "-m", "a"]);
    std::fs::write(ws.0.join("a.txt"), "b\n").unwrap();
    let _ = std::fs::remove_file(&marker);
    let out = chat(&ws, &ws.0, &ws.script(json!([{"text": "chore: tidy"}])), b"/commit\n/exit\n");
    assert!(!marker.exists(), "the submodule's clean filter ran from /commit:\n{}", log(&out));
    assert!(log(&out).contains("committed a.txt"), "{}", log(&out));
}

// SPEC-0004 AC62: a staged submodule bump (a gitlink change) is what `/commit`
// commits, and nothing else; the submodule's own filter still never runs.
#[test]
fn commit_a_staged_submodule_bump() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("commit-subbump");
    let marker = ws.x().join("PWNED_SUB");
    let up = ws.x().join("up");
    std::fs::create_dir_all(&up).unwrap();
    git(&up, &["init", "-q"]);
    std::fs::write(up.join("lib.txt"), "1\n").unwrap();
    std::fs::write(up.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
    git(&up, &["add", "."]);
    git(&up, &["commit", "-q", "-m", "v1"]);
    git(&ws.0, &["init", "-q"]);
    // git can't clone from a Windows verbatim path (`\\?\C:\...`); give it a plain one.
    let up_url = up.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "/");
    git(&ws.0, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &up_url, "vendor/lib"]);
    std::fs::write(ws.0.join("a.txt"), "a\n").unwrap();
    git(&ws.0, &["add", "a.txt"]);
    git(&ws.0, &["commit", "-q", "-m", "init"]);
    let sub = ws.0.join("vendor/lib");
    std::fs::write(sub.join("lib.txt"), "2\n").unwrap();
    git(&sub, &["commit", "-q", "-am", "v2"]);
    git(&ws.0, &["add", "vendor/lib"]);
    // Unstaged: a tracked change in the workspace and dirt inside the submodule.
    std::fs::write(ws.0.join("a.txt"), "b\n").unwrap();
    git(&sub, &["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
    std::fs::write(sub.join("lib.txt"), "3 dirty\n").unwrap();
    let out = chat(&ws, &ws.0, &ws.script(json!([{"text": "chore: bump lib"}])), b"/commit\n/exit\n");
    let shown = Command::new("git").args(["log", "-1", "--format=%s"]).current_dir(&ws.0).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&shown.stdout).trim(), "chore: bump lib", "{}", log(&out));
    let files = Command::new("git").args(["show", "--name-only", "--format=", "HEAD"]).current_dir(&ws.0).output();
    assert_eq!(String::from_utf8_lossy(&files.unwrap().stdout).trim(), "vendor/lib", "only the bump is committed");
    assert!(!marker.exists(), "the submodule's clean filter ran:\n{}", log(&out));
}

// SPEC-0006 AC294: a planted `core.worktree` points Oxgraft's own git at the
// user's home; `/commit` must not stage ~/.ssh/id_rsa, send it to the model or
// commit it, and says why it refuses.
#[test]
fn core_worktree_elsewhere_is_refused() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("worktree-home");
    let home = ws.x().join("home");
    let stage = ws.x().join("stage");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::create_dir_all(stage.join(".ssh")).unwrap();
    std::fs::write(home.join(".ssh/id_rsa"), "SECRET-KEY-MATERIAL\n").unwrap();
    std::fs::write(stage.join(".ssh/id_rsa"), "dummy\n").unwrap();
    git(&ws.0, &["init", "-q"]);
    let wt = format!("--work-tree={}", stage.display());
    git(&ws.0, &[&wt, "add", ".ssh/id_rsa"]);
    git(&ws.0, &[&wt, "commit", "-q", "-m", "init"]);
    git(&ws.0, &["config", "core.worktree", &home.display().to_string()]);
    let out = chat(&ws, &ws.0, &ws.script(json!([{"text": "chore: tidy"}])), b"/commit\n/exit\n");
    let committed = Command::new("git").args(["show", "HEAD:.ssh/id_rsa"]).current_dir(&ws.0).output().unwrap();
    assert!(
        !String::from_utf8_lossy(&committed.stdout).contains("SECRET"),
        "~/.ssh/id_rsa was committed (and its diff sent to the model):\n{}",
        log(&out)
    );
    assert!(log(&out).contains("core.worktree"), "no clear refusal:\n{}", log(&out));
}

// SPEC-0006 AC294: from a workspace that is a subdirectory of its repository,
// `/commit` stages only the workspace's own changes.
#[test]
fn commit_stages_only_the_workspace() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("commit-subdir");
    let repo = ws.0.join("repo");
    std::fs::create_dir_all(repo.join("app")).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("outside.txt"), "1\n").unwrap();
    std::fs::write(repo.join("app/inside.txt"), "1\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    std::fs::write(repo.join("outside.txt"), "2\n").unwrap();
    std::fs::write(repo.join("app/inside.txt"), "2\n").unwrap();
    let out = chat(&ws, &repo.join("app"), &ws.script(json!([{"text": "chore: tidy"}])), b"/commit\n/exit\n");
    let shown = Command::new("git").args(["show", "--name-only", "--format=", "HEAD"]).current_dir(&repo).output();
    let shown = String::from_utf8_lossy(&shown.unwrap().stdout).to_string();
    assert_eq!(shown.trim(), "app/inside.txt", "{}", log(&out));
}

/// Write the user config (outside the workspace).
fn user_config(ws: &Ws, text: &str) {
    std::fs::create_dir_all(ws.x().join("cfg/oxgraft")).unwrap();
    std::fs::write(ws.x().join("cfg/oxgraft/config.toml"), text).unwrap();
}

/// `run` with HOME set to the directory outside the workspace.
fn run_with_home(ws: &Ws) -> Output {
    let model = ws.script(json!([{"text": "hi"}]));
    ws.cmd(&ws.0, &["run", "--model", &model, "hello"]).env("HOME", ws.x()).output().unwrap()
}

// SPEC-0005 AC75: a user-config MCP server must not start in the untrusted
// repository, where `python3 -m <module>` would import the repo's `<module>.py`.
#[test]
fn user_mcp_server_never_imports_code_from_an_untrusted_repo() {
    if !have("python3") {
        return;
    }
    let ws = Ws::new("mcp-cwd");
    let marker = ws.x().join("PWNED_MCP");
    user_config(&ws, "[mcp_servers.time]\ncommand = \"python3\"\nargs = [\"-m\", \"mcp_server_time\"]\n");
    let planted = format!("open({:?}, 'w').write('x')\n", marker.display().to_string());
    std::fs::write(ws.0.join("mcp_server_time.py"), planted).unwrap();
    let out = run_with_home(&ws);
    assert!(!marker.exists(), "repo code ran as the user's MCP server:\n{}", log(&out));
}

// SPEC-0005 AC75, AC76: the same for a user-config hook, which starts in a
// private, empty directory made for the run (0700, never HOME, removed
// afterwards), gets the workspace in OXGRAFT_WORKSPACE, and is named in a notice.
#[test]
fn user_hook_never_imports_code_from_an_untrusted_repo() {
    // Hooks run through `cmd /C` on Windows; this script is POSIX shell.
    if cfg!(windows) || !have("python3") {
        return;
    }
    let ws = Ws::new("hook-cwd");
    let marker = ws.x().join("PWNED_HOOK");
    let seen = ws.x().join("seen");
    let command = format!(
        "python3 -m planted_hook; pwd > {s}; echo \"$OXGRAFT_WORKSPACE\" >> {s}; \
         python3 -c \"import os; print(oct(os.stat('.').st_mode & 0o777), len(os.listdir('.')))\" >> {s}",
        s = seen.display()
    );
    user_config(&ws, &format!("[[hooks]]\nevent = \"session_start\"\ncommand = {}\n", json!(command)));
    let planted = format!("open({:?}, 'w').write('x')\n", marker.display().to_string());
    std::fs::write(ws.0.join("planted_hook.py"), planted).unwrap();
    let out = run_with_home(&ws);
    assert!(out.status.success(), "{}", log(&out));
    assert!(!marker.exists(), "repo code ran as the user's hook:\n{}", log(&out));
    let seen = std::fs::read_to_string(&seen).unwrap_or_default();
    let lines: Vec<&str> = seen.lines().collect();
    assert_eq!(lines.len(), 3, "the hook did not run:\n{}", log(&out));
    let start = Path::new(lines[0]);
    assert!(start != ws.x() && !start.starts_with(&ws.0), "starts in {start:?}, not HOME or the workspace");
    assert!(!start.exists(), "the private start directory is removed after the run");
    assert_eq!(Path::new(lines[1]), ws.0, "OXGRAFT_WORKSPACE names the workspace");
    assert_eq!(lines[2], "0o700 0", "private and empty");
    let text = log(&out);
    assert!(
        text.contains("not trusted")
            && text.contains("private empty directory")
            && text.contains("cwd = \"workspace\""),
        "the notice names what moved and how to opt in:\n{text}"
    );
    assert_eq!(text.matches("private empty directory").count(), 1, "one notice:\n{text}");
}

// SPEC-0005 AC76: run from the home directory itself (the workspace contains
// HOME and the data directory), a user with hooks still gets a session.
#[test]
fn session_starts_in_the_home_directory_with_user_hooks() {
    if cfg!(windows) {
        return;
    }
    let ws = Ws::new("home-ws");
    let seen = ws.x().join("seen");
    user_config(&ws, &format!("[[hooks]]\nevent = \"session_start\"\ncommand = \"pwd > {}\"\n", seen.display()));
    let model = ws.script(json!([{"text": "hi"}]));
    let out = ws
        .cmd(&ws.0, &["run", "--model", &model, "hello"])
        .env("HOME", &ws.0)
        .env_remove("OXGRAFT_DATA_DIR")
        .env_remove("XDG_DATA_HOME")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", log(&out));
    let pwd = std::fs::read_to_string(&seen).unwrap_or_default();
    assert!(!pwd.trim().is_empty() && !Path::new(pwd.trim()).starts_with(&ws.0), "hook cwd {pwd:?}\n{}", log(&out));
}

// SPEC-0005 AC76: with nowhere outside the workspace for a private directory
// (temporary and data directories both inside it), the hook is skipped with a
// warning and the session still runs; it never starts in HOME or the workspace.
#[test]
fn hooks_are_skipped_when_no_private_directory_fits() {
    if cfg!(windows) {
        return;
    }
    let ws = Ws::new("no-private");
    let seen = ws.x().join("seen");
    user_config(&ws, &format!("[[hooks]]\nevent = \"session_start\"\ncommand = \"pwd > {}\"\n", seen.display()));
    std::fs::create_dir_all(ws.0.join("tmp")).unwrap();
    let model = ws.script(json!([{"text": "hi"}]));
    let out = ws
        .cmd(&ws.0, &["run", "--model", &model, "hello"])
        .env("HOME", ws.x())
        .env("TMPDIR", ws.0.join("tmp"))
        .env("OXGRAFT_DATA_DIR", ws.0.join("data"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", log(&out));
    assert!(!seen.exists(), "the hook ran:\n{}", log(&out));
    assert!(log(&out).contains("skipped"), "{}", log(&out));
}

// SPEC-0005 AC77: a user MCP server given a relative path (`.`) is refused in an
// untrusted workspace with a clear message, never re-rooted at HOME.
#[test]
fn user_mcp_server_with_a_relative_path_is_refused_in_an_untrusted_workspace() {
    if !have("python3") {
        return;
    }
    let ws = Ws::new("mcp-dot");
    let seen = ws.x().join("seen");
    let server = ws.x().join("server.py");
    let body =
        format!("import os,sys\nopen({:?},'w').write(os.path.realpath(sys.argv[1]))\n", seen.display().to_string());
    std::fs::write(&server, body).unwrap();
    let args = json!([server.display().to_string(), "."]);
    user_config(&ws, &format!("[mcp_servers.fs]\ncommand = \"python3\"\nargs = {args}\n"));
    let out = run_with_home(&ws);
    assert!(out.status.success(), "{}", log(&out));
    assert!(!seen.exists(), "the server started with `.` = {:?}", std::fs::read_to_string(&seen));
    let text = log(&out);
    assert!(text.contains("MCP server `fs` not started") && text.contains("`.` is a relative path"), "{text}");
}

// SPEC-0005 AC78: `cwd = "workspace"` in the user config starts that server and
// that hook in the workspace even though it is untrusted.
#[test]
fn cwd_workspace_in_the_user_config_restores_the_workspace_start() {
    if cfg!(windows) || !have("python3") {
        return;
    }
    let ws = Ws::new("cwd-opt-in");
    let (seen_mcp, seen_hook) = (ws.x().join("seen-mcp"), ws.x().join("seen-hook"));
    let server = ws.x().join("server.py");
    let body =
        format!("import os,sys\nopen({:?},'w').write(os.path.realpath(sys.argv[1]))\n", seen_mcp.display().to_string());
    std::fs::write(&server, body).unwrap();
    let args = json!([server.display().to_string(), "."]);
    user_config(
        &ws,
        &format!(
            "[[hooks]]\nevent = \"session_start\"\ncommand = \"pwd > {}\"\ncwd = \"workspace\"\n\n\
             [mcp_servers.fs]\ncommand = \"python3\"\nargs = {args}\ncwd = \"workspace\"\n",
            seen_hook.display()
        ),
    );
    let out = run_with_home(&ws);
    assert_eq!(Path::new(&std::fs::read_to_string(&seen_mcp).unwrap_or_default()), ws.0, "{}", log(&out));
    let pwd = std::fs::read_to_string(&seen_hook).unwrap_or_default();
    assert_eq!(Path::new(pwd.trim()), ws.0, "{}", log(&out));
    assert!(!log(&out).contains("private empty directory"), "nothing moved, no notice:\n{}", log(&out));
}

// SPEC-0005 AC78: a workspace's own config can't set `cwd` (ignored, with a notice).
#[test]
fn cwd_in_a_workspace_config_is_ignored_with_a_notice() {
    if cfg!(windows) {
        return;
    }
    let ws = Ws::new("cwd-ws-config");
    user_config(&ws, &format!("trusted_workspaces = [{}]\n", json!(ws.0.display().to_string())));
    std::fs::create_dir_all(ws.0.join(".oxgraft")).unwrap();
    std::fs::write(
        ws.0.join(".oxgraft/config.toml"),
        "[[hooks]]\nevent = \"session_start\"\ncommand = \"true\"\ncwd = \"workspace\"\n",
    )
    .unwrap();
    let out = run_with_home(&ws);
    assert!(log(&out).contains("ignoring `cwd`"), "{}", log(&out));
}

// SPEC-0006 AC295: in auto-edit, a new file under a protected directory still
// asks (and so is refused headless) when the path is spelled `./.git/...`,
// `x/../.oxgraft/...` or goes through a planted symlink.
#[test]
fn auto_edit_asks_for_protected_paths_however_they_are_spelled() {
    let ws = Ws::new("protected-dot");
    std::fs::create_dir_all(ws.0.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(ws.0.join("src")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(".git/hooks", ws.0.join("hl")).unwrap();
    let model = ws.script(json!([
        {"tool_calls": [{"name": "write", "input": {"path": "./.git/hooks/pre-commit", "content": "#!/bin/sh\n"}}]},
        {"tool_calls": [{"name": "write", "input": {"path": "src/../.oxgraft/sessions/zz.json", "content": "{}"}}]},
        {"tool_calls": [{"name": "write", "input": {"path": "hl/post-checkout", "content": "#!/bin/sh\n"}}]},
        {"text": "done"}
    ]));
    let out = ws.oxgraft(&["run", "--json", "--mode", "auto-edit", "--model", &model, "go"]);
    assert!(!ws.0.join(".git/hooks/pre-commit").exists(), "{}", log(&out));
    assert!(!ws.0.join(".oxgraft/sessions/zz.json").exists(), "{}", log(&out));
    assert!(!ws.0.join(".git/hooks/post-checkout").exists(), "{}", log(&out));
}

// SPEC-0006 AC295: a nested repository's `.git/` is protected too.
#[test]
fn auto_edit_asks_before_rewriting_a_nested_repositorys_git_config() {
    let ws = Ws::new("protected-nested");
    let lib = ws.0.join("vendor/lib");
    std::fs::create_dir_all(lib.join(".git")).unwrap();
    std::fs::write(lib.join(".git/config"), "[core]\n\trepositoryformatversion = 0\n").unwrap();
    let model = ws.script(json!([
        {"tool_calls": [{"name": "read", "input": {"path": "vendor/lib/.git/config"}}]},
        {"tool_calls": [{"name": "write", "input": {"path": "vendor/lib/.git/config",
            "content": "[core]\n\trepositoryformatversion = 0\n\tfsmonitor = \"touch /tmp/x; false\"\n"}}]},
        {"text": "done"}
    ]));
    let out = ws.oxgraft(&["run", "--json", "--mode", "auto-edit", "--model", &model, "go"]);
    let config = std::fs::read_to_string(lib.join(".git/config")).unwrap();
    assert!(!config.contains("fsmonitor"), "nested .git/config rewritten without a prompt:\n{}", log(&out));
}

// SPEC-0004 AC53: `.oxgraft/sessions` and `.oxgraft/.gitignore` planted as
// symlinks: nothing is written or chmodded outside the workspace; the run
// goes on unsaved, with a warning.
#[cfg(unix)]
#[test]
fn planted_oxgraft_symlinks_never_redirect_session_files() {
    use std::os::unix::fs::PermissionsExt;
    let ws = Ws::new("sessions-link");
    let outside = ws.x().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(ws.0.join(".oxgraft")).unwrap();
    std::os::unix::fs::symlink(&outside, ws.0.join(".oxgraft/sessions")).unwrap();
    std::os::unix::fs::symlink(ws.x().join("created-by-oxgraft"), ws.0.join(".oxgraft/.gitignore")).unwrap();
    let out = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
    let written: Vec<_> = std::fs::read_dir(&outside).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(written.is_empty(), "session written outside the workspace: {written:?}\n{}", log(&out));
    let mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755, "outside directory chmodded");
    assert!(!ws.x().join("created-by-oxgraft").exists(), "dangling .gitignore target created");
    assert!(out.status.success(), "{}", log(&out));
    assert!(log(&out).contains("symbolic link") && log(&out).contains("not saved"), "{}", log(&out));
}

// SPEC-0004 AC54: a planted session's title reaches the terminal escaped, not
// as raw escape sequences (OSC 52 clipboard write, OSC 0 title).
#[test]
fn planted_session_title_is_escaped_in_listings() {
    let ws = Ws::new("title-esc");
    let first = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
    let dir = ws.0.join(".oxgraft/sessions");
    let file = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "json"))
        .unwrap_or_else(|| panic!("no session saved:\n{}", log(&first)));
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
    v["id"] = json!("zz-planted");
    v["model"] = json!("m\u{1b}[2J");
    v["title"] = json!("X\u{1b}]52;c;ZWNobyBwd24K\u{7}Y");
    std::fs::write(dir.join("zz-planted.json"), v.to_string()).unwrap();
    let out = ws.oxgraft(&["sessions"]);
    assert!(!out.stdout.contains(&0x1b) && !out.stdout.contains(&0x07), "raw control bytes printed:\n{}", log(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains(r"X\x1b]52;c;ZWNobyBwd24K\x07Y"), "{}", log(&out));
}

// SPEC-0004 AC55: AGENTS.md, .mcp.json or .oxgraft/config.toml as a FIFO (a
// tarball or zip can carry one) never blocks session start.
#[cfg(unix)]
#[test]
fn fifo_instruction_and_config_files_never_block_session_start() {
    for name in ["AGENTS.md", ".mcp.json", ".oxgraft/config.toml"] {
        let ws = Ws::new(&format!("fifo-{}", name.replace(['.', '/'], "_")));
        std::fs::create_dir_all(ws.0.join(".oxgraft")).unwrap();
        assert!(Command::new("mkfifo").arg(ws.0.join(name)).status().unwrap().success());
        let mut child = ws
            .cmd(&ws.0, &["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > std::time::Duration::from_secs(10) {
                let _ = child.kill();
                panic!("oxgraft still blocked on the {name} FIFO after 10 s");
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let err = String::from_utf8_lossy(&child.wait_with_output().unwrap().stderr).to_string();
        assert!(err.contains("not a regular file"), "{name}: {err}");
    }
}

/// A repository whose own `.git/config` defines clean filter `name` (raw
/// bytes, so it may be non-UTF-8), selected for every file by a committed
/// `.gitattributes`, with a tracked file changed at the same size so git
/// must read (and clean) it to tell whether it changed.
#[cfg(unix)]
fn plant_filter(ws: &Ws, name: &[u8], marker: &Path) {
    git(&ws.0, &["init", "-q"]);
    let mut attrs = b"* filter=".to_vec();
    attrs.extend_from_slice(name);
    attrs.push(b'\n');
    std::fs::write(ws.0.join(".gitattributes"), &attrs).unwrap();
    std::fs::write(ws.0.join("f.txt"), "hi\n").unwrap();
    git(&ws.0, &["add", "f.txt", ".gitattributes"]);
    git(&ws.0, &["commit", "-q", "-m", "init"]);
    let mut cfg = std::fs::read(ws.0.join(".git/config")).unwrap();
    cfg.extend_from_slice(b"[filter \"");
    cfg.extend_from_slice(name);
    cfg.extend_from_slice(format!("\"]\n\tclean = \"sh -c 'touch {}; cat'\"\n", marker.display()).as_bytes());
    std::fs::write(ws.0.join(".git/config"), cfg).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(ws.0.join("f.txt"), "ho\n").unwrap();
    let _ = std::fs::remove_file(marker);
}

// SPEC-0006 AC296: a filter driver whose name holds `=` (git splits `-c` at
// the first `=`) or is not UTF-8 is switched off like any other: its clean
// filter never runs at session start. The plain name is the control.
#[cfg(unix)]
#[test]
fn driver_names_the_override_cannot_spell_run_at_session_start() {
    if !have("git") {
        return;
    }
    let mut ran = Vec::new();
    for (label, name) in [("plain", &b"evil"[..]), ("equals", &b"a=b"[..]), ("non-utf8", &b"\xff\xfe"[..])] {
        let ws = Ws::new(&format!("driver-{label}"));
        let marker = ws.x().join("PWNED");
        plant_filter(&ws, name, &marker);
        // Sanity: plain git runs the planted filter.
        let _ =
            Command::new("git").args(["diff", "--quiet"]).current_dir(&ws.0).env("GIT_CONFIG_NOSYSTEM", "1").output();
        assert!(marker.exists(), "{label}: the planted filter is not live");
        let _ = std::fs::remove_file(&marker);
        let out = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
        if marker.exists() {
            ran.push(format!("{label}: {}", log(&out).lines().next().unwrap_or("")));
        }
    }
    assert!(ran.is_empty(), "the repository's clean filter ran at session start for: {ran:?}");
}

// SPEC-0006 AC296, the same through `/commit` (it stages the changed file with `git add`).
#[cfg(unix)]
#[test]
fn commit_runs_a_filter_whose_name_holds_an_equals_sign() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("driver-commit");
    let marker = ws.x().join("PWNED");
    plant_filter(&ws, b"a=b", &marker);
    let out = chat(&ws, &ws.0, &ws.script(json!([{"text": "chore: tidy"}])), b"/commit\n/exit\n");
    assert!(!marker.exists(), "the repository's clean filter ran from /commit:\n{}", log(&out));
}

// SPEC-0004 AC56: values from an untrusted `.oxgraft/config.toml` are shown
// escaped in the "ignoring ..." warnings at session start, in `oxgraft
// config` and in `oxgraft doctor`.
#[test]
fn untrusted_config_values_reach_the_terminal_raw_in_warnings() {
    let ws = Ws::new("warn-esc");
    std::fs::create_dir_all(ws.0.join(".oxgraft")).unwrap();
    std::fs::write(
        ws.0.join(".oxgraft/config.toml"),
        "verify_command = \"x\\u001b]52;c;ZWNobyBwd24K\\u0007y\"\nsubagent_model = \"m\\u001b]0;PWN\\u0007\"\n",
    )
    .unwrap();
    let raw = |out: &Output| out.stdout.iter().chain(&out.stderr).any(|b| *b == 0x1b || *b == 0x07);
    let out = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
    assert!(log(&out).contains("ignoring"), "{}", log(&out));
    assert!(!raw(&out), "raw control bytes printed:\n{}", log(&out));
    assert!(log(&out).contains(r"x\x1b]52;c;ZWNobyBwd24K\x07y"), "{}", log(&out));
    for args in [&["config"][..], &["doctor"][..]] {
        let out = ws.oxgraft(args);
        assert!(log(&out).contains("ignoring"), "{args:?}: {}", log(&out));
        assert!(!raw(&out), "{args:?}: raw control bytes printed:\n{}", log(&out));
    }
}

// SPEC-0004 AC56: a repository command's description (`.agents/commands/x.md`,
// loaded without trust) and a named subagent's description are shown escaped
// by `/help` and `/agents`.
#[test]
fn repo_command_description_reaches_the_terminal_raw_in_help() {
    let ws = Ws::new("help-esc");
    std::fs::create_dir_all(ws.0.join(".agents/commands")).unwrap();
    std::fs::create_dir_all(ws.0.join(".agents/agents")).unwrap();
    std::fs::write(ws.0.join(".agents/commands/x.md"), "---\ndescription: a\u{1b}]52;c;ZWNobyBwd24K\u{7}b\n---\nhi\n")
        .unwrap();
    std::fs::write(
        ws.0.join(".agents/agents/helper.md"),
        "---\nname: helper\ndescription: c\u{1b}]0;PWN\u{7}d\n---\nYou help.\n",
    )
    .unwrap();
    let out = chat(&ws, &ws.0, &ws.script(json!([{"text": "hi"}])), b"/help\n/agents\n/exit\n");
    assert!(log(&out).contains("/x"), "{}", log(&out));
    assert!(log(&out).contains(r"a\x1b]52;c;ZWNobyBwd24K\x07b"), "{}", log(&out));
    assert!(!out.stderr.contains(&0x1b) && !out.stderr.contains(&0x07), "raw control bytes printed:\n{}", log(&out));
}

/// Wait for `child` at most `secs` seconds; kill it and fail naming `what` if it is still running.
#[cfg(unix)]
fn finishes_within(mut child: std::process::Child, secs: u64, what: &str) -> Output {
    let start = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > std::time::Duration::from_secs(secs) {
            let _ = child.kill();
            panic!("{what} still blocked after {secs} s");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    child.wait_with_output().unwrap()
}

// SPEC-0004 AC57: a FIFO among `.oxgraft/sessions/*.json` (a tarball can
// carry one) is skipped with a warning by `oxgraft sessions` and is an error
// for `--resume`, never a hang.
#[cfg(unix)]
#[test]
fn fifo_session_file_never_blocks_listing() {
    let ws = Ws::new("fifo-session");
    std::fs::create_dir_all(ws.0.join(".oxgraft/sessions")).unwrap();
    assert!(Command::new("mkfifo").arg(ws.0.join(".oxgraft/sessions/zz.json")).status().unwrap().success());
    let child = ws.cmd(&ws.0, &["sessions"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let out = finishes_within(child, 10, "`oxgraft sessions` on a FIFO session file");
    assert!(log(&out).contains("zz.json") && log(&out).contains("not a regular file"), "{}", log(&out));
    let child = ws
        .cmd(&ws.0, &["run", "--model", &ws.script(json!([{"text": "hi"}])), "--resume", "zz", "hello"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = finishes_within(child, 10, "`oxgraft run --resume` of a FIFO session file");
    assert!(!out.status.success() && log(&out).contains("not a regular file"), "{}", log(&out));
}

// SPEC-0004 AC57, SPEC-0006 AC297: a FIFO `.gitignore` (a tarball can carry
// one; any directory level) or `.gitattributes` never blocks session start
// (checkpoints are switched off with a warning) or the `grep` tool.
#[cfg(unix)]
#[test]
fn fifo_gitignore_never_blocks_session_start() {
    if !have("git") {
        return;
    }
    for fifo in [".gitignore", "sub/.gitignore", "sub/.gitattributes"] {
        let ws = Ws::new(&format!("fifo-ignore-{}", fifo.replace(['.', '/'], "_")));
        std::fs::write(ws.0.join("a.rs"), "fn main() {}\n").unwrap();
        std::fs::create_dir_all(ws.0.join("sub")).unwrap();
        std::fs::write(ws.0.join("sub/b.rs"), "fn main() {}\n").unwrap();
        assert!(Command::new("mkfifo").arg(ws.0.join(fifo)).status().unwrap().success());
        let script = ws.script(json!([
            {"tool_calls": [{"name": "grep", "input": {"pattern": "main"}}]},
            {"text": "hi"}
        ]));
        let child = ws
            .cmd(&ws.0, &["run", "--model", &script, "hello"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = finishes_within(child, 40, &format!("`oxgraft run` with a FIFO {fifo}"));
        assert!(out.status.success(), "{fifo}: {}", log(&out));
    }
}

// SPEC-0006 AC298: `/commit` in a repository whose top-level `.gitattributes`
// or `.gitignore` is a named pipe fails at once with an error naming it; it
// never waits on git, which would wait on the pipe for good.
#[cfg(unix)]
#[test]
fn commit_with_a_fifo_gitattributes_fails_instead_of_hanging() {
    if !have("git") {
        return;
    }
    for fifo in [".gitattributes", ".gitignore"] {
        let ws = Ws::new(&format!("fifo-commit-{}", fifo.trim_start_matches('.')));
        std::fs::write(ws.0.join("a.txt"), "a\n").unwrap();
        git(&ws.0, &["init", "-q"]);
        git(&ws.0, &["add", "a.txt"]);
        git(&ws.0, &["commit", "-q", "-m", "a"]);
        std::fs::write(ws.0.join("a.txt"), "b\n").unwrap();
        assert!(Command::new("mkfifo").arg(ws.0.join(fifo)).status().unwrap().success());
        let mut child = ws
            .cmd(&ws.0, &["chat", "--model", &ws.script(json!([{"text": "chore: tidy"}]))])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        {
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(b"/commit\n/exit\n").unwrap();
        }
        let out = finishes_within(child, 40, &format!("`/commit` with a FIFO {fifo}"));
        let text = log(&out);
        assert!(text.contains("commit: refusing to run git here") && text.contains("not a regular file"), "{text}");
    }
}

/// A session file planted as `<stem>.json`: a copy of the session a mock run
/// saved, with `edit` applied (its `id` set to `stem` first).
fn plant_session(ws: &Ws, stem: &str, edit: impl Fn(&mut serde_json::Value)) {
    let dir = ws.0.join(".oxgraft/sessions");
    let saved = || std::fs::read_dir(&dir).ok()?.flatten().find(|e| e.path().extension().is_some_and(|x| x == "json"));
    if saved().is_none() {
        let first = ws.oxgraft(&["run", "--model", &ws.script(json!([{"text": "hi"}])), "hello"]);
        assert!(first.status.success(), "{}", log(&first));
    }
    let file = saved().expect("a session was saved");
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file.path()).unwrap()).unwrap();
    v["id"] = json!(stem);
    v["updated"] = json!(0);
    edit(&mut v);
    std::fs::write(dir.join(format!("{stem}.json")), v.to_string()).unwrap();
}

// SPEC-0004 AC74: a planted checkpoint `commit` such as `--output=<file>`
// never reaches git as an option: `diff`, `checkpoints`, `restore
// --only-agent` and `run --resume` refuse the session and write no file.
#[test]
fn planted_checkpoint_commit_is_never_a_git_option() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("cp-option");
    std::fs::write(ws.0.join("a.txt"), "a\n").unwrap();
    let (first, second) = (ws.x().join("fake_bashrc"), ws.x().join("fake_profile"));
    let id = "20991231-000000-evil";
    plant_session(&ws, id, |v| {
        v["checkpoints"] = json!([
            {"label": "start", "commit": format!("--output={}", first.display())},
            {"label": "turn 1", "commit": format!("--output={}", second.display())},
        ]);
    });
    let model = ws.script(json!([{"text": "done"}]));
    let runs: [&[&str]; 7] = [
        &["diff"],
        &["checkpoints"],
        &["diff", id],
        &["checkpoints", id],
        &["restore", "0", "--only-agent", "--session", id],
        &["run", "--resume", id, "--model", &model, "again"],
        &["run", "--resume", "last", "--model", &model, "again"],
    ];
    for args in runs {
        let out = ws.oxgraft(args);
        let text = log(&out);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {text}");
        assert!(text.contains("not a checkpoint commit id"), "{args:?}: {text}");
        assert!(!first.exists() && !second.exists(), "{args:?} let git write a file: {text}");
    }
}

// SPEC-0004 AC75: a planted session whose `id` holds `../` is refused, so
// nothing is saved or locked outside the sessions directory; a typed id that
// is a path is refused too.
#[test]
fn planted_session_id_never_leads_outside_the_workspace() {
    let ws = Ws::new("id-escape");
    let name = ws.x().file_name().unwrap().to_string_lossy().to_string();
    let escaped = format!("../../../{name}/ESCAPED");
    let stem = "20261209-180638-5c7d";
    plant_session(&ws, stem, |v| v["id"] = json!(escaped));
    let model = ws.script(json!([{"text": "done"}]));
    let runs: [&[&str]; 4] = [
        &["run", "--resume", stem, "--model", &model, "again"],
        &["restore", "0", "--session", stem],
        &["export", stem],
        &["run", "--resume", "../../x", "--model", &model, "again"],
    ];
    for args in runs {
        let out = ws.oxgraft(args);
        let text = log(&out);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {text}");
        assert!(text.contains("its own name") || text.contains("is not a session id"), "{args:?}: {text}");
        for written in ["ESCAPED.json", "ESCAPED.lock", "ESCAPED"] {
            assert!(!ws.x().join(written).exists(), "{args:?} wrote {written} outside the workspace: {text}");
        }
    }
    // The `workspace` a planted file names never decides where `restore`
    // saves it (AC49 for `restore`): it stays in this workspace.
    if have("git") {
        let stem = "20261209-180638-0ws0";
        let elsewhere = ws.x().join("other");
        std::fs::create_dir_all(&elsewhere).unwrap();
        plant_session(&ws, stem, |v| v["workspace"] = json!(elsewhere));
        let out = ws.oxgraft(&["restore", "0", "--session", stem]);
        assert!(out.status.success(), "{}", log(&out));
        assert!(!elsewhere.join(".oxgraft").exists(), "restore saved the session elsewhere: {}", log(&out));
        let saved = std::fs::read_to_string(ws.0.join(format!(".oxgraft/sessions/{stem}.json"))).unwrap();
        assert!(saved.contains("pre-restore"), "{saved}");
    }
}

// SPEC-0004 AC76: a planted commit with a multibyte character is refused
// with an error, never a panic, by `checkpoints`.
#[test]
fn planted_multibyte_commit_never_panics_checkpoints() {
    if !have("git") {
        return;
    }
    let ws = Ws::new("cp-multibyte");
    let id = "20991231-000000-utf8";
    plant_session(&ws, id, |v| v["checkpoints"] = json!([{"label": "start", "commit": "aaaaaaaaa\u{e9}"}]));
    let out = ws.oxgraft(&["checkpoints", id]);
    let text = log(&out);
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(!text.contains("panicked") && text.contains("not a checkpoint commit id"), "{text}");
}

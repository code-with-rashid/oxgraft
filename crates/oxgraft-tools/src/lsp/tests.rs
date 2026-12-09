use std::io::BufReader;

use super::*;
use crate::testing::Fixture;

fn fixture_server() -> Server {
    let (c2s_r, c2s_w) = std::io::pipe().unwrap();
    let (s2c_r, s2c_w) = std::io::pipe().unwrap();
    std::thread::spawn(move || serve(BufReader::new(c2s_r), s2c_w));
    Server::over(s2c_r, c2s_w, Confinement::None)
}

fn secs(n: u64) -> Instant {
    Instant::now() + Duration::from_secs(n)
}

// GRAFT-0165, SPEC-0002 AC40: initialize, open the file, answer the server's
// requests, collect publishDiagnostics until they settle; a change is re-sent.
#[test]
fn collects_diagnostics_over_json_rpc() {
    let f = Fixture::new("lsp-session");
    f.file("a.rs", "fn main() {\n    x ERROR: cannot find `x`\n}\n// WARN: unused\n");
    let root = f.dir.canonicalize().unwrap();
    let path = root.join("a.rs");
    let cancel = AtomicBool::new(false);
    let mut s = fixture_server();
    s.initialize(&root, secs(5), &cancel).unwrap();
    // The fixture publishes nothing until its `workspace/configuration` request is answered.
    let d = s.diagnostics(&path, "rust", &f.read("a.rs"), secs(5), &cancel).unwrap().expect("diagnostics");
    assert_eq!(
        format("a.rs", &d),
        "a.rs: 1 error, 1 warning\na.rs:2:7 error cannot find `x` [E1]\na.rs:4:4 warning unused"
    );
    // A second call sends the new text as a change (version 2) and sees fresh results.
    let d = s.diagnostics(&path, "rust", "fn main() {}\n", secs(5), &cancel).unwrap().unwrap();
    assert!(d.is_empty());
    assert_eq!(s.versions.values().copied().collect::<Vec<_>>(), vec![2]);
}

// SPEC-0002 AC44: a server that never publishes ends at the deadline with `None`;
// a cancelled call stops promptly.
#[test]
fn silent_servers_time_out_and_cancel_stops_waiting() {
    let f = Fixture::new("lsp-timeout");
    let root = f.dir.canonicalize().unwrap();
    let cancel = AtomicBool::new(false);
    let mut s = fixture_server();
    s.initialize(&root, secs(5), &cancel).unwrap();
    let started = Instant::now();
    let got = s.diagnostics(&root.join("b.rs"), "rust", "HANG", Instant::now() + Duration::from_millis(400), &cancel);
    assert_eq!(got, Ok(None));
    assert!(started.elapsed() < Duration::from_secs(3));
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(s.diagnostics(&root.join("b.rs"), "rust", "HANG", secs(30), &cancel), Err("interrupted".into()));
}

// SPEC-0002 AC40: compact, sorted, one line per diagnostic, capped.
#[test]
fn format_is_compact_sorted_and_capped() {
    assert_eq!(format("x.py", &[]), "x.py: no diagnostics");
    let d = |line: u64, ch: u64, sev: Value, msg: &str| json!({"range": {"start": {"line": line, "character": ch}}, "severity": sev, "message": msg});
    let mut all = vec![
        d(9, 0, json!(2), "later"),
        d(0, 4, json!(1), "first line\nsecond line"),
        d(0, 0, json!(4), "hint"),
        d(3, 1, Value::Null, "no severity means error"),
    ];
    all[2]["code"] = json!(7);
    let text = format("x.py", &all);
    assert_eq!(
        text,
        "x.py: 2 errors, 1 warning, 1 info/hint\nx.py:1:1 hint hint [7]\nx.py:1:5 error first line…\nx.py:4:2 error no severity means error\nx.py:10:1 warning later"
    );
    let many: Vec<Value> = (0..150).map(|i| d(i, 0, json!(1), &"m".repeat(500))).collect();
    let text = format("x.py", &many);
    assert!(text.ends_with("\n… 50 more not shown"), "{text}");
    assert_eq!(text.lines().count(), 1 + MAX_LINES + 1);
    assert!(text.lines().nth(1).unwrap().chars().count() < MAX_MESSAGE_CHARS + 30);
}

fn exe(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

// SPEC-0002 AC42: the workspace can't supply the program, through a relative
// path, a relative or in-workspace PATH entry, or an absolute path (or link) into it.
#[test]
fn programs_inside_the_workspace_are_refused() {
    let f = Fixture::new("lsp-program");
    let ws = f.dir.join("ws");
    let outside = f.dir.join("outside");
    let planted = exe(&ws.join("bin"), "fakels.exe");
    let real = exe(&outside.join("bin"), "fakels.exe");
    let path = |dirs: &[PathBuf]| std::env::join_paths(dirs).unwrap();

    let err = |cmd: &str, p: &std::ffi::OsStr| resolve_program(cmd, &ws, Some(p)).unwrap_err();
    assert!(err("", &path(&[])).contains("empty"));
    assert!(err("./fakels.exe", &path(&[])).contains("relative path"));
    assert!(err("bin/fakels.exe", &path(&[])).contains("relative path"));
    assert!(err(&outside.join("nope").to_string_lossy(), &path(&[])).contains("does not exist"));
    assert!(err(&planted.to_string_lossy(), &path(&[])).contains("inside the workspace"));
    assert!(err("fakels.exe", &path(&[ws.join("bin"), PathBuf::from("bin")])).contains("not found on PATH"));

    let found = resolve_program("fakels.exe", &ws, Some(&path(&[ws.join("bin"), "bin".into(), outside.join("bin")])));
    assert_eq!(found.unwrap(), real);
    assert_eq!(resolve_program(&real.to_string_lossy(), &ws, None).unwrap(), real);

    #[cfg(unix)]
    {
        let link = outside.join("bin").join("link");
        std::os::unix::fs::symlink(&planted, &link).unwrap();
        assert!(err(&link.to_string_lossy(), &path(&[])).contains("inside the workspace"));
        // SPEC-0005 AC135: a workspace link out of it (`bin2 -> ../outside/bin`) is no
        // `PATH` entry a program is found in, and no program path is taken through it.
        std::os::unix::fs::symlink("../outside/bin", ws.join("bin2")).unwrap();
        assert!(err("fakels.exe", &path(&[ws.join("bin2")])).contains("not found on PATH"));
        assert!(err(&ws.join("bin2/fakels.exe").to_string_lossy(), &path(&[])).contains("inside the workspace"));
    }
}

// SPEC-0002 AC43: the tool is added only when a configured server handles a
// file type present in the workspace; bad entries are skipped with a warning.
#[test]
fn tool_appears_only_for_configured_file_types() {
    let f = Fixture::new("lsp-register");
    f.file("src/main.py", "print(1)\n");
    let server = |exts: &[&str]| LspServerConfig {
        command: "pyright-langserver".into(),
        extensions: exts.iter().map(|e| e.to_string()).collect(),
        ..Default::default()
    };
    let count = |servers: BTreeMap<String, LspServerConfig>| {
        let mut tools = crate::builtin();
        let before = tools.len();
        let warnings = register(&mut tools, &servers, &f.dir);
        (tools.len() - before, warnings)
    };
    assert_eq!(count(BTreeMap::new()), (0, vec![]));
    assert_eq!(count(BTreeMap::from([("rust".into(), server(&["rs"]))])), (0, vec![]));
    assert_eq!(count(BTreeMap::from([("py".into(), server(&[".PY"]))])), (1, vec![]));
    let (n, warnings) = count(BTreeMap::from([
        ("a".into(), server(&[])),
        ("b".into(), LspServerConfig { command: " ".into(), ..server(&["py"]) }),
        ("c".into(), server(&["py", "*"])),
        ("d".into(), server(&["py"])),
    ]));
    assert_eq!(n, 1);
    assert_eq!(
        warnings,
        vec![
            "LSP server `a` skipped: no `extensions`",
            "LSP server `b` skipped: `command` is empty",
            "LSP server `c`: extension \"*\" ignored",
            "LSP server `d`: .py is already handled by `c`",
            "LSP server `d` skipped: no `extensions`",
        ]
    );
}

fn tool(f: &Fixture, command: &str, exts: &[&str]) -> Box<dyn Tool> {
    let config = LspServerConfig {
        command: command.into(),
        extensions: exts.iter().map(|e| e.to_string()).collect(),
        timeout_secs: Some(1),
        ..Default::default()
    };
    let mut tools = Vec::new();
    register(&mut tools, &BTreeMap::from([("ls".to_string(), config)]), &f.dir);
    tools.pop().expect("diagnostics tool")
}

// SPEC-0002 AC40: calls the tool can't serve fail with a reason and start nothing.
#[test]
fn unusable_calls_fail_with_a_reason() {
    let f = Fixture::new("lsp-errors");
    f.file("a.rs", "fn main() {}\n");
    f.file("big.rs", &"x".repeat(MAX_FILE_BYTES as usize + 1));
    let t = tool(&f, "oxgraft-no-such-language-server", &["rs"]);
    let spec = t.spec(&oxgraft_strategies::edit::SearchReplace);
    assert!(spec.description.contains("`ls` for .rs"), "{}", spec.description);
    assert_eq!(t.action(&json!({"path": "a.rs"})), Action { tool: "diagnostics".into(), resource: "a.rs".into() });
    let out = |input: Value| f.run(t.as_ref(), input);
    let o = out(json!({"path": "README.md"}));
    assert!(o.is_error && o.content.contains("no language server is configured") && o.content.contains(".rs"));
    assert!(out(json!({"path": "../x.rs"})).content.contains("outside the workspace"));
    assert!(out(json!({"path": "big.rs"})).content.contains("over 2 MB"));
    let o = out(json!({"path": "a.rs"}));
    assert!(o.is_error && o.content.contains("not found on PATH"), "{}", o.content);
}

// SPEC-0002 AC44: a server that never answers is stopped at the deadline, with
// everything it started, and reaped.
#[cfg(unix)]
#[test]
fn stuck_servers_are_killed_with_their_children() {
    let f = Fixture::new("lsp-kill");
    f.file("a.rs", "fn main() {}\n");
    let pidfile = f.dir.join("pids");
    let config = LspServerConfig {
        command: "/bin/sh".into(),
        args: vec!["-c".into(), format!("sleep 300 & echo $! > '{}'; exec sleep 300", pidfile.display())],
        extensions: vec!["rs".into()],
        timeout_secs: Some(1),
        ..Default::default()
    };
    let mut tools = Vec::new();
    register(&mut tools, &BTreeMap::from([("stuck".to_string(), config)]), &f.dir);
    let t = tools.pop().unwrap();
    let started = Instant::now();
    let o = f.run(t.as_ref(), json!({"path": "a.rs"}));
    assert!(o.is_error && o.content.contains("did not answer `initialize` in time"), "{}", o.content);
    assert!(started.elapsed() < Duration::from_secs(10));
    let pid = std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
    // The failed start dropped the server: its process group is gone.
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(&pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(&pid), "background child {pid} still running");
}

/// Running and not a zombie (a reparented zombie is the init process's to reap).
#[cfg(unix)]
pub(crate) fn alive(pid: &str) -> bool {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

// GRAFT-0175: the configured `rs` server, already running (the in-process fixture).
fn lsp_with_fixture(f: &Fixture) -> Arc<Lsp> {
    let config = LspServerConfig { command: "fixture-ls".into(), extensions: vec!["rs".into()], ..Default::default() };
    let mut tools = Vec::new();
    let (lsp, warnings) = register_shared(&mut tools, &BTreeMap::from([("fx".to_string(), config)]), &f.dir);
    assert!(warnings.is_empty(), "{warnings:?}");
    let lsp = lsp.expect("servers");
    let mut s = fixture_server();
    s.initialize(&f.dir.canonicalize().unwrap(), secs(5), &AtomicBool::new(false)).unwrap();
    lsp.running.lock().unwrap().insert(0, s);
    lsp
}

fn wrapped(lsp: &Arc<Lsp>, wait: Duration) -> (Box<dyn Tool>, Box<dyn Tool>) {
    let mut tools = crate::builtin();
    diagnose_edits(&mut tools, lsp, wait, Arc::new(|_: &str| true));
    let take = |name: &str, tools: &mut Vec<Box<dyn Tool>>| {
        let i = tools.iter().position(|t| t.action(&json!({})).tool == name).unwrap();
        tools.remove(i)
    };
    let edit = take("edit", &mut tools);
    (take("write", &mut tools), edit)
}

// GRAFT-0175, SPEC-0002 AC71-AC72: a write or edit that leaves errors gets them
// appended (errors only, marked); a clean one, a failed one and a file no
// server handles get nothing extra.
#[test]
fn errors_are_appended_after_edits() {
    let f = Fixture::new("lsp-after-edit");
    f.file("a.rs", "fn main() {}\n");
    let lsp = lsp_with_fixture(&f);
    let (write, edit) = wrapped(&lsp, Duration::from_secs(5));
    let content = "fn main() {\n    x ERROR: cannot find `x`\n}\n// WARN: unused\n";
    let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": content}));
    assert!(!o.is_error, "{}", o.content);
    let (head, note) = o.content.split_once("\n\n").expect("note appended");
    assert!(!head.contains("diagnostics"), "{head}");
    assert_eq!(note, "[diagnostics after edit: 1 error]\na.rs:2:7 error cannot find `x` [E1]");

    let fix = json!({"path": "a.rs", "old_string": "x ERROR: cannot find `x`", "new_string": "let _x = 1;"});
    let o = f.run(edit.as_ref(), fix);
    assert!(!o.is_error, "{}", o.content);
    assert!(!o.content.contains("diagnostics after edit"), "{}", o.content);

    let o = f.run(edit.as_ref(), json!({"path": "a.rs", "old_string": "no such text", "new_string": "ERROR: x"}));
    assert!(o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);

    let o = f.run(write.as_ref(), json!({"path": "notes.md", "content": "ERROR: not code\n"}));
    assert!(!o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);

    // Tool names, schemas and approval actions are the inner tools'.
    assert_eq!(write.spec(&oxgraft_strategies::edit::SearchReplace).name, "write");
    assert_eq!(edit.action(&json!({"path": "a.rs"})), Action { tool: "edit".into(), resource: "a.rs".into() });
}

// SPEC-0003 AC73 (review fix C5 of iterations 282-296): the servers belong to
// the workspace they were registered for. A writing subagent's edits in its
// worktree get no diagnostics: no server is started there or sent its files,
// and the workspace's server keeps serving the workspace.
#[test]
fn edits_in_another_workspace_get_no_diagnostics() {
    let f = Fixture::new("lsp-own-root");
    f.file("a.rs", "fn main() {}\n");
    let lsp = lsp_with_fixture(&f);
    let (write, _) = wrapped(&lsp, Duration::from_secs(5));
    let worktree = Fixture::new("lsp-own-root-worktree");
    let content = "fn main() {\n    x ERROR: cannot find `x`\n}\n";
    let o = worktree.run(write.as_ref(), json!({"path": "a.rs", "content": content}));
    assert!(!o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);
    assert_eq!(worktree.read("a.rs"), content, "the edit itself still happens");
    let o = worktree.run(&Diagnostics { lsp: lsp.clone() }, json!({"path": "a.rs"}));
    assert!(o.is_error && o.content.contains("for the workspace"), "{}", o.content);
    assert!(lsp.failed.lock().unwrap().is_empty(), "not counted as a failure");
    assert_eq!(lsp.running.lock().unwrap().len(), 1);
    // The workspace's own edits are still checked by its server.
    let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": content}));
    assert!(o.content.contains("[diagnostics after edit: 1 error]"), "{}", o.content);
}

// SPEC-0002 AC73: a server that stays silent for the file doesn't hold the edit
// past the bound, and the server is kept for later edits.
#[test]
fn a_silent_server_does_not_delay_the_edit_past_the_bound() {
    let f = Fixture::new("lsp-after-edit-hang");
    let lsp = lsp_with_fixture(&f);
    let (write, _) = wrapped(&lsp, Duration::from_millis(300));
    let started = Instant::now();
    let o = f.run(write.as_ref(), json!({"path": "b.rs", "content": "HANG\n"}));
    assert!(started.elapsed() < Duration::from_millis(1_500), "{:?}", started.elapsed());
    assert!(!o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);
    let o = f.run(write.as_ref(), json!({"path": "b.rs", "content": "ERROR: now\n"}));
    assert!(o.content.ends_with("[diagnostics after edit: 1 error]\nb.rs:1:1 error now [E1]"), "{}", o.content);
}

// SPEC-0002 AC73: a server still starting gives nothing within the bound and
// is kept (not restarted per edit) until its own `timeout_secs` passes.
#[cfg(unix)]
#[test]
fn a_server_still_starting_is_kept_until_its_timeout() {
    let f = Fixture::new("lsp-after-edit-start");
    let pidfile = f.dir.join("pids");
    let config = LspServerConfig {
        command: "/bin/sh".into(),
        args: vec!["-c".into(), format!("echo $$ >> '{}'; exec sleep 300", pidfile.display())],
        extensions: vec!["rs".into()],
        timeout_secs: Some(1),
        ..Default::default()
    };
    let mut tools = crate::builtin();
    let (lsp, _) = register_shared(&mut Vec::new(), &BTreeMap::from([("slow".to_string(), config)]), &f.dir);
    diagnose_edits(&mut tools, &lsp.unwrap(), Duration::from_millis(300), Arc::new(|_: &str| true));
    let write = tools.iter().find(|t| t.action(&json!({})).tool == "write").unwrap();
    for _ in 0..2 {
        let started = Instant::now();
        let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
        assert!(started.elapsed() < Duration::from_millis(1_500));
        assert!(!o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);
    }
    let pids = std::fs::read_to_string(&pidfile).unwrap();
    assert_eq!(pids.lines().count(), 1, "started once, kept while starting");
    std::thread::sleep(Duration::from_millis(800));
    // Past its timeout: stopped.
    f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    let first = pids.trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(&first) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(&first), "a server that never answered was kept past its timeout");
    // SPEC-0002 AC82: once it failed, later edits don't start it again.
    for _ in 0..3 {
        f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    }
    assert_eq!(std::fs::read_to_string(&pidfile).unwrap().lines().count(), 1, "respawned by later edits");
}

// SPEC-0002 AC82: a server that can't start isn't retried on every edit; a
// successful `diagnostics` call clears the mark.
#[test]
fn a_failed_server_is_not_retried_by_edits_until_diagnostics_succeeds() {
    let f = Fixture::new("lsp-after-edit-failed");
    #[cfg(unix)]
    {
        let pidfile = f.dir.join("pids");
        let config = LspServerConfig {
            command: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo $$ >> '{}'; exec sleep 300", pidfile.display())],
            extensions: vec!["rs".into()],
            ..Default::default()
        };
        let (lsp, _) = register_shared(&mut Vec::new(), &BTreeMap::from([("slow".to_string(), config)]), &f.dir);
        let lsp = lsp.unwrap();
        lsp.failed.lock().unwrap().insert(0);
        let (write, _) = wrapped(&lsp, Duration::from_millis(300));
        let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
        assert!(!o.content.contains("diagnostics after edit"), "{}", o.content);
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pidfile.exists(), "a failed server was started by an edit");
    }
    // A server that fails to start is marked.
    let broken =
        LspServerConfig { command: "/no/such/server".into(), extensions: vec!["rs".into()], ..Default::default() };
    let (lsp, _) = register_shared(&mut Vec::new(), &BTreeMap::from([("bad".to_string(), broken)]), &f.dir);
    let lsp = lsp.unwrap();
    let (write, _) = wrapped(&lsp, Duration::from_millis(300));
    f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    assert!(lsp.failed.lock().unwrap().contains(&0));
    // `diagnostics` still tries, and success clears the mark.
    let lsp = lsp_with_fixture(&f);
    lsp.failed.lock().unwrap().insert(0);
    let o = f.run(&Diagnostics { lsp: lsp.clone() }, json!({"path": "a.rs"}));
    assert!(!o.is_error, "{}", o.content);
    assert!(lsp.failed.lock().unwrap().is_empty());
    let (write, _) = wrapped(&lsp, Duration::from_secs(5));
    let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    assert!(o.content.contains("[diagnostics after edit: 1 error]"), "{}", o.content);
}

// SPEC-0002 AC80: the gate is asked with the edited path before each check;
// when it says no, nothing is sent and no server is started.
#[cfg(unix)]
#[test]
fn edits_check_only_when_the_gate_allows() {
    let f = Fixture::new("lsp-after-edit-gate");
    let lsp = lsp_with_fixture(&f);
    let open = Arc::new(AtomicBool::new(false));
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let gate: EditGate = {
        let (open, asked) = (open.clone(), asked.clone());
        Arc::new(move |path: &str| {
            asked.lock().unwrap().push(path.to_string());
            open.load(Ordering::SeqCst)
        })
    };
    let mut tools = crate::builtin();
    diagnose_edits(&mut tools, &lsp, Duration::from_secs(5), gate.clone());
    let write = tools.iter().find(|t| t.action(&json!({})).tool == "write").unwrap();
    let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    assert!(!o.is_error && !o.content.contains("diagnostics after edit"), "{}", o.content);
    open.store(true, Ordering::SeqCst);
    let o = f.run(write.as_ref(), json!({"path": "a.rs", "content": "ERROR: x\n"}));
    assert!(o.content.ends_with("[diagnostics after edit: 1 error]\na.rs:1:1 error x [E1]"), "{}", o.content);
    assert_eq!(*asked.lock().unwrap(), ["a.rs", "a.rs"]);

    // A closed gate never starts a server.
    let pidfile = f.dir.join("pids");
    let config = LspServerConfig {
        command: "/bin/sh".into(),
        args: vec!["-c".into(), format!("echo $$ >> '{}'; exec sleep 300", pidfile.display())],
        extensions: vec!["rs".into()],
        ..Default::default()
    };
    let (lsp, _) = register_shared(&mut Vec::new(), &BTreeMap::from([("slow".to_string(), config)]), &f.dir);
    let mut tools = crate::builtin();
    diagnose_edits(&mut tools, &lsp.unwrap(), Duration::from_millis(300), Arc::new(|_: &str| false));
    let write = tools.iter().find(|t| t.action(&json!({})).tool == "write").unwrap();
    f.run(write.as_ref(), json!({"path": "b.rs", "content": "ERROR: x\n"}));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!pidfile.exists(), "a server was started although the gate said no");
}

// SPEC-0002 AC72: errors only, capped in lines and characters.
#[test]
fn after_edit_note_lists_errors_only_and_is_capped() {
    let d = |line: u64, sev: u64, msg: &str| json!({"range": {"start": {"line": line, "character": 0}}, "severity": sev, "message": msg});
    assert_eq!(after_edit_note("a.rs", &[]), None);
    assert_eq!(after_edit_note("a.rs", &[d(0, 2, "warn"), d(1, 3, "info")]), None);
    assert_eq!(
        after_edit_note("a.rs", &[d(3, 1, "late"), d(0, 2, "warn"), d(1, 1, "early")]).unwrap(),
        "[diagnostics after edit: 2 errors]\na.rs:2:1 error early\na.rs:4:1 error late"
    );
    let many: Vec<Value> = (0..30).map(|i| d(i, 1, "e")).collect();
    let note = after_edit_note("a.rs", &many).unwrap();
    assert_eq!(note.lines().count(), 1 + AFTER_EDIT_MAX_LINES + 1);
    assert!(note.ends_with("\n… 20 more not shown"), "{note}");
    let long: Vec<Value> = (0..12).map(|i| d(i, 1, &"m".repeat(190))).collect();
    let note = after_edit_note("a.rs", &long).unwrap();
    assert!(note.chars().count() <= AFTER_EDIT_MAX_CHARS + 40, "{}", note.chars().count());
    assert!(note.contains("more not shown"), "{note}");
}

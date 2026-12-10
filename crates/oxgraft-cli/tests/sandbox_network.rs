//! GRAFT-0174 (SPEC-0006 AC84): a sandboxed command reaches listed hosts
//! through the egress proxy and nothing else, in the real OS sandbox, with the
//! `oxgraft` binary as the in-sandbox forwarder. Skips where bubblewrap or curl
//! is unavailable.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oxgraft_tools::sandbox_net::{self, Forwarder, testing};

/// A fake upstream on 127.0.0.1: answers each request head with its first
/// line, and records every request line it reads on a connection.
fn fake_upstream() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut s = s;
                // Keep reading request heads, as a keep-alive server would.
                loop {
                    let mut first = String::new();
                    if r.read_line(&mut first).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut host = String::new();
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if line.to_ascii_lowercase().starts_with("host:") {
                            host = line.trim().to_string();
                        }
                    }
                    log.lock().unwrap().push(format!("{} {host}", first.trim()));
                    let body = format!("hello from upstream: {}", first.trim());
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                    // A smuggled request would follow at once; then close, as asked.
                    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(1)));
                }
            });
        }
    });
    (addr, seen)
}

fn workspace(tag: &str) -> Option<PathBuf> {
    let ws: PathBuf = std::env::temp_dir().join(format!("oxgraft-sbxnet-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&ws).unwrap();
    if let Err(e) = oxgraft_tools::sandbox_check(&ws) {
        eprintln!("skipping: no OS sandbox here: {e}");
        return None;
    }
    if !Path::new("/usr/bin/curl").exists() {
        eprintln!("skipping: no curl");
        return None;
    }
    sandbox_net::set_forwarder(PathBuf::from(env!("CARGO_BIN_EXE_oxgraft")));
    Some(ws)
}

fn proxy_to(up: SocketAddr) -> Arc<sandbox_net::Proxy> {
    // `allowed.test` resolves to the fake upstream; the proxy may reach loopback
    // only because this is the test constructor.
    testing::proxy(&["allowed.test".to_string()], move |h, _| {
        if h == "allowed.test" { Ok(vec![up]) } else { Err(std::io::Error::other("no DNS in tests")) }
    })
    .unwrap()
}

fn run(ws: &Path, proxy: &Arc<sandbox_net::Proxy>, cmd: &str) -> (String, String, Vec<String>) {
    let (out, denied) = testing::run_sandboxed(cmd, ws, proxy, None).unwrap();
    (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string(), denied)
}

/// The temp directory's entries named as the proxy's socket directories were
/// before review fix 291 (`oxgraft-net-<pid>-<n>`), with when each last changed.
fn socket_dirs() -> Vec<(std::ffi::OsString, Option<std::time::SystemTime>)> {
    let ours = format!("oxgraft-net-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&ours))
        .map(|e| (e.file_name(), e.metadata().and_then(|m| m.modified()).ok()))
        .collect()
}

#[test]
fn sandboxed_curl_reaches_only_listed_hosts() {
    let Some(ws) = workspace("e2e") else { return };
    let (up, _) = fake_upstream();
    let proxy = proxy_to(up);
    let before = socket_dirs();

    // Plain HTTP through the proxy variables the forwarder set.
    let (out, err, _) =
        run(&ws, &proxy, "echo \"$HTTP_PROXY|$NO_PROXY|\"; curl -sS --max-time 20 http://allowed.test/hi");
    assert!(out.starts_with("http://127.0.0.1:") && out.contains("||"), "{out}\n{err}");
    assert!(out.contains("hello from upstream: GET /hi HTTP/1.1"), "{out}\n{err}");
    // CONNECT (what HTTPS uses) through the same path, to port 443 only
    // (SPEC-0006 AC121: a tunnel to :80 would carry requests for any host).
    let (out, err, _) = run(&ws, &proxy, "curl -sS --max-time 20 --proxytunnel http://allowed.test:443/tunnel");
    assert!(out.contains("hello from upstream: GET /tunnel"), "{out}\n{err}");
    let (_, err, denied) = run(&ws, &proxy, "curl -sS --max-time 20 --proxytunnel http://allowed.test/tunnel");
    assert!(err.contains("403"), "{err}");
    assert_eq!(denied, ["allowed.test:80"]);
    // A host that isn't listed: 403 naming it and the config key, reported to
    // this command only (SPEC-0006 AC104).
    let (out, err, denied) = run(&ws, &proxy, "curl -s --max-time 20 -w '\\n%{http_code}' http://blocked.test/");
    assert!(out.trim_end().ends_with("403"), "{out}\n{err}");
    assert!(out.contains("`blocked.test`") && out.contains("`sandbox_network`"), "{out}");
    assert_eq!(denied, ["blocked.test"]);
    let (_, err, denied) = run(&ws, &proxy, "curl -sS --max-time 20 https://other.test/");
    assert!(err.contains("403"), "{err}");
    assert_eq!(denied, ["other.test"], "not the earlier command's refusal");
    let (_, _, denied) = run(&ws, &proxy, "true");
    assert!(denied.is_empty());
    // Bypassing the proxy finds no network at all.
    let (out, err, _) = run(&ws, &proxy, "curl -sS --max-time 5 --noproxy '*' http://1.1.1.1/ && echo REACHED");
    assert!(!out.contains("REACHED"), "{out}\n{err}");
    // SPEC-0006 AC107 (review fix 291): no socket directory was made for it,
    // nor written into. Compared with what was there before: builds from
    // before the fix left such directories behind, and one whose pid is ours
    // again isn't this run's (iteration 906).
    let made: Vec<_> = socket_dirs().into_iter().filter(|d| !before.contains(d)).collect();
    assert!(made.is_empty(), "{made:?}");
    let _ = std::fs::remove_dir_all(&ws);
}

// SPEC-0006 AC100 (review fix S2): with the proxy, the host's unix sockets stay
// out of reach (the forwarder itself needs none).
#[test]
fn proxied_commands_cannot_reach_host_unix_sockets() {
    let Some(ws) = workspace("unix") else { return };
    let (up, _) = fake_upstream();
    let proxy = proxy_to(up);
    let sock = ws.join("host.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let _ = c.write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 12\r\n\r\nHOST-SERVICE");
        }
    });
    let cmd = format!(
        "curl -s --max-time 5 --unix-socket '{}' http://x/; echo; curl -sS --max-time 20 http://allowed.test/ok",
        sock.display()
    );
    let (out, err, _) = run(&ws, &proxy, &cmd);
    assert!(!out.contains("HOST-SERVICE"), "{out}\n{err}");
    assert!(out.contains("hello from upstream: GET /ok"), "the proxy still works: {out}\n{err}");
    let _ = std::fs::remove_dir_all(&ws);
}

// SPEC-0006 AC101 (review fix C1): a second request on a plain-HTTP
// connection never reaches the upstream, whatever its Host.
#[test]
fn plain_http_carries_one_request_per_connection() {
    let Some(ws) = workspace("smuggle") else { return };
    if !Path::new("/usr/bin/python3").exists() {
        eprintln!("skipping: no python3");
        return;
    }
    let (up, seen) = fake_upstream();
    let proxy = proxy_to(up);
    let script = "import os,socket\n\
        p=os.environ['HTTP_PROXY'].rsplit(':',1)\n\
        s=socket.create_connection((p[0][7:],int(p[1])))\n\
        s.sendall(b'GET http://allowed.test/a HTTP/1.1\\r\\nHost: allowed.test\\r\\n\\r\\nGET /b HTTP/1.1\\r\\nHost: evil.example\\r\\n\\r\\n')\n\
        s.settimeout(10)\n\
        d=b''\n\
        while True:\n\
        \x20   c=s.recv(4096)\n\
        \x20   if not c: break\n\
        \x20   d+=c\n\
        print(d.decode())\n";
    std::fs::write(ws.join("smuggle.py"), script).unwrap();
    let (out, err, _) = run(&ws, &proxy, "python3 smuggle.py");
    assert!(out.contains("hello from upstream: GET /a"), "{out}\n{err}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen, ["GET /a HTTP/1.1 Host: allowed.test"], "{out}");
    let _ = std::fs::remove_dir_all(&ws);
}

// SPEC-0006 AC102 (review fix C2): the host's proxy settings don't reach the
// sandbox; npm's, Yarn's and Java's point at Oxgraft's proxy.
#[test]
fn host_proxy_settings_are_replaced_in_the_sandbox() {
    let Some(ws) = workspace("env") else { return };
    let (up, _) = fake_upstream();
    let proxy = proxy_to(up);
    let (out, err, _) = run(
        &ws,
        &proxy,
        "echo \"npm=$npm_config_https_proxy|noproxy=$npm_config_noproxy|yarn=$YARN_HTTPS_PROXY|\"; \
         echo \"pip=${PIP_PROXY-unset}|java=${JAVA_TOOL_OPTIONS-unset}|go=${GOPROXY-unset}\"",
    );
    assert!(out.contains("npm=http://127.0.0.1:") && out.contains("|noproxy=|"), "{out}\n{err}");
    assert!(out.contains("yarn=http://127.0.0.1:") && out.contains("pip=unset|"), "{out}");
    let _ = std::fs::remove_dir_all(&ws);
}

// SPEC-0006 AC106 (review fix 292): replacing the oxgraft binary during a
// session doesn't break proxied commands: the sandbox gets the one opened at
// startup.
#[test]
fn a_replaced_binary_still_forwards() {
    let Some(ws) = workspace("replaced") else { return };
    let (up, _) = fake_upstream();
    let proxy = proxy_to(up);
    let copy = ws.join("oxgraft-old");
    std::fs::copy(env!("CARGO_BIN_EXE_oxgraft"), &copy).unwrap();
    let fwd = Forwarder::open(copy.clone());
    std::fs::remove_file(&copy).unwrap();
    let (out, denied) =
        testing::run_sandboxed("curl -sS --max-time 20 http://allowed.test/after", &ws, &proxy, Some(&fwd)).unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("hello from upstream: GET /after"), "{out:?}");
    assert!(denied.is_empty());
    // One that couldn't be opened fails closed, saying why.
    let gone = Forwarder::open(ws.join("missing"));
    let err = testing::run_sandboxed("true", &ws, &proxy, Some(&gone)).unwrap_err();
    assert!(err.contains("can't be opened"), "{err}");
    let _ = std::fs::remove_dir_all(&ws);
}

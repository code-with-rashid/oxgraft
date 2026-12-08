//! GRAFT-0174 (SPEC-0006 AC84): a sandboxed command reaches listed hosts
//! through the egress proxy and nothing else, in the real OS sandbox, with the
//! `oxgraft` binary as the in-sandbox forwarder. Skips where bubblewrap or curl
//! is unavailable.

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;

use oxgraft_tools::sandbox_net::{self, testing};

fn fake_upstream() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                let _ = r.read_line(&mut first);
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                }
                let body = format!("hello from upstream: {}", first.trim());
                let mut s = s;
                let _ =
                    write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            });
        }
    });
    addr
}

#[test]
fn sandboxed_curl_reaches_only_listed_hosts() {
    let ws: PathBuf = std::env::temp_dir().join(format!("oxgraft-sbxnet-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&ws).unwrap();
    if let Err(e) = oxgraft_tools::sandbox_check(&ws) {
        eprintln!("skipping: no OS sandbox here: {e}");
        return;
    }
    if !std::path::Path::new("/usr/bin/curl").exists() {
        eprintln!("skipping: no curl");
        return;
    }
    let up = fake_upstream();
    sandbox_net::set_forwarder(PathBuf::from(env!("CARGO_BIN_EXE_oxgraft")));
    // `allowed.test` resolves to the fake upstream; the proxy may reach loopback
    // only because this is the test constructor.
    let proxy = testing::proxy(
        &["allowed.test".to_string()],
        move |h, _| if h == "allowed.test" { Ok(vec![up]) } else { Err(std::io::Error::other("no DNS in tests")) },
        true,
    )
    .unwrap();
    let run = |cmd: &str| {
        let out = testing::run_sandboxed(cmd, &ws, &proxy).unwrap();
        (String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };

    // Plain HTTP through the proxy variables the forwarder set.
    let (out, err) = run("echo \"$HTTP_PROXY|$NO_PROXY|\"; curl -sS --max-time 20 http://allowed.test/hi");
    assert!(out.starts_with("http://127.0.0.1:") && out.contains("||"), "{out}\n{err}");
    assert!(out.contains("hello from upstream: GET /hi HTTP/1.1"), "{out}\n{err}");
    // CONNECT (what HTTPS uses) through the same path.
    let (out, err) = run("curl -sS --max-time 20 --proxytunnel http://allowed.test/tunnel");
    assert!(out.contains("hello from upstream: GET /tunnel"), "{out}\n{err}");
    // A host that isn't listed: 403 naming it and the config key.
    let (out, err) = run("curl -s --max-time 20 -w '\\n%{http_code}' http://blocked.test/");
    assert!(out.trim_end().ends_with("403"), "{out}\n{err}");
    assert!(out.contains("`blocked.test`") && out.contains("`sandbox_network`"), "{out}");
    let (_, err) = run("curl -sS --max-time 20 https://blocked.test/");
    assert!(err.contains("403"), "{err}");
    assert_eq!(proxy.take_denied(), ["blocked.test"]);
    // Bypassing the proxy finds no network at all.
    let (out, err) = run("curl -sS --max-time 5 --noproxy '*' http://1.1.1.1/ && echo REACHED");
    assert!(!out.contains("REACHED"), "{out}\n{err}");
    let _ = std::fs::remove_dir_all(&ws);
}

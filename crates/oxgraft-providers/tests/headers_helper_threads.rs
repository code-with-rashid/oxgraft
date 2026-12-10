//! SPEC-0001 AC156: a headers helper that leaves a process holding its output
//! open costs no thread that outlives the request (GRAFT-0214). Its own test
//! binary, so no other test's threads change the count; Linux only, for
//! `/proc/self/task`.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use oxgraft_providers::anthropic::Anthropic;
use oxgraft_providers::headers::HeadersCommand;
use oxgraft_seams::{CompletionRequest, Message, Provider};

const REPLY: &str = r#"{"content":[{"type":"text","text":"hello"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#;

/// A fake server answering every request with [`REPLY`].
fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim_end().is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':')
                    && k.trim().eq_ignore_ascii_case("content-length")
                {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0u8; len];
            let _ = reader.read_exact(&mut body);
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{REPLY}",
                REPLY.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

#[test]
fn leftover_processes_do_not_grow_the_thread_count() {
    let dir = std::env::temp_dir().join(format!("oxgraft-hdr-threads-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("leave.sh");
    // A child `sh` writes the script, so no write descriptor leaks (ETXTBSY).
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(&script)
        .arg("echo 'x-api-key: tok-thread-123456'; sleep 20 & echo $! >> \"$1/pids\"; exit 0")
        .status()
        .unwrap();
    assert!(status.success());
    let url = serve();
    let helper = Arc::new(
        HeadersCommand::new(
            vec![script.display().to_string(), dir.display().to_string()],
            vec!["anthropic".into()],
            Duration::ZERO,
            None,
        )
        .unwrap()
        .with_timeout(Duration::from_secs(5)),
    );
    let p = Anthropic::new("k", &url, None, false).with_headers_command(helper);
    let req = CompletionRequest {
        model: "claude-x".into(),
        system: "s".into(),
        messages: vec![Message::user("hi")],
        tools: vec![],
        max_tokens: 10,
        session_id: None,
    };
    let before = threads();
    let runs = 40;
    for _ in 0..runs {
        p.complete(&req).unwrap();
    }
    let after = threads();
    for pid in std::fs::read_to_string(dir.join("pids")).unwrap().lines() {
        let _ = std::process::Command::new("kill").args(["-s", "KILL", pid.trim()]).status();
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(after < before + 5, "{runs} helper runs grew the threads from {before} to {after}");
}

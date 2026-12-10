//! `[provider] headers_command` against a local fake server (GRAFT-0214,
//! SPEC-0001 AC144–AC151). The helpers are `/bin/sh` scripts, so Unix only.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxgraft_providers::anthropic::Anthropic;
use oxgraft_providers::headers::{self, HeadersCommand};
use oxgraft_providers::openai::{OpenAiCompatible, PRESETS};
use oxgraft_seams::{Block, CompletionRequest, ErrorKind, Message, Provider};

const REPLY: &str = r#"{"content":[{"type":"text","text":"hello"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#;
const SSE: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

/// The request headers the fake server saw, lower-cased names.
type Seen = Vec<(String, String)>;

/// A server for many requests: `answer` picks the status for each request's
/// headers (200 gets `ok_body`). Returns the base URL and every request's headers.
fn serve(answer: impl Fn(&Seen) -> u16 + Send + 'static, ok_body: &'static str) -> (String, mpsc::Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let mut seen = Vec::new();
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
                    if k == "content-length" {
                        len = v.parse().unwrap();
                    }
                    seen.push((k, v));
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            let status = answer(&seen);
            let _ = tx.send(seen);
            let (body, kind) = if status == 200 {
                (ok_body, if ok_body.starts_with("event:") { "text/event-stream" } else { "application/json" })
            } else {
                (
                    r#"{"type":"error","error":{"type":"authentication_error","message":"token expired"}}"#,
                    "application/json",
                )
            };
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}"), rx)
}

fn get<'a>(seen: &'a Seen, name: &str) -> Option<&'a str> {
    seen.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn req() -> CompletionRequest {
    CompletionRequest {
        model: "claude-x".into(),
        system: "s".into(),
        messages: vec![Message::user("hi")],
        tools: vec![],
        max_tokens: 10,
        session_id: None,
    }
}

/// A scratch directory for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxgraft-hdr-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write an executable `#!/bin/sh` script. A child `sh` writes it, never this
/// process, so no write descriptor leaks into a sibling test's fork (ETXTBSY).
fn write_script(path: &Path, body: &str) {
    let status = std::process::Command::new("/bin/sh")
        .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .arg(body)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A helper that counts its runs in `dir/count` and prints `x-api-key: tok-<run>`.
fn counting_helper(dir: &Path) -> PathBuf {
    let script = dir.join("helper.sh");
    write_script(
        &script,
        "n=$(cat \"$1/count\" 2>/dev/null || echo 0); n=$((n+1)); echo $n > \"$1/count\"; \
         echo \"x-api-key: tok-unit-$n\"; echo 'X-Gateway-Team: infra'",
    );
    script
}

fn runs(dir: &Path) -> u32 {
    std::fs::read_to_string(dir.join("count")).map_or(0, |s| s.trim().parse().unwrap())
}

fn helper(argv: &[&Path], provider: &str, ttl: Duration) -> Arc<HeadersCommand> {
    Arc::new(
        HeadersCommand::new(argv.iter().map(|p| p.display().to_string()).collect(), vec![provider.into()], ttl, None)
            .unwrap(),
    )
}

/// The fake gateway: each token is good for `uses` requests, then 401.
fn expiring(uses: usize) -> impl Fn(&Seen) -> u16 + Send + 'static {
    let used: Mutex<Vec<String>> = Mutex::new(Vec::new());
    move |seen| {
        let token = get(seen, "x-api-key").unwrap_or("").to_string();
        let mut used = used.lock().unwrap();
        let n = used.iter().filter(|t| **t == token).count();
        used.push(token.clone());
        if token.starts_with("tok-unit-") && n < uses { 200 } else { 401 }
    }
}

// SPEC-0001 AC144, AC147, AC148: the helper's headers go out with every
// request (replacing the built-in key header), are cached, and an expired
// token costs exactly one helper run and one repeated request; the run never fails.
#[test]
fn a_session_outlives_its_token_with_one_rerun_per_expiry() {
    let dir = scratch("expiry");
    let script = counting_helper(&dir);
    let (url, rx) = serve(expiring(2), REPLY);
    let p = Anthropic::new("env-key", &url, None, false).with_headers_command(helper(
        &[&script, &dir],
        "anthropic",
        Duration::from_secs(3600),
    ));
    for _ in 0..5 {
        let c = p.complete(&req()).unwrap();
        assert_eq!(c.content, vec![Block::text("hello")]);
    }
    // tok-1 twice, 401, tok-2 twice, 401, tok-3: three runs, seven requests.
    assert_eq!(runs(&dir), 3);
    let seen: Vec<Seen> = rx.try_iter().collect();
    assert_eq!(seen.len(), 7);
    let keys: Vec<&str> = seen.iter().map(|s| get(s, "x-api-key").unwrap()).collect();
    assert_eq!(
        keys,
        ["tok-unit-1", "tok-unit-1", "tok-unit-1", "tok-unit-2", "tok-unit-2", "tok-unit-2", "tok-unit-3"]
    );
    assert!(seen.iter().all(|s| get(s, "x-gateway-team") == Some("infra")));
    assert!(seen.iter().all(|s| s.iter().filter(|(k, _)| k == "x-api-key").count() == 1), "replaced, not doubled");
    assert!(seen.iter().all(|s| get(s, "anthropic-version").is_some()));
    // Kept for masking tool output (GRAFT-0145).
    assert!(headers::fetched_values().contains(&"tok-unit-3".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

// SPEC-0001 AC148: a token refused again after the re-run fails the request
// with a clear error, after exactly one re-run; the next request runs the
// helper afresh.
#[test]
fn a_token_refused_twice_fails_after_one_rerun() {
    let dir = scratch("refused");
    let script = counting_helper(&dir);
    let (url, rx) = serve(|_| 403, REPLY);
    let p = Anthropic::new("k", &url, None, false).with_headers_command(helper(
        &[&script, &dir],
        "anthropic",
        Duration::from_secs(3600),
    ));
    let e = p.complete(&req()).unwrap_err();
    assert_eq!((e.kind, e.status), (ErrorKind::Auth, Some(403)));
    assert!(e.message.contains("fetched again and still refused"), "{e}");
    assert!(!e.message.contains("tok-unit"), "{e}");
    assert_eq!((runs(&dir), rx.try_iter().count()), (2, 2));
    let _ = p.complete(&req()).unwrap_err();
    // The refused headers were not kept: a fresh run, then its one re-run.
    assert_eq!(runs(&dir), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

// SPEC-0001 AC148: a streamed request refused before its stream starts is
// repeated once with fresh headers, on the OpenAI-compatible path too.
#[test]
fn streams_and_openai_compatible_requests_refresh_too() {
    let dir = scratch("stream");
    let script = counting_helper(&dir);
    let (url, rx) = serve(expiring(1), SSE);
    let p = Anthropic::new("k", &url, None, false).with_headers_command(helper(
        &[&script, &dir],
        "anthropic",
        Duration::from_secs(3600),
    ));
    let mut text = String::new();
    p.stream(&req(), &mut |t| text.push_str(t)).unwrap();
    p.stream(&req(), &mut |t| text.push_str(t)).unwrap();
    assert_eq!(text, "hellohello", "nothing shown twice");
    assert_eq!((runs(&dir), rx.try_iter().count()), (2, 3));

    // OpenAI-compatible: the helper's `Authorization` is the credential.
    let dir2 = scratch("openai");
    let script2 = dir2.join("h.sh");
    write_script(&script2, "echo 'Authorization: Bearer tok-oa-1'");
    let body = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
    let (url, rx) = serve(|s| if get(s, "authorization") == Some("Bearer tok-oa-1") { 200 } else { 401 }, body);
    let preset = *PRESETS.iter().find(|p| p.id == "openrouter").unwrap();
    let p = OpenAiCompatible::new(preset, &url, None).with_headers_command(helper(
        &[&script2],
        "openrouter",
        Duration::ZERO,
    ));
    p.complete(&req()).unwrap();
    p.complete(&req()).unwrap();
    assert_eq!(rx.try_iter().count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);
}

// SPEC-0001 AC149: with a TTL the helper runs again once the headers are
// older; with 0 it runs for every request.
#[test]
fn the_ttl_bounds_how_long_headers_are_reused() {
    let dir = scratch("ttl");
    let script = counting_helper(&dir);
    let (url, _rx) = serve(|_| 200, REPLY);
    let p = Anthropic::new("k", &url, None, false).with_headers_command(helper(
        &[&script, &dir],
        "anthropic",
        Duration::from_millis(300),
    ));
    p.complete(&req()).unwrap();
    p.complete(&req()).unwrap();
    assert_eq!(runs(&dir), 1);
    std::thread::sleep(Duration::from_millis(400));
    p.complete(&req()).unwrap();
    assert_eq!(runs(&dir), 2);
    let every = Anthropic::new("k", &url, None, false).with_headers_command(helper(
        &[&script, &dir],
        "anthropic",
        Duration::ZERO,
    ));
    every.complete(&req()).unwrap();
    every.complete(&req()).unwrap();
    assert_eq!(runs(&dir), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

// SPEC-0001 AC145, AC146, AC150: a helper that fails, hangs, prints nothing
// or a malformed line fails the request with a clear error that quotes none
// of its output, and no request is sent.
#[test]
fn a_broken_helper_fails_closed_without_sending() {
    let dir = scratch("broken");
    let (url, rx) = serve(|_| 200, REPLY);
    for (name, body, wanted) in [
        ("fails", "echo 'x-api-key: tok-secret-fail'; echo tok-secret-err >&2; exit 3", "failed (exit status: 3)"),
        ("silent", "true", "printed no headers"),
        ("bare", "echo tok-secret-bare", "line 1 without a `Name: value` form"),
        ("ctl", "printf 'x-api-key: tok-secret-\\001\\n'", "control"),
        ("hangs", "echo 'x-api-key: tok-secret-hang'; sleep 30", "did not finish in 0.3 s"),
    ] {
        let script = dir.join(format!("{name}.sh"));
        write_script(&script, body);
        let h = HeadersCommand::new(vec![script.display().to_string()], vec!["anthropic".into()], Duration::ZERO, None)
            .unwrap()
            .with_timeout(Duration::from_millis(300));
        let p = Anthropic::new("k", &url, None, false).with_headers_command(Arc::new(h));
        let started = Instant::now();
        let e = p.complete(&req()).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5), "{name} was not stopped in time");
        assert_eq!(e.kind, ErrorKind::Auth, "{name}: {e}");
        assert!(e.message.contains(wanted), "{name}: {e}");
        assert!(e.message.contains("headers_command"), "{name}: {e}");
        assert!(!e.message.contains("tok-secret"), "{name}: {e}");
        assert!(!format!("{e:?}").contains("tok-secret"), "{name}");
        let mut text = String::new();
        assert!(p.stream(&req(), &mut |t| text.push_str(t)).is_err());
    }
    let e = Anthropic::new("k", &url, None, false)
        .with_headers_command(helper(&[&dir.join("missing")], "anthropic", Duration::ZERO))
        .complete(&req())
        .unwrap_err();
    assert!(e.message.contains("could not start"), "{e}");
    assert_eq!(rx.try_iter().count(), 0, "nothing reached the server");
    let _ = std::fs::remove_dir_all(&dir);
}

// SPEC-0001 AC144: providers the setting does not name never get the
// helper's headers, and naming one lets it start without a key.
#[test]
fn only_the_named_providers_get_the_headers() {
    let dir = scratch("scope");
    let script = counting_helper(&dir);
    let h = helper(&[&script, &dir], "openrouter", Duration::ZERO);
    let options = oxgraft_providers::Options { headers: Some(h), ..Default::default() };
    // `ollama` needs no key and is not named: built without the helper.
    let model = oxgraft_providers::parse_model("ollama/qwen3").unwrap();
    assert!(oxgraft_providers::build(&model, &options).is_ok());
    // `openrouter` is named: no OPENROUTER_API_KEY needed (none is set in tests).
    if std::env::var_os("OPENROUTER_API_KEY").is_none() {
        let model = oxgraft_providers::parse_model("openrouter/x/y").unwrap();
        assert!(oxgraft_providers::build(&model, &options).is_ok());
        let bare = oxgraft_providers::Options::default();
        assert!(oxgraft_providers::build(&model, &bare).is_err());
    }
    // `anthropic` is not named: it still needs its own key.
    if std::env::var_os("ANTHROPIC_API_KEY").is_none() && std::env::var_os("ANTHROPIC_AUTH_TOKEN").is_none() {
        let model = oxgraft_providers::parse_model("anthropic/claude-x").unwrap();
        assert!(oxgraft_providers::build(&model, &options).is_err());
    }
    assert_eq!(runs(&dir), 0, "building runs nothing");
    let _ = std::fs::remove_dir_all(&dir);
}

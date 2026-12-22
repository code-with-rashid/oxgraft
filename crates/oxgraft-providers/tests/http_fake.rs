//! Exercise the real HTTP paths against a local fake server (SPEC-0001 AC2-AC5).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use oxgraft_providers::anthropic::Anthropic;
use oxgraft_providers::openai::{OpenAiCompatible, PRESETS};
use oxgraft_seams::{Block, CompletionRequest, ErrorKind, Message, Provider, StopReason};
use serde_json::{Value, json};

struct Captured {
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

/// Serve one canned response; return the base URL and a receiver for the captured request.
fn serve_once(status: u16, extra_headers: &str, body: &str) -> (String, mpsc::Receiver<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let body = body.to_string();
    let extra = extra_headers.to_string();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
        let mut headers = Vec::new();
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
                headers.push((k, v));
            }
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).unwrap();
        let req_body: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
        let _ = tx.send(Captured { path, headers, body: req_body });
        let reason = if status == 200 { "OK" } else { "ERR" };
        let resp = format!(
            "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{extra}connection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(resp.as_bytes()).unwrap();
    });
    (format!("http://{addr}"), rx)
}

fn req(model: &str) -> CompletionRequest {
    CompletionRequest {
        model: model.into(),
        system: "be brief".into(),
        messages: vec![Message::user("hi")],
        tools: vec![],
        max_tokens: 100,
        session_id: None,
    }
}

fn header<'a>(c: &'a Captured, name: &str) -> Option<&'a str> {
    c.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

#[test]
fn anthropic_round_trip_over_http() {
    let (url, rx) = serve_once(
        200,
        "",
        r#"{"content":[{"type":"text","text":"hello"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#,
    );
    let p = Anthropic::new("test-key", &url, Some("high".into()), false);
    let c = p.complete(&req("claude-opus-5-5")).unwrap();
    assert_eq!(c.stop, StopReason::EndTurn);
    assert_eq!(c.content, vec![Block::text("hello")]);
    let cap = rx.recv().unwrap();
    assert_eq!(cap.path, "/v1/messages");
    assert_eq!(header(&cap, "x-api-key"), Some("test-key"));
    assert_eq!(header(&cap, "anthropic-version"), Some("2026-10-21"));
    assert_eq!(cap.body["system"], "be brief");
    assert_eq!(cap.body["cache_control"]["type"], "ephemeral");
}

#[test]
fn anthropic_errors_are_classified_with_retry_after() {
    let (url, _rx) = serve_once(
        429,
        "retry-after: 2\r\n",
        r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"}}"#,
    );
    let err = Anthropic::new("k", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient);
    assert_eq!(err.retry_after_ms, Some(2000));
    assert!(err.message.contains("slow down"), "{err}");

    let (url, _rx) = serve_once(401, "", r#"{"type":"error","error":{"message":"invalid x-api-key"}}"#);
    let err = Anthropic::new("bad", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Auth);

    let (url, _rx) = serve_once(500, "x-should-retry: false\r\n", "{}");
    let err = Anthropic::new("k", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::BadRequest, "x-should-retry: false must win");

    let (url, _rx) = serve_once(200, "", "not json");
    let err = Anthropic::new("k", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Protocol);
}

#[test]
fn connection_refused_is_transient() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let err = Anthropic::new("k", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient);
}

#[test]
fn openai_compatible_round_trip_over_http() {
    let (url, rx) = serve_once(
        200,
        "",
        r#"{"choices":[{"message":{"content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"ls","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":2}}"#,
    );
    let preset = *PRESETS.iter().find(|p| p.id == "ollama").unwrap();
    let p = OpenAiCompatible::new(preset, &url, None);
    let c = p.complete(&req("qwen3")).unwrap();
    assert_eq!(c.stop, StopReason::ToolUse);
    assert!(matches!(&c.content[0], Block::ToolUse { name, .. } if name == "ls"));
    let cap = rx.recv().unwrap();
    assert_eq!(cap.path, "/chat/completions");
    assert_eq!(header(&cap, "authorization"), None, "local servers get no auth header");
    assert_eq!(cap.body["messages"][0]["role"], "system");

    let (url, rx) = serve_once(200, "", r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]}"#);
    let preset = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    OpenAiCompatible::new(preset, &url, Some("sk-test".into())).complete(&req("m")).unwrap();
    let cap = rx.recv().unwrap();
    assert_eq!(header(&cap, "authorization"), Some("Bearer sk-test"));
    assert_eq!(cap.body["max_completion_tokens"], 100);
    let _ = json!(null);
}

// SPEC-0001 AC8: streaming over real HTTP yields deltas and the same completion.
#[test]
fn anthropic_streams_over_http() {
    let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"content\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":0}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hel\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"lo\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
    let (url, rx) = serve_once(200, "", sse);
    let p = Anthropic::new("k", &url, None, false);
    let mut deltas = Vec::new();
    let c = p.stream(&req("claude-opus-5-5"), &mut |t| deltas.push(t.to_string())).unwrap();
    assert_eq!(deltas, vec!["hel", "lo"]);
    assert_eq!(c.content, vec![Block::text("hello")]);
    assert_eq!(c.stop, StopReason::EndTurn);
    assert_eq!(rx.recv().unwrap().body["stream"], true);

    // A stream cut off before message_stop is transient (retried by core).
    let (url, _rx) = serve_once(200, "", &sse[..sse.find("event: message_delta").unwrap()]);
    let err = Anthropic::new("k", &url, None, false).stream(&req("m"), &mut |_| {}).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient);

    // SPEC-0001 AC128 (review fix, iteration 555): cut in the middle of a
    // line, it is transient too, not a protocol error.
    let cut = &sse[..sse.find("content_block\":{").unwrap()];
    let (url, _rx) = serve_once(200, "", cut);
    let err = Anthropic::new("k", &url, None, false).stream(&req("m"), &mut |_| {}).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient, "{err:?}");

    // SPEC-0001 AC129 (review fix, iteration 556): keep-alive events with no
    // data are skipped and the reply completes.
    let pinged = format!(
        "event: ping\n\n{}",
        sse.replace("event: content_block_stop", "event: ping\n\nevent: content_block_stop")
    );
    let (url, _rx) = serve_once(200, "", &pinged);
    let c = Anthropic::new("k", &url, None, false).stream(&req("m"), &mut |_| {}).unwrap();
    assert_eq!(c.content, vec![Block::text("hello")]);
}

#[test]
fn openai_compatible_streams_over_http() {
    let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"b\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n";
    let (url, rx) = serve_once(200, "", sse);
    let preset = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    let p = OpenAiCompatible::new(preset, &url, Some("k".into()));
    let mut text = String::new();
    let c = p.stream(&req("gpt-x"), &mut |t| text.push_str(t)).unwrap();
    assert_eq!(text, "ab");
    assert_eq!(c.content, vec![Block::text("ab")]);
    assert_eq!(c.usage.output_tokens, 2);
    let cap = rx.recv().unwrap();
    assert_eq!(cap.body["stream"], true);
    assert_eq!(cap.body["stream_options"]["include_usage"], true);

    // SPEC-0001 AC128 (review fix, iteration 555): a stream cut mid-line is
    // transient, not "bad stream chunk".
    let (url, _rx) = serve_once(200, "", &sse[..sse.find("\"b\"").unwrap()]);
    let err = OpenAiCompatible::new(preset, &url, Some("k".into())).stream(&req("gpt-x"), &mut |_| {}).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient, "{err:?}");
}

// SPEC-0001 AC134 (review fix, iteration 615): a client error sent as a
// chunk of a started stream is the answer, not a server refusing to
// stream: no plain request follows (the fake serves one request; a second
// would fail to connect and come back transient).
#[test]
fn openai_compatible_stream_error_chunks_are_not_re_sent_plain() {
    let sse = "data: {\"error\":{\"code\":400,\"message\":\"maximum context length is 8192 tokens\"}}\n\n";
    let (url, _rx) = serve_once(200, "", sse);
    let preset = *PRESETS.iter().find(|p| p.id == "openrouter").unwrap();
    let err = OpenAiCompatible::new(preset, &url, Some("k".into())).stream(&req("x/y"), &mut |_| {}).unwrap_err();
    assert_eq!((err.kind, err.status), (ErrorKind::BadRequest, Some(400)), "{err:?}");
    assert!(err.message.contains("maximum context length"), "{}", err.message);
}

// GRAFT-0146: the session id goes out as the preset's cache key, and cached
// prompt tokens come back as part of usage.
#[test]
fn prompt_cache_key_and_cached_tokens_over_http() {
    let body = r#"{"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":64}}}"#;
    let with_id = || CompletionRequest { session_id: Some("sess-1".into()), ..req("m") };
    let preset = |id: &str| *PRESETS.iter().find(|p| p.id == id).unwrap();

    let (url, rx) = serve_once(200, "", body);
    let c = OpenAiCompatible::new(preset("openai"), &url, Some("k".into())).complete(&with_id()).unwrap();
    assert_eq!((c.usage.input_tokens, c.usage.cached_input_tokens), (100, 64));
    let cap = rx.recv().unwrap();
    assert_eq!(cap.body["prompt_cache_key"], "sess-1");
    assert!(cap.body.get("session_id").is_none());

    let (url, rx) = serve_once(200, "", body);
    OpenAiCompatible::new(preset("openrouter"), &url, Some("k".into())).complete(&with_id()).unwrap();
    let cap = rx.recv().unwrap();
    assert_eq!(cap.body["session_id"], "sess-1");
    assert!(cap.body.get("prompt_cache_key").is_none());

    // Other presets never get fields their servers may reject.
    for id in ["ollama", "deepseek"] {
        let (url, rx) = serve_once(200, "", body);
        OpenAiCompatible::new(preset(id), &url, Some("k".into())).complete(&with_id()).unwrap();
        let cap = rx.recv().unwrap();
        assert!(cap.body.get("session_id").is_none() && cap.body.get("prompt_cache_key").is_none(), "{id}");
    }

    // Anthropic: cache reads stay inside input_tokens and are also reported on their own.
    let (url, _rx) = serve_once(
        200,
        "",
        r#"{"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":10,"cache_creation_input_tokens":20,"cache_read_input_tokens":70,"output_tokens":3}}"#,
    );
    let c = Anthropic::new("k", &url, None, false).complete(&with_id()).unwrap();
    assert_eq!((c.usage.input_tokens, c.usage.cached_input_tokens), (100, 70));
}

// SPEC-0001 AC41 (GRAFT-0177): images reach the server in each API's shape.
#[test]
fn images_go_out_in_each_api_shape_over_http() {
    let with_image = || CompletionRequest {
        messages: vec![Message {
            role: oxgraft_seams::Role::User,
            content: vec![Block::Image { media_type: "image/gif".into(), data: "R0lGODlh".into() }, Block::text("hi")],
        }],
        ..req("m")
    };
    let (url, rx) = serve_once(
        200,
        "",
        r#"{"content":[{"type":"text","text":"a gif"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#,
    );
    Anthropic::new("k", &url, None, false).complete(&with_image()).unwrap();
    let content = rx.recv().unwrap().body["messages"][0]["content"].clone();
    assert_eq!(
        content[0],
        json!({"type": "image", "source": {"type": "base64", "media_type": "image/gif", "data": "R0lGODlh"}})
    );
    assert_eq!(content[1], json!({"type": "text", "text": "hi"}));

    let (url, rx) = serve_once(200, "", r#"{"choices":[{"message":{"content":"a gif"},"finish_reason":"stop"}]}"#);
    let preset = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    OpenAiCompatible::new(preset, &url, Some("k".into())).complete(&with_image()).unwrap();
    let user = rx.recv().unwrap().body["messages"][1].clone();
    assert_eq!(user["role"], "user");
    assert_eq!(
        user["content"],
        json!([
            {"type": "image_url", "image_url": {"url": "data:image/gif;base64,R0lGODlh"}},
            {"type": "text", "text": "hi"}
        ])
    );
}

// GRAFT-0156: an OpenAI quota error is not retried; an HTTP-date Retry-After is read.
#[test]
fn quota_errors_fail_fast_and_http_date_retry_after_is_read() {
    let (url, _rx) = serve_once(
        429,
        "",
        r#"{"error":{"message":"You exceeded your current quota, please check your plan and billing details.","type":"insufficient_quota","code":"insufficient_quota"}}"#,
    );
    let preset = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    let err = OpenAiCompatible::new(preset, &url, Some("k".into())).complete(&req("gpt-x")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::BadRequest, "{err}");
    assert!(err.message.contains("out of quota or credit, not retried"), "{err}");

    let (url, _rx) =
        serve_once(429, "retry-after: Fri, 01 Jan 2100 00:00:00 GMT\r\n", r#"{"error":{"message":"slow down"}}"#);
    let err = OpenAiCompatible::new(preset, &url, Some("k".into())).complete(&req("gpt-x")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient);
    assert!(err.retry_after_ms.is_some_and(|ms| ms > 3_600_000), "{:?}", err.retry_after_ms);
}

// C3 review fix (iteration 235): Gemini's per-minute 429 ("exceeded your
// current quota … billing details", with a RetryInfo delay) stays a retried
// rate limit, and the delay from the body is used.
#[test]
fn gemini_rate_limits_are_retried_with_the_body_delay() {
    let body = r#"[{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"36s"}]}}]"#;
    let (url, _rx) = serve_once(429, "", body);
    let preset = *PRESETS.iter().find(|p| p.id == "gemini").unwrap();
    let err = OpenAiCompatible::new(preset, &url, Some("k".into())).complete(&req("gemini-x")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Transient, "{err}");
    assert_eq!(err.retry_after_ms, Some(36_000));
}

// SPEC-0001 AC160 (GRAFT-0223): a refused request keeps the `Auth` kind (for
// retries and the fallback chain) and names the provider's own error type;
// a body without one is left as it was.
#[test]
fn refusals_name_the_providers_error_type_over_http() {
    let (url, _rx) = serve_once(
        403,
        "",
        r#"{"type":"error","error":{"type":"permission_error","message":"no access to this model"}}"#,
    );
    let err = Anthropic::new("k", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!((err.kind, err.status), (ErrorKind::Auth, Some(403)));
    assert_eq!(err.message, "HTTP 403: no access to this model (error type: permission_error)");

    let (url, _rx) = serve_once(
        401,
        "",
        r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
    );
    let err = Anthropic::new("bad", &url, None, false).complete(&req("m")).unwrap_err();
    assert_eq!((err.kind, err.status), (ErrorKind::Auth, Some(401)));
    assert!(err.message.ends_with("(error type: authentication_error)"), "{err}");

    // The watch round's reproduction: a region block in plain text, from a
    // provider that sends no key.
    let (url, _rx) = serve_once(403, "", "Access denied: requests from your region are not allowed.");
    let ollama = *PRESETS.iter().find(|p| p.id == "ollama").unwrap();
    let err = OpenAiCompatible::new(ollama, &url, None).complete(&req("test")).unwrap_err();
    assert_eq!((err.kind, err.status), (ErrorKind::Auth, Some(403)));
    assert_eq!(err.to_string(), "ollama: HTTP 403: Access denied: requests from your region are not allowed.");

    let (url, _rx) = serve_once(
        403,
        "",
        r#"{"error":{"code":"unsupported_country_region_territory","message":"Country, region, or territory not supported","type":"request_forbidden"}}"#,
    );
    let openai = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    let err = OpenAiCompatible::new(openai, &url, Some("sk".into())).complete(&req("gpt")).unwrap_err();
    assert!(err.message.ends_with("(error type: unsupported_country_region_territory)"), "{err}");
}

// SPEC-0001 AC163: a redirect is never followed, so the key stays with the
// configured host; the error names the status and the target host only.
#[test]
fn redirects_are_not_followed() {
    for status in [301u16, 302, 307, 308] {
        for streaming in [false, true] {
            let (second, second_rx) = serve_once(200, "", r#"{"content":[],"stop_reason":"end_turn"}"#);
            let second_host = second.trim_start_matches("http://").to_string();
            let location = format!("location: {second}/v1/messages?key=sk-query-secret\r\n");
            let (first, first_rx) = serve_once(status, &location, "");
            let p = Anthropic::new("sk-ant-secret-key", &first, None, false);
            let err = if streaming {
                p.stream(&req("m"), &mut |_| {}).unwrap_err()
            } else {
                p.complete(&req("m")).unwrap_err()
            };
            assert_eq!(header(&first_rx.recv().unwrap(), "x-api-key"), Some("sk-ant-secret-key"));
            assert!(
                second_rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(),
                "{status}: the redirect target received a request"
            );
            assert_eq!(err.status, Some(status));
            assert_eq!(err.kind, ErrorKind::BadRequest, "a redirect is not retried");
            assert!(err.message.contains(&format!("{status} redirect to {second_host}")), "{err}");
            assert!(err.message.contains("set base_url to the final URL"), "{err}");
            assert!(!err.message.contains("sk-"), "{err}");
        }
    }
    // An OpenAI-compatible key in `Authorization` is not sent on either.
    let (second, second_rx) = serve_once(200, "", r#"{"choices":[]}"#);
    let (first, _first_rx) = serve_once(307, &format!("location: {second}/chat/completions\r\n"), "");
    let preset = *PRESETS.iter().find(|p| p.id == "openai").unwrap();
    let err = OpenAiCompatible::new(preset, &first, Some("sk-test".into())).complete(&req("m")).unwrap_err();
    assert_eq!(err.status, Some(307));
    assert!(second_rx.recv_timeout(std::time::Duration::from_millis(300)).is_err());
}

//! Claude on Bedrock (GRAFT-0182) and Vertex AI (GRAFT-0183) against a local
//! fake server: request shape, signing, streaming decode and error mapping.
//! Nothing leaves 127.0.0.1.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use oxgraft_providers::bedrock::Bedrock;
use oxgraft_providers::eventstream::encode;
use oxgraft_providers::sigv4::{self, Credentials};
use oxgraft_providers::vertex::Vertex;
use oxgraft_seams::{Block, CompletionRequest, ErrorKind, Message, Provider, StopReason};
use serde_json::{Value, json};

struct Captured {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Captured {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// Serve one canned response (any bytes); return the base URL and the captured request.
fn serve_once(status: u16, content_type: &str, body: Vec<u8>) -> (String, mpsc::Receiver<Captured>) {
    serve(vec![(status, content_type.to_string(), body)])
}

/// Serve canned responses to successive connections, in order.
fn serve(responses: Vec<(u16, String, Vec<u8>)>) -> (String, mpsc::Receiver<Captured>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, content_type, body) in responses {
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
            let _ = tx.send(Captured { path, headers, body: buf });
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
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

fn creds() -> Credentials {
    Credentials {
        access_key_id: "AKIDEXAMPLE".into(),
        secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
        session_token: Some("FwoGZXIvYXdzEXAMPLETOKEN".into()),
    }
}

const MODEL: &str = "us.anthropic.claude-sonnet-4-5-20250929-v1:0";
const RESPONSE: &str = r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"hello"}],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1}}"#;

/// Recompute the signature from what the server received.
fn assert_signed(cap: &Captured) {
    let date = cap.header("x-amz-date").expect("x-amz-date").to_string();
    let mut signed = vec![
        ("content-type".to_string(), cap.header("content-type").unwrap().to_string()),
        ("host".to_string(), cap.header("host").unwrap().to_string()),
        ("x-amz-date".to_string(), date.clone()),
    ];
    if let Some(token) = cap.header("x-amz-security-token") {
        signed.push(("x-amz-security-token".to_string(), token.to_string()));
    }
    let request = sigv4::Request { method: "POST", path: &cap.path, query: "", headers: &signed, payload: &cap.body };
    let (_, _, expected) = sigv4::authorization(&request, &creds(), "us-east-1", "bedrock", &date);
    assert_eq!(cap.header("authorization"), Some(expected.as_str()));
}

// GRAFT-0182, SPEC-0001 AC61/AC62: InvokeModel over HTTP, signed over the exact bytes sent.
#[test]
fn bedrock_invoke_is_signed_and_shaped() {
    let (url, rx) = serve_once(200, "application/json", RESPONSE.as_bytes().to_vec());
    let p = Bedrock::new(creds(), "us-east-1", Some(&url)).unwrap();
    let c = p.complete(&req(MODEL)).unwrap();
    assert_eq!(c.content, vec![Block::text("hello")]);
    let cap = rx.recv().unwrap();
    assert_eq!(cap.path, "/model/us.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke");
    assert_eq!(cap.header("x-amz-security-token"), Some("FwoGZXIvYXdzEXAMPLETOKEN"));
    assert_eq!(cap.header("accept"), Some("application/json"));
    assert_signed(&cap);
    let body = cap.json();
    assert_eq!(body["anthropic_version"], "bedrock-2023-05-31");
    assert!(body.get("model").is_none());
    assert_eq!(body["system"][0]["text"], "be brief");
}

// GRAFT-0182, SPEC-0001 AC63: InvokeModelWithResponseStream decodes event-stream chunks.
#[test]
fn bedrock_stream_decodes_event_stream_chunks() {
    let mut bytes = Vec::new();
    for e in [
        json!({"type":"message_start","message":{"content":[],"usage":{"input_tokens":3,"output_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hel"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ] {
        let payload = json!({"bytes": oxgraft_seams::model::base64(e.to_string().as_bytes())});
        bytes.extend(encode(&[(":event-type", "chunk"), (":message-type", "event")], payload.to_string().as_bytes()));
    }
    let (url, rx) = serve_once(200, "application/vnd.amazon.eventstream", bytes);
    let p = Bedrock::new(creds(), "us-east-1", Some(&url)).unwrap();
    let mut text = String::new();
    let c = p.stream(&req(MODEL), &mut |t| text.push_str(t)).unwrap();
    assert_eq!(text, "hello");
    assert_eq!(c.stop, StopReason::EndTurn);
    assert_eq!(c.usage.output_tokens, 2);
    let cap = rx.recv().unwrap();
    assert_eq!(cap.path, "/model/us.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke-with-response-stream");
    assert_eq!(cap.header("accept"), Some("application/vnd.amazon.eventstream"));
    assert!(cap.json().get("stream").is_none(), "the URL says it streams");
    assert_signed(&cap);
}

// GRAFT-0182, SPEC-0001 AC65: a Bedrock API key goes as a bearer token, unsigned.
#[test]
fn bedrock_api_key_is_a_bearer_token() {
    let (url, rx) = serve_once(200, "application/json", RESPONSE.as_bytes().to_vec());
    Bedrock::with_api_key("ABSKexamplekey", "us-west-2", Some(&url)).unwrap().complete(&req(MODEL)).unwrap();
    let cap = rx.recv().unwrap();
    assert_eq!(cap.header("authorization"), Some("Bearer ABSKexamplekey"));
    assert!(cap.header("x-amz-date").is_none());
}

// GRAFT-0182, SPEC-0001 AC64/AC66: HTTP errors map to the retry kinds; auth
// failures say what to check without echoing the secret.
#[test]
fn bedrock_http_errors_are_classified() {
    for (status, body, kind) in [
        (
            403,
            r#"{"message":"The request signature we calculated does not match the signature you provided."}"#,
            ErrorKind::Auth,
        ),
        (429, r#"{"message":"Too many requests, please wait before trying again."}"#, ErrorKind::Transient),
        (503, r#"{"message":"Bedrock is unable to process your request."}"#, ErrorKind::Transient),
        (400, r#"{"Message":"The model returned the following errors: max_tokens: too large"}"#, ErrorKind::BadRequest),
        (400, r#"{"message":"Too many tokens per day, please wait before trying again."}"#, ErrorKind::BadRequest),
    ] {
        let (url, _rx) = serve_once(status, "application/json", body.as_bytes().to_vec());
        let p = Bedrock::new(creds(), "us-east-1", Some(&url)).unwrap();
        let e = p.complete(&req(MODEL)).unwrap_err();
        assert_eq!(e.kind, kind, "{status}: {}", e.message);
        assert_eq!(e.provider, "bedrock");
        let wanted = serde_json::from_str::<Value>(body).unwrap();
        let wanted = wanted["message"].as_str().or(wanted["Message"].as_str()).unwrap();
        assert!(e.message.contains(wanted), "{}", e.message);
        assert!(!e.message.contains("wJalr") && !e.message.contains("EXAMPLETOKEN"), "{}", e.message);
        if kind == ErrorKind::Auth {
            assert!(e.message.contains("system clock"), "{}", e.message);
        }
    }
    // Errors before a stream starts are classified the same way.
    let (url, _rx) = serve_once(429, "application/json", br#"{"message":"slow down"}"#.to_vec());
    let e = Bedrock::new(creds(), "us-east-1", Some(&url)).unwrap().stream(&req(MODEL), &mut |_| {}).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
}

const VERTEX_MODEL: &str = "claude-sonnet-4-5@20250929";

// GRAFT-0183, SPEC-0001 AC70/AC71: rawPredict over HTTP with a bearer token.
#[test]
fn vertex_raw_predict_is_shaped() {
    let (url, rx) = serve_once(200, "application/json", RESPONSE.as_bytes().to_vec());
    let p = Vertex::new("my-proj", "us-east5", Some(&url), "ya29.token").unwrap();
    let c = p.complete(&req(VERTEX_MODEL)).unwrap();
    assert_eq!(c.content, vec![Block::text("hello")]);
    let cap = rx.recv().unwrap();
    assert_eq!(
        cap.path,
        "/v1/projects/my-proj/locations/us-east5/publishers/anthropic/models/claude-sonnet-4-5@20250929:rawPredict"
    );
    assert_eq!(cap.header("authorization"), Some("Bearer ya29.token"));
    let body = cap.json();
    assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
    assert!(body.get("model").is_none() && body.get("stream").is_none());
}

// GRAFT-0183, SPEC-0001 AC72: streamRawPredict streams server-sent events.
#[test]
fn vertex_stream_reads_server_sent_events() {
    let sse = [
        r#"{"type":"message_start","message":{"content":[],"usage":{"input_tokens":3,"output_tokens":1}}}"#,
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
        r#"{"type":"message_stop"}"#,
    ]
    .iter()
    .map(|d| format!("event: x\ndata: {d}\n\n"))
    .collect::<String>();
    let (url, rx) = serve_once(200, "text/event-stream", sse.into_bytes());
    let p = Vertex::new("my-proj", "global", Some(&url), "ya29.token").unwrap();
    let mut text = String::new();
    let c = p.stream(&req(VERTEX_MODEL), &mut |t| text.push_str(t)).unwrap();
    assert_eq!((text.as_str(), c.stop), ("hi", StopReason::EndTurn));
    let cap = rx.recv().unwrap();
    assert!(
        cap.path.ends_with("/locations/global/publishers/anthropic/models/claude-sonnet-4-5@20250929:streamRawPredict"),
        "{}",
        cap.path
    );
    assert_eq!(cap.json()["stream"], true);
}

// GRAFT-0183, SPEC-0001 AC74: errors keep the shared mapping, with Google's
// retry delay honoured and hints on auth and not-found.
#[test]
fn vertex_http_errors_are_classified() {
    let quota = r#"{"error":{"code":429,"message":"Quota exceeded for aiplatform.googleapis.com/online_prediction_requests_per_base_model with base model: anthropic-claude-sonnet-4-5.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"7s"}]}}"#;
    let (url, _rx) = serve_once(429, "application/json", quota.as_bytes().to_vec());
    let e = Vertex::new("p", "us-east5", Some(&url), "t").unwrap().complete(&req(VERTEX_MODEL)).unwrap_err();
    assert_eq!((e.kind, e.retry_after_ms), (ErrorKind::Transient, Some(7000)), "{}", e.message);
    assert!(e.message.contains("Quota exceeded"), "{}", e.message);

    let denied = r#"{"error":{"code":403,"message":"Permission 'aiplatform.endpoints.predict' denied","status":"PERMISSION_DENIED"}}"#;
    let (url, _rx) = serve_once(403, "application/json", denied.as_bytes().to_vec());
    let e = Vertex::new("p", "us-east5", Some(&url), "ya29.secret").unwrap().complete(&req(VERTEX_MODEL)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("denied") && e.message.contains("Model Garden"), "{}", e.message);
    assert!(!e.message.contains("ya29.secret"));

    let missing = r#"{"error":{"code":404,"message":"Publisher Model `claude-x` not found.","status":"NOT_FOUND"}}"#;
    let (url, _rx) = serve_once(404, "application/json", missing.as_bytes().to_vec());
    let e =
        Vertex::new("p", "europe-west1", Some(&url), "t").unwrap().stream(&req("claude-x"), &mut |_| {}).unwrap_err();
    assert_eq!(e.kind, ErrorKind::BadRequest);
    assert!(e.message.contains("region `europe-west1`"), "{}", e.message);

    let (url, _rx) = serve_once(503, "application/json", br#"{"error":{"message":"unavailable"}}"#.to_vec());
    let e = Vertex::new("p", "us-east5", Some(&url), "t").unwrap().complete(&req(VERTEX_MODEL)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
}

// GRAFT-0183, SPEC-0001 AC73: after a 401, a fetched token is fetched again
// and the request retried once; a fixed token is not retried.
#[cfg(unix)]
#[test]
fn vertex_refetches_a_rejected_token_once() {
    let expired = r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","status":"UNAUTHENTICATED"}}"#;
    let (url, rx) = serve(vec![
        (401, "application/json".into(), expired.as_bytes().to_vec()),
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
    ]);
    let dir = std::env::temp_dir().join(format!("oxgraft-vertex-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let n = dir.join("n");
    // Prints tok-1 the first time, tok-2 the second.
    let script = format!("echo x >> '{0}'; echo tok-$(wc -l < '{0}' | tr -d ' ')", n.display());
    let p = Vertex::with_token_command(
        "p",
        "us-east5",
        Some(&url),
        "sh",
        &["-c", &script],
        std::time::Duration::from_secs(10),
    )
    .unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    assert_eq!(rx.recv().unwrap().header("authorization"), Some("Bearer tok-1"));
    assert_eq!(rx.recv().unwrap().header("authorization"), Some("Bearer tok-2"));
    let _ = std::fs::remove_dir_all(&dir);

    let (url, _rx) = serve_once(401, "application/json", expired.as_bytes().to_vec());
    let e = Vertex::new("p", "us-east5", Some(&url), "fixed").unwrap().complete(&req(VERTEX_MODEL)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("gcloud auth login"), "{}", e.message);
}

/// An `authorized_user` application-default credentials file in a fresh
/// directory; returns the directory and the file.
fn adc_file(name: &str, refresh_token: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("oxgraft-adc-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("application_default_credentials.json");
    let adc = json!({"type": "authorized_user", "client_id": "123-abc.apps.googleusercontent.com",
        "client_secret": "d-adc+secret/x", "refresh_token": refresh_token, "quota_project_id": "q"});
    std::fs::write(&file, adc.to_string()).unwrap();
    (dir, file)
}

fn form(body: &[u8]) -> Vec<(String, String)> {
    let decode = |s: &str| {
        let mut out = Vec::new();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(if b[i] == b'+' { b' ' } else { b[i] });
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    };
    let text = String::from_utf8(body.to_vec()).unwrap();
    text.split('&').map(|kv| kv.split_once('=').unwrap()).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn token_json(token: &str, expires_in: u64) -> (u16, String, Vec<u8>) {
    let body = json!({"access_token": token, "expires_in": expires_in, "token_type": "Bearer",
        "scope": "https://www.googleapis.com/auth/cloud-platform"});
    (200, "application/json".into(), body.to_string().into_bytes())
}

// GRAFT-0187, SPEC-0001 AC95, AC96: an authorized_user ADC file's refresh
// token is exchanged at the token endpoint (form-encoded), the access token
// is cached and used until it nears expiry, a 401 from Vertex refreshes it
// once, and every secret joins the masked set.
#[test]
fn vertex_refreshes_application_default_credentials() {
    let (dir, file) = adc_file("refresh", "1//adc-refresh-token");
    let (token_url, tokens) = serve(vec![token_json("ya29.adc-1", 3599), token_json("ya29.adc-2", 3599)]);
    let expired = r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","status":"UNAUTHENTICATED"}}"#;
    let (url, calls) = serve(vec![
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
        (401, "application/json".into(), expired.as_bytes().to_vec()),
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
    ]);
    let p = Vertex::with_credentials_file("p", "us-east5", Some(&url), &file, &format!("{token_url}/token")).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    let exchange = tokens.recv().unwrap();
    assert_eq!(exchange.path, "/token");
    assert_eq!(exchange.header("content-type"), Some("application/x-www-form-urlencoded"));
    let fields = form(&exchange.body);
    let field = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    assert_eq!(field("grant_type"), Some("refresh_token"));
    assert_eq!(field("client_id"), Some("123-abc.apps.googleusercontent.com"));
    assert_eq!(field("client_secret"), Some("d-adc+secret/x"), "encoded, not mangled");
    assert_eq!(field("refresh_token"), Some("1//adc-refresh-token"));
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.adc-1"));
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.adc-1"), "cached");
    // The cached token is rejected: refreshed once and retried.
    p.complete(&req(VERTEX_MODEL)).unwrap();
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.adc-1"));
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.adc-2"));
    assert!(tokens.recv().is_ok(), "the second exchange");
    let masked = oxgraft_providers::vertex::fetched_tokens();
    for secret in ["ya29.adc-1", "ya29.adc-2", "1//adc-refresh-token", "d-adc+secret/x"] {
        assert!(masked.contains(&secret.to_string()), "{secret} masked: {masked:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// GRAFT-0187, SPEC-0001 AC95: a token about to expire is not reused; a
// refused refresh is an auth error saying to log in again, without secrets.
#[test]
fn vertex_adc_tokens_expire_and_refusals_are_clear() {
    let (dir, file) = adc_file("expire", "1//adc-expiring-refresh");
    // expires_in 0: due for refresh at once.
    let (token_url, tokens) = serve(vec![token_json("ya29.short-1", 0), token_json("ya29.short-2", 0)]);
    let (url, calls) = serve(vec![
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
    ]);
    let p = Vertex::with_credentials_file("p", "us-east5", Some(&url), &file, &token_url).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.short-1"));
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.short-2"));
    assert!(tokens.recv().is_ok() && tokens.recv().is_ok(), "two exchanges");

    let revoked = r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#;
    let (token_url, _tokens) = serve_once(400, "application/json", revoked.as_bytes().to_vec());
    let p = Vertex::with_credentials_file("p", "us-east5", Some("http://127.0.0.1:9"), &file, &token_url).unwrap();
    let e = p.complete(&req(VERTEX_MODEL)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert!(e.message.contains("invalid_grant"), "{}", e.message);
    assert!(e.message.contains("gcloud auth application-default login"), "{}", e.message);
    assert!(!e.message.contains("1//adc-expiring-refresh") && !e.message.contains("d-adc+secret"), "{}", e.message);

    let (token_url, _tokens) = serve_once(200, "application/json", br#"{"token_type":"Bearer"}"#.to_vec());
    let p = Vertex::with_credentials_file("p", "us-east5", Some("http://127.0.0.1:9"), &file, &token_url).unwrap();
    let e = p.complete(&req(VERTEX_MODEL)).unwrap_err();
    assert!(e.message.contains("did not return an access token"), "{}", e.message);
    let _ = std::fs::remove_dir_all(&dir);
}

// Review fix 354, SPEC-0001 AC99: an `expires_in` too large for the clock
// (u64::MAX) neither panics nor keeps the token forever: the lifetime is
// capped at an hour, so the token is cached and used.
#[test]
fn vertex_adc_huge_expiry_is_capped() {
    let (dir, file) = adc_file("huge", "1//adc-huge-refresh");
    let (token_url, tokens) = serve(vec![token_json("ya29.huge-1", u64::MAX)]);
    let (url, calls) = serve(vec![
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
        (200, "application/json".into(), RESPONSE.as_bytes().to_vec()),
    ]);
    let p = Vertex::with_credentials_file("p", "us-east5", Some(&url), &file, &token_url).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    p.complete(&req(VERTEX_MODEL)).unwrap();
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.huge-1"));
    assert_eq!(calls.recv().unwrap().header("authorization"), Some("Bearer ya29.huge-1"), "cached");
    assert!(tokens.recv().is_ok(), "one exchange");
    let _ = std::fs::remove_dir_all(&dir);
}

//! Minimal blocking JSON-over-HTTP with error classification (SPEC-0001 AC5).

use std::time::Duration;

use oxgraft_seams::{ErrorKind, ProviderError};
use serde_json::Value;

/// A stream with no bytes for this long is treated as dropped (transient).
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
/// A stream that keeps trickling bytes past this is cut off (GRAFT-0137);
/// `OXGRAFT_STREAM_MAX_SECS` overrides it.
const STREAM_MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// Errors for streams that stopped making progress start with this; core
/// retries them only once (GRAFT-0137, after Qwen Code).
pub(crate) const STALLED: &str = "stream stalled";

fn stream_max_lifetime() -> Duration {
    std::env::var("OXGRAFT_STREAM_MAX_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(STREAM_MAX_LIFETIME, Duration::from_secs)
}

pub(crate) fn post_json(
    provider: &str,
    url: &str,
    headers: &[(&str, String)],
    body: &Value,
    timeout: Duration,
) -> Result<Value, ProviderError> {
    post_json_bytes(provider, url, headers, &serialize(body), timeout)
}

/// [`post_json`] with the body already serialized: signed requests (Bedrock,
/// GRAFT-0182) must send exactly the bytes they signed.
pub(crate) fn post_json_bytes(
    provider: &str,
    url: &str,
    headers: &[(&str, String)],
    body: &[u8],
    timeout: Duration,
) -> Result<Value, ProviderError> {
    send(provider, url, headers, body, timeout, false)?
        .into_json::<Value>()
        .map_err(|e| ProviderError::new(provider, ErrorKind::Protocol, format!("response was not valid JSON: {e}")))
}

/// POST and read a `text/event-stream` response, calling `on_event(event, data)` for
/// each server-sent event. A connection that drops mid-stream is a transient error.
pub(crate) fn post_sse(
    provider: &str,
    url: &str,
    headers: &[(&str, String)],
    body: &Value,
    timeout: Duration,
    on_event: &mut dyn FnMut(&str, &str) -> Result<(), ProviderError>,
) -> Result<(), ProviderError> {
    let response = send(provider, url, headers, &serialize(body), timeout, true)?;
    read_sse(provider, std::io::BufReader::new(response.into_reader()), on_event)
}

/// POST `body` and return the response body as a reader with the streaming
/// (idle) timeouts, for binary streams such as AWS event-stream (GRAFT-0182).
/// Errors before the body starts are classified as for every request.
pub(crate) fn post_stream(
    provider: &str,
    url: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<Box<dyn std::io::Read + Send + Sync + 'static>, ProviderError> {
    Ok(send(provider, url, headers, body, Duration::ZERO, true)?.into_reader())
}

fn serialize(body: &Value) -> Vec<u8> {
    serde_json::to_vec(body).unwrap_or_default()
}

/// A read error on a stream, as the provider error core expects: a timeout is
/// a stall (retried once, GRAFT-0137), anything else an interrupted stream.
pub(crate) fn stream_io_error(provider: &str, e: &std::io::Error) -> ProviderError {
    let message = if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
        format!("{STALLED}: no data for {} s", STREAM_IDLE_TIMEOUT.as_secs())
    } else {
        format!("stream interrupted: {e}")
    };
    ProviderError::new(provider, ErrorKind::Transient, message)
}

/// When a stream started now must end (`OXGRAFT_STREAM_MAX_SECS`, GRAFT-0137).
pub(crate) fn stream_deadline() -> std::time::Instant {
    std::time::Instant::now() + stream_max_lifetime()
}

/// The error for a stream still running past its deadline.
pub(crate) fn stream_too_long(provider: &str) -> ProviderError {
    ProviderError::new(
        provider,
        ErrorKind::Transient,
        format!("{STALLED}: still streaming after {} s (OXGRAFT_STREAM_MAX_SECS)", stream_max_lifetime().as_secs()),
    )
}

/// Parse server-sent events from `reader` (one `event:` and `data:` lines per event,
/// blank-line separated; multi-line data joined with `\n`; comments ignored).
/// Events without data are skipped; a stream cut inside a line is a transient
/// error; a last event whose lines are whole but lack the closing blank line
/// is still dispatched.
pub(crate) fn read_sse(
    provider: &str,
    reader: impl std::io::BufRead,
    on_event: &mut dyn FnMut(&str, &str) -> Result<(), ProviderError>,
) -> Result<(), ProviderError> {
    read_sse_until(provider, reader, stream_deadline(), on_event)
}

fn read_sse_until(
    provider: &str,
    reader: impl std::io::BufRead,
    deadline: std::time::Instant,
    on_event: &mut dyn FnMut(&str, &str) -> Result<(), ProviderError>,
) -> Result<(), ProviderError> {
    let mut reader = reader;
    let (mut event, mut data) = (String::new(), String::new());
    let mut raw = Vec::new();
    let mut first = true;
    loop {
        raw.clear();
        let read = read_line(provider, &mut reader, &mut raw, deadline)?;
        if read == 0 {
            break;
        }
        // One byte order mark at the start of the stream is not part of the
        // first line (WHATWG SSE; SPEC-0001 AC136).
        if std::mem::take(&mut first) && raw.starts_with(BOM) {
            raw.drain(..BOM.len());
        }
        // A last line with no newline was cut off mid-line: the connection
        // closed inside an event. That is the same interrupted stream as a
        // cut between events, so it is retried (SPEC-0001 AC128), never
        // passed on as half an event (a protocol error, not retried).
        let Some(complete) = raw.strip_suffix(b"\n") else {
            return Err(ProviderError::new(
                provider,
                ErrorKind::Transient,
                "stream interrupted in the middle of an event",
            ));
        };
        let line = std::str::from_utf8(complete)
            .map_err(|e| stream_io_error(provider, &std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            // An event with no data (a keep-alive `event: ping`) is not
            // dispatched (WHATWG SSE; SPEC-0001 AC129).
            if !data.is_empty() {
                on_event(&event, &data)?;
            }
            event.clear();
            data.clear();
        } else if let Some(v) = line.strip_prefix("event:") {
            event = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(v.strip_prefix(' ').unwrap_or(v));
        }
    }
    if !data.is_empty() {
        on_event(&event, &data)?;
    }
    Ok(())
}

/// The longest server-sent-event line read (SPEC-0001 AC135): no event of
/// a real reply comes near it.
const MAX_SSE_LINE: usize = 16 << 20;

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// Read one line, through its `\n`, into `raw`; 0 at the end of the stream.
/// The stream's deadline is checked for every chunk read, not only once a
/// line is whole, and a line longer than [`MAX_SSE_LINE`] is an error, so a
/// server that trickles bytes with no newline can neither outlive the
/// deadline nor fill memory (SPEC-0001 AC135). Each read still has the idle
/// timeout of the connection.
fn read_line(
    provider: &str,
    reader: &mut impl std::io::BufRead,
    raw: &mut Vec<u8>,
    deadline: std::time::Instant,
) -> Result<usize, ProviderError> {
    loop {
        if std::time::Instant::now() > deadline {
            return Err(stream_too_long(provider));
        }
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(stream_io_error(provider, &e)),
        };
        if buf.is_empty() {
            return Ok(raw.len());
        }
        let (take, whole) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        if raw.len() + take > MAX_SSE_LINE {
            return Err(ProviderError::new(
                provider,
                ErrorKind::Protocol,
                format!(
                    "stream line longer than {} MiB: the server is not sending server-sent events",
                    MAX_SSE_LINE >> 20
                ),
            ));
        }
        raw.extend_from_slice(&buf[..take]);
        reader.consume(take);
        if whole {
            return Ok(raw.len());
        }
    }
}

fn send(
    provider: &str,
    url: &str,
    headers: &[(&str, String)],
    body: &[u8],
    timeout: Duration,
    streaming: bool,
) -> Result<ureq::Response, ProviderError> {
    // Never follow a redirect (SPEC-0001 AC163): ureq strips only
    // `Authorization` on a cross-host hop, so `x-api-key`, `api-key`,
    // `x-goog-api-key`, signed AWS headers and `headers_command` headers
    // would reach whatever host the redirect names.
    let builder = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(30)).redirects(0);
    // A stream may legitimately run longer than `timeout`; what matters is that bytes
    // keep arriving, so streams get an idle (per-read) timeout instead of a total one.
    let agent = if streaming {
        builder.timeout_read(STREAM_IDLE_TIMEOUT).timeout_write(Duration::from_secs(60)).build()
    } else {
        builder.timeout(timeout).build()
    };
    let mut request = agent.post(url);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    if !headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
        request = request.set("content-type", "application/json");
    }
    match request.send_bytes(body) {
        Ok(response) if (300..=399).contains(&response.status()) => Err(redirect_error(provider, &response)),
        Ok(response) => Ok(response),
        Err(ureq::Error::Status(code, response)) => {
            let header_retry_ms = response.header("retry-after").and_then(|v| retry_after_ms(v, now_secs()));
            let should_retry = response.header("x-should-retry").map(|v| v.trim().to_ascii_lowercase());
            let text = response.into_string().unwrap_or_default();
            let retry_after_ms = header_retry_ms.or_else(|| google_retry_delay_ms(&text));
            let mut kind = classify(code);
            // Out of quota or credit: waiting won't help (GRAFT-0156, after Codewhale).
            if kind == ErrorKind::Transient && is_billing_error(provider, &text, retry_after_ms.is_some()) {
                return Err(ProviderError {
                    provider: provider.into(),
                    kind: ErrorKind::BadRequest,
                    status: Some(code),
                    message: format!(
                        "HTTP {code}: out of quota or credit, not retried: {}. Check the plan and billing for this \
                         API key.",
                        error_message(&text)
                    ),
                    retry_after_ms: None,
                });
            }
            match should_retry.as_deref() {
                Some("false") => {
                    if kind == ErrorKind::Transient {
                        kind = ErrorKind::BadRequest;
                    }
                }
                Some("true") => kind = ErrorKind::Transient,
                _ => {}
            }
            Err(ProviderError {
                provider: provider.into(),
                kind,
                status: Some(code),
                message: with_error_type(format!("HTTP {code}: {}", error_message(&text)), code, &text),
                retry_after_ms,
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(ProviderError::new(provider, ErrorKind::Transient, format!("network error calling {url}: {t}")))
        }
    }
}

/// The error for a 3xx answer (SPEC-0001 AC163). It names the status and the
/// host the redirect points to, never the full `Location` (its query may hold
/// a token) and never a header value that was sent.
fn redirect_error(provider: &str, response: &ureq::Response) -> ProviderError {
    let code = response.status();
    let target = match response.header("location").map(location_host) {
        Some(Some(host)) => format!("redirect to {host}"),
        Some(None) => "redirect to another path on the same host".to_string(),
        None => "redirect without a location".to_string(),
    };
    ProviderError {
        provider: provider.into(),
        kind: ErrorKind::BadRequest,
        status: Some(code),
        message: format!(
            "the provider answered {code} {target}; redirects are not followed so credentials stay with the \
             configured host: set base_url to the final URL"
        ),
        retry_after_ms: None,
    }
}

/// The host (and port) of an absolute or scheme-relative `Location`, without
/// user info, path or query; `None` for a relative one (same host).
pub(crate) fn location_host(location: &str) -> Option<String> {
    let location = location.trim();
    let rest = match location.split_once("://") {
        Some((scheme, rest))
            if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) =>
        {
            rest
        }
        _ => location.strip_prefix("//")?,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host: String = host.chars().filter(|c| !c.is_control()).take(255).collect();
    Some(if host.is_empty() { "an empty host".to_string() } else { host })
}

/// A rate-limit response that is really about quota or billing. OpenAI marks it
/// `insufficient_quota`; other providers (DashScope among the compatible ones) use
/// that code for ordinary rate limits, so elsewhere only billing wording counts.
/// A response that says when to retry (`Retry-After`, or Google's `RetryInfo`
/// in the body: `retry_hint`) is a rate limit when only quota wording matches:
/// Gemini's ordinary per-minute 429 says "exceeded your current quota …
/// billing details" (C3 review fix), so for `gemini` those phrases don't count
/// at all. Billing wording ("credit balance is too low") fails fast even with
/// a hint (M5 review fix).
pub(crate) fn is_billing_error(provider: &str, body: &str, retry_hint: bool) -> bool {
    let lower = body.to_ascii_lowercase();
    let code = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        ["/error/code", "/error/type", "/code", "/type"]
            .iter()
            .find_map(|p| v.pointer(p).and_then(Value::as_str).map(str::to_ascii_lowercase))
    });
    if provider == "openai" && code.as_deref() == Some("insufficient_quota") {
        return true;
    }
    // Wording that only means billing: no wait helps, whatever retry hint came
    // with it (M5 review fix: a hint used to switch every check off).
    const BILLING: &[&str] = &[
        "insufficient balance",
        "insufficient credit",
        "credit balance is too low",
        "payment required",
        "out of credits",
    ];
    if BILLING.iter().any(|p| lower.contains(p)) {
        return true;
    }
    // Wording that Gemini also uses for plain rate limits: a retry hint, or
    // the `gemini` provider, makes it a rate limit.
    const QUOTA: &[&str] = &["exceeded your current quota", "check your plan and billing", "billing details"];
    !retry_hint && provider != "gemini" && QUOTA.iter().any(|p| lower.contains(p))
}

/// The retry delay in a Google error body (`google.rpc.RetryInfo`, e.g.
/// `"retryDelay": "36s"`), as milliseconds. The body may be an object or a
/// one-element array; the field is looked for anywhere in it.
pub(crate) fn google_retry_delay_ms(body: &str) -> Option<u64> {
    fn find(v: &Value) -> Option<&str> {
        match v {
            Value::Object(map) => map.get("retryDelay").and_then(Value::as_str).or_else(|| map.values().find_map(find)),
            Value::Array(items) => items.iter().find_map(find),
            _ => None,
        }
    }
    let value = serde_json::from_str::<Value>(body).ok()?;
    let secs: f64 = find(&value)?.trim().strip_suffix('s')?.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then(|| (secs.min(1e9) * 1000.0) as u64)
}

/// Seconds since the Unix epoch.
fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `Retry-After` as milliseconds: delay seconds (`120`, `1.5`) or an HTTP date
/// (`Wed, 21 Oct 2015 07:28:00 GMT`, RFC 9110 IMF-fixdate) relative to `now`.
pub(crate) fn retry_after_ms(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<f64>() {
        return secs.is_finite().then(|| (secs.max(0.0) * 1000.0) as u64);
    }
    let at = http_date_secs(value)?;
    Some(at.saturating_sub(now).saturating_mul(1000))
}

/// Parse an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) to Unix seconds.
fn http_date_secs(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let _weekday = parts.next()?;
    let day: u64 = parts.next()?.parse().ok()?;
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month_name = parts.next()?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|m| *m == month_name)? as u64 + 1;
    let year: u64 = parts.next()?.parse().ok()?;
    let mut hms = parts.next()?.split(':').map(|n| n.parse::<u64>().ok());
    let (h, m, sec) = (hms.next()??, hms.next()??, hms.next()??);
    // RFC 9110 dates have four-digit years; a larger one would overflow below (M5 review fix).
    if parts.next()? != "GMT"
        || !(1..=31).contains(&day)
        || h > 23
        || m > 59
        || sec > 60
        || !(1970..=9999).contains(&year)
    {
        return None;
    }
    // Days from civil date (Howard Hinnant's algorithm), year >= 1970.
    let (y, mo) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = y / 400;
    let yoe = y - era * 400;
    let doy = (153 * mo + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era * 146_097 + doe).checked_sub(719_468)?;
    days.checked_mul(86_400)?.checked_add(h * 3600 + m * 60 + sec)
}

pub(crate) fn classify(status: u16) -> ErrorKind {
    match status {
        401 | 403 => ErrorKind::Auth,
        408 | 409 | 425 | 429 => ErrorKind::Transient,
        500..=599 => ErrorKind::Transient,
        _ => ErrorKind::BadRequest,
    }
}

/// The provider's own name for an error, from its body, most specific
/// first: an OpenAI-style `error.code` (`invalid_api_key`), Google's
/// `error.status` (`PERMISSION_DENIED`), Anthropic's `error.type`
/// (`permission_error`). Numbers and the bare word `error` don't count
/// (GRAFT-0223).
pub(crate) fn error_type(body: &str) -> Option<String> {
    let v = serde_json::from_str::<Value>(body).ok()?;
    ["/error/code", "/error/status", "/error/type", "/code", "/type"].iter().find_map(|p| {
        let s = v.pointer(p)?.as_str()?.trim();
        let plain = !s.is_empty()
            && s.len() <= 64
            && !s.eq_ignore_ascii_case("error")
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        plain.then(|| s.to_string())
    })
}

/// `message` with the provider's error type added for a refused request
/// (HTTP 401 or 403) when the body names one and the message doesn't
/// already, so a refusal can be told apart from a rejected key
/// (GRAFT-0223, SPEC-0001 AC160).
pub(crate) fn with_error_type(message: String, status: u16, body: &str) -> String {
    match error_type(body) {
        Some(kind) if matches!(status, 401 | 403) && !message.contains(&kind) => {
            format!("{message} (error type: {kind})")
        }
        _ => message,
    }
}

/// The most characters of an error body kept in an error message.
const ERROR_MESSAGE_CHARS: usize = 500;

/// Pull a human-readable message out of common error body shapes, cut to
/// [`ERROR_MESSAGE_CHARS`] characters whichever shape it came in: some
/// gateways echo the request in their error text (SPEC-0001 AC138).
pub(crate) fn error_message(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        for ptr in ["/error/message", "/message", "/Message", "/error", "/detail"] {
            if let Some(s) = v.pointer(ptr).and_then(Value::as_str) {
                return cut_message(s);
            }
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "(empty response body)".into();
    }
    cut_message(trimmed)
}

/// `message` cut to [`ERROR_MESSAGE_CHARS`] characters, for error text a
/// server sent (an error body or a stream's error event).
pub(crate) fn cut_message(message: &str) -> String {
    message.chars().take(ERROR_MESSAGE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // SPEC-0001 AC5
    // SPEC-0001 AC163: a redirect names only the target host.
    #[test]
    fn redirect_targets_are_reduced_to_their_host() {
        assert_eq!(location_host("http://127.0.0.1:9/v1?key=sk-secret").as_deref(), Some("127.0.0.1:9"));
        assert_eq!(location_host("https://user:sk-secret@evil.example/x").as_deref(), Some("evil.example"));
        assert_eq!(location_host("//evil.example#frag").as_deref(), Some("evil.example"));
        assert_eq!(location_host("/v1/messages?key=sk-secret"), None);
        assert_eq!(location_host("v1/messages"), None);
    }

    #[test]
    fn classifies_statuses() {
        assert_eq!(classify(429), ErrorKind::Transient);
        assert_eq!(classify(529), ErrorKind::Transient);
        assert_eq!(classify(500), ErrorKind::Transient);
        assert_eq!(classify(401), ErrorKind::Auth);
        assert_eq!(classify(400), ErrorKind::BadRequest);
        assert_eq!(classify(404), ErrorKind::BadRequest);
    }

    // SPEC-0001 AC160 (GRAFT-0223): the provider's own error type, most
    // specific first, only for a refused request.
    #[test]
    fn refusals_carry_the_providers_error_type() {
        let anthropic = r#"{"type":"error","error":{"type":"permission_error","message":"no access"}}"#;
        assert_eq!(error_type(anthropic).as_deref(), Some("permission_error"));
        let openai =
            r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error","code":"invalid_api_key"}}"#;
        assert_eq!(error_type(openai).as_deref(), Some("invalid_api_key"));
        let google = r#"{"error":{"code":403,"message":"denied","status":"PERMISSION_DENIED"}}"#;
        assert_eq!(error_type(google).as_deref(), Some("PERMISSION_DENIED"));
        assert_eq!(error_type(r#"{"type":"error","message":"x"}"#), None);
        assert_eq!(error_type("Access denied: requests from your region are not allowed."), None);
        assert_eq!(error_type(r#"{"error":{"type":"two words"}}"#), None);
        assert_eq!(
            with_error_type("HTTP 403: no access".into(), 403, anthropic),
            "HTTP 403: no access (error type: permission_error)"
        );
        assert_eq!(with_error_type("HTTP 500: no access".into(), 500, anthropic), "HTTP 500: no access");
        let named = "HTTP 401: permission_error: no access".to_string();
        assert_eq!(with_error_type(named.clone(), 401, anthropic), named, "named once");
    }

    // SPEC-0001 AC8
    #[test]
    fn parses_server_sent_events() {
        let text = ": comment\r\nevent: a\r\ndata: {\"x\":1}\r\n\r\ndata: line1\ndata: line2\n\nevent: b\ndata: tail\n";
        let mut seen = Vec::new();
        read_sse("t", text.as_bytes(), &mut |e, d| {
            seen.push((e.to_string(), d.to_string()));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            vec![
                ("a".to_string(), "{\"x\":1}".to_string()),
                (String::new(), "line1\nline2".to_string()),
                ("b".to_string(), "tail".to_string())
            ]
        );
    }

    // SPEC-0001 AC128 (review fix, iteration 555): a stream cut in the middle
    // of a line is an interrupted stream (transient, so retried and moved down
    // a fallback chain), not half an event handed to the parser.
    #[test]
    fn a_stream_cut_mid_line_is_transient() {
        let mut seen = Vec::new();
        let text = "data: {\"a\":1}\n\nevent: b\ndata: {\"type\":\"content_bl";
        let e = read_sse("t", text.as_bytes(), &mut |_, d| {
            seen.push(d.to_string());
            Ok(())
        })
        .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient, "{e:?}");
        assert!(e.retryable() && e.message.contains("interrupted"), "{}", e.message);
        assert_eq!(seen, ["{\"a\":1}"], "the cut event is never dispatched");
    }

    // SPEC-0001 AC129 (review fix, iteration 556): an event with no data (a
    // gateway's `event: ping` keep-alive) is skipped, not parsed.
    #[test]
    fn events_without_data_are_skipped() {
        let text = "event: ping\n\n: keep-alive\n\nevent: ping\ndata:\n\nevent: a\ndata: x\n\n";
        let mut seen = Vec::new();
        read_sse("t", text.as_bytes(), &mut |e, d| {
            seen.push((e.to_string(), d.to_string()));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [("a".to_string(), "x".to_string())]);
    }

    #[test]
    fn extracts_messages_from_known_shapes() {
        assert_eq!(error_message(r#"{"type":"error","error":{"type":"x","message":"bad model"}}"#), "bad model");
        assert_eq!(error_message(r#"{"error":"nope"}"#), "nope");
        assert_eq!(error_message("  "), "(empty response body)");
        assert_eq!(error_message("plain"), "plain");
    }

    // SPEC-0001 AC138 (review fix, iteration 615): a message from a JSON
    // error body is cut to 500 characters, on a character boundary.
    #[test]
    fn json_error_messages_are_cut() {
        let long = "é".repeat(5_000);
        let body = json!({"error": {"message": long}}).to_string();
        let message = error_message(&body);
        assert_eq!(message.chars().count(), 500);
        assert!(message.chars().all(|c| c == 'é'));
        assert_eq!(error_message(&json!({"detail": "x".repeat(600)}).to_string()).len(), 500);
        assert_eq!(error_message(&"y".repeat(600)).len(), 500);
    }

    // GRAFT-0137: an idle read timeout is reported as a stalled stream.
    #[test]
    fn idle_timeouts_are_stalls() {
        struct Stall;
        impl std::io::Read for Stall {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"))
            }
        }
        let e = read_sse("t", std::io::BufReader::new(Stall), &mut |_, _| Ok(())).unwrap_err();
        assert!(e.message.starts_with(STALLED), "{}", e.message);
        assert!(e.retryable());
    }

    // GRAFT-0137: a stream still running past its lifetime is cut off.
    #[test]
    fn streams_past_their_lifetime_are_cut_off() {
        let past = std::time::Instant::now() - Duration::from_secs(1);
        let e = read_sse_until("t", "data: x\n\n".as_bytes(), past, &mut |_, _| Ok(())).unwrap_err();
        assert!(e.message.starts_with(STALLED), "{}", e.message);
    }

    /// Endless bytes with no newline, counting what was read.
    struct Endless(std::rc::Rc<std::cell::Cell<usize>>);
    impl std::io::Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(b'x');
            self.0.set(self.0.get() + buf.len());
            Ok(buf.len())
        }
    }

    // SPEC-0001 AC135 (review fix, iteration 615): the stream's deadline holds
    // inside a line that never ends.
    #[test]
    fn the_deadline_holds_inside_an_endless_line() {
        let read = std::rc::Rc::new(std::cell::Cell::new(0));
        let past = std::time::Instant::now() - Duration::from_secs(1);
        let reader = std::io::BufReader::new(Endless(read.clone()));
        let e = read_sse_until("t", reader, past, &mut |_, _| Ok(())).unwrap_err();
        assert!(e.message.starts_with(STALLED), "{}", e.message);
        assert!(read.get() <= 1 << 20, "read {} bytes before giving up", read.get());
    }

    // SPEC-0001 AC135 (review fix, iteration 615): one line is read up to
    // 16 MiB, then the stream fails with a clear error.
    #[test]
    fn an_overlong_line_is_an_error() {
        let read = std::rc::Rc::new(std::cell::Cell::new(0));
        let future = std::time::Instant::now() + Duration::from_secs(600);
        let reader = std::io::BufReader::new(Endless(read.clone()));
        let e = read_sse_until("t", reader, future, &mut |_, _| Ok(())).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Protocol, "{e:?}");
        assert!(e.message.contains("longer than 16 MiB"), "{}", e.message);
        assert!(read.get() <= MAX_SSE_LINE + (1 << 20), "read {} bytes", read.get());
    }

    // SPEC-0001 AC136 (review fix, iteration 615): a byte order mark at the
    // start of the stream doesn't cost the first event; later ones are data.
    #[test]
    fn a_leading_bom_is_stripped() {
        let text = "\u{feff}data: first\n\ndata: \u{feff}second\n\n";
        let mut seen = Vec::new();
        read_sse("t", text.as_bytes(), &mut |_, d| {
            seen.push(d.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["first", "\u{feff}second"]);
    }

    // GRAFT-0156: Retry-After as seconds or an HTTP date.
    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        assert_eq!(super::retry_after_ms("120", 0), Some(120_000));
        assert_eq!(super::retry_after_ms(" 1.5 ", 0), Some(1_500));
        assert_eq!(super::http_date_secs("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_677), Some(100_000));
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_999), Some(0), "past dates wait 0");
        assert_eq!(super::retry_after_ms("soon", 0), None);
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 1994 25:49:37 GMT", 0), None);
    }

    // M5 review fix (iteration 237): a huge year is rejected instead of
    // overflowing (a debug build panicked; release wrapped to a nonsense wait).
    #[test]
    fn retry_after_with_a_huge_year_is_rejected() {
        assert_eq!(super::http_date_secs("Fri, 31 Dec 9999 23:59:59 GMT"), Some(253_402_300_799));
        assert_eq!(super::http_date_secs("Sun, 06 Nov 10000 08:49:37 GMT"), None);
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 600000000000 08:49:37 GMT", 0), None);
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 18446744073709551615 08:49:37 GMT", 0), None);
        assert_eq!(super::retry_after_ms("Sun, 06 Nov 1969 08:49:37 GMT", 0), None);
    }

    // GRAFT-0156: quota and billing errors are recognised; DashScope-style
    // `insufficient_quota` from other providers is a rate limit.
    #[test]
    fn billing_errors_are_recognised() {
        let quota = r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota"}}"#;
        assert!(super::is_billing_error("openai", quota, false));
        assert!(super::is_billing_error("openai", quota, true), "OpenAI's code fails fast even with a delay");
        assert!(super::is_billing_error("compatible", quota, false), "the wording alone counts");
        let dashscope = r#"{"code":"insufficient_quota","message":"Requests rate limit exceeded"}"#;
        assert!(!super::is_billing_error("compatible", dashscope, false));
        assert!(super::is_billing_error("openai", dashscope, false));
        let rate = r#"{"error":{"message":"Rate limit reached for requests"}}"#;
        assert!(!super::is_billing_error("openai", rate, false));
        assert!(super::is_billing_error("openrouter", "Payment Required: out of credits", false));
    }

    // C3 review fix (iteration 235): Gemini's ordinary per-minute 429 uses
    // quota and billing wording but carries a retry delay; it is retried.
    #[test]
    fn gemini_rate_limits_with_quota_wording_are_retried() {
        let gemini = r#"[{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.QuotaFailure","violations":[]},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"36s"}]}}]"#;
        assert_eq!(super::google_retry_delay_ms(gemini), Some(36_000));
        assert_eq!(super::google_retry_delay_ms(r#"{"error":{"details":[{"retryDelay":"1.5s"}]}}"#), Some(1_500));
        assert_eq!(super::google_retry_delay_ms(r#"{"error":{"details":[{"retryDelay":"soon"}]}}"#), None);
        assert_eq!(super::google_retry_delay_ms("not json"), None);
        assert!(!super::is_billing_error("gemini", gemini, true));
        assert!(!super::is_billing_error("compatible", gemini, true), "a retry delay means a rate limit");
        // Without a delay, the quota wording alone no longer fails a Gemini call fast...
        assert!(!super::is_billing_error("gemini", "You exceeded your current quota. See billing details.", false));
        // ...but real billing wording still does.
        assert!(super::is_billing_error("gemini", "Payment required: insufficient credit", false));
    }

    // SPEC-0001 AC40 (M5 review fix): a retry hint only overrides the quota
    // wording Gemini uses for rate limits; billing wording still fails fast,
    // for every provider, and OpenAI's `insufficient_quota` too.
    #[test]
    fn retry_hints_do_not_hide_billing_errors() {
        let anthropic = r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#;
        assert!(super::is_billing_error("anthropic", anthropic, true));
        assert!(super::is_billing_error("openrouter", "Payment Required: out of credits", true));
        assert!(super::is_billing_error("gemini", "Payment required: insufficient credit", true));
        let quota = r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#;
        assert!(super::is_billing_error("openai", quota, true));
        assert!(!super::is_billing_error("compatible", "You exceeded your current quota", true));
    }
}

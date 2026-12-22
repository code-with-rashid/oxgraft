//! LSP base-protocol framing (GRAFT-0165): each JSON-RPC message is preceded by
//! `Content-Length: N` and a blank line (`\r\n\r\n`). Dependency-light and
//! bounded: a header line over [`MAX_HEADER_LINE`] bytes or a body over
//! [`MAX_BODY`] bytes is an error, so a broken server can't make us allocate
//! without limit.

use std::io::{BufRead, Read, Write};

use serde_json::Value;

/// Largest message body accepted (a big workspace's diagnostics fit easily).
pub const MAX_BODY: usize = 16 * 1024 * 1024;
/// Longest header line accepted, in bytes.
pub const MAX_HEADER_LINE: u64 = 1024;
/// Most header lines in one message.
const MAX_HEADERS: usize = 16;

/// Write one framed message.
pub fn write_message(out: &mut impl Write, msg: &Value) -> std::io::Result<()> {
    let body = msg.to_string();
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

/// Read one framed message. `Ok(None)` at a clean end of input (before any
/// header byte); anything malformed or truncated is an error.
pub fn read_message(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut length: Option<usize> = None;
    let mut headers = 0;
    loop {
        let mut line = Vec::new();
        let n = input.by_ref().take(MAX_HEADER_LINE).read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return if headers == 0 { Ok(None) } else { Err("input ended inside a header".into()) };
        }
        if line.last() != Some(&b'\n') {
            return Err(if n as u64 >= MAX_HEADER_LINE {
                "header line too long".into()
            } else {
                "input ended inside a header".into()
            });
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if headers == 0 {
                // Tolerate stray blank lines between messages.
                continue;
            }
            break;
        }
        headers += 1;
        if headers > MAX_HEADERS {
            return Err("too many header lines".into());
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("malformed header line {line:?}"));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let n: usize = value.trim().parse().map_err(|_| format!("invalid Content-Length {:?}", value.trim()))?;
            if n > MAX_BODY {
                return Err(format!("message of {n} bytes is over the {MAX_BODY}-byte limit"));
            }
            length = Some(n);
        }
        // Other headers (Content-Type) are ignored.
    }
    let length = length.ok_or("message without Content-Length")?;
    let mut body = vec![0; length];
    input.read_exact(&mut body).map_err(|e| format!("truncated message body: {e}"))?;
    serde_json::from_slice(&body).map(Some).map_err(|e| format!("message body is not JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read_all(bytes: &[u8]) -> Vec<Result<Option<Value>, String>> {
        let mut r = std::io::BufReader::new(bytes);
        let mut out = Vec::new();
        loop {
            let m = read_message(&mut r);
            let stop = !matches!(m, Ok(Some(_)));
            out.push(m);
            if stop {
                return out;
            }
        }
    }

    // GRAFT-0165, SPEC-0002 AC40: messages round-trip through Content-Length framing.
    #[test]
    fn messages_round_trip() {
        let mut buf = Vec::new();
        let a = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"text": "héllo\r\n\r\n"}});
        let b = json!({"jsonrpc": "2.0", "method": "initialized", "params": {}});
        write_message(&mut buf, &a).unwrap();
        write_message(&mut buf, &b).unwrap();
        let text = String::from_utf8(buf.clone()).unwrap();
        assert!(text.starts_with(&format!("Content-Length: {}\r\n\r\n{{", a.to_string().len())), "{text}");
        assert_eq!(read_all(&buf), vec![Ok(Some(a)), Ok(Some(b)), Ok(None)]);
    }

    #[test]
    fn headers_are_case_insensitive_and_others_ignored() {
        let body = r#"{"id":2}"#;
        let msg = format!(
            "content-length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(read_all(msg.as_bytes())[0], Ok(Some(json!({"id": 2}))));
        // Bare `\n` line endings are accepted too.
        let msg = format!("Content-Length: {}\n\n{body}", body.len());
        assert_eq!(read_all(msg.as_bytes())[0], Ok(Some(json!({"id": 2}))));
    }

    #[test]
    fn malformed_input_is_an_error() {
        let cases: &[(&[u8], &str)] = &[
            (b"Content-Type: x\r\n\r\n{}", "without Content-Length"),
            (b"Content-Length: abc\r\n\r\n{}", "invalid Content-Length"),
            (b"Content-Length: 10\r\n\r\n{}", "truncated"),
            (b"Content-Length: 2\r\n\r\nxx", "not JSON"),
            (b"Content-Length: 2\r\n", "ended inside a header"),
            (b"Content-Length: 2", "ended inside a header"),
            (b"garbage\r\n\r\n", "malformed header"),
            (b"Content-Length: 99999999999\r\n\r\n", "over the"),
        ];
        for (input, want) in cases {
            let got = read_all(input).pop().unwrap();
            assert!(matches!(&got, Err(e) if e.contains(want)), "{:?}: {got:?}", String::from_utf8_lossy(input));
        }
        let long = format!("X-{}: y\r\n\r\n", "a".repeat(2000));
        assert_eq!(read_all(long.as_bytes()).pop().unwrap(), Err("header line too long".into()));
        let many = "X: y\r\n".repeat(20) + "\r\n";
        assert_eq!(read_all(many.as_bytes()).pop().unwrap(), Err("too many header lines".into()));
    }
}

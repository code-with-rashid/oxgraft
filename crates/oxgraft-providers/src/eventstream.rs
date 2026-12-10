//! A minimal decoder for AWS event-stream framing (`application/vnd.amazon.eventstream`),
//! which Bedrock's `InvokeModelWithResponseStream` answers with (GRAFT-0182).
//!
//! A message is: total length (u32, big endian), headers length (u32), a
//! CRC-32 of those 8 bytes, the headers, the payload, and a CRC-32 of
//! everything before it. A header is a 1-byte name length, the name, a 1-byte
//! value type and the value. Both CRCs are checked; a bad one is a protocol
//! error, never silently skipped.

use std::io::Read;

use crate::crypto::crc32;

/// The largest message accepted (AWS caps event-stream messages at 16 MiB).
const MAX_MESSAGE: usize = 16 * 1024 * 1024;
const PRELUDE: usize = 12;

/// One decoded message. Only string headers are kept (the ones Bedrock
/// sends: `:message-type`, `:event-type`, `:exception-type`, `:content-type`);
/// headers of other types are parsed past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub headers: Vec<(String, String)>,
    pub payload: Vec<u8>,
}

impl Message {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Why a stream could not be decoded.
#[derive(Debug)]
pub enum Error {
    /// Reading failed (timeouts included): the caller decides if that is transient.
    Io(std::io::Error),
    /// The bytes are not a valid event-stream message.
    Invalid(String),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Read the next message; `Ok(None)` at a clean end of stream (between messages).
pub fn read_message<R: Read + ?Sized>(reader: &mut R) -> Result<Option<Message>, Error> {
    let mut prelude = [0u8; PRELUDE];
    let mut got = 0;
    while got < PRELUDE {
        match reader.read(&mut prelude[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(Error::Invalid("stream ended inside a message prelude".into())),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::Io(e)),
        }
    }
    let total = u32::from_be_bytes([prelude[0], prelude[1], prelude[2], prelude[3]]) as usize;
    let headers_len = u32::from_be_bytes([prelude[4], prelude[5], prelude[6], prelude[7]]) as usize;
    let prelude_crc = u32::from_be_bytes([prelude[8], prelude[9], prelude[10], prelude[11]]);
    if crc32(&prelude[..8]) != prelude_crc {
        return Err(Error::Invalid("prelude CRC mismatch".into()));
    }
    if !(PRELUDE + 4..=MAX_MESSAGE).contains(&total) || headers_len > total - PRELUDE - 4 {
        return Err(Error::Invalid(format!("bad message length {total} (headers {headers_len})")));
    }
    let mut rest = vec![0u8; total - PRELUDE];
    reader.read_exact(&mut rest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            Error::Invalid("stream ended inside a message".into())
        } else {
            Error::Io(e)
        }
    })?;
    let (body, crc_bytes) = rest.split_at(rest.len() - 4);
    let message_crc = u32::from_be_bytes([crc_bytes[0], crc_bytes[1], crc_bytes[2], crc_bytes[3]]);
    let mut whole = prelude.to_vec();
    whole.extend_from_slice(body);
    if crc32(&whole) != message_crc {
        return Err(Error::Invalid("message CRC mismatch".into()));
    }
    let (header_bytes, payload) = body.split_at(headers_len);
    Ok(Some(Message { headers: parse_headers(header_bytes)?, payload: payload.to_vec() }))
}

fn parse_headers(mut bytes: &[u8]) -> Result<Vec<(String, String)>, Error> {
    let bad = |what: &str| Error::Invalid(format!("bad header: {what}"));
    let take = |bytes: &mut &[u8], n: usize| -> Result<Vec<u8>, Error> {
        if bytes.len() < n {
            return Err(bad("truncated"));
        }
        let (head, tail) = bytes.split_at(n);
        *bytes = tail;
        Ok(head.to_vec())
    };
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let name_len = take(&mut bytes, 1)?[0] as usize;
        let name = String::from_utf8(take(&mut bytes, name_len)?).map_err(|_| bad("name is not UTF-8"))?;
        let value_type = take(&mut bytes, 1)?[0];
        let fixed = match value_type {
            0 | 1 => Some(0), // bool true / false
            2 => Some(1),     // byte
            3 => Some(2),     // short
            4 => Some(4),     // int
            5 | 8 => Some(8), // long, timestamp
            9 => Some(16),    // uuid
            6 | 7 => None,    // byte array, string: u16 length prefix
            other => return Err(bad(&format!("unknown value type {other}"))),
        };
        match fixed {
            Some(n) => {
                take(&mut bytes, n)?;
            }
            None => {
                let len = take(&mut bytes, 2)?;
                let value = take(&mut bytes, u16::from_be_bytes([len[0], len[1]]) as usize)?;
                if value_type == 7 {
                    out.push((name, String::from_utf8(value).map_err(|_| bad("value is not UTF-8"))?));
                }
            }
        }
    }
    Ok(out)
}

/// Encode a message with string headers (tests and fakes).
pub fn encode(headers: &[(&str, &str)], payload: &[u8]) -> Vec<u8> {
    let mut header_bytes = Vec::new();
    for (name, value) in headers {
        header_bytes.push(name.len() as u8);
        header_bytes.extend_from_slice(name.as_bytes());
        header_bytes.push(7);
        header_bytes.extend_from_slice(&(value.len() as u16).to_be_bytes());
        header_bytes.extend_from_slice(value.as_bytes());
    }
    let total = (PRELUDE + header_bytes.len() + payload.len() + 4) as u32;
    let mut out = total.to_be_bytes().to_vec();
    out.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(&crc32(&out).to_be_bytes());
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(payload);
    out.extend_from_slice(&crc32(&out).to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0182, SPEC-0001 AC63: the empty message from AWS's event-stream
    // test vectors (`encoded/positive/empty_message`).
    #[test]
    fn decodes_the_documented_empty_message() {
        let bytes = [0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x05, 0xc2, 0x48, 0xeb, 0x7d, 0x98, 0xc8, 0xff];
        let m = read_message(&mut &bytes[..]).unwrap().unwrap();
        assert!(m.headers.is_empty() && m.payload.is_empty());
        assert_eq!(encode(&[], b""), bytes);
        assert!(read_message(&mut &[][..]).unwrap().is_none(), "clean end of stream");
    }

    // GRAFT-0182, SPEC-0001 AC63: a Bedrock-shaped chunk round-trips, other
    // header types are skipped, and messages are read one after another.
    #[test]
    fn decodes_headers_and_payloads() {
        let a = encode(&[(":event-type", "chunk"), (":message-type", "event")], br#"{"bytes":"e30="}"#);
        let mut stream = a.clone();
        // A message with a bool, an int and a timestamp header before a string one.
        let mut headers = vec![4u8];
        headers.extend_from_slice(b"flag");
        headers.push(0);
        headers.push(3);
        headers.extend_from_slice(b"num");
        headers.extend_from_slice(&[4, 0, 0, 0, 7]);
        headers.push(2);
        headers.extend_from_slice(b"ts");
        headers.extend_from_slice(&[8, 0, 0, 0, 0, 0, 0, 0, 1]);
        headers.push(1);
        headers.extend_from_slice(b"s");
        headers.extend_from_slice(&[7, 0, 2]);
        headers.extend_from_slice(b"ok");
        let total = (12 + headers.len() + 4) as u32;
        let mut b = total.to_be_bytes().to_vec();
        b.extend_from_slice(&(headers.len() as u32).to_be_bytes());
        b.extend_from_slice(&crc32(&b).to_be_bytes());
        b.extend_from_slice(&headers);
        b.extend_from_slice(&crc32(&b).to_be_bytes());
        stream.extend_from_slice(&b);
        let mut reader = &stream[..];
        let first = read_message(&mut reader).unwrap().unwrap();
        assert_eq!(first.header(":event-type"), Some("chunk"));
        assert_eq!(first.header(":message-type"), Some("event"));
        assert_eq!(first.payload, br#"{"bytes":"e30="}"#);
        let second = read_message(&mut reader).unwrap().unwrap();
        assert_eq!(second.headers, vec![("s".to_string(), "ok".to_string())]);
        assert!(read_message(&mut reader).unwrap().is_none());
    }

    // GRAFT-0182, SPEC-0001 AC63: corrupt or cut-off frames are errors.
    #[test]
    fn rejects_bad_crcs_and_truncation() {
        let good = encode(&[(":event-type", "chunk")], b"payload");
        let mut bad_prelude = good.clone();
        bad_prelude[11] ^= 1;
        assert!(matches!(read_message(&mut &bad_prelude[..]), Err(Error::Invalid(m)) if m.contains("prelude CRC")));
        let mut bad_body = good.clone();
        let at = bad_body.len() - 6;
        bad_body[at] ^= 1;
        assert!(matches!(read_message(&mut &bad_body[..]), Err(Error::Invalid(m)) if m.contains("message CRC")));
        assert!(matches!(read_message(&mut &good[..5]), Err(Error::Invalid(_))));
        assert!(matches!(read_message(&mut &good[..20]), Err(Error::Invalid(_))));
        // A length that claims more than the cap is refused before allocating it.
        let mut huge = (u32::MAX).to_be_bytes().to_vec();
        huge.extend_from_slice(&0u32.to_be_bytes());
        huge.extend_from_slice(&crc32(&huge).to_be_bytes());
        assert!(matches!(read_message(&mut &huge[..]), Err(Error::Invalid(m)) if m.contains("length")));
    }
}

//! Message framing: `Content-Length: N`, a blank line, then N bytes of JSON.

use std::io::{self, BufRead, Read};

use serde_json::Value;

/// Larger than any real answer. Stops a broken length from asking for all the memory.
const MAX_MESSAGE: usize = 256 << 20;
const MAX_HEADER_LINE: u64 = 8 << 10;

/// Reads the next message. `None` is the end of the stream.
///
/// Lines that are not headers are skipped, because some servers (and some login scripts in WSL)
/// print to stdout before they start. A body that is not JSON is skipped too.
pub fn read_message(from: &mut impl BufRead) -> io::Result<Option<Value>> {
    loop {
        let mut length = None;
        loop {
            let mut line = Vec::new();
            if from.by_ref().take(MAX_HEADER_LINE).read_until(b'\n', &mut line)? == 0 {
                return Ok(None);
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                if length.is_some() {
                    break;
                }
                continue;
            }
            // `rfind`, so a header glued to the end of a printed line still counts.
            let lower = line.to_ascii_lowercase();
            if let Some(at) = lower.rfind("content-length:") {
                length = lower[at + "content-length:".len()..].trim().parse::<usize>().ok();
            }
        }
        let length = length.unwrap_or(0);
        if length > MAX_MESSAGE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a message was too large"));
        }
        // `take` grows the buffer as bytes arrive, so a false length costs nothing up front.
        let mut body = Vec::new();
        if from.by_ref().take(length as u64).read_to_end(&mut body)? < length {
            return Ok(None);
        }
        if let Ok(message) = serde_json::from_slice(&body) {
            return Ok(Some(message));
        }
    }
}

pub fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_it_writes_and_steps_over_noise() {
        let mut bytes = b"Welcome to Ubuntu\n\nrunning 1 test\n".to_vec();
        bytes.extend(frame(&json!({"id": 1, "text": "caf\u{e9}"})));
        bytes.extend(b"Content-Length: 3\r\nContent-Type: x\r\n\r\n{no");
        bytes.extend(b"noise, no newline");
        bytes.extend(frame(&json!({"id": 2})));
        let mut from = &bytes[..];
        assert_eq!(read_message(&mut from).unwrap().unwrap()["text"], "caf\u{e9}");
        assert_eq!(read_message(&mut from).unwrap().unwrap()["id"], 2);
        assert!(read_message(&mut from).unwrap().is_none());
    }

    #[test]
    fn a_false_length_is_an_error_or_an_end() {
        assert!(read_message(&mut &b"Content-Length: 99999999999\r\n\r\n{}"[..]).is_err());
        assert!(read_message(&mut &b"Content-Length: 50\r\n\r\n{}"[..]).unwrap().is_none());
        assert!(read_message(&mut &b"Content-Length: -4\r\n\r\n"[..]).unwrap().is_none());
    }
}

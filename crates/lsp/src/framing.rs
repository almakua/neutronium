use std::io::{self, BufRead, Write};

use serde_json::Value;

// writes one message with its Content-Length header
pub fn write_message(out: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(message).map_err(io::Error::other)?;
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(&body)?;
    out.flush()
}

pub fn encode(message: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    // writing to a Vec cannot fail
    let _ = write_message(&mut out, message);
    out
}

// reads one message, `None` at a clean end of stream
pub fn read_message(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok();
        }
    }
    let mut body = vec![0u8; length.unwrap_or(0)];
    input.read_exact(&mut body)?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_two_messages() {
        let mut bytes = encode(&json!({"id": 1, "method": "a"}));
        bytes.extend(encode(&json!({"text": "héllo"})));
        let mut reader = io::Cursor::new(bytes);
        assert_eq!(read_message(&mut reader).unwrap().unwrap()["id"], 1);
        assert_eq!(read_message(&mut reader).unwrap().unwrap()["text"], "héllo");
        assert!(read_message(&mut reader).unwrap().is_none());
    }

    #[test]
    fn ignores_other_headers() {
        let body = br#"{"a":1}"#;
        let mut bytes = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        bytes.extend(body);
        let mut reader = io::Cursor::new(bytes);
        assert_eq!(read_message(&mut reader).unwrap().unwrap()["a"], 1);
    }

    #[test]
    fn truncated_body_is_an_error() {
        let mut reader = io::Cursor::new(b"Content-Length: 50\r\n\r\n{}".to_vec());
        assert!(read_message(&mut reader).is_err());
    }
}

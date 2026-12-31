//! Chrome/Firefox native messaging framing.
//!
//! Wire format: 4-byte little-endian unsigned length followed by that many
//! bytes of UTF-8 JSON. One request frame in, one response frame out. stdout is
//! reserved for protocol frames; diagnostics go through the caller's `log`
//! callback (wired to stderr in `main`).

use std::fmt;
use std::io::{self, Read, Write};

use serde_json::{json, Value};

/// Maximum accepted request frame size. Matches the largest message a browser
/// may send to a native host (Chrome documents 4 MiB host-bound). Frames larger
/// than this are rejected before allocating the payload buffer.
pub const MAX_FRAME_SIZE: usize = 4 * 1024 * 1024;

/// Error code returned for frames that are not a valid JSON object.
pub const ERROR_INVALID_MESSAGE: &str = "invalid_message";

const INTERNAL_ERROR_FRAME: &[u8] = br#"{"id":null,"ok":false,"error":"internal_error"}"#;

/// Outcome of reading a single frame.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadFrame {
    /// A complete payload (length prefix already consumed).
    Frame(Vec<u8>),
    /// Clean end of stream at a frame boundary.
    Eof,
}

/// Why a frame could not be read.
#[derive(Debug)]
pub enum FrameError {
    /// Underlying I/O failure (not a clean EOF).
    Io(io::Error),
    /// Stream ended in the middle of the length prefix or payload.
    Truncated,
    /// Length prefix declared more than the allowed maximum. No payload bytes
    /// were consumed and nothing was allocated for them.
    TooLarge(usize),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::Io(err) => write!(f, "i/o error: {err}"),
            FrameError::Truncated => write!(f, "truncated frame"),
            FrameError::TooLarge(len) => write!(f, "frame of {len} bytes exceeds limit"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Build the standard error response object `{ id, ok: false, error }`.
pub fn error_frame(id: Value, code: &str) -> Value {
    json!({ "id": id, "ok": false, "error": code })
}

/// Read one frame, accepting payloads up to `max_size` bytes.
///
/// Returns `Ok(ReadFrame::Eof)` only when the stream ends cleanly before any
/// byte of a length prefix is seen. A zero-length frame is returned as an empty
/// payload (the caller treats it as invalid JSON). Oversized frames return
/// `FrameError::TooLarge` after consuming only the 4-byte prefix.
pub fn read_frame<R: Read>(reader: &mut R, max_size: usize) -> Result<ReadFrame, FrameError> {
    let prefix = match read_prefix(reader)? {
        Some(prefix) => prefix,
        None => return Ok(ReadFrame::Eof),
    };
    let len = u32::from_le_bytes(prefix) as usize;
    if len > max_size {
        return Err(FrameError::TooLarge(len));
    }
    let mut payload = vec![0u8; len];
    read_exact_frame(reader, &mut payload)?;
    Ok(ReadFrame::Frame(payload))
}

/// Write one frame: 4-byte little-endian length followed by the payload.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame exceeds 4 GiB"))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()
}

fn read_prefix<R: Read>(reader: &mut R) -> Result<Option<[u8; 4]>, FrameError> {
    let mut prefix = [0u8; 4];
    let mut filled = 0;
    while filled < prefix.len() {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) => {
                return if filled == 0 {
                    Ok(None)
                } else {
                    Err(FrameError::Truncated)
                };
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }
    Ok(Some(prefix))
}

fn read_exact_frame<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), FrameError> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FrameError::Io(err)),
        }
    }
    Ok(())
}

/// Run the native messaging loop until EOF, a fatal framing error, or a closed
/// output pipe. Never panics; errors are reported through `log` and terminate
/// the loop gracefully.
///
/// `handler` receives each decoded JSON object (the message from the browser)
/// and returns the JSON response object to send back.
pub fn run_loop<R, W, F, L>(reader: &mut R, writer: &mut W, handler: &mut F, log: &mut L)
where
    R: Read,
    W: Write,
    F: FnMut(&Value) -> Value,
    L: FnMut(&str),
{
    run_loop_with_limit(reader, writer, MAX_FRAME_SIZE, handler, log);
}

/// Same as [`run_loop`] with an explicit frame-size limit (used by tests).
pub fn run_loop_with_limit<R, W, F, L>(
    reader: &mut R,
    writer: &mut W,
    max_frame_size: usize,
    handler: &mut F,
    log: &mut L,
) where
    R: Read,
    W: Write,
    F: FnMut(&Value) -> Value,
    L: FnMut(&str),
{
    loop {
        match read_frame(reader, max_frame_size) {
            Ok(ReadFrame::Eof) => break,
            Ok(ReadFrame::Frame(payload)) => {
                let response = match serde_json::from_slice::<Value>(&payload) {
                    Ok(value) if value.is_object() => handler(&value),
                    Ok(_) => {
                        log("discarding message: payload is not a JSON object");
                        error_frame(Value::Null, ERROR_INVALID_MESSAGE)
                    }
                    Err(_) => {
                        log("discarding message: payload is not valid UTF-8 JSON");
                        error_frame(Value::Null, ERROR_INVALID_MESSAGE)
                    }
                };
                let bytes = serde_json::to_vec(&response)
                    .unwrap_or_else(|_| INTERNAL_ERROR_FRAME.to_vec());
                if let Err(err) = write_frame(writer, &bytes) {
                    if err.kind() != io::ErrorKind::BrokenPipe {
                        log("failed to write response frame; closing");
                    }
                    break;
                }
            }
            Err(FrameError::TooLarge(_)) => {
                // The stream is out of sync (we did not drain the oversized
                // payload), so answer once and stop.
                log("incoming message exceeds maximum frame size; closing");
                if let Ok(bytes) = serde_json::to_vec(&error_frame(Value::Null, ERROR_INVALID_MESSAGE)) {
                    let _ = write_frame(writer, &bytes);
                }
                break;
            }
            Err(FrameError::Truncated) => {
                log("incoming message frame is truncated; closing");
                break;
            }
            Err(FrameError::Io(_)) => {
                log("failed to read incoming message; closing");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn decode_all(bytes: &[u8]) -> Vec<Value> {
        let mut cursor = Cursor::new(bytes);
        let mut out = Vec::new();
        while let ReadFrame::Frame(payload) = read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap() {
            out.push(serde_json::from_slice::<Value>(&payload).unwrap());
        }
        out
    }

    fn frame_bytes(payload: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        write_frame(&mut buf, payload).unwrap();
        buf
    }

    #[test]
    fn write_frame_uses_little_endian_length_prefix() {
        let buf = frame_bytes(b"hello");
        assert_eq!(&buf[..4], &[5, 0, 0, 0]);
        assert_eq!(&buf[4..], b"hello");

        let mut out = Vec::new();
        write_frame(&mut out, br#"{"id":"1","type":"ping","payload":{}}"#).unwrap();
        let len = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        assert_eq!(len, out.len() - 4);
        assert_eq!(len, 37);
    }

    #[test]
    fn read_frame_handles_multiple_frames_in_one_stream() {
        let mut stream = Vec::new();
        stream.extend_from_slice(&frame_bytes(br#"{"id":1,"type":"ping"}"#));
        stream.extend_from_slice(&frame_bytes(br#"{"id":2,"type":"download"}"#));
        stream.extend_from_slice(&frame_bytes(br#"{"id":3,"type":"unknown"}"#));

        let mut cursor = Cursor::new(stream);
        let mut payloads = Vec::new();
        while let ReadFrame::Frame(payload) = read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap() {
            payloads.push(String::from_utf8(payload).unwrap());
        }
        assert_eq!(
            payloads,
            vec![
                r#"{"id":1,"type":"ping"}"#.to_string(),
                r#"{"id":2,"type":"download"}"#.to_string(),
                r#"{"id":3,"type":"unknown"}"#.to_string(),
            ]
        );
    }

    #[test]
    fn read_frame_clean_eof_returns_eof() {
        let mut cursor = Cursor::new(Vec::<u8>::new());
        assert_eq!(read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap(), ReadFrame::Eof);
    }

    #[test]
    fn read_frame_truncated_prefix_is_error_not_panic() {
        for partial in [vec![1u8], vec![5u8, 0], vec![5u8, 0, 0]] {
            let mut cursor = Cursor::new(partial);
            let err = read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap_err();
            assert!(matches!(err, FrameError::Truncated), "unexpected: {err:?}");
        }
    }

    #[test]
    fn read_frame_truncated_payload_is_error_not_panic() {
        let mut data = 10u32.to_le_bytes().to_vec();
        data.extend_from_slice(b"short");
        let mut cursor = Cursor::new(data);
        let err = read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap_err();
        assert!(matches!(err, FrameError::Truncated), "unexpected: {err:?}");
    }

    #[test]
    fn read_frame_zero_length_yields_empty_payload() {
        let mut cursor = Cursor::new(0u32.to_le_bytes().to_vec());
        match read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap() {
            ReadFrame::Frame(p) => assert!(p.is_empty()),
            other => panic!("unexpected: {other:?}"),
        }
        // Stream stays in sync, so a following frame is still readable.
        let mut stream = 0u32.to_le_bytes().to_vec();
        stream.extend_from_slice(&frame_bytes(b"ok"));
        let mut cursor = Cursor::new(stream);
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap(),
            ReadFrame::Frame(Vec::new())
        );
        assert_eq!(
            read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap(),
            ReadFrame::Frame(b"ok".to_vec())
        );
    }

    #[test]
    fn read_frame_accepts_exact_limit_and_rejects_one_byte_over() {
        let exact = vec![b'x'; 64];
        let mut data = 64u32.to_le_bytes().to_vec();
        data.extend_from_slice(&exact);
        let mut cursor = Cursor::new(data);
        assert_eq!(
            read_frame(&mut cursor, 64).unwrap(),
            ReadFrame::Frame(exact)
        );

        // Only the prefix is provided for the oversized frame: if the reader
        // tried to consume the payload it would report Truncated instead.
        let mut cursor = Cursor::new(65u32.to_le_bytes().to_vec());
        let err = read_frame(&mut cursor, 64).unwrap_err();
        match err {
            FrameError::TooLarge(len) => assert_eq!(len, 65),
            other => panic!("unexpected: {other:?}"),
        }
        assert_eq!(cursor.position(), 4, "oversized payload must not be consumed");
    }

    #[test]
    fn read_frame_rejects_max_plus_one_prefix_without_allocating() {
        let mut cursor = Cursor::new(((MAX_FRAME_SIZE + 1) as u32).to_le_bytes().to_vec());
        let err = read_frame(&mut cursor, MAX_FRAME_SIZE).unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(n) if n == MAX_FRAME_SIZE + 1));
    }

    #[test]
    fn read_frame_handles_large_payload_spanning_many_reads() {
        // A reader that yields one byte at a time exercises the read loops.
        struct OneByte<'a>(&'a [u8]);
        impl Read for OneByte<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() || buf.is_empty() {
                    return Ok(0);
                }
                buf[0] = self.0[0];
                self.0 = &self.0[1..];
                Ok(1)
            }
        }
        let payload = vec![b'a'; 70_000];
        let mut wire = (payload.len() as u32).to_le_bytes().to_vec();
        wire.extend_from_slice(&payload);
        let mut reader = OneByte(&wire);
        match read_frame(&mut reader, MAX_FRAME_SIZE).unwrap() {
            ReadFrame::Frame(p) => assert_eq!(p, payload),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn run_loop_responds_to_each_frame_and_preserves_unicode() {
        let mut input = Vec::new();
        let msg1 = br#"{"id":"a1","type":"ping","payload":{}}"#;
        let msg2 = "{\"id\":\"\u{03b1}2\",\"type\":\"download\",\"payload\":{\"filename\":\"\u{03b1}\u{03b2}.zip\"}}".as_bytes();
        let msg3 = br#"{"id":3,"type":"suggest","payload":{}}"#;
        input.extend_from_slice(&frame_bytes(msg1));
        input.extend_from_slice(&frame_bytes(msg2));
        input.extend_from_slice(&frame_bytes(msg3));

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut seen = Vec::new();
        let mut logs = Vec::new();
        {
            let mut handler = |msg: &Value| {
                seen.push(msg.clone());
                json!({ "id": msg.get("id").cloned().unwrap_or(Value::Null), "ok": true, "data": { "type": msg.get("type").cloned().unwrap_or(Value::Null) } })
            };
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut output, &mut handler, &mut log);
        }
        assert!(logs.is_empty(), "unexpected logs: {logs:?}");
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1]["payload"]["filename"], "\u{03b1}\u{03b2}.zip");

        let responses = decode_all(&output);
        assert_eq!(responses.len(), 3);
        assert_eq!(responses[0], json!({"id": "a1", "ok": true, "data": {"type": "ping"}}));
        assert_eq!(responses[1]["id"], "\u{03b1}2");
        assert_eq!(responses[1]["data"]["type"], "download");
        assert_eq!(responses[2], json!({"id": 3, "ok": true, "data": {"type": "suggest"}}));
    }

    #[test]
    fn run_loop_rejects_invalid_json_and_keeps_going() {
        let mut input = Vec::new();
        input.extend_from_slice(&frame_bytes(b"{not json"));
        input.extend_from_slice(&frame_bytes(&[0xff, 0xfe, 0xfd])); // invalid UTF-8
        input.extend_from_slice(&frame_bytes(b"[1,2,3]")); // valid JSON, not an object
        input.extend_from_slice(&frame_bytes(b"")); // zero-length frame
        input.extend_from_slice(&frame_bytes(br#"{"id":"ok","type":"ping","payload":{}}"#));

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut calls = 0;
        let mut logs = Vec::new();
        {
            let mut handler = |msg: &Value| {
                calls += 1;
                json!({ "id": msg.get("id").cloned().unwrap_or(Value::Null), "ok": true, "data": {} })
            };
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut output, &mut handler, &mut log);
        }
        assert_eq!(calls, 1, "only the valid object reaches the handler");
        let responses = decode_all(&output);
        assert_eq!(responses.len(), 5);
        for resp in &responses[..4] {
            assert_eq!(resp, &json!({"id": null, "ok": false, "error": "invalid_message"}));
        }
        assert_eq!(responses[4], json!({"id": "ok", "ok": true, "data": {}}));
        assert_eq!(logs.len(), 4);
        // Log lines must not echo message contents.
        assert!(logs.iter().all(|l| !l.contains("not json")));
    }

    #[test]
    fn run_loop_stops_after_oversized_frame_and_reports_error() {
        let mut input = ((MAX_FRAME_SIZE + 1) as u32).to_le_bytes().to_vec();
        input.extend_from_slice(br#"{"id":"never-read","type":"ping"}"#);

        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut calls = 0;
        let mut logs = Vec::new();
        {
            let mut handler = |_msg: &Value| {
                calls += 1;
                json!({"ok": true})
            };
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut output, &mut handler, &mut log);
        }
        assert_eq!(calls, 0);
        let responses = decode_all(&output);
        assert_eq!(responses, vec![json!({"id": null, "ok": false, "error": "invalid_message"})]);
        assert_eq!(logs.len(), 1);
    }

    #[test]
    fn run_loop_stops_quietly_on_truncated_frame_without_responding() {
        let mut input = 20u32.to_le_bytes().to_vec();
        input.extend_from_slice(b"{\"id\":\"1\"");
        let mut reader = Cursor::new(input);
        let mut output = Vec::new();
        let mut logs = Vec::new();
        {
            let mut handler = |_msg: &Value| json!({"ok": true});
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut output, &mut handler, &mut log);
        }
        assert!(output.is_empty());
        assert_eq!(logs.len(), 1);
    }

    #[test]
    fn run_loop_survives_closed_output_pipe() {
        struct ClosedWriter;
        impl Write for ClosedWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut input = Vec::new();
        input.extend_from_slice(&frame_bytes(br#"{"id":1,"type":"ping"}"#));
        input.extend_from_slice(&frame_bytes(br#"{"id":2,"type":"ping"}"#));
        let mut reader = Cursor::new(input);
        let mut writer = ClosedWriter;
        let mut calls = 0;
        let mut logs = Vec::new();
        {
            let mut handler = |msg: &Value| {
                calls += 1;
                json!({"id": msg.get("id").cloned().unwrap_or(Value::Null), "ok": true})
            };
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut writer, &mut handler, &mut log);
        }
        assert_eq!(calls, 1, "loop stops after the first failed write");
        assert!(logs.is_empty(), "broken pipe exits quietly");
    }

    #[test]
    fn run_loop_handles_io_error_from_reader_without_panicking() {
        struct FailingReader;
        impl Read for FailingReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("boom"))
            }
        }
        let mut reader = FailingReader;
        let mut output = Vec::new();
        let mut logs = Vec::new();
        {
            let mut handler = |_msg: &Value| json!({"ok": true});
            let mut log = |line: &str| logs.push(line.to_string());
            run_loop(&mut reader, &mut output, &mut handler, &mut log);
        }
        assert!(output.is_empty());
        assert_eq!(logs.len(), 1);
    }
}

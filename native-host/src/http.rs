//! Minimal blocking HTTP/1.1 client over `std::net::TcpStream`.
//!
//! The native host only talks plain HTTP to the loopback Goliath bridge, so a
//! small purpose-built client keeps the dependency tree (and binary) tiny.
//! Supported response body framings: `Content-Length`, `Transfer-Encoding:
//! chunked` (with chunk extensions and trailers), close-delimited bodies and
//! interim `1xx` responses. Requests always send `Connection: close`.

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const READ_CHUNK: usize = 16 * 1024;

/// Socket timeouts for one HTTP exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    pub connect: Duration,
    pub read: Duration,
    pub write: Duration,
}

impl Timeouts {
    pub const fn new(connect: Duration, read: Duration, write: Duration) -> Self {
        Self { connect, read, write }
    }
}

impl Default for Timeouts {
    /// 3 s connect, 30 s read/write.
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(3),
            read: Duration::from_secs(30),
            write: Duration::from_secs(30),
        }
    }
}

/// Errors from [`http_request`].
#[derive(Debug)]
pub enum HttpError {
    InvalidPort,
    InvalidRequest(&'static str),
    Connect(io::Error),
    Io(io::Error),
    MalformedResponse(&'static str),
    ResponseTooLarge,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::InvalidPort => write!(f, "invalid port"),
            HttpError::InvalidRequest(why) => write!(f, "invalid request: {why}"),
            HttpError::Connect(err) => write!(f, "connect failed: {err}"),
            HttpError::Io(err) => write!(f, "i/o error: {err}"),
            HttpError::MalformedResponse(why) => write!(f, "malformed response: {why}"),
            HttpError::ResponseTooLarge => write!(f, "response too large"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Parsed HTTP response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Perform one HTTP/1.1 request against `127.0.0.1:{port}`.
///
/// `max_body` bounds the decoded response body; larger responses fail with
/// [`HttpError::ResponseTooLarge`] instead of exhausting memory.
pub fn http_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeouts: Timeouts,
    max_body: usize,
) -> Result<HttpResponse, HttpError> {
    if port == 0 {
        return Err(HttpError::InvalidPort);
    }
    let request = build_request(port, method, path, headers, body)?;
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream = TcpStream::connect_timeout(&addr, timeouts.connect).map_err(HttpError::Connect)?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(timeouts.read)).map_err(HttpError::Io)?;
    stream.set_write_timeout(Some(timeouts.write)).map_err(HttpError::Io)?;
    stream.write_all(&request).map_err(HttpError::Io)?;
    stream.flush().map_err(HttpError::Io)?;
    read_response(&mut stream, max_body)
}

fn build_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<Vec<u8>, HttpError> {
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err(HttpError::InvalidRequest("bad method"));
    }
    if !path.starts_with('/') || path.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(HttpError::InvalidRequest("bad path"));
    }
    let mut out = Vec::with_capacity(256 + body.map_or(0, <[u8]>::len));
    out.extend_from_slice(method.as_bytes());
    out.push(b' ');
    out.extend_from_slice(path.as_bytes());
    out.extend_from_slice(b" HTTP/1.1\r\nHost: 127.0.0.1:");
    out.extend_from_slice(port.to_string().as_bytes());
    out.extend_from_slice(b"\r\nConnection: close\r\n");
    for (name, value) in headers {
        if name.is_empty() || !name.bytes().all(is_token_byte) {
            return Err(HttpError::InvalidRequest("bad header name"));
        }
        if !valid_header_value(value) {
            return Err(HttpError::InvalidRequest("bad header value"));
        }
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if let Some(body) = body {
        out.extend_from_slice(b"Content-Length: ");
        out.extend_from_slice(body.len().to_string().as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    if let Some(body) = body {
        out.extend_from_slice(body);
    }
    Ok(out)
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Header values must not contain CR, LF or other control bytes (prevents
/// header injection through bridge.json tokens).
fn valid_header_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b == b' ' || b == b'\t' || (0x21..=0x7e).contains(&b))
}

struct Head {
    status: u16,
    content_length: Option<usize>,
    chunked: bool,
    body_start: usize,
}

fn read_response(stream: &mut TcpStream, max_body: usize) -> Result<HttpResponse, HttpError> {
    let mut raw: Vec<u8> = Vec::with_capacity(2048);
    let mut tmp = [0u8; READ_CHUNK];
    let mut eof = false;

    // 1. Response head (skipping any interim 1xx responses such as 100 Continue).
    let head = loop {
        if let Some(head) = try_parse_head(&raw)? {
            if (100..200).contains(&head.status) {
                raw.drain(..head.body_start);
                continue;
            }
            break head;
        }
        if eof {
            return Err(HttpError::MalformedResponse("truncated headers"));
        }
        let n = read_more(stream, &mut raw, &mut tmp, MAX_HEADER_BYTES)?;
        if n == 0 {
            eof = true;
        }
    };

    // 2. Chunked transfer coding takes precedence over Content-Length.
    if head.chunked {
        let mut decoded = Vec::new();
        let mut consumed = 0usize;
        // Allow generous room for chunk-size lines / CRLFs on top of the body.
        let raw_cap = head
            .body_start
            .saturating_add(max_body)
            .saturating_add(max_body)
            .saturating_add(MAX_HEADER_BYTES);
        loop {
            let available = &raw[head.body_start + consumed..];
            match decode_chunked(available, &mut decoded, max_body)? {
                ChunkedStep::Complete => {
                    return Ok(HttpResponse {
                        status: head.status,
                        body: decoded,
                    });
                }
                ChunkedStep::Progress(used) => {
                    consumed += used;
                }
                ChunkedStep::NeedMore => {
                    if eof {
                        return Err(HttpError::MalformedResponse("truncated chunked body"));
                    }
                    if read_more(stream, &mut raw, &mut tmp, raw_cap)? == 0 {
                        eof = true;
                    }
                }
            }
        }
    }

    // 3. Content-Length framed body.
    if let Some(len) = head.content_length {
        if len > max_body {
            return Err(HttpError::ResponseTooLarge);
        }
        let need = head.body_start.saturating_add(len);
        while raw.len() < need {
            if eof {
                return Err(HttpError::MalformedResponse("truncated body"));
            }
            if read_more(stream, &mut raw, &mut tmp, need)? == 0 {
                eof = true;
            }
        }
        return Ok(HttpResponse {
            status: head.status,
            body: raw[head.body_start..need].to_vec(),
        });
    }

    // 4. Close-delimited body: read until EOF.
    let cap = head.body_start.saturating_add(max_body).saturating_add(1);
    while !eof {
        if read_more(stream, &mut raw, &mut tmp, cap)? == 0 {
            eof = true;
        }
    }
    let body = raw[head.body_start..].to_vec();
    if body.len() > max_body {
        return Err(HttpError::ResponseTooLarge);
    }
    Ok(HttpResponse {
        status: head.status,
        body,
    })
}

fn read_more(
    stream: &mut TcpStream,
    raw: &mut Vec<u8>,
    tmp: &mut [u8],
    cap: usize,
) -> Result<usize, HttpError> {
    if raw.len() >= cap {
        return Err(HttpError::ResponseTooLarge);
    }
    let want = (cap - raw.len()).min(tmp.len());
    loop {
        match stream.read(&mut tmp[..want]) {
            Ok(n) => {
                raw.extend_from_slice(&tmp[..n]);
                return Ok(n);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(HttpError::Io(err)),
        }
    }
}

fn try_parse_head(raw: &[u8]) -> Result<Option<Head>, HttpError> {
    let Some(pos) = find(raw, b"\r\n\r\n") else {
        if raw.len() > MAX_HEADER_BYTES {
            return Err(HttpError::MalformedResponse("headers too large"));
        }
        return Ok(None);
    };
    if pos > MAX_HEADER_BYTES {
        return Err(HttpError::MalformedResponse("headers too large"));
    }
    let head_text = std::str::from_utf8(&raw[..pos])
        .map_err(|_| HttpError::MalformedResponse("non-utf8 headers"))?;
    let mut lines = head_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or(HttpError::MalformedResponse("missing status line"))?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/") {
        return Err(HttpError::MalformedResponse("bad status line"));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(HttpError::MalformedResponse("bad status code"))?;
    if !(100..=599).contains(&status) {
        return Err(HttpError::MalformedResponse("bad status code"));
    }

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(HttpError::MalformedResponse("bad header line"));
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let parsed: usize = value
                .parse()
                .map_err(|_| HttpError::MalformedResponse("bad content-length"))?;
            match content_length {
                Some(prev) if prev != parsed => {
                    return Err(HttpError::MalformedResponse("conflicting content-length"));
                }
                _ => content_length = Some(parsed),
            }
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.split(',').any(|v| v.trim().eq_ignore_ascii_case("chunked"))
        {
            chunked = true;
        }
    }

    Ok(Some(Head {
        status,
        content_length,
        chunked,
        body_start: pos + 4,
    }))
}

enum ChunkedStep {
    /// A complete chunk was appended; advance the input by this many bytes.
    Progress(usize),
    /// Zero-size chunk (and trailers, if any) consumed; body is complete.
    Complete,
    /// Need more bytes from the socket.
    NeedMore,
}

fn decode_chunked(data: &[u8], out: &mut Vec<u8>, max_body: usize) -> Result<ChunkedStep, HttpError> {
    let Some(line_end) = find(data, b"\r\n") else {
        return Ok(ChunkedStep::NeedMore);
    };
    let size_line = &data[..line_end];
    let size_part = match size_line.iter().position(|&b| b == b';') {
        Some(idx) => &size_line[..idx],
        None => size_line,
    };
    let size_str = std::str::from_utf8(size_part)
        .map_err(|_| HttpError::MalformedResponse("bad chunk size"))?
        .trim();
    if size_str.is_empty() || size_str.len() > 16 || !size_str.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HttpError::MalformedResponse("bad chunk size"));
    }
    let size = usize::from_str_radix(size_str, 16)
        .map_err(|_| HttpError::MalformedResponse("bad chunk size"))?;
    let after_line = line_end + 2;

    if size == 0 {
        let rest = &data[after_line..];
        if rest.starts_with(b"\r\n") {
            return Ok(ChunkedStep::Complete);
        }
        if find(rest, b"\r\n\r\n").is_some() {
            return Ok(ChunkedStep::Complete);
        }
        return Ok(ChunkedStep::NeedMore);
    }

    if out.len().saturating_add(size) > max_body {
        return Err(HttpError::ResponseTooLarge);
    }
    if data.len() < after_line.saturating_add(size).saturating_add(2) {
        return Ok(ChunkedStep::NeedMore);
    }
    if &data[after_line + size..after_line + size + 2] != b"\r\n" {
        return Err(HttpError::MalformedResponse("bad chunk terminator"));
    }
    out.extend_from_slice(&data[after_line..after_line + size]);
    Ok(ChunkedStep::Progress(after_line + size + 2))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use std::time::Instant;

    /// One-shot raw server: accepts a single connection, drains the request,
    /// writes each fragment (with a small delay) and closes.
    fn raw_server(fragments: Vec<Vec<u8>>) -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            for fragment in fragments {
                let _ = stream.write_all(&fragment);
                let _ = stream.flush();
                thread::sleep(Duration::from_millis(5));
            }
        });
        (port, handle)
    }

    fn dead_port() -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        port
    }

    fn fast_timeouts() -> Timeouts {
        Timeouts::new(Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(2))
    }

    #[test]
    fn get_with_content_length() {
        let body = br#"{"ok":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (port, handle) = raw_server(vec![response.into_bytes(), body.to_vec()]);
        let resp = http_request(port, "GET", "/v1/health", &[], None, fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, body);
        handle.join().unwrap();
    }

    #[test]
    fn content_length_response_returns_without_waiting_for_close() {
        // Server keeps the connection open long after the body is complete.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(800));
        });
        let started = Instant::now();
        let resp = http_request(port, "GET", "/", &[], None, fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.body, b"hi");
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "client waited for EOF instead of stopping at Content-Length"
        );
        handle.join().unwrap();
    }

    #[test]
    fn chunked_response_split_across_packets_with_extensions_and_trailers() {
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
            b"5;ext=1\r\nhel".to_vec(),
            b"lo\r\n6\r\n world".to_vec(),
            b"\r\n0\r\nX-Trailer: yes\r\n\r\n".to_vec(),
        ]);
        let resp = http_request(port, "POST", "/v1/bridge", &[], Some(b"{}"), fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"hello world");
        handle.join().unwrap();
    }

    #[test]
    fn chunked_takes_precedence_over_content_length() {
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok\r\n0\r\n\r\n".to_vec(),
        ]);
        let resp = http_request(port, "GET", "/", &[], None, fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.body, b"ok");
        handle.join().unwrap();
    }

    #[test]
    fn close_delimited_body_is_read_until_eof() {
        let (port, handle) = raw_server(vec![
            b"HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\n".to_vec(),
            b"part-one-".to_vec(),
            b"part-two".to_vec(),
        ]);
        let resp = http_request(port, "GET", "/", &[], None, fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"part-one-part-two");
        handle.join().unwrap();
    }

    #[test]
    fn interim_100_continue_is_skipped() {
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 4\r\n\r\ndone".to_vec(),
        ]);
        let resp = http_request(port, "POST", "/x", &[], Some(b"body"), fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.status, 201);
        assert_eq!(resp.body, b"done");
        handle.join().unwrap();
    }

    #[test]
    fn non_200_status_is_returned_with_body() {
        let body = br#"{"ok":false,"error":"unauthorized"}"#;
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (port, handle) = raw_server(vec![response.into_bytes(), body.to_vec()]);
        let resp = http_request(port, "POST", "/v1/bridge", &[], Some(b"{}"), fast_timeouts(), 1024).unwrap();
        assert_eq!(resp.status, 401);
        assert_eq!(resp.body, body);
        handle.join().unwrap();
    }

    #[test]
    fn connection_refused_is_a_connect_error() {
        let port = dead_port();
        let err = http_request(port, "GET", "/v1/health", &[], None, fast_timeouts(), 1024).unwrap_err();
        assert!(matches!(err, HttpError::Connect(_)), "unexpected: {err:?}");
    }

    #[test]
    fn invalid_port_and_header_injection_are_rejected_before_connecting() {
        let err = http_request(0, "GET", "/", &[], None, fast_timeouts(), 1024).unwrap_err();
        assert!(matches!(err, HttpError::InvalidPort));

        let port = dead_port();
        let err = http_request(
            port,
            "GET",
            "/",
            &[("Authorization", "Bearer abc\r\nX-Evil: 1")],
            None,
            fast_timeouts(),
            1024,
        )
        .unwrap_err();
        assert!(matches!(err, HttpError::InvalidRequest(_)), "unexpected: {err:?}");

        let err = http_request(
            port,
            "GET",
            "/",
            &[("Authorization", "Bearer abc\ndef")],
            None,
            fast_timeouts(),
            1024,
        )
        .unwrap_err();
        assert!(matches!(err, HttpError::InvalidRequest(_)));

        let err = http_request(port, "GET", "/bad path", &[], None, fast_timeouts(), 1024).unwrap_err();
        assert!(matches!(err, HttpError::InvalidRequest(_)));
    }

    #[test]
    fn malformed_responses_are_errors_not_panics() {
        for raw in [
            b"NOT-HTTP\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: nope\r\n\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort".to_vec(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".to_vec(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nabXX".to_vec(),
            b"HTTP/1.1 999 Weird\r\n\r\n".to_vec(),
        ] {
            let (port, handle) = raw_server(vec![raw]);
            let result = http_request(port, "GET", "/", &[], None, fast_timeouts(), 1024);
            if let Ok(resp) = &result {
                panic!(
                    "expected error, got status {} body {:?}",
                    resp.status,
                    String::from_utf8_lossy(&resp.body)
                );
            }
            handle.join().unwrap();
        }
    }

    #[test]
    fn oversized_bodies_are_rejected() {
        // Content-Length larger than the cap.
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n".to_vec(),
        ]);
        let err = http_request(port, "GET", "/", &[], None, fast_timeouts(), 10).unwrap_err();
        assert!(matches!(err, HttpError::ResponseTooLarge), "unexpected: {err:?}");
        handle.join().unwrap();

        // Chunked body larger than the cap.
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\nhello world\r\n0\r\n\r\n".to_vec(),
        ]);
        let err = http_request(port, "GET", "/", &[], None, fast_timeouts(), 10).unwrap_err();
        assert!(matches!(err, HttpError::ResponseTooLarge), "unexpected: {err:?}");
        handle.join().unwrap();

        // Close-delimited body larger than the cap.
        let (port, handle) = raw_server(vec![
            b"HTTP/1.1 200 OK\r\n\r\n".to_vec(),
            vec![b'x'; 64],
        ]);
        let err = http_request(port, "GET", "/", &[], None, fast_timeouts(), 10).unwrap_err();
        assert!(matches!(err, HttpError::ResponseTooLarge), "unexpected: {err:?}");
        handle.join().unwrap();
    }

    #[test]
    fn request_bytes_are_well_formed() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = stream.read(&mut tmp).unwrap();
                raw.extend_from_slice(&tmp[..n]);
                if raw.windows(4).any(|w| w == b"\r\n\r\n") && String::from_utf8_lossy(&raw).contains("\"id\":7") {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            raw
        });
        let body = br#"{"id":7}"#;
        let resp = http_request(
            port,
            "POST",
            "/v1/bridge",
            &[("Authorization", "Bearer tok"), ("Content-Type", "application/json")],
            Some(body),
            fast_timeouts(),
            1024,
        )
        .unwrap();
        assert_eq!(resp.status, 200);
        let raw = String::from_utf8(handle.join().unwrap()).unwrap();
        assert!(raw.starts_with(&format!("POST /v1/bridge HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n")));
        assert!(raw.contains("Authorization: Bearer tok\r\n"));
        assert!(raw.contains("Content-Type: application/json\r\n"));
        assert!(raw.contains("Content-Length: 8\r\n"));
        assert!(raw.ends_with("\r\n\r\n{\"id\":7}"));
    }
}

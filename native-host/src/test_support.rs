//! Shared helpers for unit tests: temp directories and a tiny blocking mock
//! HTTP server built on `std::net::TcpListener`.
//!
//! Only compiled under `cfg(test)`.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Create a unique temporary directory for a test.
pub fn temp_dir(tag: &str) -> PathBuf {
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "goliath-native-host-test-{}-{}-{}",
        tag,
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Write a spec-shaped `bridge.json` into `dir`.
pub fn write_bridge_file(dir: &Path, port: u16, token: &str) {
    fs::create_dir_all(dir).expect("create data dir");
    let doc = json!({
        "port": port,
        "token": token,
        "pid": 4242,
        "version": "1.0.0",
        "app": "goliath"
    });
    fs::write(dir.join("bridge.json"), serde_json::to_vec(&doc).unwrap()).expect("write bridge.json");
}

/// One HTTP request captured by [`MockServer`].
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

type Responder = Box<dyn Fn(&RecordedRequest, usize) -> Option<Vec<u8>> + Send>;

/// Sequential mock HTTP server. Each accepted connection carries one request
/// (the client sends `Connection: close`); the responder returns the raw
/// response bytes, or `None` to close the connection without responding.
pub struct MockServer {
    pub port: u16,
    pub requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    pub fn start<F>(responder: F) -> Self
    where
        F: Fn(&RecordedRequest, usize) -> Option<Vec<u8>> + Send + 'static,
    {
        let responder: Responder = Box::new(responder);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind mock server");
        let port = listener.local_addr().expect("mock server addr").port();
        listener.set_nonblocking(true).expect("nonblocking listener");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));

        let thread_shutdown = Arc::clone(&shutdown);
        let thread_requests = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            let mut index = 0usize;
            while !thread_shutdown.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        if let Some(request) = read_request(&mut stream) {
                            let response = responder(&request, index);
                            thread_requests.lock().unwrap().push(request);
                            index += 1;
                            if let Some(bytes) = response {
                                let _ = stream.write_all(&bytes);
                                let _ = stream.flush();
                            }
                        }
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            requests,
            shutdown,
            handle: Some(handle),
        }
    }

    /// Requests whose path equals `path`.
    pub fn requests_to(&self, path: &str) -> Vec<RecordedRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.path == path)
            .cloned()
            .collect()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos;
        }
        if raw.len() > 64 * 1024 {
            return None;
        }
        match stream.read(&mut tmp) {
            Ok(0) => return None,
            Ok(n) => raw.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split_whitespace();
    let method = request_line.next()?.to_string();
    let path = request_line.next()?.to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = raw[head_end + 4..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => return None,
        }
    }
    body.truncate(content_length);
    Some(RecordedRequest {
        method,
        path,
        headers,
        body,
    })
}

/// Build a raw HTTP/1.1 JSON response.
pub fn http_json(status: u16, body: &Value) -> Vec<u8> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let payload = serde_json::to_vec(body).expect("serialize response body");
    let mut out = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    )
    .into_bytes();
    out.extend_from_slice(&payload);
    out
}

/// Echo bridge: `/v1/health` returns healthy, `/v1/bridge` echoes id/type.
pub fn echo_bridge_responder() -> impl Fn(&RecordedRequest, usize) -> Option<Vec<u8>> + Send + 'static
{
    |request, _index| match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/v1/health") => Some(http_json(
            200,
            &json!({"ok": true, "app": "goliath", "version": "1.0.0"}),
        )),
        ("POST", "/v1/bridge") => {
            let body = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
            let id = body.get("id").cloned().unwrap_or(Value::Null);
            let kind = body.get("type").cloned().unwrap_or(Value::Null);
            Some(http_json(
                200,
                &json!({"id": id, "ok": true, "data": {"echoType": kind, "app": "goliath"}}),
            ))
        }
        _ => Some(http_json(404, &json!({"ok": false, "error": "not_found"}))),
    }
}

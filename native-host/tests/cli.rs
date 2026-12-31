//! End-to-end tests of the compiled `goliath-native-host` binary: real
//! stdin/stdout pipes, real environment-based data-dir resolution, and a real
//! loopback TCP mock bridge.

use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn host_binary() -> &'static str {
    env!("CARGO_BIN_EXE_goliath-native-host")
}

fn temp_root(tag: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!(
        "goliath-native-host-cli-{}-{}-{}",
        tag,
        std::process::id(),
        id
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temp root");
    root
}

/// Directory the host will look in, mirroring its platform conventions while
/// redirecting every relevant environment variable into the temp root.
fn data_dir_for(root: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        root.join("home")
            .join("Library")
            .join("Application Support")
            .join("GoliathDownloadManager")
    } else {
        // Windows uses %APPDATA%, Linux uses $XDG_DATA_HOME; both are set to
        // the temp root for the child process.
        root.join("GoliathDownloadManager")
    }
}

fn host_command(root: &Path) -> Command {
    let mut command = Command::new(host_binary());
    command
        .env("APPDATA", root)
        .env("XDG_DATA_HOME", root)
        .env("HOME", root.join("home"))
        .env_remove("GOLIATH_APP_EXE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn frame_json(value: &Value) -> Vec<u8> {
    frame_bytes(serde_json::to_vec(value).unwrap().as_slice())
}

fn frame_bytes(payload: &[u8]) -> Vec<u8> {
    let mut out = (payload.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(payload);
    out
}

fn parse_frames(mut bytes: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    while bytes.len() >= 4 {
        let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert!(bytes.len() >= 4 + len, "truncated output frame");
        let payload = &bytes[4..4 + len];
        out.push(serde_json::from_slice(payload).expect("output frame is JSON"));
        bytes = &bytes[4 + len..];
    }
    assert!(bytes.is_empty(), "trailing bytes after last output frame");
    out
}

#[derive(Debug, Clone)]
struct SeenRequest {
    method: String,
    path: String,
    authorization: Option<String>,
    body: Vec<u8>,
}

struct MockBridge {
    port: u16,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    seen: Arc<Mutex<Vec<SeenRequest>>>,
}

impl MockBridge {
    fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind mock bridge");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let seen: Arc<Mutex<Vec<SeenRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let thread_shutdown = Arc::clone(&shutdown);
        let thread_seen = Arc::clone(&seen);
        let handle = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        if let Some(request) = read_request(&mut stream) {
                            let response = if request.method == "GET" && request.path == "/v1/health" {
                                json_response(&json!({"ok": true, "app": "goliath", "version": "1.0.0"}))
                            } else if request.method == "POST" && request.path == "/v1/bridge" {
                                // Deliberately omit `id` to prove the host forces the request id.
                                let body: Value =
                                    serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                                json_response(&json!({"ok": true, "data": {"echo": body}}))
                            } else {
                                json_response(&json!({"ok": false, "error": "not_found"}))
                            };
                            thread_seen.lock().unwrap().push(request);
                            let _ = stream.write_all(&response);
                            let _ = stream.flush();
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
            shutdown,
            handle: Some(handle),
            seen,
        }
    }

    fn write_bridge_file(&self, data_dir: &Path, token: &str) {
        fs::create_dir_all(data_dir).unwrap();
        let doc = json!({
            "port": self.port,
            "token": token,
            "pid": std::process::id(),
            "version": "1.0.0",
            "app": "goliath"
        });
        fs::write(data_dir.join("bridge.json"), serde_json::to_vec(&doc).unwrap()).unwrap();
    }
}

impl Drop for MockBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn json_response(body: &Value) -> Vec<u8> {
    let payload = serde_json::to_vec(body).unwrap();
    let mut out = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    )
    .into_bytes();
    out.extend_from_slice(&payload);
    out
}

fn read_request(stream: &mut TcpStream) -> Option<SeenRequest> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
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
    let mut content_length = 0usize;
    let mut authorization = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            if name.trim().eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            } else if name.trim().eq_ignore_ascii_case("authorization") {
                authorization = Some(value.to_string());
            }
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
    Some(SeenRequest {
        method,
        path,
        authorization,
        body,
    })
}

#[test]
fn binary_forwards_frames_end_to_end_over_stdio() {
    let root = temp_root("e2e-bridge");
    let data_dir = data_dir_for(&root);
    let bridge = MockBridge::start();
    let token = "cli-secret-token-42";
    bridge.write_bridge_file(&data_dir, token);

    let ping = json!({"id": "p1", "type": "ping", "payload": {}});
    let download = json!({
        "id": "d1",
        "type": "download",
        "payload": {"url": "https://example.com/a.zip", "cookies": "session=CLI_COOKIE_SECRET"}
    });
    let suggest = json!({"id": "s1", "type": "suggest", "payload": {"url": "https://example.com/b.pdf"}});
    let unknown = json!({"id": "u1", "type": "mystery", "payload": {"x": [1, 2, 3]}});
    let ping2 = json!({"id": "p2", "type": "ping", "payload": {}});

    let mut input = Vec::new();
    for message in [&ping, &download, &suggest, &unknown] {
        input.extend_from_slice(&frame_json(message));
    }
    input.extend_from_slice(&frame_bytes(b"{this is not json"));
    input.extend_from_slice(&frame_bytes(&[0xff, 0xfe])); // invalid UTF-8
    input.extend_from_slice(&frame_json(&ping2));

    let mut child = host_command(&root).spawn().expect("spawn native host");
    child.stdin.take().unwrap().write_all(&input).unwrap();
    let output = child.wait_with_output().expect("wait for native host");
    assert!(output.status.success(), "host exited with {:?}: {}", output.status, String::from_utf8_lossy(&output.stderr));

    let responses = parse_frames(&output.stdout);
    assert_eq!(responses.len(), 7, "responses: {responses:?}");
    for (index, message) in [&ping, &download, &suggest, &unknown].iter().enumerate() {
        assert_eq!(responses[index]["id"], message["id"]);
        assert_eq!(responses[index]["ok"], true);
        assert_eq!(responses[index]["data"]["echo"], **message, "message forwarded verbatim");
    }
    assert_eq!(responses[4], json!({"id": null, "ok": false, "error": "invalid_message"}));
    assert_eq!(responses[5], json!({"id": null, "ok": false, "error": "invalid_message"}));
    assert_eq!(responses[6]["id"], "p2");
    assert_eq!(responses[6]["ok"], true);
    assert_eq!(responses[6]["data"]["echo"], ping2);

    let seen = bridge.seen.lock().unwrap().clone();
    let posts: Vec<&SeenRequest> = seen.iter().filter(|r| r.path == "/v1/bridge").collect();
    assert_eq!(posts.len(), 5, "one POST per valid JSON object");
    assert_eq!(
        posts.iter().map(|r| serde_json::from_slice::<Value>(&r.body).unwrap()).collect::<Vec<_>>(),
        vec![ping.clone(), download.clone(), suggest.clone(), unknown.clone(), ping2.clone()]
    );
    for post in &posts {
        assert_eq!(post.method, "POST");
        assert_eq!(post.authorization.as_deref(), Some(format!("Bearer {token}").as_str()));
    }
    assert!(seen.iter().all(|r| r.path != "/v1/health"), "healthy bridge needs no polling");

    // stdout carries only the bridge's responses (the mock echoes the request
    // body, so message payloads legitimately appear there), but the bearer
    // token must never appear on stdout, and stderr must stay free of tokens,
    // cookies and URLs.
    let stdout_text = String::from_utf8_lossy(&output.stdout);
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    assert!(!stdout_text.contains(token), "stdout leaked the bearer token");
    for secret in [token, "CLI_COOKIE_SECRET", "example.com/a.zip"] {
        assert!(!stderr_text.contains(secret), "stderr leaked {secret}");
    }

    drop(bridge);
    fs::remove_dir_all(&root).ok();
}

#[test]
fn binary_returns_app_unavailable_when_bridge_is_missing() {
    let root = temp_root("e2e-missing");
    let mut command = host_command(&root);
    command.env("GOLIATH_APP_EXE", root.join("missing").join("goliath-download-manager.exe"));
    let started = Instant::now();
    let mut child = command.spawn().expect("spawn native host");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&frame_json(&json!({"id": "x1", "type": "ping", "payload": {}})))
        .unwrap();
    let output = child.wait_with_output().expect("wait for native host");
    let elapsed = started.elapsed();

    assert!(output.status.success());
    let responses = parse_frames(&output.stdout);
    assert_eq!(responses, vec![json!({"id": "x1", "ok": false, "error": "app_unavailable"})]);
    assert!(elapsed < Duration::from_secs(5), "missing app should fail fast, took {elapsed:?}");
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    assert!(stderr_text.contains("bridge_file_missing"), "stderr: {stderr_text}");

    fs::remove_dir_all(&root).ok();
}

#[test]
fn binary_exits_cleanly_on_empty_stdin_and_on_truncated_input() {
    // Empty stdin: clean immediate exit, no output.
    let root = temp_root("e2e-empty");
    let mut child = host_command(&root).spawn().expect("spawn native host");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("wait for native host");
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty(), "no diagnostics for a clean EOF: {}", String::from_utf8_lossy(&output.stderr));

    // Truncated payload: clean exit, no response frame, one diagnostic line.
    let mut child = host_command(&root).spawn().expect("spawn native host");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&[20, 0, 0, 0, b'{', b'"'])
        .unwrap();
    let output = child.wait_with_output().expect("wait for native host");
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr_text.lines().count(), 1, "stderr: {stderr_text}");
    assert!(stderr_text.contains("truncated"));

    fs::remove_dir_all(&root).ok();
}

//! Goliath bridge discovery, `bridge.json` parsing and loopback HTTP calls.
//!
//! The desktop app writes `bridge.json` into the shared user data directory:
//! `{ "port": 47123, "token": "<hex>", "pid": 1234, "version": "1.0.0",
//! "app": "goliath" }` and serves `GET /v1/health` (no auth) plus
//! `POST /v1/bridge` (bearer auth).

use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{http_request, HttpError, Timeouts};

/// Shared per-user data directory name (must match the app and installer).
pub const APP_DIR_NAME: &str = "GoliathDownloadManager";
/// Bridge descriptor file inside the data directory.
pub const BRIDGE_FILE_NAME: &str = "bridge.json";
/// Loopback route that accepts extension messages.
pub const BRIDGE_PATH: &str = "/v1/bridge";
/// Unauthenticated health probe.
pub const HEALTH_PATH: &str = "/v1/health";
/// Refuse to read absurdly large bridge files.
pub const MAX_BRIDGE_FILE_BYTES: u64 = 64 * 1024;
/// Upper bound for a bridge response body (download items are tiny).
pub const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_TOKEN_LEN: usize = 4096;

/// Contents of `bridge.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeInfo {
    pub port: u16,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

impl BridgeInfo {
    /// Validate invariants that serde does not cover.
    pub fn validate(&self) -> Result<(), BridgeFileError> {
        if self.port == 0 {
            return Err(BridgeFileError::Invalid);
        }
        if self.token.is_empty()
            || self.token.len() > MAX_TOKEN_LEN
            || !self.token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(BridgeFileError::Invalid);
        }
        Ok(())
    }
}

/// Why a bridge descriptor could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeFileError {
    Missing,
    Invalid,
}

impl fmt::Display for BridgeFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeFileError::Missing => write!(f, "bridge.json not found"),
            BridgeFileError::Invalid => write!(f, "bridge.json is invalid"),
        }
    }
}

impl std::error::Error for BridgeFileError {}

/// Why a single forwarding attempt failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardError {
    BridgeFileMissing,
    BridgeFileInvalid,
    Connect,
    Io,
    HttpStatus(u16),
    Protocol,
    InvalidResponse,
}

impl ForwardError {
    /// Stable, non-sensitive code for stderr diagnostics.
    pub fn code(&self) -> &'static str {
        match self {
            ForwardError::BridgeFileMissing => "bridge_file_missing",
            ForwardError::BridgeFileInvalid => "bridge_file_invalid",
            ForwardError::Connect => "connect_failed",
            ForwardError::Io => "io_error",
            ForwardError::HttpStatus(401) => "unauthorized",
            ForwardError::HttpStatus(_) => "http_error",
            ForwardError::Protocol => "protocol_error",
            ForwardError::InvalidResponse => "invalid_response",
        }
    }
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())
    }
}

impl std::error::Error for ForwardError {}

impl From<BridgeFileError> for ForwardError {
    fn from(err: BridgeFileError) -> Self {
        match err {
            BridgeFileError::Missing => ForwardError::BridgeFileMissing,
            BridgeFileError::Invalid => ForwardError::BridgeFileInvalid,
        }
    }
}

/// Platforms whose data-directory convention we implement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

/// Resolve the Goliath data directory for `platform` using `env` as the
/// environment lookup (injectable for tests).
///
/// - Windows: `%APPDATA%\GoliathDownloadManager` (falls back to
///   `%USERPROFILE%\AppData\Roaming\GoliathDownloadManager`).
/// - macOS: `~/Library/Application Support/GoliathDownloadManager`.
/// - Linux: `$XDG_DATA_HOME/GoliathDownloadManager` when absolute and
///   non-empty, otherwise `~/.local/share/GoliathDownloadManager`.
pub fn resolve_data_dir<F>(platform: Platform, env: F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    let non_empty = |name: &str| env(name).filter(|value| !value.trim().is_empty());
    match platform {
        Platform::Windows => {
            let base = non_empty("APPDATA").or_else(|| {
                non_empty("USERPROFILE").map(|home| {
                    PathBuf::from(home)
                        .join("AppData")
                        .join("Roaming")
                        .to_string_lossy()
                        .into_owned()
                })
            })?;
            Some(PathBuf::from(base).join(APP_DIR_NAME))
        }
        Platform::MacOs => non_empty("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(APP_DIR_NAME)
        }),
        Platform::Linux => {
            // XDG requires an absolute path; relative values must be ignored.
            // Checked as a POSIX path so behavior (and tests) are identical on
            // every build host.
            if let Some(xdg) = non_empty("XDG_DATA_HOME").filter(|dir| dir.starts_with('/')) {
                return Some(PathBuf::from(xdg).join(APP_DIR_NAME));
            }
            non_empty("HOME").map(|home| {
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join(APP_DIR_NAME)
            })
        }
    }
}

/// Data directory for the platform this binary was compiled for.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let platform = Platform::Windows;
    #[cfg(target_os = "macos")]
    let platform = Platform::MacOs;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let platform = Platform::Linux;
    resolve_data_dir(platform, |name| std::env::var(name).ok())
}

/// Path of `bridge.json` inside `data_dir`.
pub fn bridge_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join(BRIDGE_FILE_NAME)
}

/// Parse and validate `bridge.json` text.
pub fn parse_bridge_info(text: &str) -> Result<BridgeInfo, BridgeFileError> {
    let info: BridgeInfo = serde_json::from_str(text).map_err(|_| BridgeFileError::Invalid)?;
    info.validate()?;
    Ok(info)
}

/// Read and validate `bridge.json` from `data_dir`.
pub fn read_bridge_info(data_dir: &Path) -> Result<BridgeInfo, BridgeFileError> {
    let path = bridge_file_path(data_dir);
    let file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(BridgeFileError::Missing),
        Err(_) => return Err(BridgeFileError::Invalid),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BRIDGE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BridgeFileError::Invalid)?;
    if bytes.len() as u64 > MAX_BRIDGE_FILE_BYTES {
        return Err(BridgeFileError::Invalid);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| BridgeFileError::Invalid)?;
    parse_bridge_info(text)
}

/// `GET /v1/health` probe. Healthy means HTTP 200 with JSON `{ "ok": true }`.
pub fn check_health(info: &BridgeInfo, timeouts: Timeouts) -> bool {
    match http_request(info.port, "GET", HEALTH_PATH, &[], None, timeouts, 64 * 1024) {
        Ok(response) if response.status == 200 => serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|value| value.get("ok").and_then(Value::as_bool))
            .unwrap_or(false),
        _ => false,
    }
}

/// Send one message to the bridge, without any launch/retry logic.
///
/// The message object is forwarded verbatim (preserving `id`, `type`,
/// `payload` and any other fields). On success the bridge's JSON response is
/// returned; it is guaranteed to be a JSON object with a boolean `ok` and it
/// still carries whatever `id` the app replied with (callers overwrite it with
/// the request id).
///
/// Tokens and message bodies are never logged or included in errors.
pub fn forward_request(
    data_dir: &Path,
    message: &Value,
    timeouts: Timeouts,
) -> Result<Value, ForwardError> {
    let info = read_bridge_info(data_dir)?;
    let body = serde_json::to_vec(message).map_err(|_| ForwardError::InvalidResponse)?;
    let authorization = format!("Bearer {}", info.token);
    let headers = [
        ("Authorization", authorization.as_str()),
        ("Content-Type", "application/json"),
        ("Accept", "application/json"),
    ];
    let response = http_request(
        info.port,
        "POST",
        BRIDGE_PATH,
        &headers,
        Some(&body),
        timeouts,
        MAX_RESPONSE_BYTES,
    )
    .map_err(|err| match err {
        HttpError::Connect(_) => ForwardError::Connect,
        HttpError::InvalidPort => ForwardError::BridgeFileInvalid,
        HttpError::InvalidRequest(_) => ForwardError::Protocol,
        HttpError::Io(_) => ForwardError::Io,
        HttpError::MalformedResponse(_) => ForwardError::Protocol,
        HttpError::ResponseTooLarge => ForwardError::Protocol,
    })?;
    if response.status != 200 {
        return Err(ForwardError::HttpStatus(response.status));
    }
    validate_bridge_response(
        serde_json::from_slice::<Value>(&response.body).map_err(|_| ForwardError::InvalidResponse)?,
    )
}

fn validate_bridge_response(value: Value) -> Result<Value, ForwardError> {
    match value.as_object() {
        Some(map) if map.get("ok").is_some_and(Value::is_boolean) => Ok(value),
        _ => Err(ForwardError::InvalidResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Timeouts;
    use crate::test_support::{http_json, temp_dir, write_bridge_file, MockServer};
    use serde_json::json;
    use std::collections::HashMap;
    use std::time::Duration;

    fn env_from(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn windows_data_dir_uses_appdata() {
        let dir = resolve_data_dir(
            Platform::Windows,
            env_from(&[("APPDATA", r"C:\Users\Ann\AppData\Roaming"), ("USERPROFILE", r"C:\Users\Ann")]),
        )
        .unwrap();
        assert_eq!(dir, PathBuf::from(r"C:\Users\Ann\AppData\Roaming").join("GoliathDownloadManager"));
    }

    #[test]
    fn windows_data_dir_falls_back_to_userprofile() {
        let dir = resolve_data_dir(Platform::Windows, env_from(&[("USERPROFILE", r"C:\Users\Ann")])).unwrap();
        assert_eq!(
            dir,
            PathBuf::from(r"C:\Users\Ann")
                .join("AppData")
                .join("Roaming")
                .join("GoliathDownloadManager")
        );
        assert!(resolve_data_dir(Platform::Windows, env_from(&[])).is_none());
        // Empty APPDATA is ignored.
        let dir = resolve_data_dir(
            Platform::Windows,
            env_from(&[("APPDATA", "  "), ("USERPROFILE", r"C:\Users\Ann")]),
        )
        .unwrap();
        assert!(dir.ends_with("GoliathDownloadManager"));
    }

    #[test]
    fn macos_data_dir_uses_application_support() {
        let dir = resolve_data_dir(Platform::MacOs, env_from(&[("HOME", "/Users/ann")])).unwrap();
        assert_eq!(
            dir,
            PathBuf::from("/Users/ann")
                .join("Library")
                .join("Application Support")
                .join("GoliathDownloadManager")
        );
        assert!(resolve_data_dir(Platform::MacOs, env_from(&[])).is_none());
    }

    #[test]
    fn linux_data_dir_prefers_absolute_xdg_data_home() {
        let dir = resolve_data_dir(
            Platform::Linux,
            env_from(&[("XDG_DATA_HOME", "/home/ann/.xdg"), ("HOME", "/home/ann")]),
        )
        .unwrap();
        assert_eq!(dir, PathBuf::from("/home/ann/.xdg").join("GoliathDownloadManager"));
    }

    #[test]
    fn linux_data_dir_falls_back_when_xdg_missing_empty_or_relative() {
        let expected = PathBuf::from("/home/ann")
            .join(".local")
            .join("share")
            .join("GoliathDownloadManager");
        for pairs in [
            vec![("HOME", "/home/ann")],
            vec![("XDG_DATA_HOME", ""), ("HOME", "/home/ann")],
            vec![("XDG_DATA_HOME", "relative/path"), ("HOME", "/home/ann")],
        ] {
            assert_eq!(resolve_data_dir(Platform::Linux, env_from(&pairs)).unwrap(), expected);
        }
        assert!(resolve_data_dir(Platform::Linux, env_from(&[("XDG_DATA_HOME", "rel")])).is_none());
    }

    #[test]
    fn host_data_dir_ends_with_app_dir_name() {
        // On a normal machine the current platform resolves a data dir.
        if let Some(dir) = data_dir() {
            assert!(dir.ends_with(APP_DIR_NAME));
        }
    }

    #[test]
    fn parse_bridge_info_accepts_spec_example() {
        let info = parse_bridge_info(
            r#"{"port":47123,"token":"deadbeef","pid":1234,"version":"1.0.0","app":"goliath"}"#,
        )
        .unwrap();
        assert_eq!(info.port, 47123);
        assert_eq!(info.token, "deadbeef");
        assert_eq!(info.pid, Some(1234));
        assert_eq!(info.version.as_deref(), Some("1.0.0"));
        assert_eq!(info.app.as_deref(), Some("goliath"));
        assert!(info.validate().is_ok());
    }

    #[test]
    fn parse_bridge_info_allows_omitting_optional_fields() {
        let info = parse_bridge_info(r#"{"port": 1, "token": "t"}"#).unwrap();
        assert_eq!(info.pid, None);
        assert_eq!(info.version, None);
        assert_eq!(info.app, None);
    }

    #[test]
    fn parse_bridge_info_rejects_invalid_documents() {
        let cases = [
            "",
            "not json",
            "[]",
            "{}",
            r#"{"port":47123}"#,
            r#"{"token":"abc"}"#,
            r#"{"port":0,"token":"abc"}"#,
            r#"{"port":70000,"token":"abc"}"#,
            r#"{"port":-1,"token":"abc"}"#,
            r#"{"port":"47123","token":"abc"}"#,
            r#"{"port":47123,"token":""}"#,
            r#"{"port":47123,"token":123}"#,
            r#"{"port":47123,"token":"abc\r\nX-Injected: 1"}"#,
            r#"{"port":47123,"token":"has space"}"#,
            r#"{"port":47123,"token":"caf\u00e9"}"#,
            r#"{"port":47123,"token":"abc","pid":"not-a-number"}"#,
        ];
        for case in cases {
            let result = parse_bridge_info(case);
            assert_eq!(result, Err(BridgeFileError::Invalid), "case: {case:?}");
        }
    }

    #[test]
    fn read_bridge_info_handles_missing_and_oversized_files() {
        let dir = temp_dir("read-bridge");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_bridge_info(&dir), Err(BridgeFileError::Missing));

        fs::write(dir.join(BRIDGE_FILE_NAME), b"{broken").unwrap();
        assert_eq!(read_bridge_info(&dir), Err(BridgeFileError::Invalid));

        fs::write(dir.join(BRIDGE_FILE_NAME), vec![b' '; (MAX_BRIDGE_FILE_BYTES + 10) as usize]).unwrap();
        assert_eq!(read_bridge_info(&dir), Err(BridgeFileError::Invalid));

        fs::write(dir.join(BRIDGE_FILE_NAME), b"\xff\xfe").unwrap();
        assert_eq!(read_bridge_info(&dir), Err(BridgeFileError::Invalid));

        assert_eq!(bridge_file_path(&dir), dir.join("bridge.json"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn forward_request_posts_message_with_bearer_token_and_returns_response() {
        let server = MockServer::start(|_req, _idx| {
            Some(http_json(
                200,
                &json!({"id": "req-1", "ok": true, "data": {"app": "goliath", "version": "1.0.0"}}),
            ))
        });
        let dir = temp_dir("forward-ok");
        write_bridge_file(&dir, server.port, "secret-token-123");

        let message = json!({"id": "req-1", "type": "ping", "payload": {}});
        let response = forward_request(&dir, &message, Timeouts::default()).unwrap();
        assert_eq!(response["ok"], true);
        assert_eq!(response["data"]["app"], "goliath");

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let req = &requests[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/v1/bridge");
        assert_eq!(req.header("authorization"), Some("Bearer secret-token-123"));
        assert_eq!(req.header("content-type"), Some("application/json"));
        assert_eq!(req.json(), message);
        assert_eq!(req.body, serde_json::to_vec(&message).unwrap());

        drop(requests);
        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn forward_request_forwards_unknown_types_and_preserves_extra_fields() {
        let server = MockServer::start(|req, _idx| {
            let body = req.json();
            Some(http_json(
                200,
                &json!({"id": body["id"], "ok": false, "error": "unknown_type"}),
            ))
        });
        let dir = temp_dir("forward-unknown");
        write_bridge_file(&dir, server.port, "tok");

        let message = json!({
            "id": {"nested": [1, 2, 3]},
            "type": "totally_unknown",
            "payload": {"url": "https://example.com/a.zip", "cookies": "session=abc"},
            "extra": "kept"
        });
        let response = forward_request(&dir, &message, Timeouts::default()).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(response["error"], "unknown_type");
        assert_eq!(server.requests.lock().unwrap()[0].json(), message);

        drop(server);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn forward_request_maps_transport_failures_to_stable_codes() {
        // Missing bridge file.
        let dir = temp_dir("forward-missing");
        fs::create_dir_all(&dir).unwrap();
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::BridgeFileMissing);
        assert_eq!(err.code(), "bridge_file_missing");

        // Invalid bridge file.
        fs::write(dir.join(BRIDGE_FILE_NAME), b"nope").unwrap();
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::BridgeFileInvalid);

        // Connection refused (bridge.json points at a dead port).
        let dead_port = {
            let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            listener.local_addr().unwrap().port()
        };
        write_bridge_file(&dir, dead_port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::Connect);

        // 401 from a live bridge.
        let server = MockServer::start(|_, _| Some(http_json(401, &json!({"ok": false, "error": "unauthorized"}))));
        write_bridge_file(&dir, server.port, "stale-token");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::HttpStatus(401));
        assert_eq!(err.code(), "unauthorized");
        drop(server);

        // 200 with non-JSON body.
        let server = MockServer::start(|_, _| {
            Some(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec())
        });
        write_bridge_file(&dir, server.port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::InvalidResponse);
        drop(server);

        // 200 with JSON that is not a valid bridge response.
        let server = MockServer::start(|_, _| Some(http_json(200, &json!({"hello": "world"}))));
        write_bridge_file(&dir, server.port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::InvalidResponse);
        drop(server);

        let server = MockServer::start(|_, _| Some(http_json(200, &json!({"ok": "yes"}))));
        write_bridge_file(&dir, server.port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::InvalidResponse);
        drop(server);

        // 200 with JSON array.
        let server = MockServer::start(|_, _| Some(http_json(200, &json!([1, 2, 3]))));
        write_bridge_file(&dir, server.port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::InvalidResponse);
        drop(server);

        // Server closes without responding.
        let server = MockServer::start(|_, _| None);
        write_bridge_file(&dir, server.port, "tok");
        let err = forward_request(&dir, &json!({"id": 1, "type": "ping"}), Timeouts::default()).unwrap_err();
        assert_eq!(err, ForwardError::Protocol);
        drop(server);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn check_health_requires_200_and_ok_true() {
        let server = MockServer::start(|req, _| match req.path.as_str() {
            "/v1/health" => Some(http_json(200, &json!({"ok": true, "app": "goliath", "version": "1.0.0"}))),
            _ => Some(http_json(404, &json!({"ok": false}))),
        });
        let info = BridgeInfo { port: server.port, token: "t".into(), pid: None, version: None, app: None };
        assert!(check_health(&info, Timeouts::default()));
        assert_eq!(server.requests.lock().unwrap()[0].method, "GET");
        assert_eq!(server.requests.lock().unwrap()[0].path, "/v1/health");
        assert_eq!(server.requests.lock().unwrap()[0].header("authorization"), None);
        drop(server);

        for body in [json!({"ok": false}), json!({"ok": "true"}), json!({"app": "goliath"})] {
            let server = MockServer::start(move |_, _| Some(http_json(200, &body)));
            let info = BridgeInfo { port: server.port, token: "t".into(), pid: None, version: None, app: None };
            assert!(!check_health(&info, Timeouts::default()));
        }
        let server = MockServer::start(|_, _| Some(http_json(503, &json!({"ok": true}))));
        let info = BridgeInfo { port: server.port, token: "t".into(), pid: None, version: None, app: None };
        assert!(!check_health(&info, Timeouts::default()));
        drop(server);

        let dead_port = {
            let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
            listener.local_addr().unwrap().port()
        };
        let info = BridgeInfo { port: dead_port, token: "t".into(), pid: None, version: None, app: None };
        assert!(!check_health(
            &info,
            Timeouts::new(Duration::from_millis(200), Duration::from_millis(500), Duration::from_millis(500))
        ));
    }
}

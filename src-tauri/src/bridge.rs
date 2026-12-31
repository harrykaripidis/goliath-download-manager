//! Local loopback bridge server for the native-messaging host and extensions.
//!
//! * Binds `127.0.0.1:0` and writes `bridge.json` into the data directory.
//! * `GET /v1/health` is unauthenticated.
//! * `POST /v1/bridge` requires `Authorization: Bearer <token>`.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::manager::{DownloadManager, GrabbedInput};
use crate::models::{
    AddDownloadsRequest, DownloadSource, GrabbedSource, APP_VERSION, BRIDGE_FILE_NAME,
};

pub const BRIDGE_PATH: &str = "/v1/bridge";
pub const HEALTH_PATH: &str = "/v1/health";

#[derive(Clone)]
pub struct BridgeState {
    pub token: String,
    pub manager: Arc<DownloadManager>,
    pub version: String,
}

/// Handle describing a running bridge server.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct BridgeHandle {
    pub port: u16,
    pub token: String,
    pub file_path: PathBuf,
}

/// Generate a random bearer token: two UUIDv4 values as concatenated hex.
pub fn generate_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validate an `Authorization: Bearer <token>` header value.
pub fn check_bearer(header: Option<&str>, expected: &str) -> bool {
    let Some(header) = header else {
        return false;
    };
    let trimmed = header.trim();
    let Some((scheme, value)) = trimmed.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let value = value.trim();
    if value.is_empty() || expected.is_empty() {
        return false;
    }
    constant_time_eq(value.as_bytes(), expected.as_bytes())
}

#[derive(Debug, Clone, Deserialize)]
pub struct BridgeRequest {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BridgePayload {
    pub url: Option<String>,
    pub filename: Option<String>,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub page_url: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<f64>,
}

impl BridgePayload {
    fn clean_url(&self) -> Option<String> {
        let raw = self.url.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        match url::Url::parse(raw) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
                Some(raw.to_string())
            }
            _ => None,
        }
    }

    fn clean_size(&self) -> Option<u64> {
        self.size
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v as u64)
    }
}

fn ok_response(id: &Value, data: Value) -> (StatusCode, Value) {
    (
        StatusCode::OK,
        json!({ "ok": true, "id": id, "data": data }),
    )
}

fn error_response(id: &Value, error: &str) -> (StatusCode, Value) {
    (
        StatusCode::OK,
        json!({ "ok": false, "id": id, "error": error }),
    )
}

fn parse_payload(payload: &Value) -> Result<BridgePayload, ()> {
    match payload {
        Value::Null => Ok(BridgePayload::default()),
        other => serde_json::from_value(other.clone()).map_err(|_| ()),
    }
}

/// Core bridge dispatch (independent of HTTP, directly unit-testable).
pub fn handle_bridge_request(
    manager: &Arc<DownloadManager>,
    version: &str,
    kind: &str,
    payload: &Value,
    id: &Value,
) -> (StatusCode, Value) {
    match kind {
        "ping" => {
            let settings = manager.settings_snapshot();
            ok_response(
                id,
                json!({
                    "app": "goliath",
                    "version": version,
                    "captureEnabled": settings.browser_capture_enabled,
                    "autoStart": settings.browser_capture_auto_start,
                }),
            )
        }
        "download" => {
            let payload = match parse_payload(payload) {
                Ok(p) => p,
                Err(()) => return error_response(id, "bad_request"),
            };
            let settings = manager.settings_snapshot();
            if !settings.browser_capture_enabled {
                return error_response(id, "capture_disabled");
            }
            let Some(url) = payload.clean_url() else {
                return error_response(id, "invalid_url");
            };
            if let Some(existing) = manager.active_download_by_url(&url) {
                return ok_response(id, json!({ "download": existing, "duplicate": true }));
            }
            let request = AddDownloadsRequest {
                urls: vec![url.clone()],
                category: None,
                referrer: payload
                    .referrer
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| payload.page_url.clone().filter(|s| !s.trim().is_empty())),
                cookies: payload.cookies.clone(),
                user_agent: payload.user_agent.clone(),
                start: Some(settings.browser_capture_auto_start),
                source: Some(DownloadSource::Browser),
                filename: payload.filename.clone(),
            };
            match manager.add_downloads(request) {
                Ok(items) => {
                    if let Some(item) = items.into_iter().next() {
                        ok_response(id, json!({ "download": item, "duplicate": false }))
                    } else if let Some(existing) = manager.active_download_by_url(&url) {
                        ok_response(id, json!({ "download": existing, "duplicate": true }))
                    } else {
                        error_response(id, "download_failed")
                    }
                }
                Err(_) => error_response(id, "download_failed"),
            }
        }
        "suggest" => {
            let payload = match parse_payload(payload) {
                Ok(p) => p,
                Err(()) => return error_response(id, "bad_request"),
            };
            let settings = manager.settings_snapshot();
            if !settings.browser_capture_enabled {
                return error_response(id, "capture_disabled");
            }
            let Some(url) = payload.clean_url() else {
                return error_response(id, "invalid_url");
            };
            let input = GrabbedInput {
                url,
                filename: payload.filename.clone(),
                mime_type: payload.mime_type.clone(),
                size: payload.clean_size(),
                source: GrabbedSource::Browser,
                page_url: payload.page_url.clone(),
                referrer: payload.referrer.clone(),
                cookies: payload.cookies.clone(),
                user_agent: payload.user_agent.clone(),
            };
            match manager.grab_link(input) {
                Ok((link, duplicate)) => {
                    ok_response(id, json!({ "link": link, "duplicate": duplicate }))
                }
                Err(_) => error_response(id, "grab_failed"),
            }
        }
        _ => error_response(id, "unknown_type"),
    }
}

async fn health(State(state): State<BridgeState>) -> Json<Value> {
    Json(json!({ "ok": true, "app": "goliath", "version": state.version }))
}

async fn bridge_route(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let auth = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if !check_bearer(auth, &state.token) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "ok": false, "error": "unauthorized" })),
        )
            .into_response();
    }
    let request: BridgeRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "bad_request" })),
            )
                .into_response()
        }
    };
    let id = request.id.unwrap_or(Value::Null);
    let payload = request.payload.unwrap_or(Value::Null);
    let (status, value) = handle_bridge_request(
        &state.manager,
        &state.version,
        &request.kind,
        &payload,
        &id,
    );
    (status, Json(value)).into_response()
}

fn write_bridge_file(data_dir: &Path, file_path: &Path, info: &Value) -> Result<(), String> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed to create the data directory: {e}"))?;
    let bytes = serde_json::to_vec_pretty(info).map_err(|e| format!("Serialize error: {e}"))?;
    let tmp = data_dir.join(format!("{BRIDGE_FILE_NAME}.tmp"));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Failed to write bridge.json: {e}"))?;
    match std::fs::rename(&tmp, file_path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Windows can refuse to replace an existing file in some states.
            let _ = std::fs::remove_file(file_path);
            std::fs::rename(&tmp, file_path)
                .map_err(|e| format!("Failed to write bridge.json: {e}"))
        }
    }
}

/// Bind the loopback server, write `bridge.json`, and serve until the process exits.
pub async fn start_bridge(
    manager: Arc<DownloadManager>,
    data_dir: &Path,
) -> Result<BridgeHandle, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|e| format!("Failed to bind the local bridge: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read the bridge address: {e}"))?
        .port();
    let token = generate_token();
    let state = BridgeState {
        token: token.clone(),
        manager,
        version: APP_VERSION.to_string(),
    };
    let router = Router::new()
        .route(HEALTH_PATH, get(health))
        .route(BRIDGE_PATH, post(bridge_route))
        .with_state(state);

    let file_path = data_dir.join(BRIDGE_FILE_NAME);
    let info = json!({
        "port": port,
        "token": token,
        "pid": std::process::id(),
        "version": APP_VERSION,
        "app": "goliath",
    });
    write_bridge_file(data_dir, &file_path, &info)?;

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, router).await {
            eprintln!("[goliath] bridge server stopped: {e}");
        }
    });
    Ok(BridgeHandle {
        port,
        token,
        file_path,
    })
}

/// Remove the bridge descriptor on shutdown (best effort).
pub fn cleanup_bridge_file(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(BRIDGE_FILE_NAME));
    let _ = std::fs::remove_file(data_dir.join(format!("{BRIDGE_FILE_NAME}.tmp")));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::EventBus;
    use crate::models::{SettingsPatch, APP_VERSION};

    fn test_manager() -> (tempfile::TempDir, Arc<DownloadManager>) {
        let dir = tempfile::tempdir().unwrap();
        let mgr = DownloadManager::new(dir.path(), EventBus::Noop).unwrap();
        // Avoid spawning network downloads in bridge unit tests.
        mgr.update_settings(SettingsPatch {
            browser_capture_auto_start: Some(false),
            ..Default::default()
        })
        .unwrap();
        (dir, mgr)
    }

    #[test]
    fn bearer_auth_check() {
        assert!(check_bearer(Some("Bearer abc123"), "abc123"));
        assert!(check_bearer(Some("bearer abc123"), "abc123"));
        assert!(check_bearer(Some("  Bearer   abc123  "), "abc123"));
        assert!(!check_bearer(Some("Bearer abc124"), "abc123"));
        assert!(!check_bearer(Some("Bearer abc1234"), "abc123"));
        assert!(!check_bearer(Some("Basic abc123"), "abc123"));
        assert!(!check_bearer(Some("abc123"), "abc123"));
        assert!(!check_bearer(Some("Bearer "), "abc123"));
        assert!(!check_bearer(Some("Bearer abc123"), ""));
        assert!(!check_bearer(None, "abc123"));
    }

    #[test]
    fn token_generation_is_hex_and_unique() {
        let a = generate_token();
        let b = generate_token();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn ping_returns_capabilities() {
        let (_dir, mgr) = test_manager();
        let (status, value) = handle_bridge_request(
            &mgr,
            APP_VERSION,
            "ping",
            &json!({}),
            &json!("req-1"),
        );
        assert_eq!(status, StatusCode::OK);
        assert_eq!(value["ok"], true);
        assert_eq!(value["id"], "req-1");
        assert_eq!(value["data"]["app"], "goliath");
        assert_eq!(value["data"]["version"], APP_VERSION);
        assert_eq!(value["data"]["captureEnabled"], true);
        assert_eq!(value["data"]["autoStart"], false);
    }

    #[test]
    fn unknown_type_and_invalid_url() {
        let (_dir, mgr) = test_manager();
        let (_, value) = handle_bridge_request(&mgr, APP_VERSION, "explode", &json!({}), &Value::Null);
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"], "unknown_type");
        assert_eq!(value["id"], Value::Null);

        for kind in ["download", "suggest"] {
            let (_, value) = handle_bridge_request(
                &mgr,
                APP_VERSION,
                kind,
                &json!({"url": "ftp://example.com/file"}),
                &json!(7),
            );
            assert_eq!(value["ok"], false);
            assert_eq!(value["error"], "invalid_url");
            assert_eq!(value["id"], 7);
        }
    }

    #[test]
    fn capture_disabled_blocks_download_and_suggest() {
        let (_dir, mgr) = test_manager();
        mgr.update_settings(SettingsPatch {
            browser_capture_enabled: Some(false),
            ..Default::default()
        })
        .unwrap();
        for kind in ["download", "suggest"] {
            let (_, value) = handle_bridge_request(
                &mgr,
                APP_VERSION,
                kind,
                &json!({"url": "https://example.com/a.zip"}),
                &Value::Null,
            );
            assert_eq!(value["ok"], false);
            assert_eq!(value["error"], "capture_disabled");
        }
    }

    #[test]
    fn download_creates_then_deduplicates() {
        let (_dir, mgr) = test_manager();
        let payload = json!({
            "url": "https://example.com/files/report.pdf?x=1",
            "filename": "my:report.pdf",
            "referrer": "https://example.com/page",
            "cookies": "session=secret",
            "userAgent": "TestAgent/1.0",
            "pageUrl": "https://example.com/page"
        });
        let (_, first) =
            handle_bridge_request(&mgr, APP_VERSION, "download", &payload, &json!("a"));
        assert_eq!(first["ok"], true);
        assert_eq!(first["data"]["duplicate"], false);
        let download = &first["data"]["download"];
        assert_eq!(download["status"], "paused");
        assert_eq!(download["source"], "browser");
        assert_eq!(download["filename"], "my_report.pdf");
        assert_eq!(download["category"], "documents");
        assert_eq!(download["categoryLocked"], false);
        assert_eq!(download["referrer"], "https://example.com/page");
        // Hidden fields must never be returned.
        assert!(download.get("cookies").is_none());
        assert!(download.get("userAgent").is_none());
        assert!(first["data"].get("cookies").is_none());

        let (_, second) =
            handle_bridge_request(&mgr, APP_VERSION, "download", &payload, &json!("b"));
        assert_eq!(second["ok"], true);
        assert_eq!(second["data"]["duplicate"], true);
        assert_eq!(second["data"]["download"]["id"], download["id"]);
        assert_eq!(mgr.list_downloads().len(), 1);
    }

    #[test]
    fn suggest_adds_to_inbox_and_deduplicates() {
        let (_dir, mgr) = test_manager();
        let payload = json!({
            "url": "https://cdn.example.com/archive.tar.gz",
            "filename": "archive.tar.gz",
            "mimeType": "application/gzip",
            "size": 2048,
            "pageUrl": "https://example.com/downloads",
            "cookies": "c=1",
            "userAgent": "UA/1.0"
        });
        let (_, first) = handle_bridge_request(&mgr, APP_VERSION, "suggest", &payload, &json!(1));
        assert_eq!(first["ok"], true);
        assert_eq!(first["data"]["duplicate"], false);
        let link = &first["data"]["link"];
        assert_eq!(link["url"], "https://cdn.example.com/archive.tar.gz");
        assert_eq!(link["source"], "browser");
        assert_eq!(link["size"], 2048);
        assert_eq!(link["mimeType"], "application/gzip");
        assert_eq!(link["filename"], "archive.tar.gz");
        // Hidden cookies are not exposed.
        assert!(link.get("cookies").is_none());

        let (_, second) = handle_bridge_request(&mgr, APP_VERSION, "suggest", &payload, &Value::Null);
        assert_eq!(second["data"]["duplicate"], true);
        assert_eq!(second["data"]["link"]["id"], link["id"]);
        assert_eq!(mgr.list_grabbed_links().len(), 1);
    }

    #[tokio::test]
    async fn http_server_enforces_auth_and_writes_bridge_json() {
        let (dir, mgr) = test_manager();
        let handle = start_bridge(mgr.clone(), dir.path()).await.unwrap();
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{}", handle.port);

        // bridge.json contents
        let raw = std::fs::read_to_string(dir.path().join("bridge.json")).unwrap();
        let info: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(info["port"], handle.port);
        assert_eq!(info["token"], handle.token);
        assert_eq!(info["version"], APP_VERSION);
        assert_eq!(info["app"], "goliath");
        assert!(info["pid"].as_u64().unwrap() > 0);

        // Health needs no auth.
        let health: Value = client
            .get(format!("{base}{HEALTH_PATH}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["ok"], true);
        assert_eq!(health["app"], "goliath");

        // Missing auth → 401.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .json(&json!({"id": "x", "type": "ping", "payload": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 401);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], false);

        // Wrong token → 401.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", "Bearer deadbeef")
            .json(&json!({"id": "x", "type": "ping", "payload": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 401);

        // Correct token → ping response echoes id.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", format!("Bearer {}", handle.token))
            .json(&json!({"id": "req-42", "type": "ping", "payload": {}}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["id"], "req-42");
        assert_eq!(body["data"]["app"], "goliath");

        // Malformed JSON → 400.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", format!("Bearer {}", handle.token))
            .body("{not json")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 400);

        // Download via HTTP uses capture auto-start setting (false here).
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", format!("Bearer {}", handle.token))
            .json(&json!({"type": "download", "payload": {"url": "https://example.com/a.bin"}}))
            .send()
            .await
            .unwrap();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["id"], Value::Null);
        assert_eq!(body["data"]["duplicate"], false);
        assert_eq!(body["data"]["download"]["status"], "paused");

        cleanup_bridge_file(dir.path());
        assert!(!dir.path().join("bridge.json").exists());
    }
}

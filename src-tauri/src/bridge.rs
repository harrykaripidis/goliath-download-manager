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

use crate::manager::{
    DownloadManager, GrabbedInput, PendingAddOutcome, PendingDownloadInput,
};
use crate::models::{GrabbedSource, APP_VERSION, BRIDGE_FILE_NAME};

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
            // Browser downloads never start immediately: they become a pending
            // confirmation shown in the app (see confirm://requested / popup).
            let input = PendingDownloadInput {
                url,
                filename: payload.filename.clone(),
                mime_type: payload.mime_type.clone(),
                size: payload.clean_size(),
                page_url: payload.page_url.clone(),
                referrer: payload
                    .referrer
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| payload.page_url.clone().filter(|s| !s.trim().is_empty())),
                cookies: payload.cookies.clone(),
                user_agent: payload.user_agent.clone(),
            };
            match manager.add_pending_browser_download(input) {
                PendingAddOutcome::ActiveDuplicate(item) => {
                    // Existing queued/downloading/paused download: preserve the
                    // original bridge response shape.
                    ok_response(id, json!({ "download": item, "duplicate": true }))
                }
                PendingAddOutcome::PendingDuplicate(confirmation) => ok_response(
                    id,
                    json!({ "pending": true, "duplicate": true, "confirmation": confirmation }),
                ),
                PendingAddOutcome::Created(confirmation) => ok_response(
                    id,
                    json!({ "pending": true, "duplicate": false, "confirmation": confirmation }),
                ),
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
    fn download_creates_pending_confirmation_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mgr = DownloadManager::new(dir.path(), EventBus::Test(log.clone())).unwrap();
        let url = "https://example.com/files/report.pdf?x=1";
        let payload = json!({
            "url": url,
            "filename": "my:report.pdf",
            "referrer": "https://example.com/page",
            "cookies": "session=secret",
            "userAgent": "TestAgent/1.0",
            "pageUrl": "https://example.com/page"
        });

        // First request → a pending confirmation, no download is created or started.
        let (_, first) =
            handle_bridge_request(&mgr, APP_VERSION, "download", &payload, &json!("a"));
        assert_eq!(first["ok"], true);
        assert_eq!(first["id"], "a");
        assert_eq!(first["data"]["pending"], true);
        assert_eq!(first["data"]["duplicate"], false);
        let confirmation = &first["data"]["confirmation"];
        assert_eq!(confirmation["url"], url);
        assert_eq!(confirmation["filename"], "my:report.pdf");
        assert_eq!(confirmation["mimeType"], Value::Null);
        assert_eq!(confirmation["size"], Value::Null);
        assert_eq!(confirmation["host"], "example.com");
        let pending_id = confirmation["id"].as_str().unwrap().to_string();
        assert!(!pending_id.is_empty());
        assert!(confirmation["createdAt"].as_u64().unwrap() > 0);
        // Hidden fields must never be returned anywhere in the response.
        for hidden in ["cookies", "userAgent", "referrer", "pageUrl"] {
            assert!(confirmation.get(hidden).is_none(), "confirmation leaked {hidden}");
            assert!(first["data"].get(hidden).is_none(), "data leaked {hidden}");
            assert!(first.get(hidden).is_none(), "response leaked {hidden}");
        }
        assert!(first["data"].get("download").is_none());
        assert!(mgr.list_downloads().is_empty(), "bridge download must not auto-start");
        let listed = mgr.list_pending_confirmations();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, pending_id);
        // Hidden headers are kept internally for the probe / confirm step.
        let hidden = mgr.get_pending(&pending_id).unwrap();
        assert_eq!(hidden.cookies.as_deref(), Some("session=secret"));
        assert_eq!(hidden.user_agent.as_deref(), Some("TestAgent/1.0"));
        assert_eq!(hidden.referrer.as_deref(), Some("https://example.com/page"));
        assert_eq!(hidden.page_url.as_deref(), Some("https://example.com/page"));
        // `confirm://requested` was emitted once with the PendingConfirmation payload.
        let confirm_events = |log: &Arc<std::sync::Mutex<Vec<(String, String)>>>| -> Vec<Value> {
            log.lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "confirm://requested")
                .map(|(_, payload)| serde_json::from_str(payload).unwrap())
                .collect()
        };
        let events = confirm_events(&log);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["id"], pending_id);
        assert_eq!(events[0]["host"], "example.com");
        assert_eq!(events[0]["filename"], "my:report.pdf");
        assert!(events[0].get("cookies").is_none());

        // Same URL again while pending → duplicate pending, same confirmation, no new event.
        let (_, second) =
            handle_bridge_request(&mgr, APP_VERSION, "download", &payload, &json!("b"));
        assert_eq!(second["ok"], true);
        assert_eq!(second["id"], "b");
        assert_eq!(second["data"]["pending"], true);
        assert_eq!(second["data"]["duplicate"], true);
        assert_eq!(second["data"]["confirmation"]["id"], pending_id);
        assert!(second["data"].get("download").is_none());
        assert_eq!(mgr.list_pending_confirmations().len(), 1);
        assert!(mgr.list_downloads().is_empty());
        assert_eq!(confirm_events(&log).len(), 1);

        // An active (queued/paused/downloading) download with the same URL keeps
        // the original response shape: { download, duplicate: true }.
        mgr.add_downloads(crate::models::AddDownloadsRequest {
            urls: vec![url.to_string()],
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
        let (_, third) =
            handle_bridge_request(&mgr, APP_VERSION, "download", &payload, &json!("c"));
        assert_eq!(third["ok"], true);
        assert_eq!(third["id"], "c");
        assert_eq!(third["data"]["duplicate"], true);
        assert_eq!(third["data"]["download"]["status"], "paused");
        assert!(third["data"].get("pending").is_none());
        assert!(third["data"].get("confirmation").is_none());
        assert_eq!(mgr.list_downloads().len(), 1);
        assert_eq!(mgr.list_pending_confirmations().len(), 1, "pending entry stays untouched");
        assert_eq!(confirm_events(&log).len(), 1);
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

        // Download via HTTP never auto-starts: it becomes a pending confirmation.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", format!("Bearer {}", handle.token))
            .json(&json!({
                "id": "dl-1",
                "type": "download",
                "payload": {"url": "https://example.com/a.bin", "filename": "a.bin"}
            }))
            .send()
            .await
            .unwrap();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["id"], "dl-1");
        assert_eq!(body["data"]["pending"], true);
        assert_eq!(body["data"]["duplicate"], false);
        assert_eq!(body["data"]["confirmation"]["url"], "https://example.com/a.bin");
        assert_eq!(body["data"]["confirmation"]["filename"], "a.bin");
        assert_eq!(body["data"]["confirmation"]["host"], "example.com");
        assert!(body["data"].get("download").is_none());
        assert!(mgr.list_downloads().is_empty());
        assert_eq!(mgr.list_pending_confirmations().len(), 1);

        // A second identical request is a pending duplicate.
        let resp = client
            .post(format!("{base}{BRIDGE_PATH}"))
            .header("Authorization", format!("Bearer {}", handle.token))
            .json(&json!({"type": "download", "payload": {"url": "https://example.com/a.bin"}}))
            .send()
            .await
            .unwrap();
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["data"]["pending"], true);
        assert_eq!(body["data"]["duplicate"], true);
        assert_eq!(body["data"]["confirmation"]["id"], mgr.list_pending_confirmations()[0].id);
        assert_eq!(mgr.list_pending_confirmations().len(), 1);

        cleanup_bridge_file(dir.path());
        assert!(!dir.path().join("bridge.json").exists());
    }
}

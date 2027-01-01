//! Integration-style tests for the download manager, engine and grabber.
//! Network access is limited to local mock HTTP servers bound to 127.0.0.1.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::manager::{
    DownloadManager, EventBus, PendingAddOutcome, PendingDownloadInput, EVENT_CONFIRM_REQUESTED,
    EVENT_DOWNLOADS, EVENT_GRABBER, EVENT_SETTINGS_UPDATED,
};
use crate::models::{
    AddDownloadsRequest, Category, CategoryRule, ConfirmDownloadRequest, DownloadItem,
    DownloadSource, DownloadStatus, PendingConfirmation, SettingsPatch, MAX_SPEED_LIMIT_KBPS,
};

// ---------------------------------------------------------------------------
// Local mock HTTP server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct MockRequest {
    method: String,
    path: String,
    range: Option<String>,
}

struct MockState {
    data: Vec<u8>,
    support_ranges: bool,
    etag: Option<String>,
    last_modified: Option<String>,
    content_disposition: Option<String>,
    content_type: String,
    chunk_size: usize,
    chunk_delay_ms: u64,
    drop_first_after: Option<usize>,
    drop_armed: bool,
    fail_range_after_drop: bool,
    fail_ranges_now: bool,
    fail_first_requests: usize,
    requests: Vec<MockRequest>,
}

impl MockState {
    fn new(data: Vec<u8>) -> Self {
        MockState {
            data,
            support_ranges: true,
            etag: Some("\"v1\"".to_string()),
            last_modified: None,
            content_disposition: None,
            content_type: "application/octet-stream".to_string(),
            chunk_size: 32 * 1024,
            chunk_delay_ms: 0,
            drop_first_after: None,
            drop_armed: false,
            fail_range_after_drop: false,
            fail_ranges_now: false,
            fail_first_requests: 0,
            requests: Vec::new(),
        }
    }
}

struct MockServer {
    base_url: String,
    state: Arc<Mutex<MockState>>,
}

impl MockServer {
    async fn start(state: MockState) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(state));
        let state_for_task = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    break;
                };
                let st = state_for_task.clone();
                tokio::spawn(async move {
                    let _ = handle_mock_connection(socket, st).await;
                });
            }
        });
        MockServer {
            base_url: format!("http://{addr}"),
            state,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn requests(&self) -> Vec<MockRequest> {
        self.state.lock().unwrap().requests.clone()
    }

    fn replace_data(&self, data: Vec<u8>, etag: Option<&str>) {
        let mut st = self.state.lock().unwrap();
        st.data = data;
        st.etag = etag.map(|s| s.to_string());
        st.fail_ranges_now = false;
        st.drop_armed = false;
    }

    fn set_delay(&self, chunk_delay_ms: u64, chunk_size: usize) {
        let mut st = self.state.lock().unwrap();
        st.chunk_delay_ms = chunk_delay_ms;
        st.chunk_size = chunk_size;
    }

}

async fn handle_mock_connection(
    mut socket: tokio::net::TcpStream,
    state: Arc<Mutex<MockState>>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    loop {
        let n = socket.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 128 * 1024 {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    let mut range: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }

    // Prepare the response under the lock, then release it before streaming.
    struct Plan {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        chunk_size: usize,
        delay_ms: u64,
        drop_after: Option<usize>,
    }

    let plan = {
        let mut st = state.lock().unwrap();
        st.requests.push(MockRequest {
            method: method.clone(),
            path: path.clone(),
            range: range.clone(),
        });
        let request_index = st.requests.len() - 1;
        let is_probe = range.as_deref() == Some("bytes=0-0");
        if request_index < st.fail_first_requests {
            Plan {
                status: 503,
                headers: vec![],
                body: Vec::new(),
                chunk_size: st.chunk_size,
                delay_ms: 0,
                drop_after: None,
            }
        } else if st.fail_ranges_now && range.is_some() && !is_probe {
            Plan {
                status: 503,
                headers: vec![],
                body: Vec::new(),
                chunk_size: st.chunk_size,
                delay_ms: 0,
                drop_after: None,
            }
        } else {
            let data = st.data.clone();
            let mut headers: Vec<(String, String)> = vec![
                ("Content-Type".to_string(), st.content_type.clone()),
                (
                    "Accept-Ranges".to_string(),
                    if st.support_ranges { "bytes".to_string() } else { "none".to_string() },
                ),
                ("Connection".to_string(), "close".to_string()),
            ];
            if let Some(etag) = &st.etag {
                headers.push(("ETag".to_string(), etag.clone()));
            }
            if let Some(lm) = &st.last_modified {
                headers.push(("Last-Modified".to_string(), lm.clone()));
            }
            if let Some(cd) = &st.content_disposition {
                headers.push(("Content-Disposition".to_string(), cd.clone()));
            }
            let mut status = 200u16;
            let mut body_range: Option<(usize, usize)> = None;
            if st.support_ranges {
                if let Some(r) = range.as_deref().and_then(|v| v.strip_prefix("bytes=")) {
                    if let Some((s, e)) = r.split_once('-') {
                        let start: usize = s.trim().parse().unwrap_or(0);
                        let end: usize = e.trim().parse().unwrap_or(data.len().saturating_sub(1));
                        if start >= data.len() {
                            status = 416;
                            headers.push((
                                "Content-Range".to_string(),
                                format!("bytes */{}", data.len()),
                            ));
                            headers.push(("Content-Length".to_string(), "0".to_string()));
                        } else {
                            let end = end.min(data.len() - 1);
                            status = 206;
                            headers.push((
                                "Content-Range".to_string(),
                                format!("bytes {start}-{end}/{}", data.len()),
                            ));
                            body_range = Some((start, end + 1));
                        }
                    }
                }
            }
            let body: Vec<u8> = match body_range {
                Some((s, e)) => data[s..e].to_vec(),
                None => {
                    if status == 416 {
                        Vec::new()
                    } else {
                        data
                    }
                }
            };
            if status != 416 {
                headers.push(("Content-Length".to_string(), body.len().to_string()));
            }
            let mut drop_after = None;
            if body.len() > 4096 && st.drop_armed {
                if let Some(n) = st.drop_first_after {
                    drop_after = Some(n.min(body.len().saturating_sub(1)));
                    st.drop_armed = false;
                    if st.fail_range_after_drop {
                        st.fail_ranges_now = true;
                    }
                }
            }
            Plan {
                status,
                headers,
                body,
                chunk_size: st.chunk_size.max(1),
                delay_ms: st.chunk_delay_ms,
                drop_after,
            }
        }
    };

    let reason = match plan.status {
        200 => "OK",
        206 => "Partial Content",
        416 => "Range Not Satisfiable",
        503 => "Service Unavailable",
        404 => "Not Found",
        _ => "Status",
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", plan.status, reason);
    if plan.status == 503 || plan.status == 200 && plan.headers.iter().all(|(k, _)| k != "Content-Length") {
        head.push_str(&format!("Content-Length: {}\r\n", plan.body.len()));
    }
    for (k, v) in &plan.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    socket.write_all(head.as_bytes()).await?;

    let limit = plan.drop_after.unwrap_or(plan.body.len());
    let mut sent = 0usize;
    while sent < limit {
        let end = (sent + plan.chunk_size).min(limit);
        socket.write_all(&plan.body[sent..end]).await?;
        sent = end;
        if plan.delay_ms > 0 && sent < limit {
            tokio::time::sleep(Duration::from_millis(plan.delay_ms)).await;
        }
    }
    let _ = socket.flush().await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

fn pattern_data(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i as u32 * 31 + seed as u32 * 17 + 7) % 251) as u8)
        .collect()
}

struct TestEnv {
    _dir: tempfile::TempDir,
    downloads: PathBuf,
    manager: Arc<DownloadManager>,
    log: Arc<Mutex<Vec<(String, String)>>>,
}

impl TestEnv {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let downloads = dir.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let manager = DownloadManager::new(
            dir.path().join("data"),
            EventBus::Test(log.clone()),
        )
        .unwrap();
        manager
            .update_settings(SettingsPatch {
                download_dir: Some(downloads.to_string_lossy().into_owned()),
                ..Default::default()
            })
            .unwrap();
        TestEnv {
            _dir: dir,
            downloads,
            manager,
            log,
        }
    }

    fn settings(&self, patch: SettingsPatch) {
        self.manager.update_settings(patch).unwrap();
    }

    fn events(&self, name: &str) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, payload)| payload.clone())
            .collect()
    }
}

fn add_one(manager: &Arc<DownloadManager>, url: &str) -> DownloadItem {
    let items = manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![url.to_string()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(items.len(), 1, "expected exactly one download to be created");
    items.into_iter().next().unwrap()
}

fn get_item(manager: &Arc<DownloadManager>, id: &str) -> DownloadItem {
    manager
        .list_downloads()
        .into_iter()
        .find(|i| i.id == id)
        .unwrap_or_else(|| panic!("download {id} not found"))
}

async fn wait_until<F: FnMut() -> bool>(mut cond: F, timeout_ms: u64) -> bool {
    let start = Instant::now();
    loop {
        if cond() {
            return true;
        }
        if start.elapsed() >= Duration::from_millis(timeout_ms) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_status(
    manager: &Arc<DownloadManager>,
    id: &str,
    status: DownloadStatus,
    timeout_ms: u64,
) -> DownloadItem {
    let ok = wait_until(
        || {
            manager
                .list_downloads()
                .into_iter()
                .find(|i| i.id == id)
                .map(|i| i.status == status)
                .unwrap_or(false)
        },
        timeout_ms,
    )
    .await;
    let item = get_item(manager, id);
    assert!(
        ok,
        "timed out waiting for status {:?}; last item: status={:?} downloaded={} total={} error={:?}/{:?}",
        status, item.status, item.downloaded, item.total_size, item.error_code, item.error
    );
    item
}

async fn wait_for_downloaded(manager: &Arc<DownloadManager>, id: &str, min_bytes: u64, timeout_ms: u64) {
    let ok = wait_until(
        || {
            manager
                .list_downloads()
                .into_iter()
                .find(|i| i.id == id)
                .map(|i| i.downloaded >= min_bytes)
                .unwrap_or(false)
        },
        timeout_ms,
    )
    .await;
    if !ok {
        let item = get_item(manager, id);
        panic!(
            "timed out waiting for downloaded >= {min_bytes}; got {} (status {:?}, error {:?})",
            item.downloaded, item.status, item.error
        );
    }
}

fn base_fast_patch() -> SettingsPatch {
    SettingsPatch {
        max_concurrent_downloads: Some(3),
        connections_per_download: Some(4),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Tests: segmented engine
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn segmented_download_completes_with_metadata_and_events() {
    let env = TestEnv::new();
    env.settings(base_fast_patch());
    env.manager.start();

    let data = pattern_data(2 * 1024 * 1024 + 123, 1);
    let mut st = MockState::new(data.clone());
    st.content_disposition = Some("attachment; filename=\"My Report.zip\"".to_string());
    st.content_type = "application/zip".to_string();
    let server = MockServer::start(st).await;

    let created = add_one(&env.manager, &server.url("/ignored-name.bin"));
    assert_eq!(created.status, DownloadStatus::Queued);
    assert_eq!(created.filename, "ignored-name.bin");

    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 20_000).await;
    assert_eq!(done.filename, "My Report.zip");
    assert_eq!(done.category, Category::Compressed);
    assert!(!done.category_locked);
    assert_eq!(done.total_size, data.len() as u64);
    assert_eq!(done.downloaded, data.len() as u64);
    assert!((done.progress - 1.0).abs() < 1e-9);
    assert!(done.supports_ranges);
    assert!(done.resumable);
    assert_eq!(done.mime_type.as_deref(), Some("application/zip"));
    assert_eq!(done.final_url.as_deref(), Some(server.url("/ignored-name.bin").as_str()));
    assert_eq!(done.connections, 4);
    assert!(done.completed_at.is_some());
    assert!(done.started_at.is_some());
    assert!(done.error.is_none() && done.error_code.is_none());
    assert_eq!(done.speed_bps, 0.0);
    assert!(done.eta_seconds.is_none());
    assert!(done.avg_speed_bps > 0.0);
    assert!(done.peak_speed_bps >= 0.0);

    // Multiple segments, all done and covering [0, total).
    assert!(done.segments.len() >= 2, "expected segmented download, got {:?}", done.segments);
    let mut covered = 0u64;
    for (i, seg) in done.segments.iter().enumerate() {
        assert_eq!(seg.index, i);
        assert!(seg.done);
        assert!(!seg.active);
        assert_eq!(seg.downloaded, seg.end - seg.start);
        assert_eq!(seg.start, covered);
        covered = seg.end;
    }
    assert_eq!(covered, data.len() as u64);

    // File in the category folder, final bytes intact, no partial file left.
    let expected_path = env.downloads.join("Compressed").join("My Report.zip");
    assert_eq!(PathBuf::from(&done.save_path), expected_path);
    assert!(expected_path.is_file());
    assert_eq!(std::fs::read(&expected_path).unwrap(), data);
    assert_eq!(done.temp_path, format!("{}.goliath.part", expected_path.to_string_lossy()));
    assert!(!Path::new(&done.temp_path).exists());

    // Requests used ranged GETs during the download.
    let requests = server.requests();
    assert!(requests.iter().all(|r| r.method == "GET" && r.path == "/ignored-name.bin"));
    assert!(requests.iter().any(|r| r.range.as_deref() == Some("bytes=0-0")));
    assert!(requests.iter().any(|r| r.range.as_deref().map(|v| v != "bytes=0-0").unwrap_or(false)));

    // Events: immediate updates + ticker updates + final completed snapshot.
    let events = env.events(EVENT_DOWNLOADS);
    assert!(events.len() >= 2, "expected multiple downloads://updated events");
    let last: Value = serde_json::from_str(events.last().unwrap()).unwrap();
    assert_eq!(last.as_array().unwrap().len(), 1);
    assert_eq!(last[0]["status"], "completed");
    assert_eq!(last[0]["downloaded"], data.len() as u64);
    // Sanity: camelCase JSON keys.
    assert!(last[0].get("savePath").is_some());
    assert!(last[0].get("supportsRanges").is_some());
    assert!(last[0].get("categoryLocked").is_some());
    assert!(last[0].get("cookies").is_none());

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_stream_fallback_when_ranges_are_unsupported() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(8),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(300 * 1024 + 5, 2);
    let mut st = MockState::new(data.clone());
    st.support_ranges = false;
    st.content_type = "application/pdf".to_string();
    let server = MockServer::start(st).await;

    // URL without a basename → filename guessed from MIME.
    let created = add_one(&env.manager, &server.url("/"));
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;

    assert_eq!(done.filename, "download.pdf");
    assert_eq!(done.category, Category::Documents);
    assert!(!done.supports_ranges);
    assert!(!done.resumable);
    assert_eq!(done.total_size, data.len() as u64);
    assert_eq!(done.downloaded, data.len() as u64);
    assert_eq!(done.segments.len(), 1);
    assert_eq!(done.segments[0].start, 0);
    assert_eq!(done.segments[0].end, data.len() as u64);
    assert_eq!(done.segments[0].downloaded, data.len() as u64);
    assert!(done.segments[0].done);
    assert!(!done.segments[0].active);
    assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
    assert!(done.save_path.contains("Documents"));

    // Exactly one full (non-ranged) GET was made; the probe used Range: bytes=0-0.
    let requests = server.requests();
    let full_gets: Vec<_> = requests
        .iter()
        .filter(|r| r.method == "GET" && r.range.is_none())
        .collect();
    assert_eq!(full_gets.len(), 1);

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_restart_app_resume_uses_partial_segments() {
    let shared = tempfile::tempdir().unwrap();
    let downloads = shared.path().join("downloads");
    let data_dir = shared.path().join("data");
    std::fs::create_dir_all(&downloads).unwrap();

    let data = pattern_data(1024 * 1024, 3);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 30;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;
    let url = server.url("/movie.mkv");

    let paused_downloaded: u64;
    let paused_id: String;
    {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mgr = DownloadManager::new(&data_dir, EventBus::Test(log)).unwrap();
        mgr.update_settings(SettingsPatch {
            download_dir: Some(downloads.to_string_lossy().into_owned()),
            connections_per_download: Some(2),
            min_segment_size_mb: Some(0.25),
            ..Default::default()
        })
        .unwrap();
        mgr.start();

        let created = add_one(&mgr, &url);
        wait_for_downloaded(&mgr, &created.id, 64 * 1024, 10_000).await;
        let paused = mgr.pause_download(&created.id).unwrap();
        assert_eq!(paused.status, DownloadStatus::Paused);
        // Pausing a paused/queued download is rejected.
        assert!(mgr.pause_download(&created.id).is_err());
        tokio::time::sleep(Duration::from_millis(300)).await;
        let settled = get_item(&mgr, &created.id);
        assert_eq!(settled.status, DownloadStatus::Paused);
        paused_downloaded = settled.downloaded;
        paused_id = settled.id.clone();
        assert!(paused_downloaded > 0 && paused_downloaded < data.len() as u64);
        assert!(Path::new(&settled.temp_path).is_file());
        // Partial file is preallocated to the full size.
        assert_eq!(
            std::fs::metadata(&settled.temp_path).unwrap().len(),
            data.len() as u64
        );
        mgr.shutdown();
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    // Speed the server up for the resume phase and count requests before resume.
    server.set_delay(0, 64 * 1024);
    let requests_before = server.requests().len();

    {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mgr = DownloadManager::new(&data_dir, EventBus::Test(log)).unwrap();
        mgr.start();
        let items = mgr.list_downloads();
        assert_eq!(items.len(), 1);
        let restored = &items[0];
        assert_eq!(restored.id, paused_id);
        assert_eq!(restored.status, DownloadStatus::Paused);
        assert_eq!(restored.downloaded, paused_downloaded);
        assert!(!restored.segments.is_empty());

        let resumed = mgr.resume_download(&paused_id).unwrap();
        assert_eq!(resumed.status, DownloadStatus::Queued);
        let done = wait_for_status(&mgr, &paused_id, DownloadStatus::Completed, 20_000).await;
        assert_eq!(done.downloaded, data.len() as u64);
        assert_eq!(done.total_size, data.len() as u64);
        assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
        assert!(!Path::new(&done.temp_path).exists());

        // The resumed run re-probed and then requested ranges starting at the saved cursors.
        let requests = server.requests();
        let resumed_requests = &requests[requests_before..];
        assert!(
            resumed_requests.iter().any(|r| r.range.as_deref() == Some("bytes=0-0")),
            "resume must re-probe"
        );
        let resumed_progress: Vec<u64> = resumed_requests
            .iter()
            .filter_map(|r| {
                let v = r.range.as_deref()?.strip_prefix("bytes=")?;
                let start = v.split('-').next()?.parse::<u64>().ok()?;
                if start > 0 { Some(start) } else { None }
            })
            .collect();
        assert!(
            !resumed_progress.is_empty(),
            "expected range requests continuing from saved cursors, got {:?}",
            resumed_requests
        );
        mgr.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_change_discards_partial_and_restarts_cleanly() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data_v1 = pattern_data(512 * 1024, 4);
    let data_v2 = pattern_data(512 * 1024, 9);
    let mut st = MockState::new(data_v1.clone());
    st.etag = Some("\"v1\"".to_string());
    st.drop_first_after = Some(64 * 1024);
    st.drop_armed = true;
    st.fail_range_after_drop = true;
    st.chunk_delay_ms = 1;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;

    let created = add_one(&env.manager, &server.url("/data.bin"));
    let failed = wait_for_status(&env.manager, &created.id, DownloadStatus::Failed, 15_000).await;
    assert_eq!(failed.error_code.as_deref(), Some("http_5xx"));
    assert!(failed.error.is_some());
    assert!(failed.downloaded >= 64 * 1024, "expected partial bytes, got {}", failed.downloaded);
    assert!(failed.downloaded < data_v1.len() as u64);
    assert!(Path::new(&failed.temp_path).is_file());
    assert!(failed.supports_ranges && failed.resumable);
    let first_run_segments = failed.segments.clone();
    assert!(first_run_segments.iter().any(|s| s.downloaded > 0));

    // Server content changes (same size, new ETag) before the user resumes.
    server.replace_data(data_v2.clone(), Some("\"v2\""));
    let resumed = env.manager.resume_download(&created.id).unwrap();
    assert_eq!(resumed.status, DownloadStatus::Queued);
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 20_000).await;
    assert_eq!(done.downloaded, data_v2.len() as u64);
    let final_bytes = std::fs::read(&done.save_path).unwrap();
    assert_eq!(final_bytes, data_v2, "restart must not mix old and new content");
    assert_ne!(final_bytes, data_v1);
    assert!(done.segments.iter().all(|s| s.done));

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_after_transient_network_failures_succeeds() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(256 * 1024, 5);
    let mut st = MockState::new(data.clone());
    // First two requests (probe + first segment attempt) succeed/fail as follows:
    // request 0 = probe OK, request 1 = 503 (fatal http_5xx) — so instead test
    // retry via an early connection drop, which is retryable.
    st.drop_first_after = Some(32 * 1024);
    st.drop_armed = true;
    st.fail_range_after_drop = false;
    let server = MockServer::start(st).await;

    let created = add_one(&env.manager, &server.url("/retry.bin"));
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 20_000).await;
    assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
    // More than probe + one range request → the dropped stream was retried.
    let range_gets = server
        .requests()
        .iter()
        .filter(|r| r.range.as_deref().map(|v| v != "bytes=0-0").unwrap_or(false))
        .count();
    assert!(range_gets >= 2, "expected a retried range request, got {}", range_gets);

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_404_probe_fails_with_mapped_code() {
    let env = TestEnv::new();
    env.manager.start();
    // A closed local port produces a connection error quickly.
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let url = format!("http://{addr}/missing.bin");
    let created = add_one(&env.manager, &url);
    let failed = wait_for_status(&env.manager, &created.id, DownloadStatus::Failed, 10_000).await;
    assert_eq!(failed.error_code.as_deref(), Some("network"));
    assert!(failed.error.is_some());
    assert!(!failed.started_at.is_none());

    // Retry keeps the row and queues it again (will fail again), then cancel.
    let retried = env.manager.retry_download(&created.id).unwrap();
    assert_eq!(retried.status, DownloadStatus::Queued);
    let failed2 = wait_for_status(&env.manager, &created.id, DownloadStatus::Failed, 10_000).await;
    assert_eq!(failed2.error_code.as_deref(), Some("network"));
    // Failed downloads are not resumed by resume_all.
    env.manager.resume_all();
    assert_eq!(get_item(&env.manager, &created.id).status, DownloadStatus::Failed);
    env.manager.shutdown();
}

// ---------------------------------------------------------------------------
// Tests: queue, cancel, remove, categories, settings
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queue_respects_max_concurrent_downloads() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        max_concurrent_downloads: Some(1),
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(96 * 1024, 6);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 20;
    st.chunk_size = 8 * 1024;
    let server = MockServer::start(st).await;

    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/one.bin"), server.url("/two.bin")],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(created.len(), 2);

    // Wait until one is downloading; the other must stay queued.
    let started = wait_until(
        || {
            env.manager
                .list_downloads()
                .iter()
                .any(|i| i.status == DownloadStatus::Downloading)
        },
        5_000,
    )
    .await;
    assert!(started, "no download started");
    let items = env.manager.list_downloads();
    let downloading = items.iter().filter(|i| i.status == DownloadStatus::Downloading).count();
    let queued = items.iter().filter(|i| i.status == DownloadStatus::Queued).count();
    assert_eq!(downloading, 1, "maxConcurrentDownloads=1 must allow only one active download: {:?}", items);
    assert_eq!(queued, 1);

    // Both eventually complete; the first created starts first.
    for item in &created {
        wait_for_status(&env.manager, &item.id, DownloadStatus::Completed, 20_000).await;
    }
    let done1 = get_item(&env.manager, &created[0].id);
    let done2 = get_item(&env.manager, &created[1].id);
    assert!(done1.started_at <= done2.started_at);
    assert_eq!(std::fs::read(&done1.save_path).unwrap(), data);
    assert_eq!(std::fs::read(&done2.save_path).unwrap(), data);

    // Ticker must never have reported two simultaneous active downloads.
    for payload in env.events(EVENT_DOWNLOADS) {
        let arr: Value = serde_json::from_str(&payload).unwrap();
        let active = arr
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["status"] == "downloading")
            .count();
        assert!(active <= 1, "concurrency limit violated in event: {payload}");
    }

    // clear_completed removes history rows but leaves files.
    env.manager.clear_completed();
    assert!(env.manager.list_downloads().is_empty());
    assert!(Path::new(&done1.save_path).is_file());
    assert!(Path::new(&done2.save_path).is_file());

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancel_deletes_partial_and_start_restarts_fresh() {
    let env = TestEnv::new();
    env.settings(base_fast_patch());
    env.manager.start();

    let data = pattern_data(1024 * 1024, 7);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 20;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;

    let created = add_one(&env.manager, &server.url("/cancel.bin"));
    wait_for_downloaded(&env.manager, &created.id, 32 * 1024, 10_000).await;
    let temp_path = get_item(&env.manager, &created.id).temp_path;
    let cancelled = env.manager.cancel_download(&created.id).unwrap();
    assert_eq!(cancelled.status, DownloadStatus::Cancelled);
    assert_eq!(cancelled.downloaded, 0);
    assert!(cancelled.segments.is_empty());

    // Partial file is removed after workers stop.
    let removed = wait_until(|| !Path::new(&temp_path).exists(), 5_000).await;
    assert!(removed, "partial file was not deleted after cancel");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(get_item(&env.manager, &created.id).status, DownloadStatus::Cancelled);

    // Cancelled → start (fresh restart) completes.
    server.set_delay(0, 64 * 1024);
    let restarted = env.manager.start_download(&created.id).unwrap();
    assert_eq!(restarted.status, DownloadStatus::Queued);
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    assert_eq!(std::fs::read(&done.save_path).unwrap(), data);

    // Completed downloads cannot be cancelled.
    assert!(env.manager.cancel_download(&created.id).is_err());
    // start_download on completed is an error.
    assert!(env.manager.start_download(&created.id).is_err());

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_deletes_row_partial_and_completed_file_when_requested() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(64 * 1024, 8);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 30;
    st.chunk_size = 8 * 1024;
    let server = MockServer::start(st).await;

    // 1. Remove an active download → partial is cleaned up, row gone.
    let active = add_one(&env.manager, &server.url("/active.bin"));
    wait_for_downloaded(&env.manager, &active.id, 8 * 1024, 10_000).await;
    let temp_path = get_item(&env.manager, &active.id).temp_path;
    env.manager.remove_download(&active.id, true).unwrap();
    assert!(env.manager.list_downloads().iter().all(|i| i.id != active.id));
    let cleaned = wait_until(|| !Path::new(&temp_path).exists(), 5_000).await;
    assert!(cleaned, "partial file not cleaned up after removing active download");

    // 2. Complete one, then remove with deleteFile=true → file deleted.
    server.set_delay(0, 64 * 1024);
    let done_item = add_one(&env.manager, &server.url("/done.bin"));
    let done = wait_for_status(&env.manager, &done_item.id, DownloadStatus::Completed, 15_000).await;
    assert!(Path::new(&done.save_path).is_file());
    env.manager.remove_download(&done.id, true).unwrap();
    assert!(!Path::new(&done.save_path).exists());
    assert!(env.manager.list_downloads().iter().all(|i| i.id != done.id));

    // 3. Complete another, remove with deleteFile=false → file kept.
    let keep_item = add_one(&env.manager, &server.url("/keep.bin"));
    let keep = wait_for_status(&env.manager, &keep_item.id, DownloadStatus::Completed, 15_000).await;
    env.manager.remove_download(&keep.id, false).unwrap();
    assert!(Path::new(&keep.save_path).is_file());
    assert!(env.manager.list_downloads().iter().all(|i| i.id != keep.id));

    // 4. Removing an unknown id errors.
    assert!(env.manager.remove_download("does-not-exist", false).is_err());

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn category_override_moves_files_and_locks_category() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        browser_capture_enabled: Some(true),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(64 * 1024, 10);
    let mut st = MockState::new(data.clone());
    st.content_disposition = Some("attachment; filename=\"setup.exe\"".to_string());
    st.chunk_delay_ms = 20;
    st.chunk_size = 8 * 1024;
    let server = MockServer::start(st).await;

    // Paused at creation, category overridden before the first byte.
    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/dl")],
            start: Some(false),
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(created.status, DownloadStatus::Paused);
    assert_eq!(created.category, Category::Other);
    assert!(!created.category_locked);
    let old_save = created.save_path.clone();
    assert!(old_save.contains("Other"));

    let moved = env.manager.set_download_category(&created.id, Category::Documents).unwrap();
    assert_eq!(moved.category, Category::Documents);
    assert!(moved.category_locked);
    assert!(moved.save_path.contains("Documents"));
    assert_ne!(moved.save_path, old_save);
    assert_eq!(moved.temp_path, format!("{}.goliath.part", moved.save_path));

    // Resume → probes; filename updates from Content-Disposition, category stays locked.
    env.manager.resume_download(&created.id).unwrap();
    wait_for_downloaded(&env.manager, &created.id, 8 * 1024, 10_000).await;
    // While downloading the category cannot be changed.
    let err = env.manager.set_download_category(&created.id, Category::Videos).unwrap_err();
    assert!(err.contains("Pause the download before changing its category"), "unexpected error: {err}");

    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    assert_eq!(done.filename, "setup.exe");
    assert_eq!(done.category, Category::Documents, "locked category must not be reclassified");
    assert!(done.category_locked);
    assert!(done.save_path.contains("Documents"));
    assert!(Path::new(&done.save_path).is_file());
    assert!(!Path::new(&old_save).exists());

    // Completed → move to Videos; the file is relocated on disk.
    let moved_done = env.manager.set_download_category(&created.id, Category::Videos).unwrap();
    assert_eq!(moved_done.category, Category::Videos);
    assert!(moved_done.save_path.contains("Videos"));
    assert!(Path::new(&moved_done.save_path).is_file());
    assert_eq!(std::fs::read(&moved_done.save_path).unwrap(), data);
    assert!(!Path::new(&done.save_path).exists());

    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unique_filenames_avoid_disk_and_row_collisions() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        organize_by_category: Some(false),
        ..Default::default()
    });
    // Existing file on disk.
    std::fs::write(env.downloads.join("file.bin"), b"existing").unwrap();

    let items = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![
                "https://example.invalid/a/file.bin".to_string(),
                "https://example.invalid/b/file.bin".to_string(),
                "https://example.invalid/a/file.bin".to_string(),
            ],
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
    // Third URL is a duplicate of the first (paused counts as active) → skipped.
    assert_eq!(items.len(), 2);
    assert!(items[0].save_path.ends_with("file (1).bin"));
    assert!(items[1].save_path.ends_with("file (2).bin"));
    assert!(items[0].save_path.starts_with(env.downloads.to_string_lossy().as_ref()));

    // Invalid URL only → error.
    let err = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec!["ftp://example.com/file.zip".to_string()],
            ..Default::default()
        })
        .unwrap_err();
    assert!(err.to_lowercase().contains("invalid url"));

    // Empty request → error.
    assert!(env
        .manager
        .add_downloads(AddDownloadsRequest::default())
        .is_err());

    // Custom filename only applies to single-URL requests; sanitized.
    let custom = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec!["https://example.invalid/a/file.bin".to_string()],
            filename: Some("My: Custom?.bIN".to_string()),
            category: Some(Category::Audio),
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
    // Same URL as an existing paused download → skipped.
    assert!(custom.is_empty());

    let custom = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec!["https://example.invalid/other/file2.bin".to_string()],
            filename: Some("My: Custom?.bin".to_string()),
            category: Some(Category::Audio),
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(custom.len(), 1);
    assert_eq!(custom[0].filename, "My_ Custom_.bin");
    assert_eq!(custom[0].category, Category::Audio);
    assert!(custom[0].category_locked);
    // organizeByCategory is disabled in this test, so the file lives directly in downloads/.
    assert_eq!(
        PathBuf::from(&custom[0].save_path),
        env.downloads.join("My_ Custom_.bin")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_validation_and_live_rate_limit_updates() {
    let env = TestEnv::new();
    env.settings(base_fast_patch());
    env.manager.start();

    // Clamping and normalization.
    let updated = env
        .manager
        .update_settings(SettingsPatch {
            max_concurrent_downloads: Some(99),
            connections_per_download: Some(0),
            min_segment_size_mb: Some(0.001),
            global_speed_limit_kbps: Some(64),
            organize_by_category: Some(true),
            category_folders: Some(BTreeMap::from([(Category::Videos, "Films/Bad".to_string())])),
            custom_rules: Some(vec![
                CategoryRule { id: "".into(), pattern: "  .zip ".into(), category: Category::Programs, enabled: true },
                CategoryRule { id: "x".into(), pattern: "   ".into(), category: Category::Audio, enabled: true },
                CategoryRule { id: "x".into(), pattern: "domain:example.com".into(), category: Category::Videos, enabled: false },
            ]),
            update_manifest_url: Some("".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(updated.max_concurrent_downloads, 8);
    assert_eq!(updated.connections_per_download, 1);
    assert!((updated.min_segment_size_mb - 0.25).abs() < 1e-9);
    assert_eq!(updated.global_speed_limit_kbps, 64);
    assert_eq!(updated.rate_bps(), 64 * 128);
    // Partial categoryFolders map is completed with defaults; unsafe characters sanitized.
    assert_eq!(updated.category_folders.len(), 7);
    assert_eq!(updated.category_folders.get(&Category::Videos).map(String::as_str), Some("Films_Bad"));
    assert_eq!(updated.category_folders.get(&Category::Audio).map(String::as_str), Some("Audio"));
    // Rules: empty pattern dropped, duplicate id regenerated.
    assert_eq!(updated.custom_rules.len(), 2);
    assert_eq!(updated.custom_rules[0].pattern, ".zip");
    assert!(!updated.custom_rules[0].id.is_empty());
    assert!(!updated.custom_rules[1].id.is_empty());
    assert_ne!(updated.custom_rules[0].id, updated.custom_rules[1].id);
    // Empty manifest URL resolves to the default.
    assert_eq!(updated.effective_manifest_url(), crate::models::DEFAULT_UPDATE_MANIFEST_URL);

    // Validation errors.
    assert!(env
        .manager
        .update_settings(SettingsPatch { download_dir: Some("   ".into()), ..Default::default() })
        .is_err());
    assert!(env
        .manager
        .update_settings(SettingsPatch { update_manifest_url: Some("ftp://example.com/x".into()), ..Default::default() })
        .is_err());
    // Settings from the failed patches are unchanged.
    assert_eq!(env.manager.settings_snapshot().global_speed_limit_kbps, 64);
    // Reset the limit so the following download is quick.
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(0), ..Default::default() })
        .unwrap();

    // Global settings drive only the shared global bucket; per-download
    // limiters keep following each item's own speed_limit_kbps (0 here).
    let data = pattern_data(512 * 1024, 11);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 15;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;
    env.manager
        .update_settings(SettingsPatch {
            connections_per_download: Some(2),
            min_segment_size_mb: Some(0.25),
            ..Default::default()
        })
        .unwrap();
    let created = add_one(&env.manager, &server.url("/rate.bin"));
    wait_for_downloaded(&env.manager, &created.id, 16 * 1024, 10_000).await;
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(50), ..Default::default() })
        .unwrap();
    let (global_rate, per_rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 50 * 128);
    assert_eq!(per_rates.len(), 1);
    assert_eq!(per_rates[0].0, created.id);
    assert_eq!(
        per_rates[0].1, 0,
        "global update must not overwrite per-download limiters: {per_rates:?}"
    );
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(0), ..Default::default() })
        .unwrap();
    let (global_rate, per_rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 0);
    assert_eq!(per_rates[0].1, 0);

    server.set_delay(0, 64 * 1024);
    wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    env.manager.shutdown();
}

// ---------------------------------------------------------------------------
// Tests: per-download speed limits
// ---------------------------------------------------------------------------

#[test]
fn per_download_speed_limit_persists_clamps_and_serializes() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mgr = DownloadManager::new(&data_dir, EventBus::Test(log.clone())).unwrap();
    mgr.update_settings(SettingsPatch {
        download_dir: Some(downloads.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();

    // No runtime is started, so downloads stay queued and never hit the network.
    let item = add_one(&mgr, "https://example.invalid/limited.bin");
    assert_eq!(item.speed_limit_kbps, 0, "new downloads start unlimited");
    assert_eq!(serde_json::to_value(&item).unwrap()["speedLimitKbps"], 0);

    // Clamped to 0..=10,000,000.
    let clamped = mgr.set_download_speed_limit(&item.id, 12_345_678).unwrap();
    assert_eq!(clamped.speed_limit_kbps, MAX_SPEED_LIMIT_KBPS);
    assert_eq!(clamped.speed_limit_kbps, 10_000_000);
    assert_eq!(serde_json::to_value(&clamped).unwrap()["speedLimitKbps"], 10_000_000);

    // A normal value is stored verbatim and 0 restores unlimited.
    assert_eq!(mgr.set_download_speed_limit(&item.id, 256).unwrap().speed_limit_kbps, 256);
    assert_eq!(get_item(&mgr, &item.id).speed_limit_kbps, 256);
    assert_eq!(mgr.set_download_speed_limit(&item.id, 0).unwrap().speed_limit_kbps, 0);
    assert_eq!(mgr.set_download_speed_limit(&item.id, 640).unwrap().speed_limit_kbps, 640);
    // Unknown download id.
    assert!(mgr.set_download_speed_limit("does-not-exist", 100).is_err());

    // The state-change event carries the new camelCase field.
    let last_event = log
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(name, _)| name == EVENT_DOWNLOADS)
        .unwrap()
        .1
        .clone();
    let arr: Value = serde_json::from_str(&last_event).unwrap();
    assert_eq!(arr[0]["speedLimitKbps"], 640);

    // Persisted in SQLite and returned after reopening.
    let db = crate::db::Database::open(&data_dir.join("goliath.db")).unwrap();
    let row = db
        .load_downloads()
        .unwrap()
        .into_iter()
        .find(|r| r.id == item.id)
        .unwrap();
    assert_eq!(row.speed_limit_kbps, 640);
    drop(db);
    let reopened = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
    assert_eq!(get_item(&reopened, &item.id).speed_limit_kbps, 640);
    // Item JSON contract still exposes it after reload.
    let json = serde_json::to_value(get_item(&reopened, &item.id)).unwrap();
    assert_eq!(json["speedLimitKbps"], 640);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_download_limiters_are_independent_and_global_updates_leave_them_alone() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        max_concurrent_downloads: Some(2),
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(512 * 1024, 21);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 25;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;

    // Create two paused downloads with distinct per-download limits.
    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/a.bin"), server.url("/b.bin")],
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(created.len(), 2);
    let id_a = created[0].id.clone();
    let id_b = created[1].id.clone();
    assert_eq!(env.manager.set_download_speed_limit(&id_a, 400).unwrap().speed_limit_kbps, 400);
    assert_eq!(env.manager.set_download_speed_limit(&id_b, 0).unwrap().speed_limit_kbps, 0);

    // Global limit is set BEFORE the runners start: per-download limiters must
    // still be initialized from each item's own field, not from the global rate.
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(77), ..Default::default() })
        .unwrap();
    env.manager.start_download(&id_a).unwrap();
    env.manager.start_download(&id_b).unwrap();
    let both_live = wait_until(
        || {
            let (_, rates) = env.manager.limiter_rates();
            rates.len() == 2
                && env
                    .manager
                    .list_downloads()
                    .iter()
                    .all(|i| i.status == DownloadStatus::Downloading)
        },
        10_000,
    )
    .await;
    assert!(both_live, "downloads did not reach the live state");

    let rate_of = |rates: &[(String, u64)], id: &str| -> u64 {
        rates
            .iter()
            .find(|(rid, _)| rid == id)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("no live limiter for {id}"))
    };
    let (global_rate, rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 77 * 128);
    assert_eq!(rate_of(&rates, &id_a), 400 * 128, "runner must init from item.speed_limit_kbps");
    assert_eq!(rate_of(&rates, &id_b), 0, "item with limit 0 stays unlimited even with a global limit");

    // Changing global settings changes only the global bucket.
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(50), ..Default::default() })
        .unwrap();
    let (global_rate, rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 50 * 128);
    assert_eq!(rate_of(&rates, &id_a), 400 * 128);
    assert_eq!(rate_of(&rates, &id_b), 0);
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(0), ..Default::default() })
        .unwrap();
    let (global_rate, rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 0);
    assert_eq!(rate_of(&rates, &id_a), 400 * 128);
    assert_eq!(rate_of(&rates, &id_b), 0);

    // Live update of A's limit changes A immediately and leaves B untouched.
    let updated_a = env.manager.set_download_speed_limit(&id_a, 250).unwrap();
    assert_eq!(updated_a.speed_limit_kbps, 250);
    let (global_rate, rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 0);
    assert_eq!(rate_of(&rates, &id_a), 250 * 128);
    assert_eq!(rate_of(&rates, &id_b), 0, "other active download's limiter must be unchanged");

    // Clamping applies live as well and still only affects the target download.
    env.manager.set_download_speed_limit(&id_b, 999_999_999).unwrap();
    let (_, rates) = env.manager.limiter_rates();
    assert_eq!(rate_of(&rates, &id_a), 250 * 128);
    assert_eq!(rate_of(&rates, &id_b), MAX_SPEED_LIMIT_KBPS * 128);
    assert_eq!(get_item(&env.manager, &id_b).speed_limit_kbps, MAX_SPEED_LIMIT_KBPS);

    // Lift A's limit (B's clamped MAX is effectively unlimited) so both finish quickly.
    env.manager.set_download_speed_limit(&id_a, 0).unwrap();
    server.set_delay(0, 64 * 1024);
    for item in &created {
        let done = wait_for_status(&env.manager, &item.id, DownloadStatus::Completed, 20_000).await;
        assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
    }
    // Per-download fields survive completion (A was lifted to 0, B kept its clamped value).
    let finished_a = get_item(&env.manager, &id_a);
    let finished_b = get_item(&env.manager, &id_b);
    assert_eq!(finished_a.speed_limit_kbps, 0);
    assert_eq!(finished_b.speed_limit_kbps, MAX_SPEED_LIMIT_KBPS);
    env.manager.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_stream_runner_initializes_and_updates_per_download_limiter() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(4),
        global_speed_limit_kbps: Some(33),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(256 * 1024 + 3, 22);
    let mut st = MockState::new(data.clone());
    st.support_ranges = false;
    st.chunk_delay_ms = 10;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;

    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/single.bin")],
            start: Some(false),
            ..Default::default()
        })
        .unwrap()
        .remove(0);
    env.manager.set_download_speed_limit(&created.id, 600).unwrap();
    env.manager.start_download(&created.id).unwrap();
    let live = wait_until(
        || env.manager.limiter_rates().1.iter().any(|(id, _)| *id == created.id),
        10_000,
    )
    .await;
    assert!(live, "single-stream download did not become live");

    let (global_rate, rates) = env.manager.limiter_rates();
    assert_eq!(global_rate, 33 * 128);
    let per_rate = |mgr: &Arc<DownloadManager>| -> u64 {
        mgr.limiter_rates()
            .1
            .into_iter()
            .find(|(id, _)| *id == created.id)
            .map(|(_, r)| r)
            .unwrap_or_else(|| panic!("no live limiter for single-stream download"))
    };
    assert_eq!(
        rates.iter().find(|(id, _)| *id == created.id).unwrap().1,
        600 * 128,
        "single-stream per-download limiter must come from item.speed_limit_kbps"
    );

    // Live update applies to the single-stream download.
    env.manager.set_download_speed_limit(&created.id, 120).unwrap();
    assert_eq!(per_rate(&env.manager), 120 * 128);
    // Global settings change leaves the item limiter alone.
    env.manager
        .update_settings(SettingsPatch { global_speed_limit_kbps: Some(0), ..Default::default() })
        .unwrap();
    let (global_rate, _) = env.manager.limiter_rates();
    assert_eq!(global_rate, 0);
    assert_eq!(per_rate(&env.manager), 120 * 128);

    // Lift the limit and let it finish.
    env.manager.set_download_speed_limit(&created.id, 0).unwrap();
    assert_eq!(per_rate(&env.manager), 0);
    server.set_delay(0, 64 * 1024);
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    assert!(!done.supports_ranges);
    assert_eq!(done.speed_limit_kbps, 0);
    assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
    env.manager.shutdown();
}

// ---------------------------------------------------------------------------
// Tests: disk-space preflight & error classification
// ---------------------------------------------------------------------------

#[test]
fn formats_sizes_like_the_frontend() {
    use crate::manager::format_bytes;
    assert_eq!(format_bytes(0), "0 B");
    assert_eq!(format_bytes(1), "1 B");
    assert_eq!(format_bytes(999), "999 B");
    assert_eq!(format_bytes(1023), "1023 B");
    assert_eq!(format_bytes(1024), "1 KB");
    assert_eq!(format_bytes(1536), "1.5 KB");
    assert_eq!(format_bytes(1500), "1.46 KB");
    assert_eq!(format_bytes(1_048_576), "1 MB");
    assert_eq!(format_bytes(816 * 1024 * 1024), "816 MB");
    assert_eq!(format_bytes(54_656_099_261), "50.9 GB");
    assert_eq!(format_bytes(9_019_431_322), "8.4 GB");
    assert_eq!(format_bytes(10 * 1024 * 1024 * 1024), "10 GB");
    assert_eq!(format_bytes(100 * 1024 * 1024 * 1024), "100 GB");
    assert_eq!(format_bytes(1024u64.pow(4)), "1 TB");
    assert_eq!(format_bytes(1024u64.pow(5)), "1 PB");
    assert_eq!(format_bytes(u64::MAX), "16384 PB");
}

#[test]
fn free_space_preflight_decision_and_message() {
    use crate::manager::check_space_needed;

    // Enough space (including an exact fit) → no message.
    assert!(check_space_needed(0, 0, "a.zip", r"C:\DL", "C:").is_none());
    assert!(check_space_needed(1000, 1000, "a.zip", r"C:\DL", "C:").is_none());
    assert!(check_space_needed(999, 1000, "a.zip", r"C:\DL", "C:").is_none());
    assert!(check_space_needed(0, 1, "a.zip", r"C:\DL", "C:").is_none());

    // The reported regression scenario: 50.9 GB file, 8.4 GB free on C:.
    let message = check_space_needed(
        54_656_099_261,
        9_019_431_322,
        "name.zip",
        r"C:\Users\User\Downloads\Compressed",
        "C:",
    )
    .expect("insufficient space must produce a detail message");
    assert_eq!(
        message,
        r#"Not enough free space to save "name.zip" (needs 50.9 GB, but only 8.4 GB is free on C:). Folder: C:\Users\User\Downloads\Compressed. Change the download folder in Settings or free up space, then retry."#
    );

    // Zero free space formats as "0 B".
    let zero = check_space_needed(1024, 0, "a.bin", r"D:\Dl", "D:").unwrap();
    assert_eq!(
        zero,
        r#"Not enough free space to save "a.bin" (needs 1 KB, but only 0 B is free on D:). Folder: D:\Dl. Change the download folder in Settings or free up space, then retry."#
    );
}

#[test]
fn drive_root_labels() {
    use crate::manager::drive_root_label;
    #[cfg(windows)]
    {
        assert_eq!(drive_root_label(Path::new(r"C:\Users\User\Downloads\Compressed")), "C:");
        assert_eq!(drive_root_label(Path::new(r"d:\data\file.bin")), "D:");
        assert_eq!(
            drive_root_label(Path::new(r"\\server\share\dir\file.bin")),
            r"\\server\share"
        );
    }
    #[cfg(not(windows))]
    {
        assert_eq!(drive_root_label(Path::new("/home/user/Downloads")), "/");
    }
}

#[test]
fn classifies_storage_full_errors_and_enospc_messages() {
    use crate::manager::{is_out_of_space_message, is_storage_full_error};

    #[cfg(windows)]
    {
        // Windows ERROR_DISK_FULL (112) / ERROR_HANDLE_DISK_FULL (39).
        assert!(is_storage_full_error(&std::io::Error::from_raw_os_error(112)));
        assert!(is_storage_full_error(&std::io::Error::from_raw_os_error(39)));
        // Access denied (5) is an ordinary disk error.
        assert!(!is_storage_full_error(&std::io::Error::from_raw_os_error(5)));
    }
    #[cfg(unix)]
    {
        // Unix ENOSPC (28).
        assert!(is_storage_full_error(&std::io::Error::from_raw_os_error(28)));
        assert!(!is_storage_full_error(&std::io::Error::from_raw_os_error(13)));
    }

    // Wording-based classification works on every platform (and for wrapped OS errors).
    for text in [
        "There is not enough space on the disk. (os error 112)",
        "No space left on device (os error 28)",
        "storage full",
        "Disk full while writing",
    ] {
        let err = std::io::Error::new(std::io::ErrorKind::Other, text);
        assert!(is_storage_full_error(&err), "should be storage-full: {text}");
    }
    let denied = std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "Access is denied. (os error 5)",
    );
    assert!(!is_storage_full_error(&denied));

    assert!(is_out_of_space_message(
        "Failed to write data to disk: There is not enough space on the disk. (os error 112)"
    ));
    assert!(is_out_of_space_message(
        "Failed to write data to disk: No space left on device (os error 28)"
    ));
    assert!(is_out_of_space_message("STORAGE FULL"));
    assert!(is_out_of_space_message("not enough space"));
    assert!(!is_out_of_space_message(
        "Failed to write data to disk: Access is denied. (os error 5)"
    ));
    assert!(!is_out_of_space_message(""));
}

#[test]
fn create_partial_file_preflight_fails_without_touching_partial() {
    use crate::manager::{create_partial_file, drive_root_label};

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Downloads").join("Compressed");
    let path = folder.join("name.zip.goliath.part");

    // No existing partial: an impossible size is rejected before any file is created.
    let failure = create_partial_file(&path, Some(u64::MAX), "name.zip").unwrap_err();
    assert_eq!(failure.code, "insufficient_space");
    assert!(failure.message.contains("\"name.zip\""), "message: {}", failure.message);
    assert!(failure.message.contains("needs 16384 PB"), "message: {}", failure.message);
    assert!(failure.message.contains("is free on"), "message: {}", failure.message);
    assert!(
        failure.message.contains(&format!("Folder: {}.", folder.display())),
        "message: {}",
        failure.message
    );
    assert!(failure
        .message
        .ends_with("Change the download folder in Settings or free up space, then retry."));
    assert!(!path.exists(), "preflight failure must not create the partial file");

    // Existing partial: counts as reclaimable space, and stays untouched on failure.
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(&path, b"existing partial bytes").unwrap();
    let failure = create_partial_file(&path, Some(u64::MAX), "name.zip").unwrap_err();
    assert_eq!(failure.code, "insufficient_space");
    let root = drive_root_label(&folder);
    assert!(
        failure.message.contains(&format!("is free on {root}).")),
        "message should name the drive root {root}: {}",
        failure.message
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"existing partial bytes",
        "preflight failure must not modify an existing partial file"
    );

    // Normal creation still works and reuses/truncates an existing partial.
    let small = folder.join("small.bin.goliath.part");
    let file = create_partial_file(&small, Some(4096), "small.bin").unwrap();
    assert_eq!(file.metadata().unwrap().len(), 4096);
    drop(file);
    let file = create_partial_file(&small, Some(2048), "small.bin").unwrap();
    assert_eq!(file.metadata().unwrap().len(), 2048);
    drop(file);
    // Single-stream (no preallocation) creates an empty file.
    let empty = folder.join("stream.bin.goliath.part");
    std::fs::write(&empty, b"stale").unwrap();
    let file = create_partial_file(&empty, None, "stream.bin").unwrap();
    assert_eq!(file.metadata().unwrap().len(), 0);
}

#[test]
fn resume_preflight_rejects_growth_and_leaves_partial_untouched() {
    use crate::manager::open_partial_resume;

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("dl");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("big.zip.goliath.part");
    std::fs::write(&path, b"partial-bytes").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 13);

    // Growing to an impossible size is rejected before set_len; file untouched.
    let failure = open_partial_resume(&path, u64::MAX, "big.zip").unwrap_err();
    assert_eq!(failure.code, "insufficient_space");
    assert!(failure.message.contains("\"big.zip\""), "message: {}", failure.message);
    assert!(failure.message.contains("needs 16384 PB"), "message: {}", failure.message);
    assert!(
        failure.message.contains(&format!("Folder: {}.", folder.display())),
        "message: {}",
        failure.message
    );
    assert!(failure
        .message
        .ends_with("Change the download folder in Settings or free up space, then retry."));
    assert_eq!(std::fs::read(&path).unwrap(), b"partial-bytes");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 13);

    // No growth needed: opens fine.
    {
        let file = open_partial_resume(&path, 13, "big.zip").unwrap();
        assert_eq!(file.metadata().unwrap().len(), 13);
    }
    // Shrinking does not need free space and is allowed.
    {
        let file = open_partial_resume(&path, 4, "big.zip").unwrap();
        assert_eq!(file.metadata().unwrap().len(), 4);
    }
    // Missing partial → "disk" failure with path + OS detail.
    let missing = folder.join("missing.part");
    let failure = open_partial_resume(&missing, 10, "x.zip").unwrap_err();
    assert_eq!(failure.code, "disk");
    assert!(failure.message.contains("missing.part"), "message: {}", failure.message);
    assert!(
        failure.message.contains("Failed to open the partial file"),
        "message: {}",
        failure.message
    );
    assert!(!missing.exists());
}

#[test]
fn engine_disk_failures_are_classified_and_reclassified() {
    use crate::engine::RunFailure;
    use crate::manager::reclassify_disk_failure;

    let env = TestEnv::new(); // no runtime: the queued download never starts
    let item = add_one(&env.manager, "https://example.invalid/big-file.zip");
    let expected_folder = env.downloads.join("Compressed").display().to_string();

    // Generic disk failures stay "disk" with their detail intact.
    let generic =
        RunFailure::new("disk", "Failed to write data to disk: Access is denied. (os error 5)");
    let result = reclassify_disk_failure(&env.manager, &item.id, generic.clone());
    assert_eq!(result.code, "disk");
    assert_eq!(result.message, generic.message);

    // Non-disk codes are never touched, even if the text mentions space.
    let network = RunFailure::new("network", "not enough space");
    let result = reclassify_disk_failure(&env.manager, &item.id, network);
    assert_eq!(result.code, "network");

    // ENOSPC-style disk failures become "insufficient_space" with context.
    for raw in [
        "Failed to write data to disk: There is not enough space on the disk. (os error 112)",
        "Failed to write data to disk: No space left on device (os error 28)",
        "Failed to write data to disk: storage full",
    ] {
        let result =
            reclassify_disk_failure(&env.manager, &item.id, RunFailure::new("disk", raw));
        assert_eq!(result.code, "insufficient_space", "raw: {raw}");
        assert!(result.message.starts_with("Not enough free space"), "msg: {}", result.message);
        assert!(result.message.contains("\"big-file.zip\""), "msg: {}", result.message);
        assert!(
            result.message.contains(&format!("Folder: {expected_folder}.")),
            "msg: {}",
            result.message
        );
        assert!(
            result
                .message
                .contains("Change the download folder in Settings or free up space, then retry."),
            "msg: {}",
            result.message
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_after_failure_before_start_uses_new_download_folder() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(96 * 1024, 31);
    let mut st = MockState::new(data.clone());
    // First request (the probe) gets HTTP 503 → failure before any bytes are written.
    st.fail_first_requests = 1;
    let server = MockServer::start(st).await;

    let created = add_one(&env.manager, &server.url("/report.dat"));
    assert_eq!(created.category, Category::Other);
    let failed = wait_for_status(&env.manager, &created.id, DownloadStatus::Failed, 10_000).await;
    assert_eq!(failed.error_code.as_deref(), Some("http_5xx"));
    assert_eq!(failed.downloaded, 0);
    let old_save = PathBuf::from(&failed.save_path);
    let old_temp = PathBuf::from(&failed.temp_path);
    assert!(old_save.starts_with(env.downloads.join("Other")));
    assert!(!old_save.exists());
    assert!(!old_temp.exists());
    assert!(failed.segments.iter().all(|s| s.downloaded == 0));

    // User changes the download folder to a second directory (another drive in real life).
    let new_downloads = env._dir.path().join("downloads_new");
    std::fs::create_dir_all(&new_downloads).unwrap();
    env.settings(SettingsPatch {
        download_dir: Some(new_downloads.to_string_lossy().into_owned()),
        ..Default::default()
    });
    // Until a retry starts, the failed row still reports its previous path.
    assert_eq!(get_item(&env.manager, &created.id).save_path, old_save.to_string_lossy());

    // Server recovers; retry with 0 downloaded bytes must recompute paths in the new folder.
    server.state.lock().unwrap().fail_first_requests = 0;
    let retried = env.manager.retry_download(&created.id).unwrap();
    assert_eq!(retried.status, DownloadStatus::Queued);

    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    let expected_save = new_downloads.join("Other").join("report.dat");
    let expected_temp = PathBuf::from(format!("{}.goliath.part", expected_save.display()));
    assert_eq!(PathBuf::from(&done.save_path), expected_save);
    assert_eq!(PathBuf::from(&done.temp_path), expected_temp);
    assert!(
        !Path::new(&done.save_path).starts_with(&env.downloads),
        "file must not land in the old folder: {}",
        done.save_path
    );
    assert_eq!(std::fs::read(&expected_save).unwrap(), data);
    assert_eq!(done.downloaded, data.len() as u64);
    assert!(!expected_temp.exists());
    assert!(!old_save.exists());
    assert!(!old_temp.exists());
    assert!(!env.downloads.join("Other").join("report.dat").exists());
    assert!(!env.downloads.join("Other").join("report.dat.goliath.part").exists());

    env.manager.shutdown();
}

// ---------------------------------------------------------------------------
// Tests: browser download confirmation & save-folder options
// ---------------------------------------------------------------------------

fn created_pending(outcome: PendingAddOutcome) -> PendingConfirmation {
    match outcome {
        PendingAddOutcome::Created(confirmation) => confirmation,
        other => panic!("expected a new pending confirmation, got {other:?}"),
    }
}

fn pending_input(url: &str) -> PendingDownloadInput {
    PendingDownloadInput {
        url: url.to_string(),
        ..Default::default()
    }
}

#[test]
fn pending_browser_downloads_dedupe_emit_event_and_cancel() {
    let env = TestEnv::new(); // no runtime started: nothing can start downloading
    let url_a = "https://cdn.example.com/files/archive.zip";
    let url_b = "https://cdn.example.com/files/other.bin";

    // New pending entry: event emitted, hidden headers kept internally only.
    let input = PendingDownloadInput {
        url: url_a.to_string(),
        filename: Some("  archive.zip  ".into()),
        mime_type: Some("application/zip".into()),
        size: Some(2048),
        page_url: Some("https://example.com/page".into()),
        referrer: Some("https://example.com/ref".into()),
        cookies: Some("session=secret".into()),
        user_agent: Some("UA/Test".into()),
    };
    let first = created_pending(env.manager.add_pending_browser_download(input));
    assert!(!first.id.is_empty());
    assert_eq!(first.url, url_a);
    assert_eq!(first.filename.as_deref(), Some("archive.zip"));
    assert_eq!(first.mime_type.as_deref(), Some("application/zip"));
    assert_eq!(first.size, Some(2048));
    assert_eq!(first.host.as_deref(), Some("cdn.example.com"));
    assert!(first.created_at > 0);
    // Nothing was added to the download list.
    assert!(env.manager.list_downloads().is_empty());
    let events = env.events(EVENT_CONFIRM_REQUESTED);
    assert_eq!(events.len(), 1);
    let ev: Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(ev["id"], first.id);
    assert_eq!(ev["url"], url_a);
    assert_eq!(ev["filename"], "archive.zip");
    assert_eq!(ev["mimeType"], "application/zip");
    assert_eq!(ev["size"], 2048);
    assert_eq!(ev["host"], "cdn.example.com");
    assert!(ev.get("cookies").is_none());
    assert!(ev.get("userAgent").is_none());
    // Hidden metadata is retained for prepare/confirm.
    let hidden = env.manager.get_pending(&first.id).unwrap();
    assert_eq!(hidden.cookies.as_deref(), Some("session=secret"));
    assert_eq!(hidden.user_agent.as_deref(), Some("UA/Test"));
    assert_eq!(hidden.referrer.as_deref(), Some("https://example.com/ref"));
    assert_eq!(hidden.page_url.as_deref(), Some("https://example.com/page"));

    // Same URL again → pending duplicate, no new entry and no new event.
    let dup = env.manager.add_pending_browser_download(PendingDownloadInput {
        url: url_a.to_string(),
        filename: Some("ignored.zip".into()),
        size: Some(1),
        ..Default::default()
    });
    match dup {
        PendingAddOutcome::PendingDuplicate(confirmation) => {
            assert_eq!(confirmation.id, first.id);
            assert_eq!(confirmation.filename.as_deref(), Some("archive.zip"));
        }
        other => panic!("expected PendingDuplicate, got {other:?}"),
    }
    assert_eq!(env.manager.list_pending_confirmations().len(), 1);
    assert_eq!(env.events(EVENT_CONFIRM_REQUESTED).len(), 1);

    // A second distinct URL is listed newest first.
    let second = created_pending(
        env.manager
            .add_pending_browser_download(pending_input(url_b)),
    );
    let listed = env.manager.list_pending_confirmations();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, second.id);
    assert_eq!(listed[1].id, first.id);
    assert_eq!(env.events(EVENT_CONFIRM_REQUESTED).len(), 2);

    // An active (queued/downloading/paused) download with the same URL wins:
    // the outcome reports the existing download instead of queueing a pending one.
    let active = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![url_a.to_string()],
            start: Some(false),
            ..Default::default()
        })
        .unwrap()
        .remove(0);
    match env
        .manager
        .add_pending_browser_download(pending_input(url_a))
    {
        PendingAddOutcome::ActiveDuplicate(item) => {
            assert_eq!(item.id, active.id);
            assert_eq!(item.status, DownloadStatus::Paused);
        }
        other => panic!("expected ActiveDuplicate, got {other:?}"),
    }
    // Existing pending entries are untouched.
    assert_eq!(env.manager.list_pending_confirmations().len(), 2);

    // Cancel / remove semantics.
    assert!(env.manager.cancel_pending_download(&second.id).is_ok());
    assert!(env.manager.get_pending(&second.id).is_none());
    assert_eq!(
        env.manager.cancel_pending_download(&second.id).unwrap_err(),
        "Pending download not found"
    );
    let removed = env.manager.remove_pending(&first.id).unwrap();
    assert_eq!(removed.id, first.id);
    assert!(env.manager.list_pending_confirmations().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepare_download_confirmation_probes_and_falls_back() {
    let env = TestEnv::new();

    // Ranged server with Content-Disposition and MIME metadata.
    let data = pattern_data(200 * 1024, 51);
    let mut st = MockState::new(data.clone());
    st.content_disposition = Some("attachment; filename=\"probe-name.zip\"".to_string());
    st.content_type = "application/zip".to_string();
    let server = MockServer::start(st).await;

    // 1. No suggested filename → Content-Disposition wins, probe metadata wins over pending metadata.
    let url_a = server.url("/ignored.bin");
    let pending_a = created_pending(env.manager.add_pending_browser_download(
        PendingDownloadInput {
            url: url_a.clone(),
            filename: None,
            mime_type: Some("application/x-custom".into()),
            size: Some(999),
            page_url: Some("https://example.com/page".into()),
            referrer: Some("https://example.com/ref".into()),
            cookies: Some("session=secret".into()),
            user_agent: Some("UA/Test".into()),
            ..Default::default()
        },
    ));
    let details = env
        .manager
        .prepare_download_confirmation(&pending_a.id)
        .await
        .unwrap();
    assert_eq!(details.id, pending_a.id);
    assert_eq!(details.url, url_a);
    assert_eq!(details.final_url, url_a);
    assert_eq!(details.filename, "probe-name.zip");
    assert_eq!(details.mime_type.as_deref(), Some("application/zip"));
    assert_eq!(details.size, data.len() as u64);
    assert_eq!(details.host.as_deref(), Some("127.0.0.1"));
    assert!(details.supports_ranges);
    assert!(details.resumable);
    assert_eq!(details.category, Category::Compressed);
    assert_eq!(
        details.save_dir,
        env.downloads.join("Compressed").to_string_lossy()
    );
    assert!(details.free_space_bytes > 0);
    assert_eq!(details.source, "browser");
    // Preparing is read-only: the pending entry still exists.
    assert!(env.manager.get_pending(&pending_a.id).is_some());
    assert_eq!(env.manager.list_pending_confirmations().len(), 1);

    // 2. Suggested filename is sanitized and wins over Content-Disposition.
    let pending_b = created_pending(
        env.manager
            .add_pending_browser_download(PendingDownloadInput {
                url: server.url("/ignored2.bin"),
                filename: Some("my:custom?.exe".into()),
                ..Default::default()
            }),
    );
    let details_b = env
        .manager
        .prepare_download_confirmation(&pending_b.id)
        .await
        .unwrap();
    assert_eq!(details_b.filename, "my_custom_.exe");
    assert_eq!(details_b.category, Category::Programs);
    assert_eq!(details_b.save_dir, env.downloads.join("Programs").to_string_lossy());
    assert_eq!(details_b.mime_type.as_deref(), Some("application/zip"));
    assert_eq!(details_b.size, data.len() as u64);

    // 2b. Browser-supplied UUID placeholder (old extension + GitHub release-assets
    // redirect) is dropped so Content-Disposition provides the real filename.
    let uuid = "81fd25fd-a56b-491c-a434-ad50bca8a769";
    let pending_uuid = created_pending(env.manager.add_pending_browser_download(
        PendingDownloadInput {
            url: server.url(&format!("/{uuid}")),
            filename: Some(uuid.into()),
            ..Default::default()
        },
    ));
    assert_eq!(env.manager.get_pending(&pending_uuid.id).unwrap().filename, None);
    let details_uuid = env
        .manager
        .prepare_download_confirmation(&pending_uuid.id)
        .await
        .unwrap();
    assert_eq!(details_uuid.filename, "probe-name.zip");
    assert_eq!(details_uuid.category, Category::Compressed);
    assert_eq!(details_uuid.mime_type.as_deref(), Some("application/zip"));

    // 3. Failing server (HTTP 503 on probe) → graceful fallback to pending metadata + URL basename.
    let mut failing = MockState::new(pattern_data(16 * 1024, 1));
    failing.fail_first_requests = 1_000;
    let failing = MockServer::start(failing).await;
    let url_c = failing.url("/files/fallback.pdf?x=1");
    let pending_c = created_pending(
        env.manager
            .add_pending_browser_download(PendingDownloadInput {
                url: url_c.clone(),
                filename: None,
                mime_type: Some("application/pdf".into()),
                size: Some(4096),
                ..Default::default()
            }),
    );
    let details_c = env
        .manager
        .prepare_download_confirmation(&pending_c.id)
        .await
        .unwrap();
    assert_eq!(details_c.filename, "fallback.pdf");
    assert_eq!(details_c.final_url, url_c);
    assert_eq!(details_c.mime_type.as_deref(), Some("application/pdf"));
    assert_eq!(details_c.size, 4096);
    assert!(!details_c.supports_ranges);
    assert!(!details_c.resumable);
    assert_eq!(details_c.category, Category::Documents);
    assert_eq!(details_c.save_dir, env.downloads.join("Documents").to_string_lossy());
    assert_eq!(details_c.host.as_deref(), Some("127.0.0.1"));
    assert!(details_c.free_space_bytes > 0);

    // 4. Fallback without URL basename or suggested name → MIME-based filename guess.
    let pending_d = created_pending(
        env.manager
            .add_pending_browser_download(PendingDownloadInput {
                url: failing.url("/"),
                filename: None,
                mime_type: Some("application/pdf".into()),
                size: None,
                ..Default::default()
            }),
    );
    let details_d = env
        .manager
        .prepare_download_confirmation(&pending_d.id)
        .await
        .unwrap();
    assert_eq!(details_d.filename, "download.pdf");
    assert_eq!(details_d.category, Category::Documents);
    assert_eq!(details_d.size, 0);
    assert!(!details_d.resumable);

    // 5. Unknown id → error.
    assert_eq!(
        env.manager
            .prepare_download_confirmation("missing-id")
            .await
            .unwrap_err(),
        "Pending download not found"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn confirm_pending_start_creates_download_in_override_folder() {
    let env = TestEnv::new();
    env.settings(base_fast_patch());
    env.manager.start();

    let data = pattern_data(64 * 1024, 52);
    let server = MockServer::start(MockState::new(data.clone())).await;
    let url = server.url("/whatever");
    let dest = env._dir.path().join("custom_dest"); // does not exist yet

    let pending = created_pending(env.manager.add_pending_browser_download(
        PendingDownloadInput {
            url: url.clone(),
            filename: Some("My:Report.pdf".into()),
            mime_type: Some("application/pdf".into()),
            size: Some(1),
            page_url: Some("https://page.example/x".into()),
            referrer: Some("https://ref.example/y".into()),
            cookies: Some("session=secret".into()),
            user_agent: Some("UA/Test".into()),
            ..Default::default()
        },
    ));

    let item = env
        .manager
        .confirm_pending_download(ConfirmDownloadRequest {
            id: pending.id.clone(),
            category: Category::Documents,
            save_dir: dest.to_string_lossy().into_owned(),
            own_folder: false,
            remember_folder: false,
            note: Some("  watch later  ".into()),
            start: true,
        })
        .unwrap();
    assert_ne!(item.id, pending.id);
    assert_eq!(item.url, url);
    assert_eq!(item.filename, "My_Report.pdf");
    assert_eq!(item.category, Category::Documents);
    assert!(item.category_locked);
    assert_eq!(item.note.as_deref(), Some("watch later"));
    assert_eq!(item.source, DownloadSource::Browser);
    assert_eq!(item.referrer.as_deref(), Some("https://ref.example/y"));
    assert_eq!(item.status, DownloadStatus::Queued);
    // The override folder is used verbatim: no category subfolder is appended.
    let expected_save = dest.join("My_Report.pdf");
    assert_eq!(PathBuf::from(&item.save_path), expected_save);
    assert_eq!(
        PathBuf::from(&item.temp_path),
        PathBuf::from(format!("{}.goliath.part", expected_save.display()))
    );

    // Pending entry consumed; confirming again fails.
    assert!(env.manager.list_pending_confirmations().is_empty());
    assert!(env.manager.get_pending(&pending.id).is_none());
    assert_eq!(
        env.manager
            .confirm_pending_download(ConfirmDownloadRequest {
                id: pending.id.clone(),
                category: Category::Documents,
                save_dir: dest.to_string_lossy().into_owned(),
                ..Default::default()
            })
            .unwrap_err(),
        "Pending download not found"
    );

    // The download completes in the override folder (note preserved).
    let done = wait_for_status(&env.manager, &item.id, DownloadStatus::Completed, 15_000).await;
    assert_eq!(PathBuf::from(&done.save_path), expected_save);
    assert_eq!(std::fs::read(&expected_save).unwrap(), data);
    assert_eq!(done.note.as_deref(), Some("watch later"));
    assert!(
        !dest.join("Documents").exists(),
        "override folder must not get a category subfolder"
    );
    assert!(!env.downloads.join("Documents").join("My_Report.pdf").exists());

    // Boundary JSON exposes `note` but never hidden headers.
    let value = serde_json::to_value(&done).unwrap();
    assert_eq!(value["note"], "watch later");
    assert!(value.get("cookies").is_none());
    assert!(value.get("userAgent").is_none());
    assert!(value.get("saveDirOverride").is_none());

    // DB row keeps the override + hidden headers.
    let db = crate::db::Database::open(&env._dir.path().join("data").join("goliath.db")).unwrap();
    let row = db
        .load_downloads()
        .unwrap()
        .into_iter()
        .find(|r| r.id == item.id)
        .unwrap();
    assert_eq!(row.save_dir_override.as_deref(), Some(dest.to_string_lossy().as_ref()));
    assert_eq!(row.note.as_deref(), Some("watch later"));
    assert_eq!(row.cookies.as_deref(), Some("session=secret"));
    assert_eq!(row.user_agent.as_deref(), Some("UA/Test"));
    assert_eq!(row.filename, "My_Report.pdf");
    assert_eq!(row.source, DownloadSource::Browser);
    assert!(row.category_locked);

    env.manager.shutdown();
}

#[test]
fn confirm_pending_later_with_own_folder_and_remembered_folder() {
    let env = TestEnv::new(); // no runtime: `start=false` items stay paused, no network
    let base = env._dir.path().join("Movies Library");
    let pending = created_pending(env.manager.add_pending_browser_download(
        PendingDownloadInput {
            url: "https://example.invalid/movies/whatever".into(),
            filename: Some("Big:Movie.mkv".into()),
            mime_type: Some("video/x-matroska".into()),
            size: Some(1234),
            ..Default::default()
        },
    ));

    // "Download later" (start=false) + own folder + remember folder; blank note ignored.
    let item = env
        .manager
        .confirm_pending_download(ConfirmDownloadRequest {
            id: pending.id.clone(),
            category: Category::Videos,
            save_dir: base.to_string_lossy().into_owned(),
            own_folder: true,
            remember_folder: true,
            note: Some("   ".into()),
            start: false,
        })
        .unwrap();
    assert_eq!(item.status, DownloadStatus::Paused);
    assert_eq!(item.category, Category::Videos);
    assert!(item.category_locked);
    assert_eq!(item.source, DownloadSource::Browser);
    assert_eq!(item.note, None);
    assert_eq!(item.filename, "Big_Movie.mkv");
    // Own folder = <base>/<sanitized file stem>; file lands directly inside it.
    let own_dir = base.join("Big_Movie");
    assert_eq!(PathBuf::from(&item.save_path), own_dir.join("Big_Movie.mkv"));
    assert_eq!(
        PathBuf::from(&item.temp_path),
        own_dir.join("Big_Movie.mkv.goliath.part")
    );
    assert!(env.manager.list_pending_confirmations().is_empty());

    // Remembered folder persisted in settings (memory + DB) and announced via settings://updated.
    let settings = env.manager.settings_snapshot();
    assert_eq!(
        settings.remembered_folders.get(&Category::Videos).map(String::as_str),
        Some(base.to_string_lossy().as_ref())
    );
    assert_eq!(
        env.manager.category_save_dir(Category::Videos).save_dir,
        base.to_string_lossy()
    );
    assert!(env.manager.category_save_dir(Category::Videos).free_space_bytes > 0);
    let db = crate::db::Database::open(&env._dir.path().join("data").join("goliath.db")).unwrap();
    let stored = db.load_settings().unwrap();
    assert_eq!(
        stored.remembered_folders.get(&Category::Videos).map(String::as_str),
        Some(base.to_string_lossy().as_ref())
    );
    let events = env.events(EVENT_SETTINGS_UPDATED);
    assert_eq!(events.len(), 1);
    let ev: Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(ev["rememberedFolders"]["videos"], base.to_string_lossy().as_ref());
    assert!(ev.get("downloadDir").is_some());
    assert!(ev.get("maxConcurrentDownloads").is_some());

    // The remembered folder is now the default for this category: an empty
    // saveDir in a later confirmation resolves to it (no category subfolder).
    let pending2 = created_pending(
        env.manager
            .add_pending_browser_download(pending_input("https://example.invalid/second.mp4")),
    );
    let item2 = env
        .manager
        .confirm_pending_download(ConfirmDownloadRequest {
            id: pending2.id.clone(),
            category: Category::Videos,
            save_dir: String::new(),
            own_folder: false,
            remember_folder: false,
            note: Some("second".into()),
            start: false,
        })
        .unwrap();
    assert_eq!(PathBuf::from(&item2.save_path), base.join("second.mp4"));
    assert_eq!(item2.note.as_deref(), Some("second"));
    assert!(env
        .manager
        .get_pending(&pending2.id)
        .is_none());

    // Clearing the remembered folder through update_settings restores the
    // normal downloadDir / categoryFolder default.
    env.manager
        .update_settings(SettingsPatch {
            remembered_folders: Some(BTreeMap::from([(Category::Videos, String::new())])),
            ..Default::default()
        })
        .unwrap();
    let cleared = env.manager.settings_snapshot();
    assert!(cleared.remembered_folders.is_empty());
    assert_eq!(
        crate::manager::download_dir_for(&cleared, Category::Videos),
        env.downloads.join("Videos")
    );
    // Every confirm consumed its pending entry.
    assert!(env.manager.list_pending_confirmations().is_empty());
}

#[test]
fn add_downloads_save_dir_override_note_and_category_change() {
    let env = TestEnv::new(); // no runtime: paused items stay paused
    let override_dir = env._dir.path().join("override_dest");

    let items = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![
                "https://example.invalid/a/pic.png".to_string(),
                "https://example.invalid/b/pic.png".to_string(),
            ],
            category: Some(Category::Images),
            save_dir: Some(override_dir.to_string_lossy().into_owned()),
            note: Some("  holiday pic  ".into()),
            source: Some(DownloadSource::Browser),
            start: Some(false),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(items.len(), 2);
    // Override folder used verbatim (no "Images" subfolder), unique names preserved.
    assert_eq!(PathBuf::from(&items[0].save_path), override_dir.join("pic.png"));
    assert_eq!(
        PathBuf::from(&items[1].save_path),
        override_dir.join("pic (1).png")
    );
    assert_eq!(items[0].category, Category::Images);
    assert!(items[0].category_locked);
    assert_eq!(items[0].note.as_deref(), Some("holiday pic"));
    assert_eq!(items[0].source, DownloadSource::Browser);
    assert_eq!(
        PathBuf::from(&items[0].temp_path),
        override_dir.join("pic.png.goliath.part")
    );
    // Adding does not create the folder or file yet.
    assert!(!override_dir.exists());

    // Blank saveDir / note are ignored → normal category folder, no note.
    let plain = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec!["https://example.invalid/c/photo.jpg".to_string()],
            category: Some(Category::Images),
            save_dir: Some("   ".into()),
            note: Some("   ".into()),
            start: Some(false),
            ..Default::default()
        })
        .unwrap()
        .remove(0);
    assert_eq!(
        PathBuf::from(&plain.save_path),
        env.downloads.join("Images").join("photo.jpg")
    );
    assert_eq!(plain.note, None);

    // Category change keeps the override folder (no move, category still updates).
    let moved = env
        .manager
        .set_download_category(&items[0].id, Category::Documents)
        .unwrap();
    assert_eq!(moved.category, Category::Documents);
    assert!(moved.category_locked);
    assert_eq!(PathBuf::from(&moved.save_path), override_dir.join("pic.png"));
    assert_eq!(moved.note.as_deref(), Some("holiday pic"));

    // Without an override, category changes move into the new category folder.
    let moved_plain = env
        .manager
        .set_download_category(&plain.id, Category::Videos)
        .unwrap();
    assert_eq!(
        PathBuf::from(&moved_plain.save_path),
        env.downloads.join("Videos").join("photo.jpg")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retry_after_zero_byte_failure_keeps_save_dir_override() {
    let env = TestEnv::new();
    env.settings(base_fast_patch());
    env.manager.start();

    let data = pattern_data(64 * 1024, 41);
    let mut st = MockState::new(data.clone());
    st.fail_first_requests = 1; // probe gets HTTP 503 → failure before any byte is written
    let server = MockServer::start(st).await;
    let override_dir = env._dir.path().join("pinned_dest");

    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/pinned.dat")],
            category: Some(Category::Other),
            save_dir: Some(override_dir.to_string_lossy().into_owned()),
            note: Some("keep me".into()),
            start: Some(true),
            ..Default::default()
        })
        .unwrap()
        .remove(0);
    let expected_save = override_dir.join("pinned.dat");
    assert_eq!(PathBuf::from(&created.save_path), expected_save);

    let failed = wait_for_status(&env.manager, &created.id, DownloadStatus::Failed, 10_000).await;
    assert_eq!(failed.error_code.as_deref(), Some("http_5xx"));
    assert_eq!(failed.downloaded, 0);
    assert_eq!(failed.note.as_deref(), Some("keep me"));
    assert_eq!(PathBuf::from(&failed.save_path), expected_save);

    // Retry with 0 bytes downloaded keeps the explicit override folder.
    server.state.lock().unwrap().fail_first_requests = 0;
    env.manager.retry_download(&created.id).unwrap();
    let done = wait_for_status(&env.manager, &created.id, DownloadStatus::Completed, 15_000).await;
    assert_eq!(PathBuf::from(&done.save_path), expected_save);
    assert_eq!(std::fs::read(&expected_save).unwrap(), data);
    assert_eq!(done.note.as_deref(), Some("keep me"));
    assert!(
        !env.downloads.join("Other").join("pinned.dat").exists(),
        "retry must not fall back to the category folder"
    );
    env.manager.shutdown();
}

#[test]
fn free_space_and_host_helpers() {
    use crate::manager::{available_space_for_path, free_space_for_path, host_from_url};

    assert_eq!(host_from_url("https://example.com:8443/a/b?c=1").as_deref(), Some("example.com"));
    assert_eq!(host_from_url("http://sub.example.org/x").as_deref(), Some("sub.example.org"));
    assert_eq!(host_from_url("not a url"), None);
    assert_eq!(host_from_url("ftp://example.com/x"), Some("example.com".to_string()));

    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path();
    let nested_missing = existing.join("a").join("b").join("c");
    assert!(!nested_missing.exists());
    let space_existing = available_space_for_path(existing);
    let space_nested = available_space_for_path(&nested_missing);
    assert!(space_existing.is_some(), "free space for an existing folder must resolve");
    assert!(space_nested.is_some(), "missing folders must resolve via the nearest existing ancestor");
    // `free_space_for_path` wraps the same lookup (0 only when unknown).
    assert!(free_space_for_path(&nested_missing) > 0);
    assert!(free_space_for_path(existing) > 0);
    // Relative paths with no existing ancestor still resolve (via cwd).
    assert!(available_space_for_path(Path::new("goliath-definitely-missing-dir/sub")).is_some());
}

// ---------------------------------------------------------------------------
// Tests: crash recovery
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crash_recovery_marks_interrupted_or_auto_resumes() {
    // Case 1: autoResumeOnStartup = true → stuck downloading row becomes queued.
    {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let downloads = dir.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        {
            let mgr = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
            mgr.update_settings(SettingsPatch {
                download_dir: Some(downloads.to_string_lossy().into_owned()),
                auto_resume_on_startup: Some(true),
                ..Default::default()
            })
            .unwrap();
            let item = add_one(&mgr, "https://example.invalid/interrupted.bin");
            // Simulate a crash while downloading: force the DB row state.
            let db = crate::db::Database::open(&data_dir.join("goliath.db")).unwrap();
            let mut rec = db.load_downloads().unwrap().into_iter().find(|r| r.id == item.id).unwrap();
            rec.status = DownloadStatus::Downloading;
            rec.temp_path = downloads.join("interrupted.bin.goliath.part").to_string_lossy().into_owned();
            db.upsert_download(&rec).unwrap();
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let mgr2 = DownloadManager::new(&data_dir, EventBus::Test(log)).unwrap();
        // Do not call start(): inspect the recovered state before scheduling.
        let items = mgr2.list_downloads();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, DownloadStatus::Queued);
        assert!(items[0].error_code.is_none());
        assert!(items[0].error.is_none());
    }

    // Case 2: autoResumeOnStartup = false → paused with errorCode "interrupted".
    {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let downloads = dir.path().join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let id;
        {
            let mgr = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
            mgr.update_settings(SettingsPatch {
                download_dir: Some(downloads.to_string_lossy().into_owned()),
                auto_resume_on_startup: Some(false),
                ..Default::default()
            })
            .unwrap();
            let item = add_one(&mgr, "https://example.invalid/interrupted2.bin");
            id = item.id.clone();
            let db = crate::db::Database::open(&data_dir.join("goliath.db")).unwrap();
            let mut rec = db.load_downloads().unwrap().into_iter().find(|r| r.id == item.id).unwrap();
            rec.status = DownloadStatus::Downloading;
            db.upsert_download(&rec).unwrap();
        }
        let mgr2 = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
        let items = mgr2.list_downloads();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].status, DownloadStatus::Paused);
        assert_eq!(items[0].error_code.as_deref(), Some("interrupted"));
        assert!(items[0].error.is_some());
        // resume_all queues paused/interrupted rows (does not need the network here).
        // Do not start the runtime, so scheduling is a no-op and the status can be inspected.
        mgr2.resume_all();
        assert_eq!(mgr2.list_downloads()[0].status, DownloadStatus::Queued);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clean_shutdown_leaves_active_rows_for_startup_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();

    let data = pattern_data(1024 * 1024, 13);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 30;
    st.chunk_size = 16 * 1024;
    let server = MockServer::start(st).await;

    let id;
    {
        let mgr = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
        mgr.update_settings(SettingsPatch {
            download_dir: Some(downloads.to_string_lossy().into_owned()),
            connections_per_download: Some(2),
            min_segment_size_mb: Some(0.25),
            auto_resume_on_startup: Some(true),
            ..Default::default()
        })
        .unwrap();
        mgr.start();
        let created = add_one(&mgr, &server.url("/shutdown.bin"));
        id = created.id.clone();
        wait_for_downloaded(&mgr, &id, 48 * 1024, 10_000).await;

        // Simulate quitting the app while the download is still running.
        mgr.shutdown();
        // Let the runner observe cancellation and write its final snapshot.
        let exited = wait_until(
            || {
                // The row should remain `downloading` once the runner has finished.
                let db = crate::db::Database::open(&data_dir.join("goliath.db")).unwrap();
                let row = db.load_downloads().unwrap().into_iter().find(|r| r.id == id).unwrap();
                row.status == DownloadStatus::Downloading && row.downloaded >= 48 * 1024
            },
            5_000,
        )
        .await;
        assert!(exited, "row was not left as downloading after shutdown");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let item = get_item(&mgr, &id);
        assert_eq!(item.status, DownloadStatus::Downloading, "shutdown must not mark the row failed");
        assert!(item.downloaded >= 48 * 1024);
    }

    // Reopen the data dir (without starting the runtime) → crash recovery applies.
    let db = crate::db::Database::open(&data_dir.join("goliath.db")).unwrap();
    let row = db.load_downloads().unwrap().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(row.status, DownloadStatus::Downloading);
    assert!(row.downloaded >= 48 * 1024);

    let mgr2 = DownloadManager::new(&data_dir, EventBus::Noop).unwrap();
    let recovered = mgr2.list_downloads().into_iter().find(|i| i.id == id).unwrap();
    assert_eq!(recovered.status, DownloadStatus::Queued, "autoResumeOnStartup should queue interrupted rows");
    assert!(recovered.error_code.is_none());
    assert!(recovered.downloaded >= 48 * 1024);
    assert!(!recovered.segments.is_empty());
    assert!(Path::new(&recovered.temp_path).is_file());
}

// ---------------------------------------------------------------------------
// Tests: link grabber / clipboard
// ---------------------------------------------------------------------------

#[test]
fn grabber_inbox_clipboard_dedupe_and_download() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mgr = DownloadManager::new(dir.path().join("data"), EventBus::Test(log.clone())).unwrap();
    mgr.update_settings(SettingsPatch {
        download_dir: Some(downloads.to_string_lossy().into_owned()),
        ..Default::default()
    })
    .unwrap();
    // No start(): add_downloads schedules but there is no runtime handle, so
    // nothing touches the network.

    // No URLs → nothing changes.
    assert!(!mgr.process_clipboard_text("no urls here"));
    assert!(mgr.list_grabbed_links().is_empty());

    let text = "Grab https://example.com/files/archive.zip and https://example.com/files/report.pdf.";
    assert!(mgr.process_clipboard_text(text));
    let links = mgr.list_grabbed_links();
    assert_eq!(links.len(), 2);
    // Newest first.
    assert_eq!(links[0].url, "https://example.com/files/report.pdf");
    assert_eq!(links[1].url, "https://example.com/files/archive.zip");
    assert!(links.iter().all(|l| l.source == crate::models::GrabbedSource::Clipboard));
    // Duplicates are ignored.
    assert!(!mgr.process_clipboard_text("https://example.com/files/archive.zip"));
    assert_eq!(mgr.list_grabbed_links().len(), 2);
    let grabber_events = log.lock().unwrap().iter().filter(|(n, _)| n == EVENT_GRABBER).count();
    assert_eq!(grabber_events, 2);
    // Each newly grabbed link emits an immediate event; the last one lists both links.
    let last_event_payload = log
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(n, _)| n == EVENT_GRABBER)
        .unwrap()
        .1
        .clone();
    let last_event: Value = serde_json::from_str(&last_event_payload).unwrap();
    assert_eq!(last_event.as_array().unwrap().len(), 2);
    assert_eq!(last_event[0]["url"], "https://example.com/files/report.pdf");

    // Download a grabbed link (with category override) → queued download, link removed.
    let archive_id = links[1].id.clone();
    let item = mgr
        .download_grabbed_link(&archive_id, Some(Category::Programs))
        .unwrap();
    assert_eq!(item.url, "https://example.com/files/archive.zip");
    assert_eq!(item.status, DownloadStatus::Queued);
    assert_eq!(item.source, crate::models::DownloadSource::Clipboard);
    assert_eq!(item.category, Category::Programs);
    assert!(item.category_locked);
    assert_eq!(item.filename, "archive.zip");
    assert_eq!(mgr.list_grabbed_links().len(), 1);
    assert!(mgr.list_grabbed_links().iter().all(|l| l.id != archive_id));

    // A second attempt to download the same URL fails because it is already queued.
    // Re-add the link via clipboard won't happen (URL is active), so add via grab_path is not exposed.
    assert!(!mgr.process_clipboard_text("https://example.com/files/archive.zip"));
    assert_eq!(mgr.list_grabbed_links().len(), 1);

    // Dismiss & clear.
    let remaining_id = mgr.list_grabbed_links()[0].id.clone();
    mgr.dismiss_grabbed_link(&remaining_id).unwrap();
    assert!(mgr.list_grabbed_links().is_empty());
    mgr.process_clipboard_text("https://example.com/x/one.bin https://example.com/x/two.bin");
    assert_eq!(mgr.list_grabbed_links().len(), 2);
    mgr.clear_grabbed_links().unwrap();
    assert!(mgr.list_grabbed_links().is_empty());
    // Downloaded link kept its cookies/UA hidden; no cookies field in serialized item.
    let json = serde_json::to_string(&mgr.list_downloads()).unwrap();
    assert!(!json.contains("cookies"));
    assert!(!json.contains("userAgent"));
}

#[test]
fn clipboard_auto_download_creates_downloads_instead_of_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let mgr = DownloadManager::new(dir.path().join("data"), EventBus::Noop).unwrap();
    mgr.update_settings(SettingsPatch {
        download_dir: Some(downloads.to_string_lossy().into_owned()),
        clipboard_auto_download: Some(true),
        ..Default::default()
    })
    .unwrap();
    assert!(mgr.process_clipboard_text("download https://example.com/a/one.zip and https://example.com/b/two.pdf now"));
    assert!(mgr.list_grabbed_links().is_empty());
    let items = mgr.list_downloads();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.source == crate::models::DownloadSource::Clipboard));
    assert!(items.iter().all(|i| i.status == DownloadStatus::Queued));
    assert_eq!(items.iter().filter(|i| i.category == Category::Compressed).count(), 1);
    assert_eq!(items.iter().filter(|i| i.category == Category::Documents).count(), 1);
    // Same URLs again → nothing new.
    assert!(!mgr.process_clipboard_text("https://example.com/a/one.zip"));
    assert_eq!(mgr.list_downloads().len(), 2);
}

// ---------------------------------------------------------------------------
// Tests: pause_all / resume_all / concurrency change
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_all_and_resume_all() {
    let env = TestEnv::new();
    env.settings(SettingsPatch {
        max_concurrent_downloads: Some(2),
        connections_per_download: Some(1),
        min_segment_size_mb: Some(0.25),
        ..Default::default()
    });
    env.manager.start();

    let data = pattern_data(512 * 1024, 12);
    let mut st = MockState::new(data.clone());
    st.chunk_delay_ms = 25;
    st.chunk_size = 8 * 1024;
    let server = MockServer::start(st).await;

    let created = env
        .manager
        .add_downloads(AddDownloadsRequest {
            urls: vec![server.url("/p1.bin"), server.url("/p2.bin"), server.url("/p3.bin")],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(created.len(), 3);
    wait_for_downloaded(&env.manager, &created[0].id, 16 * 1024, 10_000).await;
    wait_for_downloaded(&env.manager, &created[1].id, 16 * 1024, 10_000).await;

    env.manager.pause_all();
    let items = env.manager.list_downloads();
    assert!(items.iter().all(|i| i.status == DownloadStatus::Paused), "pause_all did not pause everything");
    assert_eq!(items.iter().filter(|i| i.downloaded > 0).count(), 2);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(env.manager.list_downloads().iter().all(|i| i.status == DownloadStatus::Paused));

    // Resume all → all three finish.
    server.set_delay(0, 64 * 1024);
    env.manager.resume_all();
    for item in &created {
        let done = wait_for_status(&env.manager, &item.id, DownloadStatus::Completed, 20_000).await;
        assert_eq!(std::fs::read(&done.save_path).unwrap(), data);
    }
    env.manager.shutdown();
}

#[test]
fn partial_preallocation_is_sparse_and_deletion_frees_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("huge.zip.goliath.part");
    let logical: u64 = 512 * 1024 * 1024;
    let file = crate::manager::create_partial_file(&path, Some(logical), "huge.zip").unwrap();
    assert_eq!(file.metadata().unwrap().len(), logical);
    let allocated_before = crate::manager::allocated_file_size(&path);
    assert!(
        allocated_before < logical / 2,
        "expected a sparse partial, but {allocated_before} bytes are allocated for {logical} logical bytes"
    );
    // A positioned write near the very end of the logical range must not force
    // the whole 512 MiB file to be allocated.
    crate::engine::write_all_at(&file, b"end!", logical - 4).unwrap();
    let allocated_after = crate::manager::allocated_file_size(&path);
    assert!(
        allocated_after < logical / 2,
        "write at the end allocated the whole file: {allocated_after} bytes"
    );
    drop(file);
    std::fs::remove_file(&path).unwrap();
    assert!(!path.exists());
}

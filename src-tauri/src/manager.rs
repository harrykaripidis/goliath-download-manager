//! Download manager: queue scheduler, lifecycle commands, persistence, ticker,
//! grabber inbox, and the per-download runner orchestration.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::categories::classify;
use crate::clipboard::extract_urls;
use crate::db::{Database, DownloadRecord, GrabbedRecord};
use crate::engine::{
    mark_all_segments_done, plan_initial_segments, run_range_download, run_single_stream,
    EngineOutcome, LiveState, RangeWorkerCtx, RunFailure, SingleStreamCtx,
};
use crate::filename::{filename_from_url, sanitize_filename, unique_filename, url_basename};
use crate::models::{
    kbps_to_bytes_per_sec, now_ms, AddDownloadsRequest, Category, DownloadItem, DownloadSource,
    DownloadStatus, GrabbedLink, GrabbedSource, Settings, SettingsPatch, MAX_SPEED_LIMIT_KBPS,
};
use crate::probe::{choose_filename, probe, RequestHeaders};
use crate::ratelimit::RateLimiter;

pub const EVENT_DOWNLOADS: &str = "downloads://updated";
pub const EVENT_GRABBER: &str = "grabber://updated";
pub const TICK_MS: u64 = 350;
/// Smoothing time constant for displayed/peak speed. This turns the bursty
/// arrival pattern of throttled transfers into a steady, readable speed while
/// still reacting to real throughput changes within about a second.
const SPEED_SMOOTHING_TAU_SECS: f64 = 1.2;
/// If no byte has arrived for this long, report 0 B/s instead of letting the
/// exponential average linger above zero on a stalled transfer.
const SPEED_IDLE_ZERO_SECS: f64 = 3.0;
pub const PART_SUFFIX: &str = ".goliath.part";

// ---------------------------------------------------------------------------
// Event bus
// ---------------------------------------------------------------------------

/// Abstraction over Tauri event emission so the manager can be tested headlessly.
#[derive(Clone)]
#[allow(dead_code)]
pub enum EventBus {
    Tauri(tauri::AppHandle),
    Test(Arc<Mutex<Vec<(String, String)>>>),
    Noop,
}

impl EventBus {
    pub fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) {
        match self {
            EventBus::Tauri(app) => {
                use tauri::Emitter;
                let _ = app.emit(event, payload);
            }
            EventBus::Test(log) => {
                if let Ok(json) = serde_json::to_string(&payload) {
                    log.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push((event.to_string(), json));
                }
            }
            EventBus::Noop => {}
        }
    }

}

// ---------------------------------------------------------------------------
// Paths & helpers
// ---------------------------------------------------------------------------

pub fn temp_path_for(save_path: &Path) -> PathBuf {
    let mut os = save_path.as_os_str().to_os_string();
    os.push(PART_SUFFIX);
    PathBuf::from(os)
}

fn path_key(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.replace('\\', "/")
    }
}

pub fn download_dir_for(settings: &Settings, category: Category) -> PathBuf {
    let base = PathBuf::from(&settings.download_dir);
    match crate::categories::category_folder(settings, category) {
        Some(folder) => base.join(folder),
        None => base,
    }
}

fn is_valid_http_url(raw: &str) -> bool {
    match url::Url::parse(raw) {
        Ok(u) => matches!(u.scheme(), "http" | "https") && u.host_str().is_some(),
        Err(_) => false,
    }
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn validators_differ(stored: Option<&str>, fresh: Option<&str>) -> bool {
    match (non_empty(stored), non_empty(fresh)) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    }
}

/// Create `dir/filename`, appending ` (n)` when the path already exists on disk
/// or is reserved by another download row.
fn unique_dest_in_dir(dir: &Path, filename: &str, reserved: &HashSet<String>) -> PathBuf {
    let chosen = unique_filename(filename, |candidate| {
        let path = dir.join(candidate);
        if path.exists() {
            return true;
        }
        let tmp = temp_path_for(&path);
        reserved.contains(&path_key(&path.to_string_lossy()))
            || reserved.contains(&path_key(&tmp.to_string_lossy()))
    });
    dir.join(chosen)
}

fn reserved_paths_from(inner: &Inner, exclude_id: Option<&str>) -> HashSet<String> {
    let mut set = HashSet::new();
    for (id, entry) in &inner.downloads {
        if entry.removing || Some(id.as_str()) == exclude_id {
            continue;
        }
        set.insert(path_key(&entry.rec.save_path));
        set.insert(path_key(&entry.rec.temp_path));
    }
    set
}

fn compute_save_path(settings: &Settings, category: Category, filename: &str, inner: &Inner, exclude_id: &str) -> PathBuf {
    let dir = download_dir_for(settings, category);
    let reserved = reserved_paths_from(inner, Some(exclude_id));
    unique_dest_in_dir(&dir, filename, &reserved)
}

// ---------------------------------------------------------------------------
// Runtime entries
// ---------------------------------------------------------------------------

struct DownloadEntry {
    rec: DownloadRecord,
    speed_bps: f64,
    last_sample_bytes: u64,
    last_sample_at: Option<Instant>,
    last_progress_at: Option<Instant>,
    active_since: Option<Instant>,
    run_id: u64,
    slot_alive: bool,
    cancel: Option<CancellationToken>,
    live: Option<Arc<LiveState>>,
    removing: bool,
}

struct Inner {
    settings: Settings,
    downloads: HashMap<String, DownloadEntry>,
    grabbed: Vec<GrabbedRecord>,
    global_limiter: Arc<RateLimiter>,
    last_created_at: u64,
}

fn lock_inner(inner: &Mutex<Inner>) -> std::sync::MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn total_time_ms_now(entry: &DownloadEntry) -> u64 {
    entry.rec.total_time_ms
        + entry
            .active_since
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0)
}

fn snapshot_live_into_rec(rec: &mut DownloadRecord, live: &LiveState) {
    rec.downloaded = live.total_written();
    rec.segments = live.snapshot();
    let total = live.total_size();
    if total > 0 {
        rec.total_size = total;
    }
}

/// Account for the last partial sampling interval so peak speed is meaningful
/// even for downloads that finish within a single ticker period.
fn record_final_speed_sample(entry: &mut DownloadEntry, bytes_now: u64) {
    if let Some(last) = entry.last_sample_at {
        let dt = last.elapsed().as_secs_f64();
        if dt >= 0.005 {
            let instant = bytes_now.saturating_sub(entry.last_sample_bytes) as f64 / dt;
            let alpha = 1.0 - (-dt / SPEED_SMOOTHING_TAU_SECS).exp();
            let smoothed = (alpha * instant + (1.0 - alpha) * entry.speed_bps).max(0.0);
            if smoothed.is_finite() && smoothed > entry.rec.peak_speed_bps {
                entry.rec.peak_speed_bps = smoothed;
            }
            entry.speed_bps = smoothed;
        }
    }
    entry.last_sample_bytes = bytes_now;
}

fn reset_cancelled_state(entry: &mut DownloadEntry) {
    entry.rec.downloaded = 0;
    entry.rec.segments.clear();
    entry.rec.started_at = None;
    entry.rec.completed_at = None;
    entry.rec.peak_speed_bps = 0.0;
    entry.rec.total_time_ms = 0;
    entry.rec.error = None;
    entry.rec.error_code = None;
    entry.speed_bps = 0.0;
    entry.last_sample_bytes = 0;
    entry.last_sample_at = None;
    entry.active_since = None;
}

fn item_from_entry(entry: &DownloadEntry) -> DownloadItem {
    let live = entry.live.as_ref();
    let downloaded = live
        .map(|l| l.total_written())
        .unwrap_or(entry.rec.downloaded);
    let total = live.map(|l| l.total_size()).unwrap_or(entry.rec.total_size);
    let segments = live
        .map(|l| l.snapshot())
        .unwrap_or_else(|| entry.rec.segments.clone());
    let downloading = entry.rec.status == DownloadStatus::Downloading;
    let speed = if downloading { entry.speed_bps.max(0.0) } else { 0.0 };
    let active_ms = total_time_ms_now(entry);
    let avg = if active_ms > 0 && downloaded > 0 {
        downloaded as f64 / (active_ms as f64 / 1000.0)
    } else {
        0.0
    };
    let progress = if entry.rec.status == DownloadStatus::Completed {
        1.0
    } else if total > 0 {
        (downloaded as f64 / total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let eta = if downloading && total > downloaded && speed > 0.0 {
        Some(((total - downloaded) as f64 / speed).ceil())
    } else {
        None
    };
    DownloadItem {
        id: entry.rec.id.clone(),
        url: entry.rec.url.clone(),
        final_url: entry.rec.final_url.clone(),
        filename: entry.rec.filename.clone(),
        category: entry.rec.category,
        category_locked: entry.rec.category_locked,
        save_path: entry.rec.save_path.clone(),
        temp_path: entry.rec.temp_path.clone(),
        status: entry.rec.status,
        total_size: total,
        downloaded,
        segments,
        connections: entry.rec.connections,
        speed_limit_kbps: entry.rec.speed_limit_kbps,
        supports_ranges: entry.rec.supports_ranges,
        resumable: entry.rec.resumable,
        mime_type: entry.rec.mime_type.clone(),
        error: entry.rec.error.clone(),
        error_code: entry.rec.error_code.clone(),
        source: entry.rec.source,
        referrer: entry.rec.referrer.clone(),
        created_at: entry.rec.created_at,
        started_at: entry.rec.started_at,
        completed_at: entry.rec.completed_at,
        speed_bps: speed,
        peak_speed_bps: entry.rec.peak_speed_bps,
        avg_speed_bps: avg,
        eta_seconds: eta,
        progress,
    }
}

#[derive(Debug, Clone, Default)]
pub struct GrabbedInput {
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub source: GrabbedSource,
    pub page_url: Option<String>,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
}

// ---------------------------------------------------------------------------
// DownloadManager
// ---------------------------------------------------------------------------

pub struct DownloadManager {
    pub data_dir: PathBuf,
    pub db: Database,
    pub bus: EventBus,
    pub http: reqwest::Client,
    inner: Mutex<Inner>,
    rt: OnceLock<tokio::runtime::Handle>,
    ticker_started: AtomicBool,
    stopped: AtomicBool,
}

impl DownloadManager {
    /// Load persisted state, perform crash recovery and build the manager.
    /// Call [`DownloadManager::start`] inside a Tokio runtime to begin scheduling.
    pub fn new(data_dir: impl Into<PathBuf>, bus: EventBus) -> Result<Arc<Self>, String> {
        let data_dir = data_dir.into();
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| format!("Failed to create the data directory: {e}"))?;
        let db = Database::open(&data_dir.join("goliath.db"))?;

        let mut settings = db.load_settings().unwrap_or_default();
        settings.normalize();
        db.save_settings(&settings)?;

        let mut records = db.load_downloads()?;
        let mut downloads = HashMap::new();
        let mut last_created_at = 0u64;
        for rec in records.drain(..) {
            last_created_at = last_created_at.max(rec.created_at);
            let mut rec = rec;
            if rec.status == DownloadStatus::Downloading {
                // Crash recovery: nothing is running yet.
                if settings.auto_resume_on_startup {
                    rec.status = DownloadStatus::Queued;
                    rec.error = None;
                    rec.error_code = None;
                } else {
                    rec.status = DownloadStatus::Paused;
                    rec.error = Some("The download was interrupted when the app closed".to_string());
                    rec.error_code = Some("interrupted".to_string());
                }
                let _ = db.upsert_download(&rec);
            }
            downloads.insert(
                rec.id.clone(),
                DownloadEntry {
                    rec,
                    speed_bps: 0.0,
                    last_sample_bytes: 0,
                    last_sample_at: None,
                    last_progress_at: None,
                    active_since: None,
                    run_id: 0,
                    slot_alive: false,
                    cancel: None,
                    live: None,
                    removing: false,
                },
            );
        }
        let grabbed = db.load_grabbed()?;
        let http = crate::probe::build_http_client()?;
        let global_limiter = Arc::new(RateLimiter::new(settings.rate_bps()));
        Ok(Arc::new(DownloadManager {
            data_dir,
            db,
            bus,
            http,
            inner: Mutex::new(Inner {
                settings,
                downloads,
                grabbed,
                global_limiter,
                last_created_at,
            }),
            rt: OnceLock::new(),
            ticker_started: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        }))
    }

    /// Capture the runtime handle, start the ticker and schedule queued rows.
    pub fn start(self: &Arc<Self>) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let _ = self.rt.set(handle);
        }
        if let Some(handle) = self.rt.get() {
            if !self.ticker_started.swap(true, Ordering::AcqRel) {
                handle.spawn(ticker_loop(self.clone()));
            }
        }
        self.schedule();
    }

    /// Stop background work (ticker + active runners via cancellation tokens).
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        let inner = lock_inner(&self.inner);
        for entry in inner.downloads.values() {
            if let Some(tok) = &entry.cancel {
                tok.cancel();
            }
        }
    }

    fn spawn_task<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(handle) = self.rt.get() {
            handle.spawn(future);
        }
    }

    // -- queries -----------------------------------------------------------

    pub fn settings_snapshot(&self) -> Settings {
        lock_inner(&self.inner).settings.clone()
    }

    pub fn close_to_tray(&self) -> bool {
        lock_inner(&self.inner).settings.close_to_tray
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Test-only view of the global rate limiter and the live per-download
    /// limiters keyed by download id.
    #[cfg(test)]
    pub fn limiter_rates(&self) -> (u64, Vec<(String, u64)>) {
        let inner = lock_inner(&self.inner);
        let global = inner.global_limiter.rate();
        let per = inner
            .downloads
            .iter()
            .filter_map(|(id, e)| {
                e.live
                    .as_ref()
                    .map(|l| (id.clone(), l.per_download.rate()))
            })
            .collect();
        (global, per)
    }

    pub fn list_downloads(&self) -> Vec<DownloadItem> {
        let inner = lock_inner(&self.inner);
        let mut items: Vec<DownloadItem> = inner
            .downloads
            .values()
            .filter(|e| !e.removing)
            .map(item_from_entry)
            .collect();
        items.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        items
    }

    pub fn list_grabbed_links(&self) -> Vec<GrabbedLink> {
        let inner = lock_inner(&self.inner);
        inner.grabbed.iter().map(|g| g.link.clone()).collect()
    }

    pub fn emit_downloads(&self) {
        let items = self.list_downloads();
        self.bus.emit(EVENT_DOWNLOADS, items);
    }

    pub fn emit_grabber(&self) {
        let links = self.list_grabbed_links();
        self.bus.emit(EVENT_GRABBER, links);
    }

    pub fn active_download_by_url(&self, raw_url: &str) -> Option<DownloadItem> {
        let url = raw_url.trim();
        let inner = lock_inner(&self.inner);
        inner
            .downloads
            .values()
            .filter(|e| !e.removing && e.rec.status.is_active() && e.rec.url == url)
            .max_by_key(|e| e.rec.created_at)
            .map(item_from_entry)
    }

    // -- settings ----------------------------------------------------------

    pub fn update_settings(self: &Arc<Self>, patch: SettingsPatch) -> Result<Settings, String> {
        let settings = {
            let mut inner = lock_inner(&self.inner);
            let mut next = inner.settings.clone();
            next.apply_patch(patch)?;
            self.db.save_settings(&next)?;
            // Only the shared global bucket follows `globalSpeedLimitKbps`.
            // Per-download limiters are owned by each item's `speed_limit_kbps`.
            inner.global_limiter.set_rate(next.rate_bps());
            inner.settings = next.clone();
            next
        };
        self.schedule();
        Ok(settings)
    }

    /// Update a single download's independent per-download speed limit
    /// (KB/s, 0 = unlimited, clamped to 0..=10,000,000). Applies live to the
    /// running download without touching the global bucket or other downloads.
    pub fn set_download_speed_limit(
        &self,
        id: &str,
        speed_limit_kbps: u64,
    ) -> Result<DownloadItem, String> {
        let clamped = speed_limit_kbps.min(MAX_SPEED_LIMIT_KBPS);
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            entry.rec.speed_limit_kbps = clamped;
            if let Some(live) = &entry.live {
                live.per_download.set_rate(kbps_to_bytes_per_sec(clamped));
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        Ok(item)
    }

    // -- scheduler ---------------------------------------------------------

    /// Start queued downloads in `createdAt` order while active slots are free.
    pub fn schedule(self: &Arc<Self>) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        let Some(handle) = self.rt.get().cloned() else {
            return;
        };
        let spawns: Vec<(String, u64, CancellationToken)> = {
            let mut inner = lock_inner(&self.inner);
            let max_active = inner
                .settings
                .max_concurrent_downloads
                .clamp(1, 8) as usize;
            let mut active = inner
                .downloads
                .values()
                .filter(|e| e.slot_alive)
                .count();
            let mut queued: Vec<(u64, String)> = inner
                .downloads
                .values()
                .filter(|e| {
                    !e.removing
                        && e.rec.status == DownloadStatus::Queued
                        && !e.slot_alive
                })
                .map(|e| (e.rec.created_at, e.rec.id.clone()))
                .collect();
            queued.sort();
            let mut spawns = Vec::new();
            for (_, id) in queued {
                if active >= max_active {
                    break;
                }
                if let Some(entry) = inner.downloads.get_mut(&id) {
                    entry.run_id += 1;
                    entry.slot_alive = true;
                    let token = CancellationToken::new();
                    entry.cancel = Some(token.clone());
                    entry.live = None;
                    entry.speed_bps = 0.0;
                    entry.last_sample_bytes = entry.rec.downloaded;
                    entry.last_sample_at = None;
                    entry.active_since = None;
                    spawns.push((id, entry.run_id, token));
                    active += 1;
                }
            }
            spawns
        };
        for (id, run_id, token) in spawns {
            let mgr = self.clone();
            handle.spawn(async move {
                run_download(mgr, id, run_id, token).await;
            });
        }
    }

    // -- add ---------------------------------------------------------------

    pub fn add_downloads(
        self: &Arc<Self>,
        request: AddDownloadsRequest,
    ) -> Result<Vec<DownloadItem>, String> {
        let mut valid: Vec<String> = Vec::new();
        let mut invalid: Vec<String> = Vec::new();
        for raw in &request.urls {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_valid_http_url(trimmed) {
                valid.push(trimmed.to_string());
            } else {
                invalid.push(trimmed.to_string());
            }
        }
        if valid.is_empty() {
            if let Some(first) = invalid.first() {
                return Err(format!("Invalid URL: {first}"));
            }
            return Err("No URLs provided".to_string());
        }

        let start = request.start.unwrap_or(true);
        let source = request.source.unwrap_or(DownloadSource::Manual);
        let referrer = non_empty(request.referrer.as_deref());
        let cookies = non_empty(request.cookies.as_deref());
        let user_agent = non_empty(request.user_agent.as_deref());
        let single_url = request.urls.iter().filter(|u| !u.trim().is_empty()).count() == 1;
        let custom_name = if single_url {
            request
                .filename
                .as_deref()
                .map(|s| sanitize_filename(s))
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let mut created_items: Vec<DownloadItem> = Vec::new();
        let mut any_created = false;
        {
            let mut inner = lock_inner(&self.inner);
            let settings = inner.settings.clone();
            let mut seen: HashSet<String> = HashSet::new();
            let mut reserved = reserved_paths_from(&inner, None);
            for url in valid {
                if !seen.insert(url.clone()) {
                    continue;
                }
                let duplicate = inner.downloads.values().any(|e| {
                    !e.removing && e.rec.status.is_active() && e.rec.url == url
                });
                if duplicate {
                    continue;
                }
                let filename = match &custom_name {
                    Some(name) => name.clone(),
                    None => filename_from_url(&url),
                };
                let category = request.category.unwrap_or_else(|| {
                    classify(&filename, &url, None, &settings.custom_rules)
                });
                let dir = download_dir_for(&settings, category);
                let save_path = unique_dest_in_dir(&dir, &filename, &reserved);
                let temp_path = temp_path_for(&save_path);
                reserved.insert(path_key(&save_path.to_string_lossy()));
                reserved.insert(path_key(&temp_path.to_string_lossy()));
                let ts = now_ms().max(inner.last_created_at.saturating_add(1));
                inner.last_created_at = ts;
                let rec = DownloadRecord {
                    id: Uuid::new_v4().to_string(),
                    url: url.clone(),
                    final_url: None,
                    filename,
                    category,
                    category_locked: request.category.is_some(),
                    save_path: save_path.to_string_lossy().into_owned(),
                    temp_path: temp_path.to_string_lossy().into_owned(),
                    status: if start {
                        DownloadStatus::Queued
                    } else {
                        DownloadStatus::Paused
                    },
                    total_size: 0,
                    downloaded: 0,
                    segments: Vec::new(),
                    connections: settings.connections_per_download.clamp(1, 32),
                    speed_limit_kbps: 0,
                    supports_ranges: false,
                    resumable: false,
                    mime_type: None,
                    error: None,
                    error_code: None,
                    source,
                    referrer: referrer.clone(),
                    created_at: ts,
                    started_at: None,
                    completed_at: None,
                    peak_speed_bps: 0.0,
                    total_time_ms: 0,
                    etag: None,
                    last_modified: None,
                    cookies: cookies.clone(),
                    user_agent: user_agent.clone(),
                    custom_filename: custom_name.is_some(),
                };
                self.db.upsert_download(&rec)?;
                let entry = DownloadEntry {
                    rec,
                    speed_bps: 0.0,
                    last_sample_bytes: 0,
                    last_sample_at: None,
                    last_progress_at: None,
                    active_since: None,
                    run_id: 0,
                    slot_alive: false,
                    cancel: None,
                    live: None,
                    removing: false,
                };
                created_items.push(item_from_entry(&entry));
                inner.downloads.insert(entry.rec.id.clone(), entry);
                any_created = true;
            }
        }
        if any_created {
            self.emit_downloads();
            self.schedule();
        }
        Ok(created_items)
    }

    // -- lifecycle commands ------------------------------------------------

    pub fn start_download(self: &Arc<Self>, id: &str) -> Result<DownloadItem, String> {
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            match entry.rec.status {
                DownloadStatus::Queued => {}
                DownloadStatus::Paused => {
                    entry.rec.status = DownloadStatus::Queued;
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    entry.rec.completed_at = None;
                }
                DownloadStatus::Cancelled => {
                    reset_cancelled_state(entry);
                    entry.rec.status = DownloadStatus::Queued;
                }
                DownloadStatus::Downloading => {
                    return Err("Download is already in progress".to_string())
                }
                DownloadStatus::Completed => {
                    return Err("Download is already completed".to_string())
                }
                DownloadStatus::Failed => {
                    return Err("Use retry to restart a failed download".to_string())
                }
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        self.schedule();
        Ok(item)
    }

    pub fn pause_download(self: &Arc<Self>, id: &str) -> Result<DownloadItem, String> {
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            match entry.rec.status {
                DownloadStatus::Downloading => {
                    if let Some(live) = &entry.live {
                        snapshot_live_into_rec(&mut entry.rec, live);
                    }
                    entry.rec.total_time_ms = total_time_ms_now(entry);
                    entry.active_since = None;
                    entry.rec.status = DownloadStatus::Paused;
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                    if let Some(token) = &entry.cancel {
                        token.cancel();
                    }
                }
                DownloadStatus::Queued => {
                    entry.rec.status = DownloadStatus::Paused;
                    if let Some(token) = &entry.cancel {
                        token.cancel();
                    }
                    entry.speed_bps = 0.0;
                }
                other => {
                    return Err(format!(
                        "Cannot pause a download in the '{}' state",
                        other.as_str()
                    ))
                }
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        self.schedule();
        Ok(item)
    }

    pub fn resume_download(self: &Arc<Self>, id: &str) -> Result<DownloadItem, String> {
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            match entry.rec.status {
                DownloadStatus::Paused | DownloadStatus::Failed => {
                    entry.rec.status = DownloadStatus::Queued;
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    entry.rec.completed_at = None;
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                }
                other => {
                    return Err(format!(
                        "Cannot resume a download in the '{}' state",
                        other.as_str()
                    ))
                }
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        self.schedule();
        Ok(item)
    }

    pub fn retry_download(self: &Arc<Self>, id: &str) -> Result<DownloadItem, String> {
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            match entry.rec.status {
                DownloadStatus::Failed => {
                    entry.rec.status = DownloadStatus::Queued;
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                }
                DownloadStatus::Cancelled => {
                    reset_cancelled_state(entry);
                    entry.rec.status = DownloadStatus::Queued;
                }
                other => {
                    return Err(format!(
                        "Cannot retry a download in the '{}' state",
                        other.as_str()
                    ))
                }
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        self.schedule();
        Ok(item)
    }

    pub fn cancel_download(self: &Arc<Self>, id: &str) -> Result<DownloadItem, String> {
        let mut delete_now: Option<PathBuf> = None;
        let item = {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            if entry.rec.status == DownloadStatus::Completed {
                return Err("Completed downloads cannot be cancelled".to_string());
            }
            let was_alive = entry.slot_alive;
            if let Some(token) = &entry.cancel {
                token.cancel();
            }
            entry.rec.total_time_ms = total_time_ms_now(entry);
            entry.active_since = None;
            entry.rec.status = DownloadStatus::Cancelled;
            entry.rec.downloaded = 0;
            entry.rec.segments.clear();
            entry.rec.error = None;
            entry.rec.error_code = None;
            entry.rec.completed_at = None;
            entry.speed_bps = 0.0;
            entry.last_sample_at = None;
            entry.live = None;
            if !was_alive {
                delete_now = Some(PathBuf::from(&entry.rec.temp_path));
            }
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        if let Some(path) = delete_now {
            let _ = std::fs::remove_file(path);
        }
        self.emit_downloads();
        self.schedule();
        Ok(item)
    }

    pub fn remove_download(self: &Arc<Self>, id: &str, delete_file: bool) -> Result<(), String> {
        let mut immediate_cleanup: Option<(PathBuf, Option<PathBuf>)> = None;
        let mut wait_for_runner = false;
        {
            let mut inner = lock_inner(&self.inner);
            let entry = inner
                .downloads
                .get_mut(id)
                .filter(|e| !e.removing)
                .ok_or_else(|| "Download not found".to_string())?;
            let was_completed = entry.rec.status == DownloadStatus::Completed;
            let final_path = PathBuf::from(&entry.rec.save_path);
            let temp_path = PathBuf::from(&entry.rec.temp_path);
            if let Some(token) = &entry.cancel {
                token.cancel();
            }
            entry.rec.status = DownloadStatus::Cancelled;
            entry.removing = true;
            entry.live = None;
            entry.speed_bps = 0.0;
            self.db.delete_download(id)?;
            let final_to_delete = if delete_file && was_completed {
                Some(final_path)
            } else {
                None
            };
            if entry.slot_alive {
                wait_for_runner = true;
                // The cleanup task removes the entry and files once the runner exits.
                let mgr = self.clone();
                let id_owned = id.to_string();
                self.spawn_task(async move {
                    cleanup_removed_download(mgr, id_owned, temp_path, final_to_delete).await;
                });
            } else {
                inner.downloads.remove(id);
                immediate_cleanup = Some((temp_path, final_to_delete));
            }
        }
        if !wait_for_runner {
            if let Some((temp, extra)) = immediate_cleanup {
                let _ = std::fs::remove_file(temp);
                if let Some(final_path) = extra {
                    let _ = std::fs::remove_file(final_path);
                }
            }
            self.emit_downloads();
            self.schedule();
        }
        Ok(())
    }

    pub fn pause_all(self: &Arc<Self>) {
        let mut changed = false;
        {
            let mut inner = lock_inner(&self.inner);
            for entry in inner.downloads.values_mut() {
                if entry.removing {
                    continue;
                }
                match entry.rec.status {
                    DownloadStatus::Downloading => {
                        if let Some(live) = &entry.live {
                            snapshot_live_into_rec(&mut entry.rec, live);
                        }
                        entry.rec.total_time_ms = total_time_ms_now(entry);
                        entry.active_since = None;
                        entry.rec.status = DownloadStatus::Paused;
                        entry.speed_bps = 0.0;
                        entry.last_sample_at = None;
                        if let Some(token) = &entry.cancel {
                            token.cancel();
                        }
                        let _ = self.db.upsert_download(&entry.rec);
                        changed = true;
                    }
                    DownloadStatus::Queued => {
                        entry.rec.status = DownloadStatus::Paused;
                        if let Some(token) = &entry.cancel {
                            token.cancel();
                        }
                        entry.speed_bps = 0.0;
                        let _ = self.db.upsert_download(&entry.rec);
                        changed = true;
                    }
                    _ => {}
                }
            }
        }
        if changed {
            self.emit_downloads();
            self.schedule();
        }
    }

    pub fn resume_all(self: &Arc<Self>) {
        let mut changed = false;
        {
            let mut inner = lock_inner(&self.inner);
            for entry in inner.downloads.values_mut() {
                if entry.removing {
                    continue;
                }
                if entry.rec.status == DownloadStatus::Paused {
                    entry.rec.status = DownloadStatus::Queued;
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    let _ = self.db.upsert_download(&entry.rec);
                    changed = true;
                }
            }
        }
        if changed {
            self.emit_downloads();
            self.schedule();
        }
    }

    pub fn clear_completed(self: &Arc<Self>) {
        let mut changed = false;
        {
            let mut inner = lock_inner(&self.inner);
            let ids: Vec<String> = inner
                .downloads
                .values()
                .filter(|e| !e.removing && e.rec.status == DownloadStatus::Completed && !e.slot_alive)
                .map(|e| e.rec.id.clone())
                .collect();
            for id in ids {
                inner.downloads.remove(&id);
                let _ = self.db.delete_download(&id);
                changed = true;
            }
        }
        if changed {
            self.emit_downloads();
            self.schedule();
        }
    }

    pub fn set_download_category(
        self: &Arc<Self>,
        id: &str,
        category: Category,
    ) -> Result<DownloadItem, String> {
        let item = {
            let mut inner = lock_inner(&self.inner);
            let settings = inner.settings.clone();
            let (status, old_category, old_save, old_temp, was_alive) = {
                let entry = inner
                    .downloads
                    .get(id)
                    .filter(|e| !e.removing)
                    .ok_or_else(|| "Download not found".to_string())?;
                (
                    entry.rec.status,
                    entry.rec.category,
                    PathBuf::from(&entry.rec.save_path),
                    PathBuf::from(&entry.rec.temp_path),
                    entry.slot_alive,
                )
            };
            if status == DownloadStatus::Downloading
                || (status == DownloadStatus::Queued && was_alive)
            {
                return Err("Pause the download before changing its category".to_string());
            }

            let (new_save, new_temp) = if category == old_category {
                (old_save.clone(), old_temp.clone())
            } else {
                let desired_dir = download_dir_for(&settings, category);
                let current_dir = old_save
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_default();
                if desired_dir == current_dir {
                    (old_save.clone(), old_temp.clone())
                } else {
                    let filename = inner
                        .downloads
                        .get(id)
                        .map(|e| e.rec.filename.clone())
                        .unwrap_or_default();
                    let new_save =
                        compute_save_path(&settings, category, &filename, &inner, id);
                    let new_temp = temp_path_for(&new_save);
                    if let Some(parent) = new_save.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            format!("Failed to create the category folder: {e}")
                        })?;
                    }
                    if status == DownloadStatus::Completed {
                        if old_save.exists() {
                            std::fs::rename(&old_save, &new_save).map_err(|e| {
                                format!("Failed to move the downloaded file: {e}")
                            })?;
                        }
                    } else if old_temp.exists() {
                        std::fs::rename(&old_temp, &new_temp).map_err(|e| {
                            format!("Failed to move the partial download file: {e}")
                        })?;
                    }
                    (new_save, new_temp)
                }
            };
            let entry = inner
                .downloads
                .get_mut(id)
                .ok_or_else(|| "Download not found".to_string())?;
            entry.rec.category = category;
            entry.rec.category_locked = true;
            entry.rec.save_path = new_save.to_string_lossy().into_owned();
            entry.rec.temp_path = new_temp.to_string_lossy().into_owned();
            let rec = entry.rec.clone();
            self.db.upsert_download(&rec)?;
            item_from_entry(entry)
        };
        self.emit_downloads();
        Ok(item)
    }

    // -- grabbed links -----------------------------------------------------

    pub fn grab_link(&self, input: GrabbedInput) -> Result<(GrabbedLink, bool), String> {
        let (link, duplicate) = {
            let mut inner = lock_inner(&self.inner);
            if let Some(existing) = inner.grabbed.iter().find(|g| g.link.url == input.url) {
                (existing.link.clone(), true)
            } else {
                let ts = now_ms()
                    .max(inner.grabbed.first().map(|g| g.link.created_at + 1).unwrap_or(0));
                let record = GrabbedRecord {
                    link: GrabbedLink {
                        id: Uuid::new_v4().to_string(),
                        url: input.url.clone(),
                        filename: input
                            .filename
                            .as_deref()
                            .map(sanitize_filename)
                            .filter(|s| !s.is_empty()),
                        mime_type: non_empty(input.mime_type.as_deref()),
                        size: input.size,
                        source: input.source,
                        page_url: non_empty(input.page_url.as_deref()),
                        referrer: non_empty(input.referrer.as_deref()),
                        created_at: ts,
                    },
                    cookies: non_empty(input.cookies.as_deref()),
                    user_agent: non_empty(input.user_agent.as_deref()),
                };
                self.db.upsert_grabbed(&record)?;
                let link = record.link.clone();
                inner.grabbed.insert(0, record);
                (link, false)
            }
        };
        if !duplicate {
            self.emit_grabber();
        }
        Ok((link, duplicate))
    }

    pub fn dismiss_grabbed_link(&self, id: &str) -> Result<(), String> {
        let removed = {
            let mut inner = lock_inner(&self.inner);
            let before = inner.grabbed.len();
            inner.grabbed.retain(|g| g.link.id != id);
            if inner.grabbed.len() != before {
                self.db.delete_grabbed(id)?;
                true
            } else {
                false
            }
        };
        if removed {
            self.emit_grabber();
        }
        Ok(())
    }

    pub fn clear_grabbed_links(&self) -> Result<(), String> {
        {
            let mut inner = lock_inner(&self.inner);
            inner.grabbed.clear();
            self.db.clear_grabbed()?;
        }
        self.emit_grabber();
        Ok(())
    }

    pub fn download_grabbed_link(
        self: &Arc<Self>,
        id: &str,
        category: Option<Category>,
    ) -> Result<DownloadItem, String> {
        let record = {
            let inner = lock_inner(&self.inner);
            inner
                .grabbed
                .iter()
                .find(|g| g.link.id == id)
                .cloned()
                .ok_or_else(|| "Grabbed link not found".to_string())?
        };
        let referrer = record
            .link
            .referrer
            .clone()
            .or_else(|| record.link.page_url.clone());
        let request = AddDownloadsRequest {
            urls: vec![record.link.url.clone()],
            category,
            referrer,
            cookies: record.cookies.clone(),
            user_agent: record.user_agent.clone(),
            start: Some(true),
            source: Some(record.link.source.to_download_source()),
            filename: record.link.filename.clone(),
        };
        let created = self.add_downloads(request)?;
        let Some(item) = created.into_iter().next() else {
            return Err("A download for this URL already exists".to_string());
        };
        let removed = {
            let mut inner = lock_inner(&self.inner);
            let before = inner.grabbed.len();
            inner.grabbed.retain(|g| g.link.id != id);
            before != inner.grabbed.len()
        };
        if removed {
            let _ = self.db.delete_grabbed(id);
            self.emit_grabber();
        }
        Ok(item)
    }

    // -- clipboard ---------------------------------------------------------

    fn url_in_inbox_or_active(&self, inner: &Inner, url: &str) -> bool {
        inner.grabbed.iter().any(|g| g.link.url == url)
            || inner
                .downloads
                .values()
                .any(|e| !e.removing && e.rec.status.is_active() && e.rec.url == url)
    }

    /// Process URLs found on the clipboard: either auto-start downloads or add
    /// them to the Link Grabber inbox. Returns true when something changed.
    pub fn process_clipboard_text(self: &Arc<Self>, text: &str) -> bool {
        let urls = extract_urls(text);
        if urls.is_empty() {
            return false;
        }
        let settings = self.settings_snapshot();
        let mut fresh: Vec<String> = Vec::new();
        {
            let inner = lock_inner(&self.inner);
            for url in urls {
                if !self.url_in_inbox_or_active(&inner, &url) && !fresh.contains(&url) {
                    fresh.push(url);
                }
            }
        }
        if fresh.is_empty() {
            return false;
        }
        if settings.clipboard_auto_download {
            let request = AddDownloadsRequest {
                urls: fresh,
                source: Some(DownloadSource::Clipboard),
                start: Some(true),
                ..Default::default()
            };
            match self.add_downloads(request) {
                Ok(items) => !items.is_empty(),
                Err(_) => false,
            }
        } else {
            let mut changed = false;
            for url in fresh {
                let input = GrabbedInput {
                    url,
                    source: GrabbedSource::Clipboard,
                    ..Default::default()
                };
                if let Ok((_, duplicate)) = self.grab_link(input) {
                    if !duplicate {
                        changed = true;
                    }
                }
            }
            changed
        }
    }

    // -- ticker ------------------------------------------------------------

    fn tick(&self) {
        let any_active;
        {
            let mut inner = lock_inner(&self.inner);
            let now = Instant::now();
            let mut active = false;
            let ids: Vec<String> = inner
                .downloads
                .iter()
                .filter(|(_, e)| {
                    !e.removing
                        && matches!(
                            e.rec.status,
                            DownloadStatus::Downloading | DownloadStatus::Queued
                        )
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let Some(entry) = inner.downloads.get_mut(&id) else {
                    continue;
                };
                if entry.rec.status == DownloadStatus::Queued {
                    active = true;
                    continue;
                }
                active = true;
                let bytes_now = entry
                    .live
                    .as_ref()
                    .map(|l| l.total_written())
                    .unwrap_or(entry.rec.downloaded);
                let progressed = bytes_now > entry.last_sample_bytes;
                if progressed {
                    entry.last_progress_at = Some(now);
                }
                match entry.last_sample_at {
                    None => {
                        entry.last_sample_at = Some(now);
                        entry.last_sample_bytes = bytes_now;
                    }
                    Some(last) => {
                        let dt = now.saturating_duration_since(last).as_secs_f64();
                        if dt >= 0.05 {
                            let instant = bytes_now.saturating_sub(entry.last_sample_bytes) as f64 / dt;
                            // Time-based exponential moving average: smooth enough to hide
                            // token-bucket bursts, responsive enough to reflect live limit changes.
                            let alpha = 1.0 - (-dt / SPEED_SMOOTHING_TAU_SECS).exp();
                            let smoothed = (alpha * instant + (1.0 - alpha) * entry.speed_bps).max(0.0);
                            let idle_secs = entry
                                .last_progress_at
                                .map(|t| now.saturating_duration_since(t).as_secs_f64())
                                .unwrap_or(0.0);
                            entry.speed_bps = if idle_secs >= SPEED_IDLE_ZERO_SECS { 0.0 } else { smoothed };
                            if entry.speed_bps > entry.rec.peak_speed_bps {
                                entry.rec.peak_speed_bps = entry.speed_bps;
                            }
                            entry.last_sample_bytes = bytes_now;
                            entry.last_sample_at = Some(now);
                        }
                    }
                }
                if let Some(live) = entry.live.clone() {
                    snapshot_live_into_rec(&mut entry.rec, &live);
                    // Persist a snapshot that includes the current active interval
                    // without mutating the accumulated base stored in `entry.rec`.
                    let mut snap = entry.rec.clone();
                    snap.total_time_ms = total_time_ms_now(entry);
                    let _ = self.db.upsert_download(&snap);
                }
            }
            any_active = active;
        }
        if any_active {
            self.emit_downloads();
        }
    }
}

async fn ticker_loop(mgr: Arc<DownloadManager>) {
    let mut interval = tokio::time::interval(Duration::from_millis(TICK_MS));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if mgr.stopped.load(Ordering::Acquire) {
            break;
        }
        mgr.tick();
    }
}

async fn cleanup_removed_download(
    mgr: Arc<DownloadManager>,
    id: String,
    temp_path: PathBuf,
    final_to_delete: Option<PathBuf>,
) {
    // Wait for the runner to exit (it observes the cancelled token promptly).
    for _ in 0..800 {
        let done = {
            let inner = lock_inner(&mgr.inner);
            match inner.downloads.get(&id) {
                Some(entry) => !entry.slot_alive,
                None => true,
            }
        };
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    {
        let mut inner = lock_inner(&mgr.inner);
        inner.downloads.remove(&id);
    }
    let _ = std::fs::remove_file(temp_path);
    if let Some(path) = final_to_delete {
        let _ = std::fs::remove_file(path);
    }
    mgr.emit_downloads();
    mgr.schedule();
}

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

enum ExecOutcome {
    Completed(CompletedData),
    Cancelled,
    Failed(RunFailure),
}

struct CompletedData {
    save_path: PathBuf,
    temp_path: PathBuf,
    total_size: u64,
}

struct PreparedRun {
    file: Arc<File>,
    live: Arc<LiveState>,
    url: String,
    headers: RequestHeaders,
    range_mode: bool,
    workers: usize,
}

struct RunPrep {
    settings: Settings,
    rec: DownloadRecord,
    global: Arc<RateLimiter>,
}

async fn run_download(
    mgr: Arc<DownloadManager>,
    id: String,
    run_id: u64,
    cancel: CancellationToken,
) {
    let started = {
        let mut inner = lock_inner(&mgr.inner);
        match inner.downloads.get_mut(&id) {
            Some(entry)
                if entry.run_id == run_id
                    && !entry.removing
                    && entry.rec.status == DownloadStatus::Queued =>
            {
                entry.rec.status = DownloadStatus::Downloading;
                if entry.rec.started_at.is_none() {
                    entry.rec.started_at = Some(now_ms());
                }
                entry.rec.completed_at = None;
                entry.rec.error = None;
                entry.rec.error_code = None;
                entry.active_since = Some(Instant::now());
                entry.speed_bps = 0.0;
                entry.last_sample_bytes = entry.rec.downloaded;
                entry.last_sample_at = Some(Instant::now());
                entry.live = None;
                let rec = entry.rec.clone();
                let _ = mgr.db.upsert_download(&rec);
                true
            }
            _ => false,
        }
    };

    let outcome = if started {
        mgr.emit_downloads();
        execute_download(mgr.clone(), &id, run_id, &cancel).await
    } else {
        ExecOutcome::Cancelled
    };

    finish_download(&mgr, &id, run_id, outcome);
    mgr.schedule();
}

async fn execute_download(
    mgr: Arc<DownloadManager>,
    id: &str,
    run_id: u64,
    cancel: &CancellationToken,
) -> ExecOutcome {
    // Snapshot settings & record.
    let prep = {
        let inner = lock_inner(&mgr.inner);
        let Some(entry) = inner.downloads.get(id) else {
            return ExecOutcome::Cancelled;
        };
        if entry.run_id != run_id || entry.removing {
            return ExecOutcome::Cancelled;
        }
        RunPrep {
            settings: inner.settings.clone(),
            rec: entry.rec.clone(),
            global: inner.global_limiter.clone(),
        }
    };
    let RunPrep {
        settings,
        rec,
        global,
    } = prep;

    let headers = RequestHeaders {
        user_agent: rec.user_agent.clone(),
        referer: rec.referrer.clone(),
        cookie: rec.cookies.clone(),
    };

    // 1. Probe (cancellable).
    let probe_result = tokio::select! {
        biased;
        _ = cancel.cancelled() => return ExecOutcome::Cancelled,
        r = probe(&mgr.http, &rec.url, &headers) => r,
    };
    let probe = match probe_result {
        Ok(p) => p,
        Err(e) => return ExecOutcome::Failed(RunFailure::new(e.code, e.message)),
    };
    if cancel.is_cancelled() {
        return ExecOutcome::Cancelled;
    }

    // 2. Decide resume vs fresh.
    let temp_path = PathBuf::from(&rec.temp_path);
    let can_resume = rec.supports_ranges
        && rec.resumable
        && rec.downloaded > 0
        && !rec.segments.is_empty()
        && rec.total_size > 0
        && temp_path.exists();
    let mut restart = !can_resume;
    if can_resume {
        let validators_changed = validators_differ(rec.etag.as_deref(), probe.etag.as_deref())
            || validators_differ(rec.last_modified.as_deref(), probe.last_modified.as_deref());
        let total_changed = !probe.supports_ranges || probe.total_size != rec.total_size;
        if validators_changed || total_changed {
            restart = true;
        }
    }

    // 3. Prepare live state & file.
    let plan = if !restart {
        // ---- Resume path ----
        let connections = settings.connections_per_download.clamp(1, 32);
        // Per-download limiter follows the item's own speed_limit_kbps (never the global rate).
        let per_download = Arc::new(RateLimiter::new(kbps_to_bytes_per_sec(rec.speed_limit_kbps)));
        let live = LiveState::from_saved_range(
            probe.total_size,
            &rec.segments,
            settings.min_segment_bytes(),
            per_download,
        );
        let file = match open_partial_resume(&temp_path, probe.total_size) {
            Ok(f) => f,
            Err(e) => {
                return ExecOutcome::Failed(RunFailure::new(
                    "disk",
                    format!("Failed to open the partial file for resuming: {e}"),
                ))
            }
        };
        let attach = {
            let mut inner = lock_inner(&mgr.inner);
            match inner.downloads.get_mut(id) {
                Some(entry)
                    if entry.run_id == run_id
                        && !entry.removing
                        && entry.rec.status == DownloadStatus::Downloading =>
                {
                    entry.rec.connections = connections;
                    entry.rec.total_size = probe.total_size;
                    entry.rec.supports_ranges = true;
                    entry.rec.resumable = true;
                    entry.rec.final_url = Some(probe.final_url.clone());
                    if let Some(mime) = &probe.mime_type {
                        entry.rec.mime_type = Some(mime.clone());
                    }
                    entry.rec.etag = probe.etag.clone();
                    entry.rec.last_modified = probe.last_modified.clone();
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    // Sync the limiter with the latest persisted per-download limit;
                    // `set_download_speed_limit` may have run while we were probing.
                    live.per_download
                        .set_rate(kbps_to_bytes_per_sec(entry.rec.speed_limit_kbps));
                    entry.live = Some(live.clone());
                    let _ = mgr.db.upsert_download(&entry.rec);
                    true
                }
                _ => false,
            }
        };
        if !attach {
            return ExecOutcome::Cancelled;
        }
        PreparedRun {
            file: Arc::new(file),
            live,
            url: probe.final_url.clone(),
            headers,
            range_mode: true,
            workers: connections as usize,
        }
    } else {
        // ---- Fresh path ----
        let new_filename = if rec.custom_filename {
            sanitize_filename(&rec.filename)
        } else {
            let name_url = if url_basename(&probe.final_url).is_some() {
                probe.final_url.as_str()
            } else {
                rec.url.as_str()
            };
            choose_filename(
                None,
                probe.content_disposition.as_deref(),
                name_url,
                probe.mime_type.as_deref(),
            )
        };
        let new_category = if rec.category_locked {
            rec.category
        } else {
            classify(
                &new_filename,
                &probe.final_url,
                probe.mime_type.as_deref(),
                &settings.custom_rules,
            )
        };
        let connections = settings.connections_per_download.clamp(1, 32);
        let range_mode = probe.supports_ranges && probe.total_size > 0;
        // Per-download limiter follows the item's own speed_limit_kbps for both
        // range mode and single-stream mode; the global bucket is applied on top.
        let per_download = Arc::new(RateLimiter::new(kbps_to_bytes_per_sec(rec.speed_limit_kbps)));
        let live = if range_mode {
            let plan_ranges = plan_initial_segments(
                probe.total_size,
                connections as usize,
                settings.min_segment_bytes(),
            );
            LiveState::new_range(
                probe.total_size,
                &plan_ranges,
                settings.min_segment_bytes(),
                per_download,
            )
        } else {
            LiveState::new_single(probe.total_size, per_download)
        };

        // Compute paths and update the record atomically under the lock.
        let (temp_path, attach) = {
            let mut inner = lock_inner(&mgr.inner);
            let attach_check = inner
                .downloads
                .get(id)
                .map(|e| {
                    e.run_id == run_id
                        && !e.removing
                        && e.rec.status == DownloadStatus::Downloading
                })
                .unwrap_or(false);
            if !attach_check {
                (PathBuf::new(), false)
            } else {
                let save_path =
                    compute_save_path(&settings, new_category, &new_filename, &inner, id);
                let temp_path = temp_path_for(&save_path);
                let entry = inner.downloads.get_mut(id).expect("checked above");
                entry.rec.filename = new_filename.clone();
                entry.rec.category = new_category;
                entry.rec.save_path = save_path.to_string_lossy().into_owned();
                entry.rec.temp_path = temp_path.to_string_lossy().into_owned();
                entry.rec.total_size = probe.total_size;
                entry.rec.supports_ranges = range_mode;
                entry.rec.resumable = range_mode;
                entry.rec.final_url = Some(probe.final_url.clone());
                entry.rec.mime_type = probe.mime_type.clone();
                entry.rec.etag = probe.etag.clone();
                entry.rec.last_modified = probe.last_modified.clone();
                entry.rec.downloaded = 0;
                entry.rec.segments = Vec::new();
                entry.rec.connections = connections;
                entry.rec.error = None;
                entry.rec.error_code = None;
                entry.rec.completed_at = None;
                entry.speed_bps = 0.0;
                entry.last_sample_bytes = 0;
                entry.last_sample_at = Some(Instant::now());
                // Sync with the latest persisted per-download limit in case
                // `set_download_speed_limit` ran while the probe was in flight.
                live.per_download
                    .set_rate(kbps_to_bytes_per_sec(entry.rec.speed_limit_kbps));
                entry.live = Some(live.clone());
                let _ = mgr.db.upsert_download(&entry.rec);
                (temp_path, true)
            }
        };
        if !attach {
            return ExecOutcome::Cancelled;
        }

        // Create the partial file outside the lock.
        let file = match create_partial_file(&temp_path, if range_mode { Some(probe.total_size) } else { None }) {
            Ok(f) => f,
            Err(e) => {
                return ExecOutcome::Failed(RunFailure::new(
                    "disk",
                    format!("Failed to create the partial file: {e}"),
                ))
            }
        };
        {
            let mut inner = lock_inner(&mgr.inner);
            if let Some(entry) = inner.downloads.get_mut(id) {
                if entry.run_id == run_id
                    && !entry.removing
                    && entry.rec.status == DownloadStatus::Downloading
                {
                    entry.rec.segments = live.snapshot();
                    let _ = mgr.db.upsert_download(&entry.rec);
                }
            }
        }
        PreparedRun {
            file: Arc::new(file),
            live,
            url: probe.final_url.clone(),
            headers,
            range_mode,
            workers: connections as usize,
        }
    };

    // 4. Run the engine.
    let engine_outcome = if plan.range_mode {
        let ctx = RangeWorkerCtx {
            client: mgr.http.clone(),
            url: plan.url.clone(),
            headers: plan.headers.clone(),
            file: plan.file.clone(),
            live: plan.live.clone(),
            global,
        };
        run_range_download(ctx, plan.workers, cancel.clone()).await
    } else {
        let ctx = SingleStreamCtx {
            client: mgr.http.clone(),
            url: plan.url.clone(),
            headers: plan.headers.clone(),
            file: plan.file.clone(),
            live: plan.live.clone(),
            global,
        };
        run_single_stream(ctx, cancel.clone()).await
    };

    match engine_outcome {
        EngineOutcome::Cancelled => ExecOutcome::Cancelled,
        EngineOutcome::Failed(failure) => ExecOutcome::Failed(failure),
        EngineOutcome::Completed => finalize_completed(&mgr, id, run_id, plan).await,
    }
}

fn open_partial_resume(path: &Path, total_size: u64) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(false)
        .open(path)?;
    let len = file.metadata()?.len();
    if len != total_size {
        file.set_len(total_size)?;
    }
    Ok(file)
}

fn create_partial_file(path: &Path, preallocate: Option<u64>) -> std::io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    if let Some(total) = preallocate {
        file.set_len(total)?;
    }
    Ok(file)
}

async fn finalize_completed(
    mgr: &Arc<DownloadManager>,
    id: &str,
    run_id: u64,
    plan: PreparedRun,
) -> ExecOutcome {
    // Flush all data to disk before renaming.
    let sync_file = plan.file.clone();
    let sync_res = tokio::task::spawn_blocking(move || sync_file.sync_all()).await;
    match sync_res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            return ExecOutcome::Failed(RunFailure::new(
                "disk",
                format!("Failed to flush the downloaded data to disk: {e}"),
            ))
        }
        Err(e) => {
            return ExecOutcome::Failed(RunFailure::new(
                "disk",
                format!("Failed to flush the downloaded data to disk: {e}"),
            ))
        }
    }
    // Drop every file handle so the rename succeeds on Windows.
    drop(plan.file);

    let (source_temp, filename, category, mut save_path) = {
        let inner = lock_inner(&mgr.inner);
        let Some(entry) = inner.downloads.get(id) else {
            return ExecOutcome::Cancelled;
        };
        if entry.run_id != run_id || entry.removing {
            return ExecOutcome::Cancelled;
        }
        (
            PathBuf::from(&entry.rec.temp_path),
            entry.rec.filename.clone(),
            entry.rec.category,
            PathBuf::from(&entry.rec.save_path),
        )
    };

    let final_total = plan.live.total_size();
    for _attempt in 0..6 {
        // Recompute a unique path if the destination became occupied.
        let occupied = {
            let inner = lock_inner(&mgr.inner);
            let reserved = reserved_paths_from(&inner, Some(id));
            save_path.exists()
                || reserved.contains(&path_key(&save_path.to_string_lossy()))
        };
        if occupied {
            let inner = lock_inner(&mgr.inner);
            save_path = compute_save_path(&inner.settings, category, &filename, &inner, id);
        }
        if let Some(parent) = save_path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return ExecOutcome::Failed(RunFailure::new(
                    "disk",
                    format!("Failed to create the destination folder: {e}"),
                ));
            }
        }
        match std::fs::rename(&source_temp, &save_path) {
            Ok(()) => {
                let temp_path = temp_path_for(&save_path);
                return ExecOutcome::Completed(CompletedData {
                    save_path,
                    temp_path,
                    total_size: final_total,
                });
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                // Destination raced with another writer; pick a new name.
                let inner = lock_inner(&mgr.inner);
                let mut excluded = reserved_paths_from(&inner, Some(id));
                excluded.insert(path_key(&save_path.to_string_lossy()));
                let dir = save_path
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_default();
                save_path = unique_dest_in_dir(&dir, &filename, &excluded);
                continue;
            }
            Err(e) => {
                return ExecOutcome::Failed(RunFailure::new(
                    "disk",
                    format!("Failed to move the completed file into place: {e}"),
                ))
            }
        }
    }
    ExecOutcome::Failed(RunFailure::new(
        "disk",
        "Could not find a free filename for the completed download",
    ))
}

fn finish_download(mgr: &Arc<DownloadManager>, id: &str, run_id: u64, outcome: ExecOutcome) {
    let mut delete_temp: Option<PathBuf> = None;
    let mut do_emit = false;
    let mut early_return = false;
    {
        let mut inner = lock_inner(&mgr.inner);
        let Some(entry) = inner.downloads.get_mut(id) else {
            drop(inner);
            // Nothing to clean up in memory; still allow the queue to progress.
            mgr.schedule();
            return;
        };
        if entry.run_id != run_id {
            early_return = true;
        } else if entry.removing {
            entry.slot_alive = false;
            entry.live = None;
            entry.cancel = None;
            entry.speed_bps = 0.0;
        } else {
            let live = entry.live.take();
            match outcome {
                ExecOutcome::Completed(data) => {
                    if let Some(live) = &live {
                        mark_all_segments_done(live);
                        snapshot_live_into_rec(&mut entry.rec, live);
                    }
                    let total = data.total_size.max(entry.rec.downloaded);
                    entry.rec.total_size = total;
                    entry.rec.downloaded = total;
                    record_final_speed_sample(entry, total);
                    entry.rec.save_path = data.save_path.to_string_lossy().into_owned();
                    entry.rec.temp_path = data.temp_path.to_string_lossy().into_owned();
                    entry.rec.status = DownloadStatus::Completed;
                    entry.rec.completed_at = Some(now_ms());
                    entry.rec.error = None;
                    entry.rec.error_code = None;
                    entry.rec.total_time_ms = total_time_ms_now(entry);
                    entry.active_since = None;
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                    entry.slot_alive = false;
                    entry.cancel = None;
                    let _ = mgr.db.upsert_download(&entry.rec);
                    do_emit = true;
                    drop(live);
                }
                ExecOutcome::Failed(failure) => {
                    match entry.rec.status {
                        DownloadStatus::Downloading => {
                            if let Some(live) = &live {
                                snapshot_live_into_rec(&mut entry.rec, live);
                            }
                            if mgr.stopped.load(Ordering::Acquire) {
                                // App is quitting: keep the row as `downloading` so the
                                // next launch's crash recovery resumes it (or marks it
                                // interrupted) with the latest snapshot.
                                let mut snap = entry.rec.clone();
                                snap.total_time_ms = total_time_ms_now(entry);
                                let _ = mgr.db.upsert_download(&snap);
                            } else {
                                let bytes_now = entry.rec.downloaded;
                                record_final_speed_sample(entry, bytes_now);
                                entry.rec.status = DownloadStatus::Failed;
                                entry.rec.error = Some(failure.message);
                                entry.rec.error_code = Some(failure.code);
                                entry.rec.total_time_ms = total_time_ms_now(entry);
                                entry.active_since = None;
                                entry.speed_bps = 0.0;
                                entry.last_sample_at = None;
                                let _ = mgr.db.upsert_download(&entry.rec);
                                do_emit = true;
                            }
                        }
                        DownloadStatus::Paused => {
                            if let Some(live) = &live {
                                snapshot_live_into_rec(&mut entry.rec, live);
                                let _ = mgr.db.upsert_download(&entry.rec);
                                do_emit = true;
                            }
                        }
                        DownloadStatus::Cancelled => {
                            delete_temp = Some(PathBuf::from(&entry.rec.temp_path));
                            do_emit = true;
                        }
                        _ => {}
                    }
                    entry.slot_alive = false;
                    entry.cancel = None;
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                    drop(live);
                }
                ExecOutcome::Cancelled => {
                    match entry.rec.status {
                        DownloadStatus::Paused => {
                            if let Some(live) = &live {
                                snapshot_live_into_rec(&mut entry.rec, live);
                                let _ = mgr.db.upsert_download(&entry.rec);
                                do_emit = true;
                            }
                        }
                        DownloadStatus::Cancelled => {
                            entry.rec.downloaded = 0;
                            entry.rec.segments.clear();
                            let _ = mgr.db.upsert_download(&entry.rec);
                            delete_temp = Some(PathBuf::from(&entry.rec.temp_path));
                            do_emit = true;
                        }
                        DownloadStatus::Downloading => {
                            if let Some(live) = &live {
                                snapshot_live_into_rec(&mut entry.rec, live);
                            }
                            if mgr.stopped.load(Ordering::Acquire) {
                                // App shutdown: leave the persisted row as `downloading`
                                // so startup recovery handles it on the next launch.
                                let mut snap = entry.rec.clone();
                                snap.total_time_ms = total_time_ms_now(entry);
                                let _ = mgr.db.upsert_download(&snap);
                            } else {
                                entry.rec.status = DownloadStatus::Failed;
                                entry.rec.error = Some("The download was interrupted".to_string());
                                entry.rec.error_code = Some("interrupted".to_string());
                                entry.rec.total_time_ms = total_time_ms_now(entry);
                                entry.active_since = None;
                                let _ = mgr.db.upsert_download(&entry.rec);
                                do_emit = true;
                            }
                        }
                        _ => {}
                    }
                    entry.speed_bps = 0.0;
                    entry.last_sample_at = None;
                    entry.slot_alive = false;
                    entry.cancel = None;
                    drop(live);
                }
            }
        }
    }
    if early_return {
        if let Some(path) = delete_temp {
            let _ = std::fs::remove_file(path);
        }
        return;
    }
    if let Some(path) = delete_temp {
        let _ = std::fs::remove_file(path);
    }
    if do_emit {
        mgr.emit_downloads();
    }
    mgr.schedule();
}


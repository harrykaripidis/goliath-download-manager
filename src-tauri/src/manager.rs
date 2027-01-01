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
use crate::filename::{
    filename_from_url, is_untrusted_browser_filename, sanitize_filename, unique_filename,
    url_basename,
};
use crate::models::{
    kbps_to_bytes_per_sec, now_ms, AddDownloadsRequest, Category, CategorySaveDir,
    ConfirmDownloadRequest, DownloadConfirmationDetails, DownloadItem, DownloadSource,
    DownloadStatus, GrabbedLink, GrabbedSource, PendingConfirmation, Settings, SettingsPatch,
    MAX_SPEED_LIMIT_KBPS,
};
use crate::probe::{choose_filename, probe, RequestHeaders};
use crate::ratelimit::RateLimiter;

pub const EVENT_DOWNLOADS: &str = "downloads://updated";
pub const EVENT_GRABBER: &str = "grabber://updated";
pub const EVENT_CONFIRM_REQUESTED: &str = "confirm://requested";
pub const EVENT_SETTINGS_UPDATED: &str = "settings://updated";
/// Upper bound for probing a pending browser download in the confirmation
/// dialog so the dialog can never hang on a slow server.
pub const CONFIRM_PROBE_TIMEOUT: Duration = Duration::from_millis(12_000);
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

    /// Bring the main window to the front (used when a browser-initiated
    /// download needs confirmation). No-op for test/no-op buses.
    pub fn show_main_window(&self) {
        match self {
            EventBus::Tauri(app) => {
                use tauri::Manager;
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.unminimize();
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            EventBus::Test(_) | EventBus::Noop => {}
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

/// Default download folder for a category. A remembered folder for the
/// category (chosen in the browser-download confirmation dialog) takes
/// precedence over `downloadDir` / `categoryFolders`.
pub fn download_dir_for(settings: &Settings, category: Category) -> PathBuf {
    if let Some(remembered) = settings.remembered_folders.get(&category) {
        let trimmed = remembered.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let base = PathBuf::from(&settings.download_dir);
    match crate::categories::category_folder(settings, category) {
        Some(folder) => base.join(folder),
        None => base,
    }
}

/// Folder for a download: an explicit per-download `save_dir_override` wins
/// and is used verbatim (no category subfolder appended); otherwise the
/// category folder from settings is used.
pub fn save_dir_for(
    settings: &Settings,
    category: Category,
    save_dir_override: Option<&str>,
) -> PathBuf {
    match save_dir_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => download_dir_for(settings, category),
    }
}

/// Host component of a URL, if valid.
pub fn host_from_url(raw: &str) -> Option<String> {
    url::Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_string()))
}

/// Free bytes on the volume holding `path`, walking up to the nearest existing
/// ancestor so folders that do not exist yet still resolve.
pub fn available_space_for_path(path: &Path) -> Option<u64> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        if !candidate.as_os_str().is_empty() && candidate.exists() {
            return fs2::available_space(candidate).ok();
        }
        current = candidate.parent();
    }
    // Relative paths with no existing ancestor resolve against the cwd.
    std::env::current_dir()
        .ok()
        .and_then(|cwd| fs2::available_space(cwd).ok())
}

/// Free bytes for `path` (0 when unknown).
pub fn free_space_for_path(path: &Path) -> u64 {
    available_space_for_path(path).unwrap_or(0)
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

fn compute_save_path(
    settings: &Settings,
    category: Category,
    filename: &str,
    save_dir_override: Option<&str>,
    inner: &Inner,
    exclude_id: &str,
) -> PathBuf {
    let dir = save_dir_for(settings, category, save_dir_override);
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

/// A browser-initiated download awaiting user confirmation. Kept in memory
/// only; hidden headers are used for the confirmation probe and the eventual
/// download.
#[derive(Debug, Clone)]
pub struct PendingDownload {
    pub id: String,
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub page_url: Option<String>,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: u64,
}

impl PendingDownload {
    pub fn confirmation(&self) -> PendingConfirmation {
        PendingConfirmation {
            id: self.id.clone(),
            url: self.url.clone(),
            filename: self.filename.clone(),
            mime_type: self.mime_type.clone(),
            size: self.size,
            host: host_from_url(&self.url),
            created_at: self.created_at,
        }
    }
}

/// Input for queueing a browser-initiated download for confirmation.
#[derive(Debug, Clone, Default)]
pub struct PendingDownloadInput {
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub page_url: Option<String>,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
}

/// Result of queueing a browser download for confirmation.
#[derive(Debug, Clone)]
pub enum PendingAddOutcome {
    /// A queued/downloading/paused download with the same URL already exists.
    ActiveDuplicate(DownloadItem),
    /// The same URL is already waiting for confirmation.
    PendingDuplicate(PendingConfirmation),
    /// A new pending confirmation was created.
    Created(PendingConfirmation),
}

struct Inner {
    settings: Settings,
    downloads: HashMap<String, DownloadEntry>,
    grabbed: Vec<GrabbedRecord>,
    pending: Vec<PendingDownload>,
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
        note: entry.rec.note.clone(),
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
        // Startup cleanup: cancelled rows and orphaned `.goliath.part` files
        // (e.g. left behind by 1.0.0 after removing an active download) must not
        // keep occupying disk space. Rows that can still resume keep their partials.
        for entry in downloads.values() {
            if entry.rec.status == DownloadStatus::Cancelled && !entry.rec.temp_path.is_empty() {
                remove_file_with_retry(Path::new(&entry.rec.temp_path));
            }
        }
        cleanup_orphan_partials(&downloads, &settings);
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
                pending: Vec::new(),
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

    // -- download confirmations -------------------------------------------

    /// Queue a browser-initiated download for user confirmation instead of
    /// starting it immediately. Deduplicates against active (queued /
    /// downloading / paused) downloads and already-pending URLs. A new pending
    /// entry emits `confirm://requested` and brings the main window forward.
    pub fn add_pending_browser_download(&self, input: PendingDownloadInput) -> PendingAddOutcome {
        let url = input.url.trim().to_string();
        let outcome = {
            let mut inner = lock_inner(&self.inner);
            if let Some(existing) = inner
                .downloads
                .values()
                .filter(|e| !e.removing && e.rec.status.is_active() && e.rec.url == url)
                .max_by_key(|e| e.rec.created_at)
                .map(item_from_entry)
            {
                PendingAddOutcome::ActiveDuplicate(existing)
            } else if let Some(pending) = inner.pending.iter().find(|p| p.url == url) {
                PendingAddOutcome::PendingDuplicate(pending.confirmation())
            } else {
                let suggested_filename = non_empty(input.filename.as_deref())
                    .filter(|name| !is_untrusted_browser_filename(name, &url));
                let pending = PendingDownload {
                    id: Uuid::new_v4().to_string(),
                    url,
                    filename: suggested_filename,
                    mime_type: non_empty(input.mime_type.as_deref()),
                    size: input.size,
                    page_url: non_empty(input.page_url.as_deref()),
                    referrer: non_empty(input.referrer.as_deref()),
                    cookies: non_empty(input.cookies.as_deref()),
                    user_agent: non_empty(input.user_agent.as_deref()),
                    created_at: now_ms(),
                };
                let confirmation = pending.confirmation();
                inner.pending.insert(0, pending);
                PendingAddOutcome::Created(confirmation)
            }
        };
        match &outcome {
            PendingAddOutcome::Created(confirmation) => {
                self.bus.emit(EVENT_CONFIRM_REQUESTED, confirmation.clone());
                self.bus.show_main_window();
            }
            PendingAddOutcome::PendingDuplicate(_) => {
                // Bring the app forward again so the still-pending download can be confirmed.
                self.bus.show_main_window();
            }
            PendingAddOutcome::ActiveDuplicate(_) => {}
        }
        outcome
    }

    /// Pending browser downloads awaiting confirmation, newest first.
    pub fn list_pending_confirmations(&self) -> Vec<PendingConfirmation> {
        let inner = lock_inner(&self.inner);
        inner
            .pending
            .iter()
            .map(PendingDownload::confirmation)
            .collect()
    }

    /// Internal lookup (includes hidden headers).
    pub fn get_pending(&self, id: &str) -> Option<PendingDownload> {
        let inner = lock_inner(&self.inner);
        inner.pending.iter().find(|p| p.id == id).cloned()
    }

    /// Remove and return a pending download by id.
    pub fn remove_pending(&self, id: &str) -> Option<PendingDownload> {
        let mut inner = lock_inner(&self.inner);
        let index = inner.pending.iter().position(|p| p.id == id)?;
        Some(inner.pending.remove(index))
    }

    /// Dismiss a pending browser download (user cancelled the dialog).
    pub fn cancel_pending_download(&self, id: &str) -> Result<(), String> {
        match self.remove_pending(id) {
            Some(_) => Ok(()),
            None => Err("Pending download not found".to_string()),
        }
    }

    /// Probe a pending download (bounded by `CONFIRM_PROBE_TIMEOUT`) and build
    /// the details shown in the confirmation dialog. Probe failures fall back
    /// to the metadata supplied by the browser extension.
    pub async fn prepare_download_confirmation(
        &self,
        id: &str,
    ) -> Result<DownloadConfirmationDetails, String> {
        let pending = self
            .get_pending(id)
            .ok_or_else(|| "Pending download not found".to_string())?;
        let settings = self.settings_snapshot();
        let headers = RequestHeaders {
            user_agent: pending.user_agent.clone(),
            referer: pending
                .referrer
                .clone()
                .or_else(|| pending.page_url.clone()),
            cookie: pending.cookies.clone(),
        };
        // Probe is bounded so a slow/unreachable server cannot hang the dialog.
        let probe_result = tokio::time::timeout(
            CONFIRM_PROBE_TIMEOUT,
            probe(&self.http, &pending.url, &headers),
        )
        .await
        .ok()
        .and_then(|result| result.ok());

        // Sanitized suggested filename from the extension, when present.
        let suggested = pending
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_filename)
            .filter(|s| !s.trim().is_empty());

        let (filename, final_url, mime_type, size, supports_ranges) = match probe_result {
            Some(probe) => {
                let filename = suggested.clone().unwrap_or_else(|| {
                    choose_filename(
                        None,
                        probe.content_disposition.as_deref(),
                        &pending.url,
                        probe.mime_type.as_deref(),
                    )
                });
                let mime = probe.mime_type.clone().or_else(|| pending.mime_type.clone());
                let size = if probe.total_size > 0 {
                    probe.total_size
                } else {
                    pending.size.unwrap_or(0)
                };
                (
                    filename,
                    probe.final_url.clone(),
                    mime,
                    size,
                    probe.supports_ranges && size > 0,
                )
            }
            None => {
                let filename = suggested.clone().unwrap_or_else(|| {
                    choose_filename(None, None, &pending.url, pending.mime_type.as_deref())
                });
                let size = pending.size.unwrap_or(0);
                (
                    filename,
                    pending.url.clone(),
                    pending.mime_type.clone(),
                    size,
                    false,
                )
            }
        };
        let category = classify(
            &filename,
            &final_url,
            mime_type.as_deref(),
            &settings.custom_rules,
        );
        let save_dir = download_dir_for(&settings, category);
        let free_space_bytes = free_space_for_path(&save_dir);
        Ok(DownloadConfirmationDetails {
            id: pending.id.clone(),
            url: pending.url.clone(),
            final_url,
            filename,
            mime_type,
            size,
            host: host_from_url(&pending.url),
            resumable: supports_ranges,
            supports_ranges,
            category,
            save_dir: save_dir.to_string_lossy().into_owned(),
            free_space_bytes,
            source: DownloadSource::Browser.as_str().to_string(),
        })
    }

    /// Default save folder for a category (remembered folder → downloadDir /
    /// categoryFolder) plus free space on that volume.
    pub fn category_save_dir(&self, category: Category) -> CategorySaveDir {
        let settings = self.settings_snapshot();
        let dir = download_dir_for(&settings, category);
        let free_space_bytes = free_space_for_path(&dir);
        CategorySaveDir {
            save_dir: dir.to_string_lossy().into_owned(),
            free_space_bytes,
        }
    }

    /// Confirm a pending browser download with the user's choices: category
    /// (locked), save folder, optional per-file subfolder, remembered folder
    /// and note. Creates the download (paused when `start` is false).
    pub fn confirm_pending_download(
        self: &Arc<Self>,
        request: ConfirmDownloadRequest,
    ) -> Result<DownloadItem, String> {
        let pending = self
            .remove_pending(&request.id)
            .ok_or_else(|| "Pending download not found".to_string())?;
        let category = request.category;
        let current_settings = self.settings_snapshot();
        let requested_dir = request.save_dir.trim();
        let base = if requested_dir.is_empty() {
            download_dir_for(&current_settings, category)
        } else {
            PathBuf::from(requested_dir)
        };

        if request.remember_folder {
            // Update atomically against the live settings so a concurrent
            // `update_settings` call is never overwritten with a stale snapshot.
            let updated = {
                let mut inner = lock_inner(&self.inner);
                inner
                    .settings
                    .remembered_folders
                    .insert(category, base.to_string_lossy().into_owned());
                inner.settings.normalize();
                let snapshot = inner.settings.clone();
                self.db.save_settings(&snapshot)?;
                snapshot
            };
            self.bus.emit(EVENT_SETTINGS_UPDATED, updated);
        }

        let pending_name = pending
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_filename)
            .filter(|s| !s.trim().is_empty());
        let name_for_folder = pending_name
            .clone()
            .unwrap_or_else(|| filename_from_url(&pending.url));
        let effective_dir = if request.own_folder {
            let stem = crate::filename::split_name_ext(&name_for_folder).0;
            let folder_name = crate::filename::sanitize_folder_component(stem);
            let folder_name = if folder_name.is_empty() {
                "download".to_string()
            } else {
                folder_name
            };
            base.join(folder_name)
        } else {
            base
        };

        let add_request = AddDownloadsRequest {
            urls: vec![pending.url.clone()],
            category: Some(category),
            referrer: pending
                .referrer
                .clone()
                .or_else(|| pending.page_url.clone()),
            cookies: pending.cookies.clone(),
            user_agent: pending.user_agent.clone(),
            start: Some(request.start),
            source: Some(DownloadSource::Browser),
            filename: pending_name,
            save_dir: Some(effective_dir.to_string_lossy().into_owned()),
            note: non_empty(request.note.as_deref()),
        };
        let created = self.add_downloads(add_request)?;
        created
            .into_iter()
            .next()
            .ok_or_else(|| "A download for this URL already exists".to_string())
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
        // Blank saveDir / note values are ignored (treated as absent).
        let save_dir_override = non_empty(request.save_dir.as_deref());
        let note = non_empty(request.note.as_deref());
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
                // An explicit save folder is used verbatim (no category subfolder).
                let dir = save_dir_for(&settings, category, save_dir_override.as_deref());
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
                    save_dir_override: save_dir_override.clone(),
                    note: note.clone(),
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
            remove_file_with_retry(&path);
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
                remove_file_with_retry(&temp);
                if let Some(final_path) = extra {
                    remove_file_with_retry(&final_path);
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
            let (status, old_category, old_save, old_temp, was_alive, save_dir_override) = {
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
                    entry.rec.save_dir_override.clone(),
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
                // A per-download folder override keeps winning over the category folder.
                let desired_dir = save_dir_for(&settings, category, save_dir_override.as_deref());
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
                    let new_save = compute_save_path(
                        &settings,
                        category,
                        &filename,
                        save_dir_override.as_deref(),
                        &inner,
                        id,
                    );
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
            save_dir: None,
            note: None,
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
    // This must not give up early: removing the `.goliath.part` while a worker
    // still holds its handle fails on Windows and would leak the whole partial.
    for _ in 0..2400 {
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
    remove_file_with_retry(&temp_path);
    if let Some(path) = final_to_delete {
        remove_file_with_retry(&path);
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
        let file = match open_partial_resume(&temp_path, probe.total_size, &rec.filename) {
            Ok(f) => f,
            Err(failure) => return ExecOutcome::Failed(failure),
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
        // Paths are always recomputed from the current settings, so a retry
        // after a failure with 0 bytes downloaded lands in the (possibly new)
        // downloadDir / category folder.
        let (temp_path, attach, stale_temp) = {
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
                (PathBuf::new(), false, None)
            } else {
                let previous_temp = inner
                    .downloads
                    .get(id)
                    .map(|e| e.rec.temp_path.clone())
                    .unwrap_or_default();
                // Keep an explicit per-download folder override across fresh
                // starts and 0-byte retries; otherwise use the category folder.
                let save_path = compute_save_path(
                    &settings,
                    new_category,
                    &new_filename,
                    rec.save_dir_override.as_deref(),
                    &inner,
                    id,
                );
                let temp_path = temp_path_for(&save_path);
                let stale_temp = if previous_temp.is_empty()
                    || Path::new(&previous_temp) == temp_path.as_path()
                {
                    None
                } else {
                    Some(PathBuf::from(previous_temp))
                };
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
                (temp_path, true, stale_temp)
            }
        };
        if !attach {
            return ExecOutcome::Cancelled;
        }

        // Create the partial file outside the lock. The free-space preflight
        // runs first and never creates or truncates the partial when it fails.
        let file = match create_partial_file(
            &temp_path,
            if range_mode { Some(probe.total_size) } else { None },
            &new_filename,
        ) {
            Ok(f) => f,
            Err(failure) => return ExecOutcome::Failed(failure),
        };
        // If the fresh start moved to another folder (e.g. the download folder
        // changed before a retry), drop the stale partial from the old location
        // once the new partial exists.
        if let Some(old_temp) = stale_temp {
            let _ = std::fs::remove_file(old_temp);
        }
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

    let outcome = match engine_outcome {
        EngineOutcome::Cancelled => ExecOutcome::Cancelled,
        EngineOutcome::Failed(failure) => ExecOutcome::Failed(failure),
        EngineOutcome::Completed => finalize_completed(&mgr, id, run_id, plan).await,
    };
    // Storage-full failures reported by the engine or finalize step ("disk"
    // with ENOSPC wording) become the dedicated `insufficient_space` code with
    // a clearer, contextual message. Other disk errors stay `"disk"`.
    match outcome {
        ExecOutcome::Failed(failure) if failure.code == "disk" => {
            ExecOutcome::Failed(reclassify_disk_failure(&mgr, id, failure))
        }
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Disk-space preflight helpers
// ---------------------------------------------------------------------------

const BYTE_UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];

/// Format a byte count the same way as the frontend `formatBytes` helper:
/// 1024-based units with adaptive decimals (`50.9 GB`, `816 MB`, `1.5 KB`, `0 B`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < BYTE_UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = if unit == 0 || value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    let formatted = format!("{value:.digits$}");
    let trimmed = if formatted.contains('.') {
        formatted
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    } else {
        formatted
    };
    format!("{trimmed} {}", BYTE_UNITS[unit])
}

/// Canonical insufficient-space detail sentence.
fn standard_space_message(
    needed: u64,
    available: u64,
    filename: &str,
    folder: &str,
    root: &str,
) -> String {
    format!(
        "Not enough free space to save \"{filename}\" (needs {}, but only {} is free on {root}). Folder: {folder}. Change the download folder in Settings or free up space, then retry.",
        format_bytes(needed),
        format_bytes(available)
    )
}

/// Free-space preflight decision helper: returns the human-readable detail when
/// `needed` bytes do not fit into `available` bytes, or `None` when the write
/// can proceed. All inputs are injected so it is unit-testable without filling
/// a disk.
pub fn check_space_needed(
    needed: u64,
    available: u64,
    filename: &str,
    folder: &str,
    root: &str,
) -> Option<String> {
    if needed <= available {
        None
    } else {
        Some(standard_space_message(needed, available, filename, folder, root))
    }
}

fn root_label_for(path: &Path) -> Option<String> {
    use std::path::{Component, Prefix};
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                return Some(match prefix.kind() {
                    Prefix::Disk(b) | Prefix::VerbatimDisk(b) => {
                        format!("{}:", (b as char).to_ascii_uppercase())
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(
                        "\\\\{}\\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ),
                    _ => prefix.as_os_str().to_string_lossy().into_owned(),
                });
            }
            Component::RootDir => {
                return Some(if cfg!(windows) {
                    "\\".to_string()
                } else {
                    "/".to_string()
                });
            }
            _ => {}
        }
    }
    None
}

/// Best-effort drive/root label for a path (`C:` on Windows, `/` on Unix,
/// `\\server\share` for UNC paths). Falls back to the current directory's root
/// or `"this drive"`.
pub fn drive_root_label(path: &Path) -> String {
    if let Some(label) = root_label_for(path) {
        return label;
    }
    if let Ok(absolute) = std::path::absolute(path) {
        if let Some(label) = root_label_for(&absolute) {
            return label;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(label) = root_label_for(&cwd) {
            return label;
        }
    }
    "this drive".to_string()
}

/// `true` when an I/O error means the volume ran out of space (Windows raw OS
/// errors 112 / 39, Unix `ENOSPC` 28, `ErrorKind::StorageFull`, or equivalent
/// wording).
pub fn is_storage_full_error(err: &std::io::Error) -> bool {
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(112) | Some(39)) {
        return true;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(28) {
        return true;
    }
    if format!("{:?}", err.kind()) == "StorageFull" {
        return true;
    }
    is_out_of_space_message(&err.to_string())
}

/// `true` when a free-form error message indicates an out-of-space condition.
pub fn is_out_of_space_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "not enough space",
        "os error 112",
        "os error 28",
        "storage full",
        "no space left",
        "disk full",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn parent_or_dot(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn free_space_note(folder: &Path) -> String {
    match fs2::available_space(folder) {
        Ok(available) => format!(
            " Free space available on {} is {}.",
            drive_root_label(folder),
            format_bytes(available)
        ),
        Err(_) => String::new(),
    }
}

/// Mark an open file as sparse so `set_len(total)` records the logical size
/// immediately without reserving clusters for bytes that have not arrived yet.
/// Disk usage then grows with actual downloaded data instead of jumping to the
/// full file size at the start, and deleting the partial frees exactly what was
/// written. Best-effort: failures fall back to regular preallocation.
#[cfg(windows)]
pub(crate) fn mark_file_sparse(file: &File) -> std::io::Result<()> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            h_device: *mut c_void,
            dw_io_control_code: u32,
            lp_in_buffer: *const c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
    }
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle() as *mut c_void,
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
pub(crate) fn mark_file_sparse(_file: &File) -> std::io::Result<()> {
    Ok(())
}

/// Bytes actually allocated to `path` on disk. Unlike `metadata().len()` this
/// is the cluster usage of a sparse/compressed file, which is what truncating
/// or deleting the partial actually frees.
#[cfg(windows)]
pub(crate) fn allocated_file_size(path: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCompressedFileSizeW(
            lp_file_name: *const u16,
            lp_file_size_high: *mut u32,
        ) -> u32;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut high = 0u32;
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
    if low != u32::MAX || std::io::Error::last_os_error().raw_os_error() == Some(0) {
        ((high as u64) << 32) | (low as u64)
    } else {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }
}

#[cfg(unix)]
pub(crate) fn allocated_file_size(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .map(|m| m.blocks().saturating_mul(512))
        .unwrap_or(0)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn allocated_file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Delete a file with a few short retries. After a runner stops, Windows can
/// briefly keep the handle alive for a few milliseconds; without retries the
/// huge preallocated partial would be left behind until the next restart.
fn remove_file_with_retry(path: &Path) {
    for attempt in 0..25 {
        match std::fs::remove_file(path) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) if attempt < 24 => std::thread::sleep(std::time::Duration::from_millis(80)),
            Err(_) => return,
        }
    }
}

/// Remove `.goliath.part` files in the configured download folders that no
/// active/paused/failed/cancelled row references. This is a safety net for
/// partials orphaned by older versions or a crash during Remove.
fn cleanup_orphan_partials(downloads: &HashMap<String, DownloadEntry>, settings: &Settings) {
    let referenced: HashSet<String> = downloads
        .values()
        .filter(|e| e.rec.status != DownloadStatus::Cancelled)
        .map(|e| path_key(&e.rec.temp_path))
        .collect();
    let base = PathBuf::from(&settings.download_dir);
    let mut dirs: Vec<PathBuf> = Vec::new();
    if settings.organize_by_category {
        for folder in settings.category_folders.values() {
            let folder = folder.trim();
            if !folder.is_empty() {
                dirs.push(base.join(folder));
            }
        }
    }
    dirs.push(base);
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_partial = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(PART_SUFFIX))
                .unwrap_or(false);
            if is_partial && !referenced.contains(&path_key(&path.to_string_lossy())) {
                remove_file_with_retry(&path);
            }
        }
    }
}

fn insufficient_space_failure(
    needed: u64,
    available: Option<u64>,
    filename: &str,
    folder: &str,
    root: &str,
) -> RunFailure {
    if needed == 0 {
        return RunFailure::new(
            "insufficient_space",
            format!(
                "Not enough free space to start saving \"{filename}\". Folder: {folder}. Change the download folder in Settings or free up space, then retry."
            ),
        );
    }
    let message = match available {
        Some(available) if needed > available => {
            standard_space_message(needed, available, filename, folder, root)
        }
        Some(available) => format!(
            "Not enough free space to save \"{filename}\" (needs {}, but only {} is reported free on {root} and the disk rejected the write). Folder: {folder}. Change the download folder in Settings or free up space, then retry.",
            format_bytes(needed),
            format_bytes(available)
        ),
        None => format!(
            "Not enough free space to save \"{filename}\" (needs {}). Folder: {folder}. Change the download folder in Settings or free up space, then retry.",
            format_bytes(needed)
        ),
    };
    RunFailure::new("insufficient_space", message)
}

/// Open an existing partial file for resuming. If the file has to grow, verify
/// that the additional bytes fit on the volume before touching it.
pub(crate) fn open_partial_resume(
    path: &Path,
    total_size: u64,
    display_filename: &str,
) -> Result<File, RunFailure> {
    let folder = parent_or_dot(path);
    let folder_display = folder.display().to_string();
    let root = drive_root_label(folder);
    let open_err = |e: std::io::Error| {
        RunFailure::new(
            "disk",
            format!(
                "Failed to open the partial file \"{}\": {e}.{}",
                path.display(),
                free_space_note(folder)
            ),
        )
    };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(false)
        .open(path)
        .map_err(open_err)?;
    let len = file.metadata().map_err(open_err)?.len();
    // Keep the partial sparse so any growth does not reserve unwritten space.
    let _ = mark_file_sparse(&file);
    if len != total_size {
        if len < total_size {
            let additional = total_size - len;
            match fs2::available_space(folder) {
                Ok(available) if additional > available => {
                    // Leave the existing partial file untouched.
                    return Err(RunFailure::new(
                        "insufficient_space",
                        standard_space_message(
                            additional,
                            available,
                            display_filename,
                            &folder_display,
                            &root,
                        ),
                    ));
                }
                Ok(_) => {}
                Err(e) => {
                    return Err(RunFailure::new(
                        "disk",
                        format!(
                            "Could not check free disk space for \"{folder_display}\": {e}"
                        ),
                    ));
                }
            }
        }
        if let Err(e) = file.set_len(total_size) {
            if is_storage_full_error(&e) {
                let available = fs2::available_space(folder).ok();
                return Err(insufficient_space_failure(
                    total_size.saturating_sub(len),
                    available,
                    display_filename,
                    &folder_display,
                    &root,
                ));
            }
            return Err(RunFailure::new(
                "disk",
                format!(
                    "Failed to resize the partial file \"{}\": {e}.{}",
                    path.display(),
                    free_space_note(folder)
                ),
            ));
        }
    }
    Ok(file)
}

/// Create (or reuse/truncate) the `.goliath.part` file for a fresh download.
/// When preallocating, check free space first; a failed preflight never
/// creates or truncates the partial file.
pub(crate) fn create_partial_file(
    path: &Path,
    preallocate: Option<u64>,
    display_filename: &str,
) -> Result<File, RunFailure> {
    let folder = parent_or_dot(path);
    let folder_display = folder.display().to_string();
    if let Err(e) = std::fs::create_dir_all(folder) {
        return Err(RunFailure::new(
            "disk",
            format!(
                "Failed to create the download folder \"{folder_display}\": {e}.{}",
                free_space_note(folder)
            ),
        ));
    }
    let root = drive_root_label(folder);
    if let Some(total) = preallocate {
        // The existing partial (if any) is truncated and reused, so its current
        // length counts as reclaimable space. Check before touching the file.
        // Count only clusters actually allocated to an existing partial (sparse
        // files have a huge logical length but only hold what was downloaded).
        let existing_alloc = allocated_file_size(path);
        let available = match fs2::available_space(folder) {
            Ok(available) => available.saturating_add(existing_alloc),
            Err(e) => {
                return Err(RunFailure::new(
                    "disk",
                    format!("Could not check free disk space for \"{folder_display}\": {e}"),
                ));
            }
        };
        if let Some(message) =
            check_space_needed(total, available, display_filename, &folder_display, &root)
        {
            return Err(RunFailure::new("insufficient_space", message));
        }
    }
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
    {
        Ok(file) => file,
        Err(e) => {
            if is_storage_full_error(&e) {
                let available = fs2::available_space(folder).ok();
                return Err(insufficient_space_failure(
                    preallocate.unwrap_or(0),
                    available,
                    display_filename,
                    &folder_display,
                    &root,
                ));
            }
            return Err(RunFailure::new(
                "disk",
                format!(
                    "Failed to create the partial file \"{}\": {e}.{}",
                    path.display(),
                    free_space_note(folder)
                ),
            ));
        }
    };
    // Sparse preallocation: set the logical length to the full size for
    // positioned writes/resume, but let clusters be allocated only as data
    // actually arrives. This avoids filling the drive up front (and the heavy
    // disk churn that causes) and makes deleting the partial free real usage.
    let _ = mark_file_sparse(&file);
    if let Some(total) = preallocate {
        if let Err(e) = file.set_len(total) {
            if is_storage_full_error(&e) {
                let available = fs2::available_space(folder).ok();
                return Err(insufficient_space_failure(
                    total,
                    available,
                    display_filename,
                    &folder_display,
                    &root,
                ));
            }
            return Err(RunFailure::new(
                "disk",
                format!(
                    "Failed to preallocate space for the partial file \"{}\": {e}.{}",
                    path.display(),
                    free_space_note(folder)
                ),
            ));
        }
    }
    Ok(file)
}

/// Re-classify an engine/finalize `"disk"` failure whose message indicates a
/// full volume (ENOSPC) as `"insufficient_space"` with a clearer, contextual
/// message. Generic disk failures are returned unchanged.
pub(crate) fn reclassify_disk_failure(
    mgr: &Arc<DownloadManager>,
    id: &str,
    failure: RunFailure,
) -> RunFailure {
    if failure.code != "disk" || !is_out_of_space_message(&failure.message) {
        return failure;
    }
    let info = {
        let inner = lock_inner(&mgr.inner);
        inner
            .downloads
            .get(id)
            .filter(|e| !e.removing)
            .map(|e| {
                let temp = PathBuf::from(&e.rec.temp_path);
                let downloaded = e
                    .live
                    .as_ref()
                    .map(|l| l.total_written())
                    .unwrap_or(e.rec.downloaded);
                (e.rec.filename.clone(), temp, e.rec.total_size, downloaded)
            })
    };
    let Some((filename, temp_path, total_size, downloaded)) = info else {
        return RunFailure::new(
            "insufficient_space",
            format!(
                "Not enough free space to finish the download. Free up disk space or change the download folder in Settings, then retry. (Disk reported: {})",
                failure.message
            ),
        );
    };
    let folder = parent_or_dot(&temp_path).to_path_buf();
    let folder_display = folder.display().to_string();
    let root = drive_root_label(&folder);
    let available = fs2::available_space(&folder).ok();
    if total_size > 0 {
        let remaining = total_size.saturating_sub(downloaded);
        if let Some(available) = available {
            if remaining > 0 && remaining > available {
                return RunFailure::new(
                    "insufficient_space",
                    standard_space_message(
                        remaining,
                        available,
                        &filename,
                        &folder_display,
                        &root,
                    ),
                );
            }
            return RunFailure::new(
                "insufficient_space",
                format!(
                    "Not enough free space to save \"{filename}\" (needs {} more; {} reported free on {root}). Folder: {folder_display}. Change the download folder in Settings or free up space, then retry.",
                    format_bytes(remaining),
                    format_bytes(available)
                ),
            );
        }
        return RunFailure::new(
            "insufficient_space",
            format!(
                "Not enough free space to save \"{filename}\" (needs {} more). Folder: {folder_display}. Change the download folder in Settings or free up space, then retry. (Disk reported: {})",
                format_bytes(remaining),
                failure.message
            ),
        );
    }
    RunFailure::new(
        "insufficient_space",
        format!(
            "Not enough free space to save \"{filename}\". Folder: {folder_display}. Change the download folder in Settings or free up space, then retry. (Disk reported: {})",
            failure.message
        ),
    )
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

    let (source_temp, filename, category, mut save_path, save_dir_override) = {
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
            entry.rec.save_dir_override.clone(),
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
            save_path = compute_save_path(
                &inner.settings,
                category,
                &filename,
                save_dir_override.as_deref(),
                &inner,
                id,
            );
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
            // The runner is exiting after a Remove. Every worker has joined and
            // `execute_download` dropped its file handles, so delete the partial
            // here as well as in the cleanup task (idempotent, both retry).
            delete_temp = Some(PathBuf::from(&entry.rec.temp_path));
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
            remove_file_with_retry(&path);
        }
        return;
    }
    if let Some(path) = delete_temp {
        remove_file_with_retry(&path);
    }
    if do_emit {
        mgr.emit_downloads();
    }
    mgr.schedule();
}


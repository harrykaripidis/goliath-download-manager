//! Data model shared between the Tauri boundary, the database and the engine.
//!
//! Every struct that crosses the Tauri boundary is serialized as camelCase.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::filename::sanitize_folder_component;

pub const APP_NAME: &str = "Goliath Download Manager";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/harrykaripidis/goliath-download-manager";
pub const DEFAULT_UPDATE_MANIFEST_URL: &str =
    "https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json";
pub const DATA_DIR_NAME: &str = "GoliathDownloadManager";
pub const BRIDGE_FILE_NAME: &str = "bridge.json";
pub const NATIVE_HOST_NAME: &str = "com.goliath.download_manager";
pub const CHROME_EXTENSION_ID: &str = "joeegnkoklflfgmgdmjbedpndolidlob";
pub const FIREFOX_EXTENSION_ID: &str = "goliath@goliath-download-manager.app";
pub const PORTABLE_FLAG_FILE: &str = "portable.flag";
pub const DEFAULT_USER_AGENT: &str = "Goliath/1.0";
pub const MIN_SEGMENT_FLOOR_BYTES: u64 = 256 * 1024;

/// Convert a speed limit expressed in "kbps" (as used by `globalSpeedLimitKbps`
/// and `speedLimitKbps`) to bytes per second: `kbps * 1024 / 8`. 0 means unlimited.
pub fn kbps_to_bytes_per_sec(kbps: u64) -> u64 {
    kbps.saturating_mul(1024 / 8)
}

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Compressed,
    Programs,
    Documents,
    Videos,
    Audio,
    Images,
    Other,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Compressed,
        Category::Programs,
        Category::Documents,
        Category::Videos,
        Category::Audio,
        Category::Images,
        Category::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Compressed => "compressed",
            Category::Programs => "programs",
            Category::Documents => "documents",
            Category::Videos => "videos",
            Category::Audio => "audio",
            Category::Images => "images",
            Category::Other => "other",
        }
    }

    pub fn default_folder(self) -> &'static str {
        match self {
            Category::Compressed => "Compressed",
            Category::Programs => "Programs",
            Category::Documents => "Documents",
            Category::Videos => "Videos",
            Category::Audio => "Audio",
            Category::Images => "Images",
            Category::Other => "Other",
        }
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Category {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compressed" => Ok(Category::Compressed),
            "programs" => Ok(Category::Programs),
            "documents" => Ok(Category::Documents),
            "videos" => Ok(Category::Videos),
            "audio" => Ok(Category::Audio),
            "images" => Ok(Category::Images),
            "other" => Ok(Category::Other),
            other => Err(format!("Unknown category: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadStatus {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadStatus::Queued => "queued",
            DownloadStatus::Downloading => "downloading",
            DownloadStatus::Paused => "paused",
            DownloadStatus::Completed => "completed",
            DownloadStatus::Failed => "failed",
            DownloadStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(DownloadStatus::Queued),
            "downloading" => Some(DownloadStatus::Downloading),
            "paused" => Some(DownloadStatus::Paused),
            "completed" => Some(DownloadStatus::Completed),
            "failed" => Some(DownloadStatus::Failed),
            "cancelled" => Some(DownloadStatus::Cancelled),
            _ => None,
        }
    }

    /// Statuses that count as an in-progress download for duplicate detection
    /// and queue-slot accounting.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            DownloadStatus::Queued | DownloadStatus::Downloading | DownloadStatus::Paused
        )
    }
}

impl fmt::Display for DownloadStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DownloadSource {
    #[default]
    Manual,
    Clipboard,
    Browser,
    Extension,
    Import,
}

impl DownloadSource {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadSource::Manual => "manual",
            DownloadSource::Clipboard => "clipboard",
            DownloadSource::Browser => "browser",
            DownloadSource::Extension => "extension",
            DownloadSource::Import => "import",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "manual" => Some(DownloadSource::Manual),
            "clipboard" => Some(DownloadSource::Clipboard),
            "browser" => Some(DownloadSource::Browser),
            "extension" => Some(DownloadSource::Extension),
            "import" => Some(DownloadSource::Import),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GrabbedSource {
    Clipboard,
    Browser,
    ContextMenu,
    #[default]
    Manual,
}

impl GrabbedSource {
    pub fn as_str(self) -> &'static str {
        match self {
            GrabbedSource::Clipboard => "clipboard",
            GrabbedSource::Browser => "browser",
            GrabbedSource::ContextMenu => "context-menu",
            GrabbedSource::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "clipboard" => Some(GrabbedSource::Clipboard),
            "browser" => Some(GrabbedSource::Browser),
            "context-menu" => Some(GrabbedSource::ContextMenu),
            "manual" => Some(GrabbedSource::Manual),
            _ => None,
        }
    }

    pub fn to_download_source(self) -> DownloadSource {
        match self {
            GrabbedSource::Clipboard => DownloadSource::Clipboard,
            GrabbedSource::Browser | GrabbedSource::ContextMenu => DownloadSource::Extension,
            GrabbedSource::Manual => DownloadSource::Manual,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    El,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    /// Legacy 1.2.0 value, migrated to `Light` + `minimalistic = true` by
    /// `Settings::normalize` when old settings are loaded.
    Minimalistic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AccentColor {
    #[default]
    Blue,
    Cyan,
    Violet,
    Emerald,
    Amber,
    Rose,
    Monochrome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Installer,
    Portable,
}

impl AssetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AssetKind::Installer => "installer",
            AssetKind::Portable => "portable",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            AssetKind::Installer => "exe",
            AssetKind::Portable => "zip",
        }
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub pattern: String,
    pub category: Category,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

pub fn default_category_folders() -> BTreeMap<Category, String> {
    Category::ALL
        .iter()
        .map(|c| (*c, c.default_folder().to_string()))
        .collect()
}

pub fn default_download_dir() -> String {
    if let Some(dir) = dirs::download_dir() {
        return dir.to_string_lossy().into_owned();
    }
    if let Some(home) = dirs::home_dir() {
        return home.join("Downloads").to_string_lossy().into_owned();
    }
    ".".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    /// Flat, quieter style layered on top of either dark or light theme.
    pub minimalistic: bool,
    pub accent_color: AccentColor,
    pub download_dir: String,
    pub organize_by_category: bool,
    pub category_folders: BTreeMap<Category, String>,
    /// Per-category folders remembered from the download confirmation dialog.
    /// When a category has a non-empty entry it takes precedence over
    /// `downloadDir` / `categoryFolders` (see `download_dir_for`).
    pub remembered_folders: BTreeMap<Category, String>,
    pub max_concurrent_downloads: u32,
    pub connections_per_download: u32,
    pub min_segment_size_mb: f64,
    pub global_speed_limit_kbps: u64,
    pub clipboard_monitor_enabled: bool,
    pub clipboard_auto_download: bool,
    pub browser_capture_enabled: bool,
    pub browser_capture_auto_start: bool,
    pub close_to_tray: bool,
    pub launch_at_startup: bool,
    pub start_minimized: bool,
    pub auto_resume_on_startup: bool,
    pub auto_check_updates: bool,
    pub update_manifest_url: String,
    pub custom_rules: Vec<CategoryRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: Language::En,
            theme: Theme::Dark,
            minimalistic: false,
            accent_color: AccentColor::Blue,
            download_dir: default_download_dir(),
            organize_by_category: true,
            category_folders: default_category_folders(),
            remembered_folders: BTreeMap::new(),
            max_concurrent_downloads: 3,
            connections_per_download: 8,
            min_segment_size_mb: 1.0,
            global_speed_limit_kbps: 0,
            clipboard_monitor_enabled: true,
            clipboard_auto_download: false,
            browser_capture_enabled: true,
            browser_capture_auto_start: true,
            close_to_tray: true,
            launch_at_startup: false,
            start_minimized: false,
            auto_resume_on_startup: true,
            auto_check_updates: true,
            update_manifest_url: DEFAULT_UPDATE_MANIFEST_URL.to_string(),
            custom_rules: Vec::new(),
        }
    }
}

/// Partial settings update; omitted fields keep their current values.
/// `custom_rules` and `category_folders`, when present, replace the whole value.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsPatch {
    pub language: Option<Language>,
    pub theme: Option<Theme>,
    pub minimalistic: Option<bool>,
    pub accent_color: Option<AccentColor>,
    pub download_dir: Option<String>,
    pub organize_by_category: Option<bool>,
    pub category_folders: Option<BTreeMap<Category, String>>,
    /// Merged into the current map: non-empty values set/update a category's
    /// remembered folder, blank values remove it.
    pub remembered_folders: Option<BTreeMap<Category, String>>,
    pub max_concurrent_downloads: Option<u32>,
    pub connections_per_download: Option<u32>,
    pub min_segment_size_mb: Option<f64>,
    pub global_speed_limit_kbps: Option<u64>,
    pub clipboard_monitor_enabled: Option<bool>,
    pub clipboard_auto_download: Option<bool>,
    pub browser_capture_enabled: Option<bool>,
    pub browser_capture_auto_start: Option<bool>,
    pub close_to_tray: Option<bool>,
    pub launch_at_startup: Option<bool>,
    pub start_minimized: Option<bool>,
    pub auto_resume_on_startup: Option<bool>,
    pub auto_check_updates: Option<bool>,
    pub update_manifest_url: Option<String>,
    pub custom_rules: Option<Vec<CategoryRule>>,
}

pub const MAX_CONCURRENT_RANGE: (u32, u32) = (1, 8);
pub const CONNECTIONS_RANGE: (u32, u32) = (1, 32);
pub const MIN_SEGMENT_MB_RANGE: (f64, f64) = (0.25, 64.0);
pub const MAX_SPEED_LIMIT_KBPS: u64 = 10_000_000;

impl Settings {
    /// Apply a patch and normalize/validate the result.
    pub fn apply_patch(&mut self, patch: SettingsPatch) -> Result<(), String> {
        if let Some(v) = patch.language {
            self.language = v;
        }
        if let Some(v) = patch.theme {
            self.theme = v;
        }
        if let Some(v) = patch.minimalistic {
            self.minimalistic = v;
        }
        if let Some(v) = patch.accent_color {
            self.accent_color = v;
        }
        if let Some(v) = patch.download_dir {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                return Err("Download directory cannot be empty".to_string());
            }
            self.download_dir = trimmed.to_string();
        }
        if let Some(v) = patch.organize_by_category {
            self.organize_by_category = v;
        }
        if let Some(map) = patch.category_folders {
            self.category_folders = map;
        }
        if let Some(map) = patch.remembered_folders {
            for (category, dir) in map {
                let trimmed = dir.trim();
                if trimmed.is_empty() {
                    self.remembered_folders.remove(&category);
                } else {
                    self.remembered_folders
                        .insert(category, trimmed.to_string());
                }
            }
        }
        if let Some(v) = patch.max_concurrent_downloads {
            self.max_concurrent_downloads = v;
        }
        if let Some(v) = patch.connections_per_download {
            self.connections_per_download = v;
        }
        if let Some(v) = patch.min_segment_size_mb {
            self.min_segment_size_mb = v;
        }
        if let Some(v) = patch.global_speed_limit_kbps {
            self.global_speed_limit_kbps = v;
        }
        if let Some(v) = patch.clipboard_monitor_enabled {
            self.clipboard_monitor_enabled = v;
        }
        if let Some(v) = patch.clipboard_auto_download {
            self.clipboard_auto_download = v;
        }
        if let Some(v) = patch.browser_capture_enabled {
            self.browser_capture_enabled = v;
        }
        if let Some(v) = patch.browser_capture_auto_start {
            self.browser_capture_auto_start = v;
        }
        if let Some(v) = patch.close_to_tray {
            self.close_to_tray = v;
        }
        if let Some(v) = patch.launch_at_startup {
            self.launch_at_startup = v;
        }
        if let Some(v) = patch.start_minimized {
            self.start_minimized = v;
        }
        if let Some(v) = patch.auto_resume_on_startup {
            self.auto_resume_on_startup = v;
        }
        if let Some(v) = patch.auto_check_updates {
            self.auto_check_updates = v;
        }
        if let Some(v) = patch.update_manifest_url {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                match url::Url::parse(trimmed) {
                    Ok(u) if matches!(u.scheme(), "http" | "https") => {}
                    _ => return Err("Update manifest URL must be an http(s) URL".to_string()),
                }
            }
            self.update_manifest_url = trimmed.to_string();
        }
        if let Some(rules) = patch.custom_rules {
            self.custom_rules = rules;
        }
        self.normalize();
        Ok(())
    }

    /// Clamp numeric ranges and repair folder/rule values so the settings are
    /// always safe to use.
    pub fn normalize(&mut self) {
        // 1.2.0 stored Minimalistic as a third theme value. It is now an
        // independent style layered over Dark/Light; migrate old settings.
        if self.theme == Theme::Minimalistic {
            self.theme = Theme::Light;
            self.minimalistic = true;
        }
        self.max_concurrent_downloads = self
            .max_concurrent_downloads
            .clamp(MAX_CONCURRENT_RANGE.0, MAX_CONCURRENT_RANGE.1);
        self.connections_per_download = self
            .connections_per_download
            .clamp(CONNECTIONS_RANGE.0, CONNECTIONS_RANGE.1);
        if !self.min_segment_size_mb.is_finite() {
            self.min_segment_size_mb = 1.0;
        }
        self.min_segment_size_mb = self
            .min_segment_size_mb
            .clamp(MIN_SEGMENT_MB_RANGE.0, MIN_SEGMENT_MB_RANGE.1);
        self.global_speed_limit_kbps = self.global_speed_limit_kbps.min(MAX_SPEED_LIMIT_KBPS);

        let mut folders = BTreeMap::new();
        for cat in Category::ALL {
            let raw = self
                .category_folders
                .get(&cat)
                .cloned()
                .unwrap_or_else(|| cat.default_folder().to_string());
            let cleaned = sanitize_folder_component(&raw);
            let folder = if cleaned.is_empty() {
                cat.default_folder().to_string()
            } else {
                cleaned
            };
            folders.insert(cat, folder);
        }
        self.category_folders = folders;

        // Remembered folders: trim values and drop empty entries.
        let remembered = std::mem::take(&mut self.remembered_folders)
            .into_iter()
            .filter_map(|(category, dir)| {
                let trimmed = dir.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some((category, trimmed.to_string()))
                }
            })
            .collect();
        self.remembered_folders = remembered;

        let mut seen_ids = std::collections::HashSet::new();
        let mut rules = Vec::new();
        for mut rule in std::mem::take(&mut self.custom_rules) {
            rule.pattern = rule.pattern.trim().to_string();
            if rule.pattern.is_empty() {
                continue;
            }
            rule.id = rule.id.trim().to_string();
            if rule.id.is_empty() || !seen_ids.insert(rule.id.clone()) {
                rule.id = Uuid::new_v4().to_string();
                seen_ids.insert(rule.id.clone());
            }
            rules.push(rule);
        }
        self.custom_rules = rules;
    }

    /// Global speed limit in bytes per second (0 = unlimited).
    pub fn rate_bps(&self) -> u64 {
        kbps_to_bytes_per_sec(self.global_speed_limit_kbps)
    }

    pub fn effective_manifest_url(&self) -> String {
        let trimmed = self.update_manifest_url.trim();
        if trimmed.is_empty() {
            DEFAULT_UPDATE_MANIFEST_URL.to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn category_folder(&self, category: Category) -> String {
        self.category_folders
            .get(&category)
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| category.default_folder().to_string())
    }

    pub fn min_segment_bytes(&self) -> u64 {
        let bytes = (self.min_segment_size_mb * 1024.0 * 1024.0).round();
        if !bytes.is_finite() || bytes <= 0.0 {
            MIN_SEGMENT_FLOOR_BYTES
        } else {
            (bytes as u64).max(MIN_SEGMENT_FLOOR_BYTES)
        }
    }
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentInfo {
    pub index: usize,
    pub start: u64,
    pub end: u64,
    pub downloaded: u64,
    pub done: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    pub id: String,
    pub url: String,
    pub final_url: Option<String>,
    pub filename: String,
    pub category: Category,
    pub category_locked: bool,
    pub save_path: String,
    pub temp_path: String,
    pub status: DownloadStatus,
    pub total_size: u64,
    pub downloaded: u64,
    pub segments: Vec<SegmentInfo>,
    pub connections: u32,
    /// Per-download speed limit in KB/s (0 = unlimited). Independent from the
    /// global limit in `Settings`.
    pub speed_limit_kbps: u64,
    pub supports_ranges: bool,
    pub resumable: bool,
    pub mime_type: Option<String>,
    pub error: Option<String>,
    pub error_code: Option<String>,
    pub source: DownloadSource,
    pub referrer: Option<String>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub completed_at: Option<u64>,
    pub speed_bps: f64,
    pub peak_speed_bps: f64,
    pub avg_speed_bps: f64,
    pub eta_seconds: Option<f64>,
    pub progress: f64,
    /// Optional user note captured in the browser-download confirmation dialog.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddDownloadsRequest {
    pub urls: Vec<String>,
    pub category: Option<Category>,
    pub referrer: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub start: Option<bool>,
    pub source: Option<DownloadSource>,
    pub filename: Option<String>,
    /// Absolute folder override for this download (no category subfolder is
    /// appended). Blank values are ignored.
    pub save_dir: Option<String>,
    /// Optional user note stored with the download.
    pub note: Option<String>,
}

// ---------------------------------------------------------------------------
// Download confirmation (browser-initiated downloads)
// ---------------------------------------------------------------------------

/// Lightweight pending browser download shown in the confirmation dialog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingConfirmation {
    pub id: String,
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub host: Option<String>,
    pub created_at: u64,
}

/// Everything the confirmation dialog needs after probing the pending URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadConfirmationDetails {
    pub id: String,
    pub url: String,
    pub final_url: String,
    pub filename: String,
    pub mime_type: Option<String>,
    pub size: u64,
    pub host: Option<String>,
    pub resumable: bool,
    pub supports_ranges: bool,
    pub category: Category,
    pub save_dir: String,
    pub free_space_bytes: u64,
    pub source: String,
}

/// User's answer to the download confirmation dialog.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConfirmDownloadRequest {
    pub id: String,
    pub category: Category,
    pub save_dir: String,
    pub own_folder: bool,
    pub remember_folder: bool,
    pub note: Option<String>,
    pub start: bool,
}

impl Default for ConfirmDownloadRequest {
    fn default() -> Self {
        ConfirmDownloadRequest {
            id: String::new(),
            category: Category::Other,
            save_dir: String::new(),
            own_folder: false,
            remember_folder: false,
            note: None,
            start: true,
        }
    }
}

/// Default save folder for a category plus free space on its volume.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorySaveDir {
    pub save_dir: String,
    pub free_space_bytes: u64,
}

// ---------------------------------------------------------------------------
// Grabbed links
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrabbedLink {
    pub id: String,
    pub url: String,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub source: GrabbedSource,
    pub page_url: Option<String>,
    pub referrer: Option<String>,
    pub created_at: u64,
}

// ---------------------------------------------------------------------------
// App info / updates / integration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub default_download_dir: String,
    pub is_portable: bool,
    pub install_mode: String,
    pub update_manifest_url: String,
    pub repo_url: String,
    pub platform: String,
    pub arch: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub filename: String,
    pub asset_kind: AssetKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub latest_version: String,
    pub available: bool,
    pub update: Option<UpdateInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadedUpdate {
    pub path: String,
    pub version: String,
    pub sha256: String,
    pub filename: String,
    pub asset_kind: AssetKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: u64,
    pub speed_bps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserIntegration {
    pub browser: String,
    pub browser_found: bool,
    pub browser_path: Option<String>,
    pub extension_installed: bool,
    pub extension_path: String,
    pub native_manifest_path: String,
    pub native_manifest_registered: bool,
    pub pinned_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationStatus {
    pub installed: bool,
    pub host_name: String,
    pub native_host_path: String,
    pub native_host_exists: bool,
    pub chrome_extension_id: String,
    pub firefox_extension_id: String,
    pub chrome: BrowserIntegration,
    pub firefox: BrowserIntegration,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_serialize_as_camel_case_with_all_categories() {
        let value = serde_json::to_value(Settings::default()).unwrap();
        let obj = value.as_object().unwrap();
        for key in [
            "downloadDir",
            "organizeByCategory",
            "categoryFolders",
            "rememberedFolders",
            "maxConcurrentDownloads",
            "connectionsPerDownload",
            "minSegmentSizeMb",
            "globalSpeedLimitKbps",
            "clipboardMonitorEnabled",
            "clipboardAutoDownload",
            "browserCaptureEnabled",
            "browserCaptureAutoStart",
            "closeToTray",
            "launchAtStartup",
            "startMinimized",
            "autoResumeOnStartup",
            "autoCheckUpdates",
            "updateManifestUrl",
            "customRules",
            "language",
            "theme",
            "minimalistic",
            "accentColor",
        ] {
            assert!(obj.contains_key(key), "missing settings key {key}");
        }
        // No snake_case keys leak to the frontend.
        assert!(obj.keys().all(|k| !k.contains('_')));
        let folders = value["categoryFolders"].as_object().unwrap();
        assert_eq!(folders.len(), 7);
        assert_eq!(folders["compressed"], "Compressed");
        assert_eq!(folders["other"], "Other");
        assert_eq!(value["rememberedFolders"], serde_json::json!({}));
        assert_eq!(value["maxConcurrentDownloads"], 3);
        assert_eq!(value["connectionsPerDownload"], 8);
        assert_eq!(value["minSegmentSizeMb"], 1.0);
        assert_eq!(value["globalSpeedLimitKbps"], 0);
        assert_eq!(value["language"], "en");
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["minimalistic"], false);
        assert_eq!(value["accentColor"], "blue");
        assert_eq!(value["launchAtStartup"], false);
        assert_eq!(value["updateManifestUrl"], DEFAULT_UPDATE_MANIFEST_URL);
    }

    #[test]
    fn settings_patch_deserializes_camel_case_partial_payload() {
        let patch: SettingsPatch = serde_json::from_str(
            r#"{
                "maxConcurrentDownloads": 5,
                "downloadDir": "D:\\Downloads",
                "categoryFolders": {"compressed": "Zips"},
                "customRules": [{"id": "r1", "pattern": ".zip", "category": "compressed", "enabled": true}],
                "language": "el",
                "globalSpeedLimitKbps": 128,
                "organizeByCategory": false,
                "launchAtStartup": true,
                "accentColor": "emerald",
                "theme": "minimalistic"
            }"#,
        )
        .unwrap();
        assert_eq!(patch.max_concurrent_downloads, Some(5));
        assert_eq!(patch.download_dir.as_deref(), Some("D:\\Downloads"));
        assert_eq!(patch.theme, Some(Theme::Minimalistic));
        assert_eq!(patch.accent_color, Some(AccentColor::Emerald));
        assert_eq!(patch.language, Some(Language::El));
        assert_eq!(patch.global_speed_limit_kbps, Some(128));
        assert_eq!(patch.organize_by_category, Some(false));
        assert_eq!(patch.launch_at_startup, Some(true));
        assert!(patch.connections_per_download.is_none());
        let folders = patch.category_folders.clone().unwrap();
        assert_eq!(folders.get(&Category::Compressed).map(String::as_str), Some("Zips"));
        let rules = patch.custom_rules.clone().unwrap();
        assert_eq!(rules[0].category, Category::Compressed);

        let mut settings = Settings::default();
        settings.apply_patch(patch).unwrap();
        assert_eq!(settings.max_concurrent_downloads, 5);
        assert!(settings.launch_at_startup);
        // Legacy `theme: "minimalistic"` migrates to Light + minimalistic style.
        assert_eq!(settings.theme, Theme::Light);
        assert!(settings.minimalistic);
        assert_eq!(settings.accent_color, AccentColor::Emerald);
        // Replaced map is completed with defaults during normalization.
        assert_eq!(settings.category_folders.len(), 7);
        assert_eq!(settings.category_folders.get(&Category::Compressed).map(String::as_str), Some("Zips"));
        assert_eq!(settings.category_folders.get(&Category::Other).map(String::as_str), Some("Other"));
    }

    #[test]
    fn minimalistic_style_layers_over_dark_and_light() {
        let mut s = Settings::default();
        s.apply_patch(SettingsPatch {
            theme: Some(Theme::Dark),
            minimalistic: Some(true),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.theme, Theme::Dark);
        assert!(s.minimalistic);

        s.apply_patch(SettingsPatch {
            theme: Some(Theme::Light),
            minimalistic: Some(true),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert!(s.minimalistic);

        s.apply_patch(SettingsPatch {
            minimalistic: Some(false),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert!(!s.minimalistic);

        // Legacy 1.2.0 settings: theme "minimalistic" becomes Light + style on.
        let mut legacy: Settings =
            serde_json::from_str(r#"{"theme":"minimalistic","minimalistic":false}"#).unwrap();
        legacy.normalize();
        assert_eq!(legacy.theme, Theme::Light);
        assert!(legacy.minimalistic);
    }

    #[test]
    fn add_downloads_request_deserializes_with_defaults() {
        let req: AddDownloadsRequest = serde_json::from_str(
            r#"{"urls": ["https://example.com/a.zip"], "category": "videos", "start": false, "source": "browser", "userAgent": "UA"}"#,
        )
        .unwrap();
        assert_eq!(req.urls, vec!["https://example.com/a.zip".to_string()]);
        assert_eq!(req.category, Some(Category::Videos));
        assert_eq!(req.start, Some(false));
        assert_eq!(req.source, Some(DownloadSource::Browser));
        assert_eq!(req.user_agent.as_deref(), Some("UA"));
        assert!(req.filename.is_none());
        assert!(req.cookies.is_none());

        let minimal: AddDownloadsRequest = serde_json::from_str(r#"{"urls": []}"#).unwrap();
        assert!(minimal.start.is_none());
        assert!(minimal.category.is_none());
    }

    #[test]
    fn enum_string_values_match_contract() {
        for (status, expected) in [
            (DownloadStatus::Queued, "queued"),
            (DownloadStatus::Downloading, "downloading"),
            (DownloadStatus::Paused, "paused"),
            (DownloadStatus::Completed, "completed"),
            (DownloadStatus::Failed, "failed"),
            (DownloadStatus::Cancelled, "cancelled"),
        ] {
            assert_eq!(serde_json::to_string(&status).unwrap(), format!("\"{expected}\""));
            assert_eq!(DownloadStatus::parse(expected), Some(status));
        }
        for (source, expected) in [
            (DownloadSource::Manual, "manual"),
            (DownloadSource::Clipboard, "clipboard"),
            (DownloadSource::Browser, "browser"),
            (DownloadSource::Extension, "extension"),
            (DownloadSource::Import, "import"),
        ] {
            assert_eq!(serde_json::to_string(&source).unwrap(), format!("\"{expected}\""));
            assert_eq!(DownloadSource::parse(expected), Some(source));
        }
        for (grabbed, expected) in [
            (GrabbedSource::Clipboard, "clipboard"),
            (GrabbedSource::Browser, "browser"),
            (GrabbedSource::ContextMenu, "context-menu"),
            (GrabbedSource::Manual, "manual"),
        ] {
            assert_eq!(serde_json::to_string(&grabbed).unwrap(), format!("\"{expected}\""));
            assert_eq!(GrabbedSource::parse(expected), Some(grabbed));
        }
        for cat in Category::ALL {
            let json = serde_json::to_string(&cat).unwrap();
            assert_eq!(json, format!("\"{}\"", cat.as_str()));
            assert_eq!(json.trim_matches('"').parse::<Category>().unwrap(), cat);
        }
    }

    #[test]
    fn settings_defaults_match_spec() {
        let s = Settings::default();
        assert_eq!(s.language, Language::En);
        assert_eq!(s.theme, Theme::Dark);
        assert!(!s.minimalistic);
        assert_eq!(s.accent_color, AccentColor::Blue);
        assert!(s.organize_by_category);
        assert_eq!(s.max_concurrent_downloads, 3);
        assert_eq!(s.connections_per_download, 8);
        assert_eq!(s.min_segment_size_mb, 1.0);
        assert_eq!(s.global_speed_limit_kbps, 0);
        assert!(s.clipboard_monitor_enabled);
        assert!(!s.clipboard_auto_download);
        assert!(s.browser_capture_enabled);
        assert!(s.browser_capture_auto_start);
        assert!(s.close_to_tray);
        assert!(!s.launch_at_startup);
        assert!(!s.start_minimized);
        assert!(s.auto_resume_on_startup);
        assert!(s.auto_check_updates);
        assert_eq!(s.update_manifest_url, DEFAULT_UPDATE_MANIFEST_URL);
        assert!(s.custom_rules.is_empty());
        assert!(s.remembered_folders.is_empty());
        assert_eq!(s.rate_bps(), 0);
        assert!(!s.download_dir.is_empty());
    }

    #[test]
    fn kbps_conversion_matches_1024_over_8() {
        assert_eq!(kbps_to_bytes_per_sec(0), 0);
        assert_eq!(kbps_to_bytes_per_sec(8), 1024);
        assert_eq!(kbps_to_bytes_per_sec(1000), 128_000);
        assert_eq!(kbps_to_bytes_per_sec(250), 32_000);
        assert_eq!(kbps_to_bytes_per_sec(MAX_SPEED_LIMIT_KBPS), 1_280_000_000);
        // Saturates instead of overflowing for absurd values.
        assert_eq!(kbps_to_bytes_per_sec(u64::MAX), u64::MAX);
        // Global and per-download settings share the same conversion.
        let mut s = Settings::default();
        s.global_speed_limit_kbps = 512;
        assert_eq!(s.rate_bps(), kbps_to_bytes_per_sec(512));
    }

    #[test]
    fn remembered_folders_patch_merges_and_clears() {
        let mut s = Settings::default();
        // Patch merges: set a remembered folder for one category.
        s.apply_patch(SettingsPatch {
            remembered_folders: Some(BTreeMap::from([(
                Category::Videos,
                "  D:\\Media\\Movies  ".to_string(),
            )])),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            s.remembered_folders.get(&Category::Videos).map(String::as_str),
            Some("D:\\Media\\Movies")
        );
        // Adding another category keeps the first one.
        s.apply_patch(SettingsPatch {
            remembered_folders: Some(BTreeMap::from([(
                Category::Documents,
                "E:\\Docs".to_string(),
            )])),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.remembered_folders.len(), 2);
        assert_eq!(
            s.remembered_folders.get(&Category::Videos).map(String::as_str),
            Some("D:\\Media\\Movies")
        );
        // Blank value removes the remembered folder; empty map is a no-op.
        s.apply_patch(SettingsPatch {
            remembered_folders: Some(BTreeMap::from([(Category::Videos, "   ".to_string())])),
            ..Default::default()
        })
        .unwrap();
        assert!(s.remembered_folders.get(&Category::Videos).is_none());
        assert!(s.remembered_folders.contains_key(&Category::Documents));
        s.apply_patch(SettingsPatch {
            remembered_folders: Some(BTreeMap::new()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.remembered_folders.len(), 1);
        // Old stored settings JSON without rememberedFolders still deserialize.
        let legacy = serde_json::to_value(Settings::default()).unwrap();
        let mut legacy_obj = legacy.as_object().unwrap().clone();
        legacy_obj.remove("rememberedFolders");
        let parsed: Settings =
            serde_json::from_value(serde_json::Value::Object(legacy_obj)).unwrap();
        assert!(parsed.remembered_folders.is_empty());
    }

    #[test]
    fn confirmation_structs_deserialize_camel_case() {
        let req: ConfirmDownloadRequest = serde_json::from_str(
            r#"{"id":"p1","category":"videos","saveDir":"D:\\Media","ownFolder":true,"rememberFolder":true,"note":"  watch later ","start":false}"#,
        )
        .unwrap();
        assert_eq!(req.id, "p1");
        assert_eq!(req.category, Category::Videos);
        assert_eq!(req.save_dir, "D:\\Media");
        assert!(req.own_folder && req.remember_folder && !req.start);
        assert_eq!(req.note.as_deref(), Some("  watch later "));
        // Missing optional fields use safe defaults (start = true).
        let minimal: ConfirmDownloadRequest =
            serde_json::from_str(r#"{"id":"p2","category":"other","saveDir":""}"#).unwrap();
        assert!(minimal.start);
        assert!(!minimal.own_folder && !minimal.remember_folder);
        assert!(minimal.note.is_none());

        let pending = PendingConfirmation {
            id: "p1".into(),
            url: "https://example.com/a.zip".into(),
            filename: Some("a.zip".into()),
            mime_type: Some("application/zip".into()),
            size: Some(42),
            host: Some("example.com".into()),
            created_at: 123,
        };
        let value = serde_json::to_value(&pending).unwrap();
        assert_eq!(value["mimeType"], "application/zip");
        assert_eq!(value["createdAt"], 123);
        assert_eq!(value["host"], "example.com");

        let dir = CategorySaveDir {
            save_dir: "D:\\Media".into(),
            free_space_bytes: 99,
        };
        let value = serde_json::to_value(&dir).unwrap();
        assert_eq!(value["saveDir"], "D:\\Media");
        assert_eq!(value["freeSpaceBytes"], 99);

        let details = DownloadConfirmationDetails {
            id: "p1".into(),
            url: "https://example.com/a.zip".into(),
            final_url: "https://cdn.example.com/a.zip".into(),
            filename: "a.zip".into(),
            mime_type: None,
            size: 42,
            host: Some("example.com".into()),
            resumable: true,
            supports_ranges: true,
            category: Category::Compressed,
            save_dir: "C:\\Users\\me\\Downloads\\Compressed".into(),
            free_space_bytes: 1000,
            source: "browser".into(),
        };
        let value = serde_json::to_value(&details).unwrap();
        for key in [
            "finalUrl",
            "mimeType",
            "supportsRanges",
            "saveDir",
            "freeSpaceBytes",
            "source",
        ] {
            assert!(value.get(key).is_some(), "missing details key {key}");
        }
    }

    #[test]
    fn patch_semantics() {
        let mut s = Settings::default();
        s.apply_patch(SettingsPatch {
            theme: Some(Theme::Light),
            global_speed_limit_kbps: Some(2048),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert_eq!(s.rate_bps(), 2048 * 128);
        // Omitted fields keep their values.
        assert_eq!(s.language, Language::En);
        assert_eq!(s.max_concurrent_downloads, 3);
        // Invalid values.
        assert!(Settings::default().apply_patch(SettingsPatch { download_dir: Some("".into()), ..Default::default() }).is_err());
        assert!(Settings::default().apply_patch(SettingsPatch { update_manifest_url: Some("not a url".into()), ..Default::default() }).is_err());
        // Empty manifest URL is allowed and resolves to the default.
        let mut s2 = Settings::default();
        s2.apply_patch(SettingsPatch { update_manifest_url: Some("  ".into()), ..Default::default() }).unwrap();
        assert_eq!(s2.effective_manifest_url(), DEFAULT_UPDATE_MANIFEST_URL);
        // Custom manifest URL is kept.
        s2.apply_patch(SettingsPatch { update_manifest_url: Some("https://updates.example.com/latest.json".into()), ..Default::default() }).unwrap();
        assert_eq!(s2.effective_manifest_url(), "https://updates.example.com/latest.json");
    }
}

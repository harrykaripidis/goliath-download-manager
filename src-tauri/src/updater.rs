//! Built-in updater: manifest check, streaming download with SHA-256
//! verification, and a detached PowerShell helper that applies the update
//! after the app exits.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::manager::EventBus;
use crate::models::{
    AssetKind, DownloadedUpdate, UpdateCheck, UpdateInfo, UpdateProgress, APP_VERSION,
    DEFAULT_USER_AGENT, PORTABLE_FLAG_FILE,
};

pub const UPDATE_EVENT_PROGRESS: &str = "update://progress";
pub const UPDATE_EVENT_AVAILABLE: &str = "update://available";

const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_STALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Raw manifest schema (see SPEC §5.6).
#[derive(Debug, Clone, Deserialize)]
struct RawManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    assets: Option<RawAssets>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawAssets {
    #[serde(default)]
    installer: Option<RawAsset>,
    #[serde(default)]
    portable: Option<RawAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawAsset {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    filename: Option<String>,
}

/// Strip an optional leading `v` and parse a semantic version.
pub fn parse_version(input: &str) -> Result<Version, String> {
    let trimmed = input.trim();
    let trimmed = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(trimmed).map_err(|_| "update_manifest_invalid".to_string())
}

/// True when `latest` is strictly newer than `current` by semver precedence.
pub fn is_newer_version(current: &str, latest: &str) -> Result<bool, String> {
    let current_v = parse_version(current)?;
    let latest_v = parse_version(latest)?;
    Ok(latest_v > current_v)
}

fn normalize_sha256(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(s)
    } else {
        None
    }
}

fn validate_asset(
    asset: RawAsset,
    kind: AssetKind,
    version: &str,
    notes: String,
    pub_date: String,
) -> Result<UpdateInfo, String> {
    let invalid = || "update_manifest_invalid".to_string();
    let url_str = asset.url.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(invalid)?;
    let parsed = url::Url::parse(url_str).map_err(|_| invalid())?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(invalid());
    }
    let sha256 = normalize_sha256(asset.sha256.as_deref().unwrap_or("")).ok_or_else(invalid)?;
    let size = asset.size.filter(|s| *s > 0).ok_or_else(invalid)?;
    let filename = match asset.filename.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => crate::filename::sanitize_filename(name),
        None => {
            let from_url = crate::filename::url_basename(url_str)
                .map(|n| crate::filename::sanitize_filename(&n))
                .filter(|n| n != "download.bin");
            from_url.unwrap_or_else(|| {
                format!(
                    "GoliathDownloadManager-{version}-{}.{}",
                    kind.as_str(),
                    kind.extension()
                )
            })
        }
    };
    Ok(UpdateInfo {
        version: version.to_string(),
        notes,
        pub_date,
        url: url_str.to_string(),
        sha256,
        size,
        filename,
        asset_kind: kind,
    })
}

/// Parse an update manifest and compare it with the running version.
/// Selects the installer asset or the portable asset depending on `is_portable`.
pub fn parse_update_manifest(
    body: &str,
    current_version: &str,
    is_portable: bool,
) -> Result<UpdateCheck, String> {
    let invalid = || "update_manifest_invalid".to_string();
    let raw: RawManifest = serde_json::from_str(body).map_err(|_| invalid())?;
    let latest_version = raw
        .version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    if latest_version.is_empty() || Version::parse(&latest_version).is_err() {
        return Err(invalid());
    }
    let current_clean = current_version.trim().trim_start_matches(['v', 'V']).to_string();
    let current_ver = Version::parse(&current_clean).map_err(|_| invalid())?;
    let latest_ver = Version::parse(&latest_version).map_err(|_| invalid())?;
    let available = latest_ver > current_ver;
    if !available {
        return Ok(UpdateCheck {
            current_version: current_clean,
            latest_version,
            available: false,
            update: None,
        });
    }
    let assets = raw.assets.ok_or_else(invalid)?;
    let kind = if is_portable {
        AssetKind::Portable
    } else {
        AssetKind::Installer
    };
    let raw_asset = match kind {
        AssetKind::Installer => assets.installer,
        AssetKind::Portable => assets.portable,
    }
    .ok_or_else(invalid)?;
    let info = validate_asset(
        raw_asset,
        kind,
        &latest_version,
        raw.notes.unwrap_or_default(),
        raw.pub_date.unwrap_or_default(),
    )?;
    Ok(UpdateCheck {
        current_version: current_clean,
        latest_version,
        available: true,
        update: Some(info),
    })
}

/// Compute the lowercase hex SHA-256 of a byte slice.
pub fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Streaming SHA-256 of a file as lowercase hex.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read file: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Verify that a file's SHA-256 matches `expected_hex` (case-insensitive).
pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<bool, String> {
    let Some(expected) = normalize_sha256(expected_hex) else {
        return Ok(false);
    };
    let actual = sha256_file_hex(path)?;
    Ok(actual.eq_ignore_ascii_case(&expected))
}

/// Portable installs have a `portable.flag` next to the executable or live in
/// a path containing "portable".
pub fn detect_portable(exe_path: &Path) -> bool {
    if let Some(parent) = exe_path.parent() {
        if parent.join(PORTABLE_FLAG_FILE).is_file() {
            return true;
        }
    }
    exe_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("portable")
}

pub fn install_mode_str(is_portable: bool) -> &'static str {
    if is_portable {
        "portable"
    } else {
        "installer"
    }
}

fn sanitize_version_component(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "update".to_string()
    } else {
        cleaned
    }
}

/// PowerShell helper script. All values are passed as parameters via
/// `Command::args`, never interpolated into the script text.
pub const APPLY_SCRIPT: &str = r#"param(
    [Parameter(Mandatory = $true)][int]$WaitPid,
    [Parameter(Mandatory = $true)][ValidateSet('installer', 'portable')][string]$Kind,
    [Parameter(Mandatory = $true)][string]$UpdateFile,
    [Parameter(Mandatory = $true)][string]$AppExe,
    [Parameter(Mandatory = $true)][string]$AppDir,
    [Parameter(Mandatory = $true)][string]$InstalledExe,
    [Parameter(Mandatory = $true)][string]$LogFile
)
$ErrorActionPreference = 'Stop'
function Write-Log([string]$Message) {
    try {
        Add-Content -LiteralPath $LogFile -Value ("[{0}] {1}" -f (Get-Date -Format 'o'), $Message)
    } catch { }
}
try {
    Write-Log "update helper started (pid=$WaitPid, kind=$Kind)"
    try { Wait-Process -Id $WaitPid -Timeout 120 -ErrorAction SilentlyContinue } catch { }
    for ($i = 0; $i -lt 80; $i++) {
        $proc = Get-Process -Id $WaitPid -ErrorAction SilentlyContinue
        if (-not $proc) { break }
        Start-Sleep -Milliseconds 250
    }
    Start-Sleep -Milliseconds 700
    if ($Kind -eq 'installer') {
        Write-Log "running installer: $UpdateFile"
        $installer = Start-Process -FilePath $UpdateFile -ArgumentList '/S' -Wait -PassThru
        Write-Log "installer exit code: $($installer.ExitCode)"
        $target = $InstalledExe
        if (-not (Test-Path -LiteralPath $target)) { $target = $AppExe }
        if (Test-Path -LiteralPath $target) {
            Write-Log "relaunching $target"
            Start-Process -FilePath $target -WorkingDirectory (Split-Path -Parent $target)
        }
    }
    else {
        $staging = Join-Path $env:TEMP ("goliath-update-" + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Force -Path $staging | Out-Null
        Write-Log "expanding portable archive into $staging"
        # Use .NET ZipFile directly: Windows PowerShell 5.1's Expand-Archive
        # calls an ExtractToDirectory overload that does not exist on .NET
        # Framework, so it fails on every portable update.
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::ExtractToDirectory($UpdateFile, $staging)
        $found = Get-ChildItem -LiteralPath $staging -Filter 'goliath-download-manager.exe' -Recurse -File | Select-Object -First 1
        if (-not $found) { throw 'goliath-download-manager.exe was not found in the update archive' }
        $sourceDir = $found.Directory.FullName
        Write-Log "copying files from $sourceDir to $AppDir"
        Get-ChildItem -LiteralPath $sourceDir -Force | ForEach-Object {
            Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $AppDir $_.Name) -Recurse -Force
        }
        try { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue } catch { }
        Write-Log "relaunching $AppExe"
        Start-Process -FilePath $AppExe -WorkingDirectory $AppDir
    }
    Write-Log 'update helper finished'
}
catch {
    Write-Log ("update helper failed: " + $_.Exception.Message)
    # Never leave the user without their app: if the installer was cancelled or
    # failed, start the existing version again.
    try {
        if ($Kind -eq 'installer') {
            $target = $InstalledExe
            if (-not (Test-Path -LiteralPath $target)) { $target = $AppExe }
            if (Test-Path -LiteralPath $target) {
                Write-Log "relaunching existing $target after failure"
                Start-Process -FilePath $target -WorkingDirectory (Split-Path -Parent $target)
            }
        }
        elseif (Test-Path -LiteralPath $AppExe) {
            Write-Log "relaunching existing $AppExe after failure"
            Start-Process -FilePath $AppExe -WorkingDirectory $AppDir
        }
    }
    catch { }
}
"#;

pub struct Updater {
    data_dir: PathBuf,
    bus: EventBus,
    client: reqwest::Client,
    current_version: String,
    is_portable: bool,
    last_checked: Mutex<Option<UpdateInfo>>,
    downloaded: Mutex<Option<DownloadedUpdate>>,
    download_lock: tokio::sync::Mutex<()>,
}

impl Updater {
    pub fn new(data_dir: impl Into<PathBuf>, bus: EventBus, current_exe: &Path) -> Result<Arc<Self>, String> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .user_agent(DEFAULT_USER_AGENT)
            .build()
            .map_err(|e| format!("Failed to initialize update client: {e}"))?;
        Ok(Arc::new(Updater {
            data_dir: data_dir.into(),
            bus,
            client,
            current_version: APP_VERSION.to_string(),
            is_portable: detect_portable(current_exe),
            last_checked: Mutex::new(None),
            downloaded: Mutex::new(None),
            download_lock: tokio::sync::Mutex::new(()),
        }))
    }

    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    pub fn is_portable(&self) -> bool {
        self.is_portable
    }

    pub fn install_mode(&self) -> &'static str {
        install_mode_str(self.is_portable)
    }

    pub fn updates_dir(&self) -> PathBuf {
        self.data_dir.join("updates")
    }

    pub fn downloaded_update(&self) -> Option<DownloadedUpdate> {
        self.downloaded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Fetch the manifest and compare with the running version.
    pub async fn check(&self, manifest_url: &str) -> Result<UpdateCheck, String> {
        let url = manifest_url.trim();
        if url.is_empty() {
            return Err("update_check_failed: no manifest URL configured".to_string());
        }
        let parsed = url::Url::parse(url)
            .map_err(|_| "update_check_failed: invalid manifest URL".to_string())?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("update_check_failed: invalid manifest URL".to_string());
        }
        let resp = self
            .client
            .get(parsed)
            .header(reqwest::header::ACCEPT, "application/json")
            .timeout(MANIFEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("update_check_failed: {}", e.without_url()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!(
                "update_check_failed: server responded with HTTP {}",
                status.as_u16()
            ));
        }
        let body = resp
            .text()
            .await
            .map_err(|e| format!("update_check_failed: {}", e.without_url()))?;
        let check = parse_update_manifest(&body, &self.current_version, self.is_portable)?;
        *self.last_checked.lock().unwrap_or_else(|p| p.into_inner()) = check.update.clone();
        Ok(check)
    }

    /// Download the last checked update into `<data>/updates/update-<version>.<ext>`.
    pub async fn download(&self) -> Result<DownloadedUpdate, String> {
        let _guard = self.download_lock.lock().await;
        let update = self
            .last_checked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| "No update available. Check for updates first.".to_string())?;
        let updates_dir = self.updates_dir();
        tokio::fs::create_dir_all(&updates_dir)
            .await
            .map_err(|e| format!("update_download_failed: {e}"))?;
        let version_part = sanitize_version_component(&update.version);
        let dest = updates_dir.join(format!("update-{version_part}.{}", update.asset_kind.extension()));

        // Reuse a previously completed, verified download.
        if dest.is_file() && verify_sha256(&dest, &update.sha256).unwrap_or(false) {
            let done = DownloadedUpdate {
                path: dest.to_string_lossy().into_owned(),
                version: update.version.clone(),
                sha256: update.sha256.clone(),
                filename: update.filename.clone(),
                asset_kind: update.asset_kind,
            };
            *self.downloaded.lock().unwrap_or_else(|p| p.into_inner()) = Some(done.clone());
            return Ok(done);
        }

        let part = updates_dir.join(format!(
            "update-{version_part}.{}.part",
            update.asset_kind.extension()
        ));
        let result = self.stream_to_file(&update, &part).await;
        match result {
            Ok(digest) => {
                if dest.exists() {
                    let _ = tokio::fs::remove_file(&dest).await;
                }
                if let Err(e) = tokio::fs::rename(&part, &dest).await {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(format!("update_download_failed: {e}"));
                }
                let done = DownloadedUpdate {
                    path: dest.to_string_lossy().into_owned(),
                    version: update.version.clone(),
                    sha256: digest,
                    filename: update.filename.clone(),
                    asset_kind: update.asset_kind,
                };
                *self.downloaded.lock().unwrap_or_else(|p| p.into_inner()) = Some(done.clone());
                Ok(done)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part).await;
                Err(err)
            }
        }
    }

    async fn stream_to_file(&self, update: &UpdateInfo, part: &Path) -> Result<String, String> {
        let resp = self
            .client
            .get(&update.url)
            .send()
            .await
            .map_err(|e| format!("update_download_failed: {}", e.without_url()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!(
                "update_download_failed: server responded with HTTP {}",
                status.as_u16()
            ));
        }
        let total = resp.content_length().unwrap_or(update.size);
        let mut file = tokio::fs::File::create(part)
            .await
            .map_err(|e| format!("update_download_failed: {e}"))?;
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut stream = resp.bytes_stream();
        let started = Instant::now();
        let mut last_emit = started;
        let mut last_time = started;
        let mut last_bytes: u64 = 0;
        let mut speed_bps: f64 = 0.0;

        loop {
            let next = tokio::time::timeout(STREAM_STALL_TIMEOUT, stream.next()).await;
            let chunk = match next {
                Err(_) => return Err("update_download_failed: download stalled".to_string()),
                Ok(None) => break,
                Ok(Some(Err(e))) => {
                    return Err(format!("update_download_failed: {}", e.without_url()))
                }
                Ok(Some(Ok(bytes))) => bytes,
            };
            if chunk.is_empty() {
                continue;
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("update_download_failed: {e}"))?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            let now = Instant::now();
            if now.duration_since(last_emit) >= PROGRESS_INTERVAL {
                let dt = now.duration_since(last_time).as_secs_f64();
                if dt > 0.0 {
                    speed_bps = (downloaded.saturating_sub(last_bytes)) as f64 / dt;
                    last_time = now;
                    last_bytes = downloaded;
                }
                self.bus.emit(
                    UPDATE_EVENT_PROGRESS,
                    UpdateProgress {
                        downloaded,
                        total,
                        speed_bps,
                    },
                );
                last_emit = now;
            }
        }
        file.flush()
            .await
            .map_err(|e| format!("update_download_failed: {e}"))?;
        let _ = file.sync_all().await;
        drop(file);
        let elapsed = started.elapsed().as_secs_f64();
        if elapsed > 0.0 {
            speed_bps = downloaded as f64 / elapsed;
        }
        self.bus.emit(
            UPDATE_EVENT_PROGRESS,
            UpdateProgress {
                downloaded,
                total: total.max(downloaded),
                speed_bps,
            },
        );
        let digest = hex::encode(hasher.finalize());
        if !digest.eq_ignore_ascii_case(&update.sha256) {
            return Err("checksum_mismatch".to_string());
        }
        Ok(digest)
    }

    /// Write the helper script and spawn a detached PowerShell process that
    /// waits for this process to exit and then applies the update.
    pub fn apply(&self, current_exe: &Path) -> Result<(), String> {
        let downloaded = self
            .downloaded
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| "No downloaded update. Download an update first.".to_string())?;
        let update_path = PathBuf::from(&downloaded.path);
        if !update_path.is_file() {
            return Err("The downloaded update file no longer exists".to_string());
        }
        let updates_dir = self.updates_dir();
        std::fs::create_dir_all(&updates_dir)
            .map_err(|e| format!("Failed to prepare the updates folder: {e}"))?;
        let script_path = updates_dir.join(format!("apply-update-{}.ps1", std::process::id()));
        std::fs::write(&script_path, APPLY_SCRIPT)
            .map_err(|e| format!("Failed to write the update helper script: {e}"))?;
        let log_path = updates_dir.join("update.log");
        let app_dir = current_exe
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let installed_exe =
            PathBuf::from(r"C:\Program Files\Goliath Download Manager\goliath-download-manager.exe");

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use std::process::{Command, Stdio};
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            // NOTE: do NOT add DETACHED_PROCESS here. Combined with Stdio::null,
            // Windows PowerShell exits immediately without executing the script
            // when launched detached, so the update was downloaded but never
            // applied and the app just closed. CREATE_NO_WINDOW + its own process
            // group runs the helper hidden and survives the parent exiting.
            let mut cmd = Command::new("powershell.exe");
            cmd.arg("-NoProfile")
                .arg("-ExecutionPolicy")
                .arg("Bypass")
                .arg("-WindowStyle")
                .arg("Hidden")
                .arg("-File")
                .arg(&script_path)
                .arg("-WaitPid")
                .arg(std::process::id().to_string())
                .arg("-Kind")
                .arg(downloaded.asset_kind.as_str())
                .arg("-UpdateFile")
                .arg(&update_path)
                .arg("-AppExe")
                .arg(current_exe)
                .arg("-AppDir")
                .arg(&app_dir)
                .arg("-InstalledExe")
                .arg(&installed_exe)
                .arg("-LogFile")
                .arg(&log_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
            let child = cmd
                .spawn()
                .map_err(|e| format!("Failed to start the update helper: {e}"))?;
            drop(child);
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (
                &script_path,
                &log_path,
                &app_dir,
                &installed_exe,
                &update_path,
            );
            Err("Automatic updates are only supported on Windows".to_string())
        }
    }
}

/// Background startup check: wait, check the manifest when enabled, and emit
/// `update://available` when a newer version exists.
pub async fn startup_check(updater: Arc<Updater>, manifest_url: String, enabled: bool) {
    if !enabled {
        return;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    match updater.check(&manifest_url).await {
        Ok(check) => {
            if check.available {
                if let Some(info) = check.update {
                    updater.bus.emit(UPDATE_EVENT_AVAILABLE, info);
                }
            }
        }
        Err(e) => {
            eprintln!("[goliath] background update check failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn manifest_json(version: &str, installer: &str, portable: &str) -> String {
        format!(
            r#"{{
              "version": "{version}",
              "notes": "Bug fixes and improvements",
              "pub_date": "2026-12-31T12:00:00Z",
              "assets": {{
                "installer": {installer},
                "portable": {portable}
              }}
            }}"#
        )
    }

    fn valid_asset(url: &str, filename: &str) -> String {
        format!(
            r#"{{"url": "{url}", "sha256": "{SHA_ABC}", "size": 12345, "filename": "{filename}"}}"#
        )
    }

    #[test]
    fn sha256_helpers() {
        assert_eq!(sha256_bytes(b"abc"), SHA_ABC);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.bin");
        std::fs::write(&path, b"abc").unwrap();
        assert_eq!(sha256_file_hex(&path).unwrap(), SHA_ABC);
        assert!(verify_sha256(&path, SHA_ABC).unwrap());
        assert!(verify_sha256(&path, &SHA_ABC.to_ascii_uppercase()).unwrap());
        assert!(!verify_sha256(&path, &"0".repeat(64)).unwrap());
        assert!(!verify_sha256(&path, "not-a-hash").unwrap());
    }

    #[test]
    fn version_comparison() {
        assert!(is_newer_version("1.0.0", "1.0.1").unwrap());
        assert!(is_newer_version("1.0.0", "1.1.0").unwrap());
        assert!(is_newer_version("1.0.0", "2.0.0").unwrap());
        assert!(is_newer_version("v1.2.0", "1.10.0").unwrap());
        assert!(!is_newer_version("1.0.0", "1.0.0").unwrap());
        assert!(!is_newer_version("1.2.0", "1.1.9").unwrap());
        assert!(!is_newer_version("2.0.0", "1.9.9").unwrap());
        assert!(!is_newer_version("1.0.0", "v1.0.0").unwrap());
        assert!(!is_newer_version("1.0.0", "1.0.0-beta.1").unwrap());
        assert!(is_newer_version("1.0.0-beta.1", "1.0.0").unwrap());
        assert!(is_newer_version("1.0.0", "1.0.1-rc.1").unwrap());
        assert!(is_newer_version("1.0.0", "not-a-version").is_err());
        assert!(is_newer_version("bad", "1.0.0").is_err());
    }

    #[test]
    fn parses_installer_update() {
        let body = manifest_json(
            "1.2.0",
            &valid_asset(
                "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.2.0/GoliathDownloadManager-1.2.0-Setup-x64.exe",
                "GoliathDownloadManager-1.2.0-Setup-x64.exe",
            ),
            &valid_asset("https://example.com/portable.zip", "portable.zip"),
        );
        let check = parse_update_manifest(&body, "1.0.0", false).unwrap();
        assert!(check.available);
        assert_eq!(check.current_version, "1.0.0");
        assert_eq!(check.latest_version, "1.2.0");
        let info = check.update.unwrap();
        assert_eq!(info.asset_kind, AssetKind::Installer);
        assert_eq!(info.version, "1.2.0");
        assert_eq!(info.notes, "Bug fixes and improvements");
        assert_eq!(info.pub_date, "2026-12-31T12:00:00Z");
        assert_eq!(info.size, 12345);
        assert_eq!(info.sha256, SHA_ABC);
        assert_eq!(info.filename, "GoliathDownloadManager-1.2.0-Setup-x64.exe");
    }

    #[test]
    fn parses_portable_update() {
        let body = manifest_json(
            "v1.1.0",
            &valid_asset("https://example.com/setup.exe", "setup.exe"),
            &valid_asset("https://example.com/Goliath-portable.zip", "Goliath-portable.zip"),
        );
        let check = parse_update_manifest(&body, "1.0.0", true).unwrap();
        assert!(check.available);
        assert_eq!(check.latest_version, "1.1.0");
        let info = check.update.unwrap();
        assert_eq!(info.asset_kind, AssetKind::Portable);
        assert_eq!(info.filename, "Goliath-portable.zip");
        assert_eq!(info.url, "https://example.com/Goliath-portable.zip");
    }

    #[test]
    fn same_or_older_version_is_not_available() {
        let body = manifest_json(
            "1.0.0",
            &valid_asset("https://example.com/setup.exe", "setup.exe"),
            &valid_asset("https://example.com/p.zip", "p.zip"),
        );
        let check = parse_update_manifest(&body, "1.0.0", false).unwrap();
        assert!(!check.available);
        assert!(check.update.is_none());
        let check_old = parse_update_manifest(&manifest_json("0.9.0", "null", "null"), "1.0.0", false).unwrap();
        assert!(!check_old.available);
    }

    #[test]
    fn invalid_manifests_are_rejected() {
        let current = "1.0.0";
        // Not JSON.
        assert_eq!(parse_update_manifest("not json", current, false).unwrap_err(), "update_manifest_invalid");
        // Missing version.
        assert!(parse_update_manifest(r#"{"assets":{}}"#, current, false).is_err());
        // Bad version.
        assert!(parse_update_manifest(r#"{"version":"abc","assets":{}}"#, current, false).is_err());
        // Newer version but missing selected asset.
        let body = manifest_json(
            "2.0.0",
            "null",
            &valid_asset("https://example.com/p.zip", "p.zip"),
        );
        assert_eq!(parse_update_manifest(&body, current, false).unwrap_err(), "update_manifest_invalid");
        assert!(parse_update_manifest(&body, current, true).is_ok());
        // http URL (must be https).
        let body = manifest_json(
            "2.0.0",
            &valid_asset("http://example.com/setup.exe", "setup.exe"),
            "null",
        );
        assert!(parse_update_manifest(&body, current, false).is_err());
        // Short sha256.
        let bad_sha = r#"{"url":"https://example.com/s.exe","sha256":"abcd","size":10,"filename":"s.exe"}"#;
        assert!(parse_update_manifest(&manifest_json("2.0.0", bad_sha, "null"), current, false).is_err());
        // Non-hex sha256 with 64 chars.
        let bad_sha = format!(r#"{{"url":"https://example.com/s.exe","sha256":"{}","size":10}}"#, "z".repeat(64));
        assert!(parse_update_manifest(&manifest_json("2.0.0", &bad_sha, "null"), current, false).is_err());
        // Zero size.
        let zero = format!(r#"{{"url":"https://example.com/s.exe","sha256":"{SHA_ABC}","size":0}}"#);
        assert!(parse_update_manifest(&manifest_json("2.0.0", &zero, "null"), current, false).is_err());
        // Missing size.
        let no_size = format!(r#"{{"url":"https://example.com/s.exe","sha256":"{SHA_ABC}"}}"#);
        assert!(parse_update_manifest(&manifest_json("2.0.0", &no_size, "null"), current, false).is_err());
    }

    #[test]
    fn manifest_filename_defaults_from_url_or_convention() {
        let asset = format!(
            r#"{{"url":"https://example.com/releases/GoliathSetup.exe?token=1","sha256":"{SHA_ABC}","size":10}}"#
        );
        let check = parse_update_manifest(&manifest_json("2.0.0", &asset, "null"), "1.0.0", false).unwrap();
        assert_eq!(check.update.unwrap().filename, "GoliathSetup.exe");

        let asset = format!(
            r#"{{"url":"https://example.com/","sha256":"{SHA_ABC}","size":10}}"#
        );
        let check = parse_update_manifest(&manifest_json("2.0.0", &asset, "null"), "1.0.0", false).unwrap();
        assert_eq!(check.update.unwrap().filename, "GoliathDownloadManager-2.0.0-installer.exe");
    }

    #[test]
    fn portable_detection() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("goliath-download-manager.exe");
        assert!(!detect_portable(&exe));
        std::fs::write(dir.path().join(PORTABLE_FLAG_FILE), b"1").unwrap();
        assert!(detect_portable(&exe));

        let dir2 = tempfile::tempdir().unwrap();
        let portable_dir = dir2.path().join("GoliathPortable");
        std::fs::create_dir_all(&portable_dir).unwrap();
        assert!(detect_portable(&portable_dir.join("goliath-download-manager.exe")));
        assert_eq!(install_mode_str(true), "portable");
        assert_eq!(install_mode_str(false), "installer");
    }

    #[test]
    fn apply_script_has_no_interpolation_placeholders_for_untrusted_values() {
        assert!(APPLY_SCRIPT.contains("Wait-Process"));
        assert!(APPLY_SCRIPT.contains("ZipFile]::ExtractToDirectory"));
        assert!(!APPLY_SCRIPT.contains("Expand-Archive -LiteralPath"));
        assert!(APPLY_SCRIPT.contains("'/S'"));
        assert!(APPLY_SCRIPT.contains("param("));
    }

    async fn serve_once(status: u16, body: String) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let reason = if status == 200 { "OK" } else { "Error" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}/latest.json")
    }

    #[tokio::test]
    async fn check_fetches_manifest_from_local_server() {
        use crate::manager::EventBus;
        let dir = tempfile::tempdir().unwrap();
        let updater = Updater::new(dir.path(), EventBus::Noop, Path::new("goliath-download-manager.exe")).unwrap();
        assert!(!updater.is_portable());
        assert_eq!(updater.current_version(), crate::models::APP_VERSION);

        // Newer version available.
        let body = manifest_json(
            "1.5.0",
            &valid_asset("https://example.com/GoliathSetup-1.5.0.exe", "GoliathSetup-1.5.0.exe"),
            &valid_asset("https://example.com/GoliathPortable-1.5.0.zip", "GoliathPortable-1.5.0.zip"),
        );
        let url = serve_once(200, body.clone()).await;
        let check = updater.check(&url).await.unwrap();
        assert!(check.available);
        assert_eq!(check.current_version, APP_VERSION);
        assert_eq!(check.latest_version, "1.5.0");
        let info = check.update.unwrap();
        assert_eq!(info.asset_kind, AssetKind::Installer);
        assert_eq!(info.url, "https://example.com/GoliathSetup-1.5.0.exe");

        // Same version → not available, stored update cleared.
        let url = serve_once(200, manifest_json("1.0.0", "null", "null")).await;
        let check = updater.check(&url).await.unwrap();
        assert!(!check.available);
        assert!(check.update.is_none());
        // Downloading without a checked update fails cleanly.
        let err = updater.download().await.unwrap_err();
        assert!(err.to_lowercase().contains("no update available"));

        // HTTP error status.
        let url = serve_once(404, "{\"error\":\"not found\"}".to_string()).await;
        let err = updater.check(&url).await.unwrap_err();
        assert!(err.starts_with("update_check_failed:"), "unexpected error: {err}");

        // Invalid manifest body.
        let url = serve_once(200, "not json".to_string()).await;
        let err = updater.check(&url).await.unwrap_err();
        assert_eq!(err, "update_manifest_invalid");
    }
}

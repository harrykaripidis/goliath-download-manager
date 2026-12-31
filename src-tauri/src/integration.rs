//! Browser extension integration: embedded extension extraction, native
//! messaging host manifests, Windows registry registration and browser launch.

use std::path::{Path, PathBuf};

use include_dir::{include_dir, Dir, DirEntry};
use serde_json::{json, Value};

use crate::models::{
    BrowserIntegration, IntegrationStatus, CHROME_EXTENSION_ID, FIREFOX_EXTENSION_ID,
    NATIVE_HOST_NAME,
};

static CHROME_EXTENSION_FILES: Dir<'static> =
    include_dir!("$CARGO_MANIFEST_DIR/../extensions/chrome");
static FIREFOX_EXTENSION_FILES: Dir<'static> =
    include_dir!("$CARGO_MANIFEST_DIR/../extensions/firefox");

/// Native messaging host registry keys (HKCU).
pub const CHROME_REGISTRY_KEYS: [&str; 3] = [
    r"Software\Google\Chrome\NativeMessagingHosts\com.goliath.download_manager",
    r"Software\Microsoft\Edge\NativeMessagingHosts\com.goliath.download_manager",
    r"Software\Chromium\NativeMessagingHosts\com.goliath.download_manager",
];
pub const FIREFOX_REGISTRY_KEY: &str =
    r"Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager";

pub const CHROME_MANIFEST_FILE: &str = "com.goliath.download_manager.chrome.json";
pub const FIREFOX_MANIFEST_FILE: &str = "com.goliath.download_manager.firefox.json";

pub const CHROME_EXTENSIONS_URL: &str = "chrome://extensions/";
pub const FIREFOX_EXTENSIONS_URL: &str = "about:debugging#/runtime/this-firefox";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKind {
    Chrome,
    Firefox,
}

impl BrowserKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BrowserKind::Chrome => "chrome",
            BrowserKind::Firefox => "firefox",
        }
    }

    pub fn pinned_id(self) -> &'static str {
        match self {
            BrowserKind::Chrome => CHROME_EXTENSION_ID,
            BrowserKind::Firefox => FIREFOX_EXTENSION_ID,
        }
    }

    pub fn embedded_dir(self) -> &'static Dir<'static> {
        match self {
            BrowserKind::Chrome => &CHROME_EXTENSION_FILES,
            BrowserKind::Firefox => &FIREFOX_EXTENSION_FILES,
        }
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

fn host_binary_name() -> &'static str {
    if cfg!(windows) {
        "goliath-native-host.exe"
    } else {
        "goliath-native-host"
    }
}

fn host_binary_fallback_name() -> String {
    let triple = if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        "aarch64-pc-windows-msvc"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else {
        return host_binary_name().to_string();
    };
    if cfg!(windows) {
        format!("goliath-native-host-{triple}.exe")
    } else {
        format!("goliath-native-host-{triple}")
    }
}

/// Resolve the native host executable next to the current app executable.
/// Returns the path (primary name when nothing exists) and whether it exists.
pub fn resolve_native_host(exe_dir: &Path) -> (PathBuf, bool) {
    let primary = exe_dir.join(host_binary_name());
    if primary.is_file() {
        return (primary, true);
    }
    let fallback = exe_dir.join(host_binary_fallback_name());
    if fallback.is_file() {
        return (fallback, true);
    }
    (primary, false)
}

pub fn extensions_root(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions")
}

pub fn extension_dir(data_dir: &Path, kind: BrowserKind) -> PathBuf {
    extensions_root(data_dir).join(kind.as_str())
}

pub fn native_host_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("native-host")
}

pub fn chrome_manifest_path(data_dir: &Path) -> PathBuf {
    native_host_dir(data_dir).join(CHROME_MANIFEST_FILE)
}

pub fn firefox_manifest_path(data_dir: &Path) -> PathBuf {
    native_host_dir(data_dir).join(FIREFOX_MANIFEST_FILE)
}

// ---------------------------------------------------------------------------
// Manifests
// ---------------------------------------------------------------------------

pub fn chrome_manifest_json(host_path: &Path) -> Value {
    json!({
        "name": NATIVE_HOST_NAME,
        "description": "Goliath Download Manager browser bridge",
        "path": host_path.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{CHROME_EXTENSION_ID}/")],
    })
}

pub fn firefox_manifest_json(host_path: &Path) -> Value {
    json!({
        "name": NATIVE_HOST_NAME,
        "description": "Goliath Download Manager browser bridge",
        "path": host_path.to_string_lossy(),
        "type": "stdio",
        "allowed_extensions": [FIREFOX_EXTENSION_ID],
    })
}

/// Write both native messaging host manifests under `<data>/native-host/`.
pub fn write_native_manifests(data_dir: &Path, host_path: &Path) -> Result<(), String> {
    let dir = native_host_dir(data_dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create the native-host folder: {e}"))?;
    let chrome = serde_json::to_vec_pretty(&chrome_manifest_json(host_path))
        .map_err(|e| format!("Failed to serialize Chrome manifest: {e}"))?;
    let firefox = serde_json::to_vec_pretty(&firefox_manifest_json(host_path))
        .map_err(|e| format!("Failed to serialize Firefox manifest: {e}"))?;
    std::fs::write(chrome_manifest_path(data_dir), chrome)
        .map_err(|e| format!("Failed to write the Chrome native host manifest: {e}"))?;
    std::fs::write(firefox_manifest_path(data_dir), firefox)
        .map_err(|e| format!("Failed to write the Firefox native host manifest: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Embedded extension extraction
// ---------------------------------------------------------------------------

fn copy_embedded(dir: &Dir<'_>, target: &Path, count: &mut usize) -> Result<(), String> {
    for entry in dir.entries() {
        match entry {
            DirEntry::Dir(sub) => {
                let dest = target.join(sub.path());
                std::fs::create_dir_all(&dest)
                    .map_err(|e| format!("Failed to create {}: {e}", dest.display()))?;
                copy_embedded(sub, target, count)?;
            }
            DirEntry::File(file) => {
                if file.path().file_name().and_then(|n| n.to_str()) == Some(".keep") {
                    continue;
                }
                let dest = target.join(file.path());
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
                }
                std::fs::write(&dest, file.contents())
                    .map_err(|e| format!("Failed to extract {}: {e}", dest.display()))?;
                *count += 1;
            }
        }
    }
    Ok(())
}

/// Clear `target_dir` and extract the embedded extension files into it.
/// Returns the number of files extracted.
pub fn extract_extension(kind: BrowserKind, target_dir: &Path) -> Result<usize, String> {
    if target_dir.exists() {
        std::fs::remove_dir_all(target_dir)
            .map_err(|e| format!("Failed to clear {}: {e}", target_dir.display()))?;
    }
    std::fs::create_dir_all(target_dir)
        .map_err(|e| format!("Failed to create {}: {e}", target_dir.display()))?;
    let mut count = 0usize;
    copy_embedded(kind.embedded_dir(), target_dir, &mut count)?;
    Ok(count)
}

// ---------------------------------------------------------------------------
// Registry (Windows) / no-op elsewhere
// ---------------------------------------------------------------------------

fn normalize_for_compare(path: &str) -> String {
    let replaced = path.replace('/', "\\").trim().trim_matches('"').to_string();
    if cfg!(windows) {
        replaced.to_ascii_lowercase()
    } else {
        replaced
    }
}

#[cfg(windows)]
fn registry_write(keys: &[&str], value: &str) -> Result<(), String> {
    for key_path in keys {
        let (key, _disposition) = winreg::HKCU
            .create_subkey(key_path)
            .map_err(|e| format!("Failed to open registry key {key_path}: {e}"))?;
        key.set_value("", &value.to_string())
            .map_err(|e| format!("Failed to write registry value for {key_path}: {e}"))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn registry_write(_keys: &[&str], _value: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
fn registry_key_points_to(key_path: &str, expected: &str) -> bool {
    let Ok(key) = winreg::HKCU.open_subkey(key_path) else {
        return false;
    };
    match key.get_value::<String, _>("") {
        Ok(actual) => normalize_for_compare(&actual) == normalize_for_compare(expected),
        Err(_) => false,
    }
}

#[cfg(not(windows))]
fn registry_key_points_to(_key_path: &str, _expected: &str) -> bool {
    false
}

#[cfg(windows)]
fn registry_delete(key_path: &str) {
    let _ = winreg::HKCU.delete_subkey_all(key_path);
}

#[cfg(not(windows))]
fn registry_delete(_key_path: &str) {}

fn chrome_registered(data_dir: &Path) -> bool {
    let manifest = chrome_manifest_path(data_dir);
    let manifest_str = manifest.to_string_lossy().into_owned();
    CHROME_REGISTRY_KEYS
        .iter()
        .all(|key| registry_key_points_to(key, &manifest_str))
}

fn firefox_registered(data_dir: &Path) -> bool {
    let manifest = firefox_manifest_path(data_dir);
    let manifest_str = manifest.to_string_lossy().into_owned();
    registry_key_points_to(FIREFOX_REGISTRY_KEY, &manifest_str)
}

// ---------------------------------------------------------------------------
// Browser detection
// ---------------------------------------------------------------------------

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Candidate browser executable paths for a browser ("chrome" or "firefox").
fn candidate_browser_paths(browser: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let lower = browser.trim().to_ascii_lowercase();
    if lower == "chrome" || lower == "chromium" {
        if let Some(p) = env_path("GOLIATH_CHROME_PATH") {
            out.push(p);
        }
    } else if lower == "firefox" {
        if let Some(p) = env_path("GOLIATH_FIREFOX_PATH") {
            out.push(p);
        }
    }

    if cfg!(windows) {
        let pf = env_path("ProgramFiles");
        let pf86 = env_path("ProgramFiles(x86)");
        let local = env_path("LOCALAPPDATA");
        if lower == "chrome" || lower == "chromium" {
            for base in [&pf, &pf86, &local].into_iter().flatten() {
                out.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            }
            for base in [&pf, &pf86].into_iter().flatten() {
                out.push(base.join(r"Chromium\Application\chrome.exe"));
            }
        } else if lower == "firefox" {
            for base in [&pf, &pf86, &local].into_iter().flatten() {
                out.push(base.join(r"Mozilla Firefox\firefox.exe"));
            }
        }
    } else if cfg!(target_os = "macos") {
        if lower == "chrome" || lower == "chromium" {
            out.push(PathBuf::from(
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            ));
            out.push(PathBuf::from(
                "/Applications/Chromium.app/Contents/MacOS/Chromium",
            ));
        } else if lower == "firefox" {
            out.push(PathBuf::from(
                "/Applications/Firefox.app/Contents/MacOS/firefox",
            ));
        }
    } else {
        let names: &[&str] = if lower == "chrome" || lower == "chromium" {
            &["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"]
        } else {
            &["firefox"]
        };
        if let Some(p) = find_in_path(names) {
            out.push(p);
        }
    }
    out
}

/// Locate an installed browser executable, if any.
pub fn find_browser(browser: &str) -> Option<PathBuf> {
    candidate_browser_paths(browser)
        .into_iter()
        .find(|p| p.is_file())
}

/// Launch the browser's extensions / debugging page.
pub fn open_browser_extensions_page(browser: &str) -> Result<(), String> {
    let lower = browser.trim().to_ascii_lowercase();
    let (lookup, url) = match lower.as_str() {
        "chrome" | "chromium" => ("chrome", CHROME_EXTENSIONS_URL),
        "firefox" => ("firefox", FIREFOX_EXTENSIONS_URL),
        _ => return Err(format!("Unsupported browser: {browser}")),
    };
    let exe = find_browser(lookup).ok_or_else(|| "browser_not_found".to_string())?;
    std::process::Command::new(&exe)
        .arg(url)
        .spawn()
        .map_err(|e| format!("Failed to launch the browser: {e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Status / install / uninstall
// ---------------------------------------------------------------------------

fn browser_integration(
    data_dir: &Path,
    kind: BrowserKind,
    registered: bool,
) -> BrowserIntegration {
    let ext_dir = extension_dir(data_dir, kind);
    let manifest_path = match kind {
        BrowserKind::Chrome => chrome_manifest_path(data_dir),
        BrowserKind::Firefox => firefox_manifest_path(data_dir),
    };
    let browser_path = find_browser(kind.as_str());
    BrowserIntegration {
        browser: kind.as_str().to_string(),
        browser_found: browser_path.is_some(),
        browser_path: browser_path.map(|p| p.to_string_lossy().into_owned()),
        extension_installed: ext_dir.join("manifest.json").is_file(),
        extension_path: ext_dir.to_string_lossy().into_owned(),
        native_manifest_path: manifest_path.to_string_lossy().into_owned(),
        native_manifest_registered: registered,
        pinned_id: kind.pinned_id().to_string(),
    }
}

/// Build the integration status with explicit registry flags (testable).
pub fn build_status_with(
    data_dir: &Path,
    native_host_path: &Path,
    native_host_exists: bool,
    chrome_reg: bool,
    firefox_reg: bool,
) -> IntegrationStatus {
    let chrome = browser_integration(data_dir, BrowserKind::Chrome, chrome_reg);
    let firefox = browser_integration(data_dir, BrowserKind::Firefox, firefox_reg);
    let manifests_present =
        chrome_manifest_path(data_dir).is_file() && firefox_manifest_path(data_dir).is_file();
    IntegrationStatus {
        installed: manifests_present && chrome_reg && firefox_reg,
        host_name: NATIVE_HOST_NAME.to_string(),
        native_host_path: native_host_path.to_string_lossy().into_owned(),
        native_host_exists,
        chrome_extension_id: CHROME_EXTENSION_ID.to_string(),
        firefox_extension_id: FIREFOX_EXTENSION_ID.to_string(),
        chrome,
        firefox,
    }
}

/// Compute the current integration status.
pub fn integration_status(data_dir: &Path, exe_dir: &Path) -> IntegrationStatus {
    let (host_path, host_exists) = resolve_native_host(exe_dir);
    let chrome_reg = chrome_registered(data_dir);
    let firefox_reg = firefox_registered(data_dir);
    build_status_with(data_dir, &host_path, host_exists, chrome_reg, firefox_reg)
}

/// Extract both bundled extensions, write native host manifests and register
/// the HKCU registry keys pointing at them. Works even when no browser is installed.
pub fn install_integration(data_dir: &Path, exe_dir: &Path) -> Result<IntegrationStatus, String> {
    let chrome_dir = extension_dir(data_dir, BrowserKind::Chrome);
    let firefox_dir = extension_dir(data_dir, BrowserKind::Firefox);
    extract_extension(BrowserKind::Chrome, &chrome_dir)?;
    extract_extension(BrowserKind::Firefox, &firefox_dir)?;

    let (host_path, _exists) = resolve_native_host(exe_dir);
    write_native_manifests(data_dir, &host_path)?;

    let chrome_manifest = chrome_manifest_path(data_dir);
    let firefox_manifest = firefox_manifest_path(data_dir);
    let chrome_manifest_str = chrome_manifest.to_string_lossy().into_owned();
    let firefox_manifest_str = firefox_manifest.to_string_lossy().into_owned();
    registry_write(&CHROME_REGISTRY_KEYS, &chrome_manifest_str)?;
    registry_write(&[FIREFOX_REGISTRY_KEY], &firefox_manifest_str)?;

    Ok(integration_status(data_dir, exe_dir))
}

/// Remove registry keys, native manifests and extracted extension directories.
pub fn uninstall_integration(data_dir: &Path, exe_dir: &Path) -> Result<IntegrationStatus, String> {
    for key in CHROME_REGISTRY_KEYS {
        registry_delete(key);
    }
    registry_delete(FIREFOX_REGISTRY_KEY);

    for path in [chrome_manifest_path(data_dir), firefox_manifest_path(data_dir)] {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!("Failed to remove {}: {e}", path.display()));
            }
        }
    }
    for kind in [BrowserKind::Chrome, BrowserKind::Firefox] {
        let dir = extension_dir(data_dir, kind);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!("Failed to remove {}: {e}", dir.display()));
            }
        }
    }
    // Tidy up the now-empty container folders (best effort; non-empty or
    // missing directories are simply left alone).
    remove_empty_integration_dirs(data_dir);
    Ok(integration_status(data_dir, exe_dir))
}

/// Remove the `extensions/` and `native-host/` container directories when they
/// are empty. `fs::remove_dir` only deletes empty directories; all errors are
/// ignored on purpose.
fn remove_empty_integration_dirs(data_dir: &Path) {
    for dir in [extensions_root(data_dir), native_host_dir(data_dir)] {
        let _ = std::fs::remove_dir(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CHROME_EXTENSION_ID, FIREFOX_EXTENSION_ID};

    const TEST_HOST: &str = r"C:\Program Files\Goliath Download Manager\goliath-native-host.exe";

    #[test]
    fn chrome_manifest_matches_spec() {
        let manifest = chrome_manifest_json(Path::new(TEST_HOST));
        assert_eq!(manifest["name"], "com.goliath.download_manager");
        assert_eq!(manifest["description"], "Goliath Download Manager browser bridge");
        assert_eq!(manifest["path"], TEST_HOST);
        assert_eq!(manifest["type"], "stdio");
        assert_eq!(
            manifest["allowed_origins"][0],
            format!("chrome-extension://{CHROME_EXTENSION_ID}/")
        );
        assert_eq!(manifest.get("allowed_extensions"), None);
    }

    #[test]
    fn firefox_manifest_matches_spec() {
        let manifest = firefox_manifest_json(Path::new(TEST_HOST));
        assert_eq!(manifest["name"], "com.goliath.download_manager");
        assert_eq!(manifest["path"], TEST_HOST);
        assert_eq!(manifest["type"], "stdio");
        assert_eq!(
            manifest["allowed_extensions"][0],
            "goliath@goliath-download-manager.app"
        );
        assert_eq!(manifest.get("allowed_origins"), None);
        assert_eq!(FIREFOX_EXTENSION_ID, "goliath@goliath-download-manager.app");
    }

    #[test]
    fn known_chrome_extension_id_constant() {
        assert_eq!(CHROME_EXTENSION_ID, "joeegnkoklflfgmgdmjbedpndolidlob");
    }

    #[test]
    fn native_host_resolution_prefers_plain_name_then_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let (path, exists) = resolve_native_host(dir.path());
        assert!(!exists);
        assert_eq!(path.file_name().unwrap().to_string_lossy(), host_binary_name());

        let fallback = dir.path().join(host_binary_fallback_name());
        std::fs::write(&fallback, b"x").unwrap();
        let (path, exists) = resolve_native_host(dir.path());
        assert!(exists);
        assert_eq!(path, fallback);

        let primary = dir.path().join(host_binary_name());
        std::fs::write(&primary, b"x").unwrap();
        let (path, exists) = resolve_native_host(dir.path());
        assert!(exists);
        assert_eq!(path, primary);
    }

    #[test]
    fn writes_manifests_with_existing_host_path() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("goliath-native-host.exe");
        write_native_manifests(dir.path(), &host).unwrap();
        let chrome: Value =
            serde_json::from_slice(&std::fs::read(chrome_manifest_path(dir.path())).unwrap()).unwrap();
        let firefox: Value =
            serde_json::from_slice(&std::fs::read(firefox_manifest_path(dir.path())).unwrap()).unwrap();
        assert_eq!(chrome["path"], host.to_string_lossy().as_ref());
        assert_eq!(firefox["path"], host.to_string_lossy().as_ref());
        assert_eq!(
            chrome_manifest_path(dir.path()).file_name().unwrap().to_string_lossy(),
            "com.goliath.download_manager.chrome.json"
        );
        assert_eq!(
            firefox_manifest_path(dir.path()).file_name().unwrap().to_string_lossy(),
            "com.goliath.download_manager.firefox.json"
        );
    }

    #[test]
    fn extraction_clears_previous_directory_and_creates_target() {
        let dir = tempfile::tempdir().unwrap();
        let ext = extension_dir(dir.path(), BrowserKind::Chrome);
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("stale.txt"), b"old").unwrap();
        let _count = extract_extension(BrowserKind::Chrome, &ext).unwrap();
        assert!(ext.is_dir());
        assert!(!ext.join("stale.txt").exists());
        // The embedded tree may be a placeholder during early development; if a
        // real manifest is bundled it must be extracted verbatim.
        if BrowserKind::Chrome.embedded_dir().get_file("manifest.json").is_some() {
            assert!(ext.join("manifest.json").is_file());
        }
    }

    #[test]
    fn status_reports_paths_and_flags() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let exe_dir = dir.path().join("app");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&exe_dir).unwrap();
        let host = exe_dir.join(host_binary_name());
        std::fs::write(&host, b"x").unwrap();

        // Nothing extracted / no manifests yet.
        let status = build_status_with(&data, &host, true, false, false);
        assert!(!status.installed);
        assert!(status.native_host_exists);
        assert_eq!(status.host_name, "com.goliath.download_manager");
        assert_eq!(status.chrome_extension_id, CHROME_EXTENSION_ID);
        assert_eq!(status.firefox_extension_id, FIREFOX_EXTENSION_ID);
        assert!(!status.chrome.extension_installed);
        assert_eq!(status.chrome.browser, "chrome");
        assert_eq!(status.firefox.browser, "firefox");
        assert_eq!(status.chrome.pinned_id, CHROME_EXTENSION_ID);
        assert_eq!(status.firefox.pinned_id, FIREFOX_EXTENSION_ID);
        assert!(!status.chrome.native_manifest_registered);
        assert_eq!(
            status.chrome.native_manifest_path,
            chrome_manifest_path(&data).to_string_lossy()
        );

        // Simulate an installed extraction + manifests.
        let chrome_ext = extension_dir(&data, BrowserKind::Chrome);
        let firefox_ext = extension_dir(&data, BrowserKind::Firefox);
        std::fs::create_dir_all(&chrome_ext).unwrap();
        std::fs::create_dir_all(&firefox_ext).unwrap();
        std::fs::write(chrome_ext.join("manifest.json"), b"{}").unwrap();
        std::fs::write(firefox_ext.join("manifest.json"), b"{}").unwrap();
        write_native_manifests(&data, &host).unwrap();

        let status = build_status_with(&data, &host, true, true, true);
        assert!(status.installed);
        assert!(status.chrome.extension_installed);
        assert!(status.firefox.extension_installed);
        assert!(status.chrome.native_manifest_registered);
        assert!(status.firefox.native_manifest_registered);

        // Missing firefox registration → not installed.
        let partial = build_status_with(&data, &host, true, true, false);
        assert!(!partial.installed);
        assert!(partial.chrome.native_manifest_registered);
        assert!(!partial.firefox.native_manifest_registered);
    }

    #[test]
    fn browser_lookup_for_unknown_browser_is_none() {
        assert!(find_browser("netscape").is_none());
        assert!(open_browser_extensions_page("netscape").is_err());
    }

    #[test]
    fn empty_integration_parent_dirs_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let host = dir.path().join("goliath-native-host.exe");

        // Simulate the layout left behind after removing manifests and extracted dirs.
        write_native_manifests(&data, &host).unwrap();
        for kind in [BrowserKind::Chrome, BrowserKind::Firefox] {
            let ext = extension_dir(&data, kind);
            std::fs::create_dir_all(&ext).unwrap();
            std::fs::write(ext.join("manifest.json"), b"{}").unwrap();
        }
        assert!(extensions_root(&data).is_dir());
        assert!(native_host_dir(&data).is_dir());

        for kind in [BrowserKind::Chrome, BrowserKind::Firefox] {
            std::fs::remove_dir_all(extension_dir(&data, kind)).unwrap();
        }
        std::fs::remove_file(chrome_manifest_path(&data)).unwrap();
        std::fs::remove_file(firefox_manifest_path(&data)).unwrap();
        remove_empty_integration_dirs(&data);
        assert!(!extensions_root(&data).exists(), "empty extensions/ should be removed");
        assert!(!native_host_dir(&data).exists(), "empty native-host/ should be removed");
        // Idempotent when the directories are already gone.
        remove_empty_integration_dirs(&data);
        assert!(!extensions_root(&data).exists());
        assert!(!native_host_dir(&data).exists());

        // Non-empty containers are left untouched.
        std::fs::create_dir_all(extensions_root(&data)).unwrap();
        std::fs::write(extensions_root(&data).join("keep.txt"), b"keep").unwrap();
        write_native_manifests(&data, &host).unwrap();
        std::fs::remove_file(chrome_manifest_path(&data)).unwrap();
        std::fs::remove_file(firefox_manifest_path(&data)).unwrap();
        remove_empty_integration_dirs(&data);
        assert!(extensions_root(&data).is_dir(), "non-empty extensions/ must be kept");
        assert!(extensions_root(&data).join("keep.txt").is_file());
        assert!(!native_host_dir(&data).exists());
    }

    /// Manual end-to-end check of the Windows registry + extraction path.
    /// Ignored by default because it writes and then removes HKCU keys.
    #[test]
    #[ignore = "touches HKCU registry; run manually with -- --ignored"]
    #[cfg(windows)]
    fn registry_install_uninstall_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let exe_dir = dir.path().join("app");
        std::fs::create_dir_all(&exe_dir).unwrap();
        let host = exe_dir.join(host_binary_name());
        std::fs::write(&host, b"placeholder").unwrap();

        // Start from a clean slate.
        for key in CHROME_REGISTRY_KEYS {
            registry_delete(key);
        }
        registry_delete(FIREFOX_REGISTRY_KEY);

        let status = install_integration(&data, &exe_dir).unwrap();
        assert!(status.native_host_exists);
        assert!(status.chrome.native_manifest_registered);
        assert!(status.firefox.native_manifest_registered);
        assert!(status.installed);
        assert!(extension_dir(&data, BrowserKind::Chrome).join("manifest.json").is_file());
        assert!(extension_dir(&data, BrowserKind::Firefox).join("manifest.json").is_file());
        // The registry default value must point at the manifests.
        let chrome_manifest = chrome_manifest_path(&data).to_string_lossy().into_owned();
        assert!(CHROME_REGISTRY_KEYS
            .iter()
            .all(|k| registry_key_points_to(k, &chrome_manifest)));
        let firefox_manifest = firefox_manifest_path(&data).to_string_lossy().into_owned();
        assert!(registry_key_points_to(FIREFOX_REGISTRY_KEY, &firefox_manifest));

        let status = uninstall_integration(&data, &exe_dir).unwrap();
        assert!(!status.installed);
        assert!(!status.chrome.native_manifest_registered);
        assert!(!status.firefox.native_manifest_registered);
        assert!(!Path::new(&status.chrome.native_manifest_path).exists());
        assert!(!Path::new(&status.firefox.native_manifest_path).exists());
        assert!(!Path::new(&status.chrome.extension_path).exists());
        assert!(!Path::new(&status.firefox.extension_path).exists());
    }
}

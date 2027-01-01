//! Tauri command handlers (the frontend ⇄ backend contract).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::clipboard;
use crate::integration;
use crate::manager::DownloadManager;
use crate::models::{
    AddDownloadsRequest, AppInfo, Category, CategorySaveDir, ConfirmDownloadRequest,
    DownloadConfirmationDetails, DownloadItem, DownloadedUpdate, GrabbedLink, IntegrationStatus,
    PendingConfirmation, Settings, SettingsPatch, UpdateCheck, APP_VERSION,
    DEFAULT_UPDATE_MANIFEST_URL, REPO_URL,
};
use crate::updater::Updater;

pub struct AppState {
    pub manager: Arc<DownloadManager>,
    pub updater: Arc<Updater>,
    pub quitting: AtomicBool,
    pub exe_dir: PathBuf,
}

fn platform_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

// ---------------------------------------------------------------------------
// App info / settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_app_info(state: State<'_, AppState>) -> Result<AppInfo, String> {
    let is_portable = state.updater.is_portable();
    Ok(AppInfo {
        version: APP_VERSION.to_string(),
        data_dir: state.manager.data_dir.to_string_lossy().into_owned(),
        default_download_dir: crate::models::default_download_dir(),
        is_portable,
        install_mode: state.updater.install_mode().to_string(),
        update_manifest_url: DEFAULT_UPDATE_MANIFEST_URL.to_string(),
        repo_url: REPO_URL.to_string(),
        platform: platform_name().to_string(),
        arch: std::env::consts::ARCH.to_string(),
    })
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    Ok(state.manager.settings_snapshot())
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    patch: SettingsPatch,
) -> Result<Settings, String> {
    let previous = state.manager.settings_snapshot();
    let startup_toggle = patch.launch_at_startup;
    if let Some(enabled) = startup_toggle {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Could not locate the Goliath executable: {e}"))?;
        crate::startup::set_enabled(enabled, &exe)?;
    }
    match state.manager.update_settings(patch) {
        Ok(updated) => Ok(updated),
        Err(err) => {
            // Roll back the registry change if persisting the setting failed.
            if startup_toggle.is_some() {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = crate::startup::set_enabled(previous.launch_at_startup, &exe);
                }
            }
            Err(err)
        }
    }
}

// ---------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_downloads(state: State<'_, AppState>) -> Result<Vec<DownloadItem>, String> {
    Ok(state.manager.list_downloads())
}

#[tauri::command]
pub async fn list_grabbed_links(state: State<'_, AppState>) -> Result<Vec<GrabbedLink>, String> {
    Ok(state.manager.list_grabbed_links())
}

#[tauri::command]
pub async fn add_downloads(
    state: State<'_, AppState>,
    request: AddDownloadsRequest,
) -> Result<Vec<DownloadItem>, String> {
    state.manager.add_downloads(request)
}

#[tauri::command]
pub async fn start_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadItem, String> {
    state.manager.start_download(&id)
}

#[tauri::command]
pub async fn pause_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadItem, String> {
    state.manager.pause_download(&id)
}

#[tauri::command]
pub async fn resume_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadItem, String> {
    state.manager.resume_download(&id)
}

#[tauri::command]
pub async fn retry_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadItem, String> {
    state.manager.retry_download(&id)
}

#[tauri::command]
pub async fn cancel_download(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadItem, String> {
    state.manager.cancel_download(&id)
}

#[tauri::command]
pub async fn remove_download(
    state: State<'_, AppState>,
    id: String,
    delete_file: bool,
) -> Result<(), String> {
    state.manager.remove_download(&id, delete_file)
}

#[tauri::command]
pub async fn pause_all(state: State<'_, AppState>) -> Result<(), String> {
    state.manager.pause_all();
    Ok(())
}

#[tauri::command]
pub async fn resume_all(state: State<'_, AppState>) -> Result<(), String> {
    state.manager.resume_all();
    Ok(())
}

#[tauri::command]
pub async fn clear_completed(state: State<'_, AppState>) -> Result<(), String> {
    state.manager.clear_completed();
    Ok(())
}

#[tauri::command]
pub async fn set_download_category(
    state: State<'_, AppState>,
    id: String,
    category: Category,
) -> Result<DownloadItem, String> {
    state.manager.set_download_category(&id, category)
}

#[tauri::command]
pub async fn set_download_speed_limit(
    state: State<'_, AppState>,
    id: String,
    speed_limit_kbps: u64,
) -> Result<DownloadItem, String> {
    state.manager.set_download_speed_limit(&id, speed_limit_kbps)
}

// ---------------------------------------------------------------------------
// Browser download confirmations
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_pending_confirmations(
    state: State<'_, AppState>,
) -> Result<Vec<PendingConfirmation>, String> {
    Ok(state.manager.list_pending_confirmations())
}

#[tauri::command]
pub async fn prepare_download_confirmation(
    state: State<'_, AppState>,
    id: String,
) -> Result<DownloadConfirmationDetails, String> {
    state.manager.prepare_download_confirmation(&id).await
}

#[tauri::command]
pub async fn get_category_save_dir(
    state: State<'_, AppState>,
    category: Category,
) -> Result<CategorySaveDir, String> {
    Ok(state.manager.category_save_dir(category))
}

#[tauri::command]
pub async fn get_free_space(path: String) -> Result<u64, String> {
    let trimmed = path.trim().to_string();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let freed = tokio::task::spawn_blocking(move || {
        crate::manager::free_space_for_path(std::path::Path::new(&trimmed))
    })
    .await
    .unwrap_or(0);
    Ok(freed)
}

#[tauri::command]
pub async fn confirm_pending_download(
    state: State<'_, AppState>,
    request: ConfirmDownloadRequest,
) -> Result<DownloadItem, String> {
    state.manager.confirm_pending_download(request)
}

#[tauri::command]
pub async fn cancel_pending_download(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.manager.cancel_pending_download(&id)
}

// ---------------------------------------------------------------------------
// Link Grabber
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn download_grabbed_link(
    state: State<'_, AppState>,
    id: String,
    category: Option<Category>,
) -> Result<DownloadItem, String> {
    state.manager.download_grabbed_link(&id, category)
}

#[tauri::command]
pub async fn dismiss_grabbed_link(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.manager.dismiss_grabbed_link(&id)
}

#[tauri::command]
pub async fn clear_grabbed_links(state: State<'_, AppState>) -> Result<(), String> {
    state.manager.clear_grabbed_links()
}

#[tauri::command]
pub async fn grab_clipboard_now(state: State<'_, AppState>) -> Result<Vec<GrabbedLink>, String> {
    let text = tokio::task::spawn_blocking(clipboard::read_clipboard_text)
        .await
        .unwrap_or(None)
        .unwrap_or_default();
    if !text.is_empty() {
        state.manager.process_clipboard_text(&text);
    }
    Ok(state.manager.list_grabbed_links())
}

#[tauri::command]
pub async fn read_clipboard_text() -> Result<String, String> {
    let text = tokio::task::spawn_blocking(clipboard::read_clipboard_text)
        .await
        .unwrap_or(None)
        .unwrap_or_default();
    Ok(text)
}

// ---------------------------------------------------------------------------
// Browser integration
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_integration_status(state: State<'_, AppState>) -> Result<IntegrationStatus, String> {
    let data_dir = state.manager.data_dir.clone();
    let exe_dir = state.exe_dir.clone();
    tokio::task::spawn_blocking(move || integration::integration_status(&data_dir, &exe_dir))
        .await
        .map_err(|e| format!("Integration status task failed: {e}"))
}

#[tauri::command]
pub async fn install_extension_integration(
    state: State<'_, AppState>,
) -> Result<IntegrationStatus, String> {
    let data_dir = state.manager.data_dir.clone();
    let exe_dir = state.exe_dir.clone();
    tokio::task::spawn_blocking(move || integration::install_integration(&data_dir, &exe_dir))
        .await
        .map_err(|e| format!("Integration install task failed: {e}"))?
}

#[tauri::command]
pub async fn uninstall_extension_integration(
    state: State<'_, AppState>,
) -> Result<IntegrationStatus, String> {
    let data_dir = state.manager.data_dir.clone();
    let exe_dir = state.exe_dir.clone();
    tokio::task::spawn_blocking(move || integration::uninstall_integration(&data_dir, &exe_dir))
        .await
        .map_err(|e| format!("Integration uninstall task failed: {e}"))?
}

#[tauri::command]
pub async fn open_browser_extensions_page(browser: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || integration::open_browser_extensions_page(&browser))
        .await
        .map_err(|e| format!("Failed to launch the browser: {e}"))?
}

// ---------------------------------------------------------------------------
// Files & URLs
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn open_path(app: AppHandle, path: String) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    if path.trim().is_empty() || !target.exists() {
        return Err(format!("Path does not exist: {path}"));
    }
    app.opener()
        .open_path(target.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("Failed to open path: {e}"))
}

#[tauri::command]
pub async fn reveal_path(app: AppHandle, path: String) -> Result<(), String> {
    let target = PathBuf::from(path.trim());
    if path.trim().is_empty() {
        return Err("Path is empty".to_string());
    }
    if target.is_file() {
        return app
            .opener()
            .reveal_item_in_dir(&target)
            .map_err(|e| format!("Failed to reveal the file: {e}"));
    }
    if target.is_dir() {
        return app
            .opener()
            .open_path(target.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|e| format!("Failed to open the folder: {e}"));
    }
    // File missing → open the nearest existing parent folder.
    if let Some(parent) = target.parent() {
        if parent.is_dir() {
            return app
                .opener()
                .open_path(parent.to_string_lossy().into_owned(), None::<&str>)
                .map_err(|e| format!("Failed to open the folder: {e}"));
        }
    }
    Err(format!("Path does not exist: {path}"))
}

#[tauri::command]
pub async fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "Invalid URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Only http:// and https:// URLs can be opened".to_string());
    }
    app.opener()
        .open_url(trimmed.to_string(), None::<&str>)
        .map_err(|e| format!("Failed to open URL: {e}"))
}

// ---------------------------------------------------------------------------
// Updater
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn check_for_update(state: State<'_, AppState>) -> Result<UpdateCheck, String> {
    let manifest_url = state.manager.settings_snapshot().effective_manifest_url();
    state.updater.check(&manifest_url).await
}

#[tauri::command]
pub async fn download_update(state: State<'_, AppState>) -> Result<DownloadedUpdate, String> {
    state.updater.download().await
}

#[tauri::command]
pub async fn apply_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Failed to locate the app executable: {e}"))?;
    state.updater.apply(&exe)?;
    state.quitting.store(true, Ordering::SeqCst);
    state.manager.shutdown();
    // Give the IPC response a moment to flush before the process exits.
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        handle.exit(0);
    });
    Ok(())
}

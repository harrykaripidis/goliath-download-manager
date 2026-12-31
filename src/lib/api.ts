// API wrapper: routes every command to the Tauri backend when running inside
// the desktop shell, or to the in-browser mock backend during `npm run dev`.
// Command names and argument keys follow docs/SPEC.md §4 exactly.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { mockBackend } from "./mock";
import { EVENTS } from "./events";
import type {
  AddDownloadsRequest,
  AppInfo,
  BrowserId,
  Category,
  CategorySaveDir,
  ConfirmDownloadRequest,
  DownloadConfirmationDetails,
  DownloadItem,
  DownloadedUpdate,
  GoliathApi,
  GrabbedLink,
  IntegrationStatus,
  PendingConfirmation,
  Settings,
  SettingsPatch,
  UnlistenFn,
  UpdateCheck,
  UpdateInfo,
  UpdateProgress,
} from "./types";

/** True inside the Tauri webview, false in a regular browser (mock mode). */
export const isTauri: boolean =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>);

function listenEvent<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => cb(e.payload)).then((unlisten) => () => {
    try {
      unlisten();
    } catch {
      /* already removed */
    }
  });
}

const tauriBackend: GoliathApi = {
  getAppInfo: () => invoke<AppInfo>("get_app_info"),
  getSettings: () => invoke<Settings>("get_settings"),
  updateSettings: (patch: SettingsPatch) => invoke<Settings>("update_settings", { patch }),

  listDownloads: () => invoke<DownloadItem[]>("list_downloads"),
  listGrabbedLinks: () => invoke<GrabbedLink[]>("list_grabbed_links"),

  addDownloads: (request: AddDownloadsRequest) => invoke<DownloadItem[]>("add_downloads", { request }),
  startDownload: (id: string) => invoke<DownloadItem>("start_download", { id }),
  pauseDownload: (id: string) => invoke<DownloadItem>("pause_download", { id }),
  resumeDownload: (id: string) => invoke<DownloadItem>("resume_download", { id }),
  retryDownload: (id: string) => invoke<DownloadItem>("retry_download", { id }),
  cancelDownload: (id: string) => invoke<DownloadItem>("cancel_download", { id }),
  removeDownload: (id: string, deleteFile: boolean) =>
    invoke<void>("remove_download", { id, deleteFile }),
  pauseAll: () => invoke<void>("pause_all"),
  resumeAll: () => invoke<void>("resume_all"),
  clearCompleted: () => invoke<void>("clear_completed"),
  setDownloadCategory: (id: string, category: Category) =>
    invoke<DownloadItem>("set_download_category", { id, category }),
  setDownloadSpeedLimit: (id: string, speedLimitKbps: number) =>
    invoke<DownloadItem>("set_download_speed_limit", { id, speedLimitKbps }),

  downloadGrabbedLink: (id: string, category?: Category | null) =>
    invoke<DownloadItem>("download_grabbed_link", category ? { id, category } : { id }),
  dismissGrabbedLink: (id: string) => invoke<void>("dismiss_grabbed_link", { id }),
  clearGrabbedLinks: () => invoke<void>("clear_grabbed_links"),
  grabClipboardNow: () => invoke<GrabbedLink[]>("grab_clipboard_now"),
  readClipboardText: () => invoke<string>("read_clipboard_text"),

  getIntegrationStatus: () => invoke<IntegrationStatus>("get_integration_status"),
  installExtensionIntegration: () => invoke<IntegrationStatus>("install_extension_integration"),
  uninstallExtensionIntegration: () => invoke<IntegrationStatus>("uninstall_extension_integration"),
  openBrowserExtensionsPage: (browser: BrowserId) =>
    invoke<void>("open_browser_extensions_page", { browser }),
  openPath: (path: string) => invoke<void>("open_path", { path }),
  revealPath: (path: string) => invoke<void>("reveal_path", { path }),
  openUrl: (url: string) => invoke<void>("open_url", { url }),
  pickFolder: async (defaultPath?: string) => {
    const selected = await openDialog({
      directory: true,
      multiple: false,
      defaultPath: defaultPath || undefined,
    });
    if (!selected) return null;
    return Array.isArray(selected) ? (selected[0] ?? null) : selected;
  },

  checkForUpdate: () => invoke<UpdateCheck>("check_for_update"),
  downloadUpdate: () => invoke<DownloadedUpdate>("download_update"),
  applyUpdate: () => invoke<void>("apply_update"),

  listPendingConfirmations: () => invoke<PendingConfirmation[]>("list_pending_confirmations"),
  prepareDownloadConfirmation: (id: string) =>
    invoke<DownloadConfirmationDetails>("prepare_download_confirmation", { id }),
  confirmPendingDownload: (request: ConfirmDownloadRequest) =>
    invoke<DownloadItem>("confirm_pending_download", { request }),
  cancelPendingDownload: (id: string) => invoke<void>("cancel_pending_download", { id }),
  getCategorySaveDir: (category: Category) =>
    invoke<CategorySaveDir>("get_category_save_dir", { category }),
  getFreeSpace: (path: string) => invoke<number>("get_free_space", { path }),

  onDownloadsUpdated: (cb) => listenEvent<DownloadItem[]>(EVENTS.downloadsUpdated, cb),
  onGrabberUpdated: (cb) => listenEvent<GrabbedLink[]>(EVENTS.grabberUpdated, cb),
  onUpdateProgress: (cb) => listenEvent<UpdateProgress>(EVENTS.updateProgress, cb),
  onUpdateAvailable: (cb) => listenEvent<UpdateInfo>(EVENTS.updateAvailable, cb),
  onNewDownload: (cb) => listenEvent<null>(EVENTS.newDownload, () => cb()),
  onConfirmRequested: (cb) => listenEvent<PendingConfirmation>(EVENTS.confirmRequested, cb),
  onSettingsUpdated: (cb) => listenEvent<Settings>(EVENTS.settingsUpdated, cb),
};

/** The active backend for the current environment. */
export const api: GoliathApi = isTauri ? tauriBackend : mockBackend;

// ── Window controls (Tauri only; no-ops in the browser preview) ─────────────

export const windowControls = {
  async minimize(): Promise<void> {
    if (!isTauri) return;
    await getCurrentWindow().minimize();
  },
  async toggleMaximize(): Promise<void> {
    if (!isTauri) return;
    await getCurrentWindow().toggleMaximize();
  },
  async close(): Promise<void> {
    if (!isTauri) return;
    await getCurrentWindow().close();
  },
  async isMaximized(): Promise<boolean> {
    if (!isTauri) return false;
    return getCurrentWindow().isMaximized();
  },
  async startDragging(): Promise<void> {
    if (!isTauri) return;
    await getCurrentWindow().startDragging();
  },
  async onResized(cb: (maximized: boolean) => void): Promise<UnlistenFn> {
    if (!isTauri) return () => {};
    const win = getCurrentWindow();
    return win.onResized(async () => {
      try {
        cb(await win.isMaximized());
      } catch {
        /* window gone */
      }
    });
  },
};

/** Extract a human-readable message from whatever a rejected command threw. */
export function errorMessage(err: unknown): string {
  if (err == null) return "";
  if (typeof err === "string") return err;
  if (err instanceof Error) return err.message;
  if (typeof err === "object" && "message" in err) return String((err as { message: unknown }).message ?? "");
  return String(err);
}

// Shared contract types between the Goliath frontend and the Tauri backend.
// Field names mirror the JSON boundary (camelCase) defined in docs/SPEC.md §3.

export type Category =
  | "compressed"
  | "programs"
  | "documents"
  | "videos"
  | "audio"
  | "images"
  | "other";

export type DownloadStatus =
  | "queued"
  | "downloading"
  | "paused"
  | "completed"
  | "failed"
  | "cancelled";

export type DownloadSource =
  | "manual"
  | "clipboard"
  | "browser"
  | "extension"
  | "import";

export type Theme = "dark" | "light";
export type AccentColor =
  | "blue"
  | "cyan"
  | "violet"
  | "emerald"
  | "amber"
  | "rose"
  | "monochrome";
export type Language = "en" | "el";

export interface CategoryRule {
  id: string;
  pattern: string;
  category: Category;
  enabled: boolean;
}

export interface Settings {
  language: Language;
  theme: Theme;
  minimalistic: boolean;
  accentColor: AccentColor;
  downloadDir: string;
  organizeByCategory: boolean;
  categoryFolders: Record<Category, string>;
  maxConcurrentDownloads: number;
  connectionsPerDownload: number;
  minSegmentSizeMb: number;
  globalSpeedLimitKbps: number;
  clipboardMonitorEnabled: boolean;
  clipboardAutoDownload: boolean;
  browserCaptureEnabled: boolean;
  browserCaptureAutoStart: boolean;
  closeToTray: boolean;
  launchAtStartup: boolean;
  startMinimized: boolean;
  autoResumeOnStartup: boolean;
  autoCheckUpdates: boolean;
  updateManifestUrl: string;
  customRules: CategoryRule[];
  /** Folders the user chose to remember per category from the download confirmation dialog. */
  rememberedFolders: Partial<Record<Category, string>>;
}

export type SettingsPatch = Partial<Settings>;

export interface SegmentInfo {
  index: number;
  start: number;
  end: number;
  downloaded: number;
  done: boolean;
  active: boolean;
}

export interface DownloadItem {
  id: string;
  url: string;
  finalUrl: string | null;
  filename: string;
  category: Category;
  categoryLocked: boolean;
  savePath: string;
  tempPath: string;
  status: DownloadStatus;
  totalSize: number;
  downloaded: number;
  segments: SegmentInfo[];
  connections: number;
  supportsRanges: boolean;
  resumable: boolean;
  mimeType: string | null;
  error: string | null;
  errorCode: string | null;
  source: DownloadSource;
  referrer: string | null;
  createdAt: number;
  startedAt: number | null;
  completedAt: number | null;
  speedBps: number;
  peakSpeedBps: number;
  avgSpeedBps: number;
  etaSeconds: number | null;
  progress: number;
  /** Per-download speed cap in kilobits/sec (same unit as globalSpeedLimitKbps); 0 = unlimited. */
  speedLimitKbps: number;
  /** Optional user note (set from the download confirmation dialog); null when absent. */
  note: string | null;
}

export type GrabbedLinkSource = "clipboard" | "browser" | "context-menu" | "manual";

export interface GrabbedLink {
  id: string;
  url: string;
  filename: string | null;
  mimeType: string | null;
  size: number | null;
  source: GrabbedLinkSource;
  pageUrl: string | null;
  referrer: string | null;
  createdAt: number;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  defaultDownloadDir: string;
  isPortable: boolean;
  installMode: "installer" | "portable";
  updateManifestUrl: string;
  repoUrl: string;
  platform: string;
  arch: string;
}

export interface UpdateInfo {
  version: string;
  notes: string;
  pubDate: string;
  url: string;
  sha256: string;
  size: number;
  filename: string;
  assetKind: "installer" | "portable";
}

export interface UpdateCheck {
  currentVersion: string;
  latestVersion: string;
  available: boolean;
  update: UpdateInfo | null;
}

export interface DownloadedUpdate {
  path: string;
  version: string;
  sha256: string;
  filename: string;
  assetKind: "installer" | "portable";
}

export interface UpdateProgress {
  downloaded: number;
  total: number;
  speedBps: number;
}

export interface BrowserIntegration {
  browser: "chrome" | "firefox";
  browserFound: boolean;
  browserPath: string | null;
  extensionInstalled: boolean;
  extensionPath: string;
  nativeManifestPath: string;
  nativeManifestRegistered: boolean;
  pinnedId: string;
}

export interface IntegrationStatus {
  installed: boolean;
  hostName: string;
  nativeHostPath: string;
  nativeHostExists: boolean;
  chromeExtensionId: string;
  firefoxExtensionId: string;
  chrome: BrowserIntegration;
  firefox: BrowserIntegration;
}

export interface AddDownloadsRequest {
  urls: string[];
  category?: Category | null;
  referrer?: string | null;
  cookies?: string | null;
  userAgent?: string | null;
  start?: boolean | null;
  source?: DownloadSource | null;
  filename?: string | null;
}

/** A browser-captured download waiting for the user to confirm it (SPEC 1.1.0). */
export interface PendingConfirmation {
  id: string;
  url: string;
  filename: string | null;
  mimeType: string | null;
  size: number | null;
  host: string | null;
  createdAt: number;
}

/** Probe-resolved details for a pending confirmation, shown in the "Download file" dialog. */
export interface DownloadConfirmationDetails {
  id: string;
  url: string;
  finalUrl: string;
  filename: string;
  mimeType: string | null;
  size: number;
  host: string | null;
  resumable: boolean;
  supportsRanges: boolean;
  category: Category;
  saveDir: string;
  freeSpaceBytes: number;
  source: DownloadSource;
}

export interface ConfirmDownloadRequest {
  id: string;
  category: Category;
  saveDir: string;
  ownFolder: boolean;
  rememberFolder: boolean;
  note: string | null;
  start: boolean;
}

export interface CategorySaveDir {
  saveDir: string;
  freeSpaceBytes: number;
}

// ── UI-only types ───────────────────────────────────────────────────────────

export type DownloadFilter = "all" | "active" | "completed" | Category;

export type AppView =
  | { kind: "downloads"; filter: DownloadFilter }
  | { kind: "grabber" }
  | { kind: "extensions" }
  | { kind: "settings" }
  | { kind: "about" };

export type DownloadSort =
  | "newest"
  | "oldest"
  | "nameAsc"
  | "nameDesc"
  | "largest"
  | "progress";

export type ToastKind = "success" | "error" | "info";

export type UnlistenFn = () => void;
export type BrowserId = "chrome" | "firefox";

export type DownloadCommand =
  | "pause"
  | "resume"
  | "retry"
  | "cancel"
  | "start"
  | "remove"
  | "openFile"
  | "reveal";

export type CopyKind = "text" | "url" | "path";

/** Command surface used by the UI — implemented by the Tauri bridge and the browser mock. */
export interface GoliathApi {
  getAppInfo(): Promise<AppInfo>;
  getSettings(): Promise<Settings>;
  updateSettings(patch: SettingsPatch): Promise<Settings>;
  listDownloads(): Promise<DownloadItem[]>;
  listGrabbedLinks(): Promise<GrabbedLink[]>;
  addDownloads(request: AddDownloadsRequest): Promise<DownloadItem[]>;
  startDownload(id: string): Promise<DownloadItem>;
  pauseDownload(id: string): Promise<DownloadItem>;
  resumeDownload(id: string): Promise<DownloadItem>;
  retryDownload(id: string): Promise<DownloadItem>;
  cancelDownload(id: string): Promise<DownloadItem>;
  removeDownload(id: string, deleteFile: boolean): Promise<void>;
  pauseAll(): Promise<void>;
  resumeAll(): Promise<void>;
  clearCompleted(): Promise<void>;
  setDownloadCategory(id: string, category: Category): Promise<DownloadItem>;
  setDownloadSpeedLimit(id: string, speedLimitKbps: number): Promise<DownloadItem>;
  downloadGrabbedLink(id: string, category?: Category | null): Promise<DownloadItem>;
  dismissGrabbedLink(id: string): Promise<void>;
  clearGrabbedLinks(): Promise<void>;
  grabClipboardNow(): Promise<GrabbedLink[]>;
  readClipboardText(): Promise<string>;
  getIntegrationStatus(): Promise<IntegrationStatus>;
  installExtensionIntegration(): Promise<IntegrationStatus>;
  uninstallExtensionIntegration(): Promise<IntegrationStatus>;
  openBrowserExtensionsPage(browser: BrowserId): Promise<void>;
  openPath(path: string): Promise<void>;
  revealPath(path: string): Promise<void>;
  openUrl(url: string): Promise<void>;
  pickFolder(defaultPath?: string): Promise<string | null>;
  checkForUpdate(): Promise<UpdateCheck>;
  downloadUpdate(): Promise<DownloadedUpdate>;
  applyUpdate(): Promise<void>;

  // Download confirmation flow (browser-captured downloads)
  listPendingConfirmations(): Promise<PendingConfirmation[]>;
  prepareDownloadConfirmation(id: string): Promise<DownloadConfirmationDetails>;
  confirmPendingDownload(request: ConfirmDownloadRequest): Promise<DownloadItem>;
  cancelPendingDownload(id: string): Promise<void>;
  getCategorySaveDir(category: Category): Promise<CategorySaveDir>;
  getFreeSpace(path: string): Promise<number>;

  onDownloadsUpdated(cb: (items: DownloadItem[]) => void): Promise<UnlistenFn>;
  onGrabberUpdated(cb: (links: GrabbedLink[]) => void): Promise<UnlistenFn>;
  onUpdateProgress(cb: (progress: UpdateProgress) => void): Promise<UnlistenFn>;
  onUpdateAvailable(cb: (info: UpdateInfo) => void): Promise<UnlistenFn>;
  onNewDownload(cb: () => void): Promise<UnlistenFn>;
  onConfirmRequested(cb: (pending: PendingConfirmation) => void): Promise<UnlistenFn>;
  onSettingsUpdated(cb: (settings: Settings) => void): Promise<UnlistenFn>;
}

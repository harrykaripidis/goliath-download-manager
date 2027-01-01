// Realistic in-browser mock of the Goliath Rust backend.
// Used automatically when the app runs outside Tauri (`npm run dev`), so every
// view and command can be exercised for design review and QA.

import { clamp, hostFromUrl } from "./format";
import { CATEGORIES, DEFAULT_CATEGORY_FOLDERS, guessFilenameFromUrl, sanitizeFilename, suggestCategory } from "./categories";
import { TypedEmitter } from "./events";
import { normalizeUrl } from "./urls";
import type {
  AccentColor,
  AddDownloadsRequest,
  AppInfo,
  BrowserId,
  BrowserIntegration,
  Category,
  CategoryRule,
  CategorySaveDir,
  ConfirmDownloadRequest,
  DownloadConfirmationDetails,
  DownloadItem,
  DownloadSource,
  DownloadStatus,
  DownloadedUpdate,
  GoliathApi,
  GrabbedLink,
  IntegrationStatus,
  Language,
  PendingConfirmation,
  SegmentInfo,
  Settings,
  SettingsPatch,
  Theme,
  UpdateCheck,
  UpdateInfo,
  UpdateProgress,
} from "./types";

// ── Constants ───────────────────────────────────────────────────────────────

const MB = 1024 * 1024;
const SETTINGS_KEY = "goliath.mock.settings.v1";
const TICK_MS = 350;
const TICKER_KEY = "__goliathMockTicker" as const;

const DEFAULT_MANIFEST_URL =
  "https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json";
const REPO_URL = "https://github.com/harrykaripidis/goliath-download-manager";
const DATA_DIR = "C:\\Users\\demo\\AppData\\Roaming\\GoliathDownloadManager";
const DOWNLOAD_DIR = "C:\\Users\\demo\\Downloads";
const HOST_NAME = "com.goliath.download_manager";
const CHROME_EXTENSION_ID = "joeegnkoklflfgmgdmjbedpndolidlob";
const FIREFOX_EXTENSION_ID = "goliath@goliath-download-manager.app";

const APP_INFO: AppInfo = {
  version: "1.2.1",
  dataDir: DATA_DIR,
  defaultDownloadDir: DOWNLOAD_DIR,
  isPortable: false,
  installMode: "installer",
  updateManifestUrl: DEFAULT_MANIFEST_URL,
  repoUrl: REPO_URL,
  platform: "windows",
  arch: "x86_64",
};

const MOCK_UPDATE: UpdateInfo = {
  version: "1.2.1",
  notes:
    "• Smarter work-stealing segmentation for faster large downloads\n• New browser capture rules for video streams\n• Redesigned downloads list with per-segment progress\n• Greek and English interface refinements\n• Faster crash recovery and SHA-256 verified updates",
  pubDate: "2026-12-20T10:00:00Z",
  url: "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.1.0/GoliathDownloadManager-1.1.0-Setup-x64.exe",
  sha256: "9f2c4a7be1d85c3f6a0b9d2e4c7f1a8b3d6e9c0f2a5b8d1e4c7f0a3b6d9e2c5f",
  size: 88_473_600,
  filename: "GoliathDownloadManager-1.1.0-Setup-x64.exe",
  assetKind: "installer",
};

// ── Events ──────────────────────────────────────────────────────────────────

export type MockEvents = {
  "downloads://updated": DownloadItem[];
  "grabber://updated": GrabbedLink[];
  "update://progress": UpdateProgress;
  "update://available": UpdateInfo;
  "ui://new-download": null;
  "confirm://requested": PendingConfirmation;
  "settings://updated": Settings;
};

/** The mock backend plus test/QA helpers that only exist in browser preview mode. */
export type MockBackend = GoliathApi & {
  /** Simulates a browser-captured download arriving and emits `confirm://requested`. */
  simulateBrowserDownload(): Promise<PendingConfirmation>;
};

const emitter = new TypedEmitter<MockEvents>();

// ── Small utilities ─────────────────────────────────────────────────────────

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function uid(): string {
  try {
    if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
      return crypto.randomUUID();
    }
  } catch {
    /* fall through */
  }
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    const r = Math.floor(Math.random() * 16);
    const v = c === "x" ? r : (r & 0x3) | 0x8;
    return v.toString(16);
  });
}

function hashString(input: string): number {
  let hash = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return hash >>> 0;
}

function hash01(input: string): number {
  return (hashString(input) % 100_000) / 100_000;
}

function cloneItem(item: DownloadItem): DownloadItem {
  return { ...item, segments: item.segments.map((s) => ({ ...s })) };
}

function cloneItems(items: DownloadItem[]): DownloadItem[] {
  return items.map(cloneItem);
}

function cloneLink(link: GrabbedLink): GrabbedLink {
  return { ...link };
}

function cloneSettings(s: Settings): Settings {
  return {
    ...s,
    categoryFolders: { ...s.categoryFolders },
    customRules: s.customRules.map((r) => ({ ...r })),
    rememberedFolders: { ...s.rememberedFolders },
  };
}

function storageGet(key: string): string | null {
  try {
    if (typeof localStorage !== "undefined") return localStorage.getItem(key);
  } catch {
    /* storage unavailable */
  }
  return null;
}

function storageSet(key: string, value: string): void {
  try {
    if (typeof localStorage !== "undefined") localStorage.setItem(key, value);
  } catch {
    /* storage unavailable */
  }
}

// ── Settings ────────────────────────────────────────────────────────────────

function defaultSettings(): Settings {
  return {
    language: "en",
    theme: "dark",
    minimalistic: false,
    accentColor: "blue",
    downloadDir: DOWNLOAD_DIR,
    organizeByCategory: true,
    categoryFolders: { ...DEFAULT_CATEGORY_FOLDERS },
    maxConcurrentDownloads: 3,
    connectionsPerDownload: 8,
    minSegmentSizeMb: 1,
    globalSpeedLimitKbps: 0,
    clipboardMonitorEnabled: true,
    clipboardAutoDownload: false,
    browserCaptureEnabled: true,
    browserCaptureAutoStart: true,
    closeToTray: true,
    launchAtStartup: false,
    startMinimized: false,
    autoResumeOnStartup: true,
    autoCheckUpdates: true,
    updateManifestUrl: "",
    customRules: [],
    rememberedFolders: {},
  };
}

function sanitizeRememberedFolders(input: unknown): Partial<Record<Category, string>> {
  const out: Partial<Record<Category, string>> = {};
  if (!input || typeof input !== "object") return out;
  const record = input as Record<string, unknown>;
  for (const category of CATEGORIES) {
    const value = record[category];
    if (typeof value === "string" && value.trim()) out[category] = value.trim();
  }
  return out;
}

function sanitizeRules(input: unknown): CategoryRule[] {
  if (!Array.isArray(input)) return [];
  const rules: CategoryRule[] = [];
  for (const raw of input) {
    if (!raw || typeof raw !== "object") continue;
    const r = raw as Partial<CategoryRule>;
    if (typeof r.pattern !== "string" || !r.pattern.trim()) continue;
    if (!CATEGORIES.includes(r.category as Category)) continue;
    rules.push({
      id: typeof r.id === "string" && r.id ? r.id : uid(),
      pattern: r.pattern.trim(),
      category: r.category as Category,
      enabled: r.enabled !== false,
    });
  }
  return rules;
}

function loadSettings(): Settings {
  const base = defaultSettings();
  const raw = storageGet(SETTINGS_KEY);
  if (!raw) return base;
  try {
    const parsed = JSON.parse(raw) as Partial<Settings>;
    return normalizeSettings({
      ...base,
      ...parsed,
      categoryFolders: { ...base.categoryFolders, ...(parsed.categoryFolders ?? {}) },
      customRules: sanitizeRules(parsed.customRules ?? []),
      rememberedFolders: sanitizeRememberedFolders(parsed.rememberedFolders),
    });
  } catch {
    return base;
  }
}

function normalizeSettings(input: Settings): Settings {
  const next: Settings = { ...input };
  next.language = (next.language === "el" ? "el" : "en") as Language;
  // 1.2.0 stored Minimalistic as a third theme; migrate it to Light + style.
  const legacyMinimalistic = (next.theme as string) === "minimalistic";
  next.theme = (next.theme === "light" || legacyMinimalistic ? "light" : "dark") as Theme;
  next.minimalistic = legacyMinimalistic ? true : Boolean(next.minimalistic);
  const accents: AccentColor[] = ["blue", "cyan", "violet", "emerald", "amber", "rose", "monochrome"];
  next.accentColor = accents.includes(next.accentColor) ? next.accentColor : "blue";
  next.downloadDir = typeof next.downloadDir === "string" && next.downloadDir.trim() ? next.downloadDir.trim() : DOWNLOAD_DIR;
  next.organizeByCategory = Boolean(next.organizeByCategory);
  const folders: Record<Category, string> = { ...DEFAULT_CATEGORY_FOLDERS };
  for (const c of CATEGORIES) {
    const value = next.categoryFolders?.[c];
    folders[c] = typeof value === "string" ? value.trim() : DEFAULT_CATEGORY_FOLDERS[c];
  }
  next.categoryFolders = folders;
  next.maxConcurrentDownloads = Math.round(clamp(Number(next.maxConcurrentDownloads) || 3, 1, 8));
  next.connectionsPerDownload = Math.round(clamp(Number(next.connectionsPerDownload) || 8, 1, 32));
  next.minSegmentSizeMb = clamp(Number(next.minSegmentSizeMb) || 1, 0.25, 64);
  next.globalSpeedLimitKbps = Math.max(0, Math.round(Number(next.globalSpeedLimitKbps) || 0));
  next.clipboardMonitorEnabled = Boolean(next.clipboardMonitorEnabled);
  next.clipboardAutoDownload = Boolean(next.clipboardAutoDownload);
  next.browserCaptureEnabled = Boolean(next.browserCaptureEnabled);
  next.browserCaptureAutoStart = Boolean(next.browserCaptureAutoStart);
  next.closeToTray = Boolean(next.closeToTray);
  next.launchAtStartup = Boolean(next.launchAtStartup);
  next.startMinimized = Boolean(next.startMinimized);
  next.autoResumeOnStartup = Boolean(next.autoResumeOnStartup);
  next.autoCheckUpdates = Boolean(next.autoCheckUpdates);
  next.updateManifestUrl = typeof next.updateManifestUrl === "string" ? next.updateManifestUrl.trim() : "";
  next.customRules = sanitizeRules(next.customRules);
  next.rememberedFolders = sanitizeRememberedFolders(next.rememberedFolders);
  return next;
}

// ── Paths ───────────────────────────────────────────────────────────────────

function joinPath(base: string, ...parts: string[]): string {
  const sep = base.includes("\\") ? "\\" : "/";
  let out = base.replace(/[\\/]+$/, "");
  for (const part of parts) {
    const clean = part.replace(/^[\\/]+|[\\/]+$/g, "");
    if (clean) out += `${sep}${clean}`;
  }
  return out;
}

function splitExtension(filename: string): { stem: string; ext: string } {
  const dot = filename.lastIndexOf(".");
  if (dot <= 0) return { stem: filename, ext: "" };
  return { stem: filename.slice(0, dot), ext: filename.slice(dot) };
}

/** Unique save path for a filename inside an explicit directory. */
function uniqueSavePathInDir(dir: string, filename: string, ignoreId?: string): { savePath: string; tempPath: string } {
  const used = new Set<string>();
  for (const d of downloads) {
    if (d.id === ignoreId) continue;
    used.add(d.savePath.toLowerCase());
    used.add(d.tempPath.toLowerCase());
  }
  const { stem, ext } = splitExtension(filename);
  let candidate = filename;
  let counter = 1;
  while (used.has(joinPath(dir, candidate).toLowerCase())) {
    candidate = `${stem} (${counter})${ext}`;
    counter += 1;
  }
  const savePath = joinPath(dir, candidate);
  return { savePath, tempPath: `${savePath}.goliath.part` };
}

/** Default destination directory for a category according to the download settings. */
function defaultCategoryDir(category: Category): string {
  const folder = settings.categoryFolders[category]?.trim();
  return settings.organizeByCategory && folder ? joinPath(settings.downloadDir, sanitizeFolder(folder)) : settings.downloadDir;
}

/** Destination directory for a category, honouring a folder remembered via the confirmation dialog. */
function categoryDirWithRemembered(category: Category): string {
  const remembered = settings.rememberedFolders?.[category]?.trim();
  return remembered ? remembered : defaultCategoryDir(category);
}

/** Compute the save path (unique against other rows) using current settings. */
function computeSavePath(category: Category, filename: string, ignoreId?: string): { savePath: string; tempPath: string } {
  return uniqueSavePathInDir(defaultCategoryDir(category), filename, ignoreId);
}

function sanitizeFolder(name: string): string {
  return name.replace(/[<>:"/\\|?*\u0000-\u001f]/g, "").replace(/[. ]+$/g, "").trim();
}

// ── Download confirmation (pending browser captures) ────────────────────────

const GIB = 1024 * MB;

/** Deterministic simulated free space (~158–169 GiB) that varies per folder so changes are visible. */
function simulateFreeSpace(path: string): number {
  const key = (path || settings.downloadDir).trim().replace(/[\\/]+$/, "").toLowerCase();
  const variant = (hashString(key) % 12) * GIB;
  return 158 * GIB + variant;
}

const PENDING_POOL: Array<{
  url: string;
  filename: string | null;
  mimeType: string | null;
  size: number | null;
  host: string | null;
}> = [
  {
    url: "https://cdn.example.com/videos/goliath-product-demo-4k.mp4",
    filename: "goliath-product-demo-4k.mp4",
    mimeType: "video/mp4",
    size: 1_284_000_000,
    host: "cdn.example.com",
  },
  {
    url: "https://files.example.org/manuals/network-setup-guide-2026.pdf",
    filename: "network-setup-guide-2026.pdf",
    mimeType: "application/pdf",
    size: 18_400_000,
    host: "files.example.org",
  },
  {
    url: "https://downloads.example.net/apps/photo-studio-pro-2026-win64.exe",
    filename: null,
    mimeType: "application/x-msdownload",
    size: 312_000_000,
    host: "downloads.example.net",
  },
  {
    url: "https://mirror.example.org/archives/design-assets-bundle.zip",
    filename: "design-assets-bundle.zip",
    mimeType: "application/zip",
    size: 486_000_000,
    host: "mirror.example.org",
  },
  {
    url: "https://media.example.com/audio/focus-loops-vol2.mp3",
    filename: "focus-loops-vol2.mp3",
    mimeType: "audio/mpeg",
    size: 96_000_000,
    host: "media.example.com",
  },
  {
    url: "https://images.example.org/photos/archive/aegean-coast-2026-raw.zip",
    filename: "aegean-coast-2026-raw.zip",
    mimeType: "application/zip",
    size: null,
    host: "images.example.org",
  },
];

// ── Seed data ───────────────────────────────────────────────────────────────

interface SeedSpec {
  filename: string;
  url: string;
  category: Category;
  categoryLocked?: boolean;
  status: DownloadStatus;
  totalSize?: number;
  progress?: number;
  connections?: number;
  supportsRanges?: boolean;
  source: DownloadSource;
  mimeType?: string | null;
  error?: string | null;
  errorCode?: string | null;
  speedBps?: number;
  peakSpeedBps?: number;
  avgSpeedBps?: number;
  ageMs: number;
  startedAfterMs?: number;
  completedAfterMs?: number;
  referrer?: string | null;
  segmentsBuilt?: boolean;
  speedLimitKbps?: number;
}

function makeSegments(
  totalSize: number,
  count: number,
  progress: number,
  active: boolean,
  finished = false,
): SegmentInfo[] {
  if (totalSize <= 0) return [];
  const n = Math.max(1, Math.min(count, Math.max(1, Math.floor(totalSize / (256 * 1024)))));
  const base = Math.floor(totalSize / n);
  const segments: SegmentInfo[] = [];
  for (let i = 0; i < n; i += 1) {
    const start = i * base;
    const end = i === n - 1 ? totalSize : start + base;
    const size = end - start;
    let p: number;
    if (finished) {
      p = 1;
    } else {
      // Slight realistic spread around the overall progress (work stealing).
      const wave = Math.sin((i + 1) * 1.73 + progress * 11) * 0.09 + (((i % 4) - 1.5) * 0.035);
      p = clamp(progress + wave, 0.01, 0.98);
    }
    const downloaded = Math.round(size * p);
    const done = finished || downloaded >= size;
    segments.push({
      index: i,
      start,
      end,
      downloaded,
      done,
      active: active && !done,
    });
  }
  return segments;
}

function seedDownloads(): DownloadItem[] {
  const now = Date.now();
  const specs: SeedSpec[] = [
    {
      filename: "project-atlas-4.2.0-win64.zip",
      url: "https://cdn.example.com/releases/atlas/project-atlas-4.2.0-win64.zip",
      category: "compressed",
      status: "downloading",
      totalSize: 1_331_200_000,
      progress: 0.46,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      mimeType: "application/zip",
      speedBps: 4_980_000,
      peakSpeedBps: 6_420_000,
      avgSpeedBps: 4_310_000,
      ageMs: 4 * 60_000,
      startedAfterMs: 10_000,
      referrer: "https://news.example.org/atlas-release",
    },
    {
      filename: "Design_Sprint_Recording.mp4",
      url: "https://videos.example.org/recordings/2026/Design_Sprint_Recording.mp4",
      category: "videos",
      status: "downloading",
      totalSize: 2_870_000_000,
      progress: 0.27,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      mimeType: "video/mp4",
      speedBps: 6_140_000,
      peakSpeedBps: 7_850_000,
      avgSpeedBps: 5_720_000,
      ageMs: 11 * 60_000,
      startedAfterMs: 20_000,
    },
    {
      filename: "Blender-4.5.2-windows-x64.msi",
      url: "https://mirror.example.net/blender/release/Blender-4.5.2-windows-x64.msi",
      category: "programs",
      status: "downloading",
      totalSize: 1_020_000_000,
      progress: 0.58,
      connections: 8,
      supportsRanges: true,
      source: "manual",
      mimeType: "application/x-msi",
      speedBps: 4_360_000,
      peakSpeedBps: 6_900_000,
      avgSpeedBps: 5_010_000,
      ageMs: 16 * 60_000,
      startedAfterMs: 15_000,
    },
    {
      filename: "Annual_Report_2026.pdf",
      url: "https://files.example.com/reports/Annual_Report_2026.pdf",
      category: "documents",
      status: "queued",
      source: "clipboard",
      mimeType: "application/pdf",
      connections: 8,
      supportsRanges: true,
      ageMs: 18 * 60_000,
    },
    {
      filename: "ubuntu-24.04.3-desktop-amd64.iso",
      url: "https://releases.example.org/ubuntu/24.04.3/ubuntu-24.04.3-desktop-amd64.iso",
      category: "compressed",
      status: "paused",
      totalSize: 5_880_000_000,
      progress: 0.42,
      connections: 8,
      supportsRanges: true,
      source: "manual",
      mimeType: "application/x-iso9660-image",
      peakSpeedBps: 9_120_000,
      avgSpeedBps: 6_280_000,
      ageMs: 62 * 60_000,
      startedAfterMs: 8_000,
      // Non-preset per-download cap (3 Mbps) so the custom option is demoed.
      speedLimitKbps: 3072,
    },
    {
      filename: "Wallpaper_Mega_Pack.rar",
      url: "https://downloads.example.org/wallpapers/Wallpaper_Mega_Pack.rar",
      category: "compressed",
      status: "cancelled",
      totalSize: 0,
      progress: 0,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      ageMs: 3 * 3_600_000,
    },
    {
      filename: "Legacy_Installer_v2.exe",
      url: "https://old.example.net/setup/Legacy_Installer_v2.exe",
      category: "programs",
      status: "failed",
      totalSize: 86_400_000,
      progress: 0.18,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      mimeType: "application/x-msdownload",
      errorCode: "network",
      error: "Connection reset by peer while reading the response body",
      peakSpeedBps: 3_100_000,
      avgSpeedBps: 1_450_000,
      ageMs: 5 * 3_600_000,
      startedAfterMs: 5_000,
    },
    {
      filename: "Model_Weights_Checkpoint.pt",
      url: "https://datasets.example.org/atlas/Model_Weights_Checkpoint.pt",
      category: "other",
      status: "completed",
      totalSize: 734_003_200,
      progress: 1,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      mimeType: "application/octet-stream",
      peakSpeedBps: 11_400_000,
      avgSpeedBps: 8_620_000,
      ageMs: 7 * 3_600_000,
      startedAfterMs: 4_000,
      completedAfterMs: 89_000,
    },
    {
      filename: "Ambient_Sessions_Vol2.mp3",
      url: "https://media.example.com/audio/Ambient_Sessions_Vol2.mp3",
      category: "audio",
      status: "completed",
      totalSize: 101_000_000,
      progress: 1,
      connections: 8,
      supportsRanges: true,
      source: "manual",
      mimeType: "audio/mpeg",
      peakSpeedBps: 8_400_000,
      avgSpeedBps: 6_950_000,
      ageMs: 26 * 3_600_000,
      startedAfterMs: 3_000,
      completedAfterMs: 16_000,
    },
    {
      filename: "Santorini_Sunset_4K.jpg",
      url: "https://images.example.org/gallery/Santorini_Sunset_4K.jpg",
      category: "images",
      categoryLocked: true,
      status: "completed",
      totalSize: 19_503_100,
      progress: 1,
      connections: 8,
      supportsRanges: true,
      source: "browser",
      mimeType: "image/jpeg",
      peakSpeedBps: 7_200_000,
      avgSpeedBps: 5_600_000,
      ageMs: 29 * 3_600_000,
      startedAfterMs: 2_000,
      completedAfterMs: 3_600,
    },
    {
      filename: "Modular_Synth_Workshop.mkv",
      url: "https://videos.example.org/workshops/Modular_Synth_Workshop.mkv",
      category: "videos",
      status: "completed",
      totalSize: 1_240_000_000,
      progress: 1,
      connections: 8,
      supportsRanges: true,
      source: "manual",
      mimeType: "video/x-matroska",
      peakSpeedBps: 12_100_000,
      avgSpeedBps: 9_350_000,
      ageMs: 2 * 86_400_000,
      startedAfterMs: 6_000,
      completedAfterMs: 132_000,
    },
    {
      filename: "Goliath_Brand_Guidelines.pdf",
      url: "https://files.example.com/brand/Goliath_Brand_Guidelines.pdf",
      category: "documents",
      status: "completed",
      totalSize: 12_400_000,
      progress: 1,
      connections: 4,
      supportsRanges: false,
      source: "manual",
      mimeType: "application/pdf",
      peakSpeedBps: 4_800_000,
      avgSpeedBps: 3_900_000,
      ageMs: 3 * 86_400_000,
      startedAfterMs: 2_000,
      completedAfterMs: 3_200,
    },
  ];

  const items: DownloadItem[] = [];
  for (const spec of specs) {
    const totalSize = spec.totalSize ?? 0;
    const finished = spec.status === "completed";
    // Completed range downloads keep their finished segment map, just like the
    // real backend persists it; single-stream completions have no ranges.
    const building =
      spec.status === "downloading" ||
      spec.status === "paused" ||
      spec.status === "failed" ||
      (finished && spec.supportsRanges !== false);
    const segments = building
      ? makeSegments(totalSize, spec.connections ?? 8, spec.progress ?? 0, spec.status === "downloading", finished)
      : [];
    let downloaded: number;
    if (finished) downloaded = totalSize;
    else if (building) downloaded = segments.reduce((sum, s) => sum + s.downloaded, 0);
    else downloaded = 0;
    const progress = totalSize > 0 ? clamp(downloaded / totalSize, 0, 1) : 0;
    const createdAt = now - spec.ageMs;
    const startedAt = spec.startedAfterMs != null ? createdAt + spec.startedAfterMs : null;
    const completedAt =
      finished && spec.completedAfterMs != null ? createdAt + spec.startedAfterMs! + spec.completedAfterMs : null;
    const folder = settings.categoryFolders[spec.category];
    const savePath = joinPath(
      settings.downloadDir,
      settings.organizeByCategory ? folder : "",
      spec.filename,
    );
    items.push({
      id: uid(),
      url: spec.url,
      finalUrl: spec.url,
      filename: spec.filename,
      category: spec.category,
      categoryLocked: spec.categoryLocked ?? false,
      savePath,
      tempPath: `${savePath}.goliath.part`,
      status: spec.status,
      totalSize,
      downloaded,
      segments,
      connections: spec.connections ?? 8,
      supportsRanges: spec.supportsRanges ?? true,
      resumable: spec.supportsRanges ?? true,
      mimeType: spec.mimeType ?? null,
      error: spec.error ?? null,
      errorCode: spec.errorCode ?? null,
      source: spec.source,
      referrer: spec.referrer ?? null,
      createdAt,
      startedAt,
      completedAt,
      speedBps: spec.status === "downloading" ? (spec.speedBps ?? 0) : 0,
      peakSpeedBps: spec.peakSpeedBps ?? 0,
      avgSpeedBps: spec.avgSpeedBps ?? 0,
      etaSeconds: null,
      progress,
      speedLimitKbps: spec.speedLimitKbps ?? 0,
      note: null,
    });

    if (spec.status === "downloading") {
      const item = items[items.length - 1];
      baseSpeeds.set(item.id, spec.speedBps ?? 4 * MB);
      const elapsedSec = item.peakSpeedBps > 0 ? Math.max(1, downloaded / Math.max(1, item.avgSpeedBps)) : 1;
      activeMs.set(item.id, elapsedSec * 1000);
      const speed = item.speedBps > 0 ? item.speedBps : 1;
      item.etaSeconds = totalSize > downloaded ? (totalSize - downloaded) / speed : null;
    }
    if (finished || spec.status === "failed" || spec.status === "paused") {
      // Seed the accumulated active time from the reported average speed.
      activeMs.set(items[items.length - 1].id, downloaded > 0 && (spec.avgSpeedBps ?? 0) > 0 ? (downloaded / (spec.avgSpeedBps as number)) * 1000 : 0);
    }
  }
  return items.sort((a, b) => b.createdAt - a.createdAt);
}

function seedGrabbedLinks(): GrabbedLink[] {
  const now = Date.now();
  return [
    {
      id: uid(),
      url: "https://cdn.example.com/videos/product-launch-keynote-2026.mp4",
      filename: "product-launch-keynote-2026.mp4",
      mimeType: "video/mp4",
      size: 428_000_000,
      source: "browser",
      pageUrl: "https://news.example.org/launch-keynote",
      referrer: "https://news.example.org/launch-keynote",
      createdAt: now - 2 * 60_000,
    },
    {
      id: uid(),
      url: "https://downloads.example.org/tools/office-suite-2026-setup.exe",
      filename: "office-suite-2026-setup.exe",
      mimeType: "application/x-msdownload",
      size: 96_500_000,
      source: "clipboard",
      pageUrl: null,
      referrer: null,
      createdAt: now - 14 * 60_000,
    },
    {
      id: uid(),
      url: "https://files.example.net/design/mockups/holiday-campaign-assets.zip",
      filename: "holiday-campaign-assets.zip",
      mimeType: "application/zip",
      size: 58_200_000,
      source: "context-menu",
      pageUrl: "https://studio.example.net/projects/holiday-campaign",
      referrer: "https://studio.example.net/projects/holiday-campaign",
      createdAt: now - 38 * 60_000,
    },
    {
      id: uid(),
      url: "https://media.example.com/audio/podcast-episode-42.mp3",
      filename: null,
      mimeType: "audio/mpeg",
      size: null,
      source: "clipboard",
      pageUrl: null,
      referrer: null,
      createdAt: now - 75 * 60_000,
    },
  ];
}

// ── Module state ────────────────────────────────────────────────────────────

let settings: Settings = loadSettings();
let downloads: DownloadItem[] = [];
let grabbed: GrabbedLink[] = [];
let pendingConfirmations: PendingConfirmation[] = [];
const preparedConfirmations = new Map<string, DownloadConfirmationDetails>();
let pendingPoolIndex = 0;
let integrationInstalled = false;
let tickerId: ReturnType<typeof setInterval> | null = null;
let lastTickAt = Date.now();
let clipboardPoolIndex = 0;
let updateDownloadPromise: Promise<DownloadedUpdate> | null = null;
let downloadedUpdateInfo: DownloadedUpdate | null = null;
const activeMs = new Map<string, number>();
const baseSpeeds = new Map<string, number>();

function resetState(): void {
  settings = loadSettings();
  downloads = seedDownloads();
  grabbed = seedGrabbedLinks();
  pendingConfirmations = [];
  preparedConfirmations.clear();
  pendingPoolIndex = 0;
  integrationInstalled = false;
  clipboardPoolIndex = 0;
  downloadedUpdateInfo = null;
  updateDownloadPromise = null;
  lastTickAt = Date.now();
}

resetState();

// ── Scheduling & simulation ─────────────────────────────────────────────────

function estimateSize(url: string): number {
  return Math.round((28 + hash01(`${url}#size`) * 420) * MB);
}

function estimateBaseSpeed(item: DownloadItem): number {
  const conn = clamp(item.connections || settings.connectionsPerDownload || 8, 1, 32);
  const connFactor = 0.45 + 0.55 * Math.min(1, conn / 8);
  return (2.1 + hash01(`${item.url}#speed`) * 5.6) * MB * connFactor;
}

function emitDownloads(): void {
  downloads.sort((a, b) => b.createdAt - a.createdAt);
  emitter.emit("downloads://updated", cloneItems(downloads));
}

function emitGrabber(): void {
  grabbed.sort((a, b) => b.createdAt - a.createdAt);
  emitter.emit("grabber://updated", grabbed.map(cloneLink));
}

function ensureTicker(): void {
  if (tickerId != null || typeof window === "undefined") return;
  tickerId = window.setInterval(tick, TICK_MS);
  lastTickAt = Date.now();
}

function beginDownloading(item: DownloadItem, now: number): void {
  const connections = Math.round(clamp(settings.connectionsPerDownload, 1, 32));
  item.connections = connections;
  item.supportsRanges = true;
  item.resumable = true;
  if (item.totalSize <= 0) {
    item.totalSize = estimateSize(item.url);
  }
  if (!item.segments.length) {
    const minSegBytes = Math.max(settings.minSegmentSizeMb * MB, 256 * 1024);
    const n = Math.round(clamp(Math.floor(item.totalSize / minSegBytes), 1, connections));
    const base = Math.floor(item.totalSize / n);
    item.segments = Array.from({ length: n }, (_, i) => ({
      index: i,
      start: i * base,
      end: i === n - 1 ? item.totalSize : (i + 1) * base,
      downloaded: 0,
      done: false,
      active: true,
    }));
  } else {
    item.segments = item.segments.map((s) => ({
      ...s,
      active: !s.done && s.downloaded < s.end - s.start,
    }));
    if (!item.segments.some((s) => s.active)) {
      // All segments done but the file wasn't finalized — restart cleanly.
      item.segments = [];
      item.downloaded = 0;
      beginDownloading(item, now);
      return;
    }
  }
  item.status = "downloading";
  item.startedAt = item.startedAt ?? now;
  item.completedAt = null;
  item.error = null;
  item.errorCode = null;
  if (!baseSpeeds.has(item.id)) baseSpeeds.set(item.id, estimateBaseSpeed(item));
  if (!activeMs.has(item.id)) {
    const seeded = item.avgSpeedBps > 0 && item.downloaded > 0 ? (item.downloaded / item.avgSpeedBps) * 1000 : 0;
    activeMs.set(item.id, seeded);
  }
  if (item.speedBps <= 0) item.speedBps = baseSpeeds.get(item.id) ?? estimateBaseSpeed(item);
  const perLimitBps = item.speedLimitKbps > 0 ? (item.speedLimitKbps * 1024) / 8 : 0;
  if (perLimitBps > 0) item.speedBps = Math.min(item.speedBps, Math.round(perLimitBps));
  const speed = item.speedBps;
  item.etaSeconds = item.totalSize > item.downloaded && speed > 0 ? (item.totalSize - item.downloaded) / speed : null;
}

function promoteQueued(now: number): boolean {
  const maxConc = Math.round(clamp(settings.maxConcurrentDownloads, 1, 8));
  let active = downloads.filter((d) => d.status === "downloading").length;
  if (active >= maxConc) return false;
  const queued = downloads.filter((d) => d.status === "queued").sort((a, b) => a.createdAt - b.createdAt);
  let changed = false;
  for (const item of queued) {
    if (active >= maxConc) break;
    beginDownloading(item, now);
    active += 1;
    changed = true;
  }
  return changed;
}

function tick(): void {
  const now = Date.now();
  const dt = Math.min(1, Math.max(0.05, (now - lastTickAt) / 1000));
  lastTickAt = now;

  let changed = promoteQueued(now);
  const downloading = downloads.filter((d) => d.status === "downloading");

  if (downloading.length > 0) {
    changed = true;
    const targets = new Map<string, number>();
    let totalTarget = 0;
    for (const d of downloading) {
      const base = baseSpeeds.get(d.id) ?? estimateBaseSpeed(d);
      const jitter = 0.86 + Math.random() * 0.28;
      const target = Math.max(96 * 1024, d.speedBps > 0 ? d.speedBps * 0.55 + base * jitter * 0.45 : base * jitter);
      targets.set(d.id, target);
      totalTarget += target;
    }
    const limitBps = settings.globalSpeedLimitKbps > 0 ? (settings.globalSpeedLimitKbps * 1024) / 8 : 0;
    const scale = limitBps > 0 && totalTarget > limitBps ? limitBps / totalTarget : 1;

    for (const d of downloading) {
      if (d.status !== "downloading") continue;
      const globalSpeed = (targets.get(d.id) ?? 0) * scale;
      // Per-download cap (kilobits/sec → bytes/sec), applied on top of the global limit.
      const perLimitBps = d.speedLimitKbps > 0 ? (d.speedLimitKbps * 1024) / 8 : 0;
      const speed = perLimitBps > 0 ? Math.min(globalSpeed, perLimitBps) : globalSpeed;
      let bytesLeft = speed * dt;

      let actives = d.segments.filter((s) => s.active && s.downloaded < s.end - s.start);
      if (d.totalSize > 0 && actives.length === 0) {
        completeDownload(d, now);
        continue;
      }
      for (let guard = 0; guard < 4 && bytesLeft > 0 && actives.length > 0; guard += 1) {
        const weights = actives.map((s) => Math.max(1, s.end - s.start - s.downloaded) * (0.7 + Math.random() * 0.6));
        const sum = weights.reduce((a, b) => a + b, 0);
        let used = 0;
        for (let i = 0; i < actives.length && bytesLeft > 0; i += 1) {
          const seg = actives[i];
          const remaining = seg.end - seg.start - seg.downloaded;
          if (remaining <= 0) {
            seg.done = true;
            seg.active = false;
            continue;
          }
          let add = Math.min(remaining, Math.floor(bytesLeft * (weights[i] / sum)));
          if (add <= 0 && bytesLeft >= 1) add = Math.min(remaining, 1);
          if (add > 0) {
            seg.downloaded += add;
            used += add;
            seg.done = seg.downloaded >= seg.end - seg.start;
            if (!seg.done) seg.active = true;
            else seg.active = false;
          }
        }
        bytesLeft -= used;
        actives = actives.filter((s) => s.active && s.downloaded < s.end - s.start);
        if (used === 0) break;
      }

      d.downloaded = d.segments.reduce((sum, s) => sum + s.downloaded, 0);
      d.speedBps = Math.round(speed);
      d.peakSpeedBps = Math.max(d.peakSpeedBps, d.speedBps);
      activeMs.set(d.id, (activeMs.get(d.id) ?? 0) + dt * 1000);
      const elapsedSec = Math.max(0.4, (activeMs.get(d.id) ?? 0) / 1000);
      d.avgSpeedBps = Math.round(d.downloaded / elapsedSec);

      if (d.totalSize > 0) {
        d.progress = clamp(d.downloaded / d.totalSize, 0, 1);
        const remaining = d.totalSize - d.downloaded;
        if (remaining <= 0) {
          completeDownload(d, now);
        } else {
          d.etaSeconds = speed > 0 ? remaining / speed : null;
        }
      } else {
        d.etaSeconds = null;
      }
    }
    if (promoteQueued(now)) changed = true;
  }

  if (changed) emitDownloads();
}

function completeDownload(item: DownloadItem, now: number): void {
  item.segments = item.segments.map((s) => ({
    ...s,
    downloaded: s.end - s.start,
    done: true,
    active: false,
  }));
  item.downloaded = item.totalSize;
  item.progress = 1;
  item.status = "completed";
  item.completedAt = now;
  item.speedBps = 0;
  item.etaSeconds = null;
  item.error = null;
  item.errorCode = null;
  baseSpeeds.delete(item.id);
}

function startTickerIfNeeded(): void {
  ensureTicker();
}

// ── Internal mutation helpers ───────────────────────────────────────────────

function findItem(id: string): DownloadItem {
  const item = downloads.find((d) => d.id === id);
  if (!item) throw new Error("not_found: download does not exist");
  return item;
}

function resetForRestart(item: DownloadItem): void {
  item.downloaded = 0;
  item.totalSize = 0;
  item.progress = 0;
  item.segments = [];
  item.speedBps = 0;
  item.peakSpeedBps = 0;
  item.avgSpeedBps = 0;
  item.etaSeconds = null;
  item.startedAt = null;
  item.completedAt = null;
  item.error = null;
  item.errorCode = null;
  activeMs.set(item.id, 0);
  baseSpeeds.delete(item.id);
}

function pauseItemInternal(item: DownloadItem): boolean {
  if (item.status !== "downloading" && item.status !== "queued") return false;
  item.status = "paused";
  item.speedBps = 0;
  item.etaSeconds = null;
  item.segments = item.segments.map((s) => ({ ...s, active: false }));
  return true;
}

function cancelItemInternal(item: DownloadItem): void {
  resetForRestart(item);
  item.status = "cancelled";
}

function createDownloadFromUrl(
  rawUrl: string,
  options: {
    category?: Category | null;
    filename?: string | null;
    source?: DownloadSource | null;
    start?: boolean;
    referrer?: string | null;
    knownSize?: number | null;
    mimeType?: string | null;
    userAgent?: string | null;
    note?: string | null;
  },
): DownloadItem | null {
  const url = normalizeUrl(rawUrl);
  if (!url) return null;
  const guessed = options.filename ? sanitizeFilename(options.filename) : null;
  const filename = guessed ?? guessFilenameFromUrl(url) ?? `${hostFromUrl(url).split(".")[0] || "file"}-download.bin`;
  const category: Category =
    options.category && CATEGORIES.includes(options.category)
      ? options.category
      : suggestCategory({ url, filename, mimeType: options.mimeType, rules: settings.customRules });
  const { savePath, tempPath } = computeSavePath(category, filename);
  const knownSize = options.knownSize && options.knownSize > 0 ? options.knownSize : 0;
  const item: DownloadItem = {
    id: uid(),
    url,
    finalUrl: url,
    filename,
    category,
    categoryLocked: Boolean(options.category),
    savePath,
    tempPath,
    status: options.start === false ? "paused" : "queued",
    totalSize: knownSize,
    downloaded: 0,
    segments: [],
    connections: Math.round(clamp(settings.connectionsPerDownload, 1, 32)),
    supportsRanges: true,
    resumable: true,
    mimeType: options.mimeType ?? null,
    error: null,
    errorCode: null,
    source: options.source ?? "manual",
    referrer: options.referrer ?? null,
    createdAt: Date.now(),
    startedAt: null,
    completedAt: null,
    speedBps: 0,
    peakSpeedBps: 0,
    avgSpeedBps: 0,
    etaSeconds: null,
    progress: 0,
    speedLimitKbps: 0,
    note: options.note && options.note.trim() ? options.note.trim() : null,
  };
  downloads.push(item);
  return item;
}

function isActiveDuplicate(url: string): boolean {
  return downloads.some(
    (d) => d.url === url && (d.status === "queued" || d.status === "downloading" || d.status === "paused"),
  );
}

// ── Clipboard / grabber ─────────────────────────────────────────────────────

const CLIPBOARD_POOL: Array<{ url: string; filename: string | null; mimeType: string | null; size: number | null; pageUrl: string | null }> = [
  {
    url: "https://cdn.example.org/software/photo-editor-pro-2026.dmg",
    filename: "photo-editor-pro-2026.dmg",
    mimeType: "application/x-apple-diskimage",
    size: 312_000_000,
    pageUrl: null,
  },
  {
    url: "https://files.example.com/books/greek-islands-travel-guide.pdf",
    filename: "greek-islands-travel-guide.pdf",
    mimeType: "application/pdf",
    size: 42_800_000,
    pageUrl: null,
  },
  {
    url: "https://cdn.example.com/music/summer-playlist-mix.mp3",
    filename: "summer-playlist-mix.mp3",
    mimeType: "audio/mpeg",
    size: 84_600_000,
    pageUrl: null,
  },
  {
    url: "https://downloads.example.net/games/retro-arcade-collection.zip",
    filename: "retro-arcade-collection.zip",
    mimeType: "application/zip",
    size: 1_280_000_000,
    pageUrl: null,
  },
  {
    url: "https://videos.example.org/tutorials/rust-for-beginners-ep12.mp4",
    filename: "rust-for-beginners-ep12.mp4",
    mimeType: "video/mp4",
    size: 268_000_000,
    pageUrl: "https://videos.example.org/tutorials/rust-for-beginners",
  },
];

async function readBrowserClipboard(): Promise<string | null> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard && typeof navigator.clipboard.readText === "function") {
      return await navigator.clipboard.readText();
    }
  } catch {
    /* permission denied or insecure context */
  }
  return null;
}

function extractUrlsFromText(text: string): string[] {
  const found: string[] = [];
  for (const token of text.split(/\s+/)) {
    const normalized = normalizeUrl(token);
    if (normalized && !found.includes(normalized)) found.push(normalized);
  }
  return found;
}

function addGrabbedCandidate(candidate: {
  url: string;
  filename?: string | null;
  mimeType?: string | null;
  size?: number | null;
  pageUrl?: string | null;
}): { link: GrabbedLink | null; download: DownloadItem | null } {
  const url = normalizeUrl(candidate.url);
  if (!url) return { link: null, download: null };
  if (grabbed.some((g) => g.url === url) || isActiveDuplicate(url)) return { link: null, download: null };
  const filename = candidate.filename ?? guessFilenameFromUrl(url);
  if (settings.clipboardAutoDownload) {
    const download = createDownloadFromUrl(url, {
      filename,
      source: "clipboard",
      start: true,
      knownSize: candidate.size ?? null,
      mimeType: candidate.mimeType ?? null,
    });
    return { link: null, download };
  }
  const link: GrabbedLink = {
    id: uid(),
    url,
    filename: filename ?? null,
    mimeType: candidate.mimeType ?? null,
    size: candidate.size ?? null,
    source: "clipboard",
    pageUrl: candidate.pageUrl ?? null,
    referrer: candidate.pageUrl ?? null,
    createdAt: Date.now(),
  };
  grabbed.push(link);
  return { link, download: null };
}

// ── Update simulation ───────────────────────────────────────────────────────

async function simulateUpdateDownload(): Promise<DownloadedUpdate> {
  if (downloadedUpdateInfo) return { ...downloadedUpdateInfo };
  if (updateDownloadPromise) return updateDownloadPromise;

  updateDownloadPromise = (async () => {
    const total = MOCK_UPDATE.size;
    const durationMs = 3600;
    const steps = 30;
    const stepMs = durationMs / steps;
    let downloaded = 0;
    for (let i = 1; i <= steps; i += 1) {
      await delay(stepMs);
      const prev = downloaded;
      downloaded = i === steps ? total : Math.min(total, Math.round(total * (i / steps)));
      const speedBps = Math.round(((downloaded - prev) / stepMs) * 1000);
      emitter.emit("update://progress", { downloaded, total, speedBps });
    }
    const result: DownloadedUpdate = {
      path: joinPath(DATA_DIR, "updates", `update-${MOCK_UPDATE.version}.exe`),
      version: MOCK_UPDATE.version,
      sha256: MOCK_UPDATE.sha256,
      filename: MOCK_UPDATE.filename,
      assetKind: MOCK_UPDATE.assetKind,
    };
    downloadedUpdateInfo = result;
    updateDownloadPromise = null;
    return { ...result };
  })();

  try {
    return await updateDownloadPromise;
  } catch (err) {
    updateDownloadPromise = null;
    throw err;
  }
}

// ── Integration status ──────────────────────────────────────────────────────

function browserIntegration(browser: BrowserId): BrowserIntegration {
  const isChrome = browser === "chrome";
  return {
    browser,
    browserFound: true,
    browserPath: isChrome
      ? "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"
      : "C:\\Program Files\\Mozilla Firefox\\firefox.exe",
    extensionInstalled: integrationInstalled,
    extensionPath: joinPath(DATA_DIR, "extensions", browser),
    nativeManifestPath: joinPath(DATA_DIR, "native-host", `${HOST_NAME}.${browser}.json`),
    nativeManifestRegistered: integrationInstalled,
    pinnedId: isChrome ? CHROME_EXTENSION_ID : FIREFOX_EXTENSION_ID,
  };
}

function integrationStatus(): IntegrationStatus {
  return {
    installed: integrationInstalled,
    hostName: HOST_NAME,
    nativeHostPath: "C:\\Program Files\\Goliath Download Manager\\goliath-native-host.exe",
    nativeHostExists: true,
    chromeExtensionId: CHROME_EXTENSION_ID,
    firefoxExtensionId: FIREFOX_EXTENSION_ID,
    chrome: browserIntegration("chrome"),
    firefox: browserIntegration("firefox"),
  };
}

// ── Confirmation helpers ────────────────────────────────────────────────────

function buildConfirmationDetails(pending: PendingConfirmation): DownloadConfirmationDetails {
  const url = normalizeUrl(pending.url) ?? pending.url;
  const filename = sanitizeFilename(
    pending.filename ?? guessFilenameFromUrl(url) ?? `${hostFromUrl(url).split(".")[0] || "file"}-download.bin`,
  );
  const size = pending.size && pending.size > 0 ? pending.size : estimateSize(url);
  const mimeType = pending.mimeType ?? null;
  const host = pending.host ?? (hostFromUrl(url) || null);
  const category = suggestCategory({ url, filename, mimeType, rules: settings.customRules });
  const saveDir = categoryDirWithRemembered(category);
  return {
    id: pending.id,
    url,
    finalUrl: url,
    filename,
    mimeType,
    size,
    host,
    resumable: true,
    supportsRanges: true,
    category,
    saveDir,
    freeSpaceBytes: simulateFreeSpace(saveDir),
    source: "browser",
  };
}

function emitSettingsChanged(): void {
  emitter.emit("settings://updated", cloneSettings(settings));
}

// ── Mock backend implementation ─────────────────────────────────────────────

export const mockBackend: MockBackend = {
  async getAppInfo() {
    await delay(40);
    return { ...APP_INFO };
  },

  async getSettings() {
    await delay(30);
    return cloneSettings(settings);
  },

  async updateSettings(patch: SettingsPatch) {
    await delay(90);
    const merged: Settings = {
      ...settings,
      ...patch,
      categoryFolders: patch.categoryFolders
        ? { ...settings.categoryFolders, ...patch.categoryFolders }
        : { ...settings.categoryFolders },
      customRules: patch.customRules ? patch.customRules.map((r) => ({ ...r })) : settings.customRules.map((r) => ({ ...r })),
      rememberedFolders: patch.rememberedFolders ? { ...patch.rememberedFolders } : { ...settings.rememberedFolders },
    };
    settings = normalizeSettings(merged);
    storageSet(SETTINGS_KEY, JSON.stringify(settings));
    if (promoteQueued(Date.now())) emitDownloads();
    // Re-apply per-download connection counts live for paused/queued rows.
    if (patch.connectionsPerDownload != null) {
      for (const d of downloads) {
        if (d.status === "queued" || d.status === "paused") {
          d.connections = settings.connectionsPerDownload;
        }
      }
    }
    emitSettingsChanged();
    return cloneSettings(settings);
  },

  async listDownloads() {
    downloads.sort((a, b) => b.createdAt - a.createdAt);
    return cloneItems(downloads);
  },

  async listGrabbedLinks() {
    grabbed.sort((a, b) => b.createdAt - a.createdAt);
    return grabbed.map(cloneLink);
  },

  async addDownloads(request: AddDownloadsRequest) {
    await delay(260);
    const incoming = Array.isArray(request.urls) ? request.urls : [];
    const batchSeen = new Set<string>();
    const created: DownloadItem[] = [];
    let hadValidUrl = false;

    for (const raw of incoming) {
      const url = normalizeUrl(raw);
      if (!url) continue;
      hadValidUrl = true;
      if (batchSeen.has(url)) continue;
      batchSeen.add(url);
      if (isActiveDuplicate(url)) continue;
      const customName = incoming.length === 1 && request.filename ? request.filename : null;
      const item = createDownloadFromUrl(url, {
        category: request.category ?? null,
        filename: customName,
        source: request.source ?? "manual",
        start: request.start !== false,
        referrer: request.referrer ?? null,
        userAgent: request.userAgent ?? null,
      });
      if (item) created.push(item);
    }

    if (!hadValidUrl && incoming.length > 0) throw new Error("invalid_url");
    if (created.length === 0) throw new Error("duplicate");

    promoteQueued(Date.now());
    emitDownloads();
    startTickerIfNeeded();
    return cloneItems(created).sort((a, b) => b.createdAt - a.createdAt);
  },

  async startDownload(id: string) {
    const item = findItem(id);
    if (item.status === "cancelled") resetForRestart(item);
    if (item.status === "paused" || item.status === "failed") {
      // "start" on paused/failed behaves like resume/retry.
    }
    if (item.status !== "completed" && item.status !== "downloading") {
      item.status = "queued";
      item.error = null;
      item.errorCode = null;
      promoteQueued(Date.now());
      emitDownloads();
      startTickerIfNeeded();
    }
    return cloneItem(item);
  },

  async pauseDownload(id: string) {
    const item = findItem(id);
    if (pauseItemInternal(item)) {
      promoteQueued(Date.now());
      emitDownloads();
    }
    return cloneItem(item);
  },

  async resumeDownload(id: string) {
    const item = findItem(id);
    if (item.status === "paused" || item.status === "failed") {
      item.status = "queued";
      item.error = null;
      item.errorCode = null;
      promoteQueued(Date.now());
      emitDownloads();
      startTickerIfNeeded();
    }
    return cloneItem(item);
  },

  async retryDownload(id: string) {
    const item = findItem(id);
    if (item.status === "cancelled") {
      resetForRestart(item);
      item.status = "queued";
    } else if (item.status === "failed" || item.status === "paused" || item.status === "queued") {
      item.status = "queued";
      item.error = null;
      item.errorCode = null;
    }
    promoteQueued(Date.now());
    emitDownloads();
    startTickerIfNeeded();
    return cloneItem(item);
  },

  async cancelDownload(id: string) {
    const item = findItem(id);
    if (item.status !== "completed" && item.status !== "cancelled") {
      cancelItemInternal(item);
      promoteQueued(Date.now());
      emitDownloads();
    }
    return cloneItem(item);
  },

  async removeDownload(id: string, deleteFile: boolean) {
    await delay(60);
    void deleteFile;
    const before = downloads.length;
    downloads = downloads.filter((d) => d.id !== id);
    if (downloads.length !== before) {
      activeMs.delete(id);
      baseSpeeds.delete(id);
      promoteQueued(Date.now());
      emitDownloads();
    }
  },

  async pauseAll() {
    await delay(50);
    let changed = false;
    for (const d of downloads) if (pauseItemInternal(d)) changed = true;
    if (changed) emitDownloads();
  },

  async resumeAll() {
    await delay(50);
    let changed = false;
    for (const d of downloads) {
      if (d.status === "paused") {
        d.status = "queued";
        d.error = null;
        d.errorCode = null;
        changed = true;
      }
    }
    if (changed) {
      promoteQueued(Date.now());
      emitDownloads();
      startTickerIfNeeded();
    }
  },

  async clearCompleted() {
    await delay(60);
    const before = downloads.length;
    downloads = downloads.filter((d) => d.status !== "completed");
    if (downloads.length !== before) emitDownloads();
  },

  async setDownloadCategory(id: string, category: Category) {
    const item = findItem(id);
    if (!CATEGORIES.includes(category)) throw new Error("invalid_category");
    if (item.status === "downloading") {
      throw new Error("Pause the download before changing its category");
    }
    if (item.category !== category || !item.categoryLocked) {
      const { savePath, tempPath } = computeSavePath(category, item.filename, item.id);
      item.category = category;
      item.categoryLocked = true;
      item.savePath = savePath;
      item.tempPath = tempPath;
      emitDownloads();
    }
    return cloneItem(item);
  },

  async setDownloadSpeedLimit(id: string, speedLimitKbps: number) {
    const item = findItem(id);
    const next = Number.isFinite(speedLimitKbps) ? Math.max(0, Math.round(speedLimitKbps)) : 0;
    item.speedLimitKbps = next;
    if (item.status === "downloading") {
      const capBps = next > 0 ? (next * 1024) / 8 : 0;
      if (capBps > 0) {
        if (item.speedBps > capBps) item.speedBps = Math.round(capBps);
        if (item.totalSize > item.downloaded) {
          item.etaSeconds = item.totalSize > item.downloaded && item.speedBps > 0
            ? (item.totalSize - item.downloaded) / item.speedBps
            : item.etaSeconds;
        }
      } else if (item.totalSize > item.downloaded && item.speedBps > 0) {
        item.etaSeconds = (item.totalSize - item.downloaded) / item.speedBps;
      }
    }
    emitDownloads();
    return cloneItem(item);
  },

  async downloadGrabbedLink(id: string, category?: Category | null) {
    const link = grabbed.find((g) => g.id === id);
    if (!link) throw new Error("not_found: grabbed link does not exist");
    const sourceMap: Record<GrabbedLink["source"], DownloadSource> = {
      clipboard: "clipboard",
      browser: "browser",
      "context-menu": "extension",
      manual: "manual",
    };
    grabbed = grabbed.filter((g) => g.id !== id);
    emitGrabber();
    const item = createDownloadFromUrl(link.url, {
      category: category ?? null,
      filename: link.filename,
      source: sourceMap[link.source] ?? "browser",
      start: true,
      referrer: link.referrer ?? link.pageUrl ?? null,
      knownSize: link.size ?? null,
      mimeType: link.mimeType ?? null,
    });
    if (!item) throw new Error("invalid_url");
    promoteQueued(Date.now());
    emitDownloads();
    startTickerIfNeeded();
    return cloneItem(item);
  },

  async dismissGrabbedLink(id: string) {
    await delay(40);
    grabbed = grabbed.filter((g) => g.id !== id);
    emitGrabber();
  },

  async clearGrabbedLinks() {
    await delay(60);
    grabbed = [];
    emitGrabber();
  },

  async grabClipboardNow() {
    await delay(340);
    const text = await readBrowserClipboard();
    const added: GrabbedLink[] = [];
    let downloadsCreated = false;

    const candidates: Array<{ url: string; filename?: string | null; mimeType?: string | null; size?: number | null; pageUrl?: string | null }> = [];
    if (text && text.trim()) {
      for (const url of extractUrlsFromText(text)) candidates.push({ url });
    }
    if (candidates.length === 0 && (!text || !text.trim())) {
      // Clipboard permission unavailable (or empty): cycle through realistic sample links.
      for (let attempt = 0; attempt < CLIPBOARD_POOL.length; attempt += 1) {
        const sample = CLIPBOARD_POOL[(clipboardPoolIndex + attempt) % CLIPBOARD_POOL.length];
        if (!grabbed.some((g) => g.url === sample.url) && !isActiveDuplicate(sample.url)) {
          candidates.push({ ...sample });
          clipboardPoolIndex = (clipboardPoolIndex + attempt + 1) % CLIPBOARD_POOL.length;
          break;
        }
      }
    }

    for (const candidate of candidates) {
      const { link, download } = addGrabbedCandidate(candidate);
      if (link) added.push(link);
      if (download) downloadsCreated = true;
    }

    if (downloadsCreated) {
      promoteQueued(Date.now());
      emitDownloads();
      startTickerIfNeeded();
    }
    if (added.length > 0 || !downloadsCreated) emitGrabber();
    return added.map(cloneLink);
  },

  async readClipboardText() {
    const text = await readBrowserClipboard();
    if (text && text.trim()) return text;
    await delay(120);
    return [
      "https://cdn.example.com/music/summer-playlist-mix.mp3",
      "https://files.example.com/books/greek-islands-travel-guide.pdf",
    ].join("\n");
  },

  async getIntegrationStatus() {
    await delay(180);
    return integrationStatus();
  },

  async installExtensionIntegration() {
    await delay(1100);
    integrationInstalled = true;
    return integrationStatus();
  },

  async uninstallExtensionIntegration() {
    await delay(700);
    integrationInstalled = false;
    return integrationStatus();
  },

  async openBrowserExtensionsPage(browser: BrowserId) {
    await delay(200);
    const info = browserIntegration(browser);
    if (!info.browserFound) throw new Error("browser_not_found");
  },

  async openPath(path: string) {
    await delay(120);
    if (!path) throw new Error("Path is empty");
  },

  async revealPath(path: string) {
    await delay(120);
    if (!path) throw new Error("Path is empty");
  },

  async openUrl(url: string) {
    await delay(80);
    if (!/^https?:\/\//i.test(url)) throw new Error("invalid_url");
  },

  async pickFolder(defaultPath?: string) {
    await delay(220);
    const suffix = defaultPath && /goliath downloads/i.test(defaultPath) ? "" : "\\Goliath Downloads";
    return `${DOWNLOAD_DIR}${suffix}`;
  },

  async checkForUpdate() {
    await delay(750);
    const update: UpdateInfo = { ...MOCK_UPDATE, assetKind: APP_INFO.isPortable ? "portable" : "installer" };
    update.filename = APP_INFO.isPortable
      ? `GoliathDownloadManager-${update.version}-portable-x64.zip`
      : `GoliathDownloadManager-${update.version}-Setup-x64.exe`;
    update.url = `https://github.com/harrykaripidis/goliath-download-manager/releases/download/v${update.version}/${update.filename}`;
    if (emitter.listenerCount("update://available") > 0) {
      emitter.emit("update://available", { ...update });
    }
    const result: UpdateCheck = {
      currentVersion: APP_INFO.version,
      latestVersion: update.version,
      available: true,
      update,
    };
    return result;
  },

  async downloadUpdate() {
    return simulateUpdateDownload();
  },

  async applyUpdate() {
    await delay(700);
    if (!downloadedUpdateInfo) throw new Error("update_download_failed: no downloaded update");
  },

  // ── Download confirmation flow ────────────────────────────────────────────

  async simulateBrowserDownload() {
    const sample = PENDING_POOL[pendingPoolIndex % PENDING_POOL.length];
    pendingPoolIndex += 1;
    const pending: PendingConfirmation = {
      id: uid(),
      url: sample.url,
      filename: sample.filename,
      mimeType: sample.mimeType,
      size: sample.size,
      host: sample.host,
      createdAt: Date.now(),
    };
    pendingConfirmations.push(pending);
    emitter.emit("confirm://requested", { ...pending });
    return { ...pending };
  },

  async listPendingConfirmations() {
    await delay(40);
    pendingConfirmations.sort((a, b) => b.createdAt - a.createdAt);
    return pendingConfirmations.map((p) => ({ ...p }));
  },

  async prepareDownloadConfirmation(id: string) {
    await delay(420);
    const pending = pendingConfirmations.find((p) => p.id === id);
    if (!pending) throw new Error("not_found: pending download does not exist");
    const details = buildConfirmationDetails(pending);
    preparedConfirmations.set(id, details);
    return { ...details };
  },

  async confirmPendingDownload(request: ConfirmDownloadRequest) {
    await delay(360);
    const pending = pendingConfirmations.find((p) => p.id === request.id);
    if (!pending) throw new Error("not_found: pending download does not exist");
    if (!CATEGORIES.includes(request.category)) throw new Error("invalid_category");
    const details = preparedConfirmations.get(request.id) ?? buildConfirmationDetails(pending);
    const category = request.category;
    const saveDir = (request.saveDir ?? "").trim() || details.saveDir || categoryDirWithRemembered(category);
    const destDir = request.ownFolder
      ? joinPath(saveDir, sanitizeFolder(splitExtension(details.filename).stem) || "download")
      : saveDir;
    const { savePath, tempPath } = uniqueSavePathInDir(destDir, details.filename);
    const note = request.note && request.note.trim() ? request.note.trim().slice(0, 200) : null;
    const item: DownloadItem = {
      id: uid(),
      url: details.url,
      finalUrl: details.finalUrl,
      filename: details.filename,
      category,
      categoryLocked: true,
      savePath,
      tempPath,
      status: request.start ? "queued" : "paused",
      totalSize: details.size,
      downloaded: 0,
      segments: [],
      connections: Math.round(clamp(settings.connectionsPerDownload, 1, 32)),
      supportsRanges: details.supportsRanges,
      resumable: details.resumable,
      mimeType: details.mimeType,
      error: null,
      errorCode: null,
      source: details.source,
      referrer: null,
      createdAt: Date.now(),
      startedAt: null,
      completedAt: null,
      speedBps: 0,
      peakSpeedBps: 0,
      avgSpeedBps: 0,
      etaSeconds: null,
      progress: 0,
      speedLimitKbps: 0,
      note,
    };

    pendingConfirmations = pendingConfirmations.filter((p) => p.id !== request.id);
    preparedConfirmations.delete(request.id);

    if (request.rememberFolder) {
      settings = normalizeSettings({
        ...settings,
        rememberedFolders: { ...settings.rememberedFolders, [category]: saveDir },
      });
      storageSet(SETTINGS_KEY, JSON.stringify(settings));
      emitSettingsChanged();
    }

    downloads.push(item);
    if (request.start) promoteQueued(Date.now());
    emitDownloads();
    if (request.start) startTickerIfNeeded();
    return cloneItem(item);
  },

  async cancelPendingDownload(id: string) {
    await delay(60);
    pendingConfirmations = pendingConfirmations.filter((p) => p.id !== id);
    preparedConfirmations.delete(id);
  },

  async getCategorySaveDir(category: Category): Promise<CategorySaveDir> {
    await delay(120);
    if (!CATEGORIES.includes(category)) throw new Error("invalid_category");
    const saveDir = categoryDirWithRemembered(category);
    return { saveDir, freeSpaceBytes: simulateFreeSpace(saveDir) };
  },

  async getFreeSpace(path: string) {
    await delay(80);
    return simulateFreeSpace(path && path.trim() ? path : settings.downloadDir);
  },

  async onDownloadsUpdated(cb) {
    const unlisten = emitter.on("downloads://updated", cb);
    startTickerIfNeeded();
    return unlisten;
  },

  async onGrabberUpdated(cb) {
    return emitter.on("grabber://updated", cb);
  },

  async onUpdateProgress(cb) {
    return emitter.on("update://progress", cb);
  },

  async onUpdateAvailable(cb) {
    return emitter.on("update://available", cb);
  },

  async onNewDownload(cb) {
    return emitter.on("ui://new-download", () => cb());
  },

  async onConfirmRequested(cb) {
    return emitter.on("confirm://requested", cb);
  },

  async onSettingsUpdated(cb) {
    return emitter.on("settings://updated", cb);
  },
};

// Expose a small QA hook for browser preview debugging (tray "New Download",
// simulated browser captures, and a state reset).
if (typeof window !== "undefined") {
  const w = window as unknown as Record<string, unknown>;
  if (!w[TICKER_KEY]) {
    w[TICKER_KEY] = true;
    w.__goliathMock = {
      newDownload: () => emitter.emit("ui://new-download", null),
      simulateBrowserDownload: () => mockBackend.simulateBrowserDownload(),
      reset: () => {
        try {
          localStorage.removeItem(SETTINGS_KEY);
        } catch {
          /* ignore */
        }
        resetState();
        emitDownloads();
        emitGrabber();
      },
    };
  }
}

/** For tests that need a clean mock instance. */
export function __resetMockForTests(): void {
  emitter.clear();
  if (tickerId != null && typeof window !== "undefined") {
    window.clearInterval(tickerId);
    tickerId = null;
  }
  resetState();
}

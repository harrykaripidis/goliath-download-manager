# Goliath Download Manager — Build Specification & Contracts

> Version 1.2.1 · Source of truth for all agents working on this repository.

## 1. Product summary

Goliath Download Manager is a fast, modern desktop download manager (Windows-first; Tauri is cross-platform capable) with:

- Multi-threaded segmented downloads (dynamic work-stealing segmentation, retry/resume, safe merge).
- Queue with concurrent download limit, start/pause/resume/retry/cancel, speed limiter (global + per-download).
- Smart categories + custom rules + manual override; Link Grabber (clipboard monitor + bulk import + browser request capture).
- Chrome + Firefox Manifest V3 extensions (bundled in `/extensions/chrome` and `/extensions/firefox`) with a persistent native-messaging host and local loopback bridge.
- In-app Extension Installer (extract bundled extensions, register native host, launch browser extensions pages).
- Built-in updater (release manifest, background download with progress, SHA-256 verification, clean installer/portable apply).
- Crash recovery via SQLite + per-segment checkpoints + preallocated `.goliath.part` files.
- Sleek animated UI with **full English + Greek (Ελληνικά) localization** and instant switching.
- A per-machine Windows installer that installs into **Program Files**, plus a **portable** distribution.
- Logo/branding, README/docs, tests, CI, GitHub repo + release.

### Chosen stack (do not change without main-agent approval)

| Layer | Technology |
|---|---|
| Desktop shell | Tauri **2.13.x** (Rust) |
| Backend / engine | Rust 2021 edition, Tokio, reqwest 0.12 (rustls), rusqlite (bundled SQLite), axum 0.8, arboard, sha2 |
| Frontend | React 19 + TypeScript 5.9 + Vite 8, hand-written CSS (dark/light themes), `lucide-react` icons, `motion` optional, `@fontsource-variable/inter` |
| Native messaging host | Separate tiny Rust crate `native-host/` → `goliath-native-host.exe` |
| Browser extensions | Chrome MV3 and Firefox MV3 (vanilla JS/HTML/CSS) |
| Packaging | Tauri NSIS `perMachine` installer + portable ZIP; release scripts + GitHub Actions |

### Fixed constants

- App/product name: `Goliath Download Manager`
- Main binary: `goliath-download-manager` (`mainBinaryName` in `tauri.conf.json`)
- Bundle identifier: `com.goliath.downloadmanager`
- Version: `1.2.1`
- Rust crate names: `goliath-download-manager` (in `src-tauri/`), `goliath-native-host` (in `native-host/`)
- GitHub repo: `https://github.com/harrykaripidis/goliath-download-manager`
- Default update manifest URL: `https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json`
- User data dir (app, native host and scripts must agree):
  - Windows: `%APPDATA%\GoliathDownloadManager`
  - macOS: `~/Library/Application Support/GoliathDownloadManager`
  - Linux: `$XDG_DATA_HOME/GoliathDownloadManager` or `~/.local/share/GoliathDownloadManager`
  - Files inside: `goliath.db`, `bridge.json`, `updates/`, `extensions/chrome/`, `extensions/firefox/`, `native-host/`.
- Native messaging host name: `com.goliath.download_manager`
- Chrome extension ID (pinned by `key` in Chrome manifest): `joeegnkoklflfgmgdmjbedpndolidlob`
- Chrome manifest `key` (base64 DER SPKI, put in `extensions/chrome/manifest.json`):
  `MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAlpv4ODk4R69l0eg09qGFvoJ4srIe5PCtjgHZMcUz+YRbkwQC7G+8aTi4i89W2Myw7/MvZWkiTPEJRf2C/lxUQYMhG+qTKYXtjflI6d+KTx8Xih9TKcgQUkAXZQeceGvYor3IN0QpqMOWiNKageTJOlQxtzH2+DmhXjJs9fkvnuhpznCDkZ3izvriOPIxr8QDrIZbVVVSBPzCQm7uGCLNwukXhm8UqvZFY2UpGfazwr4O+OSGQjyRx9D2lrWRBVqDz/HG43SzetRlYn7prS/RXv8M5ntMSHu1Gj0yBQfUWwDXnuwDUrZVbAWOYii9vbBUmr/u42rFrPY/2TJrOD0cOwIDAQAB`
- Firefox add-on ID: `goliath@goliath-download-manager.app`
- Extension icons live in `assets/extension/icon{16,32,48,128}.png` (owned by branding agent) and are copied into each extension by `scripts/build-extensions.mjs`.
- Release artifacts:
  - `GoliathDownloadManager-<version>-Setup-x64.exe` (NSIS per-machine installer → `C:\Program Files\Goliath Download Manager`)
  - `GoliathDownloadManager-<version>-portable-x64.zip`
  - `goliath-chrome-<version>.zip`, `goliath-firefox-<version>.zip`, `goliath-firefox-<version>.xpi`
  - `latest.json`, `SHA256SUMS.txt`

---

## 2. File ownership (parallel work map)

| Area | Owner | Files |
|---|---|---|
| Contracts/scaffold | main agent | `docs/SPEC.md`, `package.json`, lockfile, base configs |
| Rust app backend | backend agent | `src-tauri/**` except `src-tauri/icons/**`; `src-tauri/Cargo.toml`, `tauri.conf.json`, `capabilities/` |
| Native host | native-host agent | `native-host/**` |
| Frontend | frontend agent | `src/**` (except `src/assets/**`), `index.html`, `vite.config.ts`, `tsconfig*.json` |
| Branding/assets | branding agent | `assets/**`, `public/**`, `src-tauri/icons/**`, `src/assets/**` |
| Extensions | extensions agent | `extensions/**`, `scripts/build-extensions.mjs`, `scripts/extension-*.mjs` |
| Docs/release/CI | release agent | `README.md`, `docs/BUILD_AND_TEST.md`, `docs/ARCHITECTURE.md`, `docs/EXTENSIONS.md`, `docs/UPDATING.md`, `scripts/release*.mjs`, `scripts/prepare-sidecar.mjs`, `scripts/make-portable.mjs`, `.github/**`, `LICENSE`, `.gitignore`, `.editorconfig` |
| Greek review/QA | localization + QA agents (second wave) | `src/i18n/el.ts`, QA report files only |

Do not edit files you do not own. If a shared file must change, report it to the main agent instead.

---

## 3. Data model (JSON on the Tauri boundary = **camelCase**)

Rust structs use snake_case fields with `#[serde(rename_all = "camelCase")]`. Tauri command arguments are camelCase on the JS side.

```ts
type Category = "compressed" | "programs" | "documents" | "videos" | "audio" | "images" | "other";
type DownloadStatus = "queued" | "downloading" | "paused" | "completed" | "failed" | "cancelled";
type DownloadSource = "manual" | "clipboard" | "browser" | "extension" | "import";
type Theme = "dark" | "light";
type AccentColor = "blue" | "cyan" | "violet" | "emerald" | "amber" | "rose" | "monochrome";
type Language = "en" | "el";

interface CategoryRule {
  id: string;            // uuid
  pattern: string;       // ".zip" | "*.zip" | "example.com" | "domain:example.com" | "keyword"
  category: Category;
  enabled: boolean;
}

interface Settings {
  language: Language;                      // default "en"
  theme: Theme;                            // default "dark"; dark or light base palette
  minimalistic: boolean;                   // default false; flat/quiet style layered over dark or light
  accentColor: AccentColor;                // default "blue"; applies to every theme/style
  downloadDir: string;                     // default OS Downloads dir
  organizeByCategory: boolean;             // default true → <downloadDir>/<categoryFolder>/<file>
  categoryFolders: Record<Category, string>; // defaults: Compressed, Programs, Documents, Videos, Audio, Images, Other
  maxConcurrentDownloads: number;          // 1..8, default 3
  connectionsPerDownload: number;          // 1..32, default 8
  minSegmentSizeMb: number;                // 0.25..64, default 1
  globalSpeedLimitKbps: number;            // 0 = unlimited, default 0
  clipboardMonitorEnabled: boolean;        // default true
  clipboardAutoDownload: boolean;          // default false (clipboard URLs go to Link Grabber inbox)
  browserCaptureEnabled: boolean;          // default true (downloads + suggestions)
  browserCaptureAutoStart: boolean;        // default true
  closeToTray: boolean;                    // default true
  launchAtStartup: boolean;                // default false (Windows HKCU Run entry)
  startMinimized: boolean;                 // default false
  autoResumeOnStartup: boolean;            // default true
  autoCheckUpdates: boolean;               // default true
  updateManifestUrl: string;               // default constant above; empty ⇒ default
  customRules: CategoryRule[];             // default []
}

// Partial update accepted by update_settings; omitted fields keep current values.
// customRules / categoryFolders, when present, replace the whole value.
type SettingsPatch = Partial<Settings>;

interface SegmentInfo {
  index: number;
  start: number;       // byte offset, inclusive
  end: number;         // byte offset, EXCLUSIVE
  downloaded: number;  // bytes written for this segment (0..=end-start)
  done: boolean;
  active: boolean;     // currently owned by a worker (live only)
}

interface DownloadItem {
  id: string;                 // uuid v4
  url: string;                // original URL
  finalUrl: string | null;    // URL after redirects/probe
  filename: string;
  category: Category;
  categoryLocked: boolean;    // true if user chose/overrode category
  savePath: string;           // final absolute path
  tempPath: string;           // savePath + ".goliath.part"
  status: DownloadStatus;
  totalSize: number;          // 0 = unknown yet
  downloaded: number;
  segments: SegmentInfo[];
  connections: number;        // configured worker count for this download
  speedLimitKbps: number;     // per-download cap in kbps (0 = unlimited); independent of globalSpeedLimitKbps
  supportsRanges: boolean;
  resumable: boolean;
  mimeType: string | null;
  error: string | null;       // English human-readable detail
  errorCode: string | null;   // "network" | "http_403" | "http_404" | "http_5xx" | "timeout" | "disk" | "server_changed" | "interrupted" | "invalid_url" | "cancelled" | "probe_failed" | "unknown"
  source: DownloadSource;
  referrer: string | null;
  createdAt: number;          // epoch ms
  startedAt: number | null;
  completedAt: number | null;
  speedBps: number;           // live bytes/sec (0 when not downloading)
  peakSpeedBps: number;
  avgSpeedBps: number;
  etaSeconds: number | null;  // null when unknown/not downloading
  progress: number;           // 0..1
}

interface GrabbedLink {
  id: string;
  url: string;
  filename: string | null;
  mimeType: string | null;
  size: number | null;
  source: "clipboard" | "browser" | "context-menu" | "manual";
  pageUrl: string | null;
  referrer: string | null;
  createdAt: number;
}

interface AppInfo {
  version: string;
  dataDir: string;
  defaultDownloadDir: string;
  isPortable: boolean;
  installMode: "installer" | "portable";
  updateManifestUrl: string;
  repoUrl: string;
  platform: string;           // "windows" | "macos" | "linux"
  arch: string;
}

interface UpdateInfo {
  version: string;
  notes: string;
  pubDate: string;
  url: string;
  sha256: string;             // lowercase hex
  size: number;               // bytes
  filename: string;           // asset filename (informational; backend stores under generated name)
  assetKind: "installer" | "portable";
}

interface UpdateCheck {
  currentVersion: string;
  latestVersion: string;
  available: boolean;
  update: UpdateInfo | null;
}

interface DownloadedUpdate {
  path: string;
  version: string;
  sha256: string;
  filename: string;
  assetKind: "installer" | "portable";
}

interface UpdateProgress {
  downloaded: number;
  total: number;
  speedBps: number;
}

interface IntegrationStatus {
  installed: boolean;              // native host manifests + both registry entries present
  hostName: string;                // "com.goliath.download_manager"
  nativeHostPath: string;          // resolved absolute path to goliath-native-host(.exe)
  nativeHostExists: boolean;
  chromeExtensionId: string;       // joeegnkoklflfgmgdmjbedpndolidlob
  firefoxExtensionId: string;      // goliath@goliath-download-manager.app
  chrome: BrowserIntegration;
  firefox: BrowserIntegration;
}

interface BrowserIntegration {
  browser: "chrome" | "firefox";
  browserFound: boolean;
  browserPath: string | null;      // found browser executable, if any
  extensionInstalled: boolean;     // extracted copy exists + manifest.json present
  extensionPath: string;           // %APPDATA%\GoliathDownloadManager\extensions\<browser>
  nativeManifestPath: string;      // %APPDATA%\GoliathDownloadManager\native-host\<host>.json
  nativeManifestRegistered: boolean; // registry key exists and points at manifest (Windows)
  pinnedId: string;                // Chrome extension ID or Firefox add-on ID
}

interface AddDownloadsRequest {
  urls: string[];
  category?: Category | null;      // manual override (locks category)
  referrer?: string | null;
  cookies?: string | null;         // raw Cookie header value (sensitive, never returned to UI)
  userAgent?: string | null;
  start?: boolean | null;          // default true; false ⇒ item created paused
  source?: DownloadSource | null;  // default "manual"
  filename?: string | null;        // optional custom filename (only for single URL)
}
```

Database: `%APPDATA%\GoliathDownloadManager\goliath.db` (SQLite WAL). Tables: `settings(key, value_json)`, `downloads(...)` (includes `speed_limit_kbps INTEGER NOT NULL DEFAULT 0`; v2 migration adds it to older DBs), `grabbed_links(...)`; use JSON columns for segments/rules. Migrations must be idempotent (`CREATE TABLE IF NOT EXISTS`). Never send stored cookies to the frontend.

---

## 4. Tauri commands (frontend ⇄ backend contract)

All commands are `#[tauri::command] async fn` (or sync where trivial) returning `Result<T, String>`; errors are human-readable English (frontend localizes known codes where available). JS calls `invoke("<name>", { ...camelCaseArgs })`.

| Command | Args (JS) | Returns |
|---|---|---|
| `get_app_info` | — | `AppInfo` |
| `get_settings` | — | `Settings` |
| `update_settings` | `{ patch: SettingsPatch }` | `Settings` (validated, persisted; applies live: rate limits, clipboard, queue concurrency) |
| `list_downloads` | — | `DownloadItem[]` newest first (`createdAt` desc) |
| `list_grabbed_links` | — | `GrabbedLink[]` newest first |
| `add_downloads` | `{ request: AddDownloadsRequest }` | `DownloadItem[]` (validated/created; schedules queued items; duplicates skipped) |
| `start_download` | `{ id }` | `DownloadItem` (queued/paused/cancelled → queued; schedules) |
| `pause_download` | `{ id }` | `DownloadItem` (downloading/queued → paused; snapshots segments) |
| `resume_download` | `{ id }` | `DownloadItem` (paused/failed/interrupted → queued) |
| `retry_download` | `{ id }` | `DownloadItem` (failed/cancelled → reset only if cancelled; queued) |
| `cancel_download` | `{ id }` | `DownloadItem` (status cancelled; partial file deleted after workers stop) |
| `remove_download` | `{ id, deleteFile }` | `void` (delete partial; if `deleteFile` and completed, delete final file; abort active first) |
| `pause_all` | — | `void` |
| `resume_all` | — | `void` (paused/interrupted → queued; does not auto-retry failed) |
| `clear_completed` | — | `void` (removes completed history rows; leaves files on disk) |
| `set_download_category` | `{ id, category }` | `DownloadItem` (manual override; categoryLocked = true; moves partial/final file into new category folder; updates savePath/tempPath) |
| `set_download_speed_limit` | `{ id, speedLimitKbps }` | `DownloadItem` (per-download cap in kbps, clamped 0..=10,000,000, 0 = unlimited; persists and updates an active download's limiter live; independent of the global cap) |
| `download_grabbed_link` | `{ id, category? }` | `DownloadItem` (creates queued download from stored link + hidden headers; removes link from inbox) |
| `dismiss_grabbed_link` | `{ id }` | `void` |
| `clear_grabbed_links` | — | `void` |
| `grab_clipboard_now` | — | `GrabbedLink[]` (reads clipboard now; URLs → inbox; respects `clipboardAutoDownload`) |
| `read_clipboard_text` | — | `string` (plain text for Paste button; empty on failure) |
| `get_integration_status` | — | `IntegrationStatus` |
| `install_extension_integration` | — | `IntegrationStatus` (extract embedded extensions/chrome + firefox to data dir, write native-host manifests, register HKCU registry keys; works even if browser not installed) |
| `uninstall_extension_integration` | — | `IntegrationStatus` (remove registry keys + native manifests + extracted extension dirs) |
| `open_browser_extensions_page` | `{ browser }` | `void` (Chrome: `chrome://extensions/`; Firefox: `about:debugging#/runtime/this-firefox`; error if browser exe not found) |
| `open_path` | `{ path }` | `void` (open file/folder in default app; validate exists) |
| `reveal_path` | `{ path }` | `void` (reveal/select in file manager; open parent folder if file missing) |
| `open_url` | `{ url }` | `void` (only `http://`/`https://`; opens default browser; e.g. GitHub repo) |
| `check_for_update` | — | `UpdateCheck` (fetch manifest, compare semver with app version, select installer vs portable asset) |
| `download_update` | — | `DownloadedUpdate` (downloads last checked update; emits `update://progress`; verifies SHA-256; deletes file on mismatch and errors) |
| `apply_update` | — | `void` (spawns detached PowerShell helper that waits for app exit, installs/expands update, relaunches; then app exits) |

The frontend also uses `@tauri-apps/plugin-dialog` `open({ directory: true })` for folder selection. Capabilities must allow `core:default`, window minimize/toggle-maximize/close/start-dragging/is-maximized/allow-show/allow-hide, `dialog:default`, and event listen/emit.

### Events (backend → frontend)

| Event | Payload |
|---|---|
| `downloads://updated` | `DownloadItem[]` (full list; emitted immediately on state changes and ~every 350 ms while any download is active) |
| `grabber://updated` | `GrabbedLink[]` (immediately when inbox changes) |
| `update://progress` | `UpdateProgress` (throttled ~4 Hz) |
| `update://available` | `UpdateInfo` (backend checks in background on startup when `autoCheckUpdates` is true; optional convenience; frontend also calls `check_for_update` on mount) |
| `ui://new-download` | `null` (tray “New Download” → frontend opens Add Download dialog) |

---

## 5. Engine implementation requirements (Rust)

### 5.1 Probe & metadata

- `GET` with `Range: bytes=0-0`, `Accept-Encoding: identity`, redirects up to 10, request timeout ~30 s, connect timeout 15 s. Send `User-Agent: Goliath/1.0` (or stored per-item UA), `Referer` and `Cookie` if present.
- 206 + `Content-Range: bytes 0-0/<total>` ⇒ range-capable (`supportsRanges=true`, `totalSize=<total>`). 200 ⇒ non-range (`supportsRanges=false`, `totalSize=Content-Length` or 0). Drop body immediately. 4xx/5xx ⇒ fail with `errorCode` (`http_403`, `http_404`, `http_5xx`, otherwise `probe_failed`).
- Filename: custom locked name > `Content-Disposition` (`filename*=` UTF-8 preferred, then `filename=`) > URL path basename (percent-decoded) > `"download.bin"` / guessed extension. Sanitize for Windows (illegal chars `<>:"/\|?*`, control chars, trailing dot/space, reserved `CON/PRN/AUX/NUL/COM1-9/LPT1-9`, length cap ~180 preserving extension).
- Category: manual lock > custom rules in order > built-in extension map > MIME map > `other`. See §9.
- If filename/category changed after probe on a fresh download, recompute paths and update DB before creating partial file.
- Resume validation: re-probe; if `totalSize` or `etag`/`lastModified` changed and partial bytes exist, discard partial + segments and restart cleanly (do not silently corrupt). If server now lacks range support, restart in single-stream mode. If `totalSize` unchanged and ETag/Last-Modified absent, resume optimistically.
- `savePath = downloadDir/[categoryFolder/]filename` (category folder omitted when `organizeByCategory=false`); ensure uniqueness against existing files and other rows' `tempPath`/`savePath` by appending ` (1)`, ` (2)`, … before extension. `tempPath = savePath + ".goliath.part"`. Create parent dirs when starting.

### 5.2 Segmented engine (dynamic work-stealing)

- Range mode when `supportsRanges && totalSize > 0`. Worker count = `connectionsPerDownload` clamped 1..=32 (captured per download at start; `DownloadItem.connections` reflects it).
- `minSegmentBytes = max(minSegmentSizeMb * 1024 * 1024, 256 KiB)`. Initial segments: `n = clamp(totalSize / minSegmentBytes, 1, connections)`; split `[0, totalSize)` into `n` contiguous, approximately equal half-open ranges. Cap dynamic segments at `min(128, max(64, totalSize / minSegmentBytes))`.
- Each segment has `start`, atomic `end` (exclusive), atomic `cursor` (next byte to write), `done`, `active`, and a per-segment `write_lock`.
- Workers: claim an inactive unfinished saved segment first; otherwise split the active segment with the largest remaining bytes if `remaining >= 2 * minSegmentBytes` and segment cap not reached (while holding that segment's `write_lock`): `mid = cursor + remaining / 2`, set victim `end = mid`, add new active segment `[mid, old_end)`. The victim notices the shrunken end at its next chunk.
- Fetch each active segment via `GET` with `Range: bytes=<cursor>-<end-1>` and the stored headers; require 206. Read stream in ~64 KiB chunks (Futures `bytes_stream`).
- Reservation protocol for each received chunk: lock `write_lock`, re-read cursor/end, if `cursor >= end` stop; `allowed = min(chunk.len, end - cursor)`; advance `cursor += allowed`; unlock. Write `chunk[..allowed]` at absolute offset via positioned write (`seek_write` on Windows / `write_at` on Unix, loop for partial writes, offload to `spawn_blocking`). On write error roll cursor back to the reserved start and fail the download. If `allowed < chunk.len`, discard remainder and finish the segment.
- Retry transient stream errors up to 3 times with 500 ms/1 s/2 s backoff, reopening range from current cursor. HTTP 4xx/5xx ⇒ fail with mapped `errorCode`. Honor cancellation promptly.
- Rate limiting: token-bucket `RateLimiter` (atomic rate bps, 0 = unlimited; mutex token state) with `acquire(bytes, cancel).await -> bool`; wait in ≤100 ms slices, checking cancellation. Every chunk acquires both the global limiter (shared; rate = `globalSpeedLimitKbps * 1024 / 8` bytes/sec, live-updatable from Settings) and the download's own limiter (rate = `item.speedLimitKbps * 1024 / 8` bytes/sec, 0 = no per-download cap; live-updatable via `set_download_speed_limit`). The two caps are independent; both apply. Updating the global cap never overwrites per-download limits. Rate changes apply live to active workers.
- Partial file: preallocated to `totalSize` (`set_len`) using `.goliath.part`; positioned writes; `sync_all()` before finalize. On completion rename `.goliath.part` → `savePath` (same directory; resolve a new unique path if collision appeared). Mark all segments `done`, `downloaded=totalSize`, status `completed`.
- Single-stream mode (not range-capable or unknown total size): one `GET` (no Range), write sequentially with positioned writes, update `totalSize` from Content-Length when available, rate limit, cancellation supported; resuming restarts from zero (truncate partial). Represent as a single segment `[0,totalSize)` (when total unknown use `[0, downloaded)`); `supportsRanges=false`, `resumable=false`.

### 5.3 Manager, queue, persistence, lifecycle

- `maxConcurrentDownloads` (1..=8): scheduler starts queued downloads in `createdAt` order while active slots are free. State changes call `schedule()`.
- Status flow: add → `queued` (or `paused` when `start=false`); queued → `downloading`; downloading → `completed | failed | paused | cancelled`; failed → queued via retry/resume; paused → queued; cancelled → queued via start/retry (fresh restart).
- Pause: snapshot segments/live bytes to DB, set status `paused`, cancel token; runner exits without overwriting status. Cancel: set `cancelled`, cancel token, delete partial file after workers exit; downloaded=0, segments cleared. Remove: abort if needed, delete row, delete partial; delete completed file only when `deleteFile=true`.
- Retry: failed keeps partial/segments and resumes; cancelled resets partial/segments/elapsed/peak and restarts.
- Ticker (~350 ms): snapshot live segments into DB (`downloaded`, `segments`, `peak_speed_bps`, `total_time_ms`), compute live speed (delta bytes / delta time), ETA = remaining / speed (null if speed 0 or size unknown), average = downloaded / active elapsed, emit `downloads://updated`. Emit immediately after command state changes.
- Persistence on every state change; WAL; crash-safe. On startup: rows stuck in `downloading` become `paused` with `errorCode="interrupted"` (or queued if `autoResumeOnStartup`); queued rows start via scheduler. Partial files and segments survive.
- `avgSpeedBps` uses accumulated active download time (`total_time_ms`, excludes paused periods).
- Category changes via `set_download_category`: move existing partial/completed file to new path (create dir, unique name), update paths + lock. Reject/allow while downloading by moving partial file only after briefly pausing/cancelling workers? Simpler: if downloading, return error `"Pause the download before changing its category"`; allow queued/paused/failed/cancelled/completed.
- Tray: Tauri tray icon (use default window icon) with menu: Show Goliath, New Download (emits `ui://new-download` + shows window), Pause all, Resume all, Quit. Left-click tray toggles/shows main window. Closing window hides to tray when `closeToTray` is true; otherwise exits. Tray Quit must exit regardless.
- Single instance plugin: focus/show main window when launched again.
- Window: undecorated (`decorations: false`), 1320×840 default, min 1040×680, resizable, shadow, centered, title `Goliath Download Manager`.
- Auto-check on startup (backend background after 3 s) if `autoCheckUpdates`: if newer version, emit `update://available`. Frontend handles display.
- Version comes from `CARGO_PKG_VERSION` = `1.0.0`.

### 5.4 Local bridge server + native host protocol

- Backend binds `127.0.0.1:0` (random port) with axum. Generates random bearer token (e.g., two UUIDv4 concatenated hex). Writes `%APPDATA%\GoliathDownloadManager\bridge.json` atomically:
  `{ "port": 47123, "token": "<hex>", "pid": 1234, "version": "1.0.0", "app": "goliath" }`
  Remove the file on exit. Stale files are overwritten on launch.
- Routes (all responses JSON):
  - `GET /v1/health` → `{ "ok": true, "app": "goliath", "version": "1.0.0" }` (no auth required; harmless).
  - `POST /v1/bridge` requires `Authorization: Bearer <token>`; body `{ "id": "optional", "type": "ping" | "download" | "suggest", "payload": { ... } }`.
    - `ping`: `{ "ok": true, "id": ..., "data": { "app": "goliath", "version": "...", "captureEnabled": true, "autoStart": true } }`
    - `download`: payload `{ "url": string, "filename"?: string, "referrer"?: string, "cookies"?: string, "userAgent"?: string, "pageUrl"?: string, "mimeType"?: string, "size"?: number }`. If `browserCaptureEnabled=false` → `{ "ok": false, "error": "capture_disabled" }`. Deduplicate against existing queued/downloading/paused downloads with same URL → return `{ "ok": true, "data": { "download": DownloadItem, "duplicate": true } }`. Otherwise create source=`"browser"`, start = `browserCaptureAutoStart`, category auto, filename sanitized from payload.filename if provided; return `{ "ok": true, "data": { "download": DownloadItem, "duplicate": false } }`.
    - `suggest`: payload like download (mimeType, size, pageUrl, referrer, cookies, userAgent, filename). If capture disabled → error `capture_disabled`. Add to Link Grabber inbox (dedupe by URL within current inbox; hidden cookies/referrer/UA stored for later), emit `grabber://updated`; return `{ "ok": true, "data": { "link": GrabbedLink, "duplicate": false } }`.
    - Unknown type → `{ "ok": false, "error": "unknown_type" }`; malformed URL → `{ "ok": false, "error": "invalid_url" }`.
- Auth failure → HTTP 401 JSON. Bind failures: log and continue (app still works, retry not required).
- Native host (`native-host/` crate, binary `goliath-native-host.exe`):
  - Standard native messaging loop on stdin/stdout: 4-byte little-endian length + UTF-8 JSON. On Windows, Chrome uses native byte order (little-endian). Read messages until EOF; respond to each with `{ "id": <same>, "ok": true, "data": ... }` or `{ "id": <same>, "ok": false, "error": "..." }`.
  - Finds `bridge.json` in data dir. Sends HTTP POST `/v1/bridge` with bearer token (use `ureq` blocking or hand-rolled HTTP over TcpStream; minimal deps). If connection fails or file missing: launch sibling main app exe (`goliath-download-manager.exe`, or env `GOLIATH_APP_EXE`, or `../goliath-download-manager.exe`), wait up to 15 s polling bridge/health, then forward. If still unavailable → `{ "ok": false, "error": "app_unavailable" }`. Do not launch the app for `ping` unless needed? (Decision: launch for all message types; popup ping may launch the app, which is acceptable and helps connectivity. No background pings on browser startup.)
  - Preserve/forward `id`; never log cookies/tokens to stdout (stdout is reserved for protocol frames). Log errors to stderr only.
  - Must compile with `cargo build --release --manifest-path native-host/Cargo.toml` and have unit tests for framing + config parsing.

### 5.5 Extension Installer (backend)

- Embed `../extensions/chrome` and `../extensions/firefox` via `include_dir` at compile time (placeholder dirs exist during early development).
- `install_extension_integration`: copy embedded trees to `%APPDATA%\GoliathDownloadManager\extensions\{chrome,firefox}` (clear previous extracted dirs first), write native host manifests to `%APPDATA%\GoliathDownloadManager\native-host\com.goliath.download_manager.chrome.json` and `.firefox.json` (or separate names; registry points to them):
  - Chrome manifest: `{ name: "com.goliath.download_manager", description: "Goliath Download Manager browser bridge", path: "<nativeHostPath>", type: "stdio", allowed_origins: ["chrome-extension://joeegnkoklflfgmgdmjbedpndolidlob/"] }`
  - Firefox manifest: same but `allowed_extensions: ["goliath@goliath-download-manager.app"]`.
  - Registry (HKCU): `Software\Google\Chrome\NativeMessagingHosts\com.goliath.download_manager`, `Software\Microsoft\Edge\NativeMessagingHosts\com.goliath.download_manager`, `Software\Chromium\NativeMessagingHosts\com.goliath.download_manager` → default = Chrome manifest path; `Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager` → default = Firefox manifest path. (Use `winreg`; non-Windows: write manifests only and report registered=false as appropriate.)
- Resolve native host exe next to current exe: `current_exe().parent()/goliath-native-host.exe`; fallback target-triple name `goliath-native-host-x86_64-pc-windows-msvc.exe`; report exists/missing.
- Find browsers in standard Windows paths (Chrome, Edge optional, Firefox); `open_browser_extensions_page` launches browser exe with URL or errors `"browser_not_found"`.
- Uninstall removes registry keys, native manifests, extracted extension directories; leaves embedded resources.

### 5.6 Updater (backend)

- Manifest schema at `updateManifestUrl` (GET, JSON):
```json
{
  "version": "1.0.0",
  "notes": "Release notes...",
  "pub_date": "2026-12-31T12:00:00Z",
  "assets": {
    "installer": { "url": "https://github.com/.../GoliathDownloadManager-1.0.0-Setup-x64.exe", "sha256": "<64 hex>", "size": 12345678, "filename": "GoliathDownloadManager-1.0.0-Setup-x64.exe" },
    "portable":  { "url": "https://github.com/.../GoliathDownloadManager-1.0.0-portable-x64.zip", "sha256": "<64 hex>", "size": 12345678, "filename": "GoliathDownloadManager-1.0.0-portable-x64.zip" }
  }
}
```
- `check_for_update`: fetch with timeout, parse; compare `semver` (strip leading `v`) with app version; if newer choose asset kind based on `isPortable`; validate required fields (`url` https, 64-char hex sha256, size > 0); store `UpdateInfo` in state; return `UpdateCheck`. Errors: descriptive strings (`update_check_failed: ...`, `update_manifest_invalid`, etc.).
- `download_update`: stream asset to `%APPDATA%\GoliathDownloadManager\updates\update-<version>.<exe|zip>`; emit `update://progress` throttled 4 Hz; compute SHA-256 streaming; on mismatch delete file + error `"checksum_mismatch"`; on success return `DownloadedUpdate`. Must be safe if called twice (dedupe/overwrite).
- `apply_update`: spawn detached PowerShell helper (write script into `updates/` with generated content; pass args via `Command`, no untrusted interpolation into script) that waits for current PID to exit, then:
  - installer mode: `Start-Process -FilePath <downloaded exe> -ArgumentList '/S' -Wait`; optionally start installed exe from `C:\Program Files\Goliath Download Manager\goliath-download-manager.exe` (or current exe path) when done. Installer silently upgrades; requires elevation via NSIS manifest.
  - portable mode: extract zip to temp staging, locate `goliath-download-manager.exe`, copy all files into current exe directory (overwrite), relaunch main exe.
  Then app exits (`app.exit(0)`). If spawn fails return error. For `isPortable`: marker file `portable.flag` next to exe OR exe path containing `portable`; expose reliable `installMode`.
- Never run update helper while app still running (helper waits on PID).
- Pure helpers (`verify_sha256`, version compare, manifest parsing) must be unit-tested.

### 5.7 Clipboard monitor

- Dedicated background thread using `arboard` polling every ~700 ms when `clipboardMonitorEnabled`. Extract http(s) URLs via regex; trim trailing punctuation; dedupe same clipboard text. New URLs → add to Link Grabber inbox (source `"clipboard"`) unless already in inbox or already an active/paused/queued download. If `clipboardAutoDownload` → create downloads with source `"clipboard"` and start immediately; do not also add to inbox. Emit updates. Must never block the Tokio runtime. `grab_clipboard_now` performs an immediate read using the same logic.

---

## 6. Browser extensions (extensions/chrome, extensions/firefox)

- Vanilla JS/HTML/CSS, MV3. Loadable unpacked in Chrome (`chrome://extensions` → Developer mode → Load unpacked → select `extensions/chrome`) and Firefox (`about:debugging#/runtime/this-firefox` → Load Temporary Add-on → select `extensions/firefox/manifest.json`).
- Chrome manifest key pinned (above) → ID `joeegnkoklflfgmgdmjbedpndolidlob`. Firefox `browser_specific_settings.gecko.id = "goliath@goliath-download-manager.app"`, `strict_min_version: "115.0"`, `background.scripts: ["background.js"]` (Firefox-compatible) while Chrome uses `background.service_worker: "background.js"`. Shared classic JS (no ES modules required in background) that works with both `chrome.*` callbacks and `browser.*` promises.
- Permissions: `nativeMessaging`, `downloads`, `cookies`, `storage`, `webRequest`, `contextMenus`, `notifications`, `tabs`, host permissions `<all_urls>` (Chrome `host_permissions`; Firefox `permissions` includes `<all_urls>` and `menus` instead of `contextMenus` if needed). Chrome uses `contextMenus`, Firefox supports `contextMenus` alias? Use `"menus"` in Firefox; shared code can feature-detect.
- Background logic:
  - `chrome.downloads.onCreated`: if auto-capture enabled and URL is http(s): cancel the browser download, gather cookies via `cookies.getAll({url})` → `Cookie` header, send native `download` message (includes url, filename basename from download item if present, referrer, cookies, userAgent, pageUrl). Dedupe same URL within 15 s. If native host fails, notify user (`app_unavailable`) without re-triggering browser download (user can retry from popup).
  - `webRequest.onHeadersReceived` (`responseHeaders`): for `main_frame`, `object`, `xmlhttprequest`, detect downloadable responses (Content-Disposition attachment, binary/downloadable MIME types, or known downloadable URL extension, content-length threshold; skip HLS/DASH segments, partial range responses, already-handled URLs, and same URL captured in last 10 s). Send native `suggest` (do NOT cancel the request). Dedupe in memory + persisted recent list.
  - Context menus: “Download with Goliath” for links, images, video, audio; “Send current page link to Goliath” maybe. Popup: connection status (calls native `ping`), toggles for “Auto-capture browser downloads” and “Capture links from requests” (stored in chrome.storage.sync/local, default on; sent/checked by background; app’s browserCaptureEnabled still applies), current tab URL + “Send this page to Goliath” button, recent handoffs/suggestions list (last 10, from storage.local), copy/help commands. Keep polished, compact UI matching Goliath branding.
  - Native host name: `com.goliath.download_manager`. Use `runtime.sendNativeMessage` (callback wrapper) per message; no persistent ports required. Handle `runtime.lastError`.
  - Icons from `assets/extension/icon{16,32,48,128}.png`, copied by `scripts/build-extensions.mjs`; extension directories are complete and committed (source + copied shared/common files + icons). `scripts/build-extensions.mjs` syncs shared files/icons, validates manifests and pinned ID, runs tests, produces `extensions/dist/goliath-chrome-1.0.0.zip`, `goliath-firefox-1.0.0.zip`, `goliath-firefox-1.0.0.xpi`.
  - Node tests (`tests/extensions.test.mjs` or in `scripts/`): detection function unit tests (attachment, binary MIME, skip m3u8/ts, known extension), manifest validation, pinned key→ID check, native host message shapes.
- README in `docs/EXTENSIONS.md` (release agent) + in-app Extensions view explains manual loading.

---

## 7. Frontend requirements

### 7.1 Stack & files

- `src/main.tsx`, `src/App.tsx`, `src/styles/**`, `src/components/**`, `src/views/**`, `src/lib/{api.ts,types.ts,mock.ts,format.ts,categories.ts,events.ts}`, `src/i18n/{index.tsx,en.ts,el.ts}`.
- All UI strings through i18n; **every key in `en.ts` must exist in `el.ts`** (and vice versa). No hard-coded English strings in components (except brand name “Goliath” and dynamic filenames/error details). Support `{name}` interpolation and pluralization where needed. Tests: key parity, no empty values.
- Instant language switch via titlebar toggle + settings; persist via `update_settings({ patch: { language } })`; no reload.
- Titlebar theme toggle switches Dark ↔ Light while keeping the chosen style. Settings exposes two independent controls: **Theme style** (Default / Minimalistic) and **Theme** (Dark / Light), plus accent color. `<html>` carries `data-theme` (`dark`/`light`), `data-style` (`default`/`minimalistic`) and `data-accent`; `tokens.css` holds the palettes (including flat dark-minimal and light-minimal variants) and `minimal.css` strips decorative effects for either Minimalistic combination. Legacy settings where `theme == "minimalistic"` migrate on load to `theme = "light"` + `minimalistic = true`.
- API wrapper: if `window.__TAURI_INTERNALS__` exists use `invoke`/`listen` from `@tauri-apps/api`; otherwise use realistic mock backend (`src/lib/mock.ts`) so `npm run dev` works in a normal browser for design review/tests. Mock supports all commands/events, sample downloads (downloading with segments, queued, paused, completed, failed), grabbed links, settings persistence in localStorage, simulated progress and speed limiter, extensions/update mock results.
- Use `isTauri` flag for window controls; in browser mock window buttons are no-ops. Titlebar drag region: `data-tauri-drag-region`. Window controls via `getCurrentWindow()`.
- Dependencies available: react, react-dom, lucide-react, motion (import from `motion/react`), @tauri-apps/api, @tauri-apps/plugin-dialog, @fontsource-variable/inter. Do not add packages without main approval.
- No remote network resources (fonts/assets bundled). All strings, icons, illustrations local.

### 7.2 Visual & UX direction

- Brand: **Goliath** = giant strength + precision engineering. Dark default with obsidian backgrounds, electric blue→cyan gradient accent, subtle violet glow, refined glassy surfaces, thin luminous borders, generous spacing, crisp typography (Inter Variable, tabular numerals). Light theme equally polished.
- Window: custom 44–48 px titlebar: logo mark + “Goliath” wordmark + small “Download Manager” label; center/right: global live speed pill (e.g. `12.4 MB/s` with subtle pulse when active), language segmented switch `EN | ΕΛ`, theme toggle, window controls (minimize, maximize/restore, close with red hover).
- Sidebar: primary CTA **New Download** (gradient, icon, subtle shimmer/hover lift, shortcut hint); nav: All Downloads, Active, Completed, Link Grabber (badge), sections: Categories (6 + Other, colored icon tiles + counts), footer: Extensions, Settings, About & Updates. Active nav indicator animates. Collapsible/responsive under 1100 px (icons only or overlay).
- Main view: view header (title, count/summary, search input, sort/filter, Pause all / Resume all, Add button on narrow). Download list with smooth animated enter/exit/reorder; each row: file-type icon tile colored by category, filename (truncate with tooltip), host/URL + added time, status chip, gradient progress bar; for active rows show percentage, speed, ETA, downloaded/total; quick action buttons on hover (pause/resume/retry, cancel, open folder, remove) with tooltips; click selects row. For active segmented downloads show a subtle segment-tick overlay on the progress bar (or mini segment strip) so per-segment progress is visible at a glance.
- Detail panel (right, ~360–380 px, slides in when a download is selected; overlay on narrow widths): large filename + category, big progress ring or hero progress bar, status; stats grid (Speed, ETA, Avg speed, Peak speed, Downloaded/Total, Connections, Time); **Segment breakdown**: visual bar where each segment is a proportional block with its own fill + active shimmer, plus compact segment grid/list showing index, byte range, % done (for single-stream show one segment note). Actions: Pause/Resume/Retry, Cancel, Open file, Show in folder, category override select, Remove (with confirm dialog + delete-file checkbox), URL with copy button, save path. Close button. Animate segment fills smoothly.
- Views:
  - All/Active/Completed/category filters use the same list; empty states with custom inline SVG/logo illustration + helpful text + CTA.
  - **Link Grabber**: list/cards of grabbed links with source chip (Clipboard/Browser), filename/domain, size if known, time, Download + Dismiss actions, Clear all, “Read clipboard now”; info banner; empty state.
  - **Extensions**: hero card, integration status, install/uninstall buttons, two browser cards (Chrome, Firefox) with status, extension folder path, Copy path, Open folder, Open extensions page, step-by-step instructions (Chrome load unpacked; Firefox temporary add-on), notes about unpacked/manual installation and native host. Refresh status after install/uninstall.
  - **Settings**: grouped sections with instant save + “Saved” indicator; controls: language, theme style (Default / Minimalistic), theme (Dark / Light), accent color, download folder (+ Browse via dialog plugin), organize by category, launch at Windows startup, close to tray, start minimized, auto-resume, auto-check updates, clipboard monitor, clipboard auto-download, browser capture + auto-start, max concurrent downloads, connections per download, min segment size, global speed limit (unlimited toggle + presets/input), category folder names, custom rules editor (add pattern/category/enabled, delete), update manifest URL advanced field. All with helper text.
  - **About & Updates**: logo, version, description, GitHub link, check for updates button, auto-check toggle, update card (available version, notes, download progress bar, Download / Install & Restart buttons, errors), tech credits/license. Support `update://available` event to show a dot/banner.
- **Add Download modal**: multiline URLs textarea (one per line, batch), live parsed count and validation hints, Paste from clipboard + Import .txt buttons, optional single-URL filename, category selector (Auto + categories), Start immediately toggle, submit creates downloads, loading/error states, closes and selects first created. Global Ctrl/Cmd+N opens; Esc closes.
- Animations: fluid micro-interactions (hover lifts, press scale, icon transitions), modal spring (motion or CSS), view fade/slide, toast slide, detail panel slide, progress transitions, pulse on active download indicator, shimmering indeterminate bar when size unknown, counting/tabular numeric updates. Respect `prefers-reduced-motion`. Avoid jank: keep 350 ms event updates smooth.
- Localization quality: natural Greek, not literal machine translation; all labels, tooltips, toasts, error mappings, empty states, settings, extension guide, update UI, category names translated. Keep brand `Goliath` untranslated; product suffix in titlebar can stay “Goliath Download Manager” as a brand, with localized subtitle where natural. Greek uppercase accents: avoid all-caps with accents (CSS letter-spacing/labels should be fine as written).
- Accessibility: focus rings, semantic buttons, aria-labels (localized), keyboard-accessible modals (focus trap, Esc), contrast in dark/light, tooltips not sole indicator.
- Error mapping: known backend error codes (`http_403`, `http_404`, `http_5xx`, `network`, `timeout`, `disk`, `server_changed`, `interrupted`, `capture_disabled`, `checksum_mismatch`, etc.) → localized friendly messages; fall back to backend detail.
- QA: `npm run build` (tsc + vite build) must pass; `npx vitest run` tests for i18n parity and format/category helpers.

### 7.3 Category defaults & rules

- ids: `compressed`, `programs`, `documents`, `videos`, `audio`, `images`, `other` (localized labels in UI; filesystem folder names from `settings.categoryFolders` default English as listed).
- Built-in extension mapping:
  - compressed: zip rar 7z tar gz bz2 xz tgz iso cab zst lz4 lzh arj
  - programs: exe msi msix appx apk dmg pkg deb rpm appimage bat cmd com jar bin
  - documents: pdf doc docx xls xlsx ppt pptx txt rtf odt ods odp csv epub mobi md json xml yaml yml
  - videos: mp4 mkv avi mov wmv flv webm m4v mpg mpeg ts 3gp m2ts vob ogv
  - audio: mp3 wav flac aac ogg m4a wma opus aiff mid midi amr
  - images: jpg jpeg png gif webp bmp tiff tif svg ico heic avif raw psd
  - other: fallback
- MIME fallback maps common types to categories (application/zip→compressed, application/x-msdownload/msi→programs, application/pdf/msword→documents, video/*→videos, audio/*→audio, image/*→images, text/*→documents).
- Custom rule patterns: `.zip`/`*.zip` (extension), `domain:example.com` or bare `example.com` (host suffix), otherwise case-insensitive substring of URL or filename. First enabled rule wins.

---

## 8. Branding (branding agent)

- Create a distinctive logo: stylized giant **G** / monolith shield + integrated downward arrow (download), geometric, bold, works at 16 px. Gradient: electric blue `#4F7CFF` → cyan `#22D3EE` with violet `#8B5CF6` accent. Dark obsidian background variant + transparent mark.
- Deliverables:
  - `assets/logo.svg` (full horizontal lockup: mark + “GOLIATH” wordmark + “DOWNLOAD MANAGER” small caps), `assets/logo-mark.svg` (icon-only mark), `assets/logo-wordmark.svg` maybe; `assets/logo-dark.svg`, `assets/logo-light.svg` if needed.
  - `public/favicon.svg`; `src/assets/logo-mark.svg`, `src/assets/logo-wordmark.svg` (copies or variants for frontend imports; must exist before frontend build).
  - `src-tauri/icons/icon.ico`, `src-tauri/icons/32x32.png`, `128x128.png`, `128x128@2x.png` (+ optional `icon.png`, Square*Logo.png, StoreLogo.png) generated with `npx tauri icon <1024 png>` or sharp; valid ICO for Windows tray/taskbar.
  - `assets/extension/icon16.png`, `icon32.png`, `icon48.png`, `icon128.png`.
  - `assets/social-preview.svg/png` (1280×640) and `assets/readme-banner.svg/png` for README.
  - `scripts/generate-brand-assets.mjs` (reproducible generation using resvg/sharp) — coordinate: put script in `scripts/` (allowed for branding agent; release agent owns other scripts).
- Aesthetic: premium, modern, confident; no clip-art; no external images; must read well in dark and light UI.

---

## 9. Packaging, installer, portable, updates, CI (release agent)

- `src-tauri/tauri.conf.json` owned by backend agent, but must satisfy:
  - `productName: "Goliath Download Manager"`, `mainBinaryName: "goliath-download-manager"`, `identifier: "com.goliath.downloadmanager"`, version `1.0.0`.
  - `bundle.active: true`, `targets: ["nsis"]`, `icon` list, `externalBin: ["binaries/goliath-native-host"]`.
  - `bundle.windows.nsis.installMode: "perMachine"` so default install dir is `C:\Program Files\Goliath Download Manager`; include `languages: ["English", "Greek"]` (or default English), shortcut + start menu; `installerIcon` = `icons/icon.ico`; compression `lzma`.
  - Tray icon feature enabled; window undecorated.
- `scripts/prepare-sidecar.mjs`: build `native-host` release binary and copy to `src-tauri/binaries/goliath-native-host-<target-triple>.exe` (determine target triple with `rustc -vV` host or env `TAURI_ENV_TARGET_TRIPLE`). Also copy to `src-tauri/binaries/goliath-native-host.exe` if useful. Package scripts `predev`/`prebuild`? Use explicit scripts: `dev` = `node scripts/prepare-sidecar.mjs && tauri dev`? package.json owned by main: scripts will call `npm run sidecar:prepare` before `tauri dev`/`tauri build`.
- `scripts/make-portable.mjs`: assemble `release/GoliathDownloadManager-1.0.0-portable-x64/` with `goliath-download-manager.exe`, `goliath-native-host.exe`, `portable.flag`, `README.txt`, `LICENSE`; zip to `release/GoliathDownloadManager-1.0.0-portable-x64.zip`. Source exes from `src-tauri/target/release/`.
- `scripts/release-manifest.mjs` / `scripts/release.mjs`: compute SHA-256 + sizes for installer, portable zip, extensions zips/xpi; write `release/latest.json` (schema in §5.6, URLs pointing to `https://github.com/harrykaripidis/goliath-download-manager/releases/download/v<version>/<asset>`), `release/SHA256SUMS.txt`; optional `--tag` argument; verify checksums.
- `.github/workflows/ci.yml`: Windows job — setup Node 24, Rust stable, install npm deps, run `npm run test`, frontend build, `cargo test`, build extensions, build sidecar, verify. `.github/workflows/release.yml`: on `v*` tag — build extensions, sidecar, Tauri NSIS installer, portable zip, latest.json, SHA256SUMS; upload all to GitHub Release. Note Tauri `beforeBuildCommand` runs frontend build; sidecar must exist before `tauri build` (prepare script before build).
- `package.json` scripts (main writes, release agent may request changes through main):
  - `dev`: `vite` (frontend mock preview)
  - `build`: `tsc --noEmit && vite build`
  - `preview`: `vite preview`
  - `test`: `vitest run` (plus extension tests via `node --test`)
  - `test:rust`: `cargo test --manifest-path src-tauri/Cargo.toml && cargo test --manifest-path native-host/Cargo.toml`
  - `sidecar:prepare`: `node scripts/prepare-sidecar.mjs`
  - `tauri:dev`: `npm run sidecar:prepare && tauri dev`
  - `tauri:build`: `npm run sidecar:prepare && tauri build`
  - `extensions:build`: `node scripts/build-extensions.mjs`
  - `portable:make`: `node scripts/make-portable.mjs`
  - `release:prepare`: `node scripts/release.mjs`
- `README.md`: hero banner, tagline, feature list, screenshots (use `docs/screenshots/*.png` if captured), quick start, installer vs portable, extensions setup, build/test commands, architecture overview, update mechanism, verification/checksums, limitations/roadmap, license.
- `LICENSE`: MIT (copyright 2026 Harry Karipidis). `.gitignore`: node_modules, dist, target, src-tauri/target, src-tauri/binaries, src-tauri/gen, release, extensions/dist (maybe keep zips? ignore dist artifacts), docs/screenshots staging? keep final screenshots tracked. `.editorconfig`.
- GitHub repo creation is handled by main agent, not release agent.

---

## 10. Definition of done

- `npm run build` passes (TS strict, Vite production build).
- `npm test` passes (i18n parity, helpers, extension tests).
- `cargo test --manifest-path src-tauri/Cargo.toml` passes (engine helpers, rate limiter, category/filename, updater checksum/version, bridge parsing).
- `cargo test --manifest-path native-host/Cargo.toml` passes.
- `npm run extensions:build` produces valid zips/xpi + validated manifests.
- `npm run tauri:build` produces NSIS per-machine installer; `npm run portable:make` produces portable zip; `npm run release:prepare` produces `latest.json` + `SHA256SUMS.txt`.
- App runs: UI renders, language switch EN↔ΕΛ instant, theme switch, mock/Tauri flows work, tray/single instance functional, bridge+extension capture works end-to-end (manually verified where possible), updater check/download/verify path verified against local HTTP server or release manifest, no fatal crashes on launch.
- GitHub repo exists with pushed `main`, tag `v1.0.0`, release assets uploaded; README/docs complete.

# Architecture

> Goliath Download Manager 1.2.1 — how the pieces fit together.
> The contracts in [`docs/SPEC.md`](SPEC.md) remain the source of truth; this document explains how they are implemented and why.

## 1. Overview

Goliath is a **Windows-first Tauri 2 desktop application**. A Rust core owns the download engine, persistence, the local bridge, browser integration and updates; a React + TypeScript frontend renders the UI inside the system WebView (WebView2 on Windows). Two small companion programs complete the system:

- **`goliath-native-host.exe`** — a standalone Rust executable that browsers launch via Native Messaging to talk to Goliath.
- **Browser extensions** — vanilla JS Manifest V3 extensions for Chrome/Edge and Firefox that hand downloads and link suggestions to the native host.

A single loopback HTTP bridge, authenticated with a per-launch bearer token, connects the browser side to the running app.

### Design goals

| Goal | How it is met |
|---|---|
| Fast, resilient downloads | Dynamic work-stealing segmentation, range requests, per-segment retries, state checkpoints in SQLite |
| Never corrupt user data | Preallocated `.goliath.part` files, positioned writes, reservation protocol, `sync_all()` + atomic rename, remote-change detection on resume |
| Work without installing | Portable ZIP with a `portable.flag` marker and self-replacing updates |
| Feel instant | 350 ms live event ticker, optimistic UI actions, instant EN↔ΕΛ switching with no reload |
| Stay local and private | Loopback-only bridge, no telemetry, no remote UI assets, cookies never returned to the frontend |
| Be maintainable | Clear process boundaries, typed JSON contracts, unit-tested pure helpers, reproducible release scripts |

## 2. Technology stack

| Layer | Technology |
|---|---|
| Desktop shell | Tauri 2.13.x (Rust), single-instance and dialog plugins, tray icon feature |
| Backend / engine | Rust 2021 (MSRV 1.92), Tokio, reqwest 0.12 (rustls), rusqlite (bundled SQLite), axum 0.8, arboard, sha2, semver, chrono, uuid, include_dir, winreg |
| Native messaging host | Separate Rust crate `native-host/` with minimal dependencies (serde, serde_json) and a hand-rolled stdio/HTTP implementation |
| Frontend | React 19, TypeScript 5.9, Vite 8, hand-written CSS variables (dark/light), lucide-react, motion, Inter Variable via `@fontsource-variable/inter` |
| Browser extensions | Manifest V3, vanilla JS/HTML/CSS, shared logic in `extensions/shared/` |
| Packaging | Tauri NSIS `perMachine` installer, portable ZIP, Node 24 release scripts, GitHub Actions (Windows runners) |

## 3. Process model

```text
┌──────────────────────────────┐        invoke / events         ┌──────────────────────────────────────────────┐
│ WebView (WebView2)           │ ◀────────────────────────────▶ │ goliath-download-manager.exe (Rust/Tauri)    │
│ React UI (bundled assets)    │        camelCase JSON          │                                              │
└──────────────────────────────┘                                │  Command layer ──▶ Manager ──▶ Engine tasks  │
                                                                │        │              │            │         │
                                                                │        ▼              ▼            ▼         │
                                                                │  SQLite (WAL)    Ticker (350ms)  .goliath.part│
                                                                │  goliath.db      event emitter   files        │
                                                                │  Loopback bridge (axum 127.0.0.1:0, bearer)  │
                                                                │  Clipboard thread · Updater · Integration    │
                                                                └──────────────▲───────────────────────────────┘
                                                                               │ POST /v1/bridge
                                                                               │ Authorization: Bearer <token>
┌──────────────────────────────┐    native messaging (stdio)    ┌──────────────┴──────────────┐
│ Chrome / Edge / Firefox      │ ◀────────────────────────────▶ │ goliath-native-host.exe      │
│ MV3 extension (background,   │  4-byte LE length + JSON       │ reads bridge.json, forwards  │
│ popup, content detection)    │                                │ or launches the app          │
└──────────────────────────────┘                                └─────────────────────────────┘
```

| Process | Lifetime | Responsibility |
|---|---|---|
| `goliath-download-manager.exe` | Long-running desktop app | UI host, backend commands, queue and engine, bridge server, updater, integration installer |
| `goliath-native-host.exe` | Short-lived (one per `sendNativeMessage` call, or kept alive by the browser's native messaging runtime) | Translate Native Messaging frames to HTTP calls on the loopback bridge; start the app when the bridge is unavailable |
| Browser extension | Browser-controlled service worker/event page | Detect downloads and downloadable responses, collect cookies/referrer, invoke the native host, show popup and notifications |

**Single instance.** `tauri-plugin-single-instance` focuses and shows the existing main window when the app is launched again, so the bridge, database and tray always have exactly one owner.

**Portable mode.** `AppInfo.installMode` is `portable` when a `portable.flag` file sits next to the executable or the executable path contains `portable`; otherwise it is `installer`. The updater chooses the matching asset from `latest.json`.

## 4. Rust backend (`src-tauri/`)

The backend is split into focused modules under `src-tauri/src/`. Public types mirror the JSON contracts in SPEC §3 (`#[serde(rename_all = "camelCase")]`), so the Tauri boundary speaks camelCase while Rust stays idiomatic snake_case.

| Area | Representative module(s) | Responsibility |
|---|---|---|
| Entry point & app wiring | `main.rs`, `lib.rs` | Builds the Tauri app, registers plugins, commands, tray, window events and managed state |
| Data model | `models.rs` | `DownloadItem`, `Settings`, `GrabbedLink`, `UpdateInfo`, `IntegrationStatus`, etc. |
| Persistence | `db.rs` | SQLite schema and migrations, settings/download/link CRUD, JSON columns for segments/rules |
| Metadata helpers | `filename.rs`, `categories.rs` | Filename extraction and Windows sanitization, category rules and MIME/extension mapping |
| Probe & metadata | `probe.rs` | Range probe (`bytes=0-0`), headers, MIME/size detection, redirect handling, resume validation data |
| Rate limiting | `ratelimit.rs` | Token-bucket limiter used as one shared global bucket and one independently live-updatable bucket per download, cancellation-aware |
| Engine | `engine.rs` | One task tree per active download: dynamic work-stealing segment workers, reservation writes, retries, single-stream fallback, preallocation and finalize |
| Manager & scheduler | `manager.rs` | Queue ordering, concurrency slots, lifecycle transitions, ticker snapshots, event emission, startup recovery |
| Tauri commands | `commands.rs` | Thin `async` command handlers returning `Result<T, String>`; validation and live side effects |
| Local bridge | `bridge.rs` | axum server on `127.0.0.1:0`, bearer auth, `/v1/health`, `/v1/bridge` (`ping`, `download`, `suggest`), `bridge.json` lifecycle |
| Clipboard | `clipboard.rs` | Dedicated polling thread (~700 ms) using `arboard`; URL extraction and inbox/auto-start handling |
| Browser integration installer | `integration.rs` | Extracts embedded extensions, writes native-host manifests, registers HKCU keys, detects browsers, uninstalls |
| Startup registration | `startup.rs` | Keeps the per-user Windows Run entry in sync with `launchAtStartup` and the current executable path |
| Updater | `updater.rs` | Manifest fetch/parse/validate, semver compare, streaming download with SHA-256, progress events, PowerShell apply helper |
| Window, tray, events | `lib.rs` | Undecorated window, tray menu (Show Goliath, New Download, Pause All, Resume All, Quit Goliath), close-to-tray, single-instance focus, `ui://new-download` |

**Concurrency model.** Tokio drives everything asynchronous. Each active download owns a runner task with a cancellation token (`tokio-util`). Spawning a runner does not block the scheduler: the manager marks a slot active, emits state, and returns; completion/error watchers release the slot and call `schedule()` again. A single 350 ms ticker snapshots live segment state into the database and emits `downloads://updated` while any download is active. Blocking work — positioned file writes, SQLite calls when needed, clipboard polling — runs on dedicated threads or `spawn_blocking` so the runtime stays responsive.

**Error model.** Commands return human-readable English messages; machine-readable `errorCode` values (`network`, `timeout`, `http_403`, `http_404`, `http_5xx`, `insufficient_space`, `disk`, `server_changed`, `interrupted`, `capture_disabled`, `checksum_mismatch`, …) travel on downloads and bridge responses. The frontend maps known codes to localized messages and falls back to the raw detail.

## 5. Download engine

### 5.1 Probe and metadata

Every fresh download begins with a **probe**: `GET` with `Range: bytes=0-0`, `Accept-Encoding: identity`, up to 10 redirects, ~30 s request timeout and 15 s connect timeout, sending `User-Agent: Goliath/1.0` (or the stored per-item UA), `Referer` and `Cookie` when present.

| Probe result | Meaning |
|---|---|
| `206` + `Content-Range: bytes 0-0/<total>` | Range-capable: `supportsRanges = true`, `totalSize = <total>` |
| `200` | No range support: `supportsRanges = false`, `totalSize = Content-Length` (or 0 if unknown) |
| `4xx` / `5xx` | Fail with `http_403`, `http_404`, `http_5xx` or `probe_failed` |

The body is dropped immediately. Filename resolution prefers a locked custom name, then `Content-Disposition` (`filename*=` UTF-8 first, then `filename=`), then the percent-decoded URL basename, then `download.bin`. Names are sanitized for Windows (illegal characters, control characters, trailing dots/spaces, reserved device names, ~180-character cap preserving the extension). Category resolution follows: manual lock → enabled custom rules in order → built-in extension map → MIME map → `other`.

Paths are `downloadDir/[categoryFolder/]filename` (`tempPath = savePath + ".goliath.part"`), with collisions resolved as `name (1).ext`, `name (2).ext`, … against both the filesystem and other rows. If probe results change the filename or category on a fresh download, paths are recomputed and stored before the partial file is created. The frontend exclusively sees the resolved `savePath`/`tempPath` and never the stored cookies.

**Resume validation.** Before resuming a partial download the engine re-probes. If total size, ETag or Last-Modified changed while partial bytes exist, the partial file and segments are discarded and the download restarts cleanly rather than risking a corrupt merge. If the server no longer supports ranges, it falls back to a clean single-stream restart.

### 5.2 Dynamic work-stealing segmentation

Range mode is used when `supportsRanges && totalSize > 0`.

1. **Initial split.** Worker count is `connectionsPerDownload` clamped to 1..=32 (captured per download at start and shown as `DownloadItem.connections`). `minSegmentBytes = max(minSegmentSizeMb × 1 MiB, 256 KiB)`. The initial number of segments is `clamp(totalSize / minSegmentBytes, 1, connections)`, split into contiguous, approximately equal half-open ranges `[start, end)`. Dynamic splitting is capped at `min(128, max(64, totalSize / minSegmentBytes))` segments.
2. **Segment state.** Each segment carries `start`, an atomic `end` (exclusive), an atomic `cursor` (next byte to write), `done`/`active` flags and its own async `write_lock`.
3. **Claiming and stealing.** A worker first claims an inactive unfinished saved segment (for example after a pause/resume). Otherwise it looks for the active segment with the largest remaining bytes. If that segment has `remaining >= 2 × minSegmentBytes` and the segment cap has not been reached, the worker takes its `write_lock`, computes `mid = cursor + remaining / 2`, shrinks the victim's `end` to `mid`, and appends a new active segment `[mid, old_end)` that the worker immediately starts fetching. The victim notices its shrunken `end` at its next chunk and stops there. This keeps every connection busy even when one range is throttled or slow.
4. **Fetching.** Each active segment issues `GET` with `Range: bytes=<cursor>-<end-1>` and the stored headers, requiring `206`. Bodies are streamed in ~64 KiB chunks.
5. **Reservation protocol.** For every received chunk the worker locks `write_lock`, re-reads `cursor`/`end`, stops if `cursor >= end`, computes `allowed = min(chunk.len, end - cursor)` and advances `cursor += allowed`. It then writes `chunk[..allowed]` at the absolute file offset using positioned writes (`seek_write` on Windows, `write_at` on Unix, looping for partial writes, offloaded to `spawn_blocking`). If the write fails, the cursor is rolled back to the reserved start and the download fails. If `allowed < chunk.len`, the tail is discarded because the segment was split mid-chunk.
6. **Retries.** Transient stream errors are retried up to 3 times with 500 ms → 1 s → 2 s backoff by reopening the range from the current cursor. HTTP 4xx/5xx responses fail with mapped error codes. Cancellation is checked promptly throughout.
7. **Rate limiting.** Every chunk acquires two independent token-bucket limiters in turn via `acquire(bytes, cancel)` (waiting in ≤100 ms slices and honouring cancellation):
   - the shared **global limiter**, driven by `settings.globalSpeedLimitKbps` and capping total bandwidth across all downloads, and
   - the download's own **per-download limiter**, driven by `DownloadItem.speedLimitKbps` and capping just that download.

   Both apply, so effective throughput is bounded by whichever limit is tighter. Limits are expressed in kbps (kilobits per second: `kbps × 1024 / 8` bytes/sec); `0` means unlimited. Both buckets are live-updatable: global changes from Settings and per-download changes from `set_download_speed_limit` take effect on active workers immediately.
8. **Finalize.** The `.goliath.part` file is preallocated to `totalSize` with `set_len`, written via positioned writes, and flushed with `sync_all()`. On completion all segments are marked done, `downloaded = totalSize`, the partial is atomically renamed to `savePath` (resolving a fresh unique name if a collision appeared), and the row becomes `completed`.

**Disk-space preflight and disk errors.** Before preallocating the `.goliath.part` file (range and single-stream modes alike), the engine checks the free space on the destination drive against the space the download needs to reserve. If there is not enough room, the download fails immediately with `errorCode = "insufficient_space"` instead of a misleading generic disk error; the error detail reports the required vs available space and the destination drive/folder, and points the user to choose a different download folder in Settings. Other disk failures (for example write or permission errors) carry clearer, more specific details, while the localized summary stays in the UI.

**Single-stream mode.** When the server lacks range support or the total size is unknown, one `GET` without `Range` writes sequentially through positioned writes, updates `totalSize` from `Content-Length` when available, respects the rate limiter and cancellation, and cannot resume (resuming truncates and restarts). It is represented as a single segment.

### 5.3 Lifecycle, queue and scheduling

```text
add ─▶ queued ─▶ downloading ─▶ completed
        ▲            │
        │            ├─▶ paused ──(resume/start)──▶ queued
        │            ├─▶ failed ──(retry/resume)──▶ queued
        │            └─▶ cancelled ─(start/retry, fresh restart)──▶ queued
        └────────── paused/failed/interrupted ──(resume)──────────┘
```

- **Scheduler:** starts queued downloads in `createdAt` order while fewer than `maxConcurrentDownloads` (1–8) are active; any state change re-runs `schedule()`.
- **Pause:** snapshots segments and downloaded bytes to the database, sets `paused`, cancels the token; workers exit without overwriting the status.
- **Cancel:** marks `cancelled`, cancels workers, deletes the partial file, clears segments and progress once workers have exited.
- **Retry:** `failed` keeps partial data and segments and resumes; if the download folder was changed in Settings after the failure (for example following an `insufficient_space` error), the retry uses the new folder rather than the old destination. `cancelled` resets partial data and timing and restarts fresh.
- **Remove:** aborts active workers, deletes the row and the partial file; deletes the final completed file only when `deleteFile` is true. `clear_completed` removes history rows and leaves files in place.
- **Per-download speed limit:** every download carries `speedLimitKbps` (stored in the `speed_limit_kbps` column, `0` = unlimited, kbps). `set_download_speed_limit({ id, speedLimitKbps })` clamps the value to `0..=10,000,000` kbps, persists it, updates that download's live token bucket so active workers slow down or speed up immediately, and returns the updated download. It is independent of the global limiter in Settings — both apply together.
- **Live stats:** speed is computed from byte deltas between ticks, ETA = remaining / speed (null when not downloading or size unknown), and average speed uses accumulated active time (`total_time_ms`, excluding pauses).

## 6. State, persistence and checkpoints

### Data directory

| OS | Location |
|---|---|
| Windows | `%APPDATA%\GoliathDownloadManager` |
| macOS | `~/Library/Application Support/GoliathDownloadManager` |
| Linux | `$XDG_DATA_HOME/GoliathDownloadManager` or `~/.local/share/GoliathDownloadManager` |

```text
%APPDATA%\GoliathDownloadManager\
├── goliath.db                 SQLite database (WAL mode)
├── bridge.json                Loopback port + bearer token + pid (present while the app runs)
├── updates/                   Downloaded update files and generated PowerShell apply helper
├── extensions/chrome/         Extracted Chrome extension (written by the in-app installer)
├── extensions/firefox/        Extracted Firefox extension
└── native-host/               Native messaging host manifests for Chrome-family browsers and Firefox
```

### SQLite schema

- `settings(key, value_json)` — one row per setting key (language, theme, folders, concurrency, limits, rules, update manifest URL, …).
- `downloads(...)` — full `DownloadItem` fields plus JSON columns for segments, stored request headers (cookies, referrer, UA), timing and URLs. Includes the per-download `speed_limit_kbps` column (`0` = unlimited, kbps). Rows are ordered by `created_at DESC`.
- `grabbed_links(...)` — inbox entries with source, page URL, and hidden headers used when the user later starts the download.

All migrations are idempotent (`CREATE TABLE IF NOT EXISTS`). WAL mode keeps the UI responsive while the ticker writes snapshots.

### Checkpointing and crash recovery

- **Partial files** exist as `savePath + ".goliath.part"`, preallocated to the final size so positioned writes never need to grow the file.
- **Every state change** is persisted immediately; while downloading, the **350 ms ticker** snapshots live segments (downloaded bytes per segment, segment bounds), `downloaded`, peak speed and accumulated active time into the database and emits `downloads://updated`.
- **On startup**, rows stuck in `downloading` are treated as interrupted: they become `queued` when `autoResumeOnStartup` is true (default) or `paused` with `errorCode = "interrupted"` otherwise. Segments and partial files survive; resuming re-probes to validate the remote file before continuing.
- If the app exits normally during a pause or quit, the same snapshot rules apply; nothing depends on an in-memory flush at exit.

### Settings

`update_settings` accepts a partial patch; omitted fields keep their current values, while `customRules` and `categoryFolders` replace the whole value when present. Validation clamps ranges (concurrency 1–8, connections 1–32, segment size 0.25–64 MB, global speed limit ≥ 0) and applies live side effects: global rate limiter updates, clipboard monitor wake-up, scheduler re-run, and language/theme propagation through the returned settings.

Per-download limits are separate from `Settings`: `set_download_speed_limit({ id, speedLimitKbps })` clamps the value to `0..=10,000,000` (`0` = unlimited, kbps) and updates only that download's limiter and stored `speedLimitKbps`; the global limiter is unchanged.

## 7. Frontend (`src/`)

- **Entry & shell** — `src/main.tsx`, `src/App.tsx`: 44–48 px custom titlebar (logo, wordmark, global speed pill, `EN | ΕΛ` switch, theme toggle switching Dark/Light, window controls), sidebar navigation with categories and counts, main list, slide-in detail panel (includes the per-download **Speed limit** control — Unlimited or presets — backed by `set_download_speed_limit`), modals and toasts. Theme, style and accent color are applied as `data-theme` (`dark`/`light`), `data-style` (`default`/`minimalistic`) and `data-accent` attributes on `<html>`; `tokens.css` holds the Default/Minimalistic palettes (Minimalistic in both dark and light) and `minimal.css` strips decorative effects for the Minimalistic style.
- **Views** — All Downloads / Active / Completed / category filters share one animated list; **Link Grabber**, **Extensions**, **Settings** and **About & Updates** are dedicated views. Empty states use brand illustrations and clear calls to action.
- **State & events** — `src/lib/api.ts` wraps every Tauri command with typed camelCase arguments. Events (`downloads://updated`, `grabber://updated`, `update://progress`, `update://available`, `ui://new-download`) are subscribed through `src/lib/events.ts`; the full download list snapshot drives list, counters, titlebar speed pill and detail panel.
- **Browser mock mode** — when `window.__TAURI_INTERNALS__` is absent, the API layer transparently switches to `src/lib/mock.ts`: a realistic in-memory backend with sample downloads (downloading with segments, queued, paused, completed, failed), grabbed links, persisted settings and simulated progress and speed limiting. This makes `npm run dev` useful for design review and frontend tests without a Rust build.
- **Localization** — every UI string lives in `src/i18n/en.ts` and `src/i18n/el.ts`; the provider offers `t(key, params)` with `{name}` interpolation and pluralization. Tests assert key parity and non-empty values. Switching language updates the UI instantly without reload and persists via `update_settings`.
- **Theming & motion** — CSS custom properties define dark (default, obsidian/electric blue/cyan/violet) and light palettes; `motion` and CSS transitions animate view changes, modals, toasts, progress bars and segment fills. `prefers-reduced-motion` disables non-essential animation.
- **Accessibility** — semantic buttons, localized `aria-label`s, visible focus rings, keyboard-accessible modal focus traps, Esc to close, `Ctrl/Cmd+N` for New Download, and contrast checked across all themes and accent colors.
- **Security posture** — no remote fonts, scripts or images; all assets are bundled. The UI renders backend error codes through localized messages and never receives stored cookies.

## 8. Tauri IPC contract

The complete list of commands, arguments, return shapes and events is specified in [SPEC §3–§4](SPEC.md) and implemented by the backend and `src/lib/api.ts`, plus the additive per-download speed-limit command noted below. In summary:

- **App/settings:** `get_app_info`, `get_settings`, `update_settings`.
- **Downloads:** `list_downloads`, `add_downloads`, `start_download`, `pause_download`, `resume_download`, `retry_download`, `cancel_download`, `remove_download`, `pause_all`, `resume_all`, `clear_completed`, `set_download_category`, `set_download_speed_limit` (`{ id, speedLimitKbps }` — per-download kbps cap, `0` = unlimited, applies live alongside the global limiter).
- **Link Grabber:** `list_grabbed_links`, `download_grabbed_link`, `dismiss_grabbed_link`, `clear_grabbed_links`, `grab_clipboard_now`, `read_clipboard_text`.
- **Integration:** `get_integration_status`, `install_extension_integration`, `uninstall_extension_integration`, `open_browser_extensions_page`.
- **System:** `open_path`, `reveal_path`, `open_url` (http/https only).
- **Updater:** `check_for_update`, `download_update`, `apply_update`.

Events are backend-initiated pushes: `downloads://updated` (full list, immediate on state changes and ~350 ms while active), `grabber://updated`, `update://progress`, `update://available`, and `ui://new-download` (tray → open Add Download dialog). Capabilities allow core window control (minimize, toggle maximize, close, drag, show/hide), dialog access, and event listen/emit.

## 9. Local bridge and native messaging

### Bridge server (inside the app)

1. On startup the backend binds axum to `127.0.0.1:0` (ephemeral port, loopback only) and generates a random bearer token (two concatenated UUIDv4s, hex). Port binding failures are logged and non-fatal.
2. It atomically writes `bridge.json` to the data directory: `{ "port": 47123, "token": "<hex>", "pid": 1234, "version": "1.2.1", "app": "goliath" }`. Stale files from earlier runs are overwritten; the file is removed on clean exit.
3. Routes:
   - `GET /v1/health` → `{ "ok": true, "app": "goliath", "version": "1.2.1" }` (no auth; harmless liveness check).
   - `POST /v1/bridge` (requires `Authorization: Bearer <token>`) with body `{ "id": "optional", "type": "ping" | "download" | "suggest", "payload": { ... } }`.
     - `ping` → capabilities: app, version, `captureEnabled`, `autoStart`.
     - `download` → respects `browserCaptureEnabled`, deduplicates URLs already queued/downloading/paused, creates a `source = "browser"` download (auto category, sanitized payload filename, stored cookies/referrer/UA) starting immediately or paused according to `browserCaptureAutoStart`.
     - `suggest` → adds a Link Grabber inbox entry with hidden headers and emits `grabber://updated`; deduplicated by URL.
   - Unknown types return `{ "ok": false, "error": "unknown_type" }`; invalid URLs return `invalid_url`; disabled capture returns `capture_disabled`; bad auth returns HTTP 401 JSON.

### Native messaging host (`native-host/`)

- The browser starts `goliath-native-host.exe` (registered under `com.goliath.download_manager`) and exchanges frames on stdio: **4-byte little-endian length + UTF-8 JSON**. Chrome on Windows uses native byte order.
- The host reads `bridge.json` from the shared data directory and forwards each message as HTTP `POST /v1/bridge` with the bearer token. Responses preserve the request `id` and return `{ "id", "ok": true, "data": ... }` or `{ "id", "ok": false, "error": "..." }`.
- If `bridge.json` is missing or the connection fails, the host launches the sibling main executable (`goliath-download-manager.exe`, or `GOLIATH_APP_EXE`, or `../goliath-download-manager.exe`), polls the bridge until healthy for up to 15 s, then forwards the message. If the app still cannot be reached it answers `{ "ok": false, "error": "app_unavailable" }`. Launching on every message type — including `ping` — keeps the connection model simple; extensions never send unsolicited background pings.
- **Stdout is reserved for protocol frames.** Diagnostics and errors go to stderr only, and tokens/cookies are never logged. Unit tests cover framing and bridge-config parsing.

## 10. Browser extensions and the in-app installer

### Extension logic

Both browsers share the same opinionated detection and background logic (under `extensions/shared/`, bundled into each extension):

- **Auto-capture browser downloads.** On `downloads.onCreated`, if capture is enabled and the URL is HTTP(S), the extension cancels the browser download, collects cookies via `cookies.getAll({ url })`, and sends a native `download` message with URL, filename, referrer, user agent, page URL and `Cookie` header. Duplicate URLs are suppressed for 15 s. If the native host fails, the user is notified (`app_unavailable`) without re-triggering the browser download — they can retry from the popup.
- **Request suggestions.** `webRequest.onHeadersReceived` observes `main_frame`, `object` and `xmlhttprequest` responses and looks for attachments (`Content-Disposition: attachment`), binary/downloadable MIME types and known downloadable URL extensions. HLS/DASH segments, partial `206` responses, already-handled URLs and recent duplicates are skipped. Matches are sent as non-intrusive `suggest` messages, which populate the Link Grabber inbox instead of interrupting the browser.
- **Context menus and popup.** "Download with Goliath" entries for links, images, video and audio; a popup with connection status (`ping`), per-extension toggles for auto-capture and link suggestions, current-tab handoff, and the last 10 recent handoffs. The app's `browserCaptureEnabled` / `browserCaptureAutoStart` settings still apply on top of extension toggles.

The Chrome manifest pins the base64 SPKI `key`, giving the extension the stable ID `joeegnkoklflfgmgdmjbedpndolidlob` that the native-host manifest allow-lists. Firefox uses `browser_specific_settings.gecko.id = "goliath@goliath-download-manager.app"` with `strict_min_version: "115.0"`, an event-page background script and the `menus` permission.

### In-app Extension Installer (`integration.rs`)

1. The extension trees `extensions/chrome` and `extensions/firefox` are embedded at **compile time** with `include_dir`, so the installed app is self-contained. (Build `npm run extensions:build` before `tauri build` so icons and shared files are present in those trees.)
2. `install_extension_integration` replaces `%APPDATA%\GoliathDownloadManager\extensions\{chrome,firefox}` with the embedded copies and writes native-host manifests into `%APPDATA%\GoliathDownloadManager\native-host\`:
   - Chrome-family manifest: `name: "com.goliath.download_manager"`, `type: "stdio"`, `path: <absolute goliath-native-host.exe>`, `allowed_origins: ["chrome-extension://joeegnkoklflfgmgdmjbedpndolidlob/"]`.
   - Firefox manifest: same host name/path with `allowed_extensions: ["goliath@goliath-download-manager.app"]`.
3. Per-user registry keys (HKCU, no admin rights) point to those manifests:
   - `Software\Google\Chrome\NativeMessagingHosts\com.goliath.download_manager`
   - `Software\Microsoft\Edge\NativeMessagingHosts\com.goliath.download_manager`
   - `Software\Chromium\NativeMessagingHosts\com.goliath.download_manager`
   - `Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager`
4. The native host executable is resolved next to the running app (`goliath-native-host.exe`, falling back to the target-triple name), and the status reports whether it exists.
5. Standard browser install locations are probed so **Open extensions page** can launch Chrome/Edge/Firefox straight to `chrome://extensions/` or `about:debugging#/runtime/this-firefox`; a missing browser yields `browser_not_found`.
6. `uninstall_extension_integration` removes the registry keys, native manifests and extracted extension directories, leaving embedded resources untouched.

More detail, manual loading steps and troubleshooting are in [EXTENSIONS.md](EXTENSIONS.md).

## 11. Updater flow

```text
About & Updates / startup (after 3 s, if autoCheckUpdates)
        │ check_for_update
        ▼
GET updateManifestUrl (HTTPS) ─▶ parse + validate ─▶ semver compare (strip leading "v")
        │ newer? choose assets[isPortable ? "portable" : "installer"]
        ▼
UpdateCheck { available, update }  ──(available && autoCheckUpdates)──▶ event update://available
        │ download_update
        ▼
Stream to updates/update-<version>.<ext>.part · SHA-256 on the fly · emit update://progress (~4 Hz)
        │ hash matches?  no ─▶ delete .part file, error "checksum_mismatch"
        ▼ yes
Rename to updates/update-<version>.<exe|zip> (reused if already verified)
        │ apply_update
        ▼
Write detached PowerShell helper updates/apply-update-<pid>.ps1 · spawn with args via Command · app exits
        │ helper waits for app PID to exit (timeout + polling)
        ├─ installer: Start-Process -FilePath <update.exe> -ArgumentList '/S' -Wait, relaunch installed app
        └─ portable:  expand ZIP to %TEMP% staging, locate goliath-download-manager.exe recursively,
                      copy its sibling files over the current app folder, relaunch
```

- **Validation** requires an HTTPS URL, a 64-character lowercase hex SHA-256, a positive size and a supported filename; errors surface as `update_check_failed: …` or `update_manifest_invalid`.
- **Portable ZIP layout** contains a top-level `GoliathDownloadManager-<version>-portable-x64/` folder with `goliath-download-manager.exe`, `goliath-native-host.exe`, `portable.flag`, `README.txt` and `LICENSE`. The helper therefore locates the executable recursively and copies the files beside it, regardless of archive nesting.
- **Pure helpers** — manifest parsing/validation, version comparison and SHA-256 verification — are unit-tested in Rust.

## 12. Security and privacy choices

| Concern | Mitigation |
|---|---|
| Local bridge exposure | Binds to `127.0.0.1` on a random port only; all data routes require a random per-launch bearer token stored in the user's profile; `/v1/health` reveals only app name/version |
| Native host spoofing | Native manifests allow-list the exact pinned Chrome extension ID and Firefox add-on ID; registry entries are per-user (HKCU) |
| Cookie handling | Cookies are collected only for the download's own URL, forwarded over loopback, stored in SQLite for the download, and **never returned to the frontend** or written to logs/stdout |
| Update integrity | Manifest must be HTTPS; SHA-256 and size are validated before download and recomputed while streaming; a mismatch deletes the file; release manifest URLs are pinned to the project's GitHub Releases |
| Command injection in update apply | The PowerShell helper is generated with fixed content; arguments (paths, PID) are passed via `Command` argv, never interpolated into script text |
| Path handling | Windows filename sanitization (reserved names, illegal characters, length caps), unique-path allocation, update ZIP extraction resolves paths inside staging, `open_url` only accepts `http`/`https` |
| Untrusted content in UI | No `dangerouslySetInnerHTML`, no remote assets/fonts; backend errors are mapped to localized strings |
| Elevation | Normal operation runs as the current user; only the NSIS per-machine installer requests UAC elevation, and silent updates rely on the installer manifest to prompt |
| Data at rest | All data stays in the user's profile; no telemetry, analytics or cloud sync |
| Release pipeline | CI builds from the lockfile; releases are produced only by the tag-triggered GitHub Actions workflow using the repository's `GITHUB_TOKEN` with `contents: write` |

**Trust boundary.** Like all unsigned desktop software that updates itself, Goliath trusts GitHub Releases (TLS + repository account security) and the local user account. Code signing (Authenticode) and signed manifests are roadmap items; until then, users who want extra assurance can verify `SHA256SUMS.txt` manually.

## 13. Packaging and release pipeline

- **Frontend build** — `npm run build` runs `tsc --noEmit` and `vite build` into `dist/`; Tauri embeds `dist/` via `beforeBuildCommand`.
- **Sidecar staging** — `scripts/prepare-sidecar.mjs` builds `native-host` in release mode and copies it to `src-tauri/binaries/goliath-native-host-<target-triple>[.exe]`, matching `bundle.externalBin: ["binaries/goliath-native-host"]`.
- **NSIS installer** — `npm run tauri:build` compiles the app and builds a `perMachine` NSIS installer (English + Greek, LZMA, Start Menu shortcut) into `src-tauri/target/release/bundle/nsis/`.
- **Portable ZIP** — `scripts/make-portable.mjs` assembles the portable folder and writes the ZIP with a tiny built-in deflate writer (fixed timestamps → reproducible archive).
- **Release manifest** — `scripts/release.mjs` stages the installer and extension packages in `release/`, computes SHA-256 and sizes, writes `latest.json` and `SHA256SUMS.txt`, and validates everything via `scripts/release-manifest.mjs`. The GitHub Release workflow publishes those exact files so `releases/latest/download/latest.json` always matches the uploaded binaries.

See [BUILD_AND_TEST.md](BUILD_AND_TEST.md), [UPDATING.md](UPDATING.md) and [RELEASING.md](RELEASING.md) for the operational details.

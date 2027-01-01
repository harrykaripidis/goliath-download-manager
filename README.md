<p align="center">
  <img src="assets/readme-banner.png" alt="Goliath Download Manager" width="100%" />
</p>

<h1 align="center">Goliath Download Manager</h1>

<p align="center">
  <strong>A fast, modern, multi-threaded download manager for Windows — with browser integration, a bilingual interface and a built-in updater.</strong>
</p>

<p align="center">
  <a href="https://github.com/harrykaripidis/goliath-download-manager/actions/workflows/ci.yml"><img src="https://github.com/harrykaripidis/goliath-download-manager/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status" /></a>
  <a href="https://github.com/harrykaripidis/goliath-download-manager/releases/latest"><img src="https://img.shields.io/github/v/release/harrykaripidis/goliath-download-manager?display_name=tag&sort=semver" alt="Latest release" /></a>
  <a href="https://goliath-download-manager.vercel.app"><img src="https://img.shields.io/badge/website-goliath--download--manager.vercel.app-4F7CFF.svg" alt="Website" /></a>
  <img src="https://img.shields.io/badge/license-MIT-22D3EE.svg" alt="MIT License" />
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-4F7CFF.svg" alt="Platform: Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Tauri-2.x-24C8DB.svg" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/Rust-2021-B7410E.svg" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/React-19%20%2B%20TypeScript-3178C6.svg" alt="React 19 + TypeScript" />
  <img src="https://img.shields.io/badge/Node.js-24+-339933.svg" alt="Node.js 24+" />
</p>

---

**Goliath Download Manager** is a desktop download manager built with **Rust** and **Tauri 2**, with a **React 19 + TypeScript** interface. It accelerates large downloads with a dynamic work-stealing segmented engine, captures downloads and links from Chrome, Edge and Firefox through a persistent native-messaging host, keeps your queue alive across crashes, and updates itself from its GitHub Releases feed — all in a sleek interface available in **English and Greek (Ελληνικά)**.

No telemetry. No remote assets. Everything runs and stays on your machine.

## Features

### Download engine
- **Dynamic work-stealing segmentation** — up to 32 connections per download; idle workers split the largest active segment, so slow ranges never stall the whole transfer.
- **Resume and retry** — per-segment byte-range requests, up to 3 retries with backoff, ETag/Last-Modified/total-size validation before resuming, and clean restarts when the remote file changes.
- **Crash recovery** — preallocated `.goliath.part` partial files, positioned writes, SQLite WAL checkpoints every ~350 ms and an automatic pause/resume of interrupted downloads at startup.
- **Single-stream fallback** — servers without byte-range support are downloaded sequentially (not resumable) with the same speed limiting and progress reporting.
- **Safe finalize** — data is flushed with `sync_all()` and atomically renamed to the final file; filename collisions get ` (1)`, ` (2)` suffixes.
- **Disk-space preflight and clear disk errors** — before preallocating a partial file, Goliath checks free space on the destination drive and fails fast with a dedicated `insufficient_space` error showing the required vs available space, the destination drive/folder, and how to pick another download folder in Settings; other disk errors carry clearer details, and retrying after changing the download folder uses the new folder.

### Queue, lifecycle and speed control
- **Queue with concurrency limit** (1–8 simultaneous downloads, FIFO by creation order).
- **Full lifecycle** — add (single or bulk), start, pause, resume, retry, cancel, remove, pause all / resume all, clear completed.
- **Speed limits — global and per-download** — token-bucket throttling that applies live to active workers. Cap total bandwidth in **Settings**, and give any individual download its own limit from the detail panel's **Speed limit** control (Unlimited or presets). The two limits are independent and both apply, so throughput is bounded by whichever is tighter (kbps; 0 = unlimited).
- **Rich stats** — speed, ETA, average and peak speed, downloaded/total, per-segment progress and connection count.

### Organization
- **Smart categories** — Compressed, Programs, Documents, Videos, Audio, Images, Other; assigned from manual override → custom rules → extension map → MIME map.
- **Custom category rules** — extension patterns (`.zip`, `*.zip`), host/domain matches (`domain:example.com`, `example.com`) or URL/filename keywords.
- **Optional category folders** — sort files into `<download folder>/<category folder>/` with configurable folder names; changing a download's category moves its file.

### Link Grabber and browser integration
- **Clipboard monitor** — watches the clipboard (~700 ms) for HTTP(S) links and collects them in the Link Grabber inbox, or auto-starts them if you prefer.
- **Bulk add** — paste many URLs at once, import a `.txt` list, or paste straight from the clipboard.
- **Chrome/Edge and Firefox extensions (Manifest V3)** — auto-capture browser downloads (with cookies and referrer for authenticated files), suggest downloadable responses detected in network traffic, context-menu handoff and a compact popup.
- **Persistent native messaging host** — a tiny standalone Rust executable bridges the browser to the app over an authenticated `127.0.0.1` loopback bridge and launches the app if it is not running.
- **In-app Extension Installer** — installs/uninstalls the bundled extensions, writes native-host manifests and registers Chrome, Edge, Chromium and Firefox registry keys with one click.

### Updates, design and packaging
- **Built-in updater** — checks a `latest.json` manifest on GitHub Releases, downloads in the background with progress, verifies SHA-256, then applies silently: NSIS installer with `/S` (elevation prompted by Windows) or portable ZIP replacement.
- **English + Greek** — complete, natural translations for every screen, tooltip and error, switchable instantly from the titlebar.
- **Two styles × two themes and accent colors** — pick the full **Default** style or the calm **Minimalistic** style (flat surfaces, quieter colors, fewer effects), in either **Dark** or **Light**, plus seven accent colors that apply across every combination with transitions that respect `prefers-reduced-motion`.
- **Desktop polish** — custom titlebar, system tray with quick actions, single-instance focus, close-to-tray, launch at Windows startup, start minimized, keyboard shortcuts.
- **Persistent bottom Connections panel** — Connections / Speed / Info tabs, a colored File map, a two-column per-segment grid with live speeds, a connection-count badge and collapse toggle, plus a status strip with active/queued counts, remaining size, global speed limit and free space. The sidebar stays unchanged.
- **Two distributions** — per-machine Windows installer (Program Files) and a portable ZIP that needs no installation or admin rights.

## Screenshots

<table>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/main-dark.png" alt="All Downloads view in the dark theme" /><br /><sub><b>All Downloads</b> — dark theme, live progress and segment ticks</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/detail.png" alt="Download detail panel with segment breakdown" /><br /><sub><b>Download details</b> — segment breakdown, live stats and actions</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/main-light.png" alt="All Downloads view in the light theme" /><br /><sub><b>Light theme</b> — the same workspace, beautifully lit</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/greek.png" alt="Greek language interface" /><br /><sub><b>Ελληνικά</b> — full Greek interface, switched instantly</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/minimalistic-main.png" alt="All Downloads view in the Minimalistic dark monochrome theme" /><br /><sub><b>Minimalistic style</b> — dark monochrome, flat surfaces and fewer effects</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/minimalistic-settings.png" alt="Settings showing Theme style, Theme and Accent color controls" /><br /><sub><b>Themes &amp; accents</b> — Default/Minimalistic style, Dark/Light and seven accent colors</sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><img src="docs/screenshots/minimalistic-confirm.png" alt="Download confirmation dialog in the Minimalistic dark monochrome theme" /><br /><sub><b>Download dialog</b> — review name, size, folder, category and note first</sub></td>
    <td width="50%" align="center"><img src="docs/screenshots/minimalistic-extensions.png" alt="Browser extensions setup in the Minimalistic dark monochrome theme" /><br /><sub><b>Browser integration</b> — Chrome, Edge and Firefox native bridge setup</sub></td>
  </tr>
</table>

## Quick start

### Option A — Installer (recommended)

1. Download **`GoliathDownloadManager-1.2.1-Setup-x64.exe`** from the [latest release](https://github.com/harrykaripidis/goliath-download-manager/releases/latest).
2. Run it and approve the UAC prompt. Goliath installs per-machine into `C:\Program Files\Goliath Download Manager` with Start Menu and uninstall entries.
3. Launch **Goliath Download Manager** from the Start Menu.

> [!NOTE]
> The binaries are not code-signed yet, so Windows SmartScreen may warn the first time. Choose **More info → Run anyway** — or verify the download against `SHA256SUMS.txt` first (see [Verifying releases](#verifying-releases)).

### Option B — Portable

1. Download **`GoliathDownloadManager-1.2.1-portable-x64.zip`** and extract it anywhere you can write to.
2. Run `goliath-download-manager.exe` from the extracted folder. The included `portable.flag` marks the copy as portable, so updates replace files in that folder instead of running the installer.

### First steps

1. Open **New Download** (`Ctrl+N`), paste one or more URLs, pick a category if you like, and start.
2. Go to **Extensions** and click **Install browser integration** to enable the Chrome/Edge/Firefox extensions — see [Browser extensions](#browser-extensions).
3. Adjust folder, concurrency, the global speed limit, language and theme in **Settings**; select a download to set its own **Speed limit** in the detail panel; check for updates in **About & Updates**.

### Installer vs portable

| | Installer (NSIS) | Portable ZIP |
|---|---|---|
| Install location | `C:\Program Files\Goliath Download Manager` | Any writable folder you choose |
| Elevation | Required (per-machine install) | Not required |
| Marker | — | `portable.flag` next to the exe |
| Update asset | `GoliathDownloadManager-<version>-Setup-x64.exe` | `GoliathDownloadManager-<version>-portable-x64.zip` |
| Update apply | Silent install `/S` with UAC prompt, then relaunch | Extract, replace files in place, relaunch |
| Settings, history, extensions | `%APPDATA%\GoliathDownloadManager` | `%APPDATA%\GoliathDownloadManager` |

Settings and download history are stored in `%APPDATA%\GoliathDownloadManager` in both modes, so switching between installer and portable keeps your configuration. Full details are in [docs/UPDATING.md](docs/UPDATING.md).

## Browser extensions

Goliath ships two Manifest V3 extensions and a native messaging host:

| Browser | Extension ID | Manual load location |
|---|---|---|
| Chrome / Edge / Chromium | `joeegnkoklflfgmgdmjbedpndolidlob` (pinned via manifest `key`) | `chrome://extensions` (or `edge://extensions`) → Developer mode → **Load unpacked** |
| Firefox 115+ | `goliath@goliath-download-manager.app` | `about:debugging#/runtime/this-firefox` → **Load Temporary Add-on…** → `manifest.json` |

**Recommended setup:** in Goliath open **Extensions → Install browser integration**, then click **Open extensions page** for each browser and load the extracted folder from `%APPDATA%\GoliathDownloadManager\extensions\chrome` or `...\extensions\firefox`.

- **Auto-capture downloads** — Goliath cancels the browser download, forwards URL, cookies, referrer and filename to the app, and starts it in Goliath.
- **Capture links from requests** — downloadable responses (attachments, archives, binaries, media) are suggested to the Link Grabber inbox without interrupting the browser.
- **Context menus and popup** — "Download with Goliath" for links, images, video and audio; send the current page; connection status; toggles; recent handoffs.

The extensions are unpacked builds for Chrome and temporary add-ons for Firefox (permanent Firefox installs require a signed XPI). Permissions, registry paths, debugging tips and privacy notes are documented in **[docs/EXTENSIONS.md](docs/EXTENSIONS.md)**.

## Auto-updates

Goliath checks the manifest at

```
https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json
```

in the background a few seconds after startup (when `autoCheckUpdates` is enabled) and whenever you open **About & Updates** or press **Check for updates**. The manifest lists the installer and portable ZIP with their HTTPS URL, byte size and SHA-256. When a newer semver is available, the app selects the asset that matches your install mode, downloads it to `%APPDATA%\GoliathDownloadManager\updates\` with live progress, verifies the SHA-256 while streaming, and hands off to a detached PowerShell helper that waits for Goliath to exit, applies the update, and relaunches it.

You can point **Settings → Update manifest URL** at a fork, mirror or local test server; leave it empty to use the default. The schema, apply flow and security notes are in **[docs/UPDATING.md](docs/UPDATING.md)**.

## Build from source

### Prerequisites

- Windows 10/11 x64
- **Node.js 24+** and npm
- **Rust stable** with the MSVC toolchain (`rustup default stable-msvc`, target `x86_64-pc-windows-msvc`)
- **Visual Studio 2022 Build Tools** with the *Desktop development with C++* workload (MSVC v143 + Windows SDK)
- **WebView2 Runtime** (preinstalled on Windows 11 and current Windows 10; the installer can bootstrap it)
- Git and PowerShell 5.1+

Full setup, troubleshooting and artifact locations: **[docs/BUILD_AND_TEST.md](docs/BUILD_AND_TEST.md)**.

### Common commands

```powershell
npm ci                  # install dependencies from the lockfile
npm run dev             # frontend only with a mock backend (http://localhost:1420)
npm run tauri:dev       # full desktop app in development (builds sidecar first)
npm run build           # type-check + production frontend build (dist/)
npm test                # frontend tests + extension tests
npm run test:rust       # cargo tests for src-tauri and native-host
npm run extensions:build
npm run tauri:build     # frontend + sidecar + NSIS per-machine installer
npm run portable:make   # portable folder + ZIP in release/
npm run release:prepare # latest.json + SHA256SUMS.txt in release/
```

| Script | What it does |
|---|---|
| `npm run dev` | Vite dev server with the in-browser mock backend (`src/lib/mock.ts`) — no Rust needed. |
| `npm run tauri:dev` | `sidecar:prepare` then `tauri dev`; runs the real backend and React UI. |
| `npm test` | Vitest (i18n parity, helpers) then `node --test tests/extensions.test.mjs`. |
| `npm run test:rust` | `cargo test` for `src-tauri` and `native-host`. |
| `npm run extensions:build` | Syncs shared files/icons, validates manifests and pinned IDs, runs extension tests, writes `extensions/dist/`. |
| `npm run sidecar:prepare` | Builds `native-host` in release mode and stages `src-tauri/binaries/goliath-native-host-<triple>.exe`. |
| `npm run tauri:build` | Builds the app and the NSIS installer in `src-tauri/target/release/bundle/nsis/`. |
| `npm run portable:make` | Assembles and zips `release/GoliathDownloadManager-<version>-portable-x64.zip`. |
| `npm run release:prepare` | Stages the installer and extension packages, writes `release/latest.json` and `release/SHA256SUMS.txt`, and verifies them. |
| `npm run brand:build` | Regenerates branding assets from source SVGs. |

Release scripts accept extra options, for example:

```powershell
npm run release:prepare -- --notes-file docs/release-notes/v1.2.1.md
node scripts/release-manifest.mjs --check
```

## Architecture at a glance

```text
┌────────────────────────────┐   invoke / events   ┌─────────────────────────────────────────────┐
│  React 19 + TypeScript UI  │◀───────────────────▶│  Rust backend (Tauri 2, Tokio)              │
│  Vite, hand-written CSS    │   camelCase JSON    │  commands · manager/scheduler · engine      │
│  EN / ΕΛ i18n, mock mode   │                     │  SQLite (WAL) · rate limiter · clipboard    │
└────────────────────────────┘                     │  axum loopback bridge · updater · installer │
                                                   └───────────────▲─────────────────────────────┘
                                                                   │ HTTP 127.0.0.1:<port>
                                                                   │ Authorization: Bearer <token>
┌────────────────────────────┐  native messaging   ┌───────────────┴─────────────┐
│  Chrome / Firefox (MV3)    │◀───────────────────▶│  goliath-native-host.exe    │
│  downloads, webRequest,    │  length-prefixed    │  bridge.json → POST         │
│  cookies, menus, popup     │  JSON over stdio    │  /v1/bridge, auto-launch    │
└────────────────────────────┘                     └─────────────────────────────┘
```

- **Rust backend (`src-tauri/`)** — Tauri commands, download manager, queue scheduler, segmented engine, SQLite persistence, clipboard monitor, tray/single-instance, loopback bridge, extension installer and updater.
- **Native messaging host (`native-host/`)** — a small dependency-light Rust binary that forwards browser messages to the app and starts the app when needed.
- **Browser extensions (`extensions/`)** — shared vanilla JS logic in `extensions/shared`, packaged as MV3 extensions for Chrome and Firefox.
- **Frontend (`src/`)** — views for All/Active/Completed/Categories, Link Grabber, Extensions, Settings and About & Updates, with a realistic mock backend used when the UI runs outside Tauri.

Deep dive: **[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)** covers the engine algorithm, checkpointing, IPC, bridge protocol, updater and security choices.

## Project structure

```text
.
├── .github/workflows/          CI (build + tests) and Release (tag → installer, portable, manifest, GitHub Release)
├── assets/                     Logo, README/social banners, extension icons
├── docs/                       SPEC.md, architecture, build, extensions, updating, releasing, screenshots/
├── extensions/
│   ├── shared/                 Shared detection/background logic used by both browsers
│   ├── chrome/                 Chrome/Edge Manifest V3 extension (pinned key → fixed ID)
│   ├── firefox/                Firefox Manifest V3 extension (event page, gecko ID)
│   └── dist/                   Generated ZIP/XPI packages (gitignored)
├── native-host/                goliath-native-host Rust crate (native messaging ↔ local bridge)
├── public/                     Static web assets (favicon)
├── scripts/                    Branding, extension, sidecar, portable, release and manifest scripts
├── src/                        React + TypeScript frontend
│   ├── components/ views/      UI building blocks and screens
│   ├── i18n/                   en.ts, el.ts and the language provider
│   ├── lib/                    API wrapper, types, mock backend, helpers
│   └── styles/                 Theme variables and component styles
├── src-tauri/                  Tauri 2 desktop shell + Rust backend
│   ├── capabilities/           Tauri permissions
│   ├── icons/                  App and installer icons
│   ├── src/                    Backend modules (commands, engine, manager, db, bridge, updater, ...)
│   └── tauri.conf.json         Window, bundle, NSIS per-machine installer, externalBin sidecar
├── tests/                      Vitest + Node tests (i18n parity, helpers, extensions)
├── package.json                Frontend deps and npm scripts
└── LICENSE                     MIT
```

## Verifying releases

Every release publishes `SHA256SUMS.txt` (all binary assets) and `latest.json` (installer + portable checksums, sizes and URLs).

**PowerShell**

```powershell
Get-FileHash .\GoliathDownloadManager-1.2.1-Setup-x64.exe -Algorithm SHA256
# or
certutil -hashfile .\GoliathDownloadManager-1.2.1-Setup-x64.exe SHA256
```

**Linux / macOS** (after downloading `SHA256SUMS.txt` and the assets into one folder)

```bash
sha256sum -c SHA256SUMS.txt
```

Maintainers can validate a local `release/` folder produced by `npm run release:prepare` (schema, URLs, sizes, hashes and file headers):

```powershell
node scripts/release-manifest.mjs --check --tag v1.2.1
```

The app repeats the SHA-256 check itself on every downloaded update and deletes the file if it does not match.

## Limitations and roadmap

**Current limitations (1.2.1)**

- **HTTP/HTTPS only** — no FTP/SFTP, BitTorrent/magnet, Metalink, or video-site stream extraction. URLs must be direct downloadable resources.
- **Single-stream fallback** — servers that ignore `Range` requests download in one connection and cannot be resumed mid-file.
- **Extensions are loaded manually** — Chrome/Edge unpacked extensions live until removed and show the standard developer-mode notice; Firefox temporary add-ons must be re-loaded after each browser restart unless the XPI is signed. The extensions are not on the Chrome Web Store, Edge Add-ons or addons.mozilla.org.
- **Windows x64 first** — release artifacts, the in-app extension installer (registry-based) and CI target Windows 10/11 x64. The Tauri codebase is largely portable, but other platforms are not officially packaged yet.
- **Unsigned binaries** — SmartScreen and some antivirus tools may warn on first run; integrity relies on HTTPS downloads plus SHA-256 verification against the release manifest.
- **Installer updates require elevation** — silent upgrades of the per-machine install show a UAC prompt. Portable updates need write access to the portable folder.
- **Manifest trust** — `latest.json` is fetched over HTTPS from GitHub Releases and is not separately signed (no minisign/cosign or Authenticode yet).

**Roadmap ideas**

- Code signing (Authenticode) and signed update manifests
- Linux/macOS packaging and CI
- Signed/published browser extensions and broader browser support
- Download scheduling, scheduled speed-limit profiles, mirrors, and richer post-processing actions
- Global/per-download proxy settings and authentication helpers

## Credits

Built with [Tauri](https://tauri.app), [Rust](https://www.rust-lang.org), [Tokio](https://tokio.rs), [reqwest](https://github.com/seanmonstar/reqwest), [rusqlite](https://github.com/rusqlite/rusqlite), [axum](https://github.com/tokio-rs/axum), [React](https://react.dev), [Vite](https://vite.dev), [TypeScript](https://www.typescriptlang.org), [lucide-react](https://lucide.dev), [motion](https://motion.dev) and the [Inter](https://rsms.me/inter/) typeface.

Created and maintained by **Harris Karipidis**.

## License

[MIT](LICENSE) © 2026 Harris Karipidis.

---

**Documentation:** [Architecture](docs/ARCHITECTURE.md) · [Build & Test](docs/BUILD_AND_TEST.md) · [Browser Extensions](docs/EXTENSIONS.md) · [Updating](docs/UPDATING.md) · [Releasing](docs/RELEASING.md) · [Build Specification](docs/SPEC.md)

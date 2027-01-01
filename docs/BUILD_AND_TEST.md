# Build & Test

How to set up, run, test and package Goliath Download Manager on Windows.

## 1. Prerequisites

| Requirement | Details |
|---|---|
| Windows 10/11 x64 | Primary and only officially packaged target for 1.1.4 |
| Node.js 24+ | Includes npm; CI uses Node 24 |
| Rust stable (MSVC) | `rustup default stable-msvc`; target `x86_64-pc-windows-msvc` (install with `rustup target add x86_64-pc-windows-msvc` if missing) |
| Visual Studio 2022 Build Tools | Workload **Desktop development with C++** (MSVC v143 compiler + Windows 10/11 SDK) |
| WebView2 Runtime | Preinstalled on Windows 11 and current Windows 10; install the Evergreen Bootstrapper if missing |
| Git and PowerShell | PowerShell 5.1+ for scripts and the updater helper |

Verify your toolchain:

```powershell
node --version      # v24.x or newer
npm --version
rustc -vV           # host: x86_64-pc-windows-msvc
cargo --version
```

> If `cargo` or `link.exe` is not recognized, reopen your terminal after installing Rust / Build Tools. Cargo links with `link.exe` from the MSVC toolchain that `rustup` finds automatically for the `*-pc-windows-msvc` targets.

## 2. Install dependencies

```powershell
git clone https://github.com/harrykaripidis/goliath-download-manager.git
cd goliath-download-manager
npm ci
```

`package-lock.json` is committed; prefer `npm ci` for reproducible installs. The first Rust build downloads crates for `src-tauri/` and `native-host/`.

## 3. Run in development

### Frontend mock mode (no Rust required)

```powershell
npm run dev
```

- Vite serves the UI at **http://localhost:1420** (the port is fixed and matches Tauri's `devUrl`).
- Without `window.__TAURI_INTERNALS__`, `src/lib/api.ts` uses `src/lib/mock.ts`: an in-memory mock backend with sample downloads (segmented, queued, paused, completed, failed), grabbed links, persisted settings, simulated progress and speed limiting.
- Ideal for UI work, design review and frontend tests. Window control buttons are no-ops in the browser.

### Desktop app (real backend)

```powershell
npm run tauri:dev
```

This runs `npm run sidecar:prepare` first (builds `native-host` in release mode and stages `src-tauri/binaries/goliath-native-host-x86_64-pc-windows-msvc.exe`), then `tauri dev`, which starts Vite and opens the real WebView window with the Rust backend, tray icon, SQLite database, clipboard monitor and loopback bridge.

- The first compile takes several minutes; later builds are incremental.
- Debug binaries are written to `src-tauri/target/debug/`. The sidecar is placed next to the debug executable as `goliath-native-host.exe`.
- Closing the window hides it to the tray by default (`closeToTray`); quit from the tray menu or turn the setting off.
- Enabling **Launch at Windows startup** adds `GoliathDownloadManager` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` pointing at the running executable; disabling it removes the value. On each launch the entry is reconciled with the saved setting and current executable path (useful for portable folders that move).
- If the Extensions installer was configured while running a dev build, it points at the dev sidecar. Re-run **Install browser integration** after switching between dev and installed/portable builds.

## 4. Tests

| Command | What it runs |
|---|---|
| `npm run test:frontend` | Vitest: i18n key parity/non-empty checks, formatting and category helpers, etc. |
| `npm run test:extensions` | `node --test tests/extensions.test.mjs`: detection rules, manifest validation, pinned Chrome key → ID, native message shapes |
| `npm test` | Frontend tests, then extension tests |
| `npm run test:rust` | `cargo test --manifest-path src-tauri/Cargo.toml && cargo test --manifest-path native-host/Cargo.toml` |

Individual Rust suites:

```powershell
cargo test --manifest-path native-host/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

> **Before running Rust tests for `src-tauri`:** run `npm run build` (creates `dist/`, which Tauri embeds at compile time) and `npm run sidecar:prepare` (stages the native-host sidecar referenced by `externalBin`). CI follows the same order. The native-host tests have no such dependency.

What the Rust tests cover (among other unit tests):

- Engine helpers: initial segment splitting and work-stealing bounds, filename sanitization, category rules and extension/MIME mapping.
- Rate limiter behavior and cancellation.
- Updater helpers: manifest validation, version comparison, SHA-256 verification.
- Bridge request parsing and response shapes.
- Native host framing (length-prefixed JSON) and bridge configuration parsing.

## 5. Packaging

Run the steps in this order from a clean tree:

```powershell
npm ci
npm run build              # type-check + frontend production build -> dist/
npm run extensions:build   # syncs shared files/icons, validates manifests, tests, writes extensions/dist/
npm run sidecar:prepare    # builds native-host release + stages src-tauri/binaries/
npm run tauri:build        # sidecar:prepare + tauri build -> app + NSIS installer
npm run portable:make      # release/GoliathDownloadManager-1.1.4-portable-x64(.zip)
npm run release:prepare    # stages installer + extensions, writes latest.json + SHA256SUMS.txt
```

Notes:

- `npm run tauri:build` runs `sidecar:prepare` itself and invokes `npm run build` through Tauri's `beforeBuildCommand`; running `npm run build` and `npm run sidecar:prepare` beforehand is harmless and mirrors CI.
- **Extensions first:** the Rust backend embeds `extensions/chrome` and `extensions/firefox` at compile time via `include_dir`. `npm run extensions:build` populates those folders (icons, shared scripts) before `tauri build`.
- **NSIS** is downloaded and driven by the Tauri CLI automatically on Windows; no separate NSIS or WiX installation is required.
- The default bundle is a **per-machine** installer (`installMode: "perMachine"`) that installs to `C:\Program Files\Goliath Download Manager`. The WebView2 bootstrapper mode is Tauri's default, so machines without the runtime get it during setup.
- Tauri writes the main binary as `goliath-download-manager.exe` (`mainBinaryName`) and ships `goliath-native-host.exe` beside it.

### Release script options

`scripts/prepare-sidecar.mjs`:

| Option / env | Effect |
|---|---|
| `--target <triple>` | Build and stage for a specific Rust target triple (otherwise `TAURI_ENV_TARGET_TRIPLE`, otherwise `rustc -vV` host) |
| `TAURI_ENV_TARGET_TRIPLE` | Target triple injected by Tauri when building with `--target` |
| `CARGO_TARGET_DIR` | Custom cargo target directory (resolved from the repository root) |

`scripts/make-portable.mjs`:

| Option | Effect |
|---|---|
| `--version <ver>` | Override version (default: `package.json`) |
| `--main-exe <path>` / `--native-host <path>` | Explicit binaries instead of discovery |
| `--target-dir <dir>` | Tauri release output directory (default `src-tauri/target/release`) |
| `--binaries-dir <dir>` | Staged sidecar directory (default `src-tauri/binaries`) |
| `--release-dir <dir>` | Output directory (default `release`) |

Sidecar discovery order for the portable package: `src-tauri/target/release/goliath-native-host.exe`, `.../goliath-native-host-x86_64-pc-windows-msvc.exe`, `src-tauri/binaries/goliath-native-host-x86_64-pc-windows-msvc.exe`, other `goliath-native-host-*.exe` builds, then `src-tauri/binaries/goliath-native-host.exe`.

`scripts/release.mjs` (`npm run release:prepare`):

| Option | Effect |
|---|---|
| `--version <ver>` | Override version (default: `package.json`; must agree with `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`) |
| `--tag <tag>` | Release tag for manifest URLs (default `v<version>`) |
| `--notes-file <path>` | Release notes file (default: `docs/release-notes/v<version>.md` when present, otherwise a short generated note) |
| `--pub-date <iso>` | Fixed `pub_date` (default: `SOURCE_DATE_EPOCH` or current UTC time, to the second) |
| `--installer <path>` | Explicit NSIS installer instead of discovering one under `src-tauri/target/release/bundle/nsis/` |
| `--release-dir <dir>` | Output directory (default `release`) |
| `--no-extensions-build` | Skip `scripts/build-extensions.mjs` and reuse existing `extensions/dist/` artifacts |
| `--check` | Only validate the existing release directory |

`scripts/release-manifest.mjs --check` validates `release/latest.json`, `release/SHA256SUMS.txt` and every referenced file (SHA-256, size, URL shape, MZ/PK headers). Use `--release-dir`, `--version` and `--tag` to check a different folder or expected tag.

### How release.mjs finds things

1. **Extensions:** runs `scripts/build-extensions.mjs` (if present) unless `--no-extensions-build`; expects `extensions/dist/goliath-chrome-<version>.zip`, `goliath-firefox-<version>.zip` and `goliath-firefox-<version>.xpi`, and copies them into `release/`.
2. **Installer:** scans `src-tauri/target/release/bundle/nsis/` for `*.exe` (preferring names containing `setup`, the version and `x64`) and copies the best match to `release/GoliathDownloadManager-<version>-Setup-x64.exe`. If no bundle output exists it reuses an existing `release/GoliathDownloadManager-<version>-Setup-x64.exe` with a notice.
3. **Portable ZIP:** must already exist at `release/GoliathDownloadManager-<version>-portable-x64.zip` (run `npm run portable:make`).
4. **Write + verify:** computes SHA-256 and byte sizes for the installer, portable ZIP and extension packages, writes `release/latest.json` and `release/SHA256SUMS.txt`, then re-validates everything on disk.

Every missing input produces an actionable error (which file, which command builds it); nothing is faked or skipped silently.

## 6. Installing and running the build output

### Installer

- Output: `src-tauri/target/release/bundle/nsis/Goliath Download Manager_1.1.4_x64-setup.exe` (Tauri's raw name), staged by `release.mjs` as `release/GoliathDownloadManager-1.1.4-Setup-x64.exe`.
- Double-click and approve UAC. Installs to `C:\Program Files\Goliath Download Manager` with Start Menu shortcut, uninstall entry and the native host executable beside the app.
- Silent install (used by the updater): `GoliathDownloadManager-1.1.4-Setup-x64.exe /S`. Elevation is requested through the installer manifest.
- Uninstall from **Settings → Apps → Installed apps → Goliath Download Manager**.

### Portable

- Output: `release/GoliathDownloadManager-1.1.4-portable-x64/` and `release/GoliathDownloadManager-1.1.4-portable-x64.zip`.
- Contents: `goliath-download-manager.exe`, `goliath-native-host.exe`, `portable.flag`, `README.txt`, `LICENSE` inside the top-level folder `GoliathDownloadManager-1.1.4-portable-x64/`.
- Extract anywhere writable and run `goliath-download-manager.exe`. No admin rights or installation needed.
- The ZIP uses fixed timestamps, so rebuilding from identical inputs produces the same archive bytes.

### Where artifacts land

| Artifact | Location |
|---|---|
| Frontend production bundle | `dist/` |
| Staged native host sidecars | `src-tauri/binaries/goliath-native-host-x86_64-pc-windows-msvc.exe`, `src-tauri/binaries/goliath-native-host.exe` |
| Main executable (release) | `src-tauri/target/release/goliath-download-manager.exe` (+ `goliath-native-host.exe` beside it) |
| NSIS installer (raw) | `src-tauri/target/release/bundle/nsis/Goliath Download Manager_1.1.4_x64-setup.exe` |
| Extension packages | `extensions/dist/goliath-chrome-1.1.4.zip`, `goliath-firefox-1.1.4.zip`, `goliath-firefox-1.1.4.xpi` |
| Portable folder + ZIP | `release/GoliathDownloadManager-1.1.4-portable-x64/`, `release/GoliathDownloadManager-1.1.4-portable-x64.zip` |
| Installer (canonical) | `release/GoliathDownloadManager-1.1.4-Setup-x64.exe` |
| Updater manifest | `release/latest.json` |
| Checksums | `release/SHA256SUMS.txt` |
| App data (runtime) | `%APPDATA%\GoliathDownloadManager\` |

`dist/`, `src-tauri/target/`, `src-tauri/binaries/`, `native-host/target/`, `extensions/dist/` and `release/` are gitignored.

## 7. Continuous integration

`.github/workflows/ci.yml` runs on `windows-latest` for pushes to `main`, pull requests and manual dispatch:

1. Checkout, Node 24 (`actions/setup-node@v4`, npm cache), Rust stable with `x86_64-pc-windows-msvc` (`dtolnay/rust-toolchain@stable`), Rust cache (`Swatinem/rust-cache@v2`).
2. `npm ci`, `npm run build`, then `npm test` (guarded to run frontend tests only if `tests/extensions.test.mjs` is not present yet).
3. `npm run extensions:build`, native-host tests, `npm run sidecar:prepare`, Rust backend tests.
4. Syntax-check the release scripts and verify the expected sidecar and extension artifacts exist.

`.github/workflows/release.yml` builds, signs nothing, and publishes the GitHub Release for `v*` tags (see [RELEASING.md](RELEASING.md)).

## 8. Troubleshooting

| Symptom | Fix |
|---|---|
| `cargo` / `rustc` not found | Install Rust from https://rustup.rs, reopen the terminal, confirm `rustc -vV` reports `host: x86_64-pc-windows-msvc` |
| `link.exe not found` or `msvc` errors | Install Visual Studio Build Tools with **Desktop development with C++** (MSVC v143 + Windows SDK), then reopen the terminal |
| `failed to load manifest ... frontendDist` / missing `dist` during `cargo test` | Run `npm run build` first so `dist/` exists, then `npm run sidecar:prepare`, then the Rust tests |
| `externalBin` / sidecar missing errors in `tauri dev` or `tauri build` | Run `npm run sidecar:prepare`; confirm `src-tauri/binaries/goliath-native-host-x86_64-pc-windows-msvc.exe` exists |
| `goliath-native-host.exe` not found in the portable package | `npm run sidecar:prepare` not run, or wrong triple: check `rustc -vV` host; pass `--target` if cross-building |
| `npm run release:prepare` fails with "Missing extension artifact(s)" | Run `npm run extensions:build` (without `--no-extensions-build`) and confirm the version in `package.json` matches the built filenames |
| `release:prepare` fails with "Portable ZIP not found" | Run `npm run portable:make` after `npm run tauri:build` |
| `release:prepare` fails with "Installer not found" | Run `npm run tauri:build`; check `src-tauri/target/release/bundle/nsis/` for the setup exe, or pass `--installer <path>` |
| `latest.json` validation fails | Run `node scripts/release-manifest.mjs --check` for the detailed list of failing checks |
| Download fails with `insufficient_space` | The destination drive lacks room for the preallocated partial file (the error shows required vs available space and the destination folder). Free some space, or change **Settings → Download folder** to a drive with enough room, then **Retry** the download — the retry uses the new folder. |
| WebView window is blank or fails to start | Install/repair the WebView2 Evergreen Runtime |
| `Port 1420 is already in use` | Stop the other Vite/`tauri dev` instance (Vite uses `strictPort`) |
| Build fails with "Access is denied" / file in use | Close running Goliath instances from the tray (the exe is locked while running), then rebuild |
| `npm ci` fails building `sharp` / `@resvg/resvg-js` | Use 64-bit Node 24 on Windows x64; remove `node_modules` and `package-lock.json` changes, then run `npm ci` again |
| NSIS/WebView2 tooling download fails behind a proxy | Configure `HTTPS_PROXY`/`HTTP_PROXY` for the terminal and rerun `npm run tauri:build` |
| SmartScreen warns when running the installer | Expected for unsigned binaries; choose **More info → Run anyway**, or verify `SHA256SUMS.txt` first |
| Antivirus scans slow every build | Exclude the repository's `src-tauri/target` and `native-host/target` folders from real-time scanning |
| Path-too-long errors on Windows | Enable long path support (`git config --system core.longpaths true`) or clone into a shorter path such as `C:\dev\goliath` |
| Extension integration points to a missing host | Re-run **Install browser integration** in **Extensions** after building/running from a different location; see [EXTENSIONS.md](EXTENSIONS.md) |
| `tests/extensions.test.mjs` missing | Run `npm run extensions:build` / ensure extension tests are checked in; `npm test` requires the file |
| `node --test` or `vitest` leaves caches | `coverage/`, `.vitest/` and `release/` are gitignored; clean them freely |

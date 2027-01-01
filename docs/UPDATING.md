# Updating Goliath

Goliath Download Manager has a built-in updater. It checks a small JSON manifest hosted on GitHub Releases, downloads the right package for your installation type in the background, verifies its SHA-256 checksum, and then applies the update cleanly.

For the maintainer release procedure, see [RELEASING.md](RELEASING.md).

## Where updates come from

Default manifest URL:

```text
https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json
```

- `releases/latest/download/<asset>` always resolves to the newest **published, non-prerelease** GitHub Release for the repository.
- The manifest URL can be changed in **Settings → Update manifest URL** (useful for forks, mirrors, enterprise hosting or testing). Leaving the field empty restores the default.
- The manifest lists asset URLs under `https://github.com/harrykaripidis/goliath-download-manager/releases/download/v<version>/<filename>`, so every advertised binary lives in the matching GitHub Release.

## Manifest schema

`latest.json` follows this schema (SPEC §5.6):

```json
{
  "version": "1.1.4",
  "notes": "Release notes...",
  "pub_date": "2026-12-31T12:00:00Z",
  "assets": {
    "installer": {
      "url": "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.1.4/GoliathDownloadManager-1.1.4-Setup-x64.exe",
      "sha256": "<64 lowercase hex characters>",
      "size": 12345678,
      "filename": "GoliathDownloadManager-1.1.4-Setup-x64.exe"
    },
    "portable": {
      "url": "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.1.4/GoliathDownloadManager-1.1.4-portable-x64.zip",
      "sha256": "<64 lowercase hex characters>",
      "size": 12345678,
      "filename": "GoliathDownloadManager-1.1.4-portable-x64.zip"
    }
  }
}
```

| Field | Rules |
|---|---|
| `version` | Semantic version (`MAJOR.MINOR.PATCH`, optional prerelease/build metadata); a leading `v` is ignored when comparing |
| `notes` | Release notes text shown in **About & Updates** |
| `pub_date` | ISO 8601 timestamp in UTC, e.g. `2026-12-31T12:00:00Z` |
| `assets.installer` | Used when Goliath runs as the installed (Program Files) app. `url` must be **https**, `sha256` exactly 64 lowercase hex characters, `size` a positive integer, `filename` a plain file name |
| `assets.portable` | Used when Goliath runs in portable mode (same validation rules) |

If the manifest is unreachable or invalid, the app reports a descriptive error (`update_check_failed: ...`, `update_manifest_invalid`) and leaves the current installation untouched.

## Checking for updates

- **On startup:** when `autoCheckUpdates` is enabled (the default), the backend checks in the background after a short delay (~3 s) and emits `update://available` with the `UpdateInfo` if a newer version exists. **About & Updates** shows a banner/dot.
- **On demand:** the frontend calls `check_for_update` when **About & Updates** opens and when you press **Check for updates**.
- **Version comparison:** the manifest `version` and the running app version (`CARGO_PKG_VERSION`, `1.1.4`) are compared as semantic versions after stripping an optional leading `v`. An update is offered only when the manifest version is strictly newer.
- **Asset selection:** `check_for_update` keeps the selected `UpdateInfo` (`assetKind: "installer" | "portable"`) from `AppInfo.installMode`.
  - `installer` — no `portable.flag` next to the executable and the path does not contain `portable`; installed under `C:\Program Files\Goliath Download Manager`.
  - `portable` — a `portable.flag` file sits next to the executable, or the executable path contains `portable`.

## Downloading

`download_update` downloads the asset selected by the last check:

- Streams into a `.part` file in `%APPDATA%\GoliathDownloadManager\updates\` (`update-<version>.exe.part` or `update-<version>.zip.part`). After successful verification it is renamed to `update-<version>.exe` (installer) or `update-<version>.zip` (portable). A previously completed file that still matches the manifest hash is reused without downloading again.
- Emits `update://progress` (`{ downloaded, total, speedBps }`, throttled to ~4 Hz) so the UI shows a progress bar and speed.
- Computes SHA-256 while streaming. On completion the hash must equal `assets.<kind>.sha256`; on a mismatch the partial file is **deleted** and the command fails with `checksum_mismatch`.
- Returns `DownloadedUpdate` (`path`, `version`, `sha256`, `filename`, `assetKind`).

## Applying an update

`apply_update` never modifies files while Goliath is running:

1. Goliath writes a PowerShell helper script (`apply-update-<pid>.ps1`) into `%APPDATA%\GoliathDownloadManager\updates\` with fixed content. Paths, the app PID, install kind, executable directory and log file are passed as process arguments — nothing untrusted is interpolated into the script.
2. The helper is spawned detached, and the app exits. The helper first waits for the Goliath PID to terminate (with a timeout and a polling loop), then applies the update and writes its progress to a log file next to the script.

### Installer mode

```powershell
Start-Process -FilePath <downloaded update .exe> -ArgumentList '/S' -Wait
```

- The NSIS installer runs silently (`/S`) and upgrades the per-machine installation in `C:\Program Files\Goliath Download Manager`.
- **Elevation:** because the install is per-machine, the installer manifest triggers a UAC prompt. Approve it to finish the update; declining cancels the upgrade and leaves the current version installed.
- After the installer finishes, the helper relaunches the app from `C:\Program Files\Goliath Download Manager\goliath-download-manager.exe` (or the current executable path).

### Portable mode

1. Extract the downloaded ZIP (with `Expand-Archive`) to a temporary staging folder under `%TEMP%\goliath-update-<id>`.
2. Locate `goliath-download-manager.exe` **recursively** (the archive stores files inside a top-level `GoliathDownloadManager-<version>-portable-x64/` folder).
3. Copy every file from the directory containing that executable into the folder of the currently running Goliath executable, overwriting existing files. `portable.flag` is part of the package, so the updated copy stays portable.
4. Delete the staging folder and relaunch the main executable from the portable folder.

Requirements for portable updates: the portable folder must be writable by the current user, and the app must have fully exited (the helper waits for the PID). Files that cannot be overwritten cause the update to fail; move the folder somewhere writable and try again.

### Portable ZIP layout (updater contract)

```text
GoliathDownloadManager-1.1.4-portable-x64.zip
└── GoliathDownloadManager-1.1.4-portable-x64/
    ├── goliath-download-manager.exe
    ├── goliath-native-host.exe
    ├── portable.flag
    ├── README.txt
    └── LICENSE
```

`scripts/make-portable.mjs` always produces this layout in a deterministic ZIP (fixed timestamps, dependency-free writer). If the extractor or packaging changes, keep the rule: **the updater finds the exe anywhere in the extracted tree and treats its directory as the payload root.**

## Checksums, verification and signing

- **SHA-256 everywhere:** `latest.json` carries the installer and portable checksums; `SHA256SUMS.txt` in the same release lists every binary asset (installer, portable ZIP, Chrome ZIP, Firefox ZIP and XPI). The updater verifies downloads before applying them and deletes mismatched files.
- **No separate manifest signature (yet):** `latest.json` is fetched over HTTPS from GitHub Releases and its integrity depends on TLS and the security of the GitHub repository/account. Binaries are **not code-signed with Authenticode**, so Windows SmartScreen may warn on first run or update.
- **Manual verification:**

  ```powershell
  # Compare against the hash in SHA256SUMS.txt / latest.json
  Get-FileHash .\GoliathDownloadManager-1.1.4-Setup-x64.exe -Algorithm SHA256
  ```

  ```bash
  # Download SHA256SUMS.txt and the assets into one directory, then:
  sha256sum -c SHA256SUMS.txt
  ```

  To validate an entire unpacked release folder, including manifest schema, URL shape, sizes and hashes:

  ```powershell
  node scripts/release-manifest.mjs --check --tag v1.1.4
  ```

- **Stronger verification is planned:** Authenticode code signing and detached signatures for `latest.json` are roadmap items. Until then, advanced users should verify checksums out-of-band (for example from the GitHub Release page in a separate session).

## How the repository and releases are used

| Purpose | Location |
|---|---|
| Source repository | `https://github.com/harrykaripidis/goliath-download-manager` |
| Release tags | `v<version>` (e.g. `v1.1.4`) |
| GitHub Release assets | installer exe, portable zip, `goliath-chrome-*.zip`, `goliath-firefox-*.zip`, `goliath-firefox-*.xpi`, `latest.json`, `SHA256SUMS.txt` |
| Updater manifest (latest stable) | `https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json` |
| Asset download base | `https://github.com/harrykaripidis/goliath-download-manager/releases/download/v<version>/<filename>` |

**Prereleases:** GitHub does not serve prereleases from `releases/latest`, so prerelease tags (e.g. `v1.1.4-beta.1`) are published as prereleases and are never offered automatically. To test one, point `updateManifestUrl` at that release's `latest.json` explicitly.

**Forks and mirrors:** change the constant in the backend, `scripts/release-manifest.mjs` (`REPO_URL`) and your release workflow, or simply host `latest.json` and the binaries anywhere HTTPS-reachable and use the custom manifest URL setting. Asset URLs inside the manifest must remain `https://`.

## Testing updates locally

1. Build two versions (for example `1.0.0` and `1.1.4`) or serve a manifest pointing at a published release.
2. Publish `latest.json` and the assets on an HTTPS endpoint. (Manifest asset URLs must be HTTPS; `http://127.0.0.1` manifests can be used only if the asset URLs they reference are HTTPS.)
3. In Goliath, set **Settings → Update manifest URL** to that `latest.json`, and use **About & Updates → Check for updates**.
4. Observe: available banner → Download progress → SHA-256 pass → **Install & Restart** → helper waits for exit → silent installer or portable replacement → relaunched app reports the new version.
5. Negative tests: corrupt a byte to trigger `checksum_mismatch`; temporarily point `url` at `http://` or truncate `sha256` to trigger `update_manifest_invalid`; cancel the UAC prompt to confirm the old version remains installed.

When the manifest URL is empty, Goliath uses the default constant from SPEC §1.

## Troubleshooting

| Symptom | Likely cause / fix |
|---|---|
| `update_check_failed: ...` | No network, GitHub unreachable, or `latest.json` missing from the latest release (draft/prerelease release, or assets not uploaded). |
| `update_manifest_invalid` | Manifest is not valid JSON or violates the rules above (non-https URL, sha256 not 64 lowercase hex chars, size ≤ 0, missing filename/notes/version). |
| `checksum_mismatch` | Download was corrupted or the manifest does not match the uploaded asset. The file was deleted; retry, and maintainers should re-run `npm run release:prepare` for the release. |
| Update never appears | Running version is already ≥ manifest version; `latest.json` is from a prerelease; or **Check for updates** was used against a stale/cached manifest URL. |
| Installer update does nothing after UAC | The UAC prompt was declined or another installer instance is running. Run the downloaded setup manually from `%APPDATA%\GoliathDownloadManager\updates\`. |
| Portable update fails to replace files | The portable folder is read-only or Goliath is still running from it. Close all instances (including tray), ensure write access, retry. |
| Downloading the portable update yields the installer | Goliath did not detect portable mode. Keep `portable.flag` next to `goliath-download-manager.exe`, or ensure the folder path contains `portable`. |
| App still shows the old version after restart | The helper relaunches the executable from the updated location; check that no second copy is pinned to the taskbar/tray and that the install directory was actually replaced. |

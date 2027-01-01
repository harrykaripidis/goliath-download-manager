# Releasing Goliath

This is the maintainer runbook for publishing a new Goliath Download Manager version to GitHub Releases. Releases are produced on a Windows runner by `.github/workflows/release.yml`; the same steps can be reproduced locally.

## 1. Release assets

Every release publishes exactly these assets:

| Asset | Built by | Notes |
|---|---|---|
| `GoliathDownloadManager-<version>-Setup-x64.exe` | `npm run tauri:build` → `release.mjs` | NSIS per-machine installer; Tauri's raw output is `src-tauri/target/release/bundle/nsis/Goliath Download Manager_<version>_x64-setup.exe` (`release.mjs` discovers it by glob and copies it under the canonical name) |
| `GoliathDownloadManager-<version>-portable-x64.zip` | `npm run portable:make` | Portable bundle with top-level folder `GoliathDownloadManager-<version>-portable-x64/` |
| `goliath-chrome-<version>.zip` | `npm run extensions:build` → staged by `release.mjs` | Chrome/Edge unpacked extension package |
| `goliath-firefox-<version>.zip` | `npm run extensions:build` → staged by `release.mjs` | Firefox package |
| `goliath-firefox-<version>.xpi` | `npm run extensions:build` → staged by `release.mjs` | Unsigned Firefox add-on package |
| `latest.json` | `npm run release:prepare` | Updater manifest (installer + portable only), schema in [UPDATING.md](UPDATING.md) |
| `SHA256SUMS.txt` | `npm run release:prepare` | SHA-256 sums for the five binary assets in `sha256sum` format |

The GitHub Release body also contains the release notes and checksums. The portable folder `release/GoliathDownloadManager-<version>-portable-x64/` is a staging by-product and is **not** uploaded.

## 2. Version bump checklist

All version numbers must agree before tagging. `scripts/release.mjs` refuses to generate a manifest when `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml` disagree, and the release workflow refuses a tag that does not equal `v<package.json version>`.

1. Bump `version` in:
   - `package.json` (and `package-lock.json` — `npm version <version> --no-git-tag-version` updates both)
   - `src-tauri/tauri.conf.json`
   - `src-tauri/Cargo.toml` (`[package] version`), then refresh `src-tauri/Cargo.lock` (e.g. `cargo metadata --manifest-path src-tauri/Cargo.toml --format-version 1 > $null`)
   - `native-host/Cargo.toml` (keep in sync; `release.mjs` only notes a difference, but consistency is expected)
   - extension version and manifest templates: `scripts/extension-id.mjs` (`EXTENSION_VERSION`), `extensions/shared/manifest.chrome.json` and `extensions/shared/manifest.firefox.json` (the build script syncs these into the browser folders), so the packages written to `extensions/dist/` carry the new version
2. Add release notes (recommended): `docs/release-notes/v<version>.md`. If present, it becomes the `notes` field in `latest.json` and the GitHub Release body. Keep it readable as plain text in the in-app update card (short paragraphs and `-` bullets, no required Markdown features). If absent, a short default note is generated.
3. Update documentation if behaviour, requirements or limitations changed (`README.md`, this folder).
4. Run the full local verification (next section) and make sure `main` is green in the [CI workflow](https://github.com/harrykaripidis/goliath-download-manager/actions/workflows/ci.yml).

## 3. Local dry run (optional but recommended)

From a clean checkout on Windows with the toolchain from [BUILD_AND_TEST.md](BUILD_AND_TEST.md):

```powershell
npm ci
npm test
npm run test:rust
npm run extensions:build
npm run tauri:build
npm run portable:make
npm run release:prepare
node scripts/release-manifest.mjs --check --version 1.1.4 --tag v1.1.4
```

Or run the Rust tests in the CI order (`npm run build`, extension tests, native-host tests, `npm run sidecar:prepare`, then `cargo test --manifest-path src-tauri/Cargo.toml`).

After `npm run release:prepare`, `release/` contains:

```text
release/
├── GoliathDownloadManager-1.1.4-Setup-x64.exe
├── GoliathDownloadManager-1.1.4-portable-x64.zip
├── GoliathDownloadManager-1.1.4-portable-x64/        (staging folder, not uploaded)
├── goliath-chrome-1.1.4.zip
├── goliath-firefox-1.1.4.zip
├── goliath-firefox-1.1.4.xpi
├── latest.json
└── SHA256SUMS.txt
```

Quick smoke test before tagging:

1. Run `release/GoliathDownloadManager-1.1.4-Setup-x64.exe`, confirm installation into `C:\Program Files\Goliath Download Manager`, launch the app, check the version in **About & Updates**.
2. Extract the portable ZIP, run it, confirm **Extensions** reports portable/installed assets correctly.
3. Optional: test the in-app update against a previous release or a locally hosted manifest.

### Script cheat sheet

| Command | Purpose |
|---|---|
| `npm run sidecar:prepare` | Build `native-host` release and stage `src-tauri/binaries/goliath-native-host-<triple>.exe` (+ unversioned copy) |
| `npm run extensions:build` | Sync, validate, test and package the extensions into `extensions/dist/` |
| `npm run tauri:build` | Sidecar + frontend + Rust build + NSIS installer |
| `npm run portable:make` | Assemble portable folder and deterministic ZIP |
| `npm run release:prepare` | Build extensions, stage everything, write and verify `latest.json` + `SHA256SUMS.txt` |
| `node scripts/release-manifest.mjs --check` | Validate an existing `release/` directory (schema, URLs, sizes, hashes, MZ/PK headers) |

`release:prepare` options: `--version`, `--tag`, `--notes-file`, `--pub-date`, `--installer`, `--release-dir`, `--no-extensions-build`, `--check`. Full descriptions are in [BUILD_AND_TEST.md](BUILD_AND_TEST.md#release-script-options). Examples:

```powershell
npm run release:prepare -- --notes-file docs/release-notes/v1.1.4.md
npm run release:prepare -- --tag v1.1.4 --pub-date 2026-12-31T12:00:00Z
$env:SOURCE_DATE_EPOCH = "1798718400"; npm run release:prepare
```

## 4. Tag and publish

```powershell
git add -A
git commit -m "Release v1.1.4"
git push origin main

git tag -a v1.1.4 -m "Goliath Download Manager 1.1.4"
git push origin v1.1.4
```

Pushing a tag matching `v*` triggers `.github/workflows/release.yml`. You can also start it manually from **Actions → Release → Run workflow** with an optional `tag` input (defaults to `v<package.json version>`; run it from `main`). The tag must equal `v<package.json version>` — the workflow fails fast otherwise.

### What the release workflow does

1. **Setup** — `windows-latest`, Node 24 (`actions/setup-node@v4`, npm cache), Rust stable with target `x86_64-pc-windows-msvc` (`dtolnay/rust-toolchain@stable`), `Swatinem/rust-cache@v2`, `npm ci`.
2. **Resolve version/tag** — validates the tag against `package.json` and exports `VERSION` and `TAG`.
3. **Build** — `npm run extensions:build` → `npm run sidecar:prepare` → `npm run tauri:build` (frontend + Rust + NSIS per-machine installer) → `npm run portable:make`.
4. **Manifest** — `npm run release:prepare -- --tag "$TAG"` stages the installer and extension packages, writes `latest.json` and `SHA256SUMS.txt` (using `docs/release-notes/v<version>.md` when present) and verifies them; `node scripts/release-manifest.mjs --check --version "$VERSION" --tag "$TAG"` re-checks the files on disk.
5. **Artifacts** — `actions/upload-artifact@v4` stores the seven uploaded files as the `goliath-release-assets` workflow artifact (14-day retention) for inspection even if publishing fails.
6. **GitHub Release** — using the `gh` CLI with `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}` (workflow permission `contents: write`):
   - Creates the release for the tag with title `Goliath Download Manager <version>`, the body built from the notes plus a fenced `SHA256SUMS.txt` block, and uploads the seven files listed in [§1](#1-release-assets).
   - If the release already exists (re-run of a failed job), it edits the title/notes and re-uploads the assets with `--clobber`.
   - Versions containing a hyphen (e.g. `1.1.4-beta.1`) are published with `--prerelease --latest=false`, so `releases/latest/download/latest.json` keeps pointing at the latest stable release.
7. **Summary** — writes tag, version and checksums to the job summary.

No repository secrets beyond the automatic `GITHUB_TOKEN` are required. If you later add code signing, store certificates/keys as encrypted secrets and reference them only in the workflow.

## 5. Verify the published release

Run these checks after the workflow finishes:

1. **Release page:** `https://github.com/harrykaripidis/goliath-download-manager/releases/latest` lists the seven assets with the exact names above (and no portable folder, no `README.txt`, no debug symbols).
2. **Updater manifest:** fetch the URL the app uses (cache-busted):
   ```powershell
   (Invoke-WebRequest "https://github.com/harrykaripidis/goliath-download-manager/releases/latest/download/latest.json?ts=$(Get-Date -UFormat %s)").Content
   ```
   Confirm `version`, `notes`, `pub_date`, that both asset URLs use `https://github.com/harrykaripidis/goliath-download-manager/releases/download/v<version>/<filename>`, and that `sha256`/`size` match the downloaded files.
3. **Checksums:** download all five binary assets plus `SHA256SUMS.txt` into one folder and verify:
   ```powershell
   Get-Content .\SHA256SUMS.txt | ForEach-Object {
     $hash, $name = $_ -split '\s+', 2
     $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $name).Hash.ToLower()
     "{0}  {1}" -f ($(if ($hash -eq $actual) { 'OK  ' } else { 'FAIL' })), $name
   }
   ```
   On Linux/macOS: `sha256sum -c SHA256SUMS.txt`. Or run `node scripts/release-manifest.mjs --check` on the unpacked folder.
4. **Install on a clean Windows VM:** run the setup exe (UAC → Program Files), launch, add a download, switch EN↔ΕΛ and dark/light, load the browser extension from the in-app installer, quit via tray.
5. **Portable sanity:** extract `GoliathDownloadManager-<version>-portable-x64.zip`, confirm the top-level folder contains the five expected files, run `goliath-download-manager.exe`, and check `installMode` behaviour (portable update downloads the ZIP asset).
6. **Upgrade path:** with the previous release installed, use **About & Updates** in the new build (or point the previous build at this release) to confirm check → download with progress → SHA-256 verification → silent installer or portable replacement → relaunch on the new version. Cancel a UAC prompt once to confirm the old version remains intact.
7. **Extensions:** load the Chrome and Firefox unpacked extensions, confirm auto-capture, Link Grabber suggestions and the popup connection status work end-to-end.

## 6. Determinism and reproducibility

- **Portable ZIP:** `scripts/make-portable.mjs` sorts entries, writes UTF-8 names, stores files inside the top-level folder and uses a fixed DOS timestamp (2026-01-01 00:00:00, or `SOURCE_DATE_EPOCH` when set). Given identical input binaries and LICENSE, the ZIP is byte-for-byte identical.
- **Manifest and checksums:** `latest.json` is pretty-printed with two spaces, LF endings and no trailing spaces; pass `--pub-date` (or set `SOURCE_DATE_EPOCH`) for a reproducible `pub_date`. `SHA256SUMS.txt` is sorted by filename with two spaces between hash and name and LF endings. URLs are derived solely from the tag and canonical filenames.
- **Native builds:** the Rust/Tauri/NSIS binaries themselves are **not** bit-for-bit reproducible (toolchain versions, embedded timestamps and paths). Always publish the checksums generated from the exact artifacts being uploaded; never copy checksums between builds.
- `release.mjs` re-verifies everything it writes (hashes, sizes, URL shape, MZ/PK headers) before reporting success.

## 7. Rollback and re-runs

- **Failed job after partial upload:** re-run the failed jobs in GitHub Actions, or re-run the workflow via `workflow_dispatch` with the same tag. Existing releases are updated in place (`gh release upload --clobber`) and the manifest/checksums are regenerated deterministically from the rebuilt artifacts.
- **Bad release already published:** if clients may have seen it, prefer shipping a fixed patch version rather than silently replacing binaries under the same tag. To withdraw a release entirely:
  ```powershell
  gh release delete v1.1.4 --yes        # remove the GitHub Release (and its assets)
  git push origin :refs/tags/v1.1.4     # delete the remote tag if it was wrong
  git tag -d v1.1.4                     # delete the local tag
  ```
  After deletion, `releases/latest` and the updater manifest fall back to the previous release. Fix the issue, bump the patch version, and tag again.
- **Prerelease mistakes:** delete or edit the prerelease; stable `latest` is unaffected.

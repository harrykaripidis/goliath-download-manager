# Browser Extensions

Goliath ships optional **Chrome/Edge** and **Firefox** Manifest V3 extensions plus a native messaging host. Together they let Goliath take over browser downloads automatically, suggest downloadable links found in page traffic, and accept handoffs from context menus and the popup.

- Chrome/Edge/Chromium extension source: `extensions/chrome/` (ID `joeegnkoklflfgmgdmjbedpndolidlob`, pinned by the manifest `key`)
- Firefox extension source: `extensions/firefox/` (add-on ID `goliath@goliath-download-manager.app`, minimum Firefox 115)
- Shared logic: `extensions/shared/` (detection rules, background script, popup, common helpers, manifest templates)
- Native host crate: `native-host/` → `goliath-native-host.exe`
- Native messaging host name: `com.goliath.download_manager`

## How it works

```text
Browser (extension: background.js)
   │  runtime.sendNativeMessage("com.goliath.download_manager", { id, type, payload })
   ▼
goliath-native-host.exe  (spawned by the browser; 4-byte LE length + UTF-8 JSON on stdio)
   │  reads %APPDATA%\GoliathDownloadManager\bridge.json  →  port + bearer token
   │  launches goliath-download-manager.exe if the bridge is not reachable (wait ≤ 15 s)
   ▼
Goliath app  (axum on 127.0.0.1:<port>)
   POST /v1/bridge   Authorization: Bearer <token>
   { "id": ..., "type": "download" | "suggest" | "ping", "payload": { ... } }
```

- **`download`** — `browserCaptureEnabled` must be on. Goliath deduplicates URLs that are already queued, downloading or paused and creates a `source = "browser"` download. It starts immediately when `browserCaptureAutoStart` is on; otherwise it appears queued/paused.
- **`suggest`** — adds the URL to the Link Grabber inbox (never starts a download by itself). Cookies, referrer, user agent, filename, MIME type and size are stored with the entry for later use.
- **`ping`** — returns connection status and capabilities (`captureEnabled`, `autoStart`). The host also launches the app for `ping`, so opening the popup can start Goliath; there are no unsolicited background pings.
- Errors come back as `{ "id", "ok": false, "error": "..." }` with codes such as `app_unavailable`, `capture_disabled`, `invalid_url`, `unknown_type`.

## Setup

> [!NOTE]
> **"Goliath native host not installed" / "Couldn't reach Goliath" in the popup is expected at first.** The extension can only connect after the Windows app has been built or installed and has run **Extensions → Install browser integration**, which registers the native messaging host (manifests + registry keys). Once registered, Goliath launches automatically when the popup sends `ping` — you do not need to start it beforehand.
>
> **Using IDM or another download manager?** If Internet Download Manager (or a similar tool) is installed, disable its browser integration while testing Goliath capture. Only one download manager can intercept a browser download first; an active IDM integration will take downloads before Goliath's extension sees them.

### Recommended: the in-app installer

1. Open **Goliath Download Manager → Extensions**.
2. Click **Install browser integration**. This:
   - extracts the bundled extensions to `%APPDATA%\GoliathDownloadManager\extensions\chrome` and `...\extensions\firefox` (replacing earlier copies);
   - writes native-host manifests to `%APPDATA%\GoliathDownloadManager\native-host\`:
     - `com.goliath.download_manager.chrome.json` — `allowed_origins: ["chrome-extension://joeegnkoklflfgmgdmjbedpndolidlob/"]`
     - `com.goliath.download_manager.firefox.json` — `allowed_extensions: ["goliath@goliath-download-manager.app"]`
   - registers per-user (HKCU) registry keys pointing at those manifests:

     | Browser family | Registry key (default value = manifest path) |
     |---|---|
     | Chrome | `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.goliath.download_manager` |
     | Edge | `HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.goliath.download_manager` |
     | Chromium | `HKCU\Software\Chromium\NativeMessagingHosts\com.goliath.download_manager` |
     | Firefox | `HKCU\Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager` |

   - resolves the native host executable next to the app (`goliath-native-host.exe`, falling back to the target-triple name).
3. Load the extension once in each browser (below). The Extensions view shows live status: browser found, extracted copy present, manifest written, registry key registered, host executable present.
4. Use **Open extensions page** in each browser card to jump straight to the right page.

> Re-run **Install browser integration** after moving the app, switching between the installed and portable builds, or switching between `npm run tauri:dev` and a packaged build, so the manifest `path` points at the right `goliath-native-host.exe`.

**Uninstall browser integration** removes the registry keys, native manifests and extracted extension folders. Extension packages embedded in the app are untouched.

### Manual loading — Chrome, Edge, Chromium

1. Make sure the native host is registered — either via **Install browser integration**, or manually by creating the native-host manifest and registry key listed above.
2. Open `chrome://extensions` (or `edge://extensions`).
3. Enable **Developer mode** (top right).
4. Click **Load unpacked** and select the extracted folder:
   `%APPDATA%\GoliathDownloadManager\extensions\chrome`
   (or `extensions/chrome` from a repository checkout after running `npm run extensions:build`).
5. Because the manifest pins a public `key`, the extension ID is always **`joeegnkoklflfgmgdmjbedpndolidlob`** — matching the native-host `allowed_origins`.
6. Pin the Goliath icon from the puzzle-piece menu for quick access.

An unpacked extension persists across browser restarts, but Chrome shows the standard "unpacked extension" developer notice and may prompt to disable developer-mode extensions on startup.

### Manual loading — Firefox

1. Register the native host (via **Install browser integration** or manually with the Firefox manifest and `HKCU\Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager`).
2. Open `about:debugging#/runtime/this-firefox`.
3. Click **Load Temporary Add-on…** and choose
   `%APPDATA%\GoliathDownloadManager\extensions\firefox\manifest.json`
   (or `extensions/firefox/manifest.json` in the repository).
4. The add-on appears with ID `goliath@goliath-download-manager.app` and stays active until Firefox closes. Reload it after every browser restart.

### Optional: `extensions/dist` packages

`npm run extensions:build` produces ready-to-install archives:

| File | Use |
|---|---|
| `goliath-chrome-<version>.zip` | Unzip and **Load unpacked** (or use as a packaging source) |
| `goliath-firefox-<version>.zip` | Inspect/build source archive |
| `goliath-firefox-<version>.xpi` | Unsigned Firefox package; usable as a temporary add-on or after signing |

These archives are **not signed by browser vendors**.

## Features

| Feature | Behaviour |
|---|---|
| Browser download capture | `downloads.onCreated` with an HTTP(S) URL: cancel the browser download, collect cookies with `cookies.getAll({ url })`, send `download` (URL, filename, referrer, user agent, page URL, `Cookie` header). Duplicate URLs are suppressed for 15 s. If the handoff fails, a notification explains that Goliath is unavailable and the browser download is **not** restarted — retry from the popup. |
| Request suggestions | `webRequest.onHeadersReceived` on `main_frame`, `object` and `xmlhttprequest` detects attachments (`Content-Disposition: attachment`), binary/downloadable MIME types and known downloadable URL extensions. HLS/DASH segments, `206` partial responses, already-handled URLs and recent duplicates are skipped. Matching responses are suggested to the Link Grabber inbox without disturbing the browser request. |
| Context menus | **Download with Goliath** on links, images, video and audio; plus sending the current page. |
| Popup | Connection status (`ping`), toggles for **Auto-capture browser downloads** and **Capture links from requests**, current tab URL with **Send this page to Goliath**, the last 10 recent handoffs/suggestions, and help/copy actions. |
| Native host auto-launch | The host starts Goliath when needed and waits up to 15 s for the bridge, so the first popup click or download can launch the app. |
| Dedupe and persistence | Extension settings live in browser storage; recent handoffs are kept in local storage for the popup list. |

The app's own Settings still gate everything: if **Capture browser downloads and links** (`browserCaptureEnabled`) is off, both `download` and `suggest` return `capture_disabled`; `browserCaptureAutoStart` decides whether handed-off downloads start immediately.

## Permissions explained

**Chrome / Edge manifest** (`extensions/shared/manifest.chrome.json`)

| Permission | Why Goliath needs it |
|---|---|
| `nativeMessaging` | Talk to `goliath-native-host.exe` using the registered host name |
| `downloads` | Detect new browser downloads (`downloads.onCreated`) to hand them to Goliath, and read suggested filenames |
| `cookies` | Build the `Cookie` header for the download's own URL so authenticated/private downloads succeed |
| `storage` | Persist popup toggles, connection preferences and the recent handoffs list |
| `webRequest` | Observe response headers (`onHeadersReceived`, non-blocking) to detect downloadable responses |
| `contextMenus` | Add "Download with Goliath" entries to the right-click menu |
| `notifications` | Inform you when Goliath could not be reached or a handoff failed |
| `tabs` | Read the active tab's URL for "Send this page to Goliath" and the popup |
| `host_permissions: http://*/*, https://*/*` | Required to observe download responses and collect cookies for any HTTP(S) site you download from |

**Firefox manifest** uses the same set, with `menus` instead of `contextMenus` and `host_permissions: ["<all_urls>"]`; the background runs as an event page (`background.scripts`: `common.js`, `detection.js`, `background.js`).

Goliath does not read page contents, form data or browsing history through these permissions. Cookies are collected only for the URL being downloaded or suggested.

## Debugging

**Chrome / Edge**

- `chrome://extensions` → Goliath card → **service worker** link ("Inspect views") opens DevTools for the background script; errors appear on the card.
- Click the toolbar icon → right-click inside the popup → **Inspect** for popup logs.
- Test the native host directly from the service-worker console:
  ```js
  chrome.runtime.sendNativeMessage(
    'com.goliath.download_manager',
    { id: 'test-1', type: 'ping', payload: {} },
    (response) => console.log(chrome.runtime.lastError || response),
  );
  ```
- Check the registry mapping:
  ```powershell
  reg query "HKCU\Software\Google\Chrome\NativeMessagingHosts\com.goliath.download_manager" /ve
  reg query "HKCU\Software\Microsoft\Edge\NativeMessagingHosts\com.goliath.download_manager" /ve
  ```
- Confirm the native manifest JSON is valid and its `path` points to an existing `goliath-native-host.exe`.

**Firefox**

- `about:debugging#/runtime/this-firefox` → Goliath → **Inspect** opens the add-on's console.
- Browser Console (`Ctrl+Shift+J`) shows background and native-messaging errors, including "No such native application com.goliath.download_manager".
- Check the registry mapping:
  ```powershell
  reg query "HKCU\Software\Mozilla\NativeMessagingHosts\com.goliath.download_manager" /ve
  ```
- Remember that temporary add-ons are removed on restart; reload `manifest.json`.

**Bridge and native host**

- `bridge.json` exists only while Goliath is running: `%APPDATA%\GoliathDownloadManager\bridge.json` contains `port`, `token`, `pid`, `version`, `app`.
- Health check without auth:
  ```powershell
  $b = Get-Content "$env:APPDATA\GoliathDownloadManager\bridge.json" | ConvertFrom-Json
  Invoke-RestMethod "http://127.0.0.1:$($b.port)/v1/health"
  ```
- The native host writes diagnostics to **stderr only**; stdout is strictly the native-messaging protocol. Never add `println!`/`console.log` to stdout in host code.
- If the browser reports `app_unavailable`, start Goliath manually and check `GOLIATH_APP_EXE` (optional override for the app path the host launches) and the host's sibling `goliath-download-manager.exe`.

**Common issues**

| Symptom | Likely cause / fix |
|---|---|
| Popup says "Goliath native host not installed" or "Couldn't reach Goliath" | Expected until Goliath is built/installed and has run **Extensions → Install browser integration** to register the native host. After that, Goliath launches automatically for `ping`; if it still fails, verify the registry key and manifest `path` below. |
| Downloads are intercepted by IDM (or another download manager) instead of Goliath | Another download manager's browser integration claims the download first. Disable its browser extension/integration while testing Goliath capture — only one can intercept a browser download first. |
| "Specified native messaging host not found" | Registry key missing, or manifest `path` points to a missing file. Re-run **Install browser integration**. |
| Chrome: "Access to the specified native messaging host is forbidden" | Extension ID mismatch. Make sure you loaded the bundled Chrome folder whose ID is `joeegnkoklflfgmgdmjbedpndolidlob` and that the native manifest allows it. |
| Popup shows disconnected; Goliath does not launch | The app launched by the host cannot find its sidecar or is blocked; start Goliath manually and check the host path next to it. |
| Browser download still opens in the browser | **Auto-capture browser downloads** toggle is off, `browserCaptureEnabled` is off in Goliath, or Goliath was unreachable (`app_unavailable` notification). |
| Downloads land in Goliath without cookies (login fails) | Cookies permission missing/denied, or the file URL differs from the authenticated URL. Check extension permissions and try again. |
| Inbox receives no suggestions | **Capture links from requests** toggle off, `browserCaptureEnabled` off, response is a range/segment (`206`, `.m3u8`, `.ts`) or URL was recently handled. |
| Firefox add-on disappears after restart | Temporary add-ons are not persisted. Use a signed build or reload after each start. |
| `npm run extensions:build` forgets my local edit | Shared files in `extensions/shared/` are synced into `extensions/chrome` and `extensions/firefox` by the build script; edit shared sources and rebuild. |

## Build and packaging

```powershell
npm run extensions:build   # sync shared files + icons, validate manifests and pinned ID, run tests
npm run test:extensions    # node --test tests/extensions.test.mjs
```

- Icons come from `assets/extension/icon{16,32,48,128}.png`.
- The build validates that the Chrome manifest `key` maps to the pinned ID, that the Firefox gecko ID matches, and writes `extensions/dist/goliath-chrome-<version>.zip`, `goliath-firefox-<version>.zip` and `goliath-firefox-<version>.xpi`.
- `extensions/chrome` and `extensions/firefox` are complete, committed extension folders (loadable unpacked even without running the build, after a checkout that includes synced files).
- The Rust backend embeds both folders at compile time, so always run `npm run extensions:build` before `npm run tauri:build`.

## Security and privacy

- **Local only.** The extension talks to `goliath-native-host.exe`, which talks to `127.0.0.1` on an ephemeral port using a per-launch bearer token from the user's own `bridge.json`. Nothing leaves your machine.
- **Scoped cookies.** Cookies are collected only for the URL being downloaded or suggested, forwarded only to Goliath over loopback, stored locally for that download and never shown in the UI or logged by the host.
- **No telemetry or remote code.** The extensions contain no analytics, no remote scripts and no external network calls beyond what the browser itself does.
- **Least privilege within browser limits.** The `<all_urls>` / `http(s)://*/*` host permission is broad because Goliath must be able to intercept downloads from any site; it uses it only for download capture, response-header inspection and cookie lookup for those URLs.
- **Allow-listed extension identities.** Native manifests accept messages only from the pinned Chrome extension ID or the Goliath Firefox add-on ID.
- **No store review.** Because the extensions are loaded manually and not distributed through browser stores, you can inspect every line of `extensions/` in this repository.

## Store distribution caveat

Goliath 1.1.4 extensions are **not published** on the Chrome Web Store, Microsoft Edge Add-ons or addons.mozilla.org:

- **Chrome/Edge:** must be loaded unpacked in Developer mode. They persist across restarts but display the unpacked-extension notice, and browsers may show a startup prompt about developer-mode extensions.
- **Firefox:** the `.xpi` is unsigned. `about:debugging` temporary add-ons are removed when Firefox exits. Permanent installation requires a signature from Mozilla (AMO listed or unlisted signing) or an enterprise policy / Firefox Developer Edition or Nightly with signature enforcement disabled. `strict_min_version` is `115.0`.
- **Pinned ID:** the Chrome `key` keeps the extension ID stable (`joeegnkoklflfgmgdmjbedpndolidlob`) across machines and rebuilds, which is what makes the pre-registered native host allow-list work without store distribution. Keep the key unchanged.
- **Updates:** extensions are updated by rebuilding the app and reloading the unpacked/temporary extension; the app's updater refreshes the extracted copies in `%APPDATA%` and the native host manifests on the next **Install browser integration**.

# Goliath Download Manager — Privacy Policy

**Last updated: January 1, 2027**

Goliath Download Manager is a local desktop application for Windows and its optional Chrome/Edge and Firefox companion extensions. Goliath does not have user accounts, telemetry, analytics, advertising, or crash-reporting services.

## What stays on your device

- **Downloads, queue, settings and history** are stored locally in `%APPDATA%\GoliathDownloadManager\goliath.db`.
- **Browser-extension setup files and native-host manifests** are stored locally in `%APPDATA%\GoliathDownloadManager\extensions\` and `native-host\`.
- **Downloaded files and partial files** are written only to the folders you choose.
- **Update packages** are downloaded to `%APPDATA%\GoliathDownloadManager\updates\` and checked with SHA-256 before being applied.

## Network connections Goliath makes

- Goliath connects **only to the download URLs you add** (including redirects and mirrors used to complete that download) and sends the standard request headers needed for those downloads.
- When **Check for updates** runs (automatically at startup if enabled, or manually), Goliath fetches `latest.json` from the project's GitHub Releases page. If an update is available and you choose to download it, Goliath downloads the update package from GitHub. GitHub's own privacy policy applies to those requests.
- Goliath does not send browsing history, download contents, file names, or usage statistics to the author or any third party.

## Browser extensions

The Goliath companion extensions in `extensions/chrome` and `extensions/firefox` are open source and perform the following only on your device:

- **Download handoff**: when you start a browser download and auto-capture is enabled, the extension cancels the browser's download, reads the cookies for that URL, and sends the URL, cookies, referrer, user agent, filename and page URL to the **local** Goliath app through the native-messaging host `com.goliath.download_manager`. Goliath uses those values only to request that download on your behalf (for example for files that require you to be signed in).
- **Link suggestions**: the extension inspects response headers with `webRequest.onHeadersReceived` for direct file/download responses and sends matching links to Goliath's local Link Grabber inbox. It does not intercept or modify page content.
- **Context menus and popup**: these send the links or the current page URL you choose to the local Goliath app, and read/update the extension's own local settings and the last 10 recent handoff entries.

The native host talks to Goliath over a loopback-only (`127.0.0.1`) HTTP bridge protected by a per-session bearer token. Cookies and other request headers are never sent to the extension again or to any remote server other than the download URL itself. Extension data is not sold, shared, or used for advertising or analytics. The extensions do not collect or transmit data to the author.

## Permissions

The extensions explain each requested permission in `docs/EXTENSIONS.md`. Broad permissions (`<all_urls>`, `cookies`, `webRequest`, `nativeMessaging`) exist solely to detect downloads and hand them to the local Goliath app, including files behind a login. They are used only for that purpose.

## Your choices

- You can disable browser download capture, link suggestions and clipboard monitoring in Goliath's Settings, and toggle capture in the extension popup.
- Uninstalling the extensions removes their browser storage. You can remove local Goliath data by uninstalling the app and deleting `%APPDATA%\GoliathDownloadManager`.

## Contact

Questions about this policy can be opened as an issue at
<https://github.com/harrykaripidis/goliath-download-manager/issues>.

/*
 * Goliath Download Manager — extension tests.
 * Run with: node --test tests/extensions.test.mjs
 *
 * Covers pure detection logic, native-protocol message shapes, the
 * Chrome/Firefox API adapters (with mocks), the pinned Chrome key -> ID
 * derivation, synced extension sources, manifest validation, the ZIP
 * writer/reader and (when built) the packaged artifacts.
 */
import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

import {
  CHROME_MANIFEST_KEY,
  CHROME_PINNED_ID,
  EXTENSION_NAME,
  EXTENSION_VERSION,
  FIREFOX_ADDON_ID,
  NATIVE_HOST_NAME,
  chromeIdFromDigest,
  computeChromeExtensionId,
  decodeManifestKey,
  isValidChromeId
} from "../scripts/extension-id.mjs";
import { createZip, crc32, readZipEntries, readZipMap } from "../scripts/extension-zip.mjs";
import {
  CHROME_API_PERMISSIONS,
  CHROME_HOST_PERMISSIONS,
  FIREFOX_API_PERMISSIONS,
  FIREFOX_BACKGROUND_SCRIPTS,
  FIREFOX_HOST_PERMISSIONS,
  ICON_SIZES,
  SHARED_BROWSER_FILES,
  isPngBuffer,
  packageFileList,
  pngDimensions,
  validateChromeManifest,
  validateExtensionDirectory,
  validateFirefoxManifest,
  validatePopupHtml
} from "../scripts/extension-validate.mjs";

const require = createRequire(import.meta.url);
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const detection = require("../extensions/shared/detection.js");
const common = require("../extensions/shared/common.js");

const CHROME_DIR = path.join(ROOT, "extensions", "chrome");
const FIREFOX_DIR = path.join(ROOT, "extensions", "firefox");
const SHARED_DIR = path.join(ROOT, "extensions", "shared");
const DIST_DIR = path.join(ROOT, "extensions", "dist");

const SPEC_CHROME_ID = "joeegnkoklflfgmgdmjbedpndolidlob";
const SPEC_FIREFOX_ID = "goliath@goliath-download-manager.app";
const SPEC_HOST = "com.goliath.download_manager";

/* ====================================================================== */
/* Detection: attachments & Content-Disposition                           */
/* ====================================================================== */

test("attachment header wins even for generic octet-stream XHR without a large length", () => {
  const result = detection.detectDownloadableResponse({
    url: "https://files.example.com/get?id=42",
    type: "xmlhttprequest",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Disposition", value: 'attachment; filename="report.zip"' },
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Length", value: "1024" }
    ]
  });
  assert.equal(result.downloadable, true);
  assert.equal(result.reason, "attachment");
  assert.equal(result.filename, "report.zip");
  assert.equal(result.isAttachment, true);
  assert.equal(result.mimeType, "application/octet-stream");
  assert.equal(result.size, 1024);
});

test("Content-Disposition type is case-insensitive and inline is not an attachment", () => {
  const attachment = detection.parseContentDisposition("ATTACHMENT; filename=noquotes.zip");
  assert.equal(attachment.isAttachment, true);
  assert.equal(attachment.filename, "noquotes.zip");

  const bare = detection.parseContentDisposition("attachment");
  assert.equal(bare.isAttachment, true);
  assert.equal(bare.filename, null);

  const inline = detection.parseContentDisposition('inline; filename="preview.pdf"');
  assert.equal(inline.isAttachment, false);
  assert.equal(inline.filename, "preview.pdf");

  const semicolon = detection.parseContentDisposition('attachment; filename="semi;colon.zip"');
  assert.equal(semicolon.filename, "semi;colon.zip");

  const escaped = detection.parseContentDisposition('attachment; filename="quote\\"d.zip"');
  assert.equal(escaped.filename, 'quote"d.zip');
});

test("RFC 5987 filename* is preferred over filename=", () => {
  const utf8 = detection.parseContentDisposition(
    "attachment; filename=\"fallback.zip\"; filename*=UTF-8''%CE%B1%CF%80%CE%BF%CF%86%CE%AC%CF%83%CE%B5%CE%B9%CF%82%20report.pdf"
  );
  assert.equal(utf8.isAttachment, true);
  assert.equal(utf8.filename, "αποφάσεις report.pdf");

  const quoted = detection.parseContentDisposition(
    "attachment; filename=\"fallback.zip\"; filename*=\"UTF-8''Annual%20Report%202026.pdf\""
  );
  assert.equal(quoted.filename, "Annual Report 2026.pdf");
});

test("attachment response with text/html still counts, and uses the URL name when no filename is given", () => {
  const result = detection.detectDownloadableResponse({
    url: "https://example.com/export?id=7",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Disposition", value: "attachment" },
      { name: "Content-Type", value: "text/html; charset=utf-8" }
    ]
  });
  assert.equal(result.downloadable, true);
  assert.equal(result.reason, "attachment");
  assert.equal(result.filename, "export");
});

/* ====================================================================== */
/* Detection: MIME types & extensions                                     */
/* ====================================================================== */

test("binary / downloadable MIME types are detected without relying on the URL", () => {
  const cases = [
    ["application/zip", "main_frame"],
    ["application/x-msdownload", "object"],
    ["application/pdf", "main_frame"],
    ["application/vnd.openxmlformats-officedocument.wordprocessingml.document", "xmlhttprequest"],
    ["application/x-7z-compressed", "main_frame"],
    ["application/vnd.android.package-archive", "main_frame"],
    ["application/vnd.microsoft.portable-executable", "main_frame"],
    ["application/x-rar-compressed", "main_frame"],
    ["video/mp4", "main_frame"],
    ["audio/mpeg", "xmlhttprequest"],
    ["font/woff2", "main_frame"],
    ["application/epub+zip", "xmlhttprequest"]
  ];
  for (const [mime, type] of cases) {
    const result = detection.detectDownloadableResponse({
      url: "https://example.com/download?id=9",
      type,
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: mime }]
    });
    assert.equal(result.downloadable, true, `${mime} (${type}) should be downloadable`);
    assert.equal(result.reason, "mime", `${mime} (${type}) should be detected via mime`);
    assert.equal(result.mimeType, mime);
    assert.equal(result.filename, "download");
  }
});

test("known downloadable URL extensions are detected case-insensitively with query strings", () => {
  const urls = [
    "https://cdn.example.com/files/Archive.ZIP?token=abc#frag",
    "https://cdn.example.com/setup.exe",
    "https://cdn.example.com/doc.pdf?dl=1",
    "https://cdn.example.com/app.dmg",
    "https://cdn.example.com/photo.PNG",
    "https://cdn.example.com/installer.msi",
    "https://cdn.example.com/data.csv",
    "https://cdn.example.com/files/report%202026.docx",
    "HTTPS://EXAMPLE.COM/VIDEO.MP4"
  ];
  for (const url of urls) {
    const result = detection.detectDownloadableResponse({
      url,
      type: "main_frame",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: "text/plain; charset=utf-8" }]
    });
    assert.equal(result.downloadable, true, `${url} should be downloadable`);
    assert.equal(result.reason, "extension", `${url} should be detected via extension`);
  }
});

test("extension detection ignores query-string spoofing and non-downloadable extensions", () => {
  const notDownloadable = [
    ["https://example.com/page.html", "text/html"],
    ["https://example.com/app.js", "application/javascript"],
    ["https://example.com/data.json", "application/json"],
    ["https://example.com/style.css", "text/css"],
    ["https://example.com/?file=archive.zip", "text/html"],
    ["https://example.com/download", "application/json"]
  ];
  for (const [url, mime] of notDownloadable) {
    const result = detection.detectDownloadableResponse({
      url,
      type: "main_frame",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: mime }]
    });
    assert.equal(result.downloadable, false, `${url} (${mime}) must not be captured`);
  }
});

test("HTML responses at download-like URLs are treated as soft 404s unless Content-Disposition is attachment", () => {
  for (const mime of ["text/html; charset=utf-8", "application/xhtml+xml"]) {
    const result = detection.detectDownloadableResponse({
      url: "https://example.com/missing.zip",
      type: "main_frame",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: mime }]
    });
    assert.equal(result.downloadable, false);
    assert.equal(result.reason, "html-response");
  }

  const forced = detection.detectDownloadableResponse({
    url: "https://example.com/missing.zip",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "text/html" },
      { name: "Content-Disposition", value: 'attachment; filename="missing.zip"' }
    ]
  });
  assert.equal(forced.downloadable, true);
  assert.equal(forced.reason, "attachment");
});

/* ====================================================================== */
/* Detection: HLS/DASH skips, partial responses, octet-stream threshold   */
/* ====================================================================== */

test("HLS/DASH manifests and segments are skipped by URL extension regardless of MIME or attachment", () => {
  const urls = [
    "https://cdn.example.com/live/master.m3u8?token=1",
    "https://cdn.example.com/live/index.MPD",
    "https://cdn.example.com/live/seg-001.ts",
    "https://cdn.example.com/live/init.m4s"
  ];
  for (const url of urls) {
    for (const headers of [
      [{ name: "Content-Type", value: "application/octet-stream" }],
      [{ name: "Content-Type", value: "video/mp2t" }],
      [{ name: "Content-Disposition", value: 'attachment; filename="stream.bin"' }]
    ]) {
      const result = detection.detectDownloadableResponse({ url, type: "xmlhttprequest", statusCode: 200, responseHeaders: headers });
      assert.equal(result.downloadable, false, `${url} must be skipped`);
      assert.equal(result.reason, "streaming-segment");
    }
  }
  assert.equal(detection.isStreamingUrl("https://cdn.example.com/a/b.M3U8?x=1"), true);
  assert.equal(detection.isStreamingUrl("https://cdn.example.com/a/b.mp4"), false);
});

test("streaming MIME types without a recognizable URL extension are skipped", () => {
  const mimes = [
    "application/vnd.apple.mpegurl",
    "application/x-mpegURL",
    "audio/mpegurl",
    "audio/x-mpegurl",
    "application/dash+xml",
    "video/mp2t",
    "video/iso.segment"
  ];
  for (const mime of mimes) {
    const result = detection.detectDownloadableResponse({
      url: "https://stream.example.com/live/chunk",
      type: "xmlhttprequest",
      statusCode: 200,
      responseHeaders: [{ name: "Content-Type", value: `${mime}; charset=utf-8` }]
    });
    assert.equal(result.downloadable, false, `${mime} must be skipped`);
    assert.equal(result.reason, "streaming-mime");
  }
});

test("partial responses (206 or Content-Range) are skipped, plain Accept-Ranges is not", () => {
  const status206 = detection.detectDownloadableResponse({
    url: "https://example.com/archive.zip",
    type: "xmlhttprequest",
    statusCode: 206,
    responseHeaders: [
      { name: "Content-Type", value: "application/zip" },
      { name: "Content-Range", value: "bytes 0-65535/1000000" }
    ]
  });
  assert.equal(status206.downloadable, false);
  assert.equal(status206.reason, "partial");

  const contentRange = detection.detectDownloadableResponse({
    url: "https://example.com/video.mp4",
    type: "xmlhttprequest",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "video/mp4" },
      { name: "Content-Range", value: "bytes 0-1023/4096" }
    ]
  });
  assert.equal(contentRange.downloadable, false);
  assert.equal(contentRange.reason, "partial");

  const acceptRanges = detection.detectDownloadableResponse({
    url: "https://example.com/download",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "application/zip" },
      { name: "Accept-Ranges", value: "bytes" },
      { name: "Content-Length", value: "2048" }
    ]
  });
  assert.equal(acceptRanges.downloadable, true);
  assert.equal(acceptRanges.reason, "mime");
});

test("application/octet-stream on xmlhttprequest requires Content-Length >= 64 KiB unless attachment", () => {
  const make = (length, extra = []) =>
    detection.detectDownloadableResponse({
      url: "https://api.example.com/export",
      type: "xmlhttprequest",
      statusCode: 200,
      responseHeaders: [
        { name: "Content-Type", value: "application/octet-stream" },
        ...(length === null ? [] : [{ name: "Content-Length", value: String(length) }]),
        ...extra
      ]
    });

  assert.equal(detection.OCTET_STREAM_XHR_MIN_BYTES, 65536);

  const below = make(65535);
  assert.equal(below.downloadable, false);
  assert.equal(below.reason, "octet-stream-too-small");

  const missing = make(null);
  assert.equal(missing.downloadable, false);
  assert.equal(missing.reason, "octet-stream-too-small");

  const exact = make(65536);
  assert.equal(exact.downloadable, true);
  assert.equal(exact.reason, "mime");
  assert.equal(exact.size, 65536);

  const large = make(5 * 1024 * 1024);
  assert.equal(large.downloadable, true);

  const binaryMime = detection.detectDownloadableResponse({
    url: "https://api.example.com/export",
    type: "xmlhttprequest",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "binary/octet-stream" },
      { name: "Content-Length", value: "100" }
    ]
  });
  assert.equal(binaryMime.downloadable, false);
  assert.equal(binaryMime.reason, "octet-stream-too-small");

  // Attachment overrides the threshold.
  const attached = make(1024, [{ name: "Content-Disposition", value: "attachment" }]);
  assert.equal(attached.downloadable, true);
  assert.equal(attached.reason, "attachment");

  // The threshold is specific to XHR: navigations and object loads are allowed through.
  const mainFrame = detection.detectDownloadableResponse({
    url: "https://example.com/download",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [{ name: "Content-Type", value: "application/octet-stream" }]
  });
  assert.equal(mainFrame.downloadable, true);
  assert.equal(mainFrame.reason, "mime");

  const object = detection.detectDownloadableResponse({
    url: "https://example.com/embed",
    type: "object",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Length", value: "512" }
    ]
  });
  assert.equal(object.downloadable, true);

  // A URL ending in .zip does not bypass the octet-stream XHR threshold.
  const extButSmall = detection.detectDownloadableResponse({
    url: "https://api.example.com/export/file.zip",
    type: "xmlhttprequest",
    statusCode: 200,
    responseHeaders: [
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Length", value: "1024" }
    ]
  });
  assert.equal(extButSmall.downloadable, false);
  assert.equal(extButSmall.reason, "octet-stream-too-small");
});

test("non-2xx statuses, HEAD/OPTIONS, and non-http(s) URLs are ignored", () => {
  const status404 = detection.detectDownloadableResponse({
    url: "https://example.com/archive.zip",
    type: "main_frame",
    statusCode: 404,
    responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
  });
  assert.equal(status404.downloadable, false);
  assert.equal(status404.reason, "status");

  const redirect = detection.detectDownloadableResponse({
    url: "https://example.com/archive.zip",
    type: "main_frame",
    statusCode: 302,
    responseHeaders: [{ name: "Location", value: "https://cdn.example.com/archive.zip" }]
  });
  assert.equal(redirect.downloadable, false);

  const head = detection.detectDownloadableResponse({
    url: "https://example.com/archive.zip",
    method: "HEAD",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
  });
  assert.equal(head.downloadable, false);
  assert.equal(head.reason, "ignored-method");

  for (const url of [
    "blob:https://example.com/6f0e1b5c",
    "data:application/pdf;base64,JVBERi0xLjQ=",
    "file:///C:/Users/Me/file.zip",
    "ftp://example.com/file.zip",
    "javascript:alert(1)"
  ]) {
    assert.equal(detection.isHttpUrl(url), false, url);
    const result = detection.detectDownloadableResponse({
      url,
      type: "main_frame",
      statusCode: 200,
      responseHeaders: [
        { name: "Content-Type", value: "application/zip" },
        { name: "Content-Disposition", value: "attachment" }
      ]
    });
    assert.equal(result.downloadable, false, url);
    assert.equal(result.reason, "not-http");
  }
  assert.equal(detection.isHttpUrl("https://example.com/a.zip"), true);
  assert.equal(detection.isHttpUrl("http://example.com"), true);
});

/* ====================================================================== */
/* Detection: header & filename helpers                                   */
/* ====================================================================== */

test("header lookup accepts webRequest arrays, object maps and pairs case-insensitively", () => {
  const arrayHeaders = [
    { name: "content-TYPE", value: "application/pdf; q=1" },
    { name: "Content-Length", value: "2048" }
  ];
  assert.equal(detection.getHeader(arrayHeaders, "Content-Type"), "application/pdf; q=1");
  assert.equal(detection.getHeader(arrayHeaders, "missing"), null);
  assert.equal(detection.getHeader({ "Content-Type": "application/zip" }, "content-type"), "application/zip");
  assert.equal(detection.getHeader([["Content-Disposition", "attachment"]], "content-disposition"), "attachment");
  assert.equal(detection.getHeader([{ name: "Content-Type", binaryValue: [1, 2, 3] }], "content-type"), null);
  assert.equal(detection.getHeader(null, "content-type"), null);

  assert.equal(detection.normalizeMime("Application/PDF; charset=UTF-8"), "application/pdf");
  assert.equal(detection.normalizeMime(undefined), "");

  const fromObject = detection.detectDownloadableResponse({
    url: "https://example.com/export",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: { "Content-Type": "application/pdf; charset=binary" }
  });
  assert.equal(fromObject.downloadable, true);
  assert.equal(fromObject.mimeType, "application/pdf");

  const fromPairs = detection.detectDownloadableResponse({
    url: "https://example.com/export",
    type: "main_frame",
    statusCode: 200,
    responseHeaders: [
      ["content-disposition", "attachment"],
      ["content-length", "4096"]
    ]
  });
  assert.equal(fromPairs.downloadable, true);
  assert.equal(fromPairs.reason, "attachment");
  assert.equal(fromPairs.size, 4096);
});

test("Content-Length and Content-Range parsers handle valid and invalid values", () => {
  assert.equal(detection.parseContentLength([{ name: "Content-Length", value: "12345" }]), 12345);
  assert.equal(detection.parseContentLength([{ name: "Content-Length", value: " 42 " }]), 42);
  assert.equal(detection.parseContentLength([{ name: "Content-Length", value: "0" }]), 0);
  assert.equal(detection.parseContentLength([{ name: "Content-Length", value: "abc" }]), null);
  assert.equal(detection.parseContentLength([{ name: "Content-Length", value: "-1" }]), null);
  assert.equal(detection.parseContentLength([]), null);

  assert.deepEqual(detection.parseContentRange([{ name: "Content-Range", value: "bytes 0-99/1000" }]), {
    start: 0,
    end: 99,
    total: 1000
  });
  assert.deepEqual(detection.parseContentRange([{ name: "Content-Range", value: "bytes 0-99/*" }]), {
    start: 0,
    end: 99,
    total: null
  });
  assert.deepEqual(detection.parseContentRange([{ name: "Content-Range", value: "bytes */500" }]), {
    start: null,
    end: null,
    total: 500
  });
  assert.equal(detection.parseContentRange([]), null);
});

test("URL extension and filename guessing", () => {
  assert.equal(detection.getUrlExtension("https://example.com/files/Archive.ZIP?token=abc#x"), "zip");
  assert.equal(detection.getUrlExtension("https://example.com/file%20name.pdf"), "pdf");
  assert.equal(detection.getUrlExtension("https://example.com/?file=x.zip"), "");
  assert.equal(detection.getUrlExtension("https://example.com/.htaccess"), "");
  assert.equal(detection.getUrlExtension("https://example.com/a.b/c"), "");
  assert.equal(detection.getUrlExtension("not a url"), "");

  assert.equal(
    detection.guessFilename("https://example.com/files/My%20Report%20(final).pdf?x=1#y", null),
    "My Report (final).pdf"
  );
  assert.equal(detection.guessFilename("https://example.com/", null), "download.bin");
  assert.equal(detection.guessFilename("https://example.com/docs/", null), "download.bin");
  assert.equal(detection.guessFilename("not a url", null), "download.bin");
  assert.equal(detection.guessFilename("https://example.com/a/b/file.zip", "../other.zip"), "other.zip");
  assert.equal(detection.cleanFilename("../../evil.zip"), "evil.zip");
  assert.equal(detection.cleanFilename("..\\..\\evil.zip"), "evil.zip");
  assert.equal(detection.cleanFilename(".."), "");
  assert.equal(detection.cleanFilename("."), "");
  assert.equal(detection.cleanFilename("bad\u0000name\u001f.zip"), "badname.zip");
  const longName = "a".repeat(300) + ".zip";
  const shortened = detection.cleanFilename(longName);
  assert.ok(shortened.length <= 180);
  assert.ok(shortened.endsWith(".zip"));
});

test("trustedBrowserFilename ignores URL-derived, UUID and temporary browser names", () => {
  const uuid = "81fd25fd-a56b-491c-a434-ad50bca8a769";
  const releaseAssetUrl = `https://release-assets.githubusercontent.com/github-production-release-asset/1519827260/${uuid}?sp=r&sig=abc`;
  assert.equal(detection.urlPathBasename(releaseAssetUrl), uuid);
  assert.equal(detection.urlPathBasename("https://example.com/files/My%20File.zip?x=1"), "My File.zip");
  assert.equal(detection.urlPathBasename("not a url"), "");

  // Browser named the download after the final redirect URL (UUID).
  assert.equal(detection.trustedBrowserFilename(`C:\\Users\\Me\\Downloads\\${uuid}`, releaseAssetUrl), null);
  // Chrome's temporary in-progress name.
  assert.equal(detection.trustedBrowserFilename("C:\\Users\\Me\\Downloads\\Unconfirmed 123456.crdownload", releaseAssetUrl), null);
  assert.equal(detection.trustedBrowserFilename("archive.zip.crdownload", releaseAssetUrl), null);
  // UUID placeholder even when the final URL differs.
  assert.equal(detection.trustedBrowserFilename(uuid, "https://example.com/other"), null);
  // URL-derived names match the final URL basename.
  assert.equal(detection.trustedBrowserFilename("C:\\Users\\Me\\Downloads\\archive.zip", "https://files.example.com/archive.zip?token=1"), null);
  // A real browser-provided name that differs from the URL (download attr / Content-Disposition) is kept.
  assert.equal(detection.trustedBrowserFilename("C:\\Users\\Me\\Downloads\\custom-name.zip", "https://example.com/download/archive.zip"), "custom-name.zip");
  assert.equal(detection.trustedBrowserFilename("C:\\Users\\Me\\Downloads\\report.pdf", "https://example.com/get?id=1"), "report.pdf");
  assert.equal(detection.trustedBrowserFilename("", "https://example.com/a.zip"), null);
});

test("isBinaryMime distinguishes specific types from generic octet-stream and streaming types", () => {
  assert.equal(detection.isBinaryMime("application/pdf"), true);
  assert.equal(detection.isBinaryMime("video/webm"), true);
  assert.equal(detection.isBinaryMime("audio/ogg"), true);
  assert.equal(detection.isBinaryMime("application/octet-stream"), false);
  assert.equal(detection.isGenericBinaryMime("application/octet-stream"), true);
  assert.equal(detection.isGenericBinaryMime("binary/octet-stream"), true);
  assert.equal(detection.isBinaryMime("text/html"), false);
  assert.equal(detection.isBinaryMime("image/png"), false);
  assert.equal(detection.isBinaryMime("video/mp2t"), false);
  assert.equal(detection.isBinaryMime("application/vnd.apple.mpegurl"), false);
});

/* ====================================================================== */
/* Common helpers & native protocol                                       */
/* ====================================================================== */

test("constants match the specification", () => {
  assert.equal(common.NATIVE_HOST, "com.goliath.download_manager");
  assert.equal(SPEC_HOST, "com.goliath.download_manager");
  assert.equal(common.VERSION, "1.1.3");
  assert.equal(common.MAX_RECENT, 10);
  assert.deepEqual(common.DEFAULT_SETTINGS, { autoCapture: true, captureLinks: true });
  assert.equal(common.STORAGE_KEYS.settings, "goliath.settings");
  assert.equal(common.STORAGE_KEYS.recent, "goliath.recent");
});

test("native message builders produce { id, type, payload } frames", () => {
  const downloadMessage = common.buildDownloadMessage({ url: "https://example.com/a.zip", filename: "a.zip" }, "id-1");
  assert.deepEqual(downloadMessage, {
    id: "id-1",
    type: "download",
    payload: { url: "https://example.com/a.zip", filename: "a.zip" }
  });

  const suggestMessage = common.buildSuggestMessage({ url: "https://example.com/b.pdf" }, "id-2");
  assert.equal(suggestMessage.type, "suggest");
  assert.equal(suggestMessage.id, "id-2");
  assert.deepEqual(suggestMessage.payload, { url: "https://example.com/b.pdf" });

  const pingMessage = common.buildPingMessage("id-3");
  assert.deepEqual(pingMessage, { id: "id-3", type: "ping", payload: {} });

  const generated = common.buildMessage("ping", undefined);
  assert.equal(generated.type, "ping");
  assert.deepEqual(generated.payload, {});
  assert.equal(typeof generated.id, "string");
  assert.ok(generated.id.length >= 8);
  assert.notEqual(common.buildMessage("ping", {}).id, common.buildMessage("ping", {}).id);
});

test("normalizeBridgeResponse handles success, host errors and malformed replies", () => {
  assert.deepEqual(common.normalizeBridgeResponse({ id: "a", ok: true, data: { version: "1.1.3" } }, "fallback"), {
    id: "a",
    ok: true,
    data: { version: "1.1.3" },
    error: null
  });
  assert.deepEqual(common.normalizeBridgeResponse({ id: "b", ok: false, error: "app_unavailable" }, "fallback"), {
    id: "b",
    ok: false,
    data: null,
    error: "app_unavailable"
  });
  assert.deepEqual(common.normalizeBridgeResponse({ ok: true }, "fallback"), {
    id: "fallback",
    ok: true,
    data: null,
    error: null
  });
  assert.equal(common.normalizeBridgeResponse({ id: "c", ok: false }, "fallback").error, "host_error");
  assert.equal(common.normalizeBridgeResponse(null, "fallback").error, "invalid_response");
  assert.equal(common.normalizeBridgeResponse("nonsense", "fallback").ok, false);
});

test("classifyNativeError maps Chrome/Firefox transport errors and host codes", () => {
  assert.equal(common.classifyNativeError(new Error("Specified native messaging host not found.")), "not_installed");
  assert.equal(common.classifyNativeError(new Error("Access to the specified native messaging host is forbidden.")), "not_installed");
  assert.equal(common.classifyNativeError(new Error("No such native application com.goliath.download_manager")), "not_installed");
  assert.equal(common.classifyNativeError(new Error("Error when communicating with the native messaging host.")), "host_error");
  assert.equal(common.classifyNativeError(new Error("Native application tried to send a message that is 1048576 bytes or larger")), "unknown");
  assert.equal(common.classifyNativeError("app_unavailable"), "app_unavailable");
  assert.equal(common.classifyNativeError("capture_disabled"), "capture_disabled");
  assert.equal(common.classifyNativeError({ code: "forbidden" }), "not_installed");
  assert.equal(common.classifyNativeError({ code: "app_unavailable" }), "app_unavailable");
  assert.equal(common.classifyNativeError("timeout"), "timeout");
  assert.equal(common.classifyNativeError("something odd"), "unknown");

  assert.match(common.describeError("not_installed"), /native host/i);
  assert.match(common.describeError("app_unavailable"), /isn't running/i);
  assert.match(common.describeError("capture_disabled"), /turned off/i);
  assert.match(common.describeError("invalid_url"), /http/i);
  assert.ok(common.describeError("never-heard-of-it").length > 5);

  assert.equal(common.isUnavailableCode("app_unavailable"), true);
  assert.equal(common.isUnavailableCode("not_installed"), true);
  assert.equal(common.isUnavailableCode("capture_disabled"), false);
  assert.equal(common.isUnavailableCode("invalid_url"), false);
});

test("buildCookieHeader joins cookies and tolerates malformed entries", () => {
  assert.equal(
    common.buildCookieHeader([
      { name: "session", value: "abc123" },
      { name: "theme", value: "dark=1" },
      { name: "", value: "skip" },
      { name: "novalue" },
      null
    ]),
    "session=abc123; theme=dark=1"
  );
  assert.equal(common.buildCookieHeader([]), "");
  assert.equal(common.buildCookieHeader(null), "");
});

test("normalizeSettings defaults to capture-on and only strict false disables", () => {
  assert.deepEqual(common.normalizeSettings(undefined), { autoCapture: true, captureLinks: true });
  assert.deepEqual(common.normalizeSettings(null), { autoCapture: true, captureLinks: true });
  assert.deepEqual(common.normalizeSettings("garbage"), { autoCapture: true, captureLinks: true });
  assert.deepEqual(common.normalizeSettings({ autoCapture: false }), { autoCapture: false, captureLinks: true });
  assert.deepEqual(common.normalizeSettings({ captureLinks: false }), { autoCapture: true, captureLinks: false });
  assert.deepEqual(common.normalizeSettings({ autoCapture: true, captureLinks: true, extra: 1 }), {
    autoCapture: true,
    captureLinks: true
  });
});

test("formatting helpers", () => {
  assert.equal(common.basenameFromPath("C:\\Users\\Me\\Downloads\\file name.zip"), "file name.zip");
  assert.equal(common.basenameFromPath("/home/me/file.zip"), "file.zip");
  assert.equal(common.basenameFromPath("C:\\dir\\"), "dir");
  assert.equal(common.basenameFromPath("plain.zip"), "plain.zip");
  assert.equal(common.basenameFromPath(""), "");

  assert.equal(common.formatHost("https://www.example.com:8443/a/b?x=1"), "www.example.com:8443");
  assert.equal(common.formatHost("not a url"), "");

  assert.equal(common.formatBytes(512), "512 B");
  assert.equal(common.formatBytes(1024), "1.00 KB");
  assert.equal(common.formatBytes(1572864), "1.50 MB");
  assert.equal(common.formatBytes(104857600), "100 MB");
  assert.equal(common.formatBytes(-1), "");

  assert.equal(common.formatDuration(0), "0 ms");
  assert.equal(common.formatDuration(142), "142 ms");
  assert.equal(common.formatDuration(1500), "1.5 s");
  assert.equal(common.formatDuration(61000), "1m 1s");

  const now = 1700000000000;
  assert.equal(common.formatRelativeTime(now - 1000, now), "just now");
  assert.equal(common.formatRelativeTime(now - 12000, now), "12s ago");
  assert.equal(common.formatRelativeTime(now - 120000, now), "2m ago");
  assert.equal(common.formatRelativeTime(now - 7200000, now), "2h ago");
  assert.equal(common.formatRelativeTime(now - 172800000, now), "2d ago");
  assert.equal(common.formatRelativeTime(0, now), "");

  const truncated = common.truncateMiddle("abcdefghijklmnopqrstuvwxyz", 10);
  assert.equal(truncated.length, 10);
  assert.ok(truncated.includes("…"));
  assert.equal(common.truncateMiddle("short", 10), "short");
});

/* ====================================================================== */
/* API adapters with mocked Chrome & Firefox runtimes                     */
/* ====================================================================== */

test("pickApi prefers Firefox's browser namespace and feature-detects Chrome otherwise", () => {
  const firefoxMock = { runtime: { id: "goliath@goliath-download-manager.app", getURL: (p) => "moz-extension://uuid/" + p } };
  const firefoxPicked = common.pickApi({ browser: firefoxMock });
  assert.equal(firefoxPicked.api, firefoxMock);
  assert.equal(firefoxPicked.promise, true);
  assert.equal(firefoxPicked.isFirefox, true);

  const chromeMock = { runtime: { id: CHROME_PINNED_ID, getURL: (p) => "chrome-extension://" + CHROME_PINNED_ID + "/" + p } };
  const chromePicked = common.pickApi({ chrome: chromeMock });
  assert.equal(chromePicked.api, chromeMock);
  assert.equal(chromePicked.promise, false);
  assert.equal(chromePicked.isFirefox, false);

  // An incomplete `browser` global (no runtime.id) falls back to chrome.
  const bothPicked = common.pickApi({ browser: {}, chrome: chromeMock });
  assert.equal(bothPicked.api, chromeMock);
  assert.equal(bothPicked.promise, false);

  const nonePicked = common.pickApi({});
  assert.equal(nonePicked.api, null);
  assert.equal(nonePicked.promise, false);
});

test("callBrowserApi / storage wrappers work with Chrome callbacks and Firefox promises", async () => {
  let saved = null;
  const chromeApi = {
    runtime: { lastError: null },
    storage: {
      local: {
        get(keys, callback) {
          callback({ "goliath.settings": { autoCapture: false } });
        },
        set(items, callback) {
          saved = items;
          callback();
        }
      }
    }
  };
  const got = await common.storageGetWith(chromeApi, false, ["goliath.settings"]);
  assert.deepEqual(got, { "goliath.settings": { autoCapture: false } });
  await common.storageSetWith(chromeApi, false, { "goliath.recent": [] });
  assert.deepEqual(saved, { "goliath.recent": [] });

  // Chrome lastError is surfaced as a rejection.
  const failingChromeApi = {
    runtime: { lastError: null },
    storage: {
      local: {
        get(keys, callback) {
          failingChromeApi.runtime.lastError = { message: "storage unavailable" };
          callback(undefined);
          failingChromeApi.runtime.lastError = null;
        }
      }
    }
  };
  await assert.rejects(() => common.storageGetWith(failingChromeApi, false, null), /storage unavailable/);

  const firefoxStorage = {
    data: { "goliath.recent": [{ url: "https://example.com/a.zip", status: "sent" }] },
    get(keys) {
      assert.deepEqual(keys, ["goliath.recent"]);
      return Promise.resolve({ ...this.data });
    },
    set(items) {
      Object.assign(this.data, items);
      return Promise.resolve();
    }
  };
  const firefoxApi = { storage: { local: firefoxStorage } };
  const ffGot = await common.storageGetWith(firefoxApi, true, ["goliath.recent"]);
  assert.equal(ffGot["goliath.recent"][0].url, "https://example.com/a.zip");
  await common.storageSetWith(firefoxApi, true, { extra: 1 });
  assert.equal(firefoxStorage.data.extra, 1);
});

test("callHost speaks the native protocol over Chrome-style callbacks", async () => {
  const calls = [];
  let reply = { ok: true, data: { app: "goliath", version: "1.1.3", captureEnabled: true } };
  const chromeApi = {
    runtime: {
      lastError: null,
      sendNativeMessage(host, message, callback) {
        calls.push({ host, message });
        // Echo the request id like the real native host does.
        callback({ ...reply, id: message.id });
      }
    }
  };

  const data = await common.callHost(chromeApi, false, "ping", {}, 1000);
  assert.deepEqual(data, { app: "goliath", version: "1.1.3", captureEnabled: true });
  assert.equal(calls.length, 1);
  assert.equal(calls[0].host, "com.goliath.download_manager");
  assert.equal(calls[0].message.type, "ping");
  assert.deepEqual(calls[0].message.payload, {});
  assert.equal(typeof calls[0].message.id, "string");

  // Host-level error reply.
  reply = { ok: false, error: "capture_disabled" };
  await assert.rejects(
    () => common.callHost(chromeApi, false, "download", { url: "https://example.com/a.zip" }, 1000),
    (err) => err.code === "capture_disabled" && err.fromHost === true && /capture/.test(err.message)
  );

  reply = { ok: false, error: "app_unavailable" };
  await assert.rejects(
    () => common.callHost(chromeApi, false, "suggest", { url: "https://example.com/a.pdf" }, 1000),
    (err) => err.code === "app_unavailable"
  );

  // Chrome runtime.lastError (missing host manifest).
  const missingApi = {
    runtime: {
      lastError: null,
      sendNativeMessage(host, message, callback) {
        missingApi.runtime.lastError = { message: "Specified native messaging host not found." };
        callback(undefined);
        missingApi.runtime.lastError = null;
      }
    }
  };
  await assert.rejects(
    () => common.callHost(missingApi, false, "ping", {}, 1000),
    (err) => err.code === "not_installed"
  );
});

test("callHost speaks the native protocol over Firefox-style promises", async () => {
  let receivedArgs = null;
  const firefoxApi = {
    runtime: {
      sendNativeMessage(...args) {
        receivedArgs = args;
        const [host, message] = args;
        assert.equal(host, "com.goliath.download_manager");
        return Promise.resolve({ id: message.id, ok: true, data: { duplicate: false, download: { status: "queued", filename: "a.zip" } } });
      }
    }
  };
  const data = await common.callHost(firefoxApi, true, "download", { url: "https://example.com/a.zip", filename: "a.zip" }, 1000);
  assert.equal(receivedArgs.length, 2, "promise-style API must be called without a callback argument");
  assert.equal(receivedArgs[1].type, "download");
  assert.equal(receivedArgs[1].payload.url, "https://example.com/a.zip");
  assert.equal(data.duplicate, false);
  assert.equal(data.download.status, "queued");

  const rejectingApi = {
    runtime: {
      sendNativeMessage() {
        return Promise.reject(new Error("No such native application com.goliath.download_manager"));
      }
    }
  };
  await assert.rejects(() => common.callHost(rejectingApi, true, "ping", {}, 1000), (err) => err.code === "not_installed");

  const emptyApi = { runtime: { sendNativeMessage: () => Promise.resolve(undefined) } };
  await assert.rejects(() => common.callHost(emptyApi, true, "ping", {}, 1000), (err) => err.code === "host_error");
});

test("native messaging times out instead of hanging forever", async () => {
  const silentChromeApi = {
    runtime: {
      lastError: null,
      sendNativeMessage() {
        /* never calls back */
      }
    }
  };
  const started = Date.now();
  await assert.rejects(() => common.callHost(silentChromeApi, false, "ping", {}, 30), (err) => err.code === "timeout");
  assert.ok(Date.now() - started < 2000);

  await assert.rejects(() => common.withTimeout(new Promise(() => {}), 20), (err) => err.code === "timeout");
  assert.equal(await common.withTimeout(Promise.resolve("ok"), 100), "ok");
  await assert.rejects(() => common.withTimeout(Promise.reject(new Error("nope")), 0), /nope/);
});

/* ====================================================================== */
/* Dedupe tracker                                                         */
/* ====================================================================== */

test("dedupe tracker enforces its sliding window and expiry", () => {
  const tracker = detection.createDedupeTracker(15000);
  assert.equal(tracker.check("https://example.com/a.zip", 1000), false);
  assert.equal(tracker.check("https://example.com/a.zip", 5000), true);
  // A blocked duplicate does not extend the window.
  assert.equal(tracker.check("https://example.com/a.zip", 15999), true);
  assert.equal(tracker.check("https://example.com/a.zip", 16000), false);
  assert.equal(tracker.check("https://example.com/b.zip", 16000), false);
  assert.equal(tracker.has("https://example.com/a.zip", 31000), false);

  tracker.record("https://example.com/c.zip", 100);
  assert.equal(tracker.has("https://example.com/c.zip", 200), true);
  tracker.forget("https://example.com/c.zip");
  assert.equal(tracker.has("https://example.com/c.zip", 200), false);

  tracker.clear();
  assert.equal(tracker.size(), 0);

  // Ten-minute window used by request capture.
  const longTracker = detection.createDedupeTracker(10 * 60 * 1000);
  assert.equal(longTracker.check("https://example.com/file.pdf", 0), false);
  assert.equal(longTracker.check("https://example.com/file.pdf", 9 * 60 * 1000), true);
  assert.equal(longTracker.check("https://example.com/file.pdf", 10 * 60 * 1000), false);
});

/* ====================================================================== */
/* Chrome key -> extension ID derivation                                  */
/* ====================================================================== */

test("pinned Chrome manifest key derives joeegnkoklflfgmgdmjbedpndolidlob", () => {
  assert.equal(SPEC_CHROME_ID, "joeegnkoklflfgmgdmjbedpndolidlob");
  assert.equal(CHROME_PINNED_ID, SPEC_CHROME_ID);
  assert.equal(computeChromeExtensionId(CHROME_MANIFEST_KEY), SPEC_CHROME_ID);
  assert.equal(isValidChromeId(SPEC_CHROME_ID), true);

  const der = decodeManifestKey(CHROME_MANIFEST_KEY);
  assert.equal(der.length, 294, "DER SPKI key should be 294 bytes");
  assert.equal(der[0], 0x30, "DER SEQUENCE tag");
  assert.equal(der[1], 0x82, "DER long-form length");
  assert.equal(der.toString("base64"), CHROME_MANIFEST_KEY.trim(), "key must be canonical base64");
});

test("Chrome ID derivation changes with the key and rejects invalid input", () => {
  const tampered = CHROME_MANIFEST_KEY.replace(/OwIDAQAB$/, "OwIDAQAC");
  assert.notEqual(tampered, CHROME_MANIFEST_KEY);
  const tamperedId = computeChromeExtensionId(tampered);
  assert.equal(isValidChromeId(tamperedId), true);
  assert.notEqual(tamperedId, SPEC_CHROME_ID);

  assert.throws(() => computeChromeExtensionId("not base64!!"));
  assert.throws(() => computeChromeExtensionId(""));
  assert.throws(() => computeChromeExtensionId("AAAA"));
  assert.throws(() => chromeIdFromDigest(Buffer.alloc(4)));
  // Nibbles 0,0 | 0,f | f,f -> "aa" + "ap" + "pp", then 13 zero bytes -> 26 "a"s.
  assert.equal(chromeIdFromDigest(Buffer.from([0x00, 0x0f, 0xff, ...Buffer.alloc(13)])), "aaappp" + "a".repeat(26));
});

/* ====================================================================== */
/* Synced sources, manifests, icons, popup                                */
/* ====================================================================== */

test("extension directories contain synced copies of every shared source", () => {
  for (const dir of [CHROME_DIR, FIREFOX_DIR]) {
    for (const file of SHARED_BROWSER_FILES) {
      const shared = readFileSync(path.join(SHARED_DIR, file));
      const copy = readFileSync(path.join(dir, file));
      assert.ok(shared.equals(copy), `${path.basename(dir)}/${file} must equal extensions/shared/${file}`);
    }
  }
  const chromeManifest = readFileSync(path.join(CHROME_DIR, "manifest.json"));
  const firefoxManifest = readFileSync(path.join(FIREFOX_DIR, "manifest.json"));
  assert.ok(chromeManifest.equals(readFileSync(path.join(SHARED_DIR, "manifest.chrome.json"))));
  assert.ok(firefoxManifest.equals(readFileSync(path.join(SHARED_DIR, "manifest.firefox.json"))));
});

test("Chrome manifest is MV3, pins the spec key, and derives the pinned ID", () => {
  const manifest = JSON.parse(readFileSync(path.join(CHROME_DIR, "manifest.json"), "utf8"));
  assert.deepEqual(validateChromeManifest(manifest), []);
  assert.equal(validateExtensionDirectory("chrome", CHROME_DIR).errors.length, 0);

  assert.equal(manifest.manifest_version, 3);
  assert.equal(manifest.name, "Goliath Download Manager");
  assert.equal(manifest.version, "1.1.3");
  assert.equal(manifest.key, CHROME_MANIFEST_KEY);
  assert.equal(computeChromeExtensionId(manifest.key), SPEC_CHROME_ID);

  assert.equal(manifest.background.service_worker, "background.js");
  assert.equal(manifest.background.type, undefined, "service worker must be classic (no ES module)");
  assert.equal(manifest.background.scripts, undefined);
  assert.equal(manifest.action.default_popup, "popup.html");

  for (const permission of ["nativeMessaging", "downloads", "cookies", "storage", "webRequest", "contextMenus", "notifications", "tabs"]) {
    assert.ok(manifest.permissions.includes(permission), `Chrome permissions must include ${permission}`);
  }
  assert.ok(manifest.permissions.includes("contextMenus"));
  assert.ok(!manifest.permissions.includes("menus"));
  assert.equal(manifest.permissions.includes("<all_urls>"), false);
  assert.deepEqual(manifest.host_permissions, ["http://*/*", "https://*/*"]);
  assert.deepEqual(Object.keys(manifest.icons).map(Number).sort((a, b) => a - b), [16, 32, 48, 128]);
  assert.deepEqual(Object.keys(manifest.action.default_icon).map(Number).sort((a, b) => a - b), [16, 32, 48, 128]);
});

test("Firefox manifest is MV3 with gecko ID, strict_min_version 115.0, background.scripts and menus", () => {
  const manifest = JSON.parse(readFileSync(path.join(FIREFOX_DIR, "manifest.json"), "utf8"));
  assert.deepEqual(validateFirefoxManifest(manifest), []);
  assert.equal(validateExtensionDirectory("firefox", FIREFOX_DIR).errors.length, 0);

  assert.equal(manifest.manifest_version, 3);
  assert.equal(manifest.name, "Goliath Download Manager");
  assert.equal(manifest.version, "1.1.3");
  assert.equal(manifest.key, undefined, "Firefox manifest must not carry the Chrome key");
  assert.equal(manifest.browser_specific_settings.gecko.id, SPEC_FIREFOX_ID);
  assert.equal(manifest.browser_specific_settings.gecko.id, "goliath@goliath-download-manager.app");
  assert.equal(manifest.browser_specific_settings.gecko.strict_min_version, "115.0");

  assert.deepEqual(manifest.background.scripts, ["common.js", "detection.js", "background.js"]);
  assert.equal(manifest.background.service_worker, undefined);
  assert.equal(manifest.action.default_popup, "popup.html");
  assert.equal(manifest.browser_action, undefined);

  for (const permission of ["nativeMessaging", "downloads", "cookies", "storage", "webRequest", "tabs", "notifications", "menus"]) {
    assert.ok(manifest.permissions.includes(permission), `Firefox permissions must include ${permission}`);
  }
  assert.ok(!manifest.permissions.includes("contextMenus"));
  // Firefox 115's MV3 manifest schema only accepts API permissions in `permissions`;
  // host patterns must live in host_permissions.
  for (const permission of manifest.permissions) {
    assert.ok(!/:\/\/|<all_urls>|\/\*/.test(permission), `host pattern ${permission} must not be in Firefox permissions`);
  }
  assert.deepEqual(manifest.host_permissions, ["<all_urls>"]);
});

test("validators reject broken manifests", () => {
  const chrome = JSON.parse(readFileSync(path.join(CHROME_DIR, "manifest.json"), "utf8"));
  const firefox = JSON.parse(readFileSync(path.join(FIREFOX_DIR, "manifest.json"), "utf8"));

  const badKey = validateChromeManifest({ ...chrome, key: CHROME_MANIFEST_KEY.replace(/OwIDAQAB$/, "OwIDAQAC") });
  assert.ok(badKey.some((message) => message.includes("pinned ID")));

  assert.ok(validateChromeManifest({ ...chrome, key: undefined }).some((message) => message.includes("key")));
  assert.ok(validateChromeManifest({ ...chrome, background: { scripts: ["background.js"] } }).some((message) => message.includes("service_worker")));
  assert.ok(validateChromeManifest({ ...chrome, permissions: [...chrome.permissions, "<all_urls>"] }).length > 0);
  assert.ok(validateChromeManifest({ ...chrome, permissions: chrome.permissions.filter((p) => p !== "nativeMessaging") }).length > 0);
  assert.ok(validateChromeManifest({ ...chrome, manifest_version: 2 }).some((message) => message.includes("manifest_version")));
  assert.ok(validateChromeManifest({ ...chrome, host_permissions: [] }).some((message) => message.includes("host_permissions")));

  assert.ok(validateFirefoxManifest({ ...firefox, browser_specific_settings: { gecko: { id: "wrong@id", strict_min_version: "115.0" } } }).some((message) => message.includes("gecko.id")));
  assert.ok(validateFirefoxManifest({ ...firefox, browser_specific_settings: { gecko: { id: SPEC_FIREFOX_ID, strict_min_version: "128.0" } } }).some((message) => message.includes("strict_min_version")));
  assert.ok(validateFirefoxManifest({ ...firefox, background: { service_worker: "background.js" } }).length > 0);
  assert.ok(validateFirefoxManifest({ ...firefox, permissions: [...firefox.permissions, "<all_urls>"] }).some((message) => message.includes("host_permissions")));
  assert.ok(validateFirefoxManifest({ ...firefox, permissions: firefox.permissions.map((p) => (p === "menus" ? "contextMenus" : p)) }).length > 0);
  assert.ok(validateFirefoxManifest({ ...firefox, host_permissions: [] }).length > 0);
  assert.ok(validateFirefoxManifest({ ...firefox, key: CHROME_MANIFEST_KEY }).some((message) => message.includes("key")));
});

test("extension folders contain valid PNG icons for 16/32/48/128", () => {
  for (const [kind, dir] of [["chrome", CHROME_DIR], ["firefox", FIREFOX_DIR]]) {
    for (const size of ICON_SIZES) {
      const file = path.join(dir, "icons", `icon${size}.png`);
      assert.ok(existsSync(file), `${kind}: missing icons/icon${size}.png`);
      const buffer = readFileSync(file);
      assert.ok(isPngBuffer(buffer), `${kind}: icons/icon${size}.png must be a PNG`);
      const dims = pngDimensions(buffer);
      assert.ok(dims.width > 0 && dims.height > 0);
      assert.equal(dims.width, dims.height, `${kind}: icon${size}.png must be square`);
    }
  }
  // The bundled fallback icons used when assets/extension is absent have exact sizes.
  for (const size of ICON_SIZES) {
    const fallback = readFileSync(path.join(SHARED_DIR, "icons", "fallback", `icon${size}.png`));
    const dims = pngDimensions(fallback);
    assert.deepEqual(dims, { width: size, height: size });
  }
});

test("popup HTML is CSP-safe, self-contained and wired to the expected controls", () => {
  const html = readFileSync(path.join(SHARED_DIR, "popup.html"), "utf8");
  assert.deepEqual(validatePopupHtml(html, CHROME_DIR), []);
  assert.deepEqual(validatePopupHtml(html, FIREFOX_DIR), []);
  assert.ok(!/<script\b(?![^>]*\bsrc=)/i.test(html), "no inline script tags");
  assert.ok(!/\son[a-z]+\s*=/i.test(html), "no inline event handlers");
  assert.ok(!/https?:\/\//i.test(html), "no remote URLs in popup.html");
  assert.ok(html.includes('src="common.js"'));
  assert.ok(html.includes('src="popup.js"'));
  assert.ok(html.includes('href="popup.css"'));
  assert.ok(html.includes("Auto-capture browser downloads"));
  assert.ok(html.includes("Capture download links from requests"));
  assert.ok(html.includes("Send this page to Goliath"));
  assert.ok(html.includes("Recent handoffs"));

  // Broken variants are rejected by the validator.
  assert.ok(validatePopupHtml('<script>alert(1)</script>', CHROME_DIR).length > 0);
  assert.ok(validatePopupHtml('<button onclick="doThing()">x</button>', CHROME_DIR).length > 0);
  assert.ok(validatePopupHtml('<script src="https://cdn.example.com/x.js"></script>', CHROME_DIR).length > 0);
  assert.ok(validatePopupHtml('<script src="missing.js"></script>', CHROME_DIR).length > 0);

  const css = readFileSync(path.join(SHARED_DIR, "popup.css"), "utf8");
  assert.ok(!/@import\b|https?:\/\//i.test(css), "popup.css must not pull remote resources");
});

test("extension scripts are classic, syntactically valid, and implement the required hooks", () => {
  const background = readFileSync(path.join(SHARED_DIR, "background.js"), "utf8");
  const commonSource = readFileSync(path.join(SHARED_DIR, "common.js"), "utf8");
  const popup = readFileSync(path.join(SHARED_DIR, "popup.js"), "utf8");

  assert.ok(background.includes("downloads.onCreated"));
  assert.ok(background.includes("webRequest.onHeadersReceived"));
  assert.ok(background.includes("onClicked"));
  assert.ok(background.includes("api.menus || api.contextMenus"));
  assert.ok(background.includes('"download"'));
  assert.ok(background.includes('"suggest"'));
  assert.ok(background.includes("goliath:native-ok"));
  assert.ok(popup.includes('"ping"'));
  assert.ok(commonSource.includes('"com.goliath.download_manager"'));
  assert.ok(popup.includes("goliath:send-page"));

  for (const file of SHARED_BROWSER_FILES.filter((name) => name.endsWith(".js"))) {
    for (const dir of [SHARED_DIR, CHROME_DIR, FIREFOX_DIR]) {
      const source = readFileSync(path.join(dir, file), "utf8");
      assert.doesNotThrow(() => new Function(source), `${path.basename(dir)}/${file} should parse as a classic script`);
    }
  }
  // No ES module syntax / remote imports in the extension scripts.
  for (const file of SHARED_BROWSER_FILES.filter((name) => name.endsWith(".js"))) {
    const source = readFileSync(path.join(SHARED_DIR, file), "utf8");
    assert.ok(!/^\s*(?:import|export)\s/m.test(source), `${file} must stay a classic script`);
    assert.ok(!/importScripts\s*\(\s*["']https?:/i.test(source), `${file} must not import remote scripts`);
  }
  // The Chrome service worker loads its shared dependencies itself.
  assert.ok(background.includes('importScripts("common.js", "detection.js")'));
});

/* ====================================================================== */
/* ZIP writer/reader                                                      */
/* ====================================================================== */

test("ZIP writer produces deterministic archives readable by the verifier", () => {
  const entries = {
    "z-last.txt": "hello world",
    "manifest.json": '{"manifest_version":3}',
    "icons/icon16.png": Buffer.from([0x89, 0x50, 0x4e, 0x47, 1, 2, 3, 4, 5]),
    "assets/café.txt": "unicode ✓ content",
    "empty.bin": Buffer.alloc(0),
    "repeated.bin": Buffer.from("abcd".repeat(4096))
  };
  const first = createZip(entries);
  const second = createZip(entries, { date: new Date(Date.UTC(2026, 0, 1)) });
  assert.ok(first.equals(second), "same inputs + same date must produce identical bytes");
  assert.notEqual(first, second);

  const parsed = readZipEntries(first);
  assert.deepEqual(
    parsed.map((entry) => entry.name),
    ["manifest.json", "assets/café.txt", "empty.bin", "icons/icon16.png", "repeated.bin", "z-last.txt"]
  );
  const map = readZipMap(first);
  assert.equal(map.get("z-last.txt").toString("utf8"), "hello world");
  assert.equal(map.get("manifest.json").toString("utf8"), '{"manifest_version":3}');
  assert.equal(map.get("assets/café.txt").toString("utf8"), "unicode ✓ content");
  assert.equal(map.get("empty.bin").length, 0);
  assert.ok(map.get("repeated.bin").equals(Buffer.from("abcd".repeat(4096))));
  assert.ok(map.get("repeated.bin").length > first.length - 400, "repetitive data should be deflated");
  assert.equal(parsed.find((entry) => entry.name === "repeated.bin").method, 8);
  assert.equal(parsed.find((entry) => entry.name === "empty.bin").method, 0);

  // A different date changes the bytes (timestamps are fixed, not "now").
  const differentDate = createZip(entries, { date: new Date(Date.UTC(2025, 5, 15, 12, 0, 0)) });
  assert.ok(!differentDate.equals(first));
  assert.equal(readZipEntries(differentDate).length, parsed.length);
});

test("ZIP writer rejects unsafe names and duplicate entries; reader detects corruption", () => {
  assert.throws(() => createZip([{ name: "../evil.txt", data: "x" }]), /Unsafe/);
  assert.throws(() => createZip([{ name: "/abs.txt", data: "x" }]), /Unsafe/);
  assert.throws(() => createZip([{ name: "C:\\windows\\evil.txt", data: "x" }]), /Unsafe/);
  assert.throws(() => createZip([{ name: "a/../b.txt", data: "x" }]), /Unsafe/);
  assert.throws(
    () =>
      createZip([
        { name: "a.txt", data: "1" },
        { name: "A.TXT", data: "2" }
      ]),
    /Duplicate/
  );
  assert.throws(() => createZip([{ name: "bad.txt", data: 42 }]), /needs Buffer/);

  const valid = createZip({ "manifest.json": "x".repeat(2000), "a.txt": "hello" });
  assert.throws(() => readZipEntries(Buffer.from("not a zip at all, definitely not")), /ZIP/);
  assert.throws(() => readZipEntries(valid.subarray(0, 20)), /too small/);

  // Corrupt compressed data: the reader must reject via inflate error or CRC-32 mismatch.
  const corrupted = Buffer.from(valid);
  corrupted[45] ^= 0xff;
  assert.throws(() => readZipEntries(corrupted), /CRC|inflate|incorrect|invalid|header/i);

  // crc32 sanity check against the standard "123456789" test vector.
  assert.equal(crc32(Buffer.from("123456789")), 0xcbf43926);
});

/* ====================================================================== */
/* Built artifacts (present after `node scripts/build-extensions.mjs`)    */
/* ====================================================================== */

test("packaged artifacts in extensions/dist are complete and valid", { skip: existsSync(DIST_DIR) ? false : "extensions/dist not built yet (run node scripts/build-extensions.mjs)" }, () => {
  const chromeZipPath = path.join(DIST_DIR, "goliath-chrome-1.1.3.zip");
  const firefoxZipPath = path.join(DIST_DIR, "goliath-firefox-1.1.3.zip");
  const firefoxXpiPath = path.join(DIST_DIR, "goliath-firefox-1.1.3.xpi");
  for (const file of [chromeZipPath, firefoxZipPath, firefoxXpiPath]) {
    assert.ok(existsSync(file), `${path.basename(file)} must exist`);
  }

  const chromeManifest = JSON.parse(readFileSync(path.join(CHROME_DIR, "manifest.json"), "utf8"));
  const firefoxManifest = JSON.parse(readFileSync(path.join(FIREFOX_DIR, "manifest.json"), "utf8"));

  const chromeEntries = readZipEntries(readFileSync(chromeZipPath));
  const chromeExpected = packageFileList(chromeManifest);
  assert.deepEqual(chromeEntries.map((entry) => entry.name), chromeExpected);
  assert.equal(chromeEntries[0].name, "manifest.json");
  assert.equal(chromeEntries.length, 11);
  const chromeMap = readZipMap(readFileSync(chromeZipPath));
  assert.ok(chromeMap.get("manifest.json").equals(readFileSync(path.join(CHROME_DIR, "manifest.json"))));
  assert.ok(chromeMap.get("background.js").equals(readFileSync(path.join(CHROME_DIR, "background.js"))));
  for (const size of ICON_SIZES) {
    const entry = chromeMap.get(`icons/icon${size}.png`);
    assert.ok(entry && isPngBuffer(entry), `chrome zip icons/icon${size}.png must be a PNG`);
    assert.ok(entry.equals(readFileSync(path.join(CHROME_DIR, "icons", `icon${size}.png`))));
  }
  const packagedChrome = JSON.parse(chromeMap.get("manifest.json").toString("utf8"));
  assert.equal(computeChromeExtensionId(packagedChrome.key), "joeegnkoklflfgmgdmjbedpndolidlob");
  assert.deepEqual(validateChromeManifest(packagedChrome), []);
  assert.ok(!chromeEntries.some((entry) => entry.name.includes("..") || entry.name.startsWith("/") || entry.name.includes("\\")));
  assert.ok(!chromeEntries.some((entry) => entry.name.startsWith("shared/") || entry.name.startsWith("chrome/")));

  const firefoxEntries = readZipEntries(readFileSync(firefoxZipPath));
  const firefoxExpected = packageFileList(firefoxManifest);
  assert.deepEqual(firefoxEntries.map((entry) => entry.name), firefoxExpected);
  assert.equal(firefoxEntries[0].name, "manifest.json");
  const firefoxMap = readZipMap(readFileSync(firefoxZipPath));
  const packagedFirefox = JSON.parse(firefoxMap.get("manifest.json").toString("utf8"));
  assert.equal(packagedFirefox.browser_specific_settings.gecko.id, "goliath@goliath-download-manager.app");
  assert.deepEqual(validateFirefoxManifest(packagedFirefox), []);
  assert.ok(firefoxMap.get("manifest.json").equals(readFileSync(path.join(FIREFOX_DIR, "manifest.json"))));
  for (const size of ICON_SIZES) {
    assert.ok(firefoxMap.has(`icons/icon${size}.png`), `firefox zip must contain icons/icon${size}.png`);
  }

  // The XPI is the same Firefox package (byte-identical, deterministic build).
  assert.ok(readFileSync(firefoxZipPath).equals(readFileSync(firefoxXpiPath)));
});

test("build helper file lists match the shared sources", () => {
  const chromeManifest = JSON.parse(readFileSync(path.join(CHROME_DIR, "manifest.json"), "utf8"));
  const list = packageFileList(chromeManifest);
  assert.equal(list[0], "manifest.json");
  for (const file of SHARED_BROWSER_FILES) {
    assert.ok(list.includes(file), `package list must include ${file}`);
  }
  for (const size of ICON_SIZES) {
    assert.ok(list.includes(`icons/icon${size}.png`), `package list must include icons/icon${size}.png`);
  }
  assert.ok(!list.includes("detection.js/"), "sanity");
  assert.equal(EXTENSION_NAME, "Goliath Download Manager");
  assert.equal(EXTENSION_VERSION, "1.1.3");
  assert.equal(FIREFOX_ADDON_ID, SPEC_FIREFOX_ID);
  assert.equal(NATIVE_HOST_NAME, SPEC_HOST);
  assert.deepEqual(ICON_SIZES, [16, 32, 48, 128]);
});

/* ====================================================================== */
/* Background integration tests with mocked Chrome & Firefox runtimes      */
/* ====================================================================== */

function makeEvent(list) {
  return {
    addListener(fn) {
      list.push(fn);
    },
    removeListener(fn) {
      const index = list.indexOf(fn);
      if (index >= 0) {
        list.splice(index, 1);
      }
    },
    hasListener(fn) {
      return list.includes(fn);
    }
  };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function waitFor(condition, timeoutMs = 1500, label = "condition") {
  return new Promise((resolve, reject) => {
    const started = Date.now();
    const tick = () => {
      let value;
      try {
        value = condition();
      } catch (err) {
        reject(err);
        return;
      }
      if (value) {
        resolve(value);
        return;
      }
      if (Date.now() - started > timeoutMs) {
        reject(new Error(`Timed out waiting for ${label}`));
        return;
      }
      setTimeout(tick, 5);
    };
    tick();
  });
}

/** Convert VM-realm values into plain host-realm values so deepStrictEqual can compare prototypes. */
function plain(value) {
  return value === undefined ? undefined : JSON.parse(JSON.stringify(value));
}

/**
 * Minimal in-memory WebExtension runtime that mimics either Chrome's callback
 * API (with runtime.lastError) or Firefox's promise-based browser.* API.
 */
function createMockBrowser(engine, options = {}) {
  const isChrome = engine === "chrome";
  const listeners = {
    downloadCreated: [],
    headersReceived: [],
    menuClicked: [],
    message: [],
    storageChanged: [],
    installed: [],
    startup: []
  };
  const state = {
    storage: { ...(options.storage || {}) },
    nativeCalls: [],
    nativeCallArgCounts: [],
    cookies: options.cookies || [
      { name: "sid", value: "abc" },
      { name: "pref", value: "dark=1" }
    ],
    cookieLookups: [],
    notifications: [],
    cancelled: [],
    erased: [],
    cancelError: null,
    menus: [],
    menuRemoveAllCount: 0,
    tabs: options.tabs || { 1: { id: 1, url: "https://example.com/page.html" } },
    webRequestRegistration: null,
    userAgent: "TestAgent/1.0"
  };
  state.nativeHandler = options.nativeHandler || ((message) => {
    if (message.type === "ping") {
      return { ok: true, data: { app: "goliath", version: "1.1.3", captureEnabled: true, autoStart: true } };
    }
    if (message.type === "download") {
      return { ok: true, data: { duplicate: false, download: { status: "queued", filename: message.payload.filename, url: message.payload.url } } };
    }
    if (message.type === "suggest") {
      return { ok: true, data: { duplicate: false, link: { filename: message.payload.filename, url: message.payload.url } } };
    }
    return { ok: false, error: "unknown_type" };
  });

  /* ---- storage ---- */
  function storageGetSync(keys) {
    if (keys === null || keys === undefined) {
      return { ...state.storage };
    }
    const result = {};
    const list = Array.isArray(keys) ? keys : typeof keys === "string" ? [keys] : Object.keys(keys || {});
    for (const key of list) {
      if (Object.prototype.hasOwnProperty.call(state.storage, key)) {
        result[key] = state.storage[key];
      }
    }
    return result;
  }
  function applyStorage(items) {
    const changes = {};
    for (const [key, value] of Object.entries(items)) {
      changes[key] = { oldValue: state.storage[key], newValue: value };
      state.storage[key] = value;
    }
    for (const fn of listeners.storageChanged) {
      fn(changes, "local");
    }
  }
  const storageLocal = {
    get(keys, maybeCallback) {
      if (isChrome) {
        setTimeout(() => maybeCallback(storageGetSync(keys)), 0);
        return undefined;
      }
      return new Promise((resolve) => setTimeout(() => resolve(storageGetSync(keys)), 0));
    },
    set(items, maybeCallback) {
      if (isChrome) {
        setTimeout(() => {
          applyStorage(items);
          maybeCallback();
        }, 0);
        return undefined;
      }
      return new Promise((resolve) => setTimeout(() => {
        applyStorage(items);
        resolve();
      }, 0));
    }
  };

  /* ---- runtime + native messaging ---- */
  const chromeRuntime = {
    id: "joeegnkoklflfgmgdmjbedpndolidlob",
    lastError: null,
    getURL: (resource) => `chrome-extension://joeegnkoklflfgmgdmjbedpndolidlob/${resource}`,
    sendNativeMessage(host, message, callback) {
      assert.equal(host, "com.goliath.download_manager");
      state.nativeCalls.push(message);
      state.nativeCallArgCounts.push(3);
      let outcome;
      try {
        outcome = state.nativeHandler(message);
      } catch (err) {
        outcome = { __error: String((err && err.message) || err) };
      }
      setTimeout(() => {
        if (outcome && outcome.__error) {
          chromeRuntime.lastError = { message: outcome.__error };
          callback(undefined);
          chromeRuntime.lastError = null;
        } else {
          callback({ ...outcome, id: message.id });
        }
      }, 0);
    },
    onMessage: makeEvent(listeners.message),
    onInstalled: makeEvent(listeners.installed),
    onStartup: makeEvent(listeners.startup)
  };
  const firefoxRuntime = {
    id: "goliath@goliath-download-manager.app",
    lastError: null,
    getURL: (resource) => `moz-extension://11111111-2222-3333-4444-555555555555/${resource}`,
    sendNativeMessage(...args) {
      assert.equal(args.length, 2, "browser.runtime.sendNativeMessage must be called with (host, message) only");
      const [host, message] = args;
      assert.equal(host, "com.goliath.download_manager");
      state.nativeCalls.push(message);
      state.nativeCallArgCounts.push(args.length);
      return new Promise((resolve, reject) => {
        setTimeout(() => {
          let outcome;
          try {
            outcome = state.nativeHandler(message);
          } catch (err) {
            outcome = { __error: String((err && err.message) || err) };
          }
          if (outcome && outcome.__error) {
            reject(new Error(outcome.__error));
          } else {
            resolve({ ...outcome, id: message.id });
          }
        }, 0);
      });
    },
    onMessage: makeEvent(listeners.message),
    onInstalled: makeEvent(listeners.installed),
    onStartup: makeEvent(listeners.startup)
  };
  const runtime = isChrome ? chromeRuntime : firefoxRuntime;

  /* ---- downloads ---- */
  function downloadsCancel(id, maybeCallback) {
    state.cancelled.push(id);
    if (isChrome) {
      setTimeout(() => {
        if (state.cancelError) {
          chromeRuntime.lastError = { message: state.cancelError };
          maybeCallback(undefined);
          chromeRuntime.lastError = null;
        } else {
          maybeCallback();
        }
      }, 0);
      return undefined;
    }
    return state.cancelError ? Promise.reject(new Error(state.cancelError)) : Promise.resolve();
  }
  function downloadsErase(query, maybeCallback) {
    state.erased.push(query.id);
    if (isChrome) {
      setTimeout(() => maybeCallback(), 0);
      return undefined;
    }
    return Promise.resolve();
  }

  /* ---- cookies / tabs / notifications ---- */
  function cookiesGetAll(details, maybeCallback) {
    state.cookieLookups.push(details);
    if (isChrome) {
      setTimeout(() => maybeCallback(state.cookies.map((cookie) => ({ ...cookie }))), 0);
      return undefined;
    }
    return new Promise((resolve) => setTimeout(() => resolve(state.cookies.map((cookie) => ({ ...cookie }))), 0));
  }
  function tabsGet(id, maybeCallback) {
    if (isChrome) {
      setTimeout(() => {
        if (state.tabs[id]) {
          maybeCallback({ ...state.tabs[id] });
        } else {
          chromeRuntime.lastError = { message: `No tab with id: ${id}` };
          maybeCallback(undefined);
          chromeRuntime.lastError = null;
        }
      }, 0);
      return undefined;
    }
    return new Promise((resolve, reject) => setTimeout(() => {
      if (state.tabs[id]) {
        resolve({ ...state.tabs[id] });
      } else {
        reject(new Error(`Invalid tab ID: ${id}`));
      }
    }, 0));
  }
  function notificationsCreate(id, notificationOptions, maybeCallback) {
    state.notifications.push({ id, ...notificationOptions });
    if (isChrome) {
      setTimeout(() => maybeCallback(id), 0);
      return undefined;
    }
    return Promise.resolve(id);
  }

  /* ---- menus ---- */
  const chromeMenus = {
    removeAll(callback) {
      state.menuRemoveAllCount += 1;
      setTimeout(() => callback(), 0);
    },
    create(properties, callback) {
      state.menus.push({ ...properties });
      setTimeout(() => {
        if (callback) {
          callback();
        }
      }, 0);
    },
    onClicked: makeEvent(listeners.menuClicked)
  };
  const firefoxMenus = {
    removeAll() {
      state.menuRemoveAllCount += 1;
      return Promise.resolve();
    },
    create(properties) {
      state.menus.push({ ...properties });
      return properties.id;
    },
    onClicked: makeEvent(listeners.menuClicked)
  };

  /* ---- webRequest ---- */
  const webRequest = {
    onHeadersReceived: {
      addListener(fn, filter, extraInfoSpec) {
        listeners.headersReceived.push(fn);
        state.webRequestRegistration = { filter, extraInfoSpec };
      }
    }
  };

  const api = {
    runtime,
    storage: { local: storageLocal, onChanged: makeEvent(listeners.storageChanged) },
    downloads: {
      onCreated: makeEvent(listeners.downloadCreated),
      cancel: downloadsCancel,
      erase: downloadsErase
    },
    cookies: { getAll: cookiesGetAll },
    tabs: { get: tabsGet },
    notifications: { create: notificationsCreate },
    webRequest
  };
  if (isChrome) {
    api.contextMenus = chromeMenus;
  } else {
    api.menus = firefoxMenus;
  }

  state.listeners = listeners;
  state.applyStorage = applyStorage;
  state.emitDownloadCreated = (item) => {
    for (const fn of listeners.downloadCreated) {
      fn({ ...item });
    }
  };
  state.emitHeaders = (details) => {
    for (const fn of listeners.headersReceived) {
      fn({ ...details });
    }
  };
  state.emitMenuClick = (info) => {
    for (const fn of listeners.menuClicked) {
      fn({ ...info }, { id: 1 });
    }
  };
  state.sendMessage = (message) => new Promise((resolve, reject) => {
    let settled = false;
    const finish = (value) => {
      if (!settled) {
        settled = true;
        resolve(value);
      }
    };
    const fail = (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    };
    let keptOpen = false;
    for (const fn of listeners.message) {
      const result = fn(message, { id: runtime.id }, finish);
      if (result === true) {
        keptOpen = true;
      } else if (result && typeof result.then === "function") {
        keptOpen = true;
        result.then(finish, fail);
      }
    }
    if (!keptOpen) {
      setTimeout(() => finish(undefined), 25);
    }
  });

  return { engine, isChrome, api, state };
}

/** Load common.js + detection.js + background.js into a fresh VM with a mock runtime. */
function loadBackground(engine, options = {}) {
  const env = createMockBrowser(engine, options);
  const sandbox = {
    console,
    setTimeout,
    clearTimeout,
    URL,
    crypto: globalThis.crypto,
    navigator: { userAgent: env.state.userAgent }
  };
  sandbox[engine === "chrome" ? "chrome" : "browser"] = env.api;
  const context = vm.createContext(sandbox);
  for (const file of ["common.js", "detection.js", "background.js"]) {
    vm.runInContext(readFileSync(path.join(SHARED_DIR, file), "utf8"), context, { filename: file });
  }
  env.context = context;
  env.sandbox = sandbox;
  return env;
}

test("background (Chrome callbacks): intercepts browser downloads, cancels them and sends the native download payload", async () => {
  const env = loadBackground("chrome");
  await waitFor(() => env.state.menus.length === 4, 1000, "context menus creation");
  await sleep(15);

  env.state.emitDownloadCreated({
    id: 7,
    url: "https://files.example.com/archive.zip?token=abc",
    finalUrl: "https://files.example.com/archive.zip?token=abc",
    filename: "C:\\Users\\Me\\Downloads\\archive.zip",
    referrer: "https://example.com/page.html",
    mime: "application/zip",
    totalBytes: 2048,
    state: "in_progress"
  });

  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "native download call");
  const call = env.state.nativeCalls[0];
  assert.equal(call.type, "download");
  assert.equal(typeof call.id, "string");
  assert.ok(call.id.length >= 8);
  assert.deepEqual(plain(call.payload), {
    url: "https://files.example.com/archive.zip?token=abc",
    referrer: "https://example.com/page.html",
    pageUrl: "https://example.com/page.html",
    cookies: "sid=abc; pref=dark=1",
    userAgent: "TestAgent/1.0",
    mimeType: "application/zip",
    size: 2048
  });
  assert.deepEqual(env.state.cancelled, [7]);
  assert.deepEqual(env.state.erased, [7]);
  assert.deepEqual(plain(env.state.cookieLookups), [{ url: "https://files.example.com/archive.zip?token=abc" }]);

  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "recent handoff persisted");
  const recent = env.state.storage["goliath.recent"][0];
  assert.equal(recent.kind, "download");
  assert.equal(recent.status, "sent");
  assert.equal(recent.filename, "archive.zip");
  assert.equal(recent.host, "files.example.com");
  assert.equal(recent.error, null);
  assert.ok(recent.durationMs >= 0);
  assert.equal(typeof recent.createdAt, "number");

  // Same URL again within 15 s: no second cancel and no second native message.
  env.state.emitDownloadCreated({
    id: 8,
    url: "https://files.example.com/archive.zip?token=abc",
    filename: "",
    state: "in_progress"
  });
  await sleep(60);
  assert.equal(env.state.nativeCalls.length, 1);
  assert.deepEqual(env.state.cancelled, [7]);

  // Non-http(s) downloads (blob:, data:, file:) are never touched.
  env.state.emitDownloadCreated({ id: 9, url: "blob:https://example.com/uuid", state: "in_progress" });
  await sleep(40);
  assert.deepEqual(env.state.cancelled, [7]);
  assert.equal(env.state.nativeCalls.length, 1);
});

test("background (Chrome): GitHub release redirects omit the UUID browser name so Content-Disposition wins", async () => {
  const env = loadBackground("chrome");
  await sleep(20);
  const uuid = "81fd25fd-a56b-491c-a434-ad50bca8a769";
  const finalUrl = `https://release-assets.githubusercontent.com/github-production-release-asset/1519827260/${uuid}?sp=r&sig=abc`;
  const initialUrl =
    "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.1.3/GoliathDownloadManager-1.1.3-Setup-x64.exe";

  // Chrome reported the browser temp/redirect name (UUID without extension).
  env.state.emitDownloadCreated({
    id: 71,
    url: initialUrl,
    finalUrl,
    filename: `C:\\Users\\User\\Downloads\\${uuid}`,
    referrer: "https://goliath-download-manager.vercel.app/",
    mime: "application/octet-stream",
    totalBytes: 3660751,
    state: "in_progress"
  });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "native download call for UUID name");
  const uuidCall = env.state.nativeCalls[0];
  assert.equal(uuidCall.payload.url, finalUrl);
  assert.equal("filename" in uuidCall.payload, false, "URL-derived UUID name must not be sent as a locked filename");
  assert.equal(uuidCall.payload.referrer, "https://goliath-download-manager.vercel.app/");
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "recent UUID entry");
  assert.equal(env.state.storage["goliath.recent"][0].filename, "GoliathDownloadManager-1.1.3-Setup-x64.exe");

  // Chrome already resolved the real filename: keep it.
  env.state.emitDownloadCreated({
    id: 72,
    url: "https://github.com/harrykaripidis/goliath-download-manager/releases/download/v1.1.3/goliath-chrome-1.1.3.zip",
    finalUrl: `https://release-assets.githubusercontent.com/github-production-release-asset/1519827260/${uuid}-2?sp=r&sig=def`,
    filename: "C:\\Users\\User\\Downloads\\goliath-chrome-1.1.3.zip",
    state: "in_progress"
  });
  await waitFor(() => env.state.nativeCalls.length === 2, 1000, "native download call for resolved name");
  const resolvedCall = env.state.nativeCalls[1];
  assert.equal(resolvedCall.payload.filename, "goliath-chrome-1.1.3.zip");
  assert.match(resolvedCall.payload.url, /release-assets\.githubusercontent\.com/);
});

test("background (Chrome): auto-capture toggle, completed items and un-cancellable downloads are respected", async () => {
  const env = loadBackground("chrome");
  await sleep(20);

  env.state.applyStorage({ "goliath.settings": { autoCapture: false, captureLinks: true } });
  await sleep(10);
  env.state.emitDownloadCreated({ id: 1, url: "https://example.com/a.zip", state: "in_progress" });
  await sleep(50);
  assert.equal(env.state.cancelled.length, 0);
  assert.equal(env.state.nativeCalls.length, 0);

  env.state.applyStorage({ "goliath.settings": { autoCapture: true, captureLinks: true } });
  await sleep(10);

  // The browser refuses to cancel (already complete): no handoff is attempted.
  env.state.cancelError = "Download already complete";
  env.state.emitDownloadCreated({ id: 2, url: "https://example.com/b.zip", state: "in_progress" });
  await sleep(80);
  assert.deepEqual(env.state.cancelled, [2]);
  assert.equal(env.state.nativeCalls.length, 0);
  assert.equal(env.state.storage["goliath.recent"], undefined);

  // Items reported as complete are skipped before any API call.
  env.state.cancelError = null;
  env.state.emitDownloadCreated({ id: 3, url: "https://example.com/c.zip", state: "complete" });
  await sleep(40);
  assert.deepEqual(env.state.cancelled, [2]);
  assert.equal(env.state.nativeCalls.length, 0);
});

test("background (Chrome): native host failures notify the user and are recorded without crashing", async () => {
  let mode = "missing";
  const env = loadBackground("chrome", {
    nativeHandler() {
      return mode === "missing" ? { __error: "Specified native messaging host not found." } : { ok: false, error: "capture_disabled" };
    }
  });
  await sleep(20);

  env.state.emitDownloadCreated({ id: 5, url: "https://example.com/one.zip", state: "in_progress" });
  await waitFor(() => env.state.notifications.length === 1, 1000, "unavailable notification");
  assert.equal(env.state.notifications[0].title, "Goliath is unavailable");
  assert.match(env.state.notifications[0].message, /Goliath/);
  assert.equal(
    env.state.notifications[0].iconUrl,
    "chrome-extension://joeegnkoklflfgmgdmjbedpndolidlob/icons/icon128.png"
  );
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "failed recent entry");
  assert.equal(env.state.storage["goliath.recent"][0].status, "failed");
  assert.equal(env.state.storage["goliath.recent"][0].error, "not_installed");
  assert.match(env.state.storage["goliath.recent"][0].detail, /native host/i);

  // App-side capture disabled: still recorded, notification is throttled by the cooldown.
  mode = "disabled";
  env.state.emitDownloadCreated({ id: 6, url: "https://example.com/two.zip", state: "in_progress" });
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 2, 1000, "second recent entry");
  assert.equal(env.state.notifications.length, 1, "notifications are throttled");
  assert.equal(env.state.storage["goliath.recent"][0].status, "failed");
  assert.equal(env.state.storage["goliath.recent"][0].error, "capture_disabled");

  // A fresh session with capture disabled gets the specific notification title.
  const env2 = loadBackground("chrome", { nativeHandler: () => ({ ok: false, error: "capture_disabled" }) });
  await sleep(20);
  env2.state.emitDownloadCreated({ id: 1, url: "https://example.com/three.zip", state: "in_progress" });
  await waitFor(() => env2.state.notifications.length === 1, 1000, "capture-disabled notification");
  assert.equal(env2.state.notifications[0].title, "Goliath browser capture is off");
});

test("background (Chrome): request capture suggests downloadable responses with cookies and dedupes for 10 minutes", async () => {
  const env = loadBackground("chrome");
  await waitFor(() => env.state.webRequestRegistration !== null, 500, "webRequest registration");
  assert.deepEqual(plain(env.state.webRequestRegistration.filter), {
    urls: ["http://*/*", "https://*/*"],
    types: ["main_frame", "object", "xmlhttprequest"]
  });
  assert.deepEqual(plain(env.state.webRequestRegistration.extraInfoSpec), ["responseHeaders"]);
  await sleep(15);

  env.state.emitHeaders({
    url: "https://cdn.example.com/files/manual.pdf?dl=1",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [
      { name: "Content-Type", value: "application/pdf" },
      { name: "Content-Length", value: "1048576" },
      { name: "Content-Disposition", value: 'attachment; filename="manual.pdf"' }
    ]
  });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "suggest call");
  const sent = env.state.nativeCalls[0];
  assert.equal(sent.type, "suggest");
  assert.deepEqual(plain(sent.payload), {
    url: "https://cdn.example.com/files/manual.pdf?dl=1",
    filename: "manual.pdf",
    mimeType: "application/pdf",
    pageUrl: "https://example.com/page.html",
    referrer: "https://example.com/page.html",
    cookies: "sid=abc; pref=dark=1",
    userAgent: "TestAgent/1.0",
    size: 1048576
  });
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "suggest recent entry");
  assert.equal(env.state.storage["goliath.recent"][0].kind, "suggest");
  assert.equal(env.state.storage["goliath.recent"][0].status, "inbox");
  assert.equal(env.state.storage["goliath.recent"][0].detail, "Added to Link Grabber");
  assert.equal(env.state.cancelled.length, 0, "request capture must never cancel requests");

  // Duplicate within 10 minutes, plus responses that must be skipped.
  env.state.emitHeaders({
    url: "https://cdn.example.com/files/manual.pdf?dl=1",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "application/pdf" }]
  });
  env.state.emitHeaders({
    url: "https://cdn.example.com/live/seg-1.ts",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "video/mp2t" }]
  });
  env.state.emitHeaders({
    url: "https://cdn.example.com/big.mp4",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 206,
    tabId: 1,
    responseHeaders: [
      { name: "Content-Type", value: "video/mp4" },
      { name: "Content-Range", value: "bytes 0-1023/999999" }
    ]
  });
  env.state.emitHeaders({
    url: "https://api.example.com/export",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [
      { name: "Content-Type", value: "application/octet-stream" },
      { name: "Content-Length", value: "2048" }
    ]
  });
  env.state.emitHeaders({
    url: "https://example.com/page.html",
    type: "main_frame",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "text/html" }]
  });
  env.state.emitHeaders({
    url: "https://example.com/missing.zip",
    type: "main_frame",
    method: "GET",
    statusCode: 404,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "text/html" }]
  });
  await sleep(90);
  assert.equal(env.state.nativeCalls.length, 1, "only the first PDF should have been suggested");

  // Turning "Capture download links from requests" off stops suggestions immediately.
  env.state.applyStorage({ "goliath.settings": { autoCapture: true, captureLinks: false } });
  await sleep(10);
  env.state.emitHeaders({
    url: "https://cdn.example.com/files/other.zip",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [
      { name: "Content-Type", value: "application/zip" },
      { name: "Content-Length", value: "4096" }
    ]
  });
  await sleep(70);
  assert.equal(env.state.nativeCalls.length, 1);
});

test("background (Chrome): unavailable host pauses background suggestions quietly and resumes after a successful ping", async () => {
  let available = false;
  const env = loadBackground("chrome", {
    nativeHandler(message) {
      if (!available) {
        return { __error: "Specified native messaging host not found." };
      }
      return { ok: true, data: { duplicate: false, link: { filename: message.payload.filename, url: message.payload.url } } };
    }
  });
  await sleep(20);

  env.state.emitHeaders({
    url: "https://cdn.example.com/one.zip",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
  });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "first suggestion attempt");
  await sleep(50);
  assert.equal(env.state.notifications.length, 0, "background sniffing must not raise unavailable notifications");
  assert.equal(env.state.storage["goliath.recent"], undefined, "failed background suggestions are not added to the recent list");

  // Backoff: a different URL is not attempted while the host-missing backoff is active.
  env.state.emitHeaders({
    url: "https://cdn.example.com/two.zip",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
  });
  await sleep(70);
  assert.equal(env.state.nativeCalls.length, 1, "suggestions stay paused during the backoff");

  // The popup reached the host successfully: request capture resumes right away.
  available = true;
  const pong = await env.state.sendMessage({ type: "goliath:native-ok" });
  assert.deepEqual(plain(pong), { ok: true, data: null });

  env.state.emitHeaders({
    url: "https://cdn.example.com/three.zip",
    type: "xmlhttprequest",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "application/zip" }]
  });
  await waitFor(() => env.state.nativeCalls.length === 2, 1000, "suggestion after resume");
  assert.equal(env.state.nativeCalls[1].type, "suggest");
  assert.equal(env.state.nativeCalls[1].payload.url, "https://cdn.example.com/three.zip");
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "resumed suggestion recorded");
});

test("background (Chrome): deferred main-frame suggestions avoid duplicates for downloads and still fire for rendered files", async () => {
  // Case 1: navigation turns into a browser download — the download wins and no stale suggestion remains.
  const env = loadBackground("chrome");
  await sleep(20);
  env.state.emitHeaders({
    url: "https://cdn.example.com/deferred.zip",
    type: "main_frame",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [
      { name: "Content-Type", value: "application/zip" },
      { name: "Content-Disposition", value: 'attachment; filename="deferred.zip"' }
    ]
  });
  await sleep(60);
  assert.equal(env.state.nativeCalls.length, 0, "main_frame suggestions are deferred while auto-capture is on");
  env.state.emitDownloadCreated({ id: 11, url: "https://cdn.example.com/deferred.zip", state: "in_progress" });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "download handoff");
  assert.equal(env.state.nativeCalls[0].type, "download");
  await sleep(1700);
  assert.equal(env.state.nativeCalls.length, 1, "the deferred suggestion must have been cancelled by the download handoff");
  assert.equal((env.state.storage["goliath.recent"] || []).length, 1);

  // Case 2: the browser renders the response (no download created) — the deferred suggestion fires.
  const env2 = loadBackground("chrome");
  await sleep(20);
  env2.state.emitHeaders({
    url: "https://cdn.example.com/manual.pdf",
    type: "main_frame",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    responseHeaders: [{ name: "Content-Type", value: "application/pdf" }]
  });
  await sleep(60);
  assert.equal(env2.state.nativeCalls.length, 0);
  await waitFor(() => env2.state.nativeCalls.length === 1, 2500, "deferred suggestion");
  assert.equal(env2.state.nativeCalls[0].type, "suggest");
  assert.equal(env2.state.nativeCalls[0].payload.url, "https://cdn.example.com/manual.pdf");
  assert.equal(env2.state.nativeCalls[0].payload.pageUrl, "https://cdn.example.com/manual.pdf");
});

test("background (Chrome): context menus and popup messages send downloads and maintain recent handoffs", async () => {
  const env = loadBackground("chrome");
  await waitFor(() => env.state.menus.length === 4, 1000, "context menus");
  assert.deepEqual(env.state.menus.map((menu) => menu.id), [
    "goliath-download-link",
    "goliath-download-image",
    "goliath-download-media",
    "goliath-download-page"
  ]);
  assert.equal(env.state.menus[0].title, "Download with Goliath");
  assert.deepEqual(plain(env.state.menus[0].contexts), ["link"]);
  assert.deepEqual(plain(env.state.menus[1].contexts), ["image"]);
  assert.deepEqual(plain(env.state.menus[2].contexts), ["video", "audio"]);
  assert.equal(env.state.menus[3].title, "Send page link to Goliath");
  assert.deepEqual(plain(env.state.menus[3].contexts), ["page"]);
  await sleep(15);

  env.state.emitMenuClick({
    menuItemId: "goliath-download-link",
    linkUrl: "https://example.com/files/tool.exe",
    pageUrl: "https://example.com/page.html"
  });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "context-menu download");
  let call = env.state.nativeCalls[0];
  assert.equal(call.type, "download");
  assert.equal(call.payload.url, "https://example.com/files/tool.exe");
  assert.equal(call.payload.filename, "tool.exe");
  assert.equal(call.payload.referrer, "https://example.com/page.html");
  assert.equal(call.payload.pageUrl, "https://example.com/page.html");
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "context recent entry");
  assert.equal(env.state.storage["goliath.recent"][0].kind, "context");
  assert.equal(env.state.storage["goliath.recent"][0].status, "sent");

  // Explicit context-menu actions work even when auto-capture is off.
  env.state.applyStorage({ "goliath.settings": { autoCapture: false, captureLinks: true } });
  await sleep(10);
  env.state.emitMenuClick({
    menuItemId: "goliath-download-page",
    pageUrl: "https://example.com/gallery/index.html"
  });
  await waitFor(() => env.state.nativeCalls.length === 2, 1000, "page menu download");
  call = env.state.nativeCalls[1];
  assert.equal(call.payload.url, "https://example.com/gallery/index.html");
  assert.equal(call.payload.filename, "index.html");

  // Popup: "Send this page to Goliath".
  env.state.applyStorage({ "goliath.settings": { autoCapture: true, captureLinks: true } });
  await sleep(10);
  const response = await env.state.sendMessage({ type: "goliath:send-page", url: "https://example.com/docs/guide.html", title: "Guide" });
  assert.equal(response.ok, true);
  assert.equal(response.status, "sent");
  await waitFor(() => env.state.nativeCalls.length === 3, 1000, "popup send-page download");
  call = env.state.nativeCalls[2];
  assert.equal(call.type, "download");
  assert.equal(call.payload.url, "https://example.com/docs/guide.html");
  assert.equal(call.payload.filename, "guide.html");
  assert.equal(call.payload.pageUrl, "https://example.com/docs/guide.html");

  // Popup: invalid URLs are rejected without native traffic.
  const invalid = await env.state.sendMessage({ type: "goliath:send-page", url: "chrome://extensions" });
  assert.equal(invalid.ok, false);
  assert.equal(invalid.error, "invalid_url");
  assert.equal(env.state.nativeCalls.length, 3);

  // Popup: state snapshot & clearing recent.
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 3, 1000, "three recent handoffs");
  const snapshot = await env.state.sendMessage({ type: "goliath:get-state" });
  assert.equal(snapshot.ok, true);
  assert.deepEqual(plain(snapshot.data.settings), { autoCapture: true, captureLinks: true });
  assert.equal(snapshot.data.recent.length, 3);
  assert.equal(snapshot.data.recent[0].kind, "page");
  assert.equal(snapshot.data.version, "1.1.3");
  const cleared = await env.state.sendMessage({ type: "goliath:clear-recent" });
  assert.deepEqual(plain(cleared), { ok: true, data: null });
  await waitFor(() => Array.isArray(env.state.storage["goliath.recent"]) && env.state.storage["goliath.recent"].length === 0, 1000, "recent cleared");

  // Unrelated messages are left unanswered.
  assert.equal(await env.state.sendMessage({ type: "not-goliath" }), undefined);
});

test("background (Firefox promises): interception, request capture, menus and popup messages work through browser.* promises", async () => {
  const env = loadBackground("firefox");
  await waitFor(() => env.state.menus.length === 4, 1000, "firefox menus");
  assert.deepEqual(env.state.menus.map((menu) => menu.id), [
    "goliath-download-link",
    "goliath-download-image",
    "goliath-download-media",
    "goliath-download-page"
  ]);
  assert.equal(env.state.webRequestRegistration !== null, true);
  await sleep(15);

  env.state.emitDownloadCreated({
    id: 21,
    url: "https://files.example.com/linux.iso",
    filename: "/home/me/Downloads/linux.iso",
    referrer: "https://example.com/downloads",
    mime: "application/x-iso9660-image",
    totalBytes: 0,
    state: "in_progress"
  });
  await waitFor(() => env.state.nativeCalls.length === 1, 1000, "firefox download call");
  const call = env.state.nativeCalls[0];
  assert.equal(call.type, "download");
  assert.equal(call.payload.url, "https://files.example.com/linux.iso");
  assert.equal("filename" in call.payload, false, "URL-derived browser filename is omitted; Goliath probes Content-Disposition");
  assert.equal(call.payload.cookies, "sid=abc; pref=dark=1");
  assert.equal(call.payload.mimeType, "application/x-iso9660-image");
  assert.equal("size" in call.payload, false, "unknown totalBytes (0) must not be sent as size");
  assert.deepEqual(env.state.nativeCallArgCounts, [2], "browser.runtime.sendNativeMessage is called with (host, message) only");
  assert.deepEqual(env.state.cancelled, [21]);
  assert.deepEqual(env.state.erased, [21]);
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 1, 1000, "firefox recent entry");
  assert.equal(env.state.storage["goliath.recent"][0].status, "sent");
  assert.equal(env.state.storage["goliath.recent"][0].kind, "download");

  // Request capture through browser.webRequest (object response in a tab).
  env.state.emitHeaders({
    url: "https://cdn.example.com/manual.pdf",
    type: "object",
    method: "GET",
    statusCode: 200,
    tabId: 1,
    initiator: "https://example.com",
    responseHeaders: [
      { name: "Content-Type", value: "application/pdf" },
      { name: "Content-Length", value: "500000" }
    ]
  });
  await waitFor(() => env.state.nativeCalls.length === 2, 1000, "firefox suggest call");
  const suggest = env.state.nativeCalls[1];
  assert.equal(suggest.type, "suggest");
  assert.equal(suggest.payload.url, "https://cdn.example.com/manual.pdf");
  assert.equal(suggest.payload.filename, "manual.pdf");
  assert.equal(suggest.payload.pageUrl, "https://example.com/page.html", "the tab URL is used when documentUrl/originUrl are absent");
  assert.equal(suggest.payload.size, 500000);
  await waitFor(() => (env.state.storage["goliath.recent"] || []).length === 2, 1000, "firefox recent entry 2");
  assert.equal(env.state.storage["goliath.recent"][0].kind, "suggest");
  assert.equal(env.state.storage["goliath.recent"][0].status, "inbox");

  // Popup messages are answered via the Promise returned from browser.runtime.onMessage.
  const stateResponse = await env.state.sendMessage({ type: "goliath:get-state" });
  assert.equal(stateResponse.ok, true);
  assert.deepEqual(plain(stateResponse.data.settings), { autoCapture: true, captureLinks: true });
  assert.equal(stateResponse.data.recent.length, 2);
  const pageResponse = await env.state.sendMessage({ type: "goliath:send-page", url: "https://example.com/page.html" });
  assert.equal(pageResponse.ok, true);
  assert.equal(pageResponse.status, "sent");
  await waitFor(() => env.state.nativeCalls.length === 3, 1000, "firefox send-page call");
  assert.equal(env.state.nativeCalls[2].type, "download");
  assert.equal(env.state.nativeCalls[2].payload.pageUrl, "https://example.com/page.html");
  assert.deepEqual(env.state.nativeCallArgCounts, [2, 2, 2]);

  // Context menu click on Firefox.
  env.state.emitMenuClick({
    menuItemId: "goliath-download-media",
    srcUrl: "https://cdn.example.com/clip.mp4",
    pageUrl: "https://example.com/watch"
  });
  await waitFor(() => env.state.nativeCalls.length === 4, 1000, "firefox context-menu call");
  assert.equal(env.state.nativeCalls[3].payload.url, "https://cdn.example.com/clip.mp4");
  assert.equal(env.state.nativeCalls[3].payload.filename, "clip.mp4");
});

/*
 * Goliath Download Manager — pure response detection & filename helpers.
 *
 * This file is shared by both the Chrome and Firefox extensions (copied into
 * extensions/chrome and extensions/firefox by scripts/build-extensions.mjs)
 * and is also loadable from Node for unit tests (CommonJS export + browser
 * global `GoliathDetection`). No browser APIs are used in here.
 */
(function (root, factory) {
  "use strict";
  var api = factory();
  if (typeof module === "object" && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.GoliathDetection = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : this, function () {
  "use strict";

  /** Generic binary MIME types that need the XHR size threshold. */
  var GENERIC_BINARY_MIMES = new Set([
    "application/octet-stream",
    "binary/octet-stream"
  ]);

  /** For `application/octet-stream` XHR responses, require at least this many bytes. */
  var OCTET_STREAM_XHR_MIN_BYTES = 64 * 1024;

  /** HLS / DASH manifests and segments: never suggest these as downloads. */
  var STREAMING_EXTENSIONS = new Set(["m3u8", "mpd", "ts", "m4s"]);
  var STREAMING_MIMES = new Set([
    "application/vnd.apple.mpegurl",
    "application/x-mpegurl",
    "audio/mpegurl",
    "audio/x-mpegurl",
    "application/dash+xml",
    "application/vnd.ms-sstr+xml",
    "video/mp2t",
    "video/iso.segment",
    "audio/iso.segment"
  ]);

  /** Web page MIME types: a "downloadable" URL extension serving HTML is almost always a soft 404. */
  var DOCUMENT_MIMES = new Set(["text/html", "application/xhtml+xml"]);

  /** Well-known binary / downloadable MIME types (non-generic). */
  var BINARY_MIMES = new Set([
    // Archives & disk images
    "application/zip",
    "application/x-zip-compressed",
    "application/x-zip",
    "application/x-7z-compressed",
    "application/x-rar-compressed",
    "application/vnd.rar",
    "application/x-tar",
    "application/gzip",
    "application/x-gzip",
    "application/x-bzip2",
    "application/x-xz",
    "application/zstd",
    "application/java-archive",
    "application/x-iso9660-image",
    "application/x-cd-image",
    "application/x-apple-diskimage",
    "application/x-compress",
    "application/x-compressed",
    // Executables, installers & packages
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-ms-installer",
    "application/x-msi",
    "application/vnd.microsoft.portable-executable",
    "application/x-dosexec",
    "application/x-executable",
    "application/x-sharedlib",
    "application/x-pie-executable",
    "application/vnd.debian.binary-package",
    "application/x-debian-package",
    "application/x-rpm",
    "application/x-redhat-package-manager",
    "application/vnd.android.package-archive",
    "application/x-msix",
    "application/vnd.ms-appx",
    "application/x-apple-installer",
    "application/x-ms-shortcut",
    // Documents & e-books
    "application/pdf",
    "application/postscript",
    "application/msword",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/vnd.ms-word.document.macroenabled.12",
    "application/vnd.ms-excel.sheet.macroenabled.12",
    "application/vnd.ms-powerpoint.presentation.macroenabled.12",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
    "application/vnd.openxmlformats-officedocument.presentationml.template",
    "application/vnd.oasis.opendocument.text",
    "application/vnd.oasis.opendocument.spreadsheet",
    "application/vnd.oasis.opendocument.presentation",
    "application/epub+zip",
    "application/x-mobipocket-ebook",
    "application/vnd.amazon.ebook",
    "application/rtf",
    "application/x-sqlite3",
    // Fonts
    "application/vnd.ms-fontobject",
    "application/font-woff",
    "application/font-woff2",
    "application/x-font-ttf",
    "application/x-font-otf",
    "font/woff",
    "font/woff2",
    "font/ttf",
    "font/otf",
    "font/collection",
    // Explicit "please download this" generic types
    "application/x-download",
    "application/force-download",
    "application/download",
    "application/save"
  ]);

  /** Known downloadable file extensions (lowercase, no dot). Media streaming types are excluded. */
  var DOWNLOADABLE_EXTENSIONS = new Set([
    // compressed / disk images
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "tgz", "tbz", "tbz2", "txz",
    "zst", "lz4", "lzh", "arj", "cab", "iso", "img", "dmg", "wim", "vhd", "vhdx",
    // programs / installers / archives
    "exe", "msi", "msix", "msixbundle", "appx", "appxbundle", "apk", "ipa", "pkg",
    "deb", "rpm", "appimage", "bat", "cmd", "com", "jar", "bin", "xpi", "crx",
    "vsix", "nupkg", "run",
    // documents / e-books / data
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "odt", "ods", "odp",
    "epub", "mobi", "azw3", "csv",
    // video
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "3gp",
    "m2ts", "mts", "vob", "ogv",
    // audio
    "mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "aiff", "aif", "mid",
    "midi", "amr",
    // images
    "jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "svg", "ico", "heic",
    "heif", "avif", "psd"
  ]);

  var MAX_FILENAME_LENGTH = 180;

  function isHttpUrl(url) {
    if (typeof url !== "string" || !url) {
      return false;
    }
    if (!/^https?:\/\//i.test(url)) {
      return false;
    }
    try {
      var parsed = new URL(url);
      return parsed.protocol === "http:" || parsed.protocol === "https:";
    } catch (err) {
      return false;
    }
  }

  function normalizeMime(contentType) {
    if (typeof contentType !== "string") {
      return "";
    }
    return contentType.split(";")[0].trim().toLowerCase();
  }

  /**
   * Case-insensitive header lookup.
   * Accepts webRequest responseHeaders ([{name, value}]), a plain object map,
   * or an array of [name, value] pairs. Returns the first string value or null.
   */
  function getHeader(headers, name) {
    if (!headers || !name) {
      return null;
    }
    var wanted = String(name).toLowerCase();
    var i;
    if (Array.isArray(headers)) {
      for (i = 0; i < headers.length; i++) {
        var entry = headers[i];
        if (!entry) {
          continue;
        }
        if (Array.isArray(entry)) {
          if (String(entry[0] || "").toLowerCase() === wanted) {
            return entry[1] == null ? null : String(entry[1]);
          }
          continue;
        }
        if (typeof entry === "object" && String(entry.name || "").toLowerCase() === wanted) {
          return entry.value == null ? null : String(entry.value);
        }
      }
      return null;
    }
    if (typeof headers === "object") {
      var keys = Object.keys(headers);
      for (i = 0; i < keys.length; i++) {
        if (keys[i].toLowerCase() === wanted) {
          var value = headers[keys[i]];
          return value == null ? null : String(value);
        }
      }
    }
    return null;
  }

  /** Parse a Content-Length header into a non-negative integer, or null. */
  function parseContentLength(headers) {
    var raw = getHeader(headers, "content-length");
    if (raw == null) {
      return null;
    }
    var trimmed = String(raw).trim();
    if (!/^\d+$/.test(trimmed)) {
      return null;
    }
    var value = Number(trimmed);
    return Number.isSafeInteger(value) && value >= 0 ? value : null;
  }

  /** Parse a Content-Range header. Returns null if absent, otherwise {start, end, total}. */
  function parseContentRange(headers) {
    var raw = getHeader(headers, "content-range");
    if (raw == null) {
      return null;
    }
    var text = String(raw).trim();
    var match = /^bytes\s+(\d+)-(\d+)\/(\d+|\*)$/i.exec(text);
    if (match) {
      return {
        start: Number(match[1]),
        end: Number(match[2]),
        total: match[3] === "*" ? null : Number(match[3])
      };
    }
    var unsatisfied = /^bytes\s+\*\/(\d+|\*)$/i.exec(text);
    if (unsatisfied) {
      return {
        start: null,
        end: null,
        total: unsatisfied[1] === "*" ? null : Number(unsatisfied[1])
      };
    }
    return { start: null, end: null, total: null, raw: text };
  }

  function decodePercent(value) {
    try {
      return decodeURIComponent(value);
    } catch (err) {
      return value;
    }
  }

  /**
   * Clean a candidate filename: drop directory components and control chars,
   * reject "." / "..", and cap the length while keeping a short extension.
   */
  function cleanFilename(raw) {
    if (raw == null) {
      return "";
    }
    var name = String(raw).replace(/[\u0000-\u001f\u007f]/g, "");
    name = name.replace(/^.*[\\/]/, "");
    name = name.trim();
    if (!name || name === "." || name === "..") {
      return "";
    }
    if (name.length > MAX_FILENAME_LENGTH) {
      var dot = name.lastIndexOf(".");
      if (dot > 0 && name.length - dot <= 16) {
        name = name.slice(0, MAX_FILENAME_LENGTH - (name.length - dot)) + name.slice(dot);
      } else {
        name = name.slice(0, MAX_FILENAME_LENGTH);
      }
    }
    return name;
  }

  /**
   * Parse Content-Disposition.
   * Returns { isAttachment, type, filename }. `filename*=` (RFC 5987) wins over `filename=`.
   */
  function parseContentDisposition(value) {
    var result = { isAttachment: false, type: null, filename: null };
    if (typeof value !== "string" || !value.trim()) {
      return result;
    }
    var text = value.trim();
    var semi = text.indexOf(";");
    var type = (semi === -1 ? text : text.slice(0, semi)).trim().toLowerCase();
    result.type = type || null;
    result.isAttachment = type === "attachment";

    var filename = null;

    // RFC 5987 / RFC 6266 extended filename: filename*=UTF-8''percent-encoded
    var starMatch = /(?:^|;)\s*filename\*\s*=\s*(?:"([^"]*)"|([^;]*))/i.exec(text);
    if (starMatch) {
      var rawStar = (starMatch[1] !== undefined ? starMatch[1] : starMatch[2] || "").trim();
      var extMatch = /^([^']*)'[^']*'(.*)$/.exec(rawStar);
      var encoded = extMatch ? extMatch[2] : rawStar;
      filename = decodePercent(encoded);
    }

    if (filename == null) {
      var plainMatch = /(?:^|;)\s*filename\s*=\s*("(?:[^"\\]|\\.)*"|[^;]*)/i.exec(text);
      if (plainMatch) {
        var rawPlain = (plainMatch[1] || "").trim();
        if (rawPlain.length >= 2 && rawPlain.charAt(0) === '"' && rawPlain.charAt(rawPlain.length - 1) === '"') {
          rawPlain = rawPlain.slice(1, -1).replace(/\\(.)/g, "$1");
        }
        filename = rawPlain;
      }
    }

    var cleaned = cleanFilename(filename);
    result.filename = cleaned || null;
    return result;
  }

  /** Lowercased file extension of the URL path (query/hash ignored), or "". */
  function getUrlExtension(url) {
    if (typeof url !== "string" || !url) {
      return "";
    }
    var pathname;
    try {
      pathname = new URL(url).pathname || "";
    } catch (err) {
      return "";
    }
    var segment = pathname.slice(pathname.lastIndexOf("/") + 1);
    segment = decodePercent(segment);
    var dot = segment.lastIndexOf(".");
    if (dot <= 0 || dot === segment.length - 1) {
      return "";
    }
    return segment.slice(dot + 1).toLowerCase();
  }

  /** True for HLS/DASH manifest and segment URLs (.m3u8, .mpd, .ts, .m4s). */
  function isStreamingUrl(url) {
    return STREAMING_EXTENSIONS.has(getUrlExtension(url));
  }

  /** Decoded basename of a URL's path (query/hash ignored), or "". */
  function urlPathBasename(url) {
    if (typeof url !== "string" || !url) {
      return "";
    }
    try {
      var pathname = new URL(url).pathname || "";
      var segment = pathname.slice(pathname.lastIndexOf("/") + 1);
      return cleanFilename(decodePercent(segment));
    } catch (err) {
      return "";
    }
  }

  /**
   * Decide whether a filename reported by the browser's downloads API is
   * trustworthy enough to send to Goliath as a locked name.
   *
   * Browsers can initially name a download after the final URL path (for
   * example GitHub's release-assets UUID) before applying Content-Disposition.
   * Sending that name would override the real server filename, so URL-derived
   * names, UUID placeholders and in-progress temp names are ignored and
   * Goliath's own probe resolves the filename from Content-Disposition.
   */
  function trustedBrowserFilename(browserFilename, finalUrl) {
    var name = cleanFilename(browserFilename);
    if (!name) {
      return null;
    }
    if (/\.crdownload$/i.test(name) || /^Unconfirmed \d+/i.test(name)) {
      return null;
    }
    if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(name)) {
      return null;
    }
    var fromUrl = urlPathBasename(finalUrl);
    if (fromUrl && name.toLowerCase() === fromUrl.toLowerCase()) {
      return null;
    }
    return name;
  }

  /**
   * Guess a download filename from Content-Disposition (preferred) or the URL path.
   * Always returns a non-empty, path-free name.
   */
  function guessFilename(url, dispositionFilename) {
    var fromDisposition = cleanFilename(dispositionFilename);
    if (fromDisposition) {
      return fromDisposition;
    }
    if (typeof url === "string" && url) {
      try {
        var pathname = new URL(url).pathname || "";
        var segment = pathname.slice(pathname.lastIndexOf("/") + 1);
        var decoded = cleanFilename(decodePercent(segment));
        if (decoded) {
          return decoded;
        }
      } catch (err) {
        // fall through to the default name
      }
    }
    return "download.bin";
  }

  function isGenericBinaryMime(mimeType) {
    return GENERIC_BINARY_MIMES.has(mimeType);
  }

  /** True for well-known downloadable MIME types (excluding generic octet-stream and HTML). */
  function isBinaryMime(mimeType) {
    if (!mimeType || GENERIC_BINARY_MIMES.has(mimeType) || STREAMING_MIMES.has(mimeType)) {
      return false;
    }
    if (BINARY_MIMES.has(mimeType)) {
      return true;
    }
    // Video and audio payloads are downloadable media (streaming manifests are excluded above).
    return mimeType.indexOf("video/") === 0 || mimeType.indexOf("audio/") === 0;
  }

  function isKnownDownloadableExtension(url) {
    var ext = getUrlExtension(url);
    return Boolean(ext) && DOWNLOADABLE_EXTENSIONS.has(ext);
  }

  function withChanges(base, changes) {
    var out = {};
    var key;
    for (key in base) {
      if (Object.prototype.hasOwnProperty.call(base, key)) {
        out[key] = base[key];
      }
    }
    for (key in changes) {
      if (Object.prototype.hasOwnProperty.call(changes, key)) {
        out[key] = changes[key];
      }
    }
    return out;
  }

  /**
   * Decide whether a webRequest response looks like a downloadable file.
   *
   * input: { url, statusCode, method, type, responseHeaders }
   *   type is one of "main_frame" | "object" | "xmlhttprequest" (other values are judged like main_frame).
   *
   * Rules (in order):
   *   1. Only http(s) URLs; ignore HEAD/OPTIONS.
   *   2. Skip HLS/DASH manifests & segments by URL extension and by MIME type.
   *   3. Skip partial responses (206 or any Content-Range) and non-2xx responses.
   *   4. Content-Disposition: attachment always wins.
   *   5. Generic application/octet-stream: on XHR requires Content-Length >= 64 KiB.
   *   6. Well-known binary/downloadable MIME types.
   *   7. Known downloadable URL extension (unless the server says it is an HTML page).
   *
   * Returns { downloadable, reason, url, mimeType, filename, size, contentDisposition, isAttachment }.
   */
  function detectDownloadableResponse(input) {
    input = input || {};
    var url = typeof input.url === "string" ? input.url : "";
    var type = typeof input.type === "string" ? input.type : "";
    var method = String(input.method || "GET").toUpperCase();
    var statusCode = input.statusCode == null ? 200 : Number(input.statusCode);
    var headers = input.responseHeaders || [];

    var mimeType = normalizeMime(getHeader(headers, "content-type"));
    var disposition = parseContentDisposition(getHeader(headers, "content-disposition"));
    var size = parseContentLength(headers);
    var contentRange = parseContentRange(headers);
    var filename = guessFilename(url, disposition.filename);

    var base = {
      downloadable: false,
      reason: "",
      url: url,
      mimeType: mimeType,
      filename: filename,
      size: size,
      contentDisposition: disposition.filename,
      isAttachment: disposition.isAttachment
    };
    function done(downloadable, reason) {
      return withChanges(base, { downloadable: downloadable, reason: reason });
    }

    if (!isHttpUrl(url)) {
      return done(false, "not-http");
    }
    if (method === "HEAD" || method === "OPTIONS") {
      return done(false, "ignored-method");
    }
    if (isStreamingUrl(url)) {
      return done(false, "streaming-segment");
    }
    if (STREAMING_MIMES.has(mimeType)) {
      return done(false, "streaming-mime");
    }
    if (statusCode === 206 || contentRange) {
      return done(false, "partial");
    }
    if (!(statusCode >= 200 && statusCode < 300)) {
      return done(false, "status");
    }
    if (disposition.isAttachment) {
      return done(true, "attachment");
    }

    var ext = getUrlExtension(url);
    var knownExtension = Boolean(ext) && DOWNLOADABLE_EXTENSIONS.has(ext);

    if (isGenericBinaryMime(mimeType)) {
      if (type === "xmlhttprequest" && !(size !== null && size >= OCTET_STREAM_XHR_MIN_BYTES)) {
        return done(false, "octet-stream-too-small");
      }
      return done(true, "mime");
    }
    if (isBinaryMime(mimeType)) {
      return done(true, "mime");
    }
    if (knownExtension && !DOCUMENT_MIMES.has(mimeType)) {
      return done(true, "extension");
    }
    return done(false, knownExtension ? "html-response" : "not-downloadable");
  }

  /**
   * In-memory dedupe tracker keyed by URL/string with a sliding window.
   * check(key) returns true when the key was already seen within the window
   * (and does not refresh it); otherwise it records the key and returns false.
   */
  function createDedupeTracker(windowMs) {
    var seen = new Map();
    var windowSize = Number(windowMs) > 0 ? Number(windowMs) : 0;
    var MAX_ENTRIES = 512;

    function nowMs(now) {
      return now == null ? Date.now() : Number(now);
    }
    function prune(now) {
      if (seen.size <= MAX_ENTRIES) {
        return;
      }
      seen.forEach(function (time, key) {
        if (now - time >= windowSize) {
          seen.delete(key);
        }
      });
    }

    return {
      has: function (key, now) {
        var t = seen.get(key);
        if (t === undefined) {
          return false;
        }
        if (nowMs(now) - t >= windowSize) {
          seen.delete(key);
          return false;
        }
        return true;
      },
      check: function (key, now) {
        var current = nowMs(now);
        var t = seen.get(key);
        if (t !== undefined && current - t < windowSize) {
          return true;
        }
        seen.set(key, current);
        prune(current);
        return false;
      },
      record: function (key, now) {
        var current = nowMs(now);
        seen.set(key, current);
        prune(current);
      },
      forget: function (key) {
        seen.delete(key);
      },
      clear: function () {
        seen.clear();
      },
      size: function () {
        return seen.size;
      }
    };
  }

  return {
    OCTET_STREAM_XHR_MIN_BYTES: OCTET_STREAM_XHR_MIN_BYTES,
    STREAMING_EXTENSIONS: STREAMING_EXTENSIONS,
    STREAMING_MIMES: STREAMING_MIMES,
    BINARY_MIMES: BINARY_MIMES,
    GENERIC_BINARY_MIMES: GENERIC_BINARY_MIMES,
    DOWNLOADABLE_EXTENSIONS: DOWNLOADABLE_EXTENSIONS,
    isHttpUrl: isHttpUrl,
    normalizeMime: normalizeMime,
    getHeader: getHeader,
    parseContentLength: parseContentLength,
    parseContentRange: parseContentRange,
    parseContentDisposition: parseContentDisposition,
    cleanFilename: cleanFilename,
    urlPathBasename: urlPathBasename,
    trustedBrowserFilename: trustedBrowserFilename,
    getUrlExtension: getUrlExtension,
    guessFilename: guessFilename,
    isStreamingUrl: isStreamingUrl,
    isBinaryMime: isBinaryMime,
    isGenericBinaryMime: isGenericBinaryMime,
    isKnownDownloadableExtension: isKnownDownloadableExtension,
    detectDownloadableResponse: detectDownloadableResponse,
    createDedupeTracker: createDedupeTracker
  };
});

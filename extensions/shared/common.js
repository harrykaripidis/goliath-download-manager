/*
 * Goliath Download Manager — shared extension helpers (constants, native
 * messaging bridge, storage wrappers, formatting).
 *
 * Shared by background.js and popup.js in both the Chrome and Firefox builds.
 * UMD: exposes the browser global `GoliathCommon` and a CommonJS export so
 * Node unit tests can exercise the pure helpers and API adapters with mocks.
 */
(function (root, factory) {
  "use strict";
  var api = factory(root || {});
  if (typeof module === "object" && module.exports) {
    module.exports = api;
  }
  if (root) {
    root.GoliathCommon = api;
  }
})(typeof globalThis !== "undefined" ? globalThis : this, function (root) {
  "use strict";

  var NATIVE_HOST = "com.goliath.download_manager";
  var APP_NAME = "Goliath Download Manager";
  var VERSION = "1.1.0";

  var STORAGE_KEYS = {
    settings: "goliath.settings",
    recent: "goliath.recent"
  };

  var DEFAULT_SETTINGS = {
    autoCapture: true,
    captureLinks: true
  };

  var MAX_RECENT = 10;

  /** The native host may launch Goliath (waiting up to 15 s), so pings are patient. */
  var PING_TIMEOUT_MS = 20000;
  var DOWNLOAD_TIMEOUT_MS = 10000;
  var SUGGEST_TIMEOUT_MS = 8000;

  var KNOWN_CODES = new Set([
    "not_installed",
    "app_unavailable",
    "host_error",
    "timeout",
    "capture_disabled",
    "invalid_url",
    "unknown_type",
    "unknown",
    "no_response",
    "invalid_response"
  ]);

  var ERROR_TEXT = {
    not_installed: "The Goliath native host isn't installed yet. Open Goliath and choose Extensions to finish setup.",
    app_unavailable: "Goliath Download Manager isn't running or couldn't be launched. Open Goliath, then try again.",
    host_error: "The Goliath native host closed the connection unexpectedly. Try again.",
    timeout: "Goliath didn't respond in time. Launching can take a few seconds — try again.",
    capture_disabled: "Browser capture is turned off in Goliath. Turn it on in Goliath → Settings.",
    invalid_url: "Only http:// and https:// links can be sent to Goliath.",
    unknown_type: "Goliath didn't understand that request.",
    unknown: "Couldn't reach Goliath Download Manager."
  };

  var UNAVAILABLE_CODES = new Set([
    "not_installed",
    "app_unavailable",
    "host_error",
    "timeout",
    "unknown",
    "no_response",
    "invalid_response"
  ]);

  /* ------------------------------------------------------------------ */
  /* IDs & native protocol message shapes                                */
  /* ------------------------------------------------------------------ */

  function makeId() {
    try {
      if (root.crypto && typeof root.crypto.randomUUID === "function") {
        return root.crypto.randomUUID();
      }
      if (root.crypto && typeof root.crypto.getRandomValues === "function") {
        var bytes = new Uint8Array(16);
        root.crypto.getRandomValues(bytes);
        var hex = "";
        for (var i = 0; i < bytes.length; i++) {
          hex += (bytes[i] + 256).toString(16).slice(1);
        }
        return hex;
      }
    } catch (err) {
      // ignore and fall through to Math.random
    }
    return "g-" + Date.now().toString(36) + "-" + Math.random().toString(36).slice(2, 12);
  }

  /** Build the JSON frame sent to the native host / bridge: { id, type, payload }. */
  function buildMessage(type, payload, id) {
    return {
      id: id || makeId(),
      type: type,
      payload: payload === undefined ? {} : payload
    };
  }

  function buildDownloadMessage(payload, id) {
    return buildMessage("download", payload || {}, id);
  }

  function buildSuggestMessage(payload, id) {
    return buildMessage("suggest", payload || {}, id);
  }

  function buildPingMessage(id) {
    return buildMessage("ping", {}, id);
  }

  /**
   * Normalize a raw native-host reply ({ id, ok, data } | { id, ok, error })
   * into { id, ok, data, error }. Never throws.
   */
  function normalizeBridgeResponse(raw, fallbackId) {
    if (!raw || typeof raw !== "object") {
      return { id: fallbackId === undefined ? null : fallbackId, ok: false, data: null, error: "invalid_response" };
    }
    var ok = raw.ok === true;
    return {
      id: raw.id !== undefined ? raw.id : (fallbackId === undefined ? null : fallbackId),
      ok: ok,
      data: ok ? (raw.data === undefined ? null : raw.data) : null,
      error: ok ? null : (typeof raw.error === "string" && raw.error ? raw.error : "host_error")
    };
  }

  /** Map a transport/host error (Error, message string or code) to a stable error code. */
  function classifyNativeError(input) {
    var message = "";
    var code = "";
    if (input && typeof input === "object") {
      code = typeof input.code === "string" ? input.code : "";
      message = String(input.message || "");
    } else {
      message = String(input == null ? "" : input);
    }
    var lowerCode = code.toLowerCase();
    var lowerMessage = message.toLowerCase().trim();

    if (lowerCode === "forbidden") {
      return "not_installed";
    }
    if (KNOWN_CODES.has(lowerCode)) {
      if (lowerCode === "no_response" || lowerCode === "invalid_response") {
        return "host_error";
      }
      return lowerCode;
    }
    if (KNOWN_CODES.has(lowerMessage)) {
      return classifyNativeError({ code: lowerMessage });
    }
    if (
      lowerMessage.indexOf("not found") !== -1 ||
      lowerMessage.indexOf("forbidden") !== -1 ||
      lowerMessage.indexOf("not installed") !== -1 ||
      lowerMessage.indexOf("no such native application") !== -1
    ) {
      return "not_installed";
    }
    if (lowerMessage.indexOf("app_unavailable") !== -1) {
      return "app_unavailable";
    }
    if (lowerMessage.indexOf("capture_disabled") !== -1) {
      return "capture_disabled";
    }
    if (lowerMessage.indexOf("timeout") !== -1 || lowerMessage.indexOf("timed out") !== -1 || lowerMessage.indexOf("did not respond") !== -1) {
      return "timeout";
    }
    if (
      lowerMessage.indexOf("communicating with the native messaging host") !== -1 ||
      lowerMessage.indexOf("native messaging host has quit") !== -1 ||
      lowerMessage.indexOf("host has quit") !== -1 ||
      lowerMessage.indexOf("no response") !== -1 ||
      lowerMessage.indexOf("invalid response") !== -1 ||
      lowerMessage.indexOf("no_response") !== -1 ||
      lowerMessage.indexOf("invalid_response") !== -1
    ) {
      return "host_error";
    }
    return "unknown";
  }

  function nativeErrorCode(err) {
    return classifyNativeError(err);
  }

  function isUnavailableCode(code) {
    return UNAVAILABLE_CODES.has(classifyNativeError({ code: code || "unknown", message: "" }));
  }

  function describeError(code) {
    var key = classifyNativeError({ code: code || "unknown", message: "" });
    return ERROR_TEXT[key] || ERROR_TEXT.unknown;
  }

  /* ------------------------------------------------------------------ */
  /* Small pure helpers                                                  */
  /* ------------------------------------------------------------------ */

  function isHttpUrl(url) {
    if (typeof url !== "string" || !/^https?:\/\//i.test(url)) {
      return false;
    }
    try {
      var parsed = new URL(url);
      return parsed.protocol === "http:" || parsed.protocol === "https:";
    } catch (err) {
      return false;
    }
  }

  /** Join cookies from cookies.getAll() into a Cookie header value. */
  function buildCookieHeader(cookies) {
    if (!Array.isArray(cookies) || cookies.length === 0) {
      return "";
    }
    var parts = [];
    for (var i = 0; i < cookies.length; i++) {
      var cookie = cookies[i];
      if (!cookie || typeof cookie.name !== "string" || !cookie.name || typeof cookie.value !== "string") {
        continue;
      }
      parts.push(cookie.name + "=" + cookie.value);
    }
    return parts.join("; ");
  }

  /** Persisted settings are booleans that default to true (capture everything). */
  function normalizeSettings(raw) {
    var source = raw && typeof raw === "object" ? raw : {};
    return {
      autoCapture: source.autoCapture !== false,
      captureLinks: source.captureLinks !== false
    };
  }

  /** Basename of a platform path (handles both "/" and "\"). */
  function basenameFromPath(value) {
    if (typeof value !== "string" || !value) {
      return "";
    }
    var parts = value.split(/[\\/]/);
    for (var i = parts.length - 1; i >= 0; i--) {
      if (parts[i]) {
        return parts[i];
      }
    }
    return "";
  }

  function formatHost(url) {
    if (typeof url !== "string" || !url) {
      return "";
    }
    try {
      var parsed = new URL(url);
      return parsed.host || parsed.hostname || "";
    } catch (err) {
      return "";
    }
  }

  function formatBytes(bytes) {
    var value = Number(bytes);
    if (!isFinite(value) || value < 0) {
      return "";
    }
    if (value < 1024) {
      return Math.round(value) + " B";
    }
    var units = ["KB", "MB", "GB", "TB"];
    var index = -1;
    do {
      value /= 1024;
      index += 1;
    } while (value >= 1024 && index < units.length - 1);
    var digits = value >= 100 ? 0 : value >= 10 ? 1 : 2;
    return value.toFixed(digits) + " " + units[index];
  }

  function formatDuration(ms) {
    var value = Number(ms);
    if (!isFinite(value) || value < 0) {
      return "";
    }
    if (value < 1000) {
      return Math.max(0, Math.round(value)) + " ms";
    }
    if (value < 60000) {
      return (value / 1000).toFixed(1) + " s";
    }
    var minutes = Math.floor(value / 60000);
    var seconds = Math.round((value % 60000) / 1000);
    if (seconds === 60) {
      minutes += 1;
      seconds = 0;
    }
    return minutes + "m " + seconds + "s";
  }

  function formatRelativeTime(timestamp, now) {
    var t = Number(timestamp);
    if (!isFinite(t) || t <= 0) {
      return "";
    }
    var current = now == null ? Date.now() : Number(now);
    var diff = Math.max(0, current - t);
    if (diff < 5000) {
      return "just now";
    }
    if (diff < 60000) {
      return Math.floor(diff / 1000) + "s ago";
    }
    if (diff < 3600000) {
      return Math.floor(diff / 60000) + "m ago";
    }
    if (diff < 86400000) {
      return Math.floor(diff / 3600000) + "h ago";
    }
    return Math.floor(diff / 86400000) + "d ago";
  }

  function truncateMiddle(text, maxLength) {
    var value = String(text == null ? "" : text);
    var max = Number(maxLength);
    if (!isFinite(max) || max < 4 || value.length <= max) {
      return value;
    }
    var head = Math.ceil((max - 1) / 2);
    var tail = Math.floor((max - 1) / 2);
    return value.slice(0, head) + "…" + value.slice(value.length - tail);
  }

  /* ------------------------------------------------------------------ */
  /* WebExtension API adapters (callback Chrome / promise Firefox)       */
  /* ------------------------------------------------------------------ */

  /**
   * Pick the WebExtension API: Firefox's promise-based `browser` when available,
   * otherwise Chrome's callback-based `chrome`.
   * Returns { api, promise, isFirefox }.
   */
  function pickApi(rootOverride) {
    var g = rootOverride || root || {};
    var b = g.browser;
    if (b && b.runtime && b.runtime.id) {
      var baseUrl = "";
      try {
        baseUrl = typeof b.runtime.getURL === "function" ? String(b.runtime.getURL("")) : "";
      } catch (err) {
        baseUrl = "";
      }
      return { api: b, promise: true, isFirefox: baseUrl.indexOf("moz-extension:") === 0 };
    }
    var c = g.chrome;
    if (c && c.runtime && c.runtime.id) {
      return { api: c, promise: false, isFirefox: false };
    }
    return { api: null, promise: false, isFirefox: false };
  }

  /**
   * Call a WebExtension API method regardless of callback/promise style.
   * Chrome-style methods receive a trailing callback; `runtime.lastError` is
   * read inside the callback so it is never reported as unchecked.
   */
  function callBrowserApi(api, promiseStyle, fn, thisArg, args) {
    var callArgs = args || [];
    if (promiseStyle) {
      try {
        return Promise.resolve(fn.apply(thisArg, callArgs));
      } catch (err) {
        return Promise.reject(err);
      }
    }
    return new Promise(function (resolve, reject) {
      try {
        fn.apply(thisArg, callArgs.concat([function (result) {
          var lastError = api && api.runtime ? api.runtime.lastError : null;
          if (lastError) {
            reject(new Error(lastError.message || String(lastError)));
          } else {
            resolve(result);
          }
        }]));
      } catch (err) {
        reject(err);
      }
    });
  }

  function storageGetWith(api, promiseStyle, keys) {
    return callBrowserApi(api, promiseStyle, api.storage.local.get, api.storage.local, [keys]).then(function (items) {
      return items || {};
    });
  }

  function storageSetWith(api, promiseStyle, items) {
    return callBrowserApi(api, promiseStyle, api.storage.local.set, api.storage.local, [items]).then(function () {
      return true;
    });
  }

  /** Resolve with the promise, or reject with a timeout error (code "timeout"). */
  function withTimeout(promise, ms, message) {
    return new Promise(function (resolve, reject) {
      var settled = false;
      var timer = null;
      if (ms > 0) {
        timer = setTimeout(function () {
          if (settled) {
            return;
          }
          settled = true;
          var err = new Error(message || "Operation timed out");
          err.code = "timeout";
          reject(err);
        }, ms);
      }
      Promise.resolve(promise).then(function (value) {
        if (settled) {
          return;
        }
        settled = true;
        if (timer) {
          clearTimeout(timer);
        }
        resolve(value);
      }, function (err) {
        if (settled) {
          return;
        }
        settled = true;
        if (timer) {
          clearTimeout(timer);
        }
        reject(err);
      });
    });
  }

  /**
   * Send one native message to Goliath's native host and resolve with the raw
   * host reply. Works with Chrome (callback + runtime.lastError) and Firefox
   * (promise). Rejects with an Error carrying `.code`.
   */
  function sendNativeMessageWith(api, promiseStyle, message, timeoutMs) {
    return new Promise(function (resolve, reject) {
      var settled = false;
      var timer = null;
      var host = api && api.runtime ? api.runtime : null;

      function clearTimer() {
        if (timer) {
          clearTimeout(timer);
          timer = null;
        }
      }
      function finishError(err) {
        if (settled) {
          return;
        }
        settled = true;
        clearTimer();
        var error = err instanceof Error ? err : new Error(String(err));
        error.code = classifyNativeError(error);
        reject(error);
      }
      function finishOk(value) {
        if (settled) {
          return;
        }
        settled = true;
        clearTimer();
        resolve(value);
      }

      if (!host || typeof host.sendNativeMessage !== "function") {
        finishError(new Error("native messaging unavailable"));
        return;
      }
      if (timeoutMs > 0) {
        timer = setTimeout(function () {
          if (settled) {
            return;
          }
          settled = true;
          var error = new Error("Native host did not respond in time");
          error.code = "timeout";
          reject(error);
        }, timeoutMs);
      }

      try {
        if (promiseStyle) {
          var maybePromise = host.sendNativeMessage(NATIVE_HOST, message);
          Promise.resolve(maybePromise).then(function (response) {
            if (response === undefined || response === null) {
              finishError(new Error("no_response"));
            } else {
              finishOk(response);
            }
          }, finishError);
        } else {
          host.sendNativeMessage(NATIVE_HOST, message, function (response) {
            var lastError = api.runtime.lastError;
            if (lastError) {
              finishError(new Error(lastError.message || String(lastError)));
              return;
            }
            if (response === undefined || response === null) {
              finishError(new Error("no_response"));
              return;
            }
            finishOk(response);
          });
        }
      } catch (err) {
        finishError(err);
      }
    });
  }

  /**
   * Send a Goliath bridge request ({ id, type, payload }) and resolve with the
   * reply's `data`. Rejects with an Error carrying `.code` when the host
   * cannot be reached or replies `{ ok: false, error }`.
   */
  function callHost(api, promiseStyle, type, payload, timeoutMs) {
    var message = buildMessage(type, payload);
    return sendNativeMessageWith(api, promiseStyle, message, timeoutMs).then(function (raw) {
      var response = normalizeBridgeResponse(raw, message.id);
      if (!response.ok) {
        var error = new Error(response.error || "host_error");
        error.code = classifyNativeError({ code: response.error || "host_error", message: "" });
        error.fromHost = true;
        throw error;
      }
      return response.data;
    }, function (err) {
      if (err && !err.code) {
        err.code = classifyNativeError(err);
      }
      throw err;
    });
  }

  return {
    NATIVE_HOST: NATIVE_HOST,
    APP_NAME: APP_NAME,
    VERSION: VERSION,
    STORAGE_KEYS: STORAGE_KEYS,
    DEFAULT_SETTINGS: DEFAULT_SETTINGS,
    MAX_RECENT: MAX_RECENT,
    PING_TIMEOUT_MS: PING_TIMEOUT_MS,
    DOWNLOAD_TIMEOUT_MS: DOWNLOAD_TIMEOUT_MS,
    SUGGEST_TIMEOUT_MS: SUGGEST_TIMEOUT_MS,
    UNAVAILABLE_CODES: UNAVAILABLE_CODES,
    makeId: makeId,
    buildMessage: buildMessage,
    buildDownloadMessage: buildDownloadMessage,
    buildSuggestMessage: buildSuggestMessage,
    buildPingMessage: buildPingMessage,
    normalizeBridgeResponse: normalizeBridgeResponse,
    classifyNativeError: classifyNativeError,
    nativeErrorCode: nativeErrorCode,
    isUnavailableCode: isUnavailableCode,
    describeError: describeError,
    isHttpUrl: isHttpUrl,
    buildCookieHeader: buildCookieHeader,
    normalizeSettings: normalizeSettings,
    basenameFromPath: basenameFromPath,
    formatHost: formatHost,
    formatBytes: formatBytes,
    formatDuration: formatDuration,
    formatRelativeTime: formatRelativeTime,
    truncateMiddle: truncateMiddle,
    pickApi: pickApi,
    callBrowserApi: callBrowserApi,
    storageGetWith: storageGetWith,
    storageSetWith: storageSetWith,
    withTimeout: withTimeout,
    sendNativeMessageWith: sendNativeMessageWith,
    callHost: callHost
  };
});

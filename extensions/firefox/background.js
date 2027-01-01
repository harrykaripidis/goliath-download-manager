/*
 * Goliath Download Manager — extension background (MV3 service worker in
 * Chrome, MV3 event page in Firefox).
 *
 * Loaded after common.js + detection.js in Firefox (background.scripts) and
 * imports them itself in Chrome's classic service worker.
 *
 * Responsibilities:
 *   1. Intercept browser downloads (downloads.onCreated) and hand them to
 *      Goliath's native host as a `download` request.
 *   2. Watch http(s) responses (webRequest.onHeadersReceived) and suggest
 *      downloadable files to Goliath's Link Grabber as a `suggest` request.
 *   3. Provide "Download with Goliath" context-menu items.
 *   4. Serve the popup (state, send-page, recent handoffs).
 *
 * No persistent ports and no remote code: every native request is a
 * one-shot runtime.sendNativeMessage call.
 */
(function () {
  "use strict";

  if (typeof globalThis.GoliathCommon === "undefined" || typeof globalThis.GoliathDetection === "undefined") {
    if (typeof importScripts === "function") {
      importScripts("common.js", "detection.js");
    }
  }

  var C = globalThis.GoliathCommon;
  var D = globalThis.GoliathDetection;
  if (!C || !D) {
    console.error("Goliath extension: shared scripts failed to load.");
    return;
  }

  var picked = C.pickApi();
  var api = picked.api;
  var isPromiseApi = picked.promise;
  if (!api) {
    console.error("Goliath extension: WebExtension runtime is unavailable.");
    return;
  }

  /* ------------------------------------------------------------------ */
  /* Constants & in-memory state (rebuilt from storage when the worker   */
  /* is suspended and restarted)                                         */
  /* ------------------------------------------------------------------ */

  var DOWNLOAD_DEDUPE_MS = 15 * 1000;
  var SUGGEST_DEDUPE_MS = 10 * 60 * 1000;
  var MAIN_FRAME_SUGGEST_DELAY_MS = 1500;
  var UNAVAILABLE_NOTICE_COOLDOWN_MS = 30 * 1000;
  var SUGGEST_APP_BACKOFF_MS = 60 * 1000;
  var SUGGEST_HOST_MISSING_BACKOFF_MS = 2 * 60 * 1000;

  var USER_AGENT = (typeof navigator !== "undefined" && navigator.userAgent) || "Mozilla/5.0 (compatible; GoliathExtension/1.0)";

  var settings = C.normalizeSettings(null);
  var settingsReady = null;

  /** Same URL twice within 15 s while auto-capturing browser downloads. */
  var downloadDedupe = D.createDedupeTracker(DOWNLOAD_DEDUPE_MS);
  /** URLs already handed to Goliath (download or suggestion) within the last 10 minutes. */
  var capturedDedupe = D.createDedupeTracker(SUGGEST_DEDUPE_MS);

  /** Deferred main-frame suggestions: url -> { timer } */
  var pendingPageSuggestions = new Map();
  var suggestBackoffUntil = 0;
  var lastNoticeAt = 0;
  var recentChain = Promise.resolve();

  /* ------------------------------------------------------------------ */
  /* Promise wrappers around chrome.* callbacks / browser.* promises     */
  /* ------------------------------------------------------------------ */

  function callApi(fn, thisArg, args) {
    return C.callBrowserApi(api, isPromiseApi, fn, thisArg, args);
  }

  function storageGet(keys) {
    return C.storageGetWith(api, isPromiseApi, keys);
  }

  function storageSet(items) {
    return C.storageSetWith(api, isPromiseApi, items);
  }

  /* ------------------------------------------------------------------ */
  /* Settings                                                            */
  /* ------------------------------------------------------------------ */

  function ensureSettings() {
    if (!settingsReady) {
      settingsReady = storageGet(C.STORAGE_KEYS.settings).then(function (data) {
        settings = C.normalizeSettings(data[C.STORAGE_KEYS.settings]);
      }, function (err) {
        console.warn("Goliath: could not load extension settings; using defaults.", err);
        settings = C.normalizeSettings(null);
      });
    }
    // Always hand out the live `settings` object: storage.onChanged replaces it
    // when the popup toggles capture, and handlers must see the latest values.
    return settingsReady.then(function () {
      return settings;
    });
  }

  if (api.storage && api.storage.onChanged) {
    api.storage.onChanged.addListener(function (changes, areaName) {
      if (areaName !== "local" || !changes || !changes[C.STORAGE_KEYS.settings]) {
        return;
      }
      settings = C.normalizeSettings(changes[C.STORAGE_KEYS.settings].newValue);
      if (!settings.captureLinks) {
        cancelAllPendingPageSuggestions();
      }
    });
  }

  /* ------------------------------------------------------------------ */
  /* Browser API helpers                                                 */
  /* ------------------------------------------------------------------ */

  function cookiesForUrl(url) {
    return callApi(api.cookies.getAll, api.cookies, [{ url: url }]).then(function (cookies) {
      return C.buildCookieHeader(cookies || []);
    }, function (err) {
      // Missing host permission (e.g. Firefox before the user grants access) — proceed without cookies.
      console.warn("Goliath: cookie lookup failed; continuing without cookies.", err);
      return "";
    });
  }

  function cancelBrowserDownload(id) {
    return callApi(api.downloads.cancel, api.downloads, [id]).then(function () {
      // Best-effort: remove the cancelled entry from the browser's downloads list.
      return callApi(api.downloads.erase, api.downloads, [{ id: id }]).catch(function () {});
    });
  }

  function getTabUrl(tabId) {
    if (typeof tabId !== "number" || tabId < 0) {
      return Promise.resolve("");
    }
    return callApi(api.tabs.get, api.tabs, [tabId]).then(function (tab) {
      return tab && D.isHttpUrl(tab.url) ? tab.url : "";
    }, function () {
      return "";
    });
  }

  function showNotification(title, message) {
    try {
      var options = {
        type: "basic",
        iconUrl: api.runtime.getURL("icons/icon128.png"),
        title: title,
        message: message,
        priority: 0
      };
      return callApi(api.notifications.create, api.notifications, ["goliath-notice-" + Date.now(), options]).catch(function (err) {
        console.warn("Goliath: notification failed.", err);
      });
    } catch (err) {
      console.warn("Goliath: notification failed.", err);
      return Promise.resolve();
    }
  }

  /** Throttled user-facing notification for failed explicit download handoffs. */
  function notifyHandoffFailure(code) {
    var now = Date.now();
    if (now - lastNoticeAt < UNAVAILABLE_NOTICE_COOLDOWN_MS) {
      return;
    }
    lastNoticeAt = now;
    if (code === "capture_disabled") {
      showNotification(
        "Goliath browser capture is off",
        "Turn on browser capture in Goliath settings, or switch off auto-capture in the Goliath extension."
      );
    } else if (code === "invalid_url") {
      showNotification("Goliath", "Only http:// and https:// links can be sent to Goliath.");
    } else {
      showNotification(
        "Goliath is unavailable",
        "Could not reach Goliath Download Manager. Open Goliath and check the extension setup, or disable auto-capture in the Goliath extension."
      );
    }
  }

  /* ------------------------------------------------------------------ */
  /* Recent handoffs (persisted in storage.local, last 10)               */
  /* ------------------------------------------------------------------ */

  function isValidRecent(item) {
    return Boolean(item) && typeof item === "object" && typeof item.url === "string" && typeof item.status === "string";
  }

  function getRecent() {
    return storageGet(C.STORAGE_KEYS.recent).then(function (data) {
      var list = data[C.STORAGE_KEYS.recent];
      if (!Array.isArray(list)) {
        return [];
      }
      return list.filter(isValidRecent).slice(0, C.MAX_RECENT);
    }, function () {
      return [];
    });
  }

  function addRecent(entry) {
    recentChain = recentChain.then(function () {
      return getRecent().then(function (list) {
        var next = [entry].concat(list).slice(0, C.MAX_RECENT);
        var items = {};
        items[C.STORAGE_KEYS.recent] = next;
        return storageSet(items);
      });
    }).catch(function (err) {
      console.warn("Goliath: could not persist recent handoff.", err);
    });
    return recentChain;
  }

  function recordHandoff(entry) {
    var url = typeof entry.url === "string" ? entry.url : "";
    var item = {
      id: C.makeId(),
      kind: entry.kind || "download",
      url: url.length > 2048 ? url.slice(0, 2048) : url,
      filename: entry.filename || D.guessFilename(url, null),
      host: C.formatHost(url),
      status: entry.status || "sent",
      detail: entry.detail || "",
      error: entry.error || null,
      durationMs: Math.max(0, Math.round(Number(entry.durationMs) || 0)),
      source: entry.source || "",
      createdAt: Date.now()
    };
    return addRecent(item);
  }

  /* ------------------------------------------------------------------ */
  /* Native handoffs                                                     */
  /* ------------------------------------------------------------------ */

  /**
   * Send a `download` request to Goliath and record the outcome.
   * Resolves (never rejects) with { ok, status, detail, error?, data?, durationMs }.
   */
  function handOffDownload(options) {
    var started = Date.now();
    var url = options.url;
    // A filename is optional: when omitted, Goliath's probe picks the name
    // from Content-Disposition, then the URL path, then the MIME type.
    var filename = typeof options.filename === "string" ? D.cleanFilename(options.filename) : "";
    var displayName = D.cleanFilename(options.displayFilename) || filename || D.guessFilename(url, null);
    var pageUrl = D.isHttpUrl(options.pageUrl) ? options.pageUrl : "";
    var referrer = D.isHttpUrl(options.referrer) ? options.referrer : pageUrl;
    var cookiesPromise = options.cookies !== undefined ? Promise.resolve(options.cookies) : cookiesForUrl(url);

    return cookiesPromise.then(function (cookies) {
      var payload = {
        url: url,
        userAgent: USER_AGENT
      };
      if (filename) {
        payload.filename = filename;
      }
      if (referrer) {
        payload.referrer = referrer;
      }
      if (pageUrl) {
        payload.pageUrl = pageUrl;
      }
      if (cookies) {
        payload.cookies = cookies;
      }
      if (options.mimeType) {
        payload.mimeType = options.mimeType;
      }
      if (typeof options.size === "number" && options.size > 0) {
        payload.size = options.size;
      }
      return C.callHost(api, isPromiseApi, "download", payload, C.DOWNLOAD_TIMEOUT_MS);
    }).then(function (data) {
      suggestBackoffUntil = 0;
      var duplicate = Boolean(data && data.duplicate);
      var download = data && data.download;
      var status = duplicate ? "duplicate" : "sent";
      var detail = duplicate ? "Already in Goliath" : (download && download.status ? "Status: " + download.status : "Sent to Goliath");
      var durationMs = Date.now() - started;
      return recordHandoff({
        kind: options.kind || "download",
        url: url,
        filename: (download && download.filename) || displayName,
        status: status,
        detail: detail,
        error: null,
        durationMs: durationMs,
        source: options.source || "browser"
      }).then(function () {
        return { ok: true, status: status, detail: detail, data: data, durationMs: durationMs };
      });
    }).catch(function (err) {
      var code = C.nativeErrorCode(err);
      var durationMs = Date.now() - started;
      var detail = C.describeError(code);
      if (options.notify !== false) {
        notifyHandoffFailure(code);
      }
      return recordHandoff({
        kind: options.kind || "download",
        url: url,
        filename: displayName,
        status: "failed",
        detail: detail,
        error: code,
        durationMs: durationMs,
        source: options.source || "browser"
      }).then(function () {
        return { ok: false, status: "failed", error: code, detail: detail, durationMs: durationMs };
      });
    }).catch(function (err) {
      console.error("Goliath: handoff failed unexpectedly.", err);
      return { ok: false, status: "failed", error: "unknown", detail: C.describeError("unknown"), durationMs: Date.now() - started };
    });
  }

  /* ------------------------------------------------------------------ */
  /* 1. Browser download interception                                    */
  /* ------------------------------------------------------------------ */

  function handleBrowserDownload(item) {
    if (!item || typeof item.id !== "number" || typeof item.url !== "string") {
      return Promise.resolve();
    }
    // Already finished before we saw it — never touch completed downloads.
    if (item.state === "complete") {
      return Promise.resolve();
    }
    return ensureSettings().then(function (current) {
      if (!current.autoCapture) {
        return undefined;
      }
      if (!D.isHttpUrl(item.url)) {
        return undefined;
      }
      var url = D.isHttpUrl(item.finalUrl) ? item.finalUrl : item.url;
      // Dedupe the same URL within 15 s (e.g. double-clicked links or duplicate events).
      if (downloadDedupe.check(item.url)) {
        return undefined;
      }
      // If a deferred main-frame suggestion is waiting for this URL, the download wins.
      cancelPendingPageSuggestion(item.url);
      cancelPendingPageSuggestion(url);
      capturedDedupe.record(url);
      capturedDedupe.record(item.url);

      var pageUrl = D.isHttpUrl(item.referrer) ? item.referrer : "";
      // Only trust the browser's name when it isn't derived from the final URL
      // or a temporary placeholder. Redirect chains (e.g. GitHub release assets)
      // can temporarily name the download after a UUID; omitting it lets Goliath
      // resolve the real filename from Content-Disposition.
      var filename = D.trustedBrowserFilename(item.filename, url);
      var displayFilename = filename || (D.isHttpUrl(item.url) ? D.guessFilename(item.url, null) : D.guessFilename(url, null));
      var mimeType = typeof item.mime === "string" ? item.mime : "";
      var size = typeof item.totalBytes === "number" && item.totalBytes > 0 ? item.totalBytes : 0;

      return cancelBrowserDownload(item.id).then(function () {
        return handOffDownload({
          url: url,
          filename: filename,
          displayFilename: displayFilename,
          referrer: pageUrl,
          pageUrl: pageUrl,
          mimeType: mimeType,
          size: size,
          kind: "download",
          source: "browser",
          notify: true
        });
      }, function (err) {
        // Cancelling failed (download already finished or vanished): leave it to the browser.
        console.warn("Goliath: browser download could not be cancelled; skipping handoff.", err);
      });
    }).catch(function (err) {
      console.error("Goliath: download interception failed.", err);
    });
  }

  if (api.downloads && api.downloads.onCreated) {
    api.downloads.onCreated.addListener(function (item) {
      handleBrowserDownload(item);
    });
  }

  /* ------------------------------------------------------------------ */
  /* 2. Request link capture (webRequest.onHeadersReceived, read-only)   */
  /* ------------------------------------------------------------------ */

  function cancelPendingPageSuggestion(url) {
    var pending = pendingPageSuggestions.get(url);
    if (pending) {
      clearTimeout(pending.timer);
      pendingPageSuggestions.delete(url);
    }
  }

  function cancelAllPendingPageSuggestions() {
    pendingPageSuggestions.forEach(function (pending) {
      clearTimeout(pending.timer);
    });
    pendingPageSuggestions.clear();
  }

  function resolvePageUrl(snapshot) {
    if (snapshot.type === "main_frame") {
      return Promise.resolve(snapshot.url);
    }
    if (D.isHttpUrl(snapshot.documentUrl)) {
      return Promise.resolve(snapshot.documentUrl);
    }
    if (D.isHttpUrl(snapshot.originUrl)) {
      return Promise.resolve(snapshot.originUrl);
    }
    return getTabUrl(snapshot.tabId).then(function (tabUrl) {
      if (tabUrl) {
        return tabUrl;
      }
      return D.isHttpUrl(snapshot.initiator) ? snapshot.initiator : "";
    });
  }

  function sendSuggestion(snapshot, verdict) {
    return ensureSettings().then(function (current) {
      if (!current.captureLinks) {
        return undefined;
      }
      if (Date.now() < suggestBackoffUntil) {
        return undefined;
      }
      var url = snapshot.url;
      // Already suggested or captured within the last 10 minutes.
      if (capturedDedupe.check(url)) {
        return undefined;
      }
      var started = Date.now();
      return Promise.all([resolvePageUrl(snapshot), cookiesForUrl(url)]).then(function (results) {
        var pageUrl = results[0] || "";
        var cookies = results[1] || "";
        var payload = {
          url: url,
          filename: verdict.filename,
          mimeType: verdict.mimeType || "",
          pageUrl: pageUrl,
          referrer: pageUrl,
          userAgent: USER_AGENT
        };
        if (cookies) {
          payload.cookies = cookies;
        }
        if (verdict.size !== null && verdict.size !== undefined) {
          payload.size = verdict.size;
        }
        return C.callHost(api, isPromiseApi, "suggest", payload, C.SUGGEST_TIMEOUT_MS).then(function (data) {
          suggestBackoffUntil = 0;
          var duplicate = Boolean(data && data.duplicate);
          var link = data && data.link;
          var detail = duplicate ? "Already in Link Grabber" : "Added to Link Grabber";
          return recordHandoff({
            kind: "suggest",
            url: url,
            filename: (link && link.filename) || verdict.filename,
            status: duplicate ? "duplicate" : "inbox",
            detail: detail,
            error: null,
            durationMs: Date.now() - started,
            source: "requests"
          });
        }, function (err) {
          var code = C.nativeErrorCode(err);
          if (code === "not_installed") {
            suggestBackoffUntil = Date.now() + SUGGEST_HOST_MISSING_BACKOFF_MS;
          } else if (code !== "invalid_url") {
            suggestBackoffUntil = Date.now() + SUGGEST_APP_BACKOFF_MS;
          }
          // Background sniffing never raises notifications. When Goliath is unreachable,
          // stay quiet and retry after the backoff instead of flooding the recent list.
          if (!C.isUnavailableCode(code)) {
            return recordHandoff({
              kind: "suggest",
              url: url,
              filename: verdict.filename,
              status: "failed",
              detail: C.describeError(code),
              error: code,
              durationMs: Date.now() - started,
              source: "requests"
            });
          }
          return undefined;
        });
      });
    }).catch(function (err) {
      console.warn("Goliath: response suggestion failed.", err);
    });
  }

  function processCandidateResponse(snapshot) {
    return ensureSettings().then(function (current) {
      if (!current.captureLinks) {
        return undefined;
      }
      var url = snapshot.url;
      if (!D.isHttpUrl(url)) {
        return undefined;
      }
      var verdict = D.detectDownloadableResponse({
        url: url,
        statusCode: snapshot.statusCode,
        method: snapshot.method,
        type: snapshot.type,
        responseHeaders: snapshot.responseHeaders
      });
      if (!verdict.downloadable) {
        return undefined;
      }
      if (capturedDedupe.has(url) || pendingPageSuggestions.has(url)) {
        return undefined;
      }
      if (snapshot.type === "main_frame" && current.autoCapture) {
        // A main-frame navigation may turn into a real browser download a moment later
        // (handled by downloads.onCreated). Defer the suggestion briefly; if a download
        // handoff happens in the meantime it cancels this timer, avoiding a duplicate
        // Link Grabber entry for a file Goliath is already downloading.
        var timer = setTimeout(function () {
          pendingPageSuggestions.delete(url);
          sendSuggestion(snapshot, verdict);
        }, MAIN_FRAME_SUGGEST_DELAY_MS);
        pendingPageSuggestions.set(url, { timer: timer });
        return undefined;
      }
      return sendSuggestion(snapshot, verdict);
    }).catch(function (err) {
      console.warn("Goliath: response capture failed.", err);
    });
  }

  function onHeadersReceived(details) {
    if (!details || typeof details.url !== "string") {
      return;
    }
    // webRequest details are only valid during the callback: copy what we need.
    var snapshot = {
      url: details.url,
      statusCode: details.statusCode,
      method: details.method,
      type: details.type,
      responseHeaders: details.responseHeaders || [],
      initiator: typeof details.initiator === "string" ? details.initiator : "",
      originUrl: typeof details.originUrl === "string" ? details.originUrl : "",
      documentUrl: typeof details.documentUrl === "string" ? details.documentUrl : "",
      tabId: details.tabId
    };
    processCandidateResponse(snapshot);
  }

  if (api.webRequest && api.webRequest.onHeadersReceived) {
    api.webRequest.onHeadersReceived.addListener(
      onHeadersReceived,
      {
        urls: ["http://*/*", "https://*/*"],
        types: ["main_frame", "object", "xmlhttprequest"]
      },
      ["responseHeaders"]
    );
  }

  /* ------------------------------------------------------------------ */
  /* 3. Context menus                                                    */
  /* ------------------------------------------------------------------ */

  var MENU_ITEMS = [
    { id: "goliath-download-link", title: "Download with Goliath", contexts: ["link"] },
    { id: "goliath-download-image", title: "Download image with Goliath", contexts: ["image"] },
    { id: "goliath-download-media", title: "Download media with Goliath", contexts: ["video", "audio"] },
    { id: "goliath-download-page", title: "Send page link to Goliath", contexts: ["page"] }
  ];

  var menusApi = api.menus || api.contextMenus || null;
  var menusReady = null;

  function createMenuItem(def) {
    return new Promise(function (resolve) {
      try {
        if (isPromiseApi) {
          // Firefox: menus.create returns the new item's id synchronously (or a promise in newer builds).
          Promise.resolve(menusApi.create(def)).then(function () {
            resolve();
          }, function (err) {
            console.warn("Goliath: could not create context menu item " + def.id, err);
            resolve();
          });
        } else {
          menusApi.create(def, function () {
            var lastError = api.runtime.lastError;
            if (lastError) {
              console.warn("Goliath: could not create context menu item " + def.id + ": " + lastError.message);
            }
            resolve();
          });
        }
      } catch (err) {
        console.warn("Goliath: could not create context menu item " + def.id, err);
        resolve();
      }
    });
  }

  function initMenus() {
    if (!menusApi) {
      return Promise.resolve();
    }
    if (menusReady) {
      return menusReady;
    }
    menusReady = callApi(menusApi.removeAll, menusApi, []).catch(function () {}).then(function () {
      return MENU_ITEMS.reduce(function (chain, def) {
        return chain.then(function () {
          return createMenuItem(def);
        });
      }, Promise.resolve());
    }).catch(function (err) {
      console.warn("Goliath: context menu setup failed.", err);
      menusReady = null;
    });
    return menusReady;
  }

  if (menusApi) {
    api.runtime.onInstalled.addListener(function () {
      initMenus();
    });
    if (api.runtime.onStartup) {
      api.runtime.onStartup.addListener(function () {
        initMenus();
      });
    }
    initMenus();

    menusApi.onClicked.addListener(function (info) {
      var url = "";
      switch (info.menuItemId) {
        case "goliath-download-link":
          url = info.linkUrl || "";
          break;
        case "goliath-download-image":
        case "goliath-download-media":
          url = info.srcUrl || "";
          break;
        case "goliath-download-page":
          url = info.pageUrl || "";
          break;
        default:
          return;
      }
      if (!D.isHttpUrl(url)) {
        return;
      }
      var pageUrl = D.isHttpUrl(info.pageUrl) ? info.pageUrl : "";
      cancelPendingPageSuggestion(url);
      capturedDedupe.record(url);
      handOffDownload({
        url: url,
        filename: D.guessFilename(url, null),
        referrer: pageUrl,
        pageUrl: pageUrl,
        kind: "context",
        source: "context-menu",
        notify: true
      });
    });
  }

  /* ------------------------------------------------------------------ */
  /* 4. Popup messaging                                                  */
  /* ------------------------------------------------------------------ */

  function handleUiMessage(message) {
    switch (message.type) {
      case "goliath:get-state":
        return Promise.all([ensureSettings(), getRecent()]).then(function (results) {
          return { ok: true, data: { settings: results[0], recent: results[1], version: C.VERSION } };
        });
      case "goliath:send-page":
        return sendPageFromPopup(message);
      case "goliath:clear-recent":
        return clearRecent();
      case "goliath:native-ok":
        // The popup just reached the native host: resume request capture immediately.
        suggestBackoffUntil = 0;
        return Promise.resolve({ ok: true, data: null });
      default:
        return Promise.resolve({ ok: false, error: "unknown_message" });
    }
  }

  function sendPageFromPopup(message) {
    var url = message.url;
    if (!D.isHttpUrl(url)) {
      return Promise.resolve({ ok: false, status: "failed", error: "invalid_url", detail: C.describeError("invalid_url") });
    }
    cancelPendingPageSuggestion(url);
    capturedDedupe.record(url);
    return handOffDownload({
      url: url,
      filename: D.guessFilename(url, null),
      referrer: "",
      pageUrl: url,
      kind: "page",
      source: "extension",
      notify: false
    });
  }

  function clearRecent() {
    recentChain = recentChain.then(function () {
      var items = {};
      items[C.STORAGE_KEYS.recent] = [];
      return storageSet(items);
    }).catch(function (err) {
      console.warn("Goliath: could not clear recent handoffs.", err);
    });
    return recentChain.then(function () {
      return { ok: true, data: null };
    });
  }

  api.runtime.onMessage.addListener(function (message, sender, sendResponse) {
    if (!message || typeof message.type !== "string" || message.type.indexOf("goliath:") !== 0) {
      return undefined;
    }
    var result = handleUiMessage(message);
    if (isPromiseApi) {
      // Firefox: returning a Promise from onMessage sends its resolution as the reply.
      return result;
    }
    // Chrome: keep the message channel open and reply from the callback.
    result.then(function (response) {
      sendResponse(response);
    }, function (err) {
      sendResponse({ ok: false, error: "background_error", detail: String((err && err.message) || err) });
    });
    return true;
  });

  /* ------------------------------------------------------------------ */
  /* Startup: warm the settings cache (no native traffic on startup)     */
  /* ------------------------------------------------------------------ */

  ensureSettings();
})();

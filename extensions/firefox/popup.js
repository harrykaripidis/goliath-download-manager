/*
 * Goliath Download Manager — extension popup logic.
 * Uses GoliathCommon (common.js) for native messaging, storage and formatting.
 * Works with Chrome's callback APIs and Firefox's promise APIs.
 */
(function () {
  "use strict";

  var C = globalThis.GoliathCommon;
  function byId(id) {
    return document.getElementById(id);
  }
  if (!C) {
    return;
  }
  var picked = C.pickApi();
  var api = picked.api;
  var isPromise = picked.promise;
  var isFirefox = picked.isFirefox;

  /** Origin patterns matching manifest host_permissions for the current browser. */
  var HOST_ORIGINS = isFirefox ? ["<all_urls>"] : ["http://*/*", "https://*/*"];

  /** Static, trusted icon markup (never contains user or remote data). */
  var ICONS = {
    download: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v12"/><path d="m7 11 5 5 5-5"/><path d="M5 21h14"/></svg>',
    suggest: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.07 0l3-3a5 5 0 0 0-7.07-7.07l-1.5 1.5"/><path d="M14 11a5 5 0 0 0-7.07 0l-3 3a5 5 0 0 0 7.07 7.07l1.5-1.5"/></svg>',
    context: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 4l6 15 2.3-6.2L19.5 11 5 4z"/></svg>',
    page: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5z"/><path d="M14 3v5h5"/></svg>'
  };

  var STATUS_LABELS = {
    sent: "Sent",
    inbox: "Inbox",
    duplicate: "Duplicate",
    failed: "Failed"
  };

  var els = {
    versionChip: byId("versionChip"),
    statusCard: byId("statusCard"),
    statusTitle: byId("statusTitle"),
    statusDetail: byId("statusDetail"),
    statusExtra: byId("statusExtra"),
    refreshBtn: byId("refreshBtn"),
    savedFlash: byId("savedFlash"),
    autoCaptureToggle: byId("autoCaptureToggle"),
    captureLinksToggle: byId("captureLinksToggle"),
    accessCard: byId("accessCard"),
    accessDetail: byId("accessDetail"),
    grantBtn: byId("grantBtn"),
    pageHost: byId("pageHost"),
    pageUrl: byId("pageUrl"),
    sendPageBtn: byId("sendPageBtn"),
    sendPageLabel: byId("sendPageLabel"),
    sendFeedback: byId("sendFeedback"),
    recentList: byId("recentList"),
    recentEmpty: byId("recentEmpty"),
    clearRecentBtn: byId("clearRecentBtn"),
    recentTemplate: byId("recentItemTemplate")
  };

  var state = {
    settings: C.normalizeSettings(null),
    recent: [],
    tab: null,
    connection: "checking",
    connectionData: null,
    connectionError: null,
    checking: false,
    checkToken: 0,
    sending: false,
    hasHostAccess: true,
    loaded: false
  };

  /* ------------------------------------------------------------------ */
  /* Messaging & storage helpers                                         */
  /* ------------------------------------------------------------------ */

  function sendRuntimeMessage(message) {
    return new Promise(function (resolve) {
      try {
        if (isPromise) {
          Promise.resolve(api.runtime.sendMessage(message)).then(function (response) {
            resolve(response || { ok: false, error: "no_response" });
          }, function (err) {
            resolve({ ok: false, error: "background_error", detail: String((err && err.message) || err) });
          });
          return;
        }
        api.runtime.sendMessage(message, function (response) {
          var lastError = api.runtime.lastError;
          if (lastError) {
            resolve({ ok: false, error: "background_error", detail: lastError.message || String(lastError) });
            return;
          }
          resolve(response || { ok: false, error: "no_response" });
        });
      } catch (err) {
        resolve({ ok: false, error: "background_error", detail: String((err && err.message) || err) });
      }
    });
  }

  function normalizeRecent(list) {
    if (!Array.isArray(list)) {
      return [];
    }
    return list.filter(function (entry) {
      return entry && typeof entry === "object" && typeof entry.url === "string" && typeof entry.status === "string";
    }).slice(0, C.MAX_RECENT);
  }

  function loadActiveTab() {
    if (!api.tabs || typeof api.tabs.query !== "function") {
      return Promise.resolve(null);
    }
    return C.callBrowserApi(api, isPromise, api.tabs.query, api.tabs, [{ active: true, currentWindow: true }]).then(function (tabs) {
      return Array.isArray(tabs) && tabs.length > 0 ? tabs[0] : null;
    }, function () {
      return null;
    });
  }

  function refreshRecent() {
    return C.storageGetWith(api, isPromise, [C.STORAGE_KEYS.recent]).then(function (data) {
      state.recent = normalizeRecent(data[C.STORAGE_KEYS.recent]);
      renderRecent();
    }, function () {
      /* ignore */
    });
  }

  function checkHostAccess() {
    if (!api.permissions || typeof api.permissions.contains !== "function") {
      return Promise.resolve(true);
    }
    return C.callBrowserApi(api, isPromise, api.permissions.contains, api.permissions, [{ origins: HOST_ORIGINS }]).then(function (granted) {
      return Boolean(granted);
    }, function () {
      // If the check itself fails, offer the grant button on Firefox (opt-in hosts) only.
      return !isFirefox;
    });
  }

  /* ------------------------------------------------------------------ */
  /* Rendering                                                           */
  /* ------------------------------------------------------------------ */

  function makeEl(tag, className, text) {
    var node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text !== undefined) {
      node.textContent = text;
    }
    return node;
  }

  function makeActionButton(label, onClick) {
    var button = makeEl("button", "btn btn-small btn-secondary", label);
    button.type = "button";
    button.addEventListener("click", onClick);
    return button;
  }

  function connectionView() {
    if (state.connection === "checking") {
      return {
        state: "checking",
        title: "Checking connection…",
        detail: "Looking for the Goliath desktop app."
      };
    }
    if (state.connection === "connected") {
      var data = state.connectionData || {};
      var suffix = typeof data.version === "string" && data.version ? " " + data.version : "";
      if (data.captureEnabled === false) {
        return {
          state: "warning",
          title: "Connected to Goliath" + suffix,
          detail: "Browser capture is turned off in the app. Turn it on in Goliath → Settings to receive downloads and links."
        };
      }
      return {
        state: "connected",
        title: "Connected to Goliath" + suffix,
        detail: "Ready to receive downloads and links from this browser."
      };
    }
    switch (state.connectionError || "unknown") {
      case "not_installed":
        return {
          state: "error",
          title: "Goliath native host not installed",
          detail: "Finish browser setup in the Goliath desktop app to connect this extension."
        };
      case "app_unavailable":
        return {
          state: "error",
          title: "Goliath is unavailable",
          detail: "The helper is installed, but Goliath isn't running or couldn't be launched."
        };
      case "timeout":
        return {
          state: "error",
          title: "Goliath didn't respond",
          detail: "Launching Goliath can take a few seconds. Press check to try again."
        };
      default:
        return {
          state: "error",
          title: "Couldn't reach Goliath",
          detail: C.describeError(state.connectionError || "unknown")
        };
    }
  }

  function buildStatusExtra(view) {
    var extra = els.statusExtra;
    extra.textContent = "";
    extra.hidden = true;

    if (state.connection === "connected") {
      var data = state.connectionData || {};
      var row = makeEl("div", "meta-row");
      if (data.captureEnabled === false) {
        row.appendChild(makeEl("span", "meta-pill", "App capture off")).dataset.tone = "warn";
        extra.appendChild(row);
        extra.appendChild(makeEl("p", null, "Downloads and links from this browser will be rejected until browser capture is enabled in Goliath."));
      } else {
        row.appendChild(makeEl("span", "meta-pill", "App capture on")).dataset.tone = "ok";
        if (data.autoStart === false) {
          row.appendChild(makeEl("span", "meta-pill", "Auto-start off")).dataset.tone = "warn";
        } else if (data.autoStart === true) {
          row.appendChild(makeEl("span", "meta-pill", "Auto-start on"));
        }
        extra.appendChild(row);
      }
      extra.hidden = false;
      return;
    }

    if (state.connection !== "disconnected") {
      return;
    }

    var code = state.connectionError || "unknown";
    if (code === "not_installed") {
      var steps = makeEl("ol", "steps");
      steps.appendChild(makeEl("li", null, "Open Goliath Download Manager on this PC."));
      steps.appendChild(makeEl("li", null, "Go to Extensions and click Install browser integration."));
      steps.appendChild(makeEl("li", null, "Return here and press the check button above."));
      extra.appendChild(steps);
      extra.appendChild(makeEl("p", "extra-note", "Already installed? Reload this extension from your browser's extensions page, then check again."));
    } else {
      var message = code === "app_unavailable"
        ? "Open the Goliath desktop app and check again. The button below also asks the helper to launch it."
        : code === "timeout"
          ? "The helper may still be starting Goliath. Wait a moment and try again."
          : C.describeError(code);
      extra.appendChild(makeEl("p", null, message));
      var actions = makeEl("div", "extra-actions");
      actions.appendChild(makeActionButton(code === "app_unavailable" || code === "timeout" ? "Launch Goliath" : "Try again", function () {
        checkConnection();
      }));
      extra.appendChild(actions);
    }
    extra.hidden = false;
  }

  function renderConnection() {
    var view = connectionView();
    els.statusCard.dataset.state = view.state;
    els.statusTitle.textContent = view.title;
    els.statusDetail.textContent = view.detail;
    els.refreshBtn.disabled = state.checking;
    els.refreshBtn.classList.toggle("spinning", state.checking);
    buildStatusExtra(view);
  }

  function renderToggles() {
    els.autoCaptureToggle.setAttribute("aria-checked", state.settings.autoCapture ? "true" : "false");
    els.captureLinksToggle.setAttribute("aria-checked", state.settings.captureLinks ? "true" : "false");
  }

  function renderPage() {
    var tab = state.tab;
    var url = tab && typeof tab.url === "string" ? tab.url : "";
    var sendable = C.isHttpUrl(url);
    if (sendable) {
      els.pageHost.textContent = C.formatHost(url);
      els.pageUrl.textContent = url;
      els.pageUrl.title = url;
    } else if (url) {
      els.pageHost.textContent = "Not a web page";
      els.pageUrl.textContent = "Only http:// and https:// pages can be sent to Goliath.";
      els.pageUrl.title = url;
    } else {
      els.pageHost.textContent = "No active page";
      els.pageUrl.textContent = "Switch to a website tab to send it to Goliath.";
      els.pageUrl.title = "";
    }
    els.sendPageBtn.disabled = !sendable || state.sending;
    els.sendPageLabel.textContent = state.sending ? "Sending…" : "Send this page to Goliath";
  }

  function renderAccess() {
    els.accessCard.hidden = state.hasHostAccess;
  }

  function setFeedback(tone, text) {
    if (!text) {
      els.sendFeedback.hidden = true;
      els.sendFeedback.textContent = "";
      els.sendFeedback.removeAttribute("data-tone");
      return;
    }
    els.sendFeedback.hidden = false;
    els.sendFeedback.dataset.tone = tone;
    els.sendFeedback.textContent = text;
  }

  function renderRecent() {
    var list = state.recent;
    els.recentList.textContent = "";
    els.recentEmpty.hidden = list.length > 0;
    els.clearRecentBtn.hidden = list.length === 0;
    if (!els.recentTemplate) {
      return;
    }
    list.forEach(function (entry) {
      var fragment = els.recentTemplate.content.cloneNode(true);
      var kind = entry.kind === "suggest" || entry.kind === "context" || entry.kind === "page" ? entry.kind : "download";
      var glyph = fragment.querySelector(".recent-glyph");
      glyph.classList.add("kind-" + kind);
      glyph.innerHTML = ICONS[kind] || ICONS.download;

      var name = entry.filename || entry.host || entry.url || "Handoff";
      var nameEl = fragment.querySelector(".recent-name");
      nameEl.textContent = name;
      nameEl.title = entry.url || name;

      var status = STATUS_LABELS[entry.status] ? entry.status : "failed";
      var pill = fragment.querySelector(".pill");
      pill.dataset.status = status;
      pill.textContent = STATUS_LABELS[status];
      pill.title = entry.detail || STATUS_LABELS[status];

      var metaParts = [];
      if (entry.host) {
        metaParts.push(entry.host);
      }
      var relative = C.formatRelativeTime(entry.createdAt, Date.now());
      if (relative) {
        metaParts.push(relative);
      }
      if (typeof entry.durationMs === "number" && isFinite(entry.durationMs)) {
        metaParts.push(C.formatDuration(entry.durationMs));
      }
      var metaEl = fragment.querySelector(".recent-meta");
      metaEl.textContent = metaParts.join(" · ");
      metaEl.title = entry.url || "";

      var note = fragment.querySelector(".recent-note");
      if ((status === "failed" || status === "duplicate") && entry.detail) {
        note.hidden = false;
        note.dataset.tone = status === "failed" ? "error" : "muted";
        note.textContent = entry.detail;
      }
      els.recentList.appendChild(fragment);
    });
  }

  /* ------------------------------------------------------------------ */
  /* Actions                                                             */
  /* ------------------------------------------------------------------ */

  function checkConnection() {
    if (state.checking) {
      return;
    }
    state.checking = true;
    state.connection = "checking";
    state.connectionError = null;
    renderConnection();
    var token = ++state.checkToken;
    C.callHost(api, isPromise, "ping", {}, C.PING_TIMEOUT_MS).then(function (data) {
      if (token !== state.checkToken) {
        return;
      }
      state.checking = false;
      state.connection = "connected";
      state.connectionData = data && typeof data === "object" ? data : {};
      state.connectionError = null;
      renderConnection();
      // The host is reachable: let the background resume request capture right away.
      sendRuntimeMessage({ type: "goliath:native-ok" });
    }, function (err) {
      if (token !== state.checkToken) {
        return;
      }
      state.checking = false;
      state.connection = "disconnected";
      state.connectionData = null;
      state.connectionError = C.nativeErrorCode(err);
      renderConnection();
    });
  }

  var savedFlashTimer = null;
  function flashSaved() {
    els.savedFlash.classList.add("show");
    if (savedFlashTimer) {
      clearTimeout(savedFlashTimer);
    }
    savedFlashTimer = setTimeout(function () {
      els.savedFlash.classList.remove("show");
    }, 1400);
  }

  function updateSetting(key, value) {
    var next = C.normalizeSettings(Object.assign({}, state.settings, { [key]: value }));
    state.settings = next;
    renderToggles();
    var items = {};
    items[C.STORAGE_KEYS.settings] = next;
    C.storageSetWith(api, isPromise, items).then(function () {
      flashSaved();
    }, function (err) {
      console.warn("Goliath popup: could not save settings.", err);
    });
  }

  function onSendPage() {
    if (state.sending) {
      return;
    }
    state.sending = true;
    setFeedback("", "");
    renderPage();
    loadActiveTab().then(function (tab) {
      state.tab = tab;
      var url = tab && typeof tab.url === "string" ? tab.url : "";
      if (!C.isHttpUrl(url)) {
        state.sending = false;
        renderPage();
        setFeedback("error", "Only http:// and https:// pages can be sent to Goliath.");
        return undefined;
      }
      return sendRuntimeMessage({
        type: "goliath:send-page",
        url: url,
        title: tab && typeof tab.title === "string" ? tab.title : ""
      }).then(function (response) {
        state.sending = false;
        renderPage();
        if (response && response.ok) {
          if (response.status === "duplicate") {
            setFeedback("info", "This page is already in Goliath.");
          } else {
            setFeedback("success", "Sent to Goliath.");
          }
        } else {
          var code = (response && response.error) || "unknown";
          setFeedback("error", C.describeError(code));
          if (C.isUnavailableCode(code) || code === "capture_disabled") {
            state.checking = false;
            state.connection = "disconnected";
            state.connectionData = null;
            state.connectionError = code;
            renderConnection();
          }
        }
        return refreshRecent();
      });
    }).catch(function (err) {
      state.sending = false;
      renderPage();
      setFeedback("error", "Couldn't send this page: " + String((err && err.message) || "unknown error"));
    });
  }

  function onClearRecent() {
    sendRuntimeMessage({ type: "goliath:clear-recent" }).then(function () {
      return refreshRecent();
    });
  }

  function onGrantAccess() {
    if (!api.permissions || typeof api.permissions.request !== "function") {
      state.hasHostAccess = true;
      renderAccess();
      return;
    }
    els.grantBtn.disabled = true;
    // Called synchronously from the click handler so Firefox treats it as a user gesture.
    C.callBrowserApi(api, isPromise, api.permissions.request, api.permissions, [{ origins: HOST_ORIGINS }]).then(function (granted) {
      els.grantBtn.disabled = false;
      state.hasHostAccess = Boolean(granted);
      if (!granted) {
        els.accessDetail.textContent = "Access wasn't granted. Without site access, Goliath can't see downloads or read cookies for links — you can also allow it from the browser's extensions menu.";
      }
      renderAccess();
    }, function (err) {
      els.grantBtn.disabled = false;
      els.accessDetail.textContent = "Couldn't request site access: " + String((err && err.message) || "unknown error");
    });
  }

  /* ------------------------------------------------------------------ */
  /* Wiring & init                                                       */
  /* ------------------------------------------------------------------ */

  function bindEvents() {
    els.refreshBtn.addEventListener("click", function () {
      checkConnection();
    });
    els.autoCaptureToggle.addEventListener("click", function () {
      updateSetting("autoCapture", !state.settings.autoCapture);
    });
    els.captureLinksToggle.addEventListener("click", function () {
      updateSetting("captureLinks", !state.settings.captureLinks);
    });
    els.sendPageBtn.addEventListener("click", onSendPage);
    els.clearRecentBtn.addEventListener("click", onClearRecent);
    els.grantBtn.addEventListener("click", onGrantAccess);

    if (api.storage && api.storage.onChanged) {
      api.storage.onChanged.addListener(function (changes, areaName) {
        if (areaName !== "local" || !changes) {
          return;
        }
        if (changes[C.STORAGE_KEYS.settings]) {
          state.settings = C.normalizeSettings(changes[C.STORAGE_KEYS.settings].newValue);
          renderToggles();
        }
        if (changes[C.STORAGE_KEYS.recent]) {
          state.recent = normalizeRecent(changes[C.STORAGE_KEYS.recent].newValue);
          renderRecent();
        }
      });
    }
  }

  function init() {
    if (!api) {
      document.body.textContent = "Goliath extension could not start: the WebExtension runtime is unavailable.";
      return;
    }
    els.versionChip.textContent = "v" + C.VERSION;
    bindEvents();
    renderConnection();
    renderToggles();
    renderPage();
    renderRecent();
    renderAccess();

    Promise.all([
      C.storageGetWith(api, isPromise, [C.STORAGE_KEYS.settings, C.STORAGE_KEYS.recent]).catch(function () {
        return {};
      }),
      loadActiveTab(),
      checkHostAccess()
    ]).then(function (results) {
      var data = results[0] || {};
      state.settings = C.normalizeSettings(data[C.STORAGE_KEYS.settings]);
      state.recent = normalizeRecent(data[C.STORAGE_KEYS.recent]);
      state.tab = results[1] || null;
      state.hasHostAccess = results[2];
      state.loaded = true;
      renderToggles();
      renderPage();
      renderRecent();
      renderAccess();
    }).catch(function (err) {
      console.warn("Goliath popup: failed to load state.", err);
    }).then(function () {
      checkConnection();
    });
  }

  init();
})();

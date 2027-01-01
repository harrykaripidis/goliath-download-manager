import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AnimatePresence, MotionConfig, motion } from "motion/react";
import { CircleAlert, RefreshCw, Trash2 } from "lucide-react";
import { I18nProvider, translate, useI18n } from "./i18n";
import { api, isTauri } from "./lib/api";
import { copyToClipboard } from "./lib/clipboard";
import { localizeError } from "./lib/errors";
import { formatBandwidth } from "./lib/format";
import type {
  AddDownloadsRequest,
  AppInfo,
  AppView,
  BrowserId,
  Category,
  ConfirmDownloadRequest,
  CopyKind,
  DownloadCommand,
  DownloadItem,
  GrabbedLink,
  IntegrationStatus,
  Language,
  PendingConfirmation,
  Settings,
  SettingsPatch,
  Theme,
  UnlistenFn,
} from "./lib/types";
import { BrandMark } from "./components/Brand";
import { AddDownloadModal } from "./components/AddDownloadModal";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { DetailPanel } from "./components/DetailPanel";
import { DownloadConfirmModal } from "./components/DownloadConfirmModal";
import { Sidebar } from "./components/Sidebar";
import { ConnectionsDock } from "./components/ConnectionsDock";
import { Titlebar } from "./components/Titlebar";
import { ToastProvider, useToast } from "./components/Toast";
import { AboutView, type UpdateUiState } from "./views/AboutView";
import { DownloadsView } from "./views/DownloadsView";
import { ExtensionsView } from "./views/ExtensionsView";
import { LinkGrabberView } from "./views/LinkGrabberView";
import { SettingsView } from "./views/SettingsView";

const INITIAL_UPDATE_STATE: UpdateUiState = {
  checking: false,
  check: null,
  available: null,
  checkError: null,
  downloading: false,
  progress: null,
  downloaded: null,
  downloadError: null,
  applying: false,
  applyError: null,
};

const THEME_META_COLORS: Record<Theme, string> = { dark: "#070a12", light: "#f1f4fa" };
const MINIMALISTIC_META_COLORS: Record<Theme, string> = { dark: "#151515", light: "#f4f4f1" };

function themeMetaColor(theme: Theme, minimalistic: boolean): string {
  const palette = minimalistic ? MINIMALISTIC_META_COLORS : THEME_META_COLORS;
  return palette[theme] ?? palette.dark;
}

function applySettingsToDocument(s: Settings): void {
  const root = document.documentElement;
  root.dataset.theme = s.theme;
  root.dataset.style = s.minimalistic ? "minimalistic" : "default";
  root.dataset.accent = s.accentColor;
  root.lang = s.language;
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) meta.setAttribute("content", themeMetaColor(s.theme, s.minimalistic));
}

function Splash({ message }: { message: string }) {
  return (
    <div className="splash">
      <div className="splash-glow" aria-hidden="true" />
      <div className="splash-mark">
        <span className="splash-ring" aria-hidden="true" />
        <BrandMark size={86} className="splash-logo" />
      </div>
      <div className="splash-word">Goliath</div>
      <p className="splash-text">{message}</p>
      <div className="splash-bar" aria-hidden="true">
        <span />
      </div>
    </div>
  );
}

function AppShell({ lang, setLang }: { lang: Language; setLang: (lang: Language) => void }) {
  const { t } = useI18n();
  const toast = useToast();

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [appInfo, setAppInfo] = useState<AppInfo | null>(null);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [downloads, setDownloads] = useState<DownloadItem[]>([]);
  const [grabbed, setGrabbed] = useState<GrabbedLink[]>([]);
  const [integration, setIntegration] = useState<IntegrationStatus | null>(null);
  const [view, setView] = useState<AppView>({ kind: "downloads", filter: "all" });
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [removeTarget, setRemoveTarget] = useState<DownloadItem | null>(null);
  const [removeDeleteFile, setRemoveDeleteFile] = useState(false);
  const [removeBusy, setRemoveBusy] = useState(false);
  const [addNonce, setAddNonce] = useState(0);
  const [update, setUpdate] = useState<UpdateUiState>(INITIAL_UPDATE_STATE);
  const [pendingConfirmations, setPendingConfirmations] = useState<PendingConfirmation[]>([]);
  const [downloadDirFreeSpace, setDownloadDirFreeSpace] = useState<number | null>(null);

  const searchRef = useRef<HTMLInputElement>(null);
  const mainScrollRef = useRef<HTMLDivElement>(null);

  // Refs mirroring the latest state for stable callbacks and event handlers.
  const tRef = useRef(t);
  tRef.current = t;
  const langRef = useRef(lang);
  langRef.current = lang;
  const toastRef = useRef(toast);
  toastRef.current = toast;
  const settingsRef = useRef<Settings | null>(settings);
  settingsRef.current = settings;
  const viewRef = useRef(view);
  viewRef.current = view;
  const selectedRef = useRef(selectedId);
  selectedRef.current = selectedId;
  const addOpenRef = useRef(addOpen);
  addOpenRef.current = addOpen;
  const updateRef = useRef(update);
  updateRef.current = update;

  const announcedUpdateRef = useRef<string | null>(null);
  const autoCheckedRef = useRef(false);

  const openAdd = useCallback(() => {
    setAddNonce((n) => n + 1);
    setAddOpen(true);
  }, []);
  const openAddRef = useRef(openAdd);
  openAddRef.current = openAdd;

  // ── Update flow ──────────────────────────────────────────────────────────
  const checkForUpdate = useCallback(async (manual: boolean) => {
    setUpdate((u) => ({ ...u, checking: true, checkError: null }));
    try {
      const res = await api.checkForUpdate();
      setUpdate((u) => ({
        ...u,
        checking: false,
        check: res,
        available: res.available && res.update ? res.update : null,
      }));
      if (res.available && res.update && announcedUpdateRef.current !== res.update.version) {
        announcedUpdateRef.current = res.update.version;
        if (manual) {
          toastRef.current.info(translate(langRef.current, "toast.updateAvailable", { version: res.update.version }));
        }
      }
    } catch (err) {
      const message = localizeError(err, tRef.current);
      setUpdate((u) => ({ ...u, checking: false, checkError: message }));
      if (manual) toastRef.current.error(message);
    }
  }, []);

  const downloadUpdate = useCallback(async () => {
    const total = updateRef.current.available?.size ?? 0;
    setUpdate((u) => ({
      ...u,
      downloading: true,
      downloadError: null,
      progress: { downloaded: 0, total, speedBps: 0 },
    }));
    try {
      const res = await api.downloadUpdate();
      setUpdate((u) => ({ ...u, downloading: false, downloaded: res, progress: null }));
      toastRef.current.success(tRef.current("toast.updateDownloaded"));
    } catch (err) {
      const message = localizeError(err, tRef.current);
      setUpdate((u) => ({ ...u, downloading: false, downloadError: message }));
      toastRef.current.error(message);
    }
  }, []);

  const applyUpdate = useCallback(async () => {
    setUpdate((u) => ({ ...u, applying: true, applyError: null }));
    try {
      await api.applyUpdate();
      if (isTauri) {
        // The app exits shortly; reset the spinner if it somehow stays alive.
        window.setTimeout(() => setUpdate((u) => ({ ...u, applying: false })), 10_000);
      } else {
        setUpdate((u) => ({ ...u, applying: false }));
        toastRef.current.info(tRef.current("about.installAppliedMock"));
      }
    } catch (err) {
      const message = localizeError(err, tRef.current);
      setUpdate((u) => ({ ...u, applying: false, applyError: message }));
      toastRef.current.error(message);
    }
  }, []);

  // ── Settings ─────────────────────────────────────────────────────────────
  const saveSettings = useCallback(
    async (patch: SettingsPatch): Promise<void> => {
      const previous = settingsRef.current;
      if (!previous) return;
      const optimistic: Settings = {
        ...previous,
        ...patch,
        categoryFolders: patch.categoryFolders
          ? { ...previous.categoryFolders, ...patch.categoryFolders }
          : previous.categoryFolders,
        customRules: patch.customRules ? patch.customRules : previous.customRules,
        rememberedFolders: patch.rememberedFolders
          ? { ...patch.rememberedFolders }
          : previous.rememberedFolders,
      };
      settingsRef.current = optimistic;
      setSettings(optimistic);
      if (patch.language) setLang(patch.language);
      try {
        const updated = await api.updateSettings(patch);
        settingsRef.current = updated;
        setSettings(updated);
        if (updated.language !== langRef.current) setLang(updated.language);
      } catch (err) {
        settingsRef.current = previous;
        setSettings(previous);
        if (previous.language !== langRef.current) setLang(previous.language);
        toastRef.current.error(
          tRef.current("toast.actionFailed", { detail: localizeError(err, tRef.current) }),
        );
        throw err;
      }
    },
    [setLang],
  );

  const handleLanguage = useCallback(
    (language: Language) => {
      void saveSettings({ language }).catch(() => {});
    },
    [saveSettings],
  );

  const handleToggleTheme = useCallback(() => {
    const current = settingsRef.current?.theme ?? "dark";
    void saveSettings({ theme: current === "dark" ? "light" : "dark" }).catch(() => {});
  }, [saveSettings]);

  const handlePickFolder = useCallback(async () => {
    try {
      const dir = await api.pickFolder(settingsRef.current?.downloadDir);
      if (dir) await saveSettings({ downloadDir: dir });
    } catch (err) {
      toastRef.current.error(
        tRef.current("toast.actionFailed", { detail: localizeError(err, tRef.current) }),
      );
    }
  }, [saveSettings]);

  // ── Download commands ────────────────────────────────────────────────────
  const replaceItem = useCallback((item: DownloadItem) => {
    setDownloads((prev) => prev.map((d) => (d.id === item.id ? item : d)));
  }, []);

  const reportError = useCallback((err: unknown) => {
    toastRef.current.error(
      tRef.current("toast.actionFailed", { detail: localizeError(err, tRef.current) }),
    );
  }, []);

  const handleDownloadCommand = useCallback(
    async (cmd: DownloadCommand, item: DownloadItem) => {
      const tt = tRef.current;
      try {
        switch (cmd) {
          case "pause":
            replaceItem(await api.pauseDownload(item.id));
            break;
          case "resume":
            replaceItem(await api.resumeDownload(item.id));
            break;
          case "retry":
            replaceItem(await api.retryDownload(item.id));
            break;
          case "cancel":
            replaceItem(await api.cancelDownload(item.id));
            break;
          case "start":
            replaceItem(await api.startDownload(item.id));
            break;
          case "remove": {
            // Ask for confirmation from the list/row action too, with the
            // "also delete file from disk" tick box for completed downloads.
            setRemoveDeleteFile(false);
            setRemoveTarget(item);
            break;
          }
          case "openFile":
            await api.openPath(item.savePath);
            toastRef.current.success(tt("toast.openedFile"));
            break;
          case "reveal":
            await api.revealPath(item.savePath);
            toastRef.current.success(tt("toast.revealed"));
            break;
        }
      } catch (err) {
        reportError(err);
      }
    },
    [replaceItem, reportError],
  );

  const handleSetCategory = useCallback(
    async (item: DownloadItem, category: Category) => {
      const tt = tRef.current;
      try {
        const updated = await api.setDownloadCategory(item.id, category);
        replaceItem(updated);
        toastRef.current.success(tt("detail.categoryChanged", { category: tt(`categories.${category}`) }));
      } catch (err) {
        reportError(err);
        throw err;
      }
    },
    [replaceItem, reportError],
  );

  const handleSetSpeedLimit = useCallback(
    async (item: DownloadItem, speedLimitKbps: number) => {
      const tt = tRef.current;
      try {
        const updated = await api.setDownloadSpeedLimit(item.id, speedLimitKbps);
        replaceItem(updated);
        if (speedLimitKbps > 0) {
          toastRef.current.success(
            tt("detail.speedLimitChanged", { speed: formatBandwidth(speedLimitKbps) }),
          );
        } else {
          toastRef.current.info(tt("detail.speedLimitCleared"));
        }
      } catch (err) {
        reportError(err);
        throw err;
      }
    },
    [replaceItem, reportError],
  );

  const handleRemoveDownload = useCallback(
    async (item: DownloadItem, deleteFile: boolean) => {
      try {
        await api.removeDownload(item.id, deleteFile);
        setDownloads((prev) => prev.filter((d) => d.id !== item.id));
        if (selectedRef.current === item.id) setSelectedId(null);
        toastRef.current.info(tRef.current("detail.removed", { filename: item.filename }));
      } catch (err) {
        reportError(err);
        throw err;
      }
    },
    [reportError],
  );

  const handleConfirmRowRemove = useCallback(async () => {
    const target = removeTarget;
    if (!target) return;
    setRemoveBusy(true);
    try {
      await handleRemoveDownload(target, target.status === "completed" ? removeDeleteFile : true);
      setRemoveTarget(null);
    } catch {
      setRemoveTarget(null);
    } finally {
      setRemoveBusy(false);
    }
  }, [removeTarget, removeDeleteFile, handleRemoveDownload]);

  const handlePauseAll = useCallback(async () => {
    try {
      await api.pauseAll();
      toastRef.current.success(tRef.current("toast.pausedAll"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleResumeAll = useCallback(async () => {
    try {
      await api.resumeAll();
      toastRef.current.success(tRef.current("toast.resumedAll"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleClearCompleted = useCallback(async () => {
    try {
      await api.clearCompleted();
      toastRef.current.success(tRef.current("toast.clearedCompleted"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  // ── Download confirmation flow (browser captures) ─────────────────────────
  const handlePrepareConfirmation = useCallback(
    (id: string) => api.prepareDownloadConfirmation(id),
    [],
  );

  const handleConfirmPending = useCallback(async (request: ConfirmDownloadRequest) => {
    // Errors propagate to the dialog so it can show them inline and stay open.
    const item = await api.confirmPendingDownload(request);
    setPendingConfirmations((prev) => prev.filter((p) => p.id !== request.id));
    setDownloads((prev) => {
      const exists = prev.some((d) => d.id === item.id);
      const next = exists ? prev.map((d) => (d.id === item.id ? item : d)) : [item, ...prev];
      return next.sort((a, b) => b.createdAt - a.createdAt);
    });
    const tt = tRef.current;
    if (request.start) {
      toastRef.current.success(tt("confirmDownload.addedStarted", { filename: item.filename }));
      setView((v) => (v.kind === "downloads" ? v : { kind: "downloads", filter: "all" }));
      setSelectedId(item.id);
    } else {
      toastRef.current.info(tt("confirmDownload.addedPaused", { filename: item.filename }));
    }
    return item;
  }, []);

  const handleCancelPending = useCallback(
    async (id: string) => {
      try {
        await api.cancelPendingDownload(id);
      } catch (err) {
        reportError(err);
      }
      setPendingConfirmations((prev) => prev.filter((p) => p.id !== id));
    },
    [reportError],
  );

  const handleGetCategorySaveDir = useCallback((category: Category) => api.getCategorySaveDir(category), []);
  const handleGetFreeSpace = useCallback((path: string) => api.getFreeSpace(path), []);
  const handlePickConfirmFolder = useCallback((defaultPath?: string) => api.pickFolder(defaultPath), []);

  // ── Add downloads ────────────────────────────────────────────────────────
  const handleAddDownloads = useCallback(async (request: AddDownloadsRequest) => {
    const created = await api.addDownloads(request);
    if (created.length > 0) {
      setDownloads((prev) => {
        const map = new Map(prev.map((d) => [d.id, d] as const));
        for (const item of created) map.set(item.id, item);
        return Array.from(map.values()).sort((a, b) => b.createdAt - a.createdAt);
      });
    }
    return created;
  }, []);

  const handleDownloadsCreated = useCallback((items: DownloadItem[]) => {
    setAddOpen(false);
    if (items.length > 0) {
      setView((v) => (v.kind === "downloads" ? v : { kind: "downloads", filter: "all" }));
      setSelectedId(items[0].id);
      toastRef.current.success(tRef.current("toast.added", { count: items.length }));
    }
  }, []);

  // ── Link Grabber ─────────────────────────────────────────────────────────
  const handleGrabClipboard = useCallback(async () => {
    const tt = tRef.current;
    try {
      const added = await api.grabClipboardNow();
      if (added.length > 0) {
        setGrabbed((prev) => {
          const map = new Map(prev.map((g) => [g.id, g] as const));
          for (const link of added) map.set(link.id, link);
          return Array.from(map.values()).sort((a, b) => b.createdAt - a.createdAt);
        });
        toastRef.current.success(tt("toast.grabbed", { count: added.length }));
      } else if (!settingsRef.current?.clipboardAutoDownload) {
        toastRef.current.info(tt("toast.grabbedNone"));
      }
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleDownloadGrabbed = useCallback(
    async (link: GrabbedLink, category: Category | null) => {
      const tt = tRef.current;
      try {
        const item = await api.downloadGrabbedLink(link.id, category);
        setGrabbed((prev) => prev.filter((g) => g.id !== link.id));
        setDownloads((prev) => {
          const exists = prev.some((d) => d.id === item.id);
          const next = exists ? prev.map((d) => (d.id === item.id ? item : d)) : [item, ...prev];
          return next.sort((a, b) => b.createdAt - a.createdAt);
        });
        toastRef.current.success(tt("toast.linkQueued", { name: item.filename }));
        setView({ kind: "downloads", filter: "all" });
        setSelectedId(item.id);
      } catch (err) {
        reportError(err);
      }
    },
    [reportError],
  );

  const handleDismissGrabbed = useCallback(
    async (id: string) => {
      try {
        await api.dismissGrabbedLink(id);
        setGrabbed((prev) => prev.filter((g) => g.id !== id));
        toastRef.current.info(tRef.current("toast.dismissed"));
      } catch (err) {
        reportError(err);
      }
    },
    [reportError],
  );

  const handleClearGrabbed = useCallback(async () => {
    try {
      await api.clearGrabbedLinks();
      setGrabbed([]);
      toastRef.current.info(tRef.current("toast.clearedLinks"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  // ── Extensions ───────────────────────────────────────────────────────────
  const handleRefreshIntegration = useCallback(async () => {
    try {
      setIntegration(await api.getIntegrationStatus());
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleInstallIntegration = useCallback(async () => {
    try {
      const status = await api.installExtensionIntegration();
      setIntegration(status);
      toastRef.current.success(tRef.current("toast.integrationInstalled"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleUninstallIntegration = useCallback(async () => {
    try {
      const status = await api.uninstallExtensionIntegration();
      setIntegration(status);
      toastRef.current.success(tRef.current("toast.integrationUninstalled"));
    } catch (err) {
      reportError(err);
    }
  }, [reportError]);

  const handleOpenExtensionsPage = useCallback(
    async (browser: BrowserId) => {
      try {
        await api.openBrowserExtensionsPage(browser);
        toastRef.current.success(
          tRef.current("toast.browserOpened", {
            browser: browser === "chrome" ? "Google Chrome" : "Mozilla Firefox",
          }),
        );
      } catch (err) {
        reportError(err);
      }
    },
    [reportError],
  );

  // ── OS helpers ───────────────────────────────────────────────────────────
  const handleOpenPath = useCallback(
    async (path: string) => {
      try {
        await api.openPath(path);
        toastRef.current.success(tRef.current("toast.openedFolder"));
      } catch (err) {
        reportError(err);
      }
    },
    [reportError],
  );

  const handleOpenUrl = useCallback(
    async (url: string) => {
      try {
        await api.openUrl(url);
      } catch (err) {
        reportError(err);
      }
    },
    [reportError],
  );

  const handleCopy = useCallback(async (text: string, kind: CopyKind = "text") => {
    const ok = await copyToClipboard(text);
    if (!ok) {
      toastRef.current.error(tRef.current("toast.copyFailed"));
      return;
    }
    const key = kind === "url" ? "toast.copiedUrl" : kind === "path" ? "toast.copiedPath" : "toast.copied";
    toastRef.current.success(tRef.current(key));
  }, []);

  // ── Lifecycle effects ────────────────────────────────────────────────────
  useEffect(() => {
    let cancelled = false;
    const unlisteners: UnlistenFn[] = [];

    (async () => {
      try {
        const [info, loadedSettings, loadedDownloads, loadedGrabbed, loadedIntegration] = await Promise.all([
          api.getAppInfo(),
          api.getSettings(),
          api.listDownloads(),
          api.listGrabbedLinks(),
          api.getIntegrationStatus().catch(() => null),
        ]);
        if (cancelled) return;
        setAppInfo(info);
        settingsRef.current = loadedSettings;
        setSettings(loadedSettings);
        setLang(loadedSettings.language);
        applySettingsToDocument(loadedSettings);
        setDownloads(loadedDownloads);
        setGrabbed(loadedGrabbed);
        setIntegration(loadedIntegration);
        setLoading(false);

        const subs = await Promise.all([
          api.onDownloadsUpdated((items) => setDownloads(items)),
          api.onGrabberUpdated((links) => setGrabbed(links)),
          api.onUpdateProgress((progress) => setUpdate((u) => ({ ...u, progress }))),
          api.onUpdateAvailable((info) => {
            setUpdate((u) => ({ ...u, available: info }));
            if (announcedUpdateRef.current !== info.version) {
              announcedUpdateRef.current = info.version;
              toastRef.current.info(
                translate(langRef.current, "toast.updateAvailable", { version: info.version }),
              );
            }
          }),
          api.onNewDownload(() => openAddRef.current()),
          api.onConfirmRequested((pending) => {
            setPendingConfirmations((prev) => {
              if (prev.some((p) => p.id === pending.id)) return prev;
              return [...prev, pending].sort((a, b) => a.createdAt - b.createdAt);
            });
          }),
          api.onSettingsUpdated((updated) => {
            settingsRef.current = updated;
            setSettings(updated);
            if (updated.language !== langRef.current) setLang(updated.language);
          }),
        ]);
        if (cancelled) {
          subs.forEach((u) => u());
          return;
        }
        unlisteners.push(...subs);

        // Catch pending browser captures that arrived before the UI was ready.
        const pendingList = await api.listPendingConfirmations().catch(() => []);
        if (!cancelled && pendingList.length > 0) {
          setPendingConfirmations((prev) => {
            const seen = new Set(prev.map((p) => p.id));
            const merged = [...prev, ...pendingList.filter((p) => !seen.has(p.id))];
            return merged.sort((a, b) => a.createdAt - b.createdAt);
          });
        }
      } catch (err) {
        console.error("[goliath] initial load failed", err);
        if (!cancelled) {
          setLoadError(true);
          setLoading(false);
        }
      }
    })();

    return () => {
      cancelled = true;
      unlisteners.forEach((u) => u());
    };
  }, [setLang]);

  // Apply theme, style, accent color + language to <html>.
  useEffect(() => {
    if (!settings) return;
    const root = document.documentElement;
    root.dataset.theme = settings.theme;
    root.dataset.style = settings.minimalistic ? "minimalistic" : "default";
    root.dataset.accent = settings.accentColor;
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", themeMetaColor(settings.theme, settings.minimalistic));
  }, [settings?.theme, settings?.minimalistic, settings?.accentColor, settings]);

  useEffect(() => {
    document.documentElement.lang = lang;
  }, [lang]);

  // Background update check shortly after startup.
  const autoCheckEnabled = settings?.autoCheckUpdates ?? false;
  useEffect(() => {
    if (loading || !settings) return;
    if (!autoCheckEnabled) {
      autoCheckedRef.current = false;
      return;
    }
    if (autoCheckedRef.current) return;
    autoCheckedRef.current = true;
    let fired = false;
    const timer = window.setTimeout(() => {
      fired = true;
      void checkForUpdate(false);
    }, 1500);
    return () => {
      window.clearTimeout(timer);
      // Allow a remount (e.g. React StrictMode in dev) to schedule the check again.
      if (!fired) autoCheckedRef.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loading, autoCheckEnabled, checkForUpdate]);

  // Free space on the configured download drive, shown in the bottom status dock.
  const downloadDir = settings?.downloadDir ?? "";
  useEffect(() => {
    if (loading || !downloadDir) return;
    let cancelled = false;
    api
      .getFreeSpace(downloadDir)
      .then((bytes) => {
        if (!cancelled) setDownloadDirFreeSpace(bytes);
      })
      .catch(() => {
        if (!cancelled) setDownloadDirFreeSpace(null);
      });
    return () => {
      cancelled = true;
    };
  }, [loading, downloadDir]);

  // Close the detail panel when its download disappears.
  useEffect(() => {
    if (selectedId && !downloads.some((d) => d.id === selectedId)) setSelectedId(null);
  }, [downloads, selectedId]);

  // Reset scroll when switching views.
  const viewKeyScroll = view.kind === "downloads" ? `downloads:${view.filter}` : view.kind;
  useEffect(() => {
    mainScrollRef.current?.scrollTo({ top: 0 });
  }, [viewKeyScroll]);

  // Global keyboard shortcuts: Ctrl/Cmd+N, Ctrl/Cmd+F, Esc.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      const key = e.key.toLowerCase();
      if (mod && !e.altKey && !e.shiftKey && key === "n") {
        e.preventDefault();
        if (!addOpenRef.current) openAddRef.current();
        return;
      }
      if (mod && !e.altKey && !e.shiftKey && key === "f") {
        e.preventDefault();
        if (addOpenRef.current) return;
        if (viewRef.current.kind === "downloads") {
          searchRef.current?.focus();
          searchRef.current?.select();
        } else {
          setView({ kind: "downloads", filter: "all" });
          window.setTimeout(() => {
            searchRef.current?.focus();
            searchRef.current?.select();
          }, 160);
        }
        return;
      }
      if (e.key === "Escape") {
        if (addOpenRef.current) return;
        if (selectedRef.current && viewRef.current.kind === "downloads") {
          setSelectedId(null);
          (document.activeElement as HTMLElement | null)?.blur?.();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Escape while a native select/dropdown or detail panel is open already handled above.

  const handleNavigate = useCallback((next: AppView) => {
    setView(next);
  }, []);

  const totalSpeed = useMemo(
    () => downloads.reduce((sum, d) => sum + (d.status === "downloading" ? d.speedBps : 0), 0),
    [downloads],
  );

  const selectedItem = useMemo(
    () => (view.kind === "downloads" && selectedId ? (downloads.find((d) => d.id === selectedId) ?? null) : null),
    [view.kind, selectedId, downloads],
  );

  const hasUpdate = Boolean(update.available);
  const currentPending = pendingConfirmations.length > 0 ? pendingConfirmations[0] : null;

  if (loading) return <Splash message={t("app.loading")} />;

  if (loadError || !settings) {
    return (
      <div className="splash">
        <div className="splash-glow" aria-hidden="true" />
        <div className="splash-error-icon" aria-hidden="true">
          <CircleAlert size={34} />
        </div>
        <h1 className="splash-error-title">{t("app.loadErrorTitle")}</h1>
        <p className="splash-text">{t("app.loadErrorBody")}</p>
        <button type="button" className="btn btn-primary" onClick={() => window.location.reload()}>
          <RefreshCw size={16} aria-hidden="true" />
          {t("app.reload")}
        </button>
      </div>
    );
  }

  const theme = settings.theme;

  return (
    <div className="app">
      <Titlebar
        totalSpeed={totalSpeed}
        language={lang}
        theme={theme}
        onLanguage={handleLanguage}
        onToggleTheme={handleToggleTheme}
      />

      <div className="app-body">
        <Sidebar
          view={view}
          downloads={downloads}
          grabbedCount={grabbed.length}
          hasUpdate={hasUpdate}
          version={appInfo?.version ?? null}
          onNavigate={handleNavigate}
          onNewDownload={openAdd}
        />

        <main className="main">
          <div className="main-workspace">
          <div className="main-content" ref={mainScrollRef}>
            <motion.div
              key={view.kind}
              className="view-stage"
              initial={{ opacity: 0, y: 10 }}
              animate={{ opacity: 1, y: 0 }}
              transition={{ duration: 0.24, ease: [0.22, 1, 0.36, 1] }}
            >
              {view.kind === "downloads" ? (
                <DownloadsView
                  filter={view.filter}
                  downloads={downloads}
                  selectedId={selectedId}
                  searchRef={searchRef}
                  onSelect={setSelectedId}
                  onCommand={(cmd, item) => void handleDownloadCommand(cmd, item)}
                  onNewDownload={openAdd}
                  onPauseAll={() => void handlePauseAll()}
                  onResumeAll={() => void handleResumeAll()}
                  onClearCompleted={handleClearCompleted}
                  onNavigate={handleNavigate}
                />
              ) : null}

              {view.kind === "grabber" ? (
                <LinkGrabberView
                  links={grabbed}
                  settings={settings}
                  onReadClipboard={handleGrabClipboard}
                  onDownload={handleDownloadGrabbed}
                  onDismiss={handleDismissGrabbed}
                  onClearAll={handleClearGrabbed}
                  onGoToSettings={() => handleNavigate({ kind: "settings" })}
                />
              ) : null}

              {view.kind === "extensions" ? (
                <ExtensionsView
                  status={integration}
                  appInfo={appInfo}
                  onInstall={handleInstallIntegration}
                  onUninstall={handleUninstallIntegration}
                  onRefresh={handleRefreshIntegration}
                  onOpenPage={handleOpenExtensionsPage}
                  onOpenPath={handleOpenPath}
                  onCopy={(text, kind) => void handleCopy(text, kind)}
                />
              ) : null}

              {view.kind === "settings" ? (
                <SettingsView
                  settings={settings}
                  appInfo={appInfo}
                  onSave={saveSettings}
                  onPickFolder={handlePickFolder}
                />
              ) : null}

              {view.kind === "about" ? (
                <AboutView
                  appInfo={appInfo}
                  autoCheckUpdates={settings.autoCheckUpdates}
                  isMock={!isTauri}
                  update={update}
                  onAutoCheckChange={(value) => {
                    void saveSettings({ autoCheckUpdates: value }).catch(() => {});
                  }}
                  onCheck={() => void checkForUpdate(true)}
                  onDownload={() => void downloadUpdate()}
                  onApply={applyUpdate}
                  onOpenUrl={(url) => void handleOpenUrl(url)}
                  onOpenPath={(path) => void handleOpenPath(path)}
                  onCopy={(text, kind) => void handleCopy(text, kind)}
                />
              ) : null}
            </motion.div>
          </div>

          <AnimatePresence>
            {selectedItem ? (
              <DetailPanel
                key="detail"
                item={selectedItem}
                onClose={() => setSelectedId(null)}
                onCommand={(cmd, item) => void handleDownloadCommand(cmd, item)}
                onSetCategory={handleSetCategory}
                onSetSpeedLimit={handleSetSpeedLimit}
                onRemove={handleRemoveDownload}
                onCopy={(text, kind) => void handleCopy(text, kind)}
              />
            ) : null}
          </AnimatePresence>
          </div>
          <ConnectionsDock
            downloads={downloads}
            selectedItem={selectedItem}
            globalLimitKbps={settings.globalSpeedLimitKbps}
            freeSpaceBytes={downloadDirFreeSpace}
          />
        </main>
      </div>

      <AnimatePresence>
        {addOpen ? (
          <AddDownloadModal
            key={addNonce}
            onClose={() => setAddOpen(false)}
            addDownloads={handleAddDownloads}
            onCreated={handleDownloadsCreated}
          />
        ) : null}
      </AnimatePresence>

      <AnimatePresence>
        {removeTarget ? (
          <ConfirmDialog
            key="remove-confirm"
            title={t("detail.removeTitle")}
            body={
              removeTarget.status === "completed"
                ? t("detail.removeBodyCompleted", { filename: removeTarget.filename })
                : t("detail.removeBody", { filename: removeTarget.filename })
            }
            confirmLabel={t("detail.removeConfirm")}
            cancelLabel={t("common.cancel")}
            tone="danger"
            icon={Trash2}
            busy={removeBusy}
            onCancel={() => {
              if (!removeBusy) {
                setRemoveTarget(null);
                setRemoveDeleteFile(false);
              }
            }}
            onConfirm={() => void handleConfirmRowRemove()}
          >
            {removeTarget.status === "completed" ? (
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={removeDeleteFile}
                  onChange={(e) => setRemoveDeleteFile(e.target.checked)}
                />
                <span>{t("detail.deleteFile")}</span>
              </label>
            ) : (
              <>
                <label className="check-row">
                  <input type="checkbox" checked disabled readOnly />
                  <span>{t("detail.deleteFile")}</span>
                </label>
                <p className="confirm-hint">{t("detail.deleteFileDisabledHint")}</p>
              </>
            )}
          </ConfirmDialog>
        ) : null}
      </AnimatePresence>

      <AnimatePresence>
        {currentPending ? (
          <DownloadConfirmModal
            key={currentPending.id}
            pending={currentPending}
            prepare={handlePrepareConfirmation}
            confirm={handleConfirmPending}
            cancel={handleCancelPending}
            getCategorySaveDir={handleGetCategorySaveDir}
            getFreeSpace={handleGetFreeSpace}
            pickFolder={handlePickConfirmFolder}
            onCopy={handleCopy}
          />
        ) : null}
      </AnimatePresence>
    </div>
  );
}

export default function App() {
  const [lang, setLang] = useState<Language>("en");
  return (
    <MotionConfig reducedMotion="user">
      <I18nProvider language={lang}>
        <ToastProvider>
          <AppShell lang={lang} setLang={setLang} />
        </ToastProvider>
      </I18nProvider>
    </MotionConfig>
  );
}

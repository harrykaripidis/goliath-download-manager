import { useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Check,
  Copy,
  Download,
  ExternalLink,
  Flame,
  FolderOpen,
  Info,
  LoaderCircle,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { useI18n } from "../i18n";
import { breakablePath } from "../lib/format";
import type { AppInfo, BrowserId, BrowserIntegration, CopyKind, IntegrationStatus } from "../lib/types";
import { BrandMark } from "../components/Brand";
import { ConfirmDialog } from "../components/ConfirmDialog";

export interface ExtensionsViewProps {
  status: IntegrationStatus | null;
  appInfo: AppInfo | null;
  onInstall: () => Promise<void>;
  onUninstall: () => Promise<void>;
  onRefresh: () => Promise<void>;
  onOpenPage: (browser: BrowserId) => Promise<void>;
  onOpenPath: (path: string) => Promise<void>;
  onCopy: (text: string, kind?: CopyKind) => void;
}

function BrowserGlyph({ browser }: { browser: BrowserId }) {
  if (browser === "chrome") {
    return (
      <span className="browser-glyph browser-glyph-chrome" aria-hidden="true">
        <span className="chrome-core" />
      </span>
    );
  }
  return (
    <span className="browser-glyph browser-glyph-firefox" aria-hidden="true">
      <Flame size={21} strokeWidth={2.2} />
    </span>
  );
}

function StatusPill({ ok, children }: { ok: boolean; children: ReactNode }) {
  return (
    <span className={`pill ${ok ? "is-ok" : "is-warn"}`}>
      {ok ? <Check size={12} aria-hidden="true" /> : <X size={12} aria-hidden="true" />}
      {children}
    </span>
  );
}

function BrowserCard({
  browser,
  info,
  installed,
  onOpenPage,
  onOpenFolder,
  onCopy,
}: {
  browser: BrowserId;
  info: BrowserIntegration;
  installed: boolean;
  onOpenPage: (browser: BrowserId) => Promise<void>;
  onOpenFolder: (path: string) => Promise<void>;
  onCopy: (text: string, kind?: CopyKind) => void;
}) {
  const { t } = useI18n();
  const [opening, setOpening] = useState(false);

  const isChrome = browser === "chrome";
  const steps = isChrome
    ? [t("extensions.chrome.step1"), t("extensions.chrome.step2"), t("extensions.chrome.step3"), t("extensions.chrome.step4")]
    : [t("extensions.firefox.step1"), t("extensions.firefox.step2"), t("extensions.firefox.step3"), t("extensions.firefox.step4")];

  return (
    <article className="card browser-card">
      <header className="browser-head">
        <div className="browser-id">
          <BrowserGlyph browser={browser} />
          <div className="browser-name-wrap">
            <h3 className="browser-name">{t(isChrome ? "extensions.chromeName" : "extensions.firefoxName")}</h3>
            <span className="eyebrow">Manifest V3</span>
          </div>
        </div>
        <span className={`pill ${info.browserFound ? "is-ok" : "is-warn"}`}>
          {info.browserFound ? <Check size={12} aria-hidden="true" /> : <X size={12} aria-hidden="true" />}
          {info.browserFound ? t("extensions.browser.installed") : t("extensions.browser.notDetected")}
        </span>
      </header>

      <div className="pill-row">
        <StatusPill ok={info.extensionInstalled}>
          {info.extensionInstalled ? t("extensions.browser.extensionReady") : t("extensions.browser.extensionMissing")}
        </StatusPill>
        <StatusPill ok={info.nativeManifestRegistered}>
          {info.nativeManifestRegistered
            ? t("extensions.browser.manifestRegistered")
            : t("extensions.browser.manifestMissing")}
        </StatusPill>
      </div>

      {!installed ? (
        <div className="inline-note is-warn">
          <Info size={15} aria-hidden="true" />
          <span>{t("extensions.requiresInstall")}</span>
        </div>
      ) : null}

      <div className="path-field">
        <span className="path-label">{t("extensions.extensionId")}</span>
        <div className="path-box">
          <span className="path-text is-mono">{info.pinnedId}</span>
          <button
            type="button"
            className="path-copy"
            aria-label={t("detail.copyPath")}
            title={t("detail.copyPath")}
            onClick={() => onCopy(info.pinnedId, "path")}
          >
            <Copy size={14} />
          </button>
        </div>
      </div>

      <div className="path-field">
        <span className="path-label">{t("extensions.extensionFolder")}</span>
        <div className="path-box">
          <span className="path-text" title={info.extensionPath}>
            {breakablePath(info.extensionPath)}
          </span>
          <button
            type="button"
            className="path-copy"
            aria-label={t("extensions.copyPath")}
            title={t("extensions.copyPath")}
            onClick={() => onCopy(info.extensionPath, "path")}
          >
            <Copy size={14} />
          </button>
        </div>
      </div>

      <div className="browser-actions">
        <button
          type="button"
          className="btn btn-primary btn-sm"
          disabled={!info.browserFound || opening}
          title={!info.browserFound ? t("extensions.browser.notDetected") : t("extensions.openPage")}
          onClick={() => {
            setOpening(true);
            void onOpenPage(browser).finally(() => setOpening(false));
          }}
        >
          {opening ? (
            <LoaderCircle size={15} className="spin" aria-hidden="true" />
          ) : (
            <ExternalLink size={15} aria-hidden="true" />
          )}
          {t("extensions.openPage")}
        </button>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={!info.extensionInstalled}
          title={!info.extensionInstalled ? t("extensions.requiresInstall") : t("extensions.openFolder")}
          onClick={() => void onOpenFolder(info.extensionPath)}
        >
          <FolderOpen size={15} aria-hidden="true" />
          {t("extensions.openFolder")}
        </button>
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          onClick={() => onCopy(info.extensionPath, "path")}
        >
          <Copy size={15} aria-hidden="true" />
          {t("extensions.copyPath")}
        </button>
      </div>

      <div className="browser-guide">
        <h4 className="guide-title">{t(isChrome ? "extensions.chrome.stepsTitle" : "extensions.firefox.stepsTitle")}</h4>
        <ol className="guide-steps">
          {steps.map((step, index) => (
            <li key={index} className="guide-step">
              <span className="guide-num" aria-hidden="true">
                {index + 1}
              </span>
              <span className="guide-text">{step}</span>
            </li>
          ))}
        </ol>
        <p className="guide-note">
          <Info size={15} aria-hidden="true" />
          <span>{t(isChrome ? "extensions.chrome.note" : "extensions.firefox.note")}</span>
        </p>
      </div>
    </article>
  );
}

export function ExtensionsView({
  status,
  appInfo,
  onInstall,
  onUninstall,
  onRefresh,
  onOpenPage,
  onOpenPath,
  onCopy,
}: ExtensionsViewProps) {
  const { t } = useI18n();
  const [busy, setBusy] = useState<"install" | "uninstall" | "refresh" | null>(null);
  const [confirmUninstall, setConfirmUninstall] = useState(false);

  const run = async (kind: "install" | "uninstall" | "refresh", fn: () => Promise<void>) => {
    if (busy) return;
    setBusy(kind);
    try {
      await fn();
    } finally {
      setBusy(null);
    }
  };

  const installed = Boolean(status?.installed);

  return (
    <div className="view extensions-view">
      <header className="view-head">
        <div className="view-head-text">
          <h1 className="view-title">{t("extensions.title")}</h1>
          <p className="view-sub">{t("extensions.subtitle")}</p>
        </div>
        <div className="view-head-actions">
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void run("refresh", onRefresh)}
            disabled={busy !== null}
          >
            <RefreshCw size={15} className={busy === "refresh" ? "spin" : undefined} aria-hidden="true" />
            {t("extensions.refresh")}
          </button>
        </div>
      </header>

      <section className="ext-hero">
        <div className="ext-hero-glow" aria-hidden="true" />
        <div className="ext-hero-text">
          <h2>{t("extensions.heroTitle")}</h2>
          <p>{t("extensions.heroBody")}</p>
          <div className="tech-chips">
            <span className="tech-chip">Chrome</span>
            <span className="tech-chip">Firefox</span>
            <span className="tech-chip">Manifest V3</span>
            <span className="tech-chip">{t("extensions.techNative")}</span>
          </div>
        </div>
        <div className="ext-hero-art" aria-hidden="true">
          <motion.div
            className="ext-hero-ring"
            animate={{ rotate: 360 }}
            transition={{ duration: 46, repeat: Infinity, ease: "linear" }}
          />
          <BrandMark size={72} className="ext-hero-mark" />
        </div>
      </section>

      {!status ? (
        <div className="card ext-loading">
          <LoaderCircle size={22} className="spin" aria-hidden="true" />
          <span>{t("common.loading")}</span>
        </div>
      ) : (
        <>
          <section className={`card ext-status-card${installed ? " is-installed" : ""}`}>
            <div className="ext-status-main">
              <div className={`ext-status-icon ${installed ? "is-ok" : "is-warn"}`} aria-hidden="true">
                {installed ? <ShieldCheck size={28} /> : <ShieldAlert size={28} />}
              </div>
              <div className="ext-status-text">
                <span className="eyebrow">{t("extensions.statusTitle")}</span>
                <h2 className="ext-status-title">
                  {installed ? t("extensions.installed") : t("extensions.notInstalled")}
                </h2>
                <p className="ext-status-body">
                  {installed ? t("extensions.installedBody") : t("extensions.notInstalledBody")}
                </p>
              </div>
              <div className="ext-status-actions">
                <button
                  type="button"
                  className="btn btn-primary"
                  onClick={() => void run("install", onInstall)}
                  disabled={busy !== null}
                >
                  {busy === "install" ? (
                    <LoaderCircle size={16} className="spin" aria-hidden="true" />
                  ) : (
                    <Download size={16} aria-hidden="true" />
                  )}
                  {busy === "install"
                    ? t("extensions.installing")
                    : installed
                      ? t("extensions.reinstall")
                      : t("extensions.install")}
                </button>
                {installed ? (
                  <button
                    type="button"
                    className="btn btn-ghost-danger"
                    onClick={() => setConfirmUninstall(true)}
                    disabled={busy !== null}
                  >
                    {busy === "uninstall" ? (
                      <LoaderCircle size={15} className="spin" aria-hidden="true" />
                    ) : (
                      <Trash2 size={15} aria-hidden="true" />
                    )}
                    {busy === "uninstall" ? t("extensions.uninstalling") : t("extensions.uninstall")}
                  </button>
                ) : null}
              </div>
            </div>

            <ol className="ext-steps-row">
              {[t("extensions.stepUnpack"), t("extensions.stepRegister"), t("extensions.stepLoad")].map((label, i) => {
                const done = installed && i < 2;
                const next = installed && i === 2;
                return (
                  <li key={i} className={`ext-step${done ? " is-done" : ""}${next ? " is-next" : ""}`}>
                    <span className="ext-step-num" aria-hidden="true">
                      {done ? <Check size={13} /> : i + 1}
                    </span>
                    <span>{label}</span>
                  </li>
                );
              })}
            </ol>

            <dl className="ext-meta">
              <div className="ext-meta-row">
                <dt>{t("extensions.hostName")}</dt>
                <dd>
                  <code className="mono-code">{status.hostName}</code>
                </dd>
              </div>
              <div className="ext-meta-row">
                <dt>{t("extensions.hostBinary")}</dt>
                <dd>
                  <div className="ext-meta-inline">
                    <span className={`pill ${status.nativeHostExists ? "is-ok" : "is-warn"}`}>
                      {status.nativeHostExists ? <Check size={12} aria-hidden="true" /> : <X size={12} aria-hidden="true" />}
                      {status.nativeHostExists ? t("extensions.hostFound") : t("extensions.hostMissing")}
                    </span>
                    <div className="path-box path-box-grow">
                      <span className="path-text" title={status.nativeHostPath}>
                        {breakablePath(status.nativeHostPath)}
                      </span>
                      <button
                        type="button"
                        className="path-copy"
                        aria-label={t("extensions.copyPath")}
                        title={t("extensions.copyPath")}
                        onClick={() => onCopy(status.nativeHostPath, "path")}
                      >
                        <Copy size={14} />
                      </button>
                    </div>
                  </div>
                  {!status.nativeHostExists ? <p className="field-hint">{t("extensions.hostMissingHint")}</p> : null}
                </dd>
              </div>
              <div className="ext-meta-row">
                <dt>{t("extensions.dataFolder")}</dt>
                <dd>
                  <div className="path-box">
                    <span className="path-text" title={appInfo?.dataDir ?? ""}>
                      {appInfo?.dataDir ? breakablePath(appInfo.dataDir) : "—"}
                    </span>
                    {appInfo?.dataDir ? (
                      <button
                        type="button"
                        className="path-copy"
                        aria-label={t("extensions.copyPath")}
                        title={t("extensions.copyPath")}
                        onClick={() => onCopy(appInfo.dataDir, "path")}
                      >
                        <Copy size={14} />
                      </button>
                    ) : null}
                  </div>
                </dd>
              </div>
            </dl>
          </section>

          <div className="ext-grid">
            <BrowserCard
              browser="chrome"
              info={status.chrome}
              installed={installed}
              onOpenPage={onOpenPage}
              onOpenFolder={(path) => onOpenPath(path)}
              onCopy={onCopy}
            />
            <BrowserCard
              browser="firefox"
              info={status.firefox}
              installed={installed}
              onOpenPage={onOpenPage}
              onOpenFolder={(path) => onOpenPath(path)}
              onCopy={onCopy}
            />
          </div>

          <div className="ext-manual-note">
            <Info size={16} aria-hidden="true" />
            <p>{t("extensions.manualNote")}</p>
          </div>
        </>
      )}

      <AnimatePresence>
        {confirmUninstall ? (
          <ConfirmDialog
            title={t("extensions.uninstallTitle")}
            body={t("extensions.uninstallBody")}
            confirmLabel={t("extensions.uninstallConfirm")}
            cancelLabel={t("common.cancel")}
            tone="danger"
            icon={Trash2}
            busy={busy === "uninstall"}
            busyLabel={t("extensions.uninstalling")}
            onCancel={() => setConfirmUninstall(false)}
            onConfirm={() => {
              void run("uninstall", async () => {
                await onUninstall();
                setConfirmUninstall(false);
              });
            }}
          />
        ) : null}
      </AnimatePresence>
    </div>
  );
}

import { useState } from "react";
import { AnimatePresence } from "motion/react";
import {
  BadgeCheck,
  CircleAlert,
  CircleCheck,
  CloudDownload,
  Copy,
  Download,
  ExternalLink,
  Info,
  LoaderCircle,
  RefreshCw,
  Rocket,
  ShieldCheck,
  Sparkles,
  TriangleAlert,
} from "lucide-react";
import { useI18n } from "../i18n";
import { breakablePath, formatBytes, formatDate, formatSpeed } from "../lib/format";
import type {
  AppInfo,
  CopyKind,
  DownloadedUpdate,
  UpdateCheck,
  UpdateInfo,
  UpdateProgress,
} from "../lib/types";
import { BrandMark } from "../components/Brand";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Switch } from "../components/Switch";

export interface UpdateUiState {
  checking: boolean;
  check: UpdateCheck | null;
  available: UpdateInfo | null;
  checkError: string | null;
  downloading: boolean;
  progress: UpdateProgress | null;
  downloaded: DownloadedUpdate | null;
  downloadError: string | null;
  applying: boolean;
  applyError: string | null;
}

export interface AboutViewProps {
  appInfo: AppInfo | null;
  autoCheckUpdates: boolean;
  isMock: boolean;
  update: UpdateUiState;
  onAutoCheckChange: (value: boolean) => void;
  onCheck: () => void;
  onDownload: () => void;
  onApply: () => Promise<void>;
  onOpenUrl: (url: string) => void;
  onOpenPath: (path: string) => void;
  onCopy: (text: string, kind?: CopyKind) => void;
}

function ErrorBanner({ message }: { message: string }) {
  return (
    <div className="inline-alert is-error" role="alert">
      <CircleAlert size={17} aria-hidden="true" />
      <span>{message}</span>
    </div>
  );
}

export function AboutView({
  appInfo,
  autoCheckUpdates,
  isMock,
  update,
  onAutoCheckChange,
  onCheck,
  onDownload,
  onApply,
  onOpenUrl,
  onOpenPath,
  onCopy,
}: AboutViewProps) {
  const { t, lang } = useI18n();
  const locale = lang === "el" ? "el-GR" : "en-US";
  const [confirmInstall, setConfirmInstall] = useState(false);

  const available = update.available;
  const downloaded = update.downloaded;
  const busy = update.checking || update.downloading || update.applying;

  const pubTs = available ? new Date(available.pubDate).getTime() : NaN;
  const progressPct =
    update.progress && update.progress.total > 0
      ? Math.min(100, Math.max(0, (update.progress.downloaded / update.progress.total) * 100))
      : 0;

  const credits = t("about.creditsBody")
    .split("·")
    .map((s) => s.trim())
    .filter(Boolean);

  const handleConfirmInstall = async () => {
    await onApply();
    setConfirmInstall(false);
  };

  return (
    <div className="view about-view">
      <header className="view-head">
        <div className="view-head-text">
          <h1 className="view-title">{t("about.title")}</h1>
        </div>
      </header>

      {/* Hero */}
      <section className="card about-hero">
        <div className="about-hero-glow" aria-hidden="true" />
        <div className="about-hero-main">
          <div className="about-brand">
            <BrandMark size={76} className="about-mark" />
            <div>
              <div className="about-name">Goliath</div>
              <div className="about-tagline">{t("about.tagline")}</div>
            </div>
          </div>
          <p className="about-desc">{t("about.description")}</p>
          <div className="about-chips">
            <span className="pill is-accent">
              {t("about.versionLabel")} {appInfo ? `v${appInfo.version}` : "—"}
            </span>
            <span className="pill is-muted">
              {t("about.modeLabel")}:{" "}
              {appInfo?.installMode === "portable" ? t("about.mode.portable") : t("about.mode.installer")}
            </span>
            <span className="pill is-muted">
              {t("about.platformLabel")}: {appInfo ? `${appInfo.platform} · ${appInfo.arch}` : "—"}
            </span>
          </div>
          <div className="about-actions">
            {appInfo ? (
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => onOpenUrl(appInfo.repoUrl)}
              >
                <ExternalLink size={15} aria-hidden="true" />
                {t("about.github")}
              </button>
            ) : null}
            {appInfo ? (
              <button
                type="button"
                className="btn btn-ghost"
                onClick={() => onOpenPath(appInfo.dataDir)}
              >
                {t("about.dataDir")}
              </button>
            ) : null}
            {appInfo ? (
              <button
                type="button"
                className="icon-btn"
                aria-label={t("detail.copyPath")}
                title={t("detail.copyPath")}
                onClick={() => onCopy(appInfo.dataDir, "path")}
              >
                <Copy size={15} />
              </button>
            ) : null}
          </div>
        </div>
        <div className="about-hero-art" aria-hidden="true">
          <div className="about-orb about-orb-1" />
          <div className="about-orb about-orb-2" />
          <div className="about-shield">
            <BrandMark size={96} />
          </div>
          <Sparkles className="about-spark about-spark-1" size={18} />
          <Sparkles className="about-spark about-spark-2" size={13} />
        </div>
      </section>

      {isMock ? (
        <div className="inline-note is-info about-preview-note">
          <Info size={17} aria-hidden="true" />
          <div>
            <strong>{t("about.previewTitle")}</strong>
            <p>{t("about.previewBody")}</p>
          </div>
        </div>
      ) : null}

      {/* Updates */}
      <section className="card update-card">
        <header className="update-head">
          <div className="update-head-left">
            <span className="section-icon is-accent" aria-hidden="true">
              <Rocket size={18} />
            </span>
            <div>
              <h2 className="update-title">{t("about.updatesTitle")}</h2>
              <p className="update-desc">{t("about.updatesBody")}</p>
            </div>
          </div>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={onCheck}
            disabled={busy}
          >
            <RefreshCw size={15} className={update.checking ? "spin" : undefined} aria-hidden="true" />
            {update.checking ? t("about.checking") : t("about.check")}
          </button>
        </header>

        <div className="update-autocheck">
          <div className="setting-text">
            <span className="setting-label">{t("about.autoCheck")}</span>
            <p className="setting-hint">{t("about.autoCheckHint")}</p>
          </div>
          <Switch checked={autoCheckUpdates} onChange={onAutoCheckChange} label={t("about.autoCheck")} />
        </div>

        <div className="update-body" aria-live="polite">
          {update.checkError && !available ? (
            <div className="update-panel is-error">
              <div className="update-panel-icon is-error" aria-hidden="true">
                <TriangleAlert size={22} />
              </div>
              <div className="update-panel-text">
                <h4>{t("about.checkErrorTitle")}</h4>
                <p>{update.checkError}</p>
              </div>
              <button type="button" className="btn btn-secondary" onClick={onCheck} disabled={update.checking}>
                {t("about.retryCheck")}
              </button>
            </div>
          ) : null}

          {!available && update.checking ? (
            <div className="update-panel is-plain">
              <LoaderCircle size={20} className="spin" aria-hidden="true" />
              <span>{t("about.checking")}</span>
            </div>
          ) : null}

          {!available && !update.checking && !update.checkError && update.check && !update.check.available ? (
            <div className="update-panel is-ok">
              <div className="update-panel-icon is-ok" aria-hidden="true">
                <CircleCheck size={22} />
              </div>
              <div className="update-panel-text">
                <h4>{t("about.upToDate")}</h4>
                <p>{t("about.upToDateBody", { version: update.check.currentVersion })}</p>
              </div>
            </div>
          ) : null}

          {available ? (
            <div className="update-available">
              <div className="update-version-row">
                <div className="update-version-text">
                  <span className="eyebrow">{t("about.latestLabel")}</span>
                  <h3>{t("about.available", { version: available.version })}</h3>
                  <span className="update-current">
                    {t("about.currentVersion", { version: update.check?.currentVersion ?? appInfo?.version ?? "1.0.0" })}
                  </span>
                </div>
                <span className="update-version-badge">v{available.version}</span>
              </div>

              <div className="update-notes">
                <h4>{t("about.notesTitle")}</h4>
                <p>{available.notes?.trim() ? available.notes : t("about.noNotes")}</p>
              </div>

              <div className="update-meta">
                <span>
                  <strong>{t("about.published", { date: formatDate(pubTs, locale) })}</strong>
                </span>
                <span className="dl-dot" aria-hidden="true" />
                <span>
                  {t("about.size")}: <strong>{formatBytes(available.size)}</strong>
                </span>
                {available.assetKind === "portable" ? (
                  <>
                    <span className="dl-dot" aria-hidden="true" />
                    <span>{t("about.mode.portable")}</span>
                  </>
                ) : null}
              </div>

              {downloaded ? (
                <div className="update-ready">
                  <div className="update-ready-head">
                    <div className="update-panel-icon is-ok" aria-hidden="true">
                      <BadgeCheck size={24} />
                    </div>
                    <div className="update-panel-text">
                      <h4>{t("about.downloaded")}</h4>
                      <p>{t("about.downloadedBody", { filename: downloaded.filename })}</p>
                    </div>
                    <span className="pill is-ok">
                      <ShieldCheck size={13} aria-hidden="true" />
                      {t("about.verified")}
                    </span>
                  </div>
                  <div className="path-box">
                    <span className="path-text" title={downloaded.path}>
                      {breakablePath(downloaded.path)}
                    </span>
                    <button
                      type="button"
                      className="path-copy"
                      aria-label={t("detail.copyPath")}
                      title={t("detail.copyPath")}
                      onClick={() => onCopy(downloaded.path, "path")}
                    >
                      <Copy size={14} />
                    </button>
                  </div>
                  {update.applyError ? <ErrorBanner message={update.applyError} /> : null}
                  <div className="update-install-row">
                    <button
                      type="button"
                      className="btn btn-primary btn-lg"
                      onClick={() => setConfirmInstall(true)}
                      disabled={update.applying || update.downloading}
                    >
                      {update.applying ? (
                        <LoaderCircle size={17} className="spin" aria-hidden="true" />
                      ) : (
                        <Rocket size={17} aria-hidden="true" />
                      )}
                      {update.applying ? t("about.installing") : t("about.install")}
                    </button>
                    <p className="setting-hint">
                      {downloaded.assetKind === "portable"
                        ? t("about.installHintPortable")
                        : t("about.installHintInstaller")}
                    </p>
                  </div>
                </div>
              ) : update.downloading ? (
                <div className="update-downloading">
                  <div className="update-downloading-head">
                    <span className="update-downloading-label">
                      <CloudDownload size={16} aria-hidden="true" />
                      {t("about.downloading")}
                    </span>
                    <span className="update-downloading-pct">{Math.round(progressPct)}%</span>
                  </div>
                  <div
                    className="bar bar-lg is-active"
                    role="progressbar"
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={Math.round(progressPct)}
                    aria-label={t("about.downloading")}
                  >
                    <span className="bar-fill" style={{ width: `${progressPct}%` }} />
                  </div>
                  <div className="update-downloading-meta">
                    <span>
                      {t("about.downloadProgress", {
                        done: formatBytes(update.progress?.downloaded ?? 0),
                        total: formatBytes(update.progress?.total || available.size),
                      })}
                    </span>
                    {update.progress?.speedBps ? (
                      <span className="detail-live-speed">{formatSpeed(update.progress.speedBps)}</span>
                    ) : null}
                  </div>
                </div>
              ) : (
                <div className="update-download">
                  {update.downloadError ? <ErrorBanner message={update.downloadError} /> : null}
                  <button type="button" className="btn btn-primary btn-lg" onClick={onDownload}>
                    <Download size={17} aria-hidden="true" />
                    {t("about.download")}
                  </button>
                </div>
              )}
            </div>
          ) : null}
        </div>
      </section>

      {/* Credits */}
      <section className="card credits-card">
        <span className="section-icon" aria-hidden="true">
          <Sparkles size={18} />
        </span>
        <div className="credits-body">
          <h3>{t("about.creditsTitle")}</h3>
          <div className="tech-chips">
            {credits.map((tech) => (
              <span key={tech} className="tech-chip">
                {tech}
              </span>
            ))}
          </div>
          <p className="credits-license">{t("about.license")}</p>
        </div>
      </section>

      <AnimatePresence>
        {confirmInstall && available ? (
          <ConfirmDialog
            title={t("about.installConfirmTitle")}
            body={t("about.installConfirmBody", { version: downloaded?.version ?? available.version })}
            confirmLabel={t("about.installConfirm")}
            cancelLabel={t("common.cancel")}
            tone="primary"
            icon={Rocket}
            busy={update.applying}
            busyLabel={t("about.installing")}
            onCancel={() => setConfirmInstall(false)}
            onConfirm={() => void handleConfirmInstall()}
          />
        ) : null}
      </AnimatePresence>
    </div>
  );
}

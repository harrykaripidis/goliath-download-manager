import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  ArrowDownToLine,
  Clock,
  Copy,
  FolderOpen,
  Gauge,
  HardDrive,
  Info,
  Layers,
  Lock,
  Pause,
  Play,
  RotateCcw,
  Sparkles,
  SquareArrowOutUpRight,
  Timer,
  Trash2,
  TrendingUp,
  TriangleAlert,
  X,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { useI18n } from "../i18n";
import { CATEGORIES } from "../lib/categories";
import { localizeDownloadError } from "../lib/errors";
import {
  breakablePath,
  clamp,
  formatBandwidth,
  formatBytes,
  formatDateTime,
  formatDuration,
  formatEta,
  formatPercent,
  formatSpeed,
} from "../lib/format";
import type { Category, CopyKind, DownloadCommand, DownloadItem } from "../lib/types";
import { CategoryTile } from "./CategoryIcon";
import { ConfirmDialog } from "./ConfirmDialog";
import { ProgressBar } from "./ProgressBar";
import { StatusChip } from "./StatusChip";

export interface DetailPanelProps {
  item: DownloadItem;
  onClose: () => void;
  onCommand: (cmd: DownloadCommand, item: DownloadItem) => void;
  onSetCategory: (item: DownloadItem, category: Category) => Promise<void>;
  onSetSpeedLimit: (item: DownloadItem, speedLimitKbps: number) => Promise<void>;
  onRemove: (item: DownloadItem, deleteFile: boolean) => Promise<void>;
  onCopy: (text: string, kind: CopyKind) => void;
}

/** Per-download speed cap presets in kilobits/sec (1–50 Mbps). */
const PER_DOWNLOAD_SPEED_PRESETS = [1024, 2048, 5120, 10240, 25600, 51200];

/** Palette cycled through the File map blocks and segment rows. */
const FILE_MAP_COLORS = [
  "#818cf8",
  "#60a5fa",
  "#22d3ee",
  "#34d399",
  "#fbbf24",
  "#fb7185",
  "#c084fc",
  "#f472b6",
];

function segmentColor(index: number): string {
  return FILE_MAP_COLORS[index % FILE_MAP_COLORS.length];
}

function Section({
  title,
  aside,
  children,
}: {
  title: string;
  aside?: ReactNode;
  children: ReactNode;
}) {
  return (
    <section className="detail-section">
      <div className="detail-section-head">
        <h3>{title}</h3>
        {aside ? <span className="detail-section-aside">{aside}</span> : null}
      </div>
      {children}
    </section>
  );
}

interface ActionDef {
  cmd: DownloadCommand;
  label: string;
  icon: LucideIcon;
}

export function DetailPanel({
  item,
  onClose,
  onCommand,
  onSetCategory,
  onSetSpeedLimit,
  onRemove,
  onCopy,
}: DetailPanelProps) {
  const { t, lang } = useI18n();
  const locale = lang === "el" ? "el-GR" : "en-US";
  const units = { h: t("units.h"), m: t("units.m"), s: t("units.s") };
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [deleteFile, setDeleteFile] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [categoryBusy, setCategoryBusy] = useState(false);
  const [pendingSpeedLimit, setPendingSpeedLimit] = useState<number | null>(null);
  const [speedLimitBusy, setSpeedLimitBusy] = useState(false);

  // Per-segment live speeds (bytes/sec), derived from consecutive snapshots of
  // the same download: delta bytes / delta time. Empty while not downloading.
  const [segSpeeds, setSegSpeeds] = useState<Record<number, number>>({});
  const segPrevRef = useRef<{ id: string; at: number; bytes: Map<number, number> } | null>(null);

  useEffect(() => {
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    const prev = segPrevRef.current;
    const next: Record<number, number> = {};
    if (prev && prev.id === item.id && item.status === "downloading") {
      const dt = (now - prev.at) / 1000;
      if (dt > 0.05) {
        for (const seg of item.segments) {
          const before = prev.bytes.get(seg.index) ?? seg.downloaded;
          const delta = Math.max(0, seg.downloaded - before);
          next[seg.index] = delta / dt;
        }
      }
    }
    segPrevRef.current = {
      id: item.id,
      at: now,
      bytes: new Map(item.segments.map((s) => [s.index, s.downloaded])),
    };
    setSegSpeeds(next);
  }, [item]);

  const knownSize = item.totalSize > 0;
  const status = item.status;
  const completed = status === "completed";
  const dateLabels = { today: t("time.today"), yesterday: t("time.yesterday") };

  const eta = formatEta(item.etaSeconds, units);
  const elapsedSeconds = item.avgSpeedBps > 0 && item.downloaded > 0 ? item.downloaded / item.avgSpeedBps : null;
  const errorText =
    status === "failed"
      ? localizeDownloadError(item.errorCode, item.error, t)
      : status === "paused" && item.errorCode === "interrupted"
        ? t("errors.interrupted")
        : null;

  let primary: ActionDef | null = null;
  const secondary: Array<ActionDef & { danger?: boolean }> = [];
  const canReveal = item.startedAt != null || item.completedAt != null || item.downloaded > 0;

  switch (status) {
    case "downloading":
    case "queued":
      primary = { cmd: "pause", label: t("row.pause"), icon: Pause };
      secondary.push({ cmd: "cancel", label: t("row.cancel"), icon: X, danger: true });
      break;
    case "paused":
      primary = { cmd: "resume", label: t("row.resume"), icon: Play };
      secondary.push({ cmd: "cancel", label: t("row.cancel"), icon: X, danger: true });
      break;
    case "failed":
      primary = { cmd: "retry", label: t("row.retry"), icon: RotateCcw };
      break;
    case "completed":
      primary = { cmd: "openFile", label: t("detail.openFile"), icon: SquareArrowOutUpRight };
      break;
    case "cancelled":
      primary = { cmd: "start", label: t("row.start"), icon: Play };
      break;
  }
  if (canReveal) secondary.push({ cmd: "reveal", label: t("detail.showInFolder"), icon: FolderOpen });

  const PrimaryIcon = primary?.icon;

  const stats: Array<{ label: string; value: string; icon: LucideIcon; accent?: boolean }> = [
    {
      label: t("detail.speed"),
      value: status === "downloading" && item.speedBps > 0 ? formatSpeed(item.speedBps) : "—",
      icon: Zap,
      accent: status === "downloading",
    },
    {
      label: t("detail.eta"),
      value: status === "downloading" && eta ? eta : "—",
      icon: Clock,
    },
    {
      label: t("detail.avgSpeed"),
      value: item.avgSpeedBps > 0 ? formatSpeed(item.avgSpeedBps) : "—",
      icon: Gauge,
    },
    {
      label: t("detail.peakSpeed"),
      value: item.peakSpeedBps > 0 ? formatSpeed(item.peakSpeedBps) : "—",
      icon: TrendingUp,
    },
    {
      label: t("detail.downloaded"),
      value: formatBytes(item.downloaded),
      icon: ArrowDownToLine,
    },
    {
      label: t("detail.totalSize"),
      value: knownSize ? formatBytes(item.totalSize) : "—",
      icon: HardDrive,
    },
    {
      label: t("detail.connections"),
      value: String(item.connections),
      icon: Layers,
    },
    {
      label: t("detail.elapsed"),
      value: elapsedSeconds != null ? formatDuration(elapsedSeconds, units) : "—",
      icon: Timer,
    },
  ];

  const infoRows: Array<{ label: string; value: string; note?: boolean }> = [
    { label: t("detail.added"), value: formatDateTime(item.createdAt, locale, dateLabels) },
    { label: t("detail.source"), value: t(`source.${item.source}`) },
  ];
  if (item.completedAt) {
    infoRows.push({ label: t("detail.completedAt"), value: formatDateTime(item.completedAt, locale, dateLabels) });
  }
  const noteText = item.note?.trim() ?? "";
  if (noteText) {
    infoRows.push({ label: t("detail.note"), value: noteText, note: true });
  }

  const handleCategoryChange = async (value: string) => {
    if (!CATEGORIES.includes(value as Category)) return;
    const next = value as Category;
    if (next === item.category) return;
    setCategoryBusy(true);
    try {
      await onSetCategory(item, next);
    } catch {
      // The parent surfaces a localized error toast; the controlled select reverts on its own.
    } finally {
      setCategoryBusy(false);
    }
  };

  // Per-download cap: show the optimistic value while the command is in flight,
  // then fall back to the item from the backend (which rolls back on failure).
  const savedSpeedLimit = item.speedLimitKbps ?? 0;
  const currentSpeedLimit = pendingSpeedLimit ?? savedSpeedLimit;
  const hasCustomSpeedLimit =
    currentSpeedLimit > 0 && !PER_DOWNLOAD_SPEED_PRESETS.includes(currentSpeedLimit);

  const handleSpeedLimitChange = async (raw: string) => {
    const next = Math.max(0, Math.round(Number(raw)));
    if (!Number.isFinite(next) || next === currentSpeedLimit) return;
    setPendingSpeedLimit(next);
    setSpeedLimitBusy(true);
    try {
      await onSetSpeedLimit(item, next);
    } catch {
      // The parent surfaces a localized error toast; clearing the pending value
      // below rolls the select back to the unchanged item value.
    } finally {
      setSpeedLimitBusy(false);
      setPendingSpeedLimit(null);
    }
  };

  const handleConfirmRemove = async () => {
    setRemoving(true);
    try {
      await onRemove(item, completed ? deleteFile : true);
    } catch {
      // The parent surfaces a localized error toast; simply close the dialog.
    } finally {
      setRemoving(false);
      setConfirmOpen(false);
    }
  };

  const showSegments = item.supportsRanges !== false && item.segments.length > 0;
  const singleStream = item.supportsRanges === false;

  return (
    <motion.aside
      className="detail-panel"
      aria-label={t("detail.title")}
      initial={{ x: 40, opacity: 0 }}
      animate={{ x: 0, opacity: 1 }}
      exit={{ x: 40, opacity: 0 }}
      transition={{ type: "spring", stiffness: 380, damping: 38 }}
    >
      <div className="detail-head">
        <span className="detail-eyebrow">{t("detail.title")}</span>
        <button
          type="button"
          className="icon-btn"
          onClick={onClose}
          aria-label={t("detail.close")}
          title={t("detail.close")}
        >
          <X size={18} />
        </button>
      </div>

      <div className="detail-inner">
        {/* Hero */}
        <div className="detail-hero">
          <div className="detail-hero-top">
            <CategoryTile category={item.category} size="lg" />
            <div className="detail-hero-text">
              <h2 className="detail-filename" title={item.filename}>
                {item.filename}
              </h2>
              <div className="detail-hero-chips">
                <StatusChip status={status} />
                <span className="soft-chip">{t(`categories.${item.category}`)}</span>
                {currentSpeedLimit > 0 ? (
                  <span className="soft-chip is-limit" title={t("detail.speedLimitAria")}>
                    <Gauge size={11} aria-hidden="true" />
                    {formatBandwidth(currentSpeedLimit)}
                  </span>
                ) : null}
              </div>
            </div>
          </div>

          {status !== "completed" ? (
            <div className="detail-progress">
              <div className="detail-progress-row">
                <span className="detail-progress-label">{t("detail.overall")}</span>
                <span className="detail-progress-pct">{knownSize ? formatPercent(item.progress) : "—"}</span>
              </div>
              <ProgressBar
                item={item}
                size="lg"
                label={t("row.progressAria", { filename: item.filename })}
              />
              <div className="detail-progress-meta">
                <span>
                  {knownSize
                    ? `${formatBytes(item.downloaded)} / ${formatBytes(item.totalSize)}`
                    : formatBytes(item.downloaded)}
                </span>
                {status === "downloading" && item.speedBps > 0 ? (
                  <span className="detail-live-speed">
                    <Zap size={13} aria-hidden="true" />
                    {formatSpeed(item.speedBps)}
                  </span>
                ) : null}
              </div>
              {!knownSize && (status === "downloading" || status === "paused" || status === "failed") ? (
                <p className="detail-note">{t("detail.unknownSizeHint")}</p>
              ) : null}
            </div>
          ) : null}

          {primary || secondary.length > 0 ? (
            <div className="detail-actions">
              {primary && PrimaryIcon ? (
                <button
                  type="button"
                  className="btn btn-primary btn-block"
                  onClick={() => onCommand(primary.cmd, item)}
                >
                  <PrimaryIcon size={16} />
                  {primary.label}
                </button>
              ) : null}
              {secondary.length > 0 ? (
                <div className="detail-actions-row">
                  {secondary.map((action) => {
                    const Icon = action.icon;
                    return (
                      <button
                        key={action.cmd}
                        type="button"
                        className={`btn ${action.danger ? "btn-ghost-danger" : "btn-secondary"} btn-grow`}
                        onClick={() => onCommand(action.cmd, item)}
                      >
                        <Icon size={15} />
                        {action.label}
                      </button>
                    );
                  })}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        {errorText ? (
          <div className={`detail-alert${status === "failed" ? " is-error" : " is-info"}`}>
            {status === "failed" ? <TriangleAlert size={17} /> : <Info size={17} />}
            <div>
              <strong>{status === "failed" ? t("detail.errorTitle") : t("errors.interrupted")}</strong>
              <p>{errorText}</p>
              {status === "failed" && item.error && item.error !== errorText ? (
                <p className="detail-alert-detail">{t("detail.rawDetail", { detail: item.error })}</p>
              ) : null}
            </div>
          </div>
        ) : null}

        {/* Stats */}
        <Section title={t("detail.statsTitle")}>
          <div className="stats-grid">
            {stats.map((stat) => {
              const Icon = stat.icon;
              return (
                <div key={stat.label} className={`stat-cell${stat.accent ? " is-accent" : ""}`}>
                  <span className="stat-cell-label">
                    <Icon size={13} aria-hidden="true" />
                    {stat.label}
                  </span>
                  <span className="stat-cell-value">{stat.value}</span>
                </div>
              );
            })}
          </div>
          <div className={`speed-limit-row${currentSpeedLimit > 0 ? " is-active" : ""}`}>
            <span className="speed-limit-icon" aria-hidden="true">
              <Gauge size={16} />
            </span>
            <div className="speed-limit-text">
              <span className="speed-limit-label">{t("detail.speedLimitTitle")}</span>
              <span className="speed-limit-hint">{t("detail.speedLimitHint")}</span>
            </div>
            <div className="select-wrap speed-limit-select">
              <select
                className="select select-sm"
                value={currentSpeedLimit}
                disabled={speedLimitBusy}
                aria-label={t("detail.speedLimitAria")}
                onChange={(e) => void handleSpeedLimitChange(e.target.value)}
              >
                <option value={0}>{t("settings.speedLimit.unlimited")}</option>
                {hasCustomSpeedLimit ? (
                  <option value={currentSpeedLimit}>{formatBandwidth(currentSpeedLimit)}</option>
                ) : null}
                {PER_DOWNLOAD_SPEED_PRESETS.map((preset) => (
                  <option key={preset} value={preset}>
                    {formatBandwidth(preset)}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <dl className="info-list">
            {infoRows.map((row) => (
              <div key={row.label} className={`info-row${row.note ? " is-note" : ""}`}>
                <dt>{row.label}</dt>
                <dd>{row.value}</dd>
              </div>
            ))}
          </dl>
        </Section>

        {/* File map (hidden once the download is complete) */}
        {status !== "completed" ? (
          <Section
            title={t("detail.fileMapTitle")}
            aside={showSegments ? t("row.segments", { count: item.segments.length }) : undefined}
          >
            {singleStream ? (
              <p className="detail-note">{t("detail.segmentsSingle")}</p>
            ) : !showSegments ? (
              <p className="detail-note">{t("detail.segmentsNone")}</p>
            ) : (
              <>
                <div className={`file-map-bar is-${status}`} aria-hidden="true">
                  {item.segments.map((seg) => {
                    const len = Math.max(1, seg.end - seg.start);
                    const p = clamp(seg.downloaded / len, 0, 1);
                    const color = segmentColor(seg.index);
                    return (
                      <span
                        key={seg.index}
                        className={`file-map-block${seg.active ? " is-active" : ""}${seg.done ? " is-done" : ""}`}
                        style={{ flexGrow: len, flexBasis: 0, "--seg-color": color } as CSSProperties}
                      >
                        <span className="file-map-fill" style={{ width: `${p * 100}%` }} />
                      </span>
                    );
                  })}
                </div>
                <p className="detail-note">{t("detail.segmentsNote", { count: item.segments.length })}</p>
                <ul className="seg-list">
                  {item.segments.map((seg) => {
                    const len = Math.max(1, seg.end - seg.start);
                    const p = clamp(seg.downloaded / len, 0, 1);
                    const color = segmentColor(seg.index);
                    const stateLabel = seg.done
                      ? t("detail.segmentDone")
                      : seg.active
                        ? t("detail.segmentActive")
                        : t("detail.segmentIdle");
                    const activeNow = status === "downloading" && seg.active && !seg.done;
                    const speedBps = segSpeeds[seg.index] ?? 0;
                    const speedLabel = activeNow ? (speedBps > 0 ? formatSpeed(speedBps) : "0 B/s") : "—";
                    return (
                      <li
                        key={seg.index}
                        className={`seg-row${seg.active ? " is-active" : ""}`}
                        style={{ "--seg-color": color } as CSSProperties}
                        title={t("detail.segmentN", { index: seg.index + 1 })}
                      >
                        <span className="seg-dot" aria-hidden="true" />
                        <span className="seg-idx">#{seg.index + 1}</span>
                        <span className="seg-range">
                          {t("detail.range", { start: formatBytes(seg.start), end: formatBytes(seg.end) })}
                        </span>
                        <span
                          className={`seg-speed${activeNow && speedBps > 0 ? " is-live" : ""}`}
                          title={t("detail.speed")}
                        >
                          {speedLabel}
                        </span>
                        <span className="seg-pct">{formatPercent(p)}</span>
                        <span className={`seg-state${seg.done ? " is-done" : seg.active ? " is-active" : ""}`}>
                          {stateLabel}
                        </span>
                        <span className="seg-mini" aria-hidden="true">
                          <span className="seg-mini-fill" style={{ width: `${p * 100}%` }} />
                        </span>
                      </li>
                    );
                  })}
                </ul>
              </>
            )}
          </Section>
        ) : null}

        {/* Category override */}
        <Section
          title={t("detail.categoryTitle")}
          aside={
            <span className={`soft-chip${item.categoryLocked ? " is-locked" : ""}`}>
              {item.categoryLocked ? <Lock size={11} aria-hidden="true" /> : <Sparkles size={11} aria-hidden="true" />}
              {item.categoryLocked ? t("detail.categoryLocked") : t("detail.categoryAuto")}
            </span>
          }
        >
          <div className="category-select-row">
            <CategoryTile category={item.category} size="sm" />
            <div className="select-wrap select-grow">
              <select
                className="select"
                value={item.category}
                disabled={status === "downloading" || categoryBusy}
                aria-label={t("detail.categoryTitle")}
                onChange={(e) => void handleCategoryChange(e.target.value)}
              >
                {CATEGORIES.map((c) => (
                  <option key={c} value={c}>
                    {t(`categories.${c}`)}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <p className="detail-note">
            {status === "downloading" ? t("detail.categoryPausedHint") : t("detail.categoryHint")}
          </p>
        </Section>

        {/* URL + path */}
        <Section title={t("detail.urlTitle")}>
          <div className="path-box">
            <span className="path-text" title={item.url}>
              {breakablePath(item.url)}
            </span>
            <button
              type="button"
              className="path-copy"
              aria-label={t("detail.copyUrl")}
              title={t("detail.copyUrl")}
              onClick={() => onCopy(item.url, "url")}
            >
              <Copy size={14} />
            </button>
          </div>
        </Section>

        <Section title={t("detail.pathTitle")}>
          <div className="path-box">
            <span className="path-text" title={item.savePath}>
              {breakablePath(item.savePath)}
            </span>
            <button
              type="button"
              className="path-copy"
              aria-label={t("detail.copyPath")}
              title={t("detail.copyPath")}
              onClick={() => onCopy(item.savePath, "path")}
            >
              <Copy size={14} />
            </button>
          </div>
        </Section>

        <div className="detail-footer">
          <button
            type="button"
            className="btn btn-ghost-danger btn-block"
            onClick={() => {
              setDeleteFile(false);
              setConfirmOpen(true);
            }}
          >
            <Trash2 size={15} />
            {t("row.remove")}
          </button>
        </div>
      </div>

      <AnimatePresence>
        {confirmOpen ? (
          <ConfirmDialog
            title={t("detail.removeTitle")}
            body={
              completed
                ? t("detail.removeBodyCompleted", { filename: item.filename })
                : t("detail.removeBody", { filename: item.filename })
            }
            confirmLabel={t("detail.removeConfirm")}
            cancelLabel={t("common.cancel")}
            tone="danger"
            icon={Trash2}
            busy={removing}
            onCancel={() => setConfirmOpen(false)}
            onConfirm={() => void handleConfirmRemove()}
          >
            {completed ? (
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={deleteFile}
                  onChange={(e) => setDeleteFile(e.target.checked)}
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
    </motion.aside>
  );
}

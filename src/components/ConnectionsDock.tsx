import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import {
  Activity,
  ArrowDownToLine,
  ChevronDown,
  CircleCheck,
  CirclePause,
  Gauge,
  HardDrive,
  LoaderCircle,
} from "lucide-react";
import { useI18n } from "../i18n";
import {
  clamp,
  formatBandwidth,
  formatBytes,
  formatDateTime,
  formatEta,
  formatPercent,
  formatSpeed,
} from "../lib/format";
import type { DownloadItem } from "../lib/types";

export interface ConnectionsDockProps {
  downloads: DownloadItem[];
  selectedItem: DownloadItem | null;
  globalLimitKbps: number;
  freeSpaceBytes: number | null;
}

type DockTab = "connections" | "speed" | "info";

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

const COLLAPSE_KEY = "goliath.connectionsDock.collapsed.v1";

function readCollapsed(): boolean {
  try {
    return typeof localStorage !== "undefined" && localStorage.getItem(COLLAPSE_KEY) === "1";
  } catch {
    return false;
  }
}

/**
 * Persistent bottom panel: Connections (coloured File map + per-segment live
 * speeds), Speed and Info tabs for the selected download (or the active one),
 * plus the slim workspace status strip underneath. The sidebar is untouched.
 */
export function ConnectionsDock({
  downloads,
  selectedItem,
  globalLimitKbps,
  freeSpaceBytes,
}: ConnectionsDockProps) {
  const { t, lang } = useI18n();
  const locale = lang === "el" ? "el-GR" : "en-US";
  const units = { h: t("units.h"), m: t("units.m"), s: t("units.s") };
  const [tab, setTab] = useState<DockTab>("connections");
  const [collapsed, setCollapsed] = useState<boolean>(readCollapsed);

  const target = useMemo(() => {
    if (selectedItem) return selectedItem;
    return (
      downloads.find((d) => d.status === "downloading") ??
      downloads.find((d) => d.status === "queued") ??
      downloads.find((d) => d.status === "paused") ??
      downloads.find((d) => d.status === "failed") ??
      downloads[0] ??
      null
    );
  }, [selectedItem, downloads]);

  // Per-segment live speeds (bytes/sec) derived from consecutive snapshots.
  const [segSpeeds, setSegSpeeds] = useState<Record<number, number>>({});
  const prevRef = useRef<{ id: string; at: number; bytes: Map<number, number> } | null>(null);
  useEffect(() => {
    const now = typeof performance !== "undefined" ? performance.now() : Date.now();
    const prev = prevRef.current;
    const next: Record<number, number> = {};
    if (target && prev && prev.id === target.id && target.status === "downloading") {
      const dt = (now - prev.at) / 1000;
      if (dt > 0.05) {
        for (const seg of target.segments) {
          const before = prev.bytes.get(seg.index) ?? seg.downloaded;
          const delta = Math.max(0, seg.downloaded - before);
          next[seg.index] = delta / dt;
        }
      }
    }
    prevRef.current = target
      ? { id: target.id, at: now, bytes: new Map(target.segments.map((s) => [s.index, s.downloaded])) }
      : null;
    setSegSpeeds(next);
  }, [target]);

  const toggleCollapsed = () => {
    setCollapsed((prev) => {
      const next = !prev;
      try {
        localStorage.setItem(COLLAPSE_KEY, next ? "1" : "0");
      } catch {
        /* ignore */
      }
      return next;
    });
  };

  // ── Bottom status strip stats (same as the previous dock) ───────────────
  const stats = useMemo(() => {
    let active = 0;
    let queued = 0;
    let paused = 0;
    let completed = 0;
    let remainingBytes = 0;
    let knownPendingSize = false;
    let pendingWithoutSize = false;
    for (const d of downloads) {
      if (d.status === "downloading") {
        active += 1;
        if (d.totalSize > 0) {
          knownPendingSize = true;
          remainingBytes += Math.max(0, d.totalSize - d.downloaded);
        } else {
          pendingWithoutSize = true;
        }
      } else if (d.status === "queued") {
        queued += 1;
        if (d.totalSize > 0) {
          knownPendingSize = true;
          remainingBytes += Math.max(0, d.totalSize - d.downloaded);
        } else {
          pendingWithoutSize = true;
        }
      } else if (d.status === "paused") {
        paused += 1;
      } else if (d.status === "completed") {
        completed += 1;
      }
    }
    return { active, queued, paused, completed, remainingBytes, knownPendingSize, pendingWithoutSize };
  }, [downloads]);

  const pendingCount = stats.active + stats.queued;
  let middleIcon: ReactNode;
  let middleText: string;
  let middleLive = false;
  if (pendingCount > 0) {
    if (stats.knownPendingSize && (stats.remainingBytes > 0 || !stats.pendingWithoutSize)) {
      middleIcon = <ArrowDownToLine size={13} aria-hidden="true" />;
      middleText = t("dock.remaining", { size: formatBytes(stats.remainingBytes) });
      middleLive = true;
    } else {
      middleIcon = <LoaderCircle size={13} aria-hidden="true" />;
      middleText = t("dock.sizePending");
      middleLive = true;
    }
  } else if (stats.paused > 0) {
    middleIcon = <CirclePause size={13} aria-hidden="true" />;
    middleText = t("dock.paused", { count: stats.paused });
  } else if (stats.completed > 0) {
    middleIcon = <CircleCheck size={13} aria-hidden="true" />;
    middleText = t("dock.allDone");
  } else {
    middleIcon = <ArrowDownToLine size={13} aria-hidden="true" />;
    middleText = t("dock.idle");
  }
  const limitText =
    globalLimitKbps > 0 ? t("dock.limit", { speed: formatBandwidth(globalLimitKbps) }) : t("dock.limitOff");
  const freeText =
    freeSpaceBytes != null
      ? t("dock.freeSpace", { size: formatBytes(freeSpaceBytes) })
      : t("dock.freeSpaceUnknown");

  // ── Tab content ──────────────────────────────────────────────────────────
  const status = target?.status;
  const completed = status === "completed";
  const knownSize = Boolean(target && target.totalSize > 0);
  const eta = target ? formatEta(target.etaSeconds, units) : null;
  const dateLabels = { today: t("time.today"), yesterday: t("time.yesterday") };
  const showFileMap =
    Boolean(target) &&
    !completed &&
    target!.supportsRanges !== false &&
    target!.segments.length > 0;

  let body: ReactNode;
  if (!target) {
    body = (
      <div className="conn-empty">
        <Activity size={16} aria-hidden="true" />
        <div>
          <strong>{t("connections.emptyTitle")}</strong>
          <p>{t("connections.emptyBody")}</p>
        </div>
      </div>
    );
  } else if (tab === "connections") {
    if (completed) {
      body = (
        <div className="conn-complete">
          <span className="conn-complete-icon" aria-hidden="true">
            <CircleCheck size={18} />
          </span>
          <div>
            <strong>{t("connections.completedTitle")}</strong>
            <p>
              {formatBytes(target.totalSize)} · {t("connections.completedBody")}
            </p>
          </div>
        </div>
      );
    } else if (target.supportsRanges === false) {
      body = <p className="conn-note">{t("detail.segmentsSingle")}</p>;
    } else if (target.segments.length === 0) {
      body = <p className="conn-note">{t("detail.segmentsNone")}</p>;
    } else {
      body = (
        <>
          <div className="conn-filemap-head">
            <span>{t("connections.fileMap")}</span>
            <span>{t("row.segments", { count: target.segments.length })}</span>
          </div>
          <div className={`file-map-bar conn-filemap-bar is-${status}`} aria-hidden="true">
            {target.segments.map((seg) => {
              const len = Math.max(1, seg.end - seg.start);
              const p = clamp(seg.downloaded / len, 0, 1);
              return (
                <span
                  key={seg.index}
                  className={`file-map-block${seg.active ? " is-active" : ""}${seg.done ? " is-done" : ""}`}
                  style={{ flexGrow: len, flexBasis: 0, "--seg-color": segmentColor(seg.index) } as CSSProperties}
                >
                  <span className="file-map-fill" style={{ width: `${p * 100}%` }} />
                </span>
              );
            })}
          </div>
          <div className="conn-seg-grid">
            {target.segments.map((seg) => {
              const len = Math.max(1, seg.end - seg.start);
              const p = clamp(seg.downloaded / len, 0, 1);
              const color = segmentColor(seg.index);
              const activeNow = status === "downloading" && seg.active && !seg.done;
              const speedBps = segSpeeds[seg.index] ?? 0;
              const speedLabel = activeNow ? (speedBps > 0 ? formatSpeed(speedBps) : "0 B/s") : "—";
              return (
                <div
                  key={seg.index}
                  className={`conn-seg${seg.active ? " is-active" : ""}${seg.done ? " is-done" : ""}`}
                  style={{ "--seg-color": color } as CSSProperties}
                  title={`${t("detail.segmentN", { index: seg.index + 1 })} · ${formatPercent(p)} · ${
                    seg.done ? t("detail.segmentDone") : seg.active ? t("detail.segmentActive") : t("detail.segmentIdle")
                  }`}
                >
                  <span className="conn-seg-idx">{String(seg.index + 1).padStart(2, "0")}</span>
                  <span className="conn-seg-track" aria-hidden="true">
                    <span className="conn-seg-fill" style={{ width: `${p * 100}%` }} />
                  </span>
                  <span className="conn-seg-range">
                    {t("detail.range", { start: formatBytes(seg.start), end: formatBytes(seg.end) })}
                  </span>
                  <span className={`conn-seg-speed${activeNow && speedBps > 0 ? " is-live" : ""}`}>
                    {speedLabel}
                  </span>
                </div>
              );
            })}
          </div>
        </>
      );
    }
  } else if (tab === "speed") {
    const metrics: Array<{ label: string; value: string; live?: boolean }> = [
      {
        label: t("detail.speed"),
        value: status === "downloading" && target.speedBps > 0 ? formatSpeed(target.speedBps) : "—",
        live: status === "downloading" && target.speedBps > 0,
      },
      { label: t("detail.avgSpeed"), value: target.avgSpeedBps > 0 ? formatSpeed(target.avgSpeedBps) : "—" },
      { label: t("detail.peakSpeed"), value: target.peakSpeedBps > 0 ? formatSpeed(target.peakSpeedBps) : "—" },
      { label: t("detail.eta"), value: eta ?? "—" },
      { label: t("detail.overall"), value: knownSize ? formatPercent(target.progress) : "—" },
      { label: t("detail.connections"), value: String(target.connections) },
      { label: t("detail.downloaded"), value: formatBytes(target.downloaded) },
      { label: t("detail.totalSize"), value: knownSize ? formatBytes(target.totalSize) : "—" },
    ];
    body = (
      <div className="conn-stats">
        {metrics.map((m) => (
          <div key={m.label} className={`conn-stat${m.live ? " is-live" : ""}`}>
            <span className="conn-stat-label">{m.label}</span>
            <span className="conn-stat-value">{m.value}</span>
          </div>
        ))}
      </div>
    );
  } else {
    const infoRows: Array<{ label: string; value: string; mono?: boolean }> = [
      { label: t("detail.statusLabel"), value: t(`status.${target.status}`) },
      { label: t("detail.categoryTitle"), value: t(`categories.${target.category}`) },
      { label: t("detail.source"), value: target.source },
      {
        label: t("detail.added"),
        value: formatDateTime(target.createdAt, locale, dateLabels),
      },
      {
        label: t("detail.completedAt"),
        value: target.completedAt ? formatDateTime(target.completedAt, locale, dateLabels) : "—",
      },
      { label: t("detail.pathTitle"), value: target.savePath, mono: true },
      { label: t("detail.urlTitle"), value: target.finalUrl ?? target.url, mono: true },
    ];
    if (target.note) infoRows.push({ label: t("detail.note"), value: target.note });
    body = (
      <dl className="conn-info">
        {infoRows.map((row) => (
          <div key={row.label} className="conn-info-row">
            <dt>{row.label}</dt>
            <dd className={row.mono ? "is-mono" : undefined} title={row.value}>
              {row.value}
            </dd>
          </div>
        ))}
      </dl>
    );
  }

  return (
    <footer className={`connections-dock${collapsed ? " is-collapsed" : ""}`} aria-label={t("dock.label")}>
      <div className="conn-panel">
        <div className="conn-header">
          <div className="conn-tabs" role="tablist" aria-label={t("connections.tabsAria")}>
            {(
              [
                ["connections", "connections.tabConnections"],
                ["speed", "connections.tabSpeed"],
                ["info", "connections.tabInfo"],
              ] as Array<[DockTab, string]>
            ).map(([id, key]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={tab === id}
                className={`conn-tab${tab === id ? " is-active" : ""}`}
                onClick={() => {
                  setTab(id);
                  if (collapsed) toggleCollapsed();
                }}
              >
                {t(key as Parameters<typeof t>[0])}
              </button>
            ))}
          </div>

          <div className="conn-title">
            {target ? (
              <>
                <span className="conn-filename" title={target.filename}>
                  {target.filename}
                </span>
                <span className="conn-badge">{t("connections.connBadge", { count: target.connections })}</span>
              </>
            ) : null}
          </div>

          <button
            type="button"
            className="conn-toggle"
            aria-label={collapsed ? t("connections.expand") : t("connections.collapse")}
            aria-expanded={!collapsed}
            onClick={toggleCollapsed}
          >
            <ChevronDown size={16} aria-hidden="true" />
          </button>
        </div>

        {!collapsed ? (
          <div className="conn-body" role="tabpanel">
            {body}
          </div>
        ) : null}
      </div>

      <div className="status-dock" aria-label={t("dock.label")}>
        <div className="dock-group dock-left">
          <span className={`dock-pulse${stats.active > 0 ? " is-live" : ""}`} aria-hidden="true" />
          <span className={`dock-item dock-counts${stats.active > 0 ? " is-live" : ""}`}>
            <span>{t("dock.active", { count: stats.active })}</span>
            <span className="dock-middot" aria-hidden="true">
              ·
            </span>
            <span>{t("dock.queued", { count: stats.queued })}</span>
          </span>
        </div>

        <div className={`dock-group dock-center${middleLive ? " is-live" : ""}`}>
          <span className="dock-item">
            {middleIcon}
            <span>{middleText}</span>
          </span>
        </div>

        <div className="dock-group dock-right">
          <span className={`dock-item${globalLimitKbps > 0 ? " is-accent" : ""}`} title={limitText}>
            <Gauge size={13} aria-hidden="true" />
            <span>{limitText}</span>
          </span>
          <span className="dock-sep" aria-hidden="true" />
          <span className="dock-item" title={freeText}>
            <HardDrive size={13} aria-hidden="true" />
            <span>{freeText}</span>
          </span>
        </div>
      </div>
    </footer>
  );
}

export default ConnectionsDock;

import { useMemo, type ReactNode } from "react";
import { ArrowDownToLine, CircleCheck, CirclePause, Gauge, HardDrive, LoaderCircle } from "lucide-react";
import { useI18n } from "../i18n";
import { formatBandwidth, formatBytes } from "../lib/format";
import type { DownloadItem } from "../lib/types";

export interface StatusDockProps {
  downloads: DownloadItem[];
  globalLimitKbps: number;
  freeSpaceBytes: number | null;
}

/**
 * Slim persistent bottom bar for the main workspace: live active/queued counts,
 * remaining bytes for pending work, the global speed limit and free space on
 * the configured download drive.
 */
export function StatusDock({ downloads, globalLimitKbps, freeSpaceBytes }: StatusDockProps) {
  const { t } = useI18n();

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

  return (
    <footer className="status-dock" aria-label={t("dock.label")}>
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
    </footer>
  );
}

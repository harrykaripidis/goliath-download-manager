import type { ReactNode } from "react";
import { motion } from "motion/react";
import {
  Clock,
  FolderOpen,
  Layers,
  Pause,
  Play,
  RotateCcw,
  SquareArrowOutUpRight,
  StickyNote,
  TriangleAlert,
  X,
  Zap,
  Trash2,
} from "lucide-react";
import { useI18n } from "../i18n";
import { localizeDownloadError } from "../lib/errors";
import { formatBytes, formatDateTime, formatEta, formatPercent, formatSpeed, hostFromUrl } from "../lib/format";
import type { DownloadCommand, DownloadItem } from "../lib/types";
import { CategoryTile } from "./CategoryIcon";
import { ProgressBar } from "./ProgressBar";
import { StatusChip } from "./StatusChip";

function RowButton({
  label,
  onClick,
  tone = "default",
  children,
}: {
  label: string;
  onClick: () => void;
  tone?: "default" | "danger" | "accent";
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className={`row-btn${tone === "danger" ? " is-danger" : tone === "accent" ? " is-accent" : ""}`}
      aria-label={label}
      title={label}
      onClick={onClick}
    >
      {children}
    </button>
  );
}

export interface DownloadRowProps {
  item: DownloadItem;
  selected: boolean;
  onSelect: (id: string) => void;
  onCommand: (cmd: DownloadCommand, item: DownloadItem) => void;
}

export function DownloadRow({ item, selected, onSelect, onCommand }: DownloadRowProps) {
  const { t, lang } = useI18n();
  const units = { h: t("units.h"), m: t("units.m"), s: t("units.s") };
  const locale = lang === "el" ? "el-GR" : "en-US";
  const cmd = (c: DownloadCommand) => () => onCommand(c, item);

  const status = item.status;
  const knownSize = item.totalSize > 0;
  const pct = formatPercent(item.progress);
  const eta = formatEta(item.etaSeconds, units);
  const addedLabel = formatDateTime(item.createdAt, locale, {
    today: t("time.today"),
    yesterday: t("time.yesterday"),
  });
  const host = hostFromUrl(item.finalUrl ?? item.url);
  const errorText =
    status === "failed"
      ? localizeDownloadError(item.errorCode, item.error, t)
      : status === "paused" && item.errorCode === "interrupted"
        ? t("errors.interrupted")
        : null;
  const completedLabel = item.completedAt
    ? formatDateTime(item.completedAt, locale, { today: t("time.today"), yesterday: t("time.yesterday") })
    : null;
  const note = item.note?.trim() ?? "";

  return (
    <motion.li
      layout="position"
      className={`dl-item${selected ? " is-selected" : ""}`}
      initial={{ opacity: 0, y: 10 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, x: -14, scale: 0.98, transition: { duration: 0.16 } }}
      transition={{ type: "spring", stiffness: 420, damping: 34 }}
    >
      <div className="dl-row">
        <button
          type="button"
          className="dl-main"
          onClick={() => onSelect(item.id)}
          aria-label={`${item.filename} — ${t("row.details")}`}
          aria-current={selected ? "true" : undefined}
        >
          <CategoryTile category={item.category} size="md" />
          <span className="dl-body">
            <span className="dl-top">
              <span className="dl-name" title={item.filename}>
                {item.filename}
              </span>
              <StatusChip status={status} />
            </span>

            <span className="dl-meta">
              {host ? <span className="dl-host">{host}</span> : null}
              {host ? <span className="dl-dot" aria-hidden="true" /> : null}
              <span>{addedLabel}</span>
            </span>

            {note ? (
              <span className="dl-note" title={note}>
                <StickyNote size={12} aria-hidden="true" />
                <span className="dl-note-text">{note}</span>
              </span>
            ) : null}

            {status !== "completed" ? (
              <span className="dl-bar">
                <ProgressBar
                  item={item}
                  size="sm"
                  label={t("row.progressAria", { filename: item.filename })}
                />
              </span>
            ) : null}

            <span className="dl-stats">
              {status === "downloading" ? (
                <>
                  {knownSize ? <span className="stat stat-pct">{pct}</span> : null}
                  {item.speedBps > 0 ? (
                    <span className="stat stat-speed">
                      <Zap size={13} aria-hidden="true" />
                      {formatSpeed(item.speedBps)}
                    </span>
                  ) : item.downloaded === 0 ? (
                    <span className="stat stat-muted">{t("row.connecting")}</span>
                  ) : null}
                  {eta ? (
                    <span className="stat">
                      <Clock size={13} aria-hidden="true" />
                      {eta}
                    </span>
                  ) : null}
                  <span className="stat stat-size">
                    {knownSize
                      ? `${formatBytes(item.downloaded)} / ${formatBytes(item.totalSize)}`
                      : formatBytes(item.downloaded)}
                  </span>
                </>
              ) : null}

              {status === "paused" || status === "failed" ? (
                <>
                  {knownSize ? <span className="stat stat-pct">{pct}</span> : null}
                  <span className="stat stat-size">
                    {knownSize
                      ? `${formatBytes(item.downloaded)} / ${formatBytes(item.totalSize)}`
                      : formatBytes(item.downloaded)}
                  </span>
                  {item.segments.length > 1 ? (
                    <span className="stat">
                      <Layers size={13} aria-hidden="true" />
                      {t("row.segments", { count: item.segments.length })}
                    </span>
                  ) : null}
                </>
              ) : null}

              {status === "queued" ? <span className="stat stat-muted">{t("row.queuedHint")}</span> : null}
              {status === "cancelled" ? <span className="stat stat-muted">{t("row.cancelledHint")}</span> : null}

              {status === "completed" ? (
                <>
                  <span className="stat stat-size">{formatBytes(item.totalSize)}</span>
                  {completedLabel ? (
                    <span className="stat">
                      <Clock size={13} aria-hidden="true" />
                      {t("row.completedAt", { time: completedLabel })}
                    </span>
                  ) : null}
                </>
              ) : null}
            </span>

            {errorText ? (
              <span className={`dl-error${status === "paused" ? " is-info" : ""}`}>
                <TriangleAlert size={13} aria-hidden="true" />
                <span className="dl-error-text" title={errorText}>
                  {errorText}
                </span>
              </span>
            ) : null}
          </span>
        </button>

        <div className="dl-actions">
          {status === "downloading" ? (
            <>
              <RowButton label={t("row.pause")} onClick={cmd("pause")}>
                <Pause size={16} />
              </RowButton>
              <RowButton label={t("row.cancel")} tone="danger" onClick={cmd("cancel")}>
                <X size={16} />
              </RowButton>
              <RowButton label={t("row.showInFolder")} onClick={cmd("reveal")}>
                <FolderOpen size={16} />
              </RowButton>
            </>
          ) : null}

          {status === "queued" ? (
            <>
              <RowButton label={t("row.pause")} onClick={cmd("pause")}>
                <Pause size={16} />
              </RowButton>
              <RowButton label={t("row.cancel")} tone="danger" onClick={cmd("cancel")}>
                <X size={16} />
              </RowButton>
            </>
          ) : null}

          {status === "paused" ? (
            <>
              <RowButton label={t("row.resume")} tone="accent" onClick={cmd("resume")}>
                <Play size={16} />
              </RowButton>
              <RowButton label={t("row.cancel")} tone="danger" onClick={cmd("cancel")}>
                <X size={16} />
              </RowButton>
              <RowButton label={t("row.showInFolder")} onClick={cmd("reveal")}>
                <FolderOpen size={16} />
              </RowButton>
            </>
          ) : null}

          {status === "failed" ? (
            <>
              <RowButton label={t("row.retry")} tone="accent" onClick={cmd("retry")}>
                <RotateCcw size={16} />
              </RowButton>
              <RowButton label={t("row.remove")} tone="danger" onClick={cmd("remove")}>
                <Trash2 size={16} />
              </RowButton>
            </>
          ) : null}

          {status === "completed" ? (
            <>
              <RowButton label={t("row.openFile")} tone="accent" onClick={cmd("openFile")}>
                <SquareArrowOutUpRight size={16} />
              </RowButton>
              <RowButton label={t("row.showInFolder")} onClick={cmd("reveal")}>
                <FolderOpen size={16} />
              </RowButton>
              <RowButton label={t("row.remove")} tone="danger" onClick={cmd("remove")}>
                <Trash2 size={16} />
              </RowButton>
            </>
          ) : null}

          {status === "cancelled" ? (
            <>
              <RowButton label={t("row.start")} tone="accent" onClick={cmd("start")}>
                <Play size={16} />
              </RowButton>
              <RowButton label={t("row.remove")} tone="danger" onClick={cmd("remove")}>
                <Trash2 size={16} />
              </RowButton>
            </>
          ) : null}
        </div>
      </div>
    </motion.li>
  );
}

import { clamp } from "../lib/format";
import type { DownloadItem } from "../lib/types";

/**
 * The single overall progress bar for a download: one continuous track with a
 * single gradient fill that grows smoothly. While the size of an active
 * download is still unknown, the same bar shows an indeterminate shimmer.
 * Per-segment detail lives in the DetailPanel breakdown list, never here.
 */
export function ProgressBar({
  item,
  size = "md",
  label,
}: {
  item: DownloadItem;
  size?: "sm" | "md" | "lg";
  label?: string;
}) {
  const pct = clamp(item.progress, 0, 1);
  const unknown = item.totalSize <= 0;
  const indeterminate = item.status === "downloading" && unknown && item.segments.length === 0;

  return (
    <div
      className={["pbar", `pbar-${size}`, `is-${item.status}`, indeterminate ? "is-indeterminate" : ""]
        .filter(Boolean)
        .join(" ")}
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct * 100)}
      aria-label={label}
    >
      {indeterminate ? (
        <span className="pbar-indeterminate" />
      ) : (
        <span className="pbar-fill" style={{ width: `${pct * 100}%` }} />
      )}
    </div>
  );
}

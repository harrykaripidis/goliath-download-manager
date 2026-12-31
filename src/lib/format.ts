// Pure formatting helpers shared across the UI. All functions are total and
// safe to call with partial / unknown data coming from the backend.

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"] as const;

export interface DurationUnits {
  h: string;
  m: string;
  s: string;
}

export const DEFAULT_DURATION_UNITS: DurationUnits = { h: "h", m: "m", s: "s" };

/** Human readable byte size using binary units (1 KB = 1024 B). */
export function formatBytes(bytes: number, decimals?: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < BYTE_UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const digits = decimals ?? (unit === 0 ? 0 : value >= 100 ? 0 : value >= 10 ? 1 : 2);
  const rounded = Number(value.toFixed(Math.max(0, digits)));
  return `${rounded} ${BYTE_UNITS[unit]}`;
}

/** Split a byte amount into value + unit, useful for styled stat displays. */
export function splitBytes(bytes: number, decimals?: number): { value: string; unit: string } {
  const formatted = formatBytes(bytes, decimals);
  const idx = formatted.lastIndexOf(" ");
  return { value: formatted.slice(0, idx), unit: formatted.slice(idx + 1) };
}

/** Bytes per second → e.g. "12.4 MB/s". */
export function formatSpeed(bytesPerSecond: number, perSecond = "/s"): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return `0 B${perSecond}`;
  return `${formatBytes(bytesPerSecond)}${perSecond}`;
}

/**
 * Kilobits per second → compact bandwidth label ("2 Mbps", "3 Mbps",
 * "1.46 Mbps", "512 Kbps"). Used for per-download and global speed limits,
 * which are both stored in kilobits/sec.
 */
export function formatBandwidth(kbps: number): string {
  if (!Number.isFinite(kbps) || kbps <= 0) return "0 Kbps";
  if (kbps >= 1024) {
    const mbps = Number((kbps / 1024).toFixed(2));
    return `${mbps} Mbps`;
  }
  return `${Math.round(kbps)} Kbps`;
}

/** Compact duration such as "1h 24m", "3m 12s" or "45s". */
export function formatDuration(
  totalSeconds: number,
  units: DurationUnits = DEFAULT_DURATION_UNITS,
): string {
  if (!Number.isFinite(totalSeconds) || totalSeconds <= 0) return `0${units.s}`;
  const rounded = Math.round(totalSeconds);
  if (rounded < 60) return `${rounded}${units.s}`;
  const hours = Math.floor(rounded / 3600);
  const minutes = Math.floor((rounded % 3600) / 60);
  const seconds = rounded % 60;
  if (hours > 0) {
    return minutes > 0 ? `${hours}${units.h} ${minutes}${units.m}` : `${hours}${units.h}`;
  }
  return seconds > 0 ? `${minutes}${units.m} ${seconds}${units.s}` : `${minutes}${units.m}`;
}

/** ETA display; returns null when the remaining time is unknown. */
export function formatEta(
  seconds: number | null | undefined,
  units: DurationUnits = DEFAULT_DURATION_UNITS,
): string | null {
  if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return null;
  if (seconds > 0 && seconds < 1) return `<1${units.s}`;
  return formatDuration(seconds, units);
}

/** 0..1 progress → "42%". */
export function formatPercent(progress: number, decimals = 0): string {
  const p = Number.isFinite(progress) ? Math.min(1, Math.max(0, progress)) : 0;
  return `${(p * 100).toFixed(decimals)}%`;
}

/** Elapsed stopwatch style: 0:05, 12:34, 1:02:03. */
export function formatClock(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0:00";
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const mm = h > 0 ? String(m).padStart(2, "0") : String(m);
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function shortLocale(locale: string): string {
  return locale.toLowerCase().startsWith("el") ? "el-GR" : "en-US";
}

export interface DateTimeLabels {
  today: string;
  yesterday: string;
}

/** Context-aware date/time label: "Today · 14:32", "Yesterday · 09:10", "Dec 28 · 14:05". */
export function formatDateTime(
  timestamp: number,
  locale: string,
  labels?: DateTimeLabels,
  now: number = Date.now(),
): string {
  if (!Number.isFinite(timestamp) || timestamp <= 0) return "—";
  const loc = shortLocale(locale);
  const date = new Date(timestamp);
  const ref = new Date(now);
  const time = new Intl.DateTimeFormat(loc, { hour: "numeric", minute: "2-digit" }).format(date);
  const startOfDay = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const dayDiff = Math.round((startOfDay(ref) - startOfDay(date)) / 86_400_000);
  if (labels && dayDiff === 0) return `${labels.today} · ${time}`;
  if (labels && dayDiff === 1) return `${labels.yesterday} · ${time}`;
  const sameYear = date.getFullYear() === ref.getFullYear();
  const day = new Intl.DateTimeFormat(loc, {
    month: "short",
    day: "numeric",
    ...(sameYear ? {} : { year: "numeric" }),
  }).format(date);
  return `${day} · ${time}`;
}

/** Date only (for release publication dates etc.). */
export function formatDate(timestamp: number, locale: string): string {
  if (!Number.isFinite(timestamp) || timestamp <= 0) return "—";
  return new Intl.DateTimeFormat(shortLocale(locale), {
    year: "numeric",
    month: "short",
    day: "numeric",
  }).format(new Date(timestamp));
}

/** Relative time using Intl.RelativeTimeFormat ("2 minutes ago", "χθες"). */
export function formatRelativeTime(timestamp: number, locale: string, now: number = Date.now()): string {
  if (!Number.isFinite(timestamp) || timestamp <= 0) return "—";
  const rtf = new Intl.RelativeTimeFormat(shortLocale(locale), { numeric: "auto" });
  const diffSeconds = Math.round((timestamp - now) / 1000);
  const abs = Math.abs(diffSeconds);
  if (abs < 45) return rtf.format(0, "second");
  if (abs < 3600) return rtf.format(Math.round(diffSeconds / 60), "minute");
  if (abs < 86_400) return rtf.format(Math.round(diffSeconds / 3600), "hour");
  if (abs < 86_400 * 30) return rtf.format(Math.round(diffSeconds / 86_400), "day");
  if (abs < 86_400 * 365) return rtf.format(Math.round(diffSeconds / (86_400 * 30)), "month");
  return rtf.format(Math.round(diffSeconds / (86_400 * 365)), "year");
}

/** Extract a display host ("example.com") from a URL; falls back to the raw string. */
export function hostFromUrl(url: string | null | undefined): string {
  if (!url) return "";
  try {
    return new URL(url).hostname.replace(/^www\./i, "");
  } catch {
    return url.replace(/^https?:\/\//i, "").split("/")[0].replace(/^www\./i, "");
  }
}

export function basenameFromPath(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : path;
}

/**
 * Insert zero-width spaces after path separators so long URLs and file paths
 * wrap at folder boundaries inside narrow panels (copy still uses the raw text).
 */
export function breakablePath(value: string): string {
  return value.replace(/([\\/])/g, "$1\u200B");
}

/** Clamp helper used by numeric settings. */
export function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, value));
}

/** Round to a fixed number of decimals without floating point noise. */
export function roundTo(value: number, decimals: number): number {
  const factor = 10 ** decimals;
  return Math.round(value * factor) / factor;
}

// Maps backend error codes / raw English error strings to localized messages.
import type { TranslateFn } from "../i18n";

type ErrorKey =
  | "errors.network"
  | "errors.http_403"
  | "errors.http_404"
  | "errors.http_5xx"
  | "errors.timeout"
  | "errors.disk"
  | "errors.insufficient_space"
  | "errors.server_changed"
  | "errors.interrupted"
  | "errors.invalid_url"
  | "errors.cancelled"
  | "errors.probe_failed"
  | "errors.unknown"
  | "errors.browser_not_found"
  | "errors.capture_disabled"
  | "errors.checksum_mismatch"
  | "errors.update_check_failed"
  | "errors.update_manifest_invalid"
  | "errors.update_download_failed"
  | "errors.duplicate"
  | "errors.pauseForCategory"
  | "errors.notFound"
  | "errors.apply_failed";

export const ERROR_CODE_KEYS: Record<string, ErrorKey> = {
  network: "errors.network",
  http_403: "errors.http_403",
  http_404: "errors.http_404",
  http_5xx: "errors.http_5xx",
  timeout: "errors.timeout",
  disk: "errors.disk",
  insufficient_space: "errors.insufficient_space",
  server_changed: "errors.server_changed",
  interrupted: "errors.interrupted",
  invalid_url: "errors.invalid_url",
  cancelled: "errors.cancelled",
  probe_failed: "errors.probe_failed",
  unknown: "errors.unknown",
  browser_not_found: "errors.browser_not_found",
  capture_disabled: "errors.capture_disabled",
  checksum_mismatch: "errors.checksum_mismatch",
  update_check_failed: "errors.update_check_failed",
  update_manifest_invalid: "errors.update_manifest_invalid",
  duplicate: "errors.duplicate",
  not_found: "errors.notFound",
};

/** Extract a known error key from a raw error code or thrown backend message. */
export function errorKeyFor(raw: unknown): ErrorKey | null {
  if (raw == null) return null;
  let text: string;
  if (raw instanceof Error) text = raw.message;
  else if (typeof raw === "string") text = raw;
  else if (typeof raw === "object" && "message" in raw) text = String((raw as { message: unknown }).message ?? "");
  else text = String(raw);

  const trimmed = text.trim();
  if (!trimmed) return null;

  // Exact errorCode match (e.g. DownloadItem.errorCode).
  if (ERROR_CODE_KEYS[trimmed]) return ERROR_CODE_KEYS[trimmed];

  const lower = trimmed.toLowerCase();

  if (lower.includes("pause the download before changing its category") || lower.includes("pause_before_category")) {
    return "errors.pauseForCategory";
  }
  if (lower.includes("insufficient_space")) return "errors.insufficient_space";
  if (lower.includes("checksum_mismatch") || lower.includes("checksum")) return "errors.checksum_mismatch";
  if (lower.includes("capture_disabled")) return "errors.capture_disabled";
  if (lower.includes("browser_not_found")) return "errors.browser_not_found";
  if (lower.includes("update_manifest_invalid")) return "errors.update_manifest_invalid";
  if (lower.includes("update_check_failed")) return "errors.update_check_failed";
  if (lower.includes("update_download_failed")) return "errors.update_download_failed";
  if (lower.includes("invalid_url")) return "errors.invalid_url";
  if (lower.includes("not_found") || lower.includes("no such download")) return "errors.notFound";
  if (lower.startsWith("http_403") || lower.startsWith("http_404") || lower.startsWith("http_5")) {
    if (lower.startsWith("http_403")) return "errors.http_403";
    if (lower.startsWith("http_404")) return "errors.http_404";
    return "errors.http_5xx";
  }
  if (lower === "timeout" || lower.includes("timed out")) return "errors.timeout";
  if (lower === "network" || lower.includes("dns") || lower.includes("connection refused")) return "errors.network";
  return null;
}

/** Localize a known backend error; fall back to the backend detail or a generic message. */
export function localizeError(raw: unknown, t: TranslateFn): string {
  const key = errorKeyFor(raw);
  if (key) return t(key);
  const detail =
    raw instanceof Error ? raw.message : typeof raw === "string" ? raw : raw && typeof raw === "object" && "message" in raw ? String((raw as { message: unknown }).message) : "";
  return detail.trim() || t("errors.unknown");
}

/** Localize a failed download's errorCode + detail pair. */
export function localizeDownloadError(
  errorCode: string | null | undefined,
  detail: string | null | undefined,
  t: TranslateFn,
): string {
  if (errorCode) {
    const key = errorKeyFor(errorCode);
    if (key) return t(key);
  }
  if (detail && detail.trim()) return detail.trim();
  return t("errors.unknown");
}

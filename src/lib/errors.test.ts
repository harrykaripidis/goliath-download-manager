import { describe, expect, it } from "vitest";
import { translate } from "../i18n";
import { errorKeyFor, localizeDownloadError, localizeError } from "./errors";

const tEn = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) =>
  translate("en", key, params);
const tEl = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) =>
  translate("el", key, params);

describe("errorKeyFor", () => {
  it("maps exact backend error codes", () => {
    expect(errorKeyFor("http_403")).toBe("errors.http_403");
    expect(errorKeyFor("http_404")).toBe("errors.http_404");
    expect(errorKeyFor("http_5xx")).toBe("errors.http_5xx");
    expect(errorKeyFor("network")).toBe("errors.network");
    expect(errorKeyFor("timeout")).toBe("errors.timeout");
    expect(errorKeyFor("disk")).toBe("errors.disk");
    expect(errorKeyFor("insufficient_space")).toBe("errors.insufficient_space");
    expect(errorKeyFor("server_changed")).toBe("errors.server_changed");
    expect(errorKeyFor("interrupted")).toBe("errors.interrupted");
    expect(errorKeyFor("probe_failed")).toBe("errors.probe_failed");
    expect(errorKeyFor("invalid_url")).toBe("errors.invalid_url");
  });

  it("maps backend message fragments", () => {
    expect(errorKeyFor(new Error("Pause the download before changing its category"))).toBe("errors.pauseForCategory");
    expect(errorKeyFor("browser_not_found")).toBe("errors.browser_not_found");
    expect(errorKeyFor("capture_disabled")).toBe("errors.capture_disabled");
    expect(errorKeyFor("checksum_mismatch")).toBe("errors.checksum_mismatch");
    expect(errorKeyFor("update_check_failed: connection refused")).toBe("errors.update_check_failed");
    expect(errorKeyFor("update_manifest_invalid: missing assets")).toBe("errors.update_manifest_invalid");
    expect(errorKeyFor("insufficient_space: only 1.2 GB free")).toBe("errors.insufficient_space");
    expect(errorKeyFor("http_500")).toBe("errors.http_5xx");
  });

  it("returns null for unknown messages", () => {
    expect(errorKeyFor("some brand new backend failure")).toBeNull();
    expect(errorKeyFor("")).toBeNull();
    expect(errorKeyFor(null)).toBeNull();
  });
});

describe("localizeError", () => {
  it("localizes known codes in English and Greek", () => {
    expect(localizeError("http_404", tEn)).toBe(translate("en", "errors.http_404"));
    expect(localizeError("http_404", tEl)).toBe(translate("el", "errors.http_404"));
    expect(localizeError("pause the download before changing its category", tEl)).toBe(
      translate("el", "errors.pauseForCategory"),
    );
  });

  it("falls back to raw detail, then to the generic message", () => {
    expect(localizeError("unexpected server quirk", tEn)).toBe("unexpected server quirk");
    expect(localizeError("", tEn)).toBe(translate("en", "errors.unknown"));
    expect(localizeError(new Error(""), tEn)).toBe(translate("en", "errors.unknown"));
  });
});

describe("localizeDownloadError", () => {
  it("prefers the localized error code over raw detail", () => {
    expect(localizeDownloadError("network", "connection reset", tEn)).toBe(translate("en", "errors.network"));
  });

  it("localizes insufficient_space with the friendly summary, keeping the raw detail available separately", () => {
    const detail =
      "Not enough free space for 'movie.mkv': need 4.2 GB, only 1.1 GB available on C: in C:\\Users\\demo\\Downloads";
    expect(localizeDownloadError("insufficient_space", detail, tEn)).toBe(
      "Not enough free space on the destination drive. Change the download folder in Settings or free up space, then retry.",
    );
    expect(localizeDownloadError("insufficient_space", detail, tEl)).toBe(
      translate("el", "errors.insufficient_space"),
    );
    // The generic localizer maps the bare code too (e.g. thrown command errors).
    expect(localizeError("insufficient_space", tEn)).toBe(translate("en", "errors.insufficient_space"));
    // Without a known code the backend detail is still shown verbatim.
    expect(localizeDownloadError(null, detail, tEn)).toBe(detail);
  });

  it("uses detail when the code is unknown and generic when both are empty", () => {
    expect(localizeDownloadError("weird_code", "custom detail", tEn)).toBe("custom detail");
    expect(localizeDownloadError(null, null, tEn)).toBe(translate("en", "errors.unknown"));
  });
});

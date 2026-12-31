import { describe, expect, it } from "vitest";
import {
  basenameFromPath,
  breakablePath,
  clamp,
  formatBandwidth,
  formatBytes,
  formatClock,
  formatDate,
  formatDateTime,
  formatDuration,
  formatEta,
  formatPercent,
  formatRelativeTime,
  formatSpeed,
  hostFromUrl,
  roundTo,
  splitBytes,
} from "./format";

describe("formatBytes", () => {
  it("formats zero and invalid input", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(-5)).toBe("0 B");
    expect(formatBytes(Number.NaN)).toBe("0 B");
  });

  it("uses binary units with sensible precision", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1024)).toBe("1 KB");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(10 * 1024)).toBe("10 KB");
    expect(formatBytes(12.5 * 1024)).toBe("12.5 KB");
    expect(formatBytes(1024 * 1024)).toBe("1 MB");
    expect(formatBytes(248 * 1024 * 1024)).toBe("248 MB");
    expect(formatBytes(1.25 * 1024 ** 3)).toBe("1.25 GB");
    expect(formatBytes(1024 ** 4)).toBe("1 TB");
  });

  it("supports explicit decimals and trimming", () => {
    expect(formatBytes(1536, 2)).toBe("1.5 KB");
    expect(formatBytes(1234, 0)).toBe("1 KB");
  });

  it("splits value and unit", () => {
    expect(splitBytes(1536)).toEqual({ value: "1.5", unit: "KB" });
  });
});

describe("formatSpeed", () => {
  it("formats bytes per second", () => {
    expect(formatSpeed(0)).toBe("0 B/s");
    expect(formatSpeed(-10)).toBe("0 B/s");
    expect(formatSpeed(1024)).toBe("1 KB/s");
    expect(formatSpeed(12.4 * 1024 * 1024)).toBe("12.4 MB/s");
    expect(formatSpeed(1024, "/δευτ.")).toBe("1 KB/δευτ.");
  });
});

describe("formatBandwidth", () => {
  it("formats kilobit limits as Mbps when large enough", () => {
    expect(formatBandwidth(1024)).toBe("1 Mbps");
    expect(formatBandwidth(2048)).toBe("2 Mbps");
    expect(formatBandwidth(25600)).toBe("25 Mbps");
    expect(formatBandwidth(51200)).toBe("50 Mbps");
  });

  it("keeps fractional and sub-megabit values readable", () => {
    expect(formatBandwidth(3072)).toBe("3 Mbps");
    expect(formatBandwidth(1500)).toBe("1.46 Mbps");
    expect(formatBandwidth(512)).toBe("512 Kbps");
  });

  it("handles zero and invalid input", () => {
    expect(formatBandwidth(0)).toBe("0 Kbps");
    expect(formatBandwidth(-10)).toBe("0 Kbps");
    expect(formatBandwidth(Number.NaN)).toBe("0 Kbps");
  });
});

describe("formatDuration & formatEta", () => {
  const greek = { h: "ώ", m: "λ", s: "δ" };

  it("formats compact durations", () => {
    expect(formatDuration(0)).toBe("0s");
    expect(formatDuration(-4)).toBe("0s");
    expect(formatDuration(45)).toBe("45s");
    expect(formatDuration(60)).toBe("1m");
    expect(formatDuration(192)).toBe("3m 12s");
    expect(formatDuration(3600)).toBe("1h");
    expect(formatDuration(5040)).toBe("1h 24m");
  });

  it("localizes unit suffixes", () => {
    expect(formatDuration(192, greek)).toBe("3λ 12δ");
    expect(formatDuration(5040, greek)).toBe("1ώ 24λ");
  });

  it("handles unknown ETA values", () => {
    expect(formatEta(null)).toBeNull();
    expect(formatEta(undefined)).toBeNull();
    expect(formatEta(Number.POSITIVE_INFINITY)).toBeNull();
    expect(formatEta(0)).toBe("0s");
    expect(formatEta(0.4)).toBe("<1s");
    expect(formatEta(125)).toBe("2m 5s");
    expect(formatEta(0.4, greek)).toBe("<1δ");
  });
});

describe("percent & clock", () => {
  it("formats and clamps percentages", () => {
    expect(formatPercent(0)).toBe("0%");
    expect(formatPercent(0.465)).toBe("47%");
    expect(formatPercent(0.465, 1)).toBe("46.5%");
    expect(formatPercent(2)).toBe("100%");
    expect(formatPercent(Number.NaN)).toBe("0%");
  });

  it("formats stopwatch clocks", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(5000)).toBe("0:05");
    expect(formatClock(754_000)).toBe("12:34");
    expect(formatClock(3_723_000)).toBe("1:02:03");
  });
});

describe("URL, date & misc helpers", () => {
  it("extracts display hosts", () => {
    expect(hostFromUrl("https://www.example.com/path/file.zip")).toBe("example.com");
    expect(hostFromUrl("https://cdn.example.org:8080/a")).toBe("cdn.example.org");
    expect(hostFromUrl(null)).toBe("");
    expect(hostFromUrl("not a url")).toBe("not a url");
  });

  it("extracts basenames", () => {
    expect(basenameFromPath("C:\\Users\\demo\\Downloads\\file.zip")).toBe("file.zip");
    expect(basenameFromPath("/home/demo/file.zip")).toBe("file.zip");
  });

  it("inserts soft break opportunities after path separators", () => {
    const broken = breakablePath("C:\\Users\\demo\\Downloads\\file.zip");
    expect(broken).toContain("\\\u200B");
    expect(broken.replace(/\u200B/g, "")).toBe("C:\\Users\\demo\\Downloads\\file.zip");
    expect(breakablePath("https://example.com/a/b.zip")).toContain("/\u200B");
  });

  it("formats today's date label", () => {
    const now = new Date(2026, 11, 31, 15, 0, 0).getTime();
    const morning = new Date(2026, 11, 31, 9, 5, 0).getTime();
    const label = formatDateTime(morning, "en-US", { today: "Today", yesterday: "Yesterday" }, now);
    expect(label.startsWith("Today · ")).toBe(true);
    expect(formatDateTime(morning, "el-GR", { today: "Σήμερα", yesterday: "Χθες" }, now).startsWith("Σήμερα · ")).toBe(true);
  });

  it("formats relative time in both languages", () => {
    const now = Date.now();
    expect(formatRelativeTime(now - 5 * 60_000, "en-US", now)).toBe("5 minutes ago");
    expect(formatRelativeTime(now - 2 * 3_600_000, "en-US", now)).toBe("2 hours ago");
    expect(formatRelativeTime(now - 3 * 86_400_000, "el-GR", now)).toContain("πριν");
  });

  it("formats dates and handles invalid input", () => {
    expect(formatDate(Date.UTC(2026, 11, 20), "en-US")).toMatch(/2026/);
    expect(formatDate(Number.NaN, "en-US")).toBe("—");
  });

  it("clamps and rounds numbers", () => {
    expect(clamp(12, 0, 8)).toBe(8);
    expect(clamp(-3, 0, 8)).toBe(0);
    expect(clamp(Number.NaN, 2, 5)).toBe(2);
    expect(roundTo(0.1 + 0.2, 2)).toBe(0.3);
  });
});

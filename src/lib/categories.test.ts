import { describe, expect, it } from "vitest";
import {
  CATEGORIES,
  CATEGORY_EXTENSIONS,
  categoryFromExtension,
  categoryFromMime,
  getFileExtension,
  guessFilenameFromUrl,
  ruleMatches,
  sanitizeFilename,
  suggestCategory,
} from "./categories";
import type { CategoryRule } from "./types";

describe("category tables", () => {
  it("defines all seven categories with non-overlapping extensions", () => {
    expect(CATEGORIES).toEqual(["compressed", "programs", "documents", "videos", "audio", "images", "other"]);
    const seen = new Set<string>();
    for (const c of CATEGORIES) {
      for (const ext of CATEGORY_EXTENSIONS[c]) {
        expect(seen.has(ext), `duplicate extension ${ext}`).toBe(false);
        seen.add(ext);
      }
    }
  });

  it("maps extensions to the right category", () => {
    expect(categoryFromExtension("archive.TAR.GZ")).toBe("compressed");
    expect(categoryFromExtension("setup.exe")).toBe("programs");
    expect(categoryFromExtension("report.pdf")).toBe("documents");
    expect(categoryFromExtension("clip.mp4")).toBe("videos");
    expect(categoryFromExtension("song.flac")).toBe("audio");
    expect(categoryFromExtension("photo.jpeg")).toBe("images");
    expect(categoryFromExtension("weights.pt")).toBeNull();
  });

  it("extracts extensions from URLs with query strings and encoded names", () => {
    expect(getFileExtension("https://example.com/files/My%20Movie.MKV?token=abc")).toBe("mkv");
    expect(getFileExtension("https://example.com/download?file=test.zip")).toBeNull();
    expect(getFileExtension("file")).toBeNull();
    expect(getFileExtension(".gitignore")).toBeNull();
  });

  it("maps MIME types with fallbacks", () => {
    expect(categoryFromMime("application/zip")).toBe("compressed");
    expect(categoryFromMime("application/x-msdownload; charset=binary")).toBe("programs");
    expect(categoryFromMime("application/pdf")).toBe("documents");
    expect(categoryFromMime("text/plain")).toBe("documents");
    expect(categoryFromMime("video/webm")).toBe("videos");
    expect(categoryFromMime("audio/ogg")).toBe("audio");
    expect(categoryFromMime("image/avif")).toBe("images");
    expect(categoryFromMime("application/octet-stream")).toBeNull();
    expect(categoryFromMime(null)).toBeNull();
  });
});

describe("ruleMatches", () => {
  const target = { url: "https://cdn.Example.com/files/ubuntu-24.04.iso?dl=1", filename: "ubuntu-24.04.iso" };

  it("matches extension patterns with or without wildcard", () => {
    expect(ruleMatches(".iso", target)).toBe(true);
    expect(ruleMatches("*.iso", target)).toBe(true);
    expect(ruleMatches(".ISO", target)).toBe(true);
    expect(ruleMatches(".zip", target)).toBe(false);
  });

  it("matches domains with or without prefix, including subdomains", () => {
    expect(ruleMatches("domain:example.com", target)).toBe(true);
    expect(ruleMatches("example.com", target)).toBe(true);
    expect(ruleMatches("domain:cdn.example.com", target)).toBe(true);
    expect(ruleMatches("example.org", target)).toBe(false);
    expect(ruleMatches("ample.com", target)).toBe(false);
  });

  it("matches case-insensitive substrings of URL or filename", () => {
    expect(ruleMatches("UBUNTU", target)).toBe(true);
    expect(ruleMatches("24.04", target)).toBe(true);
    expect(ruleMatches("windows", target)).toBe(false);
    expect(ruleMatches("", target)).toBe(false);
  });

  it("matches file-like substrings against filenames", () => {
    expect(ruleMatches("setup", { filename: "MySetup.exe" })).toBe(true);
    expect(ruleMatches(".iso", { filename: "linux.iso" })).toBe(true);
    expect(ruleMatches(".iso", { url: "https://example.com/get?id=5" })).toBe(false);
  });
});

describe("suggestCategory", () => {
  const rules: CategoryRule[] = [
    { id: "1", pattern: "domain:github.com", category: "programs", enabled: true },
    { id: "2", pattern: ".zip", category: "other", enabled: false },
    { id: "3", pattern: ".zip", category: "documents", enabled: true },
  ];

  it("applies enabled rules first, in order", () => {
    expect(
      suggestCategory({ url: "https://github.com/org/tool.zip", filename: "tool.zip", rules }),
    ).toBe("programs");
    expect(
      suggestCategory({ url: "https://example.com/archive.zip", filename: "archive.zip", rules }),
    ).toBe("documents");
  });

  it("falls back to extension, then MIME, then other", () => {
    expect(suggestCategory({ url: "https://example.com/movie.mp4" })).toBe("videos");
    expect(suggestCategory({ url: "https://example.com/download?id=4", mimeType: "audio/mpeg" })).toBe("audio");
    expect(suggestCategory({ url: "https://example.com/download?id=4", mimeType: "application/octet-stream" })).toBe("other");
    expect(suggestCategory({ url: "https://example.com/download?id=4" })).toBe("other");
  });

  it("prefers filename extension over URL extension", () => {
    expect(suggestCategory({ url: "https://example.com/get?id=7", filename: "brochure.pdf" })).toBe("documents");
  });
});

describe("sanitizeFilename", () => {
  it("removes illegal characters and control codes", () => {
    expect(sanitizeFilename('bad<>:"/\\|?*name.txt')).toBe("bad_________name.txt");
    expect(sanitizeFilename("hello\u0000world\u001f.txt")).toBe("helloworld.txt");
  });

  it("trims trailing dots, spaces and collapses whitespace", () => {
    expect(sanitizeFilename("  my   file...  ")).toBe("my file");
    expect(sanitizeFilename("report.pdf. . ")).toBe("report.pdf");
  });

  it("escapes Windows reserved device names", () => {
    expect(sanitizeFilename("CON")).toBe("_CON");
    expect(sanitizeFilename("lpt1.txt")).toBe("_lpt1.txt");
    expect(sanitizeFilename("console.txt")).toBe("console.txt");
  });

  it("falls back for empty or dot-only names", () => {
    expect(sanitizeFilename("")).toBe("download.bin");
    expect(sanitizeFilename("..", "fallback.bin")).toBe("fallback.bin");
    expect(sanitizeFilename("   ")).toBe("download.bin");
  });

  it("caps length while preserving the extension", () => {
    const long = `${"a".repeat(300)}.tar.gz`;
    const out = sanitizeFilename(long);
    expect(out.length).toBeLessThanOrEqual(180);
    expect(out.endsWith(".gz")).toBe(true);
  });
});

describe("guessFilenameFromUrl", () => {
  it("returns decoded names with extensions only", () => {
    expect(guessFilenameFromUrl("https://example.com/files/My%20Report.pdf?x=1")).toBe("My Report.pdf");
    expect(guessFilenameFromUrl("https://example.com/download?id=1")).toBeNull();
    expect(guessFilenameFromUrl("https://example.com/")).toBeNull();
    expect(guessFilenameFromUrl("not a url")).toBeNull();
  });
});

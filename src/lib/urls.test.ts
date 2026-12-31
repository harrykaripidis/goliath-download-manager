import { describe, expect, it } from "vitest";
import { filenameFromUrl, isHttpUrl, normalizeUrl, parseUrlList } from "./urls";

describe("normalizeUrl", () => {
  it("accepts http and https URLs and strips fragments", () => {
    expect(normalizeUrl("https://example.com/file.zip#section")).toBe("https://example.com/file.zip");
    expect(normalizeUrl("http://example.com/a?b=1")).toBe("http://example.com/a?b=1");
  });

  it("adds https to bare domains", () => {
    expect(normalizeUrl("example.com/files/a.zip")).toBe("https://example.com/files/a.zip");
    expect(normalizeUrl("cdn.example.org:8080/a.iso")).toBe("https://cdn.example.org:8080/a.iso");
  });

  it("strips wrapping quotes, angle brackets and trailing punctuation", () => {
    expect(normalizeUrl("<https://example.com/file.zip>.")).toBe("https://example.com/file.zip");
    expect(normalizeUrl('"https://example.com/file.zip",')).toBe("https://example.com/file.zip");
    expect(normalizeUrl("https://example.com/file.zip);")).toBe("https://example.com/file.zip)");
  });

  it("rejects non-http schemes and malformed input", () => {
    expect(normalizeUrl("ftp://example.com/file.zip")).toBeNull();
    expect(normalizeUrl("javascript:alert(1)")).toBeNull();
    expect(normalizeUrl("mailto:someone@example.com")).toBeNull();
    expect(normalizeUrl("just some words")).toBeNull();
    expect(normalizeUrl("")).toBeNull();
    expect(normalizeUrl("https://")).toBeNull();
  });

  it("exposes an http(s) check helper", () => {
    expect(isHttpUrl("https://example.com")).toBe(true);
    expect(isHttpUrl("file:///c:/temp/a.zip")).toBe(false);
  });
});

describe("parseUrlList", () => {
  it("parses lines, skipping blanks and comments", () => {
    const result = parseUrlList(
      [
        "# my links",
        "https://example.com/a.zip",
        "",
        "  https://example.com/b.zip  ",
        "not a link",
        "https://example.com/a.zip",
      ].join("\n"),
    );
    expect(result.urls).toEqual(["https://example.com/a.zip", "https://example.com/b.zip"]);
    expect(result.invalid).toEqual(["not a link"]);
    expect(result.duplicates).toEqual(["https://example.com/a.zip"]);
    expect(result.total).toBe(4);
  });

  it("handles CRLF and empty input", () => {
    expect(parseUrlList("").urls).toEqual([]);
    expect(parseUrlList("https://example.com/a.zip\r\nhttps://example.com/b.zip").urls).toHaveLength(2);
  });
});

describe("filenameFromUrl", () => {
  it("decodes the last path segment", () => {
    expect(filenameFromUrl("https://example.com/files/My%20File.zip")).toBe("My File.zip");
    expect(filenameFromUrl("https://example.com/")).toBeNull();
  });
});

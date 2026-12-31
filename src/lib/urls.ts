// URL parsing / validation helpers for the Add Download dialog and mock backend.

export interface ParsedUrlList {
  /** Normalized, de-duplicated, valid http(s) URLs in input order. */
  urls: string[];
  /** Raw invalid lines (for validation hints). */
  invalid: string[];
  /** Normalized URLs that were skipped as duplicates. */
  duplicates: string[];
  /** Number of non-empty entries inspected. */
  total: number;
}

const DOMAIN_LIKE = /^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}(?::\d+)?(?:[/?#].*)?$/i;

/**
 * Turn one raw line into a normalized http(s) URL, or null when it can't be
 * interpreted as one. Bare domains such as "example.com/file.zip" are given
 * an https:// prefix for convenience.
 */
export function normalizeUrl(raw: string): string | null {
  let value = raw.trim();
  if (!value) return null;
  // Strip wrapping quotes / angle brackets and trailing sentence punctuation,
  // repeating so inputs like `<https://example.com/file.zip>.` unwrap fully.
  for (let pass = 0; pass < 4; pass += 1) {
    const next = value
      .replace(/^[<"'\u201C\u2018]+/, "")
      .replace(/[>"'\u201D\u2019]+$/, "")
      .replace(/[.,;:!?]+$/, "");
    if (next === value) break;
    value = next;
  }
  if (!value || /\s/.test(value)) return null;
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) {
    if (!DOMAIN_LIKE.test(value)) return null;
    value = `https://${value}`;
  }
  let parsed: URL;
  try {
    parsed = new URL(value);
  } catch {
    return null;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
  if (!parsed.hostname) return null;
  parsed.hash = "";
  return parsed.href;
}

export function isHttpUrl(value: string): boolean {
  return normalizeUrl(value) !== null;
}

/**
 * Parse a multiline textarea (one URL per line, blank lines and # comments
 * ignored) into valid unique URLs plus diagnostics.
 */
export function parseUrlList(text: string): ParsedUrlList {
  const seen = new Set<string>();
  const urls: string[] = [];
  const invalid: string[] = [];
  const duplicates: string[] = [];
  let total = 0;

  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    total += 1;
    const normalized = normalizeUrl(line);
    if (!normalized) {
      invalid.push(line);
      continue;
    }
    if (seen.has(normalized)) {
      duplicates.push(normalized);
      continue;
    }
    seen.add(normalized);
    urls.push(normalized);
  }

  return { urls, invalid, duplicates, total };
}

/** Guess a filename from a URL path (percent-decoded); null when not derivable. */
export function filenameFromUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    const segments = parsed.pathname.split("/").filter(Boolean);
    if (!segments.length) return null;
    const last = segments[segments.length - 1];
    try {
      return decodeURIComponent(last);
    } catch {
      return last;
    }
  } catch {
    return null;
  }
}

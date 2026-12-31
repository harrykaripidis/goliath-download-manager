import type { Category, CategoryRule } from "./types";

/** Ordered category ids (SPEC §7.3). */
export const CATEGORIES: Category[] = [
  "compressed",
  "programs",
  "documents",
  "videos",
  "audio",
  "images",
  "other",
];

export const DEFAULT_CATEGORY_FOLDERS: Record<Category, string> = {
  compressed: "Compressed",
  programs: "Programs",
  documents: "Documents",
  videos: "Videos",
  audio: "Audio",
  images: "Images",
  other: "Other",
};

/** Accent colour used for each category's icon tile and charts. */
export const CATEGORY_ACCENT: Record<Category, string> = {
  compressed: "#f59e0b",
  programs: "#818cf8",
  documents: "#38bdf8",
  videos: "#c084fc",
  audio: "#34d399",
  images: "#f472b6",
  other: "#94a3b8",
};

export const CATEGORY_EXTENSIONS: Record<Category, string[]> = {
  compressed: ["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "tgz", "iso", "cab", "zst", "lz4", "lzh", "arj"],
  programs: ["exe", "msi", "msix", "appx", "apk", "dmg", "pkg", "deb", "rpm", "appimage", "bat", "cmd", "com", "jar", "bin"],
  documents: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "odt", "ods", "odp", "csv", "epub", "mobi", "md", "json", "xml", "yaml", "yml"],
  videos: ["mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "ts", "3gp", "m2ts", "vob", "ogv"],
  audio: ["mp3", "wav", "flac", "aac", "ogg", "m4a", "wma", "opus", "aiff", "mid", "midi", "amr"],
  images: ["jpg", "jpeg", "png", "gif", "webp", "bmp", "tiff", "tif", "svg", "ico", "heic", "avif", "raw", "psd"],
  other: [],
};

const EXTENSION_LOOKUP: ReadonlyMap<string, Category> = (() => {
  const map = new Map<string, Category>();
  for (const category of CATEGORIES) {
    for (const ext of CATEGORY_EXTENSIONS[category]) {
      if (!map.has(ext)) map.set(ext, category);
    }
  }
  return map;
})();

export function isCategory(value: unknown): value is Category {
  return typeof value === "string" && (CATEGORIES as string[]).includes(value);
}

/** Lowercase extension without dot ("zip"), or null. Works with filenames and URLs. */
export function getFileExtension(input: string | null | undefined): string | null {
  if (!input) return null;
  let path = input.trim();
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(path)) {
    try {
      const url = new URL(path);
      path = decodeURIComponent(url.pathname);
    } catch {
      path = path.split(/[?#]/)[0];
    }
  } else {
    path = path.split(/[?#]/)[0];
  }
  const base = path.split(/[\\/]/).pop() ?? "";
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return null;
  const ext = base.slice(dot + 1).toLowerCase();
  return /^[a-z0-9]{1,12}$/.test(ext) ? ext : null;
}

/** Built-in extension mapping → category, or null when unknown. */
export function categoryFromExtension(input: string | null | undefined): Category | null {
  const ext = getFileExtension(input);
  if (!ext) return null;
  return EXTENSION_LOOKUP.get(ext) ?? null;
}

const MIME_EXACT: Record<string, Category> = {
  "application/zip": "compressed",
  "application/x-zip-compressed": "compressed",
  "application/x-zip": "compressed",
  "application/x-rar-compressed": "compressed",
  "application/vnd.rar": "compressed",
  "application/x-7z-compressed": "compressed",
  "application/gzip": "compressed",
  "application/x-gzip": "compressed",
  "application/x-tar": "compressed",
  "application/x-bzip2": "compressed",
  "application/x-xz": "compressed",
  "application/zstd": "compressed",
  "application/x-msdownload": "programs",
  "application/x-msdos-program": "programs",
  "application/x-ms-installer": "programs",
  "application/vnd.microsoft.portable-executable": "programs",
  "application/x-msi": "programs",
  "application/vnd.android.package-archive": "programs",
  "application/x-apple-diskimage": "programs",
  "application/x-debian-package": "programs",
  "application/x-rpm": "programs",
  "application/x-httpd-php": "programs",
  "application/java-archive": "programs",
  "application/pdf": "documents",
  "application/msword": "documents",
  "application/vnd.ms-excel": "documents",
  "application/vnd.ms-powerpoint": "documents",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document": "documents",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": "documents",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation": "documents",
  "application/rtf": "documents",
  "application/epub+zip": "documents",
  "application/json": "documents",
  "application/xml": "documents",
  "application/x-yaml": "documents",
  "application/yaml": "documents",
  "application/csv": "documents",
};

/** Common MIME types → category; falls back to null. */
export function categoryFromMime(mime: string | null | undefined): Category | null {
  if (!mime) return null;
  const type = mime.split(";")[0].trim().toLowerCase();
  if (!type) return null;
  if (MIME_EXACT[type]) return MIME_EXACT[type];
  if (type.startsWith("video/")) return "videos";
  if (type.startsWith("audio/")) return "audio";
  if (type.startsWith("image/")) return "images";
  if (type.startsWith("text/")) return "documents";
  return null;
}

const BARE_DOMAIN = /^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$/i;

function hostOf(url: string | null | undefined): string {
  if (!url) return "";
  try {
    return new URL(url).hostname.toLowerCase().replace(/\.$/, "");
  } catch {
    return "";
  }
}

function hostMatches(host: string, domain: string): boolean {
  if (!host) return false;
  const h = host.replace(/^www\./, "");
  const d = domain.toLowerCase().replace(/^www\./, "").replace(/^\*\./, "").replace(/^\.+|\.+$/g, "");
  if (!d) return false;
  return h === d || h.endsWith(`.${d}`);
}

/**
 * Evaluate a custom rule pattern (SPEC §7.3):
 *  - ".zip" / "*.zip"      → filename / URL path extension
 *  - "domain:example.com"  → host suffix (bare "example.com" behaves the same)
 *  - anything else         → case-insensitive substring of URL or filename
 */
export function ruleMatches(
  pattern: string,
  target: { url?: string | null; filename?: string | null },
): boolean {
  const raw = pattern.trim();
  if (!raw) return false;
  const url = target.url ?? "";
  const filename = target.filename ?? "";

  if (/^domain:/i.test(raw)) {
    const domain = raw.slice(raw.indexOf(":") + 1).trim();
    return hostMatches(hostOf(url), domain);
  }

  if (raw.startsWith("*.") || raw.startsWith(".")) {
    const ext = raw.replace(/^\*?\./, "").toLowerCase();
    if (!ext || ext.includes("/") || ext.includes("\\") || /\s/.test(ext)) return false;
    const suffix = `.${ext}`;
    const cleanFilename = filename.toLowerCase();
    if (cleanFilename.endsWith(suffix)) return true;
    let pathname = "";
    try {
      pathname = decodeURIComponent(new URL(url).pathname).toLowerCase();
    } catch {
      pathname = url.split(/[?#]/)[0].toLowerCase();
    }
    return pathname.endsWith(suffix);
  }

  if (BARE_DOMAIN.test(raw)) {
    return hostMatches(hostOf(url), raw);
  }

  // A pattern containing only a dot-extension without wildcard is handled above;
  // everything else is a substring match.
  const needle = raw.toLowerCase();
  return url.toLowerCase().includes(needle) || filename.toLowerCase().includes(needle);
}

export interface SuggestCategoryInput {
  url: string;
  filename?: string | null;
  mimeType?: string | null;
  rules?: CategoryRule[];
}

/**
 * Resolve a category automatically: enabled custom rules in order, then the
 * built-in extension map, then MIME fallbacks, then "other".
 */
export function suggestCategory(input: SuggestCategoryInput): Category {
  const { url, filename, mimeType, rules } = input;
  if (rules) {
    for (const rule of rules) {
      if (!rule.enabled) continue;
      if (!isCategory(rule.category)) continue;
      if (ruleMatches(rule.pattern, { url, filename })) return rule.category;
    }
  }
  const fromName = categoryFromExtension(filename) ?? categoryFromExtension(url);
  if (fromName) return fromName;
  const fromMime = categoryFromMime(mimeType);
  if (fromMime) return fromMime;
  return "other";
}

/** Derive a safe display/estimate name for a URL. */
export function guessFilenameFromUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    const segments = parsed.pathname.split("/").filter(Boolean);
    if (!segments.length) return null;
    const last = segments[segments.length - 1];
    let decoded = last;
    try {
      decoded = decodeURIComponent(last);
    } catch {
      /* keep raw */
    }
    if (!/\.[a-z0-9]{1,8}$/i.test(decoded)) return null;
    return decoded;
  } catch {
    return null;
  }
}

const WINDOWS_RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;
const MAX_FILENAME_LENGTH = 180;

/**
 * Make a filename safe for Windows (and every other OS): strips control
 * characters and illegal symbols, removes trailing dots/spaces, escapes
 * reserved device names and caps the length while keeping the extension.
 */
export function sanitizeFilename(input: string, fallback = "download.bin"): string {
  let name = (input ?? "")
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .replace(/[<>:"/\\|?*]/g, "_")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/[. ]+$/g, "");

  if (!name || /^\.+$/.test(name)) return fallback;

  const dot = name.lastIndexOf(".");
  const base = dot > 0 ? name.slice(0, dot) : name;
  if (WINDOWS_RESERVED.test(base.trim()) || WINDOWS_RESERVED.test(base.trim().replace(/[. ]+$/, ""))) {
    name = `_${name}`;
  }

  if (name.length > MAX_FILENAME_LENGTH) {
    const dot2 = name.lastIndexOf(".");
    const maybeExt = dot2 > 0 ? name.slice(dot2) : "";
    const keepExt = maybeExt.length > 1 && maybeExt.length <= 40 ? maybeExt : "";
    const stem = keepExt ? name.slice(0, -keepExt.length) : name;
    const maxStem = MAX_FILENAME_LENGTH - keepExt.length;
    name = `${stem.slice(0, maxStem).replace(/[. ]+$/g, "")}${keepExt}`;
  }
  return name || fallback;
}

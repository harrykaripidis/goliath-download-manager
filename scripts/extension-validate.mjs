/*
 * Goliath Download Manager — extension manifest / package validation.
 * Shared by scripts/build-extensions.mjs (hard failures) and
 * tests/extensions.test.mjs (assertions).
 */
import { existsSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import {
  CHROME_MANIFEST_KEY,
  CHROME_PINNED_ID,
  EXTENSION_NAME,
  EXTENSION_VERSION,
  FIREFOX_ADDON_ID,
  NATIVE_HOST_NAME,
  computeChromeExtensionId
} from "./extension-id.mjs";

export const SHARED_BROWSER_FILES = [
  "background.js",
  "common.js",
  "detection.js",
  "popup.html",
  "popup.css",
  "popup.js"
];

export const ICON_SIZES = [16, 32, 48, 128];

export const CHROME_API_PERMISSIONS = [
  "nativeMessaging",
  "downloads",
  "cookies",
  "storage",
  "webRequest",
  "contextMenus",
  "notifications",
  "tabs"
];

export const FIREFOX_API_PERMISSIONS = [
  "nativeMessaging",
  "downloads",
  "cookies",
  "storage",
  "webRequest",
  "tabs",
  "notifications",
  "menus"
];

export const CHROME_HOST_PERMISSIONS = ["http://*/*", "https://*/*"];
export const FIREFOX_HOST_PERMISSIONS = ["<all_urls>"];

export const FIREFOX_BACKGROUND_SCRIPTS = ["common.js", "detection.js", "background.js"];

const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

export function isPngBuffer(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input || []);
  return (
    buf.length >= 24 &&
    buf.subarray(0, 8).equals(PNG_SIGNATURE) &&
    buf.subarray(12, 16).toString("ascii") === "IHDR"
  );
}

export function pngDimensions(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input || []);
  if (!isPngBuffer(buf)) {
    return null;
  }
  return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
}

function sameSet(actual, expected) {
  if (!Array.isArray(actual) || actual.length !== expected.length) {
    return false;
  }
  const set = new Set(actual);
  return set.size === expected.length && expected.every((item) => set.has(item));
}

function sameOrdered(actual, expected) {
  return Array.isArray(actual) && actual.length === expected.length && expected.every((item, index) => actual[index] === item);
}

function looksLikeHostPattern(value) {
  return typeof value === "string" && (value === "<all_urls>" || /:\/\/|\/\*/.test(value) || value.startsWith("*."));
}

function checkIconMap(map, label, add) {
  if (!map || typeof map !== "object" || Array.isArray(map)) {
    add(false, `${label} must map sizes 16, 32, 48 and 128 to PNG files`);
    return;
  }
  for (const size of ICON_SIZES) {
    add(typeof map[String(size)] === "string" && map[String(size)].length > 0, `${label} must define size ${size}`);
  }
}

function checkAction(action, add) {
  add(Boolean(action) && typeof action === "object", "action must be defined (toolbar popup)");
  if (!action || typeof action !== "object") {
    return;
  }
  add(action.default_popup === "popup.html", 'action.default_popup must be "popup.html"');
  add(typeof action.default_title === "string" && action.default_title.trim().length > 0, "action.default_title must be a non-empty string");
  checkIconMap(action.default_icon, "action.default_icon", add);
}

/** Validate the Chrome MV3 manifest. Returns an array of human-readable errors. */
export function validateChromeManifest(manifest) {
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    return ["Chrome manifest must be a JSON object"];
  }
  const errors = [];
  const add = (condition, message) => {
    if (!condition) {
      errors.push(message);
    }
  };

  add(manifest.manifest_version === 3, "manifest_version must be 3");
  add(manifest.name === EXTENSION_NAME, `name must be "${EXTENSION_NAME}"`);
  add(manifest.version === EXTENSION_VERSION, `version must be "${EXTENSION_VERSION}"`);
  add(typeof manifest.description === "string" && manifest.description.trim().length > 0, "description must be a non-empty string");

  add(manifest.key === CHROME_MANIFEST_KEY, "key must exactly match the pinned base64 DER SPKI key from docs/SPEC.md");
  if (typeof manifest.key === "string") {
    try {
      const id = computeChromeExtensionId(manifest.key);
      add(id === CHROME_PINNED_ID, `key derives Chrome extension ID ${id}, expected pinned ID ${CHROME_PINNED_ID}`);
    } catch (err) {
      errors.push(`key is invalid: ${err.message}`);
    }
  }

  checkIconMap(manifest.icons, "icons", add);
  checkAction(manifest.action, add);

  const background = manifest.background;
  add(Boolean(background) && typeof background === "object", "background must be defined");
  if (background && typeof background === "object") {
    add(background.service_worker === "background.js", 'background.service_worker must be "background.js"');
    add(background.type === undefined, "background.type must be omitted (classic service worker, no module needed)");
    add(background.scripts === undefined && background.page === undefined, "background must use service_worker only (no scripts/page)");
  }

  add(Array.isArray(manifest.permissions), "permissions must be an array");
  if (Array.isArray(manifest.permissions)) {
    for (const permission of CHROME_API_PERMISSIONS) {
      add(manifest.permissions.includes(permission), `permissions must include "${permission}"`);
    }
    const unexpected = manifest.permissions.filter((permission) => !CHROME_API_PERMISSIONS.includes(permission));
    add(unexpected.length === 0, `permissions contains unexpected entries (host patterns belong in host_permissions): ${unexpected.join(", ")}`);
    add(!manifest.permissions.includes("menus"), 'Chrome manifest must use "contextMenus", not "menus"');
  }
  add(
    sameSet(manifest.host_permissions, CHROME_HOST_PERMISSIONS),
    `host_permissions must be exactly ${JSON.stringify(CHROME_HOST_PERMISSIONS)}`
  );

  return errors;
}

/** Validate the Firefox MV3 manifest. Returns an array of human-readable errors. */
export function validateFirefoxManifest(manifest) {
  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    return ["Firefox manifest must be a JSON object"];
  }
  const errors = [];
  const add = (condition, message) => {
    if (!condition) {
      errors.push(message);
    }
  };

  add(manifest.manifest_version === 3, "manifest_version must be 3");
  add(manifest.name === EXTENSION_NAME, `name must be "${EXTENSION_NAME}"`);
  add(manifest.version === EXTENSION_VERSION, `version must be "${EXTENSION_VERSION}"`);
  add(typeof manifest.description === "string" && manifest.description.trim().length > 0, "description must be a non-empty string");
  add(manifest.key === undefined, "Firefox manifest must not contain the Chrome manifest key");

  const gecko = manifest.browser_specific_settings && manifest.browser_specific_settings.gecko;
  add(Boolean(gecko) && typeof gecko === "object", "browser_specific_settings.gecko must be defined");
  if (gecko && typeof gecko === "object") {
    add(gecko.id === FIREFOX_ADDON_ID, `browser_specific_settings.gecko.id must be "${FIREFOX_ADDON_ID}"`);
    add(gecko.strict_min_version === "115.0", 'browser_specific_settings.gecko.strict_min_version must be "115.0"');
  }

  checkIconMap(manifest.icons, "icons", add);
  checkAction(manifest.action, add);
  add(manifest.browser_action === undefined, "Firefox MV3 must use action, not browser_action");
  add(manifest.page_action === undefined, "Firefox MV3 must not use page_action");

  const background = manifest.background;
  add(Boolean(background) && typeof background === "object", "background must be defined");
  if (background && typeof background === "object") {
    add(
      sameOrdered(background.scripts, FIREFOX_BACKGROUND_SCRIPTS),
      `background.scripts must be exactly ${JSON.stringify(FIREFOX_BACKGROUND_SCRIPTS)} (classic scripts, background.js last)`
    );
    add(background.service_worker === undefined, "Firefox manifest must not use background.service_worker");
    add(background.page === undefined, "Firefox manifest must use background.scripts (no background.page)");
    add(background.type === undefined, "background.type must be omitted (classic scripts, no modules)");
  }

  add(Array.isArray(manifest.permissions), "permissions must be an array");
  if (Array.isArray(manifest.permissions)) {
    for (const permission of FIREFOX_API_PERMISSIONS) {
      add(manifest.permissions.includes(permission), `permissions must include "${permission}"`);
    }
    const unexpected = manifest.permissions.filter((permission) => !FIREFOX_API_PERMISSIONS.includes(permission));
    add(unexpected.length === 0, `permissions contains unexpected entries: ${unexpected.join(", ")}`);
    const hostLike = manifest.permissions.filter(looksLikeHostPattern);
    add(hostLike.length === 0, `Firefox MV3 host permissions belong in host_permissions, not permissions: ${hostLike.join(", ")}`);
    add(!manifest.permissions.includes("contextMenus"), 'Firefox manifest must use "menus", not "contextMenus"');
  }
  add(
    sameSet(manifest.host_permissions, FIREFOX_HOST_PERMISSIONS),
    `host_permissions must be exactly ${JSON.stringify(FIREFOX_HOST_PERMISSIONS)} (MV3 host permissions; Firefox grants them on install / via the popup prompt)`
  );

  return errors;
}

/** Validate popup.html: no inline scripts/handlers, no remote resources, referenced local files exist. */
export function validatePopupHtml(html, dir) {
  const errors = [];
  const add = (condition, message) => {
    if (!condition) {
      errors.push(message);
    }
  };
  const dirRoot = path.resolve(dir);

  const scriptRe = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  let match;
  while ((match = scriptRe.exec(html))) {
    const attrs = match[1];
    const body = match[2];
    const srcMatch = /\bsrc\s*=\s*["']([^"']+)["']/i.exec(attrs);
    add(Boolean(srcMatch), "popup.html contains an inline <script> (MV3 CSP forbids inline scripts)");
    add(body.trim() === "", "popup.html <script> tags must not contain inline code");
    if (srcMatch) {
      checkLocalRef(srcMatch[1], dirRoot, "script src", add);
    }
  }

  add(!/(?:src|href)\s*=\s*["'](?:https?:)?\/\//i.test(html), "popup.html must not reference remote resources");

  const tagRe = /<[a-zA-Z][^>]*>/g;
  while ((match = tagRe.exec(html))) {
    const tag = match[0];
    const handler = /\son[a-z]+\s*=/i.exec(tag);
    add(!handler, `popup.html contains an inline event handler attribute (${handler ? handler[0].trim() : ""})`);
    const refRe = /\b(?:src|href)\s*=\s*["']([^"']+)["']/gi;
    let ref;
    while ((ref = refRe.exec(tag))) {
      checkLocalRef(ref[1], dirRoot, "resource reference", add);
    }
  }
  return errors;
}

function checkLocalRef(ref, dirRoot, label, add) {
  const clean = ref.split(/[?#]/)[0];
  const isLocalRelative = clean.length > 0 && !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(clean) && !clean.startsWith("//") && !clean.startsWith("/");
  add(isLocalRelative, `${label} "${ref}" must be a local relative path`);
  if (!isLocalRelative) {
    return;
  }
  const resolved = path.resolve(dirRoot, clean);
  add(resolved.startsWith(dirRoot + path.sep), `${label} "${ref}" escapes the extension directory`);
  add(existsSync(resolved) && statSync(resolved).isFile(), `${label} "${ref}" does not exist`);
}

/**
 * Validate a complete extension directory (manifest, files, icons, popup).
 * Returns { errors: string[], manifest: object|null }.
 */
export function validateExtensionDirectory(kind, dir) {
  const errors = [];
  const add = (condition, message) => {
    if (!condition) {
      errors.push(message);
    }
  };
  const manifestPath = path.join(dir, "manifest.json");
  if (!existsSync(manifestPath)) {
    return { errors: [`${kind}: manifest.json is missing in ${dir}`], manifest: null };
  }
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
  } catch (err) {
    return { errors: [`${kind}: manifest.json is not valid JSON (${err.message})`], manifest: null };
  }

  const manifestErrors = kind === "chrome" ? validateChromeManifest(manifest) : validateFirefoxManifest(manifest);
  errors.push(...manifestErrors.map((message) => `${kind}: ${message}`));
  if (!manifest || typeof manifest !== "object") {
    return { errors, manifest: null };
  }

  // Icon files from both manifest.icons and action.default_icon.
  const iconRefs = new Set();
  for (const map of [manifest.icons, manifest.action && manifest.action.default_icon]) {
    if (map && typeof map === "object") {
      for (const size of ICON_SIZES) {
        if (typeof map[String(size)] === "string") {
          iconRefs.add(map[String(size)]);
        }
      }
    }
  }
  for (const ref of iconRefs) {
    const file = path.join(dir, ref);
    if (!existsSync(file)) {
      errors.push(`${kind}: icon file missing: ${ref}`);
      continue;
    }
    const dims = pngDimensions(readFileSync(file));
    if (!dims) {
      errors.push(`${kind}: ${ref} is not a valid PNG`);
    } else if (dims.width < 1 || dims.height < 1) {
      errors.push(`${kind}: ${ref} has invalid dimensions`);
    } else if (dims.width !== dims.height) {
      errors.push(`${kind}: ${ref} must be square (got ${dims.width}x${dims.height})`);
    }
  }

  // Background & shared scripts.
  const background = manifest.background && typeof manifest.background === "object" ? manifest.background : {};
  const backgroundFiles = [];
  if (typeof background.service_worker === "string") {
    backgroundFiles.push(background.service_worker);
  }
  if (Array.isArray(background.scripts)) {
    for (const script of background.scripts) {
      if (typeof script === "string") {
        backgroundFiles.push(script);
      }
    }
  }
  add(backgroundFiles.includes("background.js"), `${kind}: background.js must be loaded by the manifest`);
  for (const ref of backgroundFiles) {
    const file = path.join(dir, ref);
    add(existsSync(file) && statSync(file).isFile(), `${kind}: background file missing: ${ref}`);
  }
  for (const name of SHARED_BROWSER_FILES) {
    const file = path.join(dir, name);
    add(existsSync(file) && statSync(file).isFile(), `${kind}: required file missing: ${name}`);
  }

  // Popup.
  const popupRef = manifest.action && manifest.action.default_popup;
  if (typeof popupRef === "string") {
    const popupPath = path.join(dir, popupRef);
    if (!existsSync(popupPath)) {
      errors.push(`${kind}: popup missing: ${popupRef}`);
    } else {
      for (const message of validatePopupHtml(readFileSync(popupPath, "utf8"), dir)) {
        errors.push(`${kind}: ${message}`);
      }
    }
  }

  const cssPath = path.join(dir, "popup.css");
  if (existsSync(cssPath)) {
    const css = readFileSync(cssPath, "utf8");
    add(!/@import\b/i.test(css), `${kind}: popup.css must not use @import`);
    add(!/url\(\s*["']?(?:https?:)?\/\//i.test(css), `${kind}: popup.css must not reference remote URLs`);
  }

  const commonPath = path.join(dir, "common.js");
  if (existsSync(commonPath)) {
    const common = readFileSync(commonPath, "utf8");
    add(common.includes(`"${NATIVE_HOST_NAME}"`), `${kind}: common.js must define NATIVE_HOST "${NATIVE_HOST_NAME}"`);
  }

  return { errors, manifest };
}

/** Files that make up a packaged extension (relative to the browser directory). */
export function packageFileList(manifest) {
  const icons = new Set();
  if (manifest && manifest.icons && typeof manifest.icons === "object") {
    for (const size of ICON_SIZES) {
      if (typeof manifest.icons[String(size)] === "string") {
        icons.add(manifest.icons[String(size)]);
      }
    }
  } else {
    for (const size of ICON_SIZES) {
      icons.add(`icons/icon${size}.png`);
    }
  }
  return ["manifest.json", ...[...SHARED_BROWSER_FILES, ...icons].sort()];
}

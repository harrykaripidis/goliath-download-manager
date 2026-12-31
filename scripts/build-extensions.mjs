#!/usr/bin/env node
/*
 * Goliath Download Manager — browser extensions build script.
 *
 *   1. Syncs the shared sources (extensions/shared/*.js|html|css) and manifests
 *      into extensions/chrome and extensions/firefox.
 *   2. Copies icons from assets/extension/icon{16,32,48,128}.png when branding
 *      has produced them, otherwise keeps the bundled fallback icons.
 *   3. Validates both manifests (structure, permissions, MV3 rules, referenced
 *      files, popup CSP rules, JS syntax) and verifies that the Chrome manifest
 *      key derives the pinned extension ID.
 *   4. Packages deterministic archives into extensions/dist:
 *        goliath-chrome-1.0.0.zip
 *        goliath-firefox-1.0.0.zip
 *        goliath-firefox-1.0.0.xpi
 *   5. Runs tests/extensions.test.mjs (unless --skip-tests).
 *
 * Flags: --skip-tests   skip the Node test run
 *        --check        sync + validate only (no packaging, no tests)
 *
 * Works on Windows and POSIX with plain Node built-ins (no external zip tool).
 */
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  CHROME_PINNED_ID,
  EXTENSION_VERSION,
  FIREFOX_ADDON_ID,
  computeChromeExtensionId
} from "./extension-id.mjs";
import { createZip, readZipEntries } from "./extension-zip.mjs";
import {
  ICON_SIZES,
  SHARED_BROWSER_FILES,
  isPngBuffer,
  packageFileList,
  pngDimensions,
  validateChromeManifest,
  validateExtensionDirectory,
  validateFirefoxManifest
} from "./extension-validate.mjs";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(SCRIPT_DIR, "..");
const EXT_ROOT = path.join(ROOT, "extensions");
const SHARED_DIR = path.join(EXT_ROOT, "shared");
const ASSETS_ICON_DIR = path.join(ROOT, "assets", "extension");
const FALLBACK_ICON_DIR = path.join(SHARED_DIR, "icons", "fallback");
const DIST_DIR = path.join(EXT_ROOT, "dist");
const TEST_FILE = path.join(ROOT, "tests", "extensions.test.mjs");

const BROWSERS = [
  { kind: "chrome", label: "Chrome", manifestSource: "manifest.chrome.json" },
  { kind: "firefox", label: "Firefox", manifestSource: "manifest.firefox.json" }
];

const argv = new Set(process.argv.slice(2));
const SKIP_TESTS = argv.has("--skip-tests");
const CHECK_ONLY = argv.has("--check");

class BuildError extends Error {}

function fail(message) {
  throw new BuildError(message);
}

function log(message) {
  console.log(`[extensions] ${message}`);
}

function rel(file) {
  return path.relative(ROOT, file).replace(/\\/g, "/");
}

function sha256(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function readPng(file) {
  if (!existsSync(file)) {
    fail(`PNG file is missing: ${rel(file)}`);
  }
  const buffer = readFileSync(file);
  if (!isPngBuffer(buffer)) {
    fail(`${rel(file)} is not a valid PNG file`);
  }
  const dims = pngDimensions(buffer);
  if (!dims || dims.width < 1 || dims.height < 1) {
    fail(`${rel(file)} has invalid PNG dimensions`);
  }
  return { buffer, dims };
}

function pickIconSource(size) {
  const asset = path.join(ASSETS_ICON_DIR, `icon${size}.png`);
  if (existsSync(asset)) {
    return { file: asset, origin: "assets/extension", fromBranding: true };
  }
  const fallback = path.join(FALLBACK_ICON_DIR, `icon${size}.png`);
  if (existsSync(fallback)) {
    return { file: fallback, origin: "extensions/shared/icons/fallback", fromBranding: false };
  }
  fail(`No icon source for size ${size}: expected ${rel(asset)} or ${rel(fallback)}`);
}

function syncExtension(target) {
  const outDir = path.join(EXT_ROOT, target.kind);
  mkdirSync(path.join(outDir, "icons"), { recursive: true });

  for (const file of SHARED_BROWSER_FILES) {
    const source = path.join(SHARED_DIR, file);
    if (!existsSync(source)) {
      fail(`Missing shared source file: ${rel(source)}`);
    }
    copyFileSync(source, path.join(outDir, file));
  }

  const manifestSource = path.join(SHARED_DIR, target.manifestSource);
  if (!existsSync(manifestSource)) {
    fail(`Missing manifest source: ${rel(manifestSource)}`);
  }
  copyFileSync(manifestSource, path.join(outDir, "manifest.json"));

  const iconOrigins = new Set();
  for (const size of ICON_SIZES) {
    const source = pickIconSource(size);
    const { dims } = readPng(source.file);
    if (dims.width !== dims.height) {
      fail(`${rel(source.file)} must be square (got ${dims.width}x${dims.height})`);
    }
    if (dims.width !== size) {
      log(`warning: ${rel(source.file)} is ${dims.width}x${dims.height}, expected ${size}x${size}; copying as icons/icon${size}.png`);
    }
    copyFileSync(source.file, path.join(outDir, "icons", `icon${size}.png`));
    iconOrigins.add(source.origin);
  }

  log(`synced ${target.label} extension -> ${rel(outDir)} (icons: ${Array.from(iconOrigins).join(", ")})`);
}

function verifySyncedCopies(target) {
  const outDir = path.join(EXT_ROOT, target.kind);
  for (const file of SHARED_BROWSER_FILES) {
    const source = readFileSync(path.join(SHARED_DIR, file));
    const copy = readFileSync(path.join(outDir, file));
    if (!source.equals(copy)) {
      fail(`${target.kind}/${file} differs from extensions/shared/${file} after sync`);
    }
  }
  const manifestSource = readFileSync(path.join(SHARED_DIR, target.manifestSource));
  const manifestCopy = readFileSync(path.join(outDir, "manifest.json"));
  if (!manifestSource.equals(manifestCopy)) {
    fail(`${target.kind}/manifest.json differs from extensions/shared/${target.manifestSource} after sync`);
  }
}

function checkJsSyntax(files, label) {
  for (const file of files) {
    if (!file.endsWith(".js")) continue;
    const result = spawnSync(process.execPath, ["--check", file], { encoding: "utf8" });
    if (result.status !== 0) {
      fail(`${label}: JavaScript syntax error in ${rel(file)}:\n${(result.stderr || result.stdout || "").trim()}`);
    }
  }
}

function validateTarget(target) {
  const outDir = path.join(EXT_ROOT, target.kind);
  const { errors, manifest } = validateExtensionDirectory(target.kind, outDir);
  if (errors.length > 0) {
    fail(`${target.label} extension validation failed:\n  - ${errors.join("\n  - ")}`);
  }
  verifySyncedCopies(target);
  checkJsSyntax(SHARED_BROWSER_FILES.map((file) => path.join(outDir, file)), target.kind);

  if (target.kind === "chrome") {
    const derived = computeChromeExtensionId(manifest.key);
    if (derived !== CHROME_PINNED_ID) {
      fail(`Chrome key derives ${derived}, expected pinned ID ${CHROME_PINNED_ID}`);
    }
    log(`Chrome key -> SHA-256 -> extension ID: ${derived} (matches pinned ID)`);
  } else {
    log(`Firefox add-on ID: ${manifest.browser_specific_settings.gecko.id} (matches expected ${FIREFOX_ADDON_ID})`);
  }
  log(`${target.label} manifest valid (${manifest.name} v${manifest.version})`);
  return manifest;
}

function buildArchive(target, manifest) {
  const outDir = path.join(EXT_ROOT, target.kind);
  const files = packageFileList(manifest);
  const entries = files.map((name) => {
    const full = path.join(outDir, name);
    if (!existsSync(full)) {
      fail(`${target.kind}: package file missing: ${name}`);
    }
    return { name, data: readFileSync(full) };
  });
  return { archive: createZip(entries), files };
}

function verifyArchive(file, target, manifest) {
  const bytes = readFileSync(file);
  const entries = readZipEntries(bytes); // throws on corrupt headers, sizes or CRC-32
  const names = entries.map((entry) => entry.name);
  const expected = packageFileList(manifest);
  if (names.length !== expected.length || expected.some((name, index) => names[index] !== name)) {
    fail(`${path.basename(file)} entries do not match the expected package layout:\n  got:      ${names.join(", ")}\n  expected: ${expected.join(", ")}`);
  }
  if (names[0] !== "manifest.json") {
    fail(`${path.basename(file)} must have manifest.json at the archive root`);
  }
  if (names.some((name) => name.includes("..") || name.startsWith("/") || name.includes("\\"))) {
    fail(`${path.basename(file)} contains unsafe entry names`);
  }
  const byName = new Map(entries.map((entry) => [entry.name, entry.data]));
  let packagedManifest;
  try {
    packagedManifest = JSON.parse(byName.get("manifest.json").toString("utf8"));
  } catch (err) {
    fail(`${path.basename(file)}: manifest.json is not valid JSON (${err.message})`);
  }
  const manifestErrors = target.kind === "chrome" ? validateChromeManifest(packagedManifest) : validateFirefoxManifest(packagedManifest);
  if (manifestErrors.length > 0) {
    fail(`${path.basename(file)}: packaged manifest invalid:\n  - ${manifestErrors.join("\n  - ")}`);
  }
  for (const size of ICON_SIZES) {
    const icon = byName.get(`icons/icon${size}.png`);
    if (!icon || !isPngBuffer(icon)) {
      fail(`${path.basename(file)}: icons/icon${size}.png is missing or not a PNG`);
    }
  }
  return entries;
}

function packageAll(manifests) {
  mkdirSync(DIST_DIR, { recursive: true });
  const version = manifests.chrome.version;
  if (manifests.firefox.version !== version) {
    fail(`Chrome (${version}) and Firefox (${manifests.firefox.version}) manifest versions differ`);
  }
  if (version !== EXTENSION_VERSION) {
    fail(`Manifest version ${version} does not match EXTENSION_VERSION ${EXTENSION_VERSION}`);
  }

  const chromeTarget = BROWSERS[0];
  const firefoxTarget = BROWSERS[1];
  const chromeBuild = buildArchive(chromeTarget, manifests.chrome);
  const firefoxBuild = buildArchive(firefoxTarget, manifests.firefox);

  const outputs = [
    { name: `goliath-chrome-${version}.zip`, target: chromeTarget, manifest: manifests.chrome, bytes: chromeBuild.archive },
    { name: `goliath-firefox-${version}.zip`, target: firefoxTarget, manifest: manifests.firefox, bytes: firefoxBuild.archive },
    { name: `goliath-firefox-${version}.xpi`, target: firefoxTarget, manifest: manifests.firefox, bytes: firefoxBuild.archive }
  ];

  for (const output of outputs) {
    const file = path.join(DIST_DIR, output.name);
    writeFileSync(file, output.bytes);
    const entries = verifyArchive(file, output.target, output.manifest);
    log(`packaged ${rel(file)} — ${formatSize(output.bytes.length)}, ${entries.length} files, sha256 ${sha256(output.bytes)}`);
  }

  // The XPI is the same Firefox package with the extension Mozilla uses for Firefox add-ons.
  const firefoxZip = readFileSync(path.join(DIST_DIR, `goliath-firefox-${version}.zip`));
  const firefoxXpi = readFileSync(path.join(DIST_DIR, `goliath-firefox-${version}.xpi`));
  if (!firefoxZip.equals(firefoxXpi)) {
    fail("goliath-firefox zip and xpi differ");
  }
}

function runTests() {
  if (!existsSync(TEST_FILE)) {
    fail(`Test file missing: ${rel(TEST_FILE)}`);
  }
  log("running tests/extensions.test.mjs ...");
  const result = spawnSync(process.execPath, ["--test", TEST_FILE], { cwd: ROOT, stdio: "inherit" });
  if (result.error) {
    fail(`Could not run extension tests: ${result.error.message}`);
  }
  if (result.status !== 0) {
    fail(`Extension tests failed (exit code ${result.status})`);
  }
  log("extension tests passed");
}

function main() {
  log(`Goliath extensions build v${EXTENSION_VERSION}${CHECK_ONLY ? " (check only)" : ""}`);
  for (const target of BROWSERS) {
    syncExtension(target);
  }

  const manifests = {};
  for (const target of BROWSERS) {
    manifests[target.kind] = validateTarget(target);
  }

  if (CHECK_ONLY) {
    log("check-only run finished: manifests and files are valid");
    return;
  }

  packageAll(manifests);
  if (!SKIP_TESTS) {
    runTests();
  }
  log("build complete");
}

try {
  main();
} catch (err) {
  console.error(`[extensions] ERROR: ${err instanceof BuildError ? err.message : (err && err.stack) || err}`);
  process.exitCode = 1;
}

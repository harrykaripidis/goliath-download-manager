#!/usr/bin/env node
/**
 * release-manifest.mjs
 *
 * Shared, dependency-free helpers for Goliath release manifests and checksums.
 * Used by `scripts/release.mjs` and runnable on its own to validate an existing
 * `release/` directory:
 *
 *   node scripts/release-manifest.mjs --check [--release-dir release] [--version <ver>] [--tag <tag>]
 *
 * Manifest schema (docs/SPEC.md §5.6):
 * {
 *   "version": "1.0.0",
 *   "notes": "Release notes...",
 *   "pub_date": "2026-12-31T12:00:00Z",
 *   "assets": {
 *     "installer": { "url": "https://github.com/.../releases/download/v1.0.0/<file>", "sha256": "<64 hex>", "size": 123, "filename": "<file>" },
 *     "portable":  { "url": "...", "sha256": "<64 hex>", "size": 456, "filename": "<file>" }
 *   }
 * }
 */
import { createHash } from 'node:crypto';
import { closeSync, createReadStream, existsSync, openSync, readFileSync, readSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const APP_NAME = 'Goliath Download Manager';
export const REPO_URL = 'https://github.com/harrykaripidis/goliath-download-manager';
export const RELEASES_DOWNLOAD_BASE = `${REPO_URL}/releases/download`;
export const DEFAULT_UPDATE_MANIFEST_URL = `${REPO_URL}/releases/latest/download/latest.json`;

export const VERSION_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
export const SHA256_RE = /^[0-9a-f]{64}$/;
const ISO_DATE_RE = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/;

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/* -------------------------------------------------------------------------- */
/* Versions, tags and asset names                                             */
/* -------------------------------------------------------------------------- */

export function isPlainObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** Strips an optional leading "v" and validates semver. Throws on invalid input. */
export function normalizeVersion(input, label = 'version') {
  const value = String(input ?? '').trim().replace(/^v/i, '');
  if (!VERSION_RE.test(value)) {
    throw new Error(`Invalid ${label} "${input}". Expected semver such as 1.0.0 or 1.2.3-beta.1.`);
  }
  return value;
}

/** Default GitHub release tag for a version: v<version>. */
export function releaseTagFor(version) {
  return `v${normalizeVersion(version)}`;
}

/** Canonical release asset filenames (docs/SPEC.md §1). */
export function assetFilenames(version) {
  const v = normalizeVersion(version);
  return {
    installer: `GoliathDownloadManager-${v}-Setup-x64.exe`,
    portable: `GoliathDownloadManager-${v}-portable-x64.zip`,
    chrome: `goliath-chrome-${v}.zip`,
    firefoxZip: `goliath-firefox-${v}.zip`,
    firefoxXpi: `goliath-firefox-${v}.xpi`,
  };
}

/** Absolute GitHub release download URL for an asset. */
export function assetDownloadUrl(tag, filename, repoUrl = REPO_URL) {
  const base = String(repoUrl).replace(/\/+$/, '');
  return `${base}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(filename)}`;
}

/** Normalizes an ISO 8601 timestamp to UTC without fractional seconds (e.g. 2026-12-31T12:00:00Z). */
export function normalizePubDate(input, label = 'pub_date') {
  const value = String(input ?? '').trim();
  const ms = Date.parse(value);
  if (!value || Number.isNaN(ms)) {
    throw new Error(`Invalid ${label} "${input}". Expected an ISO 8601 timestamp such as 2026-12-31T12:00:00Z.`);
  }
  return new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z');
}

/* -------------------------------------------------------------------------- */
/* Hashing                                                                    */
/* -------------------------------------------------------------------------- */

/** Streaming SHA-256 of a file. Resolves to lowercase hex. */
export async function sha256File(filePath) {
  return (await fileDigest(filePath)).sha256;
}

/** Streaming SHA-256 + byte size (bytes actually read). Resolves to { size, sha256 }. */
export async function fileDigest(filePath) {
  return await new Promise((resolve, reject) => {
    const hash = createHash('sha256');
    let size = 0;
    const stream = createReadStream(filePath);
    stream.on('error', reject);
    stream.on('data', (chunk) => {
      size += chunk.length;
      hash.update(chunk);
    });
    stream.on('end', () => resolve({ size, sha256: hash.digest('hex') }));
  });
}

/** Reads at most `length` leading bytes of a file (used for magic-number checks). */
export function readMagic(filePath, length = 4) {
  const fd = openSync(filePath, 'r');
  try {
    const buffer = Buffer.alloc(length);
    const bytesRead = readSync(fd, buffer, 0, length, 0);
    return buffer.subarray(0, bytesRead);
  } finally {
    closeSync(fd);
  }
}

/* -------------------------------------------------------------------------- */
/* Manifest build + validation                                                */
/* -------------------------------------------------------------------------- */

/**
 * Builds the updater manifest object from already-hashed assets.
 * @param {object} input
 * @param {string} input.version
 * @param {string} input.notes
 * @param {string} input.pubDate
 * @param {string} [input.tag]
 * @param {{filename: string, sha256: string, size: number}} input.installer
 * @param {{filename: string, sha256: string, size: number}} input.portable
 */
export function buildUpdateManifest({ version, notes, pubDate, tag, installer, portable, repoUrl = REPO_URL }) {
  const normalizedVersion = normalizeVersion(version);
  const normalizedTag = String(tag ?? releaseTagFor(normalizedVersion)).trim();
  if (!normalizedTag) throw new Error('Release tag must not be empty.');
  if (typeof notes !== 'string') throw new Error('Release notes must be a string.');
  const normalizedPubDate = normalizePubDate(pubDate);

  const makeEntry = (asset, label) => {
    if (!asset || typeof asset !== 'object') throw new Error(`Missing ${label} asset.`);
    const { filename, sha256, size } = asset;
    if (typeof filename !== 'string' || filename.length === 0) throw new Error(`Missing ${label} filename.`);
    if (typeof sha256 !== 'string' || !SHA256_RE.test(sha256)) {
      throw new Error(`Invalid ${label} sha256 "${sha256}" (expected 64 lowercase hex characters).`);
    }
    if (!Number.isInteger(size) || size <= 0) throw new Error(`Invalid ${label} size "${size}".`);
    return {
      url: assetDownloadUrl(normalizedTag, filename, repoUrl),
      sha256,
      size,
      filename,
    };
  };

  const manifest = {
    version: normalizedVersion,
    notes,
    pub_date: normalizedPubDate,
    assets: {
      installer: makeEntry(installer, 'installer'),
      portable: makeEntry(portable, 'portable'),
    },
  };

  assertValidManifest(manifest, { expectedVersion: normalizedVersion, expectedTag: normalizedTag, repoUrl });
  return manifest;
}

function validateAssetEntry(entry, label, errors) {
  if (!isPlainObject(entry)) {
    errors.push(`assets.${label} must be an object.`);
    return;
  }
  const { url, sha256, size, filename } = entry;
  const hasFilename = typeof filename === 'string' && filename.length > 0;
  if (!hasFilename) {
    errors.push(`assets.${label}.filename must be a non-empty string.`);
  } else if (/[\\/\0]/.test(filename) || filename === '.' || filename === '..') {
    errors.push(`assets.${label}.filename must be a plain file name without path separators.`);
  }

  if (typeof url !== 'string' || url.length === 0) {
    errors.push(`assets.${label}.url must be a non-empty string.`);
  } else {
    let parsed = null;
    try {
      parsed = new URL(url);
    } catch {
      errors.push(`assets.${label}.url is not a valid URL: ${url}`);
    }
    if (parsed) {
      if (parsed.protocol !== 'https:') errors.push(`assets.${label}.url must use https.`);
      if (hasFilename) {
        let base = '';
        try {
          base = decodeURIComponent(parsed.pathname.split('/').pop() || '');
        } catch {
          base = '';
        }
        if (base !== filename) errors.push(`assets.${label}.url must end with the asset filename "${filename}".`);
      }
    }
  }

  if (typeof sha256 !== 'string' || !SHA256_RE.test(sha256)) {
    errors.push(`assets.${label}.sha256 must be 64 lowercase hex characters.`);
  }
  if (!Number.isInteger(size) || size <= 0) {
    errors.push(`assets.${label}.size must be a positive integer.`);
  }
}

/**
 * Validates an updater manifest against docs/SPEC.md §5.6.
 * Returns { valid, errors } instead of throwing so callers can report everything at once.
 */
export function validateUpdateManifest(manifest, { expectedVersion, expectedTag, repoUrl = REPO_URL } = {}) {
  const errors = [];
  if (!isPlainObject(manifest)) {
    return { valid: false, errors: ['Manifest must be a JSON object.'] };
  }

  if (typeof manifest.version !== 'string' || !VERSION_RE.test(manifest.version)) {
    errors.push(`version must be a semver string (got ${JSON.stringify(manifest.version)}).`);
  } else if (expectedVersion !== undefined && manifest.version !== normalizeVersion(expectedVersion)) {
    errors.push(`version is "${manifest.version}" but "${normalizeVersion(expectedVersion)}" was expected.`);
  }

  if (typeof manifest.notes !== 'string') {
    errors.push('notes must be a string.');
  }

  if (typeof manifest.pub_date !== 'string') {
    errors.push('pub_date must be an ISO 8601 string.');
  } else if (!ISO_DATE_RE.test(manifest.pub_date) || Number.isNaN(Date.parse(manifest.pub_date))) {
    errors.push(`pub_date must be an ISO 8601 timestamp (got ${JSON.stringify(manifest.pub_date)}).`);
  }

  if (!isPlainObject(manifest.assets)) {
    errors.push('assets must be an object with "installer" and "portable" entries.');
  } else {
    validateAssetEntry(manifest.assets.installer, 'installer', errors);
    validateAssetEntry(manifest.assets.portable, 'portable', errors);

    const inst = manifest.assets.installer;
    const port = manifest.assets.portable;
    if (
      isPlainObject(inst) &&
      isPlainObject(port) &&
      typeof inst.filename === 'string' &&
      typeof port.filename === 'string' &&
      inst.filename === port.filename
    ) {
      errors.push('assets.installer.filename and assets.portable.filename must differ.');
    }

    if (typeof expectedTag === 'string' && expectedTag.length > 0) {
      for (const label of ['installer', 'portable']) {
        const entry = manifest.assets[label];
        if (!isPlainObject(entry) || typeof entry.url !== 'string' || typeof entry.filename !== 'string') continue;
        const wanted = assetDownloadUrl(expectedTag, entry.filename, repoUrl);
        if (entry.url !== wanted) {
          errors.push(`assets.${label}.url must be ${wanted} (got ${entry.url}).`);
        }
      }
    }
  }

  return { valid: errors.length === 0, errors };
}

/** Throws when the manifest is invalid; returns the manifest otherwise. */
export function assertValidManifest(manifest, options = {}) {
  const { valid, errors } = validateUpdateManifest(manifest, options);
  if (!valid) {
    throw new Error(`Invalid update manifest:\n  - ${errors.join('\n  - ')}`);
  }
  return manifest;
}

export function serializeManifest(manifest) {
  return `${JSON.stringify(manifest, null, 2)}\n`;
}

/* -------------------------------------------------------------------------- */
/* SHA256SUMS.txt helpers                                                     */
/* -------------------------------------------------------------------------- */

/** Formats [{ filename, sha256 }] as sorted `sha256sum`-compatible text. */
export function formatSha256Sums(entries) {
  const seen = new Set();
  const normalized = entries.map((entry) => {
    const { filename, sha256 } = entry;
    if (typeof filename !== 'string' || !filename || /[\r\n]/.test(filename)) {
      throw new Error(`Invalid filename for SHA256SUMS.txt: ${JSON.stringify(filename)}`);
    }
    if (typeof sha256 !== 'string' || !SHA256_RE.test(sha256)) {
      throw new Error(`Invalid sha256 for ${filename}: ${JSON.stringify(sha256)}`);
    }
    if (seen.has(filename)) throw new Error(`Duplicate filename for SHA256SUMS.txt: ${filename}`);
    seen.add(filename);
    return { filename, sha256 };
  });
  normalized.sort((a, b) => (a.filename < b.filename ? -1 : a.filename > b.filename ? 1 : 0));
  return `${normalized.map((e) => `${e.sha256}  ${e.filename}`).join('\n')}\n`;
}

/** Parses `sha256sum`-style lines into [{ sha256, filename }]. Throws on malformed lines. */
export function parseSha256Sums(text) {
  if (typeof text !== 'string') throw new Error('SHA256SUMS content must be text.');
  const entries = [];
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (line.trim() === '' || line.startsWith('#')) continue;
    const match = /^([0-9a-fA-F]{64})[ \t]+\*?(.+?)\s*$/.exec(line);
    if (!match) {
      throw new Error(`Malformed SHA256SUMS.txt line ${i + 1}: ${JSON.stringify(line)}`);
    }
    entries.push({ sha256: match[1].toLowerCase(), filename: match[2] });
  }
  return entries;
}

/** Verifies every file listed in a SHA256SUMS text against `baseDir`. */
export async function verifySha256Sums(text, baseDir) {
  let entries;
  try {
    entries = parseSha256Sums(text);
  } catch (error) {
    return { ok: false, checked: 0, entries: [], errors: [error.message] };
  }
  const base = path.resolve(baseDir);
  const errors = [];
  let checked = 0;
  for (const entry of entries) {
    const resolved = path.resolve(base, entry.filename);
    const rel = path.relative(base, resolved);
    if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) {
      errors.push(`Refusing to read outside the release directory: ${entry.filename}`);
      continue;
    }
    if (!existsSync(resolved) || !statSync(resolved).isFile()) {
      errors.push(`Missing file listed in SHA256SUMS.txt: ${entry.filename}`);
      continue;
    }
    try {
      const digest = await fileDigest(resolved);
      checked += 1;
      if (digest.sha256 !== entry.sha256) {
        errors.push(`Checksum mismatch for ${entry.filename}: expected ${entry.sha256}, got ${digest.sha256}`);
      }
    } catch (error) {
      errors.push(`Could not hash ${entry.filename}: ${error.message}`);
    }
  }
  return { ok: errors.length === 0, checked, entries, errors };
}

/* -------------------------------------------------------------------------- */
/* Full release-directory verification                                        */
/* -------------------------------------------------------------------------- */

const MAGIC = {
  installer: Buffer.from('MZ', 'ascii'),
  zip: Buffer.from([0x50, 0x4b, 0x03, 0x04]), // "PK\u0003\u0004"
};

function startsWithBytes(filePath, expected) {
  const head = readMagic(filePath, expected.length);
  return head.length === expected.length && head.equals(expected);
}

/**
 * Validates release/latest.json + release/SHA256SUMS.txt and the files they describe.
 * Never throws for validation problems; returns { ok, errors, checks, manifest }.
 */
export async function checkReleaseDirectory(releaseDir, { expectedVersion, expectedTag } = {}) {
  const dir = path.resolve(releaseDir);
  const checks = [];
  const errors = [];
  const record = (name, ok, detail = '') => {
    checks.push({ name, ok, detail });
    if (!ok) errors.push(detail ? `${name}: ${detail}` : name);
  };

  const manifestPath = path.join(dir, 'latest.json');
  if (!existsSync(manifestPath)) {
    record('latest.json exists', false, `missing ${manifestPath}`);
    return { ok: false, errors, checks, manifest: null };
  }
  record('latest.json exists', true, manifestPath);

  let manifest = null;
  try {
    manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
    record('latest.json is valid JSON', true);
  } catch (error) {
    record('latest.json is valid JSON', false, error.message);
    return { ok: false, errors, checks, manifest: null };
  }

  const validation = validateUpdateManifest(manifest, { expectedVersion, expectedTag });
  record('manifest schema', validation.valid, validation.errors.join('; '));

  if (isPlainObject(manifest) && isPlainObject(manifest.assets)) {
    for (const label of ['installer', 'portable']) {
      const entry = manifest.assets[label];
      if (!isPlainObject(entry) || typeof entry.filename !== 'string' || /[\\/\0]/.test(entry.filename)) {
        record(`${label} file`, false, 'asset entry has no usable filename');
        continue;
      }
      const filePath = path.join(dir, entry.filename);
      if (!existsSync(filePath) || !statSync(filePath).isFile()) {
        record(`${label} file exists`, false, `missing ${entry.filename}`);
        continue;
      }
      record(`${label} file exists`, true, entry.filename);

      const digest = await fileDigest(filePath);
      record(
        `${label} sha256 matches latest.json`,
        digest.sha256 === entry.sha256,
        digest.sha256 === entry.sha256 ? entry.filename : `expected ${entry.sha256}, got ${digest.sha256}`,
      );
      record(
        `${label} size matches latest.json`,
        digest.size === entry.size,
        digest.size === entry.size ? `${digest.size} bytes` : `expected ${entry.size}, got ${digest.size}`,
      );

      if (label === 'installer') {
        const ok = startsWithBytes(filePath, MAGIC.installer);
        record('installer is a Windows executable (MZ header)', ok, ok ? '' : entry.filename);
      } else {
        const ok = startsWithBytes(filePath, MAGIC.zip);
        record('portable is a ZIP archive (PK header)', ok, ok ? '' : entry.filename);
      }
    }
  }

  const sumsPath = path.join(dir, 'SHA256SUMS.txt');
  if (!existsSync(sumsPath)) {
    record('SHA256SUMS.txt exists', false, `missing ${sumsPath}`);
  } else {
    record('SHA256SUMS.txt exists', true, sumsPath);
    const sumsText = readFileSync(sumsPath, 'utf8');
    const verification = await verifySha256Sums(sumsText, dir);
    record(
      'SHA256SUMS.txt checksums',
      verification.ok,
      verification.ok ? `${verification.checked} files verified` : verification.errors.join('; '),
    );

    if (isPlainObject(manifest) && isPlainObject(manifest.assets)) {
      const byName = new Map(verification.entries.map((e) => [e.filename, e.sha256]));
      for (const label of ['installer', 'portable']) {
        const entry = manifest.assets[label];
        if (!isPlainObject(entry) || typeof entry.filename !== 'string') continue;
        const listed = byName.get(entry.filename);
        const ok = listed !== undefined && listed === entry.sha256;
        record(
          `${label} listed in SHA256SUMS.txt`,
          ok,
          ok ? entry.filename : `expected ${entry.filename} with sha256 ${entry.sha256} in SHA256SUMS.txt`,
        );
      }

      // Every release package must be covered by SHA256SUMS.txt as well.
      if (typeof manifest.version === 'string' && VERSION_RE.test(manifest.version)) {
        const files = assetFilenames(manifest.version);
        for (const [label, filename] of [
          ['chrome extension', files.chrome],
          ['firefox extension', files.firefoxZip],
          ['firefox xpi', files.firefoxXpi],
        ]) {
          const listed = byName.get(filename);
          const ok = listed !== undefined;
          record(
            `${label} listed in SHA256SUMS.txt`,
            ok,
            ok ? filename : `expected ${filename} in SHA256SUMS.txt`,
          );
        }
      }
    }
  }

  return { ok: errors.length === 0, errors, checks, manifest };
}

/* -------------------------------------------------------------------------- */
/* CLI: --check                                                               */
/* -------------------------------------------------------------------------- */

function printHelp() {
  console.log(`Usage: node scripts/release-manifest.mjs --check [options]

Validates release/latest.json, release/SHA256SUMS.txt and the files they describe.
Use scripts/release.mjs to generate release artifacts.

Options:
  --check                Validate an existing release directory (required).
  --release-dir <dir>    Release directory to validate (default: release).
  --version <ver>        Expected version (default: read from latest.json).
  --tag <tag>            Expected release tag in asset URLs (e.g. v1.0.0).
  -h, --help             Show this help.
`);
}

function parseCliArgs(argv) {
  const opts = {
    check: false,
    help: false,
    releaseDir: path.join(ROOT, 'release'),
    version: null,
    tag: null,
  };
  const valueFlags = { '--release-dir': 'releaseDir', '--version': 'version', '--tag': 'tag' };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      opts.help = true;
    } else if (arg === '--check') {
      opts.check = true;
    } else {
      const eq = arg.indexOf('=');
      const flag = eq === -1 ? arg : arg.slice(0, eq);
      if (!Object.hasOwn(valueFlags, flag)) throw new Error(`Unknown argument: ${arg}. Run with --help for usage.`);
      let value;
      if (eq !== -1) value = arg.slice(eq + 1);
      else {
        value = argv[i + 1];
        i += 1;
      }
      if (value === undefined || String(value).trim() === '') throw new Error(`${flag} requires a value.`);
      opts[valueFlags[flag]] = String(value).trim();
    }
  }
  return opts;
}

async function runCheckCli(opts) {
  if (opts.version !== null) opts.version = normalizeVersion(opts.version, '--version');
  const releaseDir = path.resolve(process.cwd(), opts.releaseDir);
  console.log(`[release-manifest] Checking ${releaseDir}`);
  const result = await checkReleaseDirectory(releaseDir, {
    expectedVersion: opts.version ?? undefined,
    expectedTag: opts.tag ?? undefined,
  });
  for (const check of result.checks) {
    const mark = check.ok ? 'ok  ' : 'FAIL';
    console.log(`  ${mark} ${check.name}${check.detail && !check.ok ? ` - ${check.detail}` : ''}`);
  }
  if (!result.ok) {
    console.error(`[release-manifest] FAILED with ${result.errors.length} problem(s):`);
    for (const error of result.errors) console.error(`  - ${error}`);
    process.exit(1);
  }
  console.log(`[release-manifest] OK: ${result.checks.length} checks passed.`);
}

async function cliMain() {
  let opts;
  try {
    opts = parseCliArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`[release-manifest] ERROR: ${error.message}`);
    process.exit(1);
  }
  if (opts.help) {
    printHelp();
    return;
  }
  if (!opts.check) {
    if (process.argv.slice(2).length === 0) {
      printHelp();
      return;
    }
    console.error('[release-manifest] ERROR: No mode selected. Pass --check to validate an existing release directory, or run scripts/release.mjs to generate one.');
    process.exit(1);
  }
  try {
    await runCheckCli(opts);
  } catch (error) {
    console.error(`[release-manifest] ERROR: ${error.message}`);
    process.exit(1);
  }
}

const invokedPath = process.argv[1] ? pathToFileURL(path.resolve(process.argv[1])).href : '';
const isDirectRun =
  invokedPath !== '' &&
  (process.platform === 'win32'
    ? invokedPath.toLowerCase() === import.meta.url.toLowerCase()
    : invokedPath === import.meta.url);

if (isDirectRun) {
  await cliMain();
}

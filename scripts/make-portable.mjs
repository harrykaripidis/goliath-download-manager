#!/usr/bin/env node
/**
 * make-portable.mjs
 *
 * Assembles the Windows x64 portable distribution and zips it:
 *
 *   release/GoliathDownloadManager-<version>-portable-x64/
 *     goliath-download-manager.exe
 *     goliath-native-host.exe
 *     portable.flag
 *     README.txt
 *     LICENSE
 *   release/GoliathDownloadManager-<version>-portable-x64.zip
 *
 * The ZIP always stores the files inside a single top-level folder
 * (`GoliathDownloadManager-<version>-portable-x64/`). The in-app updater extracts
 * the archive and locates `goliath-download-manager.exe` recursively, then copies
 * every file from that directory over the current installation directory.
 *
 * The ZIP writer below is intentionally tiny and dependency-free (Node built-ins
 * only): deflate via zlib, standard local headers + central directory + EOCD,
 * UTF-8 names, fixed DOS timestamp for reproducible output.
 *
 * Usage:
 *   node scripts/make-portable.mjs [options]
 *
 * Options:
 *   --version <ver>         Override version (default: package.json version)
 *   --main-exe <path>       Explicit path to goliath-download-manager.exe
 *   --native-host <path>    Explicit path to goliath-native-host.exe
 *   --target-dir <dir>      Tauri release output dir (default: src-tauri/target/release)
 *   --binaries-dir <dir>    Sidecar fallback dir (default: src-tauri/binaries)
 *   --release-dir <dir>     Output dir (default: release)
 *   --help
 */
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { deflateRawSync } from 'node:zlib';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const APP_NAME = 'Goliath Download Manager';
const VERSION_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const X64_TRIPLE = 'x86_64-pc-windows-msvc';

function log(message) {
  console.log(`[portable] ${message}`);
}

function fail(message) {
  throw new Error(message);
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function printHelp() {
  console.log(`Usage: node scripts/make-portable.mjs [options]

Assembles release/${'GoliathDownloadManager-<version>-portable-x64'}/ and zips it to
release/GoliathDownloadManager-<version>-portable-x64.zip.

Options:
  --version <ver>        Override version (default: read from package.json).
  --main-exe <path>      Explicit path to the built main executable.
  --native-host <path>   Explicit path to the built native messaging host.
  --target-dir <dir>     Directory containing the Tauri release binaries
                         (default: src-tauri/target/release).
  --binaries-dir <dir>   Directory containing staged sidecars
                         (default: src-tauri/binaries).
  --release-dir <dir>    Output directory (default: release).
  -h, --help             Show this help.

Reads version/inputs and fails (exit code 1) when the built executables are missing.
`);
}

function parseArgs(argv) {
  const opts = {
    version: null,
    mainExe: null,
    nativeHost: null,
    targetDir: null,
    binariesDir: null,
    releaseDir: null,
    help: false,
  };
  const takesValue = {
    '--version': 'version',
    '--main-exe': 'mainExe',
    '--native-host': 'nativeHost',
    '--target-dir': 'targetDir',
    '--binaries-dir': 'binariesDir',
    '--release-dir': 'releaseDir',
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      opts.help = true;
      continue;
    }
    const eq = arg.indexOf('=');
    const flag = eq === -1 ? arg : arg.slice(0, eq);
    if (Object.hasOwn(takesValue, flag)) {
      let value;
      if (eq !== -1) {
        value = arg.slice(eq + 1);
      } else {
        value = argv[i + 1];
        i += 1;
      }
      if (value === undefined || value === null || String(value).trim() === '' || String(value).startsWith('--')) {
        fail(`${flag} requires a value.`);
      }
      opts[takesValue[flag]] = String(value).trim();
    } else {
      fail(`Unknown argument: ${arg}. Run with --help for usage.`);
    }
  }
  return opts;
}

function normalizeVersion(input, sourceLabel) {
  const value = String(input ?? '').trim().replace(/^v/i, '');
  if (!VERSION_RE.test(value)) {
    fail(`Invalid version "${input}" (from ${sourceLabel}). Expected semver such as 1.0.0.`);
  }
  return value;
}

function readPackageVersion() {
  const pkgPath = path.join(ROOT, 'package.json');
  if (!existsSync(pkgPath)) fail(`package.json not found at ${pkgPath}.`);
  let pkg;
  try {
    pkg = JSON.parse(readFileSync(pkgPath, 'utf8'));
  } catch (error) {
    fail(`Could not parse package.json: ${error.message}`);
  }
  return normalizeVersion(pkg.version, 'package.json');
}

function requireFile(filePath, description) {
  if (!existsSync(filePath) || !statSync(filePath).isFile()) {
    fail(`${description} not found: ${filePath}`);
  }
  const size = statSync(filePath).size;
  if (size <= 0) fail(`${description} is empty: ${filePath}`);
  return size;
}

function assertMz(filePath, description) {
  const fd = readFileSync(filePath).subarray(0, 2);
  if (fd.length < 2 || fd[0] !== 0x4d || fd[1] !== 0x5a) {
    fail(`${description} does not look like a Windows executable (missing "MZ" header): ${filePath}`);
  }
}

function resolveExecutable({
  explicitPath,
  candidates,
  description,
  hint,
}) {
  if (explicitPath) {
    const resolved = path.resolve(process.cwd(), explicitPath);
    if (!existsSync(resolved)) {
      fail(`${description} not found at --${description === 'Main executable' ? 'main-exe' : 'native-host'} path: ${resolved}`);
    }
    return resolved;
  }
  for (const candidate of candidates) {
    if (existsSync(candidate) && statSync(candidate).isFile()) return candidate;
  }
  const searched = candidates.map((c) => `  - ${displayPath(c)}`).join('\n');
  fail(`${description} not found. Looked in:\n${searched}\n${hint}`);
}

function displayPath(filePath) {
  const rel = path.relative(ROOT, filePath);
  return rel && !rel.startsWith('..') && !path.isAbsolute(rel) ? rel.split(path.sep).join('/') : filePath;
}

function findNativeHostCandidates(targetDir, binariesDir) {
  const candidates = [
    path.join(targetDir, 'goliath-native-host.exe'),
    path.join(targetDir, `goliath-native-host-${X64_TRIPLE}.exe`),
  ];

  let staged = [];
  try {
    staged = readdirSync(binariesDir).filter((name) => /^goliath-native-host-.*\.exe$/i.test(name));
  } catch {
    staged = [];
  }

  // Prefer the x64 MSVC triple, then other x86_64 builds, then anything else; newest first.
  const rank = (name) => {
    const lower = name.toLowerCase();
    if (lower === `goliath-native-host-${X64_TRIPLE}.exe`) return 0;
    if (lower.includes('x86_64') && lower.includes('windows')) return 1;
    if (lower.includes('x86_64')) return 2;
    return 3;
  };
  staged.sort((a, b) => {
    const byRank = rank(a) - rank(b);
    if (byRank !== 0) return byRank;
    let byTime = 0;
    try {
      byTime = statSync(path.join(binariesDir, b)).mtimeMs - statSync(path.join(binariesDir, a)).mtimeMs;
    } catch {
      byTime = 0;
    }
    return byTime !== 0 ? byTime : a.localeCompare(b);
  });

  for (const name of staged) candidates.push(path.join(binariesDir, name));
  candidates.push(path.join(binariesDir, 'goliath-native-host.exe'));

  // De-duplicate while preserving order.
  return [...new Set(candidates)];
}

/* -------------------------------------------------------------------------- */
/* Minimal deterministic ZIP writer (deflate, UTF-8 names, no data descriptors) */
/* -------------------------------------------------------------------------- */

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let crc = 0xffffffff;
  for (let i = 0; i < buffer.length; i += 1) {
    crc = CRC_TABLE[(crc ^ buffer[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function zipTimestamp() {
  const epoch = (process.env.SOURCE_DATE_EPOCH || '').trim();
  if (/^\d+$/.test(epoch)) {
    const date = new Date(Number(epoch) * 1000);
    const year = Math.min(2107, Math.max(1980, date.getUTCFullYear()));
    const dosDate = ((year - 1980) << 9) | ((date.getUTCMonth() + 1) << 5) | date.getUTCDate();
    const dosTime = (date.getUTCHours() << 11) | (date.getUTCMinutes() << 5) | (date.getUTCSeconds() >> 1);
    return { dosDate, dosTime };
  }
  // Fixed timestamp (2026-01-01 00:00:00) keeps the ZIP byte-for-byte reproducible.
  const dosDate = ((2026 - 1980) << 9) | (1 << 5) | 1;
  return { dosDate, dosTime: 0 };
}

function buildZip(fileEntries) {
  const entries = [...fileEntries].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  if (entries.length > 0xffff) fail('Too many files for a non-ZIP64 archive.');

  const { dosDate, dosTime } = zipTimestamp();
  const localChunks = [];
  const centralChunks = [];
  let offset = 0;

  for (const entry of entries) {
    const data = Buffer.isBuffer(entry.data) ? entry.data : Buffer.from(entry.data);
    const nameBuf = Buffer.from(entry.name, 'utf8');
    const deflated = deflateRawSync(data, { level: 9 });
    const useDeflate = deflated.length < data.length;
    const payload = useDeflate ? deflated : data;
    const method = useDeflate ? 8 : 0;
    const crc = crc32(data);
    const flags = 0x0800; // bit 11: UTF-8 file name

    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); // local file header signature
    local.writeUInt16LE(20, 4); // version needed to extract (2.0)
    local.writeUInt16LE(flags, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(dosTime, 10);
    local.writeUInt16LE(dosDate, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(payload.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28); // extra field length

    localChunks.push(local, nameBuf, payload);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0); // central directory header signature
    central.writeUInt16LE(20, 4); // version made by (MS-DOS, 2.0)
    central.writeUInt16LE(20, 6); // version needed to extract
    central.writeUInt16LE(flags, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(dosTime, 12);
    central.writeUInt16LE(dosDate, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(payload.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30); // extra field length
    central.writeUInt16LE(0, 32); // file comment length
    central.writeUInt16LE(0, 34); // disk number start
    central.writeUInt16LE(0, 36); // internal file attributes
    central.writeUInt32LE(0, 38); // external file attributes
    central.writeUInt32LE(offset, 42); // relative offset of local header

    centralChunks.push(central, nameBuf);
    offset += local.length + nameBuf.length + payload.length;
    if (offset > 0xffffffff) fail('Archive exceeds 4 GiB (ZIP64 is not supported by this writer).');
  }

  const centralDirectory = Buffer.concat(centralChunks);
  if (centralDirectory.length > 0xffffffff) fail('Central directory exceeds 4 GiB.');

  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0); // end of central directory signature
  eocd.writeUInt16LE(0, 4); // number of this disk
  eocd.writeUInt16LE(0, 6); // disk where central directory starts
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDirectory.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20); // comment length

  return Buffer.concat([...localChunks, centralDirectory, eocd]);
}

/** Cheap structural self-check: EOCD at the end, offsets agree, entry count matches. */
function assertZipStructure(zipBuffer, expectedEntries) {
  if (zipBuffer.length < 22) fail('ZIP self-check failed: archive is too small.');
  const eocdOffset = zipBuffer.length - 22;
  if (zipBuffer.readUInt32LE(eocdOffset) !== 0x06054b50) {
    fail('ZIP self-check failed: end-of-central-directory record not found.');
  }
  const count = zipBuffer.readUInt16LE(eocdOffset + 10);
  const cdSize = zipBuffer.readUInt32LE(eocdOffset + 12);
  const cdOffset = zipBuffer.readUInt32LE(eocdOffset + 16);
  if (count !== expectedEntries) {
    fail(`ZIP self-check failed: expected ${expectedEntries} entries, found ${count}.`);
  }
  if (cdOffset + cdSize !== eocdOffset) {
    fail('ZIP self-check failed: central directory bounds are inconsistent.');
  }
  let cursor = cdOffset;
  let seen = 0;
  while (cursor < eocdOffset) {
    if (zipBuffer.readUInt32LE(cursor) !== 0x02014b50) fail('ZIP self-check failed: bad central directory entry.');
    const nameLen = zipBuffer.readUInt16LE(cursor + 28);
    const extraLen = zipBuffer.readUInt16LE(cursor + 30);
    const commentLen = zipBuffer.readUInt16LE(cursor + 32);
    const localOffset = zipBuffer.readUInt32LE(cursor + 42);
    if (zipBuffer.readUInt32LE(localOffset) !== 0x04034b50) fail('ZIP self-check failed: bad local file header.');
    cursor += 46 + nameLen + extraLen + commentLen;
    seen += 1;
  }
  if (cursor !== eocdOffset || seen !== expectedEntries) fail('ZIP self-check failed: central directory walk mismatch.');
}

/* -------------------------------------------------------------------------- */
/* Portable package contents                                                  */
/* -------------------------------------------------------------------------- */

function portableReadme(version) {
  const lines = [
    `${APP_NAME} ${version} - Portable (Windows x64)`,
    '='.repeat(58),
    '',
    'Quick start',
    '-----------',
    '1. Extract this folder anywhere you can write to (for example D:\\Tools\\Goliath).',
    '2. Run goliath-download-manager.exe. No installation or administrator rights are required.',
    '3. The portable.flag file marks this copy as portable. In-app updates download the',
    '   portable ZIP and replace the files in this folder, so keep the folder writable and',
    '   do not run it from a read-only location.',
    '',
    'What is included',
    '----------------',
    'goliath-download-manager.exe  Main application',
    'goliath-native-host.exe       Native messaging host used by the browser extensions',
    'portable.flag                 Portable-mode marker (keep next to the executable)',
    'README.txt                    This file',
    'LICENSE                       MIT License',
    '',
    'Browser extensions (Chrome, Edge, Firefox)',
    '------------------------------------------',
    'Browser integration is optional. The app ships the extensions and configures the',
    'native messaging host for you:',
    '',
    '1. Open Goliath Download Manager and go to Extensions.',
    '2. Click "Install browser integration". This extracts the extensions and registers',
    '   the native host for Chrome, Edge, Chromium and Firefox.',
    '3. Load the extension in your browser:',
    '   - Chrome / Edge: open chrome://extensions (or edge://extensions), enable',
    '     Developer mode, choose "Load unpacked", and select:',
    '       %APPDATA%\\GoliathDownloadManager\\extensions\\chrome',
    '   - Firefox: open about:debugging#/runtime/this-firefox, choose',
    '     "Load Temporary Add-on...", and select:',
    '       %APPDATA%\\GoliathDownloadManager\\extensions\\firefox\\manifest.json',
    '4. Use the Extensions view in the app to check status or open the browser pages.',
    '',
    'Chrome extension ID: joeegnkoklflfgmgdmjbedpndolidlob',
    'Firefox add-on ID:   goliath@goliath-download-manager.app',
    'Firefox temporary add-ons are removed when the browser closes; reload the add-on',
    'after a restart (or install a signed build).',
    '',
    'Data and privacy',
    '----------------',
    'Settings, download history, extensions, native host manifests and the update cache',
    'live in:',
    '  %APPDATA%\\GoliathDownloadManager',
    'Goliath has no telemetry and never uploads your downloads or cookies.',
    '',
    'Updates',
    '-------',
    'Open About & Updates in the app to check for a new version. Portable copies verify',
    'the SHA-256 checksum of the downloaded ZIP and replace this folder in place.',
    '',
    'License',
    '-------',
    'MIT License - Copyright (c) 2026 Harris Karipidis. See LICENSE.',
    'Project: https://github.com/harrykaripidis/goliath-download-manager',
    '',
  ];
  return lines.join('\r\n');
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  const version = opts.version ? normalizeVersion(opts.version, '--version') : readPackageVersion();
  const targetDir = opts.targetDir
    ? path.resolve(process.cwd(), opts.targetDir)
    : path.join(ROOT, 'src-tauri', 'target', 'release');
  const binariesDir = opts.binariesDir
    ? path.resolve(process.cwd(), opts.binariesDir)
    : path.join(ROOT, 'src-tauri', 'binaries');
  const releaseDir = opts.releaseDir ? path.resolve(process.cwd(), opts.releaseDir) : path.join(ROOT, 'release');

  log(`Version: ${version}`);

  // --- Locate inputs -------------------------------------------------------
  const mainCandidates = [
    path.join(targetDir, 'goliath-download-manager.exe'),
    path.join(targetDir, 'Goliath Download Manager.exe'),
  ];
  const mainExe = resolveExecutable({
    explicitPath: opts.mainExe,
    candidates: mainCandidates,
    description: 'Main executable',
    hint: 'Build it first with `npm run tauri:build` (or `cargo build --release --manifest-path src-tauri/Cargo.toml`).',
  });
  if (path.basename(mainExe) !== 'goliath-download-manager.exe') {
    log(`Note: using "${path.basename(mainExe)}" as goliath-download-manager.exe in the portable folder.`);
  }
  assertMz(mainExe, 'Main executable');

  const nativeHostCandidates = findNativeHostCandidates(targetDir, binariesDir);
  const nativeHost = resolveExecutable({
    explicitPath: opts.nativeHost,
    candidates: nativeHostCandidates,
    description: 'Native messaging host executable',
    hint: 'Build it first with `npm run sidecar:prepare`, or pass `--native-host <path>`.',
  });
  assertMz(nativeHost, 'Native messaging host executable');

  const licensePath = path.join(ROOT, 'LICENSE');
  requireFile(licensePath, 'LICENSE file');

  const mainSize = statSync(mainExe).size;
  const hostSize = statSync(nativeHost).size;
  log(`Main executable:    ${displayPath(mainExe)} (${formatBytes(mainSize)})`);
  log(`Native host:        ${displayPath(nativeHost)} (${formatBytes(hostSize)})`);

  // --- Assemble folder -----------------------------------------------------
  const folderName = `GoliathDownloadManager-${version}-portable-x64`;
  const folderPath = path.join(releaseDir, folderName);
  const zipPath = path.join(releaseDir, `${folderName}.zip`);

  rmSync(folderPath, { recursive: true, force: true });
  mkdirSync(folderPath, { recursive: true });

  const readmeText = portableReadme(version);
  const files = [
    {
      name: 'LICENSE',
      data: readFileSync(licensePath),
    },
    {
      name: 'README.txt',
      data: Buffer.from(readmeText, 'utf8'),
    },
    {
      name: 'goliath-download-manager.exe',
      data: readFileSync(mainExe),
    },
    {
      name: 'goliath-native-host.exe',
      data: readFileSync(nativeHost),
    },
    {
      name: 'portable.flag',
      data: Buffer.from('Goliath Download Manager portable marker\r\n', 'utf8'),
    },
  ];

  for (const file of files) {
    writeFileSync(path.join(folderPath, file.name), file.data);
  }
  log(`Assembled: ${displayPath(folderPath)}`);

  // --- Create ZIP ----------------------------------------------------------
  const zipBuffer = buildZip(files.map((file) => ({ name: `${folderName}/${file.name}`, data: file.data })));
  assertZipStructure(zipBuffer, files.length);
  writeFileSync(zipPath, zipBuffer);

  log(`Archive:   ${displayPath(zipPath)} (${formatBytes(zipBuffer.length)})`);
  log(`Layout:    ${folderName}/<files> (top-level folder; updater locates goliath-download-manager.exe recursively)`);
  log('Portable package is ready.');
}

try {
  main();
} catch (error) {
  console.error(`[portable] ERROR: ${error.message}`);
  process.exit(1);
}

#!/usr/bin/env node
/**
 * release.mjs — prepares Goliath release artifacts in `release/`.
 *
 * Steps:
 *   1. Build browser extensions (scripts/build-extensions.mjs) unless --no-extensions-build,
 *      then stage extensions/dist/goliath-{chrome,firefox}-<version>.{zip,xpi} into release/.
 *   2. Discover the NSIS installer in src-tauri/target/release/bundle/nsis (or --installer)
 *      and copy it to release/GoliathDownloadManager-<version>-Setup-x64.exe.
 *   3. Verify release/GoliathDownloadManager-<version>-portable-x64.zip (from `npm run portable:make`).
 *   4. Compute SHA-256 + sizes and write:
 *        release/latest.json      (updater manifest, docs/SPEC.md §5.6)
 *        release/SHA256SUMS.txt   (sha256sum-compatible checksums for all binary assets)
 *   5. Re-validate everything via checkReleaseDirectory().
 *
 * Usage:
 *   node scripts/release.mjs [options]
 *
 * Options:
 *   --version <ver>          Override version (default: package.json version)
 *   --tag <tag>              Release tag used in asset URLs (default: v<version>)
 *   --notes-file <path>      Markdown/text release notes file
 *                            (default: docs/release-notes/v<version>.md when present)
 *   --pub-date <iso>         Override manifest pub_date (default: SOURCE_DATE_EPOCH or now, UTC)
 *   --installer <path>       Explicit NSIS installer to stage (skips bundle discovery)
 *   --release-dir <dir>      Output directory (default: release)
 *   --no-extensions-build    Skip running scripts/build-extensions.mjs; use existing extensions/dist
 *   --check                  Only validate an existing release directory, do not generate anything
 *   -h, --help               Show this help
 *
 * Artifacts are resolved relative to the repository root. CLI paths are resolved
 * relative to the current working directory.
 */
import { spawnSync } from 'node:child_process';
import {
  closeSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readSync,
  readdirSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  APP_NAME,
  SHA256_RE,
  assetFilenames,
  buildUpdateManifest,
  checkReleaseDirectory,
  fileDigest,
  formatSha256Sums,
  normalizePubDate,
  normalizeVersion,
  serializeManifest,
  validateUpdateManifest,
} from './release-manifest.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const MZ_MAGIC = Buffer.from('MZ', 'ascii');
const ZIP_MAGIC = Buffer.from([0x50, 0x4b, 0x03, 0x04]);

function log(message) {
  console.log(`[release] ${message}`);
}

function fail(message) {
  throw new Error(message);
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function displayPath(filePath) {
  const rel = path.relative(ROOT, filePath);
  return rel && !rel.startsWith('..') && !path.isAbsolute(rel) ? rel.split(path.sep).join('/') : filePath;
}

function printHelp() {
  console.log(`Usage: node scripts/release.mjs [options]

Prepares release artifacts in release/: stages the NSIS installer and extension
packages, verifies the portable ZIP, and writes latest.json + SHA256SUMS.txt.

Options:
  --version <ver>         Override version (default: read from package.json).
  --tag <tag>             Release tag for asset URLs (default: v<version>).
  --notes-file <path>     Release notes file (default: docs/release-notes/v<version>.md if present).
  --pub-date <iso>        Manifest pub_date (default: SOURCE_DATE_EPOCH or current UTC time).
  --installer <path>      Explicit NSIS installer path (skips bundle/nsis discovery).
  --release-dir <dir>     Output directory (default: release).
  --no-extensions-build   Skip scripts/build-extensions.mjs and use existing extensions/dist.
  --check                 Only validate the existing release directory, then exit.
  -h, --help              Show this help.

Expected inputs:
  src-tauri/target/release/bundle/nsis/*setup*.exe   (or existing release installer / --installer)
  release/GoliathDownloadManager-<version>-portable-x64.zip   (npm run portable:make)
  extensions/dist/goliath-chrome-<version>.zip
  extensions/dist/goliath-firefox-<version>.zip
  extensions/dist/goliath-firefox-<version>.xpi
`);
}

function parseArgs(argv) {
  const opts = {
    version: null,
    tag: null,
    notesFile: null,
    pubDate: null,
    installer: null,
    releaseDir: null,
    noExtensionsBuild: false,
    check: false,
    help: false,
  };
  const valueFlags = {
    '--version': 'version',
    '--tag': 'tag',
    '--notes-file': 'notesFile',
    '--pub-date': 'pubDate',
    '--installer': 'installer',
    '--release-dir': 'releaseDir',
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      opts.help = true;
    } else if (arg === '--no-extensions-build') {
      opts.noExtensionsBuild = true;
    } else if (arg === '--check') {
      opts.check = true;
    } else {
      const eq = arg.indexOf('=');
      const flag = eq === -1 ? arg : arg.slice(0, eq);
      if (!Object.hasOwn(valueFlags, flag)) fail(`Unknown argument: ${arg}. Run with --help for usage.`);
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
      opts[valueFlags[flag]] = String(value).trim();
    }
  }
  return opts;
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
  return normalizeVersion(pkg.version, 'package.json version');
}

function readTauriVersion() {
  const confPath = path.join(ROOT, 'src-tauri', 'tauri.conf.json');
  if (!existsSync(confPath)) return null;
  try {
    return JSON.parse(readFileSync(confPath, 'utf8')).version ?? null;
  } catch {
    return null;
  }
}

function readCargoPackageVersion(tomlPath) {
  if (!existsSync(tomlPath)) return null;
  const toml = readFileSync(tomlPath, 'utf8');
  const section = toml.split(/^\[/m).find((part) => part.startsWith('package]'));
  if (!section) return null;
  const match = /^version\s*=\s*"([^"]+)"/m.exec(section);
  return match ? match[1] : null;
}

/**
 * The installer is built with the version from tauri.conf.json/Cargo.toml and the
 * main executable reports the Cargo package version. Refuse to generate a manifest
 * whose asset names disagree with what was actually built.
 */
function checkVersionConsistency(version) {
  const mismatches = [];
  const tauriVersion = readTauriVersion();
  const cargoVersion = readCargoPackageVersion(path.join(ROOT, 'src-tauri', 'Cargo.toml'));
  if (tauriVersion !== null && tauriVersion !== version) {
    mismatches.push(`src-tauri/tauri.conf.json has "${tauriVersion}"`);
  }
  if (cargoVersion !== null && cargoVersion !== version) {
    mismatches.push(`src-tauri/Cargo.toml has "${cargoVersion}"`);
  }
  if (mismatches.length > 0) {
    fail(
      `Version mismatch: preparing release ${version}, but ${mismatches.join(' and ')}. ` +
        'Update package.json, src-tauri/tauri.conf.json and src-tauri/Cargo.toml together before building.',
    );
  }
  const hostVersion = readCargoPackageVersion(path.join(ROOT, 'native-host', 'Cargo.toml'));
  if (hostVersion !== null && hostVersion !== version) {
    log(`Note: native-host/Cargo.toml version is ${hostVersion} (app release is ${version}); asset names are unaffected.`);
  }
}

function readHead(filePath, length) {
  const fd = openSync(filePath, 'r');
  try {
    const buffer = Buffer.alloc(length);
    const bytesRead = readSync(fd, buffer, 0, length, 0);
    return buffer.subarray(0, bytesRead);
  } finally {
    closeSync(fd);
  }
}

function assertMagic(filePath, magic, description) {
  const head = readHead(filePath, magic.length);
  if (head.length < magic.length || !head.equals(magic)) {
    fail(`${description} does not look valid (unexpected file header): ${displayPath(filePath)}`);
  }
}

function requireNonEmptyFile(filePath, description) {
  if (!existsSync(filePath) || !statSync(filePath).isFile()) fail(`${description} not found: ${displayPath(filePath)}`);
  if (statSync(filePath).size <= 0) fail(`${description} is empty: ${displayPath(filePath)}`);
}

function resolveNotes({ notesFile, version }) {
  if (notesFile) {
    const filePath = path.resolve(process.cwd(), notesFile);
    if (!existsSync(filePath) || !statSync(filePath).isFile()) fail(`Notes file not found: ${filePath}`);
    const notes = readFileSync(filePath, 'utf8').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').trim();
    if (!notes) fail(`Notes file is empty: ${filePath}`);
    return { notes, source: displayPath(filePath) };
  }
  const defaultPath = path.join(ROOT, 'docs', 'release-notes', `v${version}.md`);
  if (existsSync(defaultPath) && statSync(defaultPath).isFile()) {
    const notes = readFileSync(defaultPath, 'utf8').replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').trim();
    if (notes) return { notes, source: displayPath(defaultPath) };
  }
  return {
    notes: `${APP_NAME} ${version}\n\nSee SHA256SUMS.txt for SHA-256 checksums of all release assets.`,
    source: 'generated default',
  };
}

function resolvePubDate(explicit) {
  if (explicit) return normalizePubDate(explicit, '--pub-date');
  const epoch = (process.env.SOURCE_DATE_EPOCH || '').trim();
  if (/^\d+$/.test(epoch)) {
    const ms = Number(epoch) * 1000;
    if (!Number.isFinite(ms)) fail(`Invalid SOURCE_DATE_EPOCH value "${epoch}".`);
    return new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z');
  }
  return new Date().toISOString().replace(/\.\d+Z$/, 'Z');
}

function runExtensionBuild() {
  const scriptPath = path.join(ROOT, 'scripts', 'build-extensions.mjs');
  if (!existsSync(scriptPath)) {
    log('scripts/build-extensions.mjs not found; skipping extension build and using existing extensions/dist artifacts.');
    return;
  }
  log('Building browser extensions (scripts/build-extensions.mjs)...');
  const result = spawnSync(process.execPath, [scriptPath], { cwd: ROOT, stdio: 'inherit' });
  if (result.error) fail(`Could not run extension build: ${result.error.message}`);
  if (result.status !== 0) {
    fail(
      `Extension build failed with exit code ${result.status}. Fix the build, or pass --no-extensions-build to reuse existing extensions/dist artifacts.`,
    );
  }
}

function discoverInstaller(version, nsisDir) {
  if (!existsSync(nsisDir) || !statSync(nsisDir).isDirectory()) return null;
  let names = [];
  try {
    names = readdirSync(nsisDir);
  } catch {
    return null;
  }
  const candidates = names
    .filter((name) => /\.exe$/i.test(name))
    .filter((name) => !/^uninstall/i.test(name))
    .map((name) => {
      const lower = name.toLowerCase();
      let score = 0;
      if (lower.includes('setup')) score += 4;
      if (lower.includes(version.toLowerCase())) score += 2;
      if (lower.includes('x64') || lower.includes('x86_64')) score += 1;
      let mtime = 0;
      try {
        mtime = statSync(path.join(nsisDir, name)).mtimeMs;
      } catch {
        mtime = 0;
      }
      return { name, score, mtime };
    })
    .sort((a, b) => b.score - a.score || b.mtime - a.mtime || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  if (candidates.length === 0) return null;
  return path.join(nsisDir, candidates[0].name);
}

function stageInstaller({ explicitInstaller, version, releaseDir, installerFilename }) {
  const destPath = path.join(releaseDir, installerFilename);
  const nsisDir = path.join(ROOT, 'src-tauri', 'target', 'release', 'bundle', 'nsis');

  if (explicitInstaller) {
    const srcPath = path.resolve(process.cwd(), explicitInstaller);
    if (!existsSync(srcPath) || !statSync(srcPath).isFile()) fail(`Installer not found: ${srcPath}`);
    if (path.resolve(srcPath) !== path.resolve(destPath)) copyFileSync(srcPath, destPath);
    log(`Staged installer (from --installer): ${displayPath(srcPath)} -> release/${installerFilename}`);
    return destPath;
  }

  const discovered = discoverInstaller(version, nsisDir);
  if (discovered) {
    copyFileSync(discovered, destPath);
    log(`Staged installer: ${displayPath(discovered)} -> release/${installerFilename}`);
    return destPath;
  }

  if (existsSync(destPath) && statSync(destPath).isFile()) {
    log(`No NSIS installer found in ${displayPath(nsisDir)}; reusing existing release/${installerFilename}.`);
    return destPath;
  }

  fail(
    [
      'Installer not found.',
      `Looked for *setup*.exe in: ${displayPath(nsisDir)}`,
      `and for an existing: release/${installerFilename}`,
      'Build it first with `npm run tauri:build`, or pass `--installer <path>`.',
    ].join('\n'),
  );
}

function stagePortable({ releaseDir, portableFilename }) {
  const portablePath = path.join(releaseDir, portableFilename);
  if (!existsSync(portablePath) || !statSync(portablePath).isFile()) {
    fail(
      [
        `Portable ZIP not found: release/${portableFilename}`,
        'Build it first with `npm run portable:make` (after `npm run tauri:build`).',
      ].join('\n'),
    );
  }
  return portablePath;
}

function stageExtensions({ version, releaseDir, filenames }) {
  const distDir = path.join(ROOT, 'extensions', 'dist');
  const specs = [
    { label: 'Chrome extension ZIP', filename: filenames.chrome },
    { label: 'Firefox extension ZIP', filename: filenames.firefoxZip },
    { label: 'Firefox add-on XPI', filename: filenames.firefoxXpi },
  ];

  const missing = specs.filter((spec) => !existsSync(path.join(distDir, spec.filename))).map((spec) => spec.filename);
  if (missing.length > 0) {
    fail(
      [
        `Missing extension artifact(s) in extensions/dist for version ${version}:`,
        ...missing.map((name) => `  - extensions/dist/${name}`),
        'Build them with `npm run extensions:build` (omit --no-extensions-build), or make sure the extension build uses the same version.',
      ].join('\n'),
    );
  }

  for (const spec of specs) {
    const srcPath = path.join(distDir, spec.filename);
    if (statSync(srcPath).size <= 0) fail(`${spec.label} is empty: ${displayPath(srcPath)}`);
    assertMagic(srcPath, ZIP_MAGIC, spec.label);
    const destPath = path.join(releaseDir, spec.filename);
    if (path.resolve(srcPath) !== path.resolve(destPath)) {
      copyFileSync(srcPath, destPath);
      log(`Staged ${spec.label.toLowerCase()}: extensions/dist/${spec.filename} -> release/${spec.filename}`);
    } else {
      log(`Using existing ${spec.label.toLowerCase()}: release/${spec.filename}`);
    }
  }
}

async function printVerification(result) {
  for (const check of result.checks) {
    if (!check.ok) console.error(`  FAIL ${check.name}${check.detail ? ` - ${check.detail}` : ''}`);
  }
}

async function runCheckOnly(opts) {
  const releaseDir = opts.releaseDir ? path.resolve(process.cwd(), opts.releaseDir) : path.join(ROOT, 'release');
  const expectedVersion = opts.version ? normalizeVersion(opts.version, '--version') : undefined;
  const result = await checkReleaseDirectory(releaseDir, { expectedVersion, expectedTag: opts.tag ?? undefined });
  if (!result.ok) {
    console.error(`[release] Verification FAILED for ${releaseDir}:`);
    for (const error of result.errors) console.error(`  - ${error}`);
    process.exit(1);
  }
  log(`OK: ${displayPath(releaseDir)}/latest.json and SHA256SUMS.txt are valid (${result.checks.length} checks passed).`);
  if (result.manifest) {
    const { installer, portable } = result.manifest.assets;
    log(`  version ${result.manifest.version}, tag URLs checked${opts.tag ? ` (${opts.tag})` : ''}`);
    log(`  installer: ${installer.filename} (${installer.size} bytes)`);
    log(`  portable:  ${portable.filename} (${portable.size} bytes)`);
  }
}

async function runPrepare(opts) {
  const version = opts.version ? normalizeVersion(opts.version, '--version') : readPackageVersion();
  const packageVersion = readPackageVersion();
  if (opts.version && version !== packageVersion) {
    log(`WARNING: version override ${version} differs from package.json version ${packageVersion}.`);
    log(`         Make sure the installer and extension artifacts were built for ${version}.`);
  }
  checkVersionConsistency(version);
  const tag = (opts.tag ?? `v${version}`).trim();
  if (!tag) fail('--tag must not be empty.');
  if (/\s/.test(tag)) fail(`Invalid release tag "${tag}": tags must not contain whitespace.`);

  const releaseDir = opts.releaseDir ? path.resolve(process.cwd(), opts.releaseDir) : path.join(ROOT, 'release');
  const filenames = assetFilenames(version);
  log(`Preparing Goliath Download Manager ${version} (tag: ${tag})`);
  log(`Release directory: ${displayPath(releaseDir)}`);

  // 1. Extensions
  if (opts.noExtensionsBuild) {
    log('Skipping extension build (--no-extensions-build); using existing extensions/dist artifacts.');
  } else {
    runExtensionBuild();
  }

  mkdirSync(releaseDir, { recursive: true });
  stageExtensions({ version, releaseDir, filenames });

  // 2. Installer
  const installerPath = stageInstaller({
    explicitInstaller: opts.installer,
    version,
    releaseDir,
    installerFilename: filenames.installer,
  });
  requireNonEmptyFile(installerPath, 'Installer');
  assertMagic(installerPath, MZ_MAGIC, 'Installer');

  // 3. Portable ZIP
  const portablePath = stagePortable({ releaseDir, portableFilename: filenames.portable });
  requireNonEmptyFile(portablePath, 'Portable ZIP');
  assertMagic(portablePath, ZIP_MAGIC, 'Portable ZIP');

  // 4. Notes, pub_date and hashes
  const { notes, source: notesSource } = resolveNotes({ notesFile: opts.notesFile, version });
  const pubDate = resolvePubDate(opts.pubDate);
  log(`Release notes: ${notesSource} (${notes.length} chars)`);
  log(`pub_date: ${pubDate}`);

  const installerDigest = await fileDigest(installerPath);
  const portableDigest = await fileDigest(portablePath);
  const chromeDigest = await fileDigest(path.join(releaseDir, filenames.chrome));
  const firefoxZipDigest = await fileDigest(path.join(releaseDir, filenames.firefoxZip));
  const firefoxXpiDigest = await fileDigest(path.join(releaseDir, filenames.firefoxXpi));

  const manifest = buildUpdateManifest({
    version,
    notes,
    pubDate,
    tag,
    installer: { filename: filenames.installer, sha256: installerDigest.sha256, size: installerDigest.size },
    portable: { filename: filenames.portable, sha256: portableDigest.sha256, size: portableDigest.size },
  });

  // Self-check before writing (catches programming errors early).
  const precheck = validateUpdateManifest(manifest, { expectedVersion: version, expectedTag: tag });
  if (!precheck.valid) fail(`Generated manifest failed validation:\n  - ${precheck.errors.join('\n  - ')}`);

  const latestJsonPath = path.join(releaseDir, 'latest.json');
  const sumsPath = path.join(releaseDir, 'SHA256SUMS.txt');

  writeFileSync(latestJsonPath, serializeManifest(manifest), 'utf8');
  log(`Wrote ${displayPath(latestJsonPath)} (pub_date ${pubDate})`);

  const sumsEntries = [
    { filename: filenames.installer, sha256: installerDigest.sha256 },
    { filename: filenames.portable, sha256: portableDigest.sha256 },
    { filename: filenames.chrome, sha256: chromeDigest.sha256 },
    { filename: filenames.firefoxZip, sha256: firefoxZipDigest.sha256 },
    { filename: filenames.firefoxXpi, sha256: firefoxXpiDigest.sha256 },
  ];
  for (const entry of sumsEntries) {
    if (!SHA256_RE.test(entry.sha256)) fail(`Internal error: invalid sha256 for ${entry.filename}.`);
  }
  writeFileSync(sumsPath, formatSha256Sums(sumsEntries), 'utf8');
  log(`Wrote ${displayPath(sumsPath)}`);

  // 5. Verify what is on disk
  const verification = await checkReleaseDirectory(releaseDir, { expectedVersion: version, expectedTag: tag });
  if (!verification.ok) {
    console.error('[release] Verification FAILED after writing files:');
    await printVerification(verification);
    fail(`Release verification failed with ${verification.errors.length} problem(s).`);
  }

  log('');
  log(`Release assets ready in ${displayPath(releaseDir)}/ (${verification.checks.length} checks passed):`);
  const allAssets = [
    { filename: filenames.installer, digest: installerDigest },
    { filename: filenames.portable, digest: portableDigest },
    { filename: filenames.chrome, digest: chromeDigest },
    { filename: filenames.firefoxZip, digest: firefoxZipDigest },
    { filename: filenames.firefoxXpi, digest: firefoxXpiDigest },
  ];
  for (const asset of allAssets) {
    log(`  ${asset.filename}`);
    log(`    ${formatBytes(asset.digest.size)} (${asset.digest.size} bytes)  sha256 ${asset.digest.sha256}`);
  }
  log(`  latest.json -> ${manifest.assets.installer.url}`);
  log(`  latest.json -> ${manifest.assets.portable.url}`);
  log(`  SHA256SUMS.txt (${sumsEntries.length} entries)`);
  log('');
  log('Next: upload the installer, portable ZIP, extension packages, latest.json and SHA256SUMS.txt to the GitHub Release.');
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }
  if (opts.check) {
    await runCheckOnly(opts);
    return;
  }
  await runPrepare(opts);
}

try {
  await main();
} catch (error) {
  console.error(`[release] ERROR: ${error.message}`);
  process.exit(1);
}

#!/usr/bin/env node
/**
 * Goliath Download Manager — reproducible brand asset generator.
 *
 * Renders every raster/icon deliverable from the hand-crafted SVG sources in
 * `assets/` and validates the output (dimensions, PNG signatures, ICO frames):
 *
 *   assets/extension/icon{16,32,48,128}.png   <- assets/logo-mark.svg
 *   assets/readme-banner.png                  <- assets/readme-banner.svg  (1600x480)
 *   assets/social-preview.png                 <- assets/social-preview.svg (1280x640)
 *   src-tauri/icons/**                        <- Tauri CLI (`npx tauri icon`) from a
 *                                                1024px render of assets/logo-mark.svg,
 *                                                plus icon-256.png / icon-512.png
 *   public/favicon.svg, src/assets/logo-mark.svg <- synced copies of assets/logo-mark.svg
 *
 * All banner/lockup SVGs contain outlined text paths only (no live <text>), so
 * rendering is deterministic and does not need fonts installed on the build host.
 *
 * Usage:
 *   npm run brand:build                                  # everything
 *   node scripts/generate-brand-assets.mjs               # everything
 *   node scripts/generate-brand-assets.mjs --skip-icons  # PNG banners + extension icons only
 *   node scripts/generate-brand-assets.mjs --icons-only  # sync + extension icons + Tauri icons
 *   node scripts/generate-brand-assets.mjs --fallback-icons
 *                                                        # skip Tauri CLI, build ICO/PNGs in JS
 *   node scripts/generate-brand-assets.mjs --help
 *
 * Requirements: Node 20+, `sharp`, `@resvg/resvg-js` (devDependencies) and,
 * unless `--fallback-icons` is passed, `@tauri-apps/cli` (devDependency; the
 * script invokes its local `tauri.js` binary directly — the same command as
 * `npx tauri icon <png> -o src-tauri/icons`).
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';

const __filename = fileURLToPath(import.meta.url);
const ROOT = path.resolve(path.dirname(__filename), '..');
const require = createRequire(path.join(ROOT, 'package.json'));

let Resvg;
let sharp;
try {
  ({ Resvg } = require('@resvg/resvg-js'));
  sharp = require('sharp');
} catch (error) {
  console.error(
    '[brand] Missing devDependencies. Run `npm install` first (needs sharp and @resvg/resvg-js).',
  );
  console.error(String(error?.message ?? error));
  process.exit(1);
}

// ---------------------------------------------------------------------------
// Paths & constants
// ---------------------------------------------------------------------------
const ASSETS_DIR = path.join(ROOT, 'assets');
const MARK_SVG = path.join(ASSETS_DIR, 'logo-mark.svg');
const EXTENSION_DIR = path.join(ASSETS_DIR, 'extension');
const TAURI_ICONS_DIR = path.join(ROOT, 'src-tauri', 'icons');
const BANNERS = [
  {
    svg: path.join(ASSETS_DIR, 'readme-banner.svg'),
    png: path.join(ASSETS_DIR, 'readme-banner.png'),
    width: 1600,
    height: 480,
  },
  {
    svg: path.join(ASSETS_DIR, 'social-preview.svg'),
    png: path.join(ASSETS_DIR, 'social-preview.png'),
    width: 1280,
    height: 640,
  },
];
const EXTENSION_SIZES = [16, 32, 48, 128];
const UI_SYNC = [
  [path.join(ASSETS_DIR, 'logo-mark.svg'), path.join(ROOT, 'public', 'favicon.svg')],
  [path.join(ASSETS_DIR, 'logo-mark.svg'), path.join(ROOT, 'src', 'assets', 'logo-mark.svg')],
];

const PACKAGE_ICONS = {
  'icon-256.png': 256,
  'icon-512.png': 512,
};
const FALLBACK_ICON_PNGS = {
  '32x32.png': 32,
  '64x64.png': 64,
  '128x128.png': 128,
  '128x128@2x.png': 256,
  'icon.png': 512,
  ...PACKAGE_ICONS,
  'Square30x30Logo.png': 30,
  'Square44x44Logo.png': 44,
  'Square71x71Logo.png': 71,
  'Square89x89Logo.png': 89,
  'Square107x107Logo.png': 107,
  'Square142x142Logo.png': 142,
  'Square150x150Logo.png': 150,
  'Square284x284Logo.png': 284,
  'Square310x310Logo.png': 310,
  'StoreLogo.png': 50,
};
const ICO_FRAME_SIZES = [16, 24, 32, 48, 64, 128, 256];
const REQUIRED_ICON_FILES = [
  'icon.ico',
  '32x32.png',
  '128x128.png',
  '128x128@2x.png',
  'icon.png',
  'icon-256.png',
  'icon-512.png',
];

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------
const HELP = `Goliath brand asset generator

Usage: node scripts/generate-brand-assets.mjs [options]

Options:
  --skip-icons       Skip src-tauri/icons generation (keeps extension icons + PNG art)
  --icons-only       Only sync UI copies, extension icons and src-tauri/icons
  --fallback-icons   Do not invoke the Tauri CLI; build PNGs + ICO in JavaScript
  -h, --help         Show this help

Outputs:
  public/favicon.svg, src/assets/logo-mark.svg   (synced from assets/logo-mark.svg)
  assets/extension/icon{16,32,48,128}.png
  assets/readme-banner.png                       1600x480
  assets/social-preview.png                      1280x640
  src-tauri/icons/icon.ico + PNG icon set + icon-256.png / icon-512.png
`;

const args = new Set(process.argv.slice(2));
if (args.has('-h') || args.has('--help')) {
  console.log(HELP);
  process.exit(0);
}
const knownFlags = new Set(['--skip-icons', '--icons-only', '--fallback-icons']);
const unknown = [...args].filter((flag) => !knownFlags.has(flag));
if (unknown.length > 0) {
  console.error(`[brand] Unknown option(s): ${unknown.join(', ')}\n`);
  console.error(HELP);
  process.exit(2);
}
const options = {
  skipIcons: args.has('--skip-icons'),
  iconsOnly: args.has('--icons-only'),
  fallbackIcons: args.has('--fallback-icons'),
};
if (options.skipIcons && options.iconsOnly) {
  console.error('[brand] --skip-icons and --icons-only cannot be combined.');
  process.exit(2);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------
function log(message) {
  console.log(`[brand] ${message}`);
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function formatBytes(bytes) {
  return bytes >= 1024 * 1024
    ? `${(bytes / (1024 * 1024)).toFixed(1)} MB`
    : `${(bytes / 1024).toFixed(1)} kB`;
}

function readSvg(file) {
  assert(fs.existsSync(file), `SVG source not found: ${path.relative(ROOT, file)}`);
  const svg = fs.readFileSync(file, 'utf8');
  assert(svg.includes('<svg'), `Not an SVG document: ${path.relative(ROOT, file)}`);
  return svg;
}

function assertOutlineOnly(svg, label) {
  // Banners and lockups are exported with outlined text for deterministic output.
  const liveText = svg.match(/<text[\s>]/g);
  assert(!liveText, `${label} contains live <text>; outline text to paths before rasterizing.`);
}

/**
 * Rasterize an SVG with resvg (vector -> pixels at the exact target size).
 * @returns {{ buffer: Buffer, width: number, height: number }}
 */
function rasterize(file, { width, height, label = path.basename(file) } = {}) {
  const svg = readSvg(file);
  const resvgOptions = {
    font: { loadSystemFonts: false },
    background: 'rgba(0, 0, 0, 0)',
  };
  if (width) {
    resvgOptions.fitTo = { mode: 'width', value: width };
  }
  const rendered = new Resvg(svg, resvgOptions).render();
  const buffer = rendered.asPng();
  if (width) assert(rendered.width === width, `${label}: expected width ${width}, got ${rendered.width}`);
  if (height) assert(rendered.height === height, `${label}: expected height ${height}, got ${rendered.height}`);
  return { buffer, width: rendered.width, height: rendered.height };
}

async function verifyPng(file, expectedWidth, expectedHeight) {
  const buffer = fs.readFileSync(file);
  assert(buffer.length > 64, `${path.relative(ROOT, file)} is empty or truncated`);
  const pngSignature = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  assert(buffer.subarray(0, 8).equals(pngSignature), `${path.relative(ROOT, file)} is not a PNG`);
  const meta = await sharp(buffer).metadata();
  assert(meta.format === 'png', `${path.relative(ROOT, file)} is not PNG (${meta.format})`);
  if (expectedWidth) assert(meta.width === expectedWidth, `${path.relative(ROOT, file)} width ${meta.width} != ${expectedWidth}`);
  if (expectedHeight) assert(meta.height === expectedHeight, `${path.relative(ROOT, file)} height ${meta.height} != ${expectedHeight}`);
  return meta;
}

async function writePng(file, buffer, expectedWidth, expectedHeight) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, buffer);
  await verifyPng(file, expectedWidth, expectedHeight);
}

async function renderPng(file, outFile, width, height, label) {
  const { buffer, width: w, height: h } = rasterize(file, { width, height, label });
  await writePng(outFile, buffer, width ?? w, height ?? h);
  log(`rendered ${path.relative(ROOT, outFile)} (${w}x${h}, ${formatBytes(buffer.length)})`);
}

// ---------------------------------------------------------------------------
// Step 1 — sync mark copies used by the frontend / favicon
// ---------------------------------------------------------------------------
function syncUiCopies() {
  for (const [from, to] of UI_SYNC) {
    const source = readSvg(from);
    fs.mkdirSync(path.dirname(to), { recursive: true });
    const current = fs.existsSync(to) ? fs.readFileSync(to, 'utf8') : null;
    if (current === source) {
      log(`synced ${path.relative(ROOT, to)} (already up to date)`);
    } else {
      fs.writeFileSync(to, source);
      log(`synced ${path.relative(ROOT, to)}`);
    }
  }
}

// ---------------------------------------------------------------------------
// Step 2 — extension icons
// ---------------------------------------------------------------------------
async function generateExtensionIcons() {
  for (const size of EXTENSION_SIZES) {
    const out = path.join(EXTENSION_DIR, `icon${size}.png`);
    await renderPng(MARK_SVG, out, size, size, `extension icon ${size}`);
  }
}

// ---------------------------------------------------------------------------
// Step 3 — README banner + social preview
// ---------------------------------------------------------------------------
async function generateBanners() {
  for (const banner of BANNERS) {
    const svg = readSvg(banner.svg);
    assertOutlineOnly(svg, path.relative(ROOT, banner.svg));
    const { buffer, width, height } = rasterize(banner.svg, {
      width: banner.width,
      height: banner.height,
      label: path.basename(banner.svg),
    });
    assert(width === banner.width && height === banner.height, `${path.basename(banner.svg)} rendered ${width}x${height}`);
    await writePng(banner.png, buffer, banner.width, banner.height);
    log(`rendered ${path.relative(ROOT, banner.png)} (${width}x${height}, ${formatBytes(buffer.length)})`);
  }
}

// ---------------------------------------------------------------------------
// Step 4 — ICO helpers (validation + JS fallback writer)
// ---------------------------------------------------------------------------
function parseIco(buffer) {
  assert(buffer.length >= 6, 'ICO file too small');
  const reserved = buffer.readUInt16LE(0);
  const type = buffer.readUInt16LE(2);
  const count = buffer.readUInt16LE(4);
  assert(reserved === 0 && type === 1, `Invalid ICO header (reserved=${reserved}, type=${type})`);
  assert(count > 0 && count <= 64, `Invalid ICO image count: ${count}`);
  const entries = [];
  for (let i = 0; i < count; i += 1) {
    const offset = 6 + i * 16;
    assert(offset + 16 <= buffer.length, 'Truncated ICO directory');
    const width = buffer[offset] === 0 ? 256 : buffer[offset];
    const height = buffer[offset + 1] === 0 ? 256 : buffer[offset + 1];
    const bpp = buffer.readUInt16LE(offset + 6);
    const bytesInRes = buffer.readUInt32LE(offset + 8);
    const imageOffset = buffer.readUInt32LE(offset + 12);
    assert(width === height, `Non-square ICO frame ${width}x${height}`);
    assert(bytesInRes > 0, `ICO frame ${width}px has no data`);
    assert(imageOffset >= 6 + count * 16 && imageOffset + bytesInRes <= buffer.length, `ICO frame ${width}px out of bounds`);
    const data = buffer.subarray(imageOffset, imageOffset + bytesInRes);
    const isPng = data.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
    let format = 'PNG';
    if (!isPng) {
      format = 'BMP';
      assert(data.length >= 40, `ICO frame ${width}px has invalid DIB header`);
      const dibSize = data.readUInt32LE(0);
      assert(dibSize >= 40, `ICO frame ${width}px has invalid DIB size ${dibSize}`);
      const dibWidth = data.readInt32LE(4);
      const dibHeight = Math.abs(data.readInt32LE(8)) / 2; // XOR + AND masks
      assert(dibWidth === width && dibHeight === height, `ICO frame ${width}px DIB claims ${dibWidth}x${dibHeight}`);
    }
    entries.push({ width, height, bpp, bytesInRes, imageOffset, format });
  }
  return entries;
}

async function validateIco(file) {
  const buffer = fs.readFileSync(file);
  const entries = parseIco(buffer);
  for (const entry of entries) {
    if (entry.format === 'PNG') {
      const data = buffer.subarray(entry.imageOffset, entry.imageOffset + entry.bytesInRes);
      const meta = await sharp(data).metadata();
      assert(meta.width === entry.width && meta.height === entry.height, `ICO PNG frame mismatch (${meta.width}x${meta.height})`);
    }
  }
  const sizes = new Set(entries.map((entry) => entry.width));
  for (const required of [16, 32, 48, 256]) {
    assert(sizes.has(required), `icon.ico is missing a ${required}x${required} frame`);
  }
  log(
    `validated ${path.relative(ROOT, file)} (${formatBytes(buffer.length)}; frames: ${entries
      .map((entry) => `${entry.width}x${entry.height} ${entry.format}`)
      .join(', ')})`,
  );
  return entries;
}

/** Build a Windows ICO container with PNG-compressed frames (Vista+ compatible). */
function buildIcoFromPngs(frames) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(frames.length, 4);
  const entries = [];
  let offset = 6 + frames.length * 16;
  for (const frame of frames) {
    const entry = Buffer.alloc(16);
    entry[0] = frame.size === 256 ? 0 : frame.size;
    entry[1] = frame.size === 256 ? 0 : frame.size;
    entry[2] = 0;
    entry[3] = 0;
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(frame.png.length, 8);
    entry.writeUInt32LE(offset, 12);
    entries.push(entry);
    offset += frame.png.length;
  }
  return Buffer.concat([header, ...entries, ...frames.map((frame) => frame.png)]);
}

// ---------------------------------------------------------------------------
// Step 5 — src-tauri/icons
// ---------------------------------------------------------------------------
function hasTauriCli() {
  return fs.existsSync(path.join(ROOT, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'));
}

function runTauriIconCli(inputPng, iconsDir) {
  const cli = path.join(ROOT, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
  log(`running local Tauri CLI: tauri icon ${path.basename(inputPng)} -o ${path.relative(ROOT, iconsDir)}`);
  const result = spawnSync(process.execPath, [cli, 'icon', inputPng, '-o', iconsDir], {
    cwd: ROOT,
    stdio: 'inherit',
  });
  if (result.error) {
    log(`Tauri CLI failed to start: ${result.error.message}`);
    return false;
  }
  if (result.status !== 0) {
    log(`Tauri CLI exited with status ${result.status}`);
    return false;
  }
  return true;
}

async function generateFallbackIcons() {
  fs.mkdirSync(TAURI_ICONS_DIR, { recursive: true });
  for (const [name, size] of Object.entries(FALLBACK_ICON_PNGS)) {
    const { buffer } = rasterize(MARK_SVG, { width: size });
    await writePng(path.join(TAURI_ICONS_DIR, name), buffer, size, size);
  }
  const frames = [];
  for (const size of ICO_FRAME_SIZES) {
    const { buffer } = rasterize(MARK_SVG, { width: size });
    frames.push({ size, png: buffer });
  }
  const ico = buildIcoFromPngs(frames);
  fs.writeFileSync(path.join(TAURI_ICONS_DIR, 'icon.ico'), ico);
  log(`built icon.ico in JavaScript (${formatBytes(ico.length)}; ${ICO_FRAME_SIZES.join(', ')}px)`);
}

async function ensurePackageIconExtras() {
  // Convenience copies requested for packaging (not emitted by default `tauri icon`).
  for (const [name, size] of Object.entries(PACKAGE_ICONS)) {
    const target = path.join(TAURI_ICONS_DIR, name);
    const { buffer } = rasterize(MARK_SVG, { width: size });
    await writePng(target, buffer, size, size);
    log(`wrote ${path.relative(ROOT, target)} (${size}x${size}, ${formatBytes(buffer.length)})`);
  }
}

async function generateTauriIcons() {
  fs.mkdirSync(TAURI_ICONS_DIR, { recursive: true });
  let cliSucceeded = false;
  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'goliath-brand-'));
  try {
    const source1024 = path.join(tempDir, 'app-icon-1024.png');
    const { buffer } = rasterize(MARK_SVG, { width: 1024 });
    fs.writeFileSync(source1024, buffer);
    log(`rendered 1024px icon master (${formatBytes(buffer.length)})`);

    if (!options.fallbackIcons && hasTauriCli()) {
      cliSucceeded = runTauriIconCli(source1024, TAURI_ICONS_DIR);
    } else if (!options.fallbackIcons) {
      log('local Tauri CLI not found; using JavaScript fallback icon writer');
    }
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }

  if (!cliSucceeded) {
    if (!options.fallbackIcons) log('falling back to JavaScript icon generation');
    await generateFallbackIcons();
  }

  // `tauri icon` creates the standard set; top up any missing derived files and add 256/512 helpers.
  const missingOptional = Object.entries(FALLBACK_ICON_PNGS).filter(
    ([name]) => !(name in PACKAGE_ICONS) && !fs.existsSync(path.join(TAURI_ICONS_DIR, name)),
  );
  if (missingOptional.length > 0) {
    log(`top-up missing icon files: ${missingOptional.map(([name]) => name).join(', ')}`);
    for (const [name, size] of missingOptional) {
      const { buffer } = rasterize(MARK_SVG, { width: size });
      await writePng(path.join(TAURI_ICONS_DIR, name), buffer, size, size);
    }
  }
  if (!fs.existsSync(path.join(TAURI_ICONS_DIR, 'icon.ico'))) {
    await generateFallbackIcons();
  }
  await ensurePackageIconExtras();

  for (const name of REQUIRED_ICON_FILES) {
    assert(fs.existsSync(path.join(TAURI_ICONS_DIR, name)), `Missing required icon file: src-tauri/icons/${name}`);
  }
  for (const [name, size] of Object.entries({ ...FALLBACK_ICON_PNGS })) {
    const file = path.join(TAURI_ICONS_DIR, name);
    if (fs.existsSync(file)) await verifyPng(file, size, size);
  }
  await validateIco(path.join(TAURI_ICONS_DIR, 'icon.ico'));
  log(
    cliSucceeded
      ? 'src-tauri/icons generated with Tauri CLI and validated'
      : 'src-tauri/icons generated with JavaScript fallback and validated',
  );
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------
async function main() {
  const startedAt = Date.now();
  log(`workspace: ${ROOT}`);
  syncUiCopies();

  await generateExtensionIcons();
  if (!options.iconsOnly) {
    await generateBanners();
  }

  if (!options.skipIcons) {
    await generateTauriIcons();
  } else {
    log('skipping src-tauri/icons (--skip-icons)');
  }

  const seconds = ((Date.now() - startedAt) / 1000).toFixed(1);
  log(`done in ${seconds}s`);
}

main().catch((error) => {
  console.error(`\n[brand] FAILED: ${error?.stack ?? error}`);
  process.exit(1);
});

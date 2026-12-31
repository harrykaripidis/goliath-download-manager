#!/usr/bin/env node
/**
 * prepare-sidecar.mjs
 *
 * Builds the native messaging host (`native-host/`, binary `goliath-native-host`)
 * in release mode and stages it where Tauri expects `externalBin` sidecars:
 *
 *   src-tauri/binaries/goliath-native-host-<target-triple>[.exe]
 *   src-tauri/binaries/goliath-native-host[.exe]            (unversioned convenience copy)
 *
 * Tauri config declares: "externalBin": ["binaries/goliath-native-host"].
 * At bundle time Tauri resolves the target-triple suffixed file and ships it next
 * to the main executable as `goliath-native-host.exe`.
 *
 * Target triple resolution order:
 *   1. --target <triple> / --target=<triple>
 *   2. TAURI_ENV_TARGET_TRIPLE environment variable
 *   3. host triple reported by `rustc -vV`
 *
 * Usage:
 *   node scripts/prepare-sidecar.mjs [--target <triple>] [--help]
 */
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const HOST_CRATE_DIR = path.join(ROOT, 'native-host');
const MANIFEST_REL = 'native-host/Cargo.toml';
const BIN_NAME = 'goliath-native-host';
const BINARIES_DIR = path.join(ROOT, 'src-tauri', 'binaries');
const TRIPLE_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]*$/;

function log(message) {
  console.log(`[sidecar] ${message}`);
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function printHelp() {
  console.log(`Usage: node scripts/prepare-sidecar.mjs [options]

Builds native-host/ in release mode and copies the binary to
src-tauri/binaries/goliath-native-host-<target-triple>[.exe].

Options:
  --target <triple>   Build for a specific Rust target triple (default: host triple,
                      or TAURI_ENV_TARGET_TRIPLE when set).
  -h, --help          Show this help.

Environment:
  TAURI_ENV_TARGET_TRIPLE   Target triple injected by Tauri when building with --target.
  CARGO_TARGET_DIR          Custom cargo target directory (resolved from the repo root).
`);
}

function fail(message) {
  throw new Error(message);
}

function parseArgs(argv) {
  const opts = { target: null, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') {
      opts.help = true;
    } else if (arg === '--target') {
      const value = argv[i + 1];
      if (!value || value.startsWith('-')) fail('--target requires a target triple value.');
      opts.target = value.trim();
      i += 1;
    } else if (arg.startsWith('--target=')) {
      opts.target = arg.slice('--target='.length).trim();
      if (!opts.target) fail('--target requires a target triple value.');
    } else {
      fail(`Unknown argument: ${arg}. Run with --help for usage.`);
    }
  }
  if (opts.target !== null && !TRIPLE_RE.test(opts.target)) {
    fail(`Invalid target triple "${opts.target}". Expected something like x86_64-pc-windows-msvc.`);
  }
  return opts;
}

function run(command, args, options = {}) {
  if (options.capture) {
    const result = spawnSync(command, args, {
      cwd: options.cwd ?? ROOT,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    if (result.error) {
      throw new Error(`Failed to run \`${command}\`: ${result.error.message}`);
    }
    if (result.status !== 0) {
      const detail = `${result.stderr || ''}${result.stdout || ''}`.trim();
      throw new Error(
        `\`${command} ${args.join(' ')}\` exited with code ${result.status}${detail ? `:\n${detail}` : ''}`,
      );
    }
    return result.stdout;
  }

  const result = spawnSync(command, args, {
    cwd: options.cwd ?? ROOT,
    stdio: 'inherit',
  });
  if (result.error) {
    if (result.error.code === 'ENOENT') {
      throw new Error(
        `\`${command}\` was not found on PATH. Install the Rust toolchain (https://rustup.rs) and reopen your terminal.`,
      );
    }
    throw new Error(`Failed to run \`${command}\`: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`\`${command} ${args.join(' ')}\` failed with exit code ${result.status}.`);
  }
  return '';
}

function detectHostTriple() {
  let output;
  try {
    output = run('rustc', ['-vV'], { capture: true });
  } catch (error) {
    throw new Error(
      `Could not determine the Rust host target triple. Is Rust installed and on PATH?\n${error.message}`,
    );
  }
  const match = /^host:\s*(\S+)\s*$/m.exec(output);
  if (!match) fail('Could not parse "host:" from `rustc -vV` output.');
  return match[1];
}

function resolveTarget(opts) {
  const envTarget = (process.env.TAURI_ENV_TARGET_TRIPLE || '').trim() || null;
  if (envTarget && !TRIPLE_RE.test(envTarget)) {
    fail(`Invalid TAURI_ENV_TARGET_TRIPLE value "${envTarget}".`);
  }
  const explicit = opts.target || envTarget;
  if (explicit) {
    return { target: explicit, explicit: true, source: opts.target ? '--target' : 'TAURI_ENV_TARGET_TRIPLE' };
  }
  return { target: detectHostTriple(), explicit: false, source: 'rustc host' };
}

function resolveCargoTargetDir() {
  const envDir = (process.env.CARGO_TARGET_DIR || '').trim();
  if (envDir) return path.resolve(ROOT, envDir);
  return path.join(HOST_CRATE_DIR, 'target');
}

function findBuiltBinary(candidates) {
  for (const candidate of candidates) {
    if (existsSync(candidate) && statSync(candidate).isFile()) return candidate;
  }
  return null;
}

function listDirSafe(dir) {
  try {
    return readdirSync(dir).slice(0, 20);
  } catch {
    return [];
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    printHelp();
    return;
  }

  if (!existsSync(path.join(HOST_CRATE_DIR, 'Cargo.toml'))) {
    fail(`Native host crate not found at ${MANIFEST_REL}.`);
  }

  const { target, explicit, source } = resolveTarget(opts);
  const isWindowsTarget = target.includes('windows');
  const ext = isWindowsTarget ? '.exe' : '';
  const binaryName = `${BIN_NAME}${ext}`;

  log(`Target triple: ${target} (from ${source})`);
  log(`Building ${binaryName} in release mode...`);

  const cargoArgs = ['build', '--release', '--manifest-path', MANIFEST_REL];
  if (explicit) cargoArgs.push('--target', target);

  try {
    run('cargo', cargoArgs);
  } catch (error) {
    if (explicit) {
      throw new Error(
        `${error.message}\nHint: make sure the target is installed (\`rustup target add ${target}\`) and, when cross-compiling, that the required linker is configured.`,
      );
    }
    throw error;
  }

  const targetDir = resolveCargoTargetDir();
  const candidates = [];
  if (explicit) candidates.push(path.join(targetDir, target, 'release', binaryName));
  candidates.push(path.join(targetDir, 'release', binaryName));

  const builtPath = findBuiltBinary(candidates);
  if (!builtPath) {
    const searched = candidates.map((c) => `  - ${path.relative(ROOT, c)}`).join('\n');
    const nearby = [
      ...listDirSafe(path.join(targetDir, 'release')).map((n) => `  - ${path.relative(ROOT, path.join(targetDir, 'release', n))}`),
      ...(explicit
        ? listDirSafe(path.join(targetDir, target, 'release')).map(
            (n) => `  - ${path.relative(ROOT, path.join(targetDir, target, 'release', n))}`,
          )
        : []),
    ].join('\n');
    fail(
      `Cargo build succeeded but the native host binary was not found.\nSearched:\n${searched}\n` +
        `Is the binary named "${binaryName}" in native-host/Cargo.toml?\nNearby files:\n${nearby || '  (none)'}`,
    );
  }

  const stagedTriple = path.join(BINARIES_DIR, `${BIN_NAME}-${target}${ext}`);
  const stagedPlain = path.join(BINARIES_DIR, `${BIN_NAME}${ext}`);
  mkdirSync(BINARIES_DIR, { recursive: true });
  copyFileSync(builtPath, stagedTriple);
  copyFileSync(builtPath, stagedPlain);

  const size = statSync(stagedTriple).size;
  log(`Built:  ${path.relative(ROOT, builtPath)} (${formatBytes(size)})`);
  log(`Staged: ${path.relative(ROOT, stagedTriple)}`);
  log(`Staged: ${path.relative(ROOT, stagedPlain)}`);
  log('Sidecar is ready for `tauri dev` / `tauri build`.');
}

try {
  main();
} catch (error) {
  console.error(`[sidecar] ERROR: ${error.message}`);
  process.exit(1);
}

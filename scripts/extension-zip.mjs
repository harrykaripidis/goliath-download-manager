/*
 * Goliath Download Manager — tiny deterministic ZIP writer/reader (pure Node).
 *
 * Used by scripts/build-extensions.mjs to package the browser extensions and by
 * tests/extensions.test.mjs to verify the artifacts. Deflate compression via
 * node:zlib, fixed timestamps, forward-slash paths, manifest.json first — the
 * same inputs always produce byte-identical archives.
 */
import { deflateRawSync, inflateRawSync } from "node:zlib";

const LOCAL_FILE_HEADER = 0x04034b50;
const CENTRAL_DIR_HEADER = 0x02014b50;
const END_OF_CENTRAL_DIR = 0x06054b50;
const UTF8_FLAG = 0x0800;
const VERSION_NEEDED = 20;
const VERSION_MADE_BY_UNIX = (3 << 8) | 20;
const DEFAULT_DATE = new Date(Date.UTC(2026, 0, 1, 0, 0, 0));

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

export function crc32(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : Buffer.from(buffer || []);
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    crc = CRC_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function toDosDateTime(date) {
  const d = date instanceof Date && !Number.isNaN(date.getTime()) ? date : DEFAULT_DATE;
  const year = Math.min(2107, Math.max(1980, d.getUTCFullYear()));
  const month = Math.min(12, Math.max(1, d.getUTCMonth() + 1));
  const day = Math.min(31, Math.max(1, d.getUTCDate()));
  const time = (d.getUTCHours() << 11) | (d.getUTCMinutes() << 5) | Math.floor(d.getUTCSeconds() / 2);
  const dateBits = ((year - 1980) << 9) | (month << 5) | day;
  return { time, date: dateBits };
}

function normalizeEntryName(rawName) {
  if (typeof rawName !== "string" || rawName.length === 0) {
    throw new TypeError("ZIP entry name must be a non-empty string");
  }
  const name = rawName.replace(/\\/g, "/").replace(/^\.\//, "");
  if (name.startsWith("/") || name.includes("\0")) {
    throw new Error(`Unsafe ZIP entry name: ${rawName}`);
  }
  if (/^[A-Za-z]:/.test(name)) {
    throw new Error(`Unsafe ZIP entry name (drive path): ${rawName}`);
  }
  const segments = name.split("/");
  if (segments.some((segment) => segment === ".." || segment === ".")) {
    throw new Error(`Unsafe ZIP entry name (relative segment): ${rawName}`);
  }
  return name;
}

function resolveEntryDate(options) {
  if (options && options.date instanceof Date) {
    return options.date;
  }
  const epoch = options && options.sourceDateEpoch !== undefined ? options.sourceDateEpoch : process.env.SOURCE_DATE_EPOCH;
  if (epoch !== undefined && epoch !== null && String(epoch).trim() !== "") {
    const seconds = Number(epoch);
    if (Number.isFinite(seconds)) {
      return new Date(seconds * 1000);
    }
  }
  return DEFAULT_DATE;
}

/**
 * Build a ZIP archive.
 * entries: Array<{ name: string, data: Buffer|Uint8Array|string }> | Record<string, Buffer|Uint8Array|string>
 * options: { date?: Date, sourceDateEpoch?: number|string }
 * Returns a Buffer. Entry order: manifest.json first (when present), then by name.
 */
export function createZip(entries, options = {}) {
  const list = Array.isArray(entries)
    ? entries.map((entry) => ({ name: entry.name, data: entry.data }))
    : Object.entries(entries || {}).map(([name, data]) => ({ name, data }));

  const normalized = list.map((entry) => {
    const name = normalizeEntryName(entry.name);
    let data;
    if (typeof entry.data === "string") {
      data = Buffer.from(entry.data, "utf8");
    } else if (entry.data instanceof Uint8Array) {
      data = Buffer.from(entry.data);
    } else {
      throw new TypeError(`ZIP entry "${name}" needs Buffer/Uint8Array/string data`);
    }
    return { name, data };
  });

  const seen = new Set();
  for (const entry of normalized) {
    const key = entry.name.toLowerCase();
    if (seen.has(key)) {
      throw new Error(`Duplicate ZIP entry name: ${entry.name}`);
    }
    seen.add(key);
  }

  normalized.sort((a, b) => {
    if (a.name === "manifest.json") return -1;
    if (b.name === "manifest.json") return 1;
    return a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
  });

  const { time, date } = toDosDateTime(resolveEntryDate(options));
  const localChunks = [];
  const centralChunks = [];
  let offset = 0;

  for (const entry of normalized) {
    const nameBytes = Buffer.from(entry.name, "utf8");
    const isDirectory = entry.name.endsWith("/");
    const raw = isDirectory ? Buffer.alloc(0) : entry.data;
    const crc = crc32(raw);

    let method = 0;
    let compressed = raw;
    if (!isDirectory && raw.length > 0) {
      const deflated = deflateRawSync(raw, { level: 9 });
      if (deflated.length < raw.length) {
        method = 8;
        compressed = deflated;
      }
    }

    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(LOCAL_FILE_HEADER, 0);
    localHeader.writeUInt16LE(VERSION_NEEDED, 4);
    localHeader.writeUInt16LE(UTF8_FLAG, 6);
    localHeader.writeUInt16LE(method, 8);
    localHeader.writeUInt16LE(time, 10);
    localHeader.writeUInt16LE(date, 12);
    localHeader.writeUInt32LE(crc, 14);
    localHeader.writeUInt32LE(compressed.length, 18);
    localHeader.writeUInt32LE(raw.length, 22);
    localHeader.writeUInt16LE(nameBytes.length, 26);
    localHeader.writeUInt16LE(0, 28);

    localChunks.push(localHeader, nameBytes, compressed);

    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(CENTRAL_DIR_HEADER, 0);
    centralHeader.writeUInt16LE(VERSION_MADE_BY_UNIX, 4);
    centralHeader.writeUInt16LE(VERSION_NEEDED, 6);
    centralHeader.writeUInt16LE(UTF8_FLAG, 8);
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(time, 12);
    centralHeader.writeUInt16LE(date, 14);
    centralHeader.writeUInt32LE(crc, 16);
    centralHeader.writeUInt32LE(compressed.length, 20);
    centralHeader.writeUInt32LE(raw.length, 24);
    centralHeader.writeUInt16LE(nameBytes.length, 28);
    centralHeader.writeUInt16LE(0, 30);
    centralHeader.writeUInt16LE(0, 32);
    centralHeader.writeUInt16LE(0, 34);
    centralHeader.writeUInt16LE(0, 36);
    const externalAttrs = isDirectory ? ((0o040755 << 16) | 0x10) >>> 0 : (0o100644 << 16) >>> 0;
    centralHeader.writeUInt32LE(externalAttrs, 38);
    centralHeader.writeUInt32LE(offset, 42);
    centralChunks.push(centralHeader, nameBytes);

    offset += localHeader.length + nameBytes.length + compressed.length;
  }

  if (normalized.length > 0xffff) {
    throw new RangeError("Too many ZIP entries for a non-ZIP64 archive");
  }
  const centralDirectory = Buffer.concat(centralChunks);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(END_OF_CENTRAL_DIR, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(normalized.length, 8);
  eocd.writeUInt16LE(normalized.length, 10);
  eocd.writeUInt32LE(centralDirectory.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...localChunks, centralDirectory, eocd]);
}

/**
 * Parse and fully verify a ZIP archive: central directory, local headers,
 * decompression (stored/deflate), sizes, CRC-32 and safe entry names.
 * Returns Array<{ name, data: Buffer, size, compressedSize, crc32, method, isDirectory }>.
 */
export function readZipEntries(input) {
  const buf = Buffer.isBuffer(input) ? input : Buffer.from(input || []);
  if (buf.length < 22) {
    throw new Error("Not a ZIP archive: file is too small");
  }
  let eocdOffset = -1;
  const minOffset = Math.max(0, buf.length - 22 - 0xffff);
  for (let i = buf.length - 22; i >= minOffset; i--) {
    if (buf.readUInt32LE(i) === END_OF_CENTRAL_DIR) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) {
    throw new Error("Not a ZIP archive: end-of-central-directory record not found");
  }
  const diskNumber = buf.readUInt16LE(eocdOffset + 4);
  const cdDisk = buf.readUInt16LE(eocdOffset + 6);
  const entriesOnDisk = buf.readUInt16LE(eocdOffset + 8);
  const totalEntries = buf.readUInt16LE(eocdOffset + 10);
  const cdSize = buf.readUInt32LE(eocdOffset + 12);
  const cdOffset = buf.readUInt32LE(eocdOffset + 16);
  const commentLength = buf.readUInt16LE(eocdOffset + 20);
  if (diskNumber !== 0 || cdDisk !== 0) {
    throw new Error("Multi-disk ZIP archives are not supported");
  }
  if (entriesOnDisk !== totalEntries) {
    throw new Error("ZIP central directory entry count mismatch");
  }
  if (eocdOffset + 22 + commentLength > buf.length) {
    throw new Error("ZIP archive is truncated (comment)");
  }
  if (cdOffset + cdSize > eocdOffset) {
    throw new Error("ZIP central directory is out of bounds");
  }

  const entries = [];
  let pos = cdOffset;
  for (let index = 0; index < totalEntries; index++) {
    if (pos + 46 > cdOffset + cdSize) {
      throw new Error("ZIP central directory is truncated");
    }
    if (buf.readUInt32LE(pos) !== CENTRAL_DIR_HEADER) {
      throw new Error("ZIP central directory header signature mismatch");
    }
    const flags = buf.readUInt16LE(pos + 8);
    const method = buf.readUInt16LE(pos + 10);
    const expectedCrc = buf.readUInt32LE(pos + 16);
    const compressedSize = buf.readUInt32LE(pos + 20);
    const uncompressedSize = buf.readUInt32LE(pos + 24);
    const nameLength = buf.readUInt16LE(pos + 28);
    const extraLength = buf.readUInt16LE(pos + 30);
    const entryCommentLength = buf.readUInt16LE(pos + 32);
    const localOffset = buf.readUInt32LE(pos + 42);
    const nameStart = pos + 46;
    const nextPos = nameStart + nameLength + extraLength + entryCommentLength;
    if (nextPos > cdOffset + cdSize) {
      throw new Error("ZIP central directory entry is truncated");
    }
    const nameBytes = buf.subarray(nameStart, nameStart + nameLength);
    const name = nameBytes.toString((flags & UTF8_FLAG) !== 0 ? "utf8" : "latin1");
    // Re-use the writer's safety checks (also rejects traversal / absolute paths).
    normalizeEntryName(name);

    if (localOffset + 30 > buf.length) {
      throw new Error(`ZIP local header out of bounds for ${name}`);
    }
    if (buf.readUInt32LE(localOffset) !== LOCAL_FILE_HEADER) {
      throw new Error(`ZIP local header signature mismatch for ${name}`);
    }
    const localNameLength = buf.readUInt16LE(localOffset + 26);
    const localExtraLength = buf.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLength + localExtraLength;
    const dataEnd = dataStart + compressedSize;
    if (dataEnd > buf.length) {
      throw new Error(`ZIP entry data out of bounds for ${name}`);
    }
    const compressedData = buf.subarray(dataStart, dataEnd);
    let data;
    if (method === 0) {
      data = Buffer.from(compressedData);
    } else if (method === 8) {
      data = inflateRawSync(compressedData);
    } else {
      throw new Error(`Unsupported ZIP compression method ${method} for ${name}`);
    }
    if (data.length !== uncompressedSize) {
      throw new Error(`ZIP size mismatch for ${name}`);
    }
    if (crc32(data) !== expectedCrc) {
      throw new Error(`ZIP CRC-32 mismatch for ${name}`);
    }
    const isDirectory = name.endsWith("/");
    if (flags & 0x0001) {
      throw new Error(`Encrypted ZIP entries are not supported (${name})`);
    }
    entries.push({
      name,
      data,
      size: uncompressedSize,
      compressedSize,
      crc32: expectedCrc,
      method,
      isDirectory
    });
    pos = nextPos;
  }
  if (pos !== cdOffset + cdSize) {
    throw new Error("ZIP central directory has trailing bytes");
  }
  return entries;
}

/** Convenience map of entry name -> Buffer, while still verifying the whole archive. */
export function readZipMap(input) {
  const map = new Map();
  for (const entry of readZipEntries(input)) {
    map.set(entry.name, entry.data);
  }
  return map;
}

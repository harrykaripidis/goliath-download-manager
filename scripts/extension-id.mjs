/*
 * Goliath Download Manager — extension identity constants & Chrome ID derivation.
 *
 * Chrome derives an unpacked/packed extension's ID from the SHA-256 digest of
 * the DER-encoded SubjectPublicKeyInfo ("key" in manifest.json): the first 16
 * bytes are mapped nibble-by-nibble to a..p. Keeping this in one place lets the
 * build script and the tests verify the pinned ID independently.
 */
import { createHash } from "node:crypto";

/** Pinned Chrome extension ID (must equal the ID derived from CHROME_MANIFEST_KEY). */
export const CHROME_PINNED_ID = "joeegnkoklflfgmgdmjbedpndolidlob";

/** Base64 DER SPKI public key embedded in extensions/chrome/manifest.json ("key"). */
export const CHROME_MANIFEST_KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAlpv4ODk4R69l0eg09qGFvoJ4srIe5PCtjgHZMcUz+YRbkwQC7G+8aTi4i89W2Myw7/MvZWkiTPEJRf2C/lxUQYMhG+qTKYXtjflI6d+KTx8Xih9TKcgQUkAXZQeceGvYor3IN0QpqMOWiNKageTJOlQxtzH2+DmhXjJs9fkvnuhpznCDkZ3izvriOPIxr8QDrIZbVVVSBPzCQm7uGCLNwukXhm8UqvZFY2UpGfazwr4O+OSGQjyRx9D2lrWRBVqDz/HG43SzetRlYn7prS/RXv8M5ntMSHu1Gj0yBQfUWwDXnuwDUrZVbAWOYii9vbBUmr/u42rFrPY/2TJrOD0cOwIDAQAB";

export const FIREFOX_ADDON_ID = "goliath@goliath-download-manager.app";
export const EXTENSION_VERSION = "1.1.2";
export const EXTENSION_NAME = "Goliath Download Manager";
export const NATIVE_HOST_NAME = "com.goliath.download_manager";

/**
 * Convert a SHA-256 digest (Buffer/Uint8Array) into a 32-character Chrome
 * extension ID (each nibble 0..15 maps to 'a'..'p').
 */
export function chromeIdFromDigest(digest) {
  const bytes = digest instanceof Uint8Array ? digest : Buffer.from(digest || []);
  if (bytes.length < 16) {
    throw new RangeError("Chrome extension ID derivation needs at least 16 digest bytes");
  }
  let id = "";
  for (let i = 0; i < 16; i++) {
    const byte = bytes[i];
    id += String.fromCharCode(97 + (byte >> 4));
    id += String.fromCharCode(97 + (byte & 0x0f));
  }
  return id;
}

/** Decode and canonical-check a base64 manifest "key". Returns the DER buffer. */
export function decodeManifestKey(base64Key) {
  if (typeof base64Key !== "string" || base64Key.length === 0) {
    throw new TypeError("Manifest key must be a non-empty base64 string");
  }
  const key = base64Key.trim();
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(key) || key.length % 4 !== 0) {
    throw new TypeError("Manifest key is not valid base64");
  }
  const der = Buffer.from(key, "base64");
  if (der.length === 0) {
    throw new Error("Manifest key decoded to zero bytes");
  }
  if (der.toString("base64") !== key) {
    throw new Error("Manifest key is not canonical base64");
  }
  if (der[0] !== 0x30) {
    throw new Error("Manifest key is not a DER-encoded SubjectPublicKeyInfo (missing SEQUENCE tag)");
  }
  return der;
}

/** Compute the Chrome extension ID from the manifest's base64 DER SPKI key. */
export function computeChromeExtensionId(base64Key) {
  const der = decodeManifestKey(base64Key);
  const digest = createHash("sha256").update(der).digest();
  return chromeIdFromDigest(digest);
}

export function isValidChromeId(id) {
  return typeof id === "string" && /^[a-p]{32}$/.test(id);
}

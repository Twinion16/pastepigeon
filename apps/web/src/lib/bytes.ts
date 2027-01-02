// Small, dependency-free byte/encoding helpers shared by the web client.
// Everything here runs unchanged in browsers and Node (used by the interop tests).

const encoder = new TextEncoder();
const strictDecoder = new TextDecoder("utf-8", { fatal: true });

export class EncodingError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "EncodingError";
  }
}

export function utf8Encode(text: string): Uint8Array {
  return encoder.encode(text);
}

/** Strict UTF-8 decode: throws on malformed byte sequences (like Rust's `str::from_utf8`). */
export function utf8Decode(bytes: Uint8Array): string {
  try {
    return strictDecoder.decode(bytes);
  } catch {
    throw new EncodingError("invalid UTF-8");
  }
}

export function utf8ByteLength(text: string): number {
  return encoder.encode(text).length;
}

const LOWER_HEX = "0123456789abcdef";

export function toHex(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i];
    out += LOWER_HEX[b >> 4] + LOWER_HEX[b & 0x0f];
  }
  return out;
}

const HEX_VALUES = new Int16Array(128).fill(-1);
for (let i = 0; i < 10; i++) HEX_VALUES[48 + i] = i;
for (let i = 0; i < 6; i++) {
  HEX_VALUES[97 + i] = 10 + i;
  HEX_VALUES[65 + i] = 10 + i;
}

export function fromHex(text: string): Uint8Array {
  if (text.length % 2 !== 0) throw new EncodingError("hex string has an odd length");
  const out = new Uint8Array(text.length / 2);
  for (let i = 0; i < out.length; i++) {
    const hi = text.charCodeAt(i * 2);
    const lo = text.charCodeAt(i * 2 + 1);
    const h = hi < 128 ? HEX_VALUES[hi] : -1;
    const l = lo < 128 ? HEX_VALUES[lo] : -1;
    if (h < 0 || l < 0) throw new EncodingError("invalid hex string");
    out[i] = (h << 4) | l;
  }
  return out;
}

/**
 * True when `text` consists only of lowercase hex digits. Matches the Rust
 * `is_ascii_hexdigit() && !is_ascii_uppercase()` checks used for ids and
 * hashes (so uppercase A-F is rejected).
 */
export function isLowerHex(text: string, len?: number): boolean {
  if (len !== undefined && text.length !== len) return false;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    const isDigit = c >= 48 && c <= 57;
    const isLower = c >= 97 && c <= 102;
    if (!isDigit && !isLower) return false;
  }
  return true;
}

export function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i] ^ b[i];
  return diff === 0;
}

export function concatBytes(...parts: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const part of parts) total += part.length;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

const webCrypto = globalThis.crypto;

export function randomBytes(length: number): Uint8Array {
  if (!webCrypto || typeof webCrypto.getRandomValues !== "function") {
    throw new EncodingError("no cryptographic random source available");
  }
  const out = new Uint8Array(length);
  // getRandomValues rejects requests larger than 65536 bytes; chunk anyway.
  for (let offset = 0; offset < length; offset += 65536) {
    webCrypto.getRandomValues(out.subarray(offset, Math.min(length, offset + 65536)));
  }
  return out;
}

// ---------------------------------------------------------------------------
// Base64 (strict, canonical, no whitespace tolerance)
// ---------------------------------------------------------------------------

const B64_STD = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

const B64_STD_VALUES = new Int16Array(128).fill(-1);
const B64_URL_VALUES = new Int16Array(128).fill(-1);
for (let i = 0; i < 64; i++) {
  B64_STD_VALUES[B64_STD.charCodeAt(i)] = i;
  B64_URL_VALUES[B64_URL.charCodeAt(i)] = i;
}

function encodeBase64(bytes: Uint8Array, alphabet: string, pad: boolean): string {
  let out = "";
  const len = bytes.length;
  let i = 0;
  for (; i + 3 <= len; i += 3) {
    const n = (bytes[i] << 16) | (bytes[i + 1] << 8) | bytes[i + 2];
    out +=
      alphabet[(n >>> 18) & 63] +
      alphabet[(n >>> 12) & 63] +
      alphabet[(n >>> 6) & 63] +
      alphabet[n & 63];
  }
  const rem = len - i;
  if (rem === 1) {
    const n = bytes[i] << 16;
    out += alphabet[(n >>> 18) & 63] + alphabet[(n >>> 12) & 63];
    if (pad) out += "==";
  } else if (rem === 2) {
    const n = (bytes[i] << 16) | (bytes[i + 1] << 8);
    out += alphabet[(n >>> 18) & 63] + alphabet[(n >>> 12) & 63] + alphabet[(n >>> 6) & 63];
    if (pad) out += "=";
  }
  return out;
}

function decodeBase64(
  text: string,
  values: Int16Array,
  padded: "require" | "forbid",
): Uint8Array<ArrayBuffer> {
  const len = text.length;
  if (len === 0) return new Uint8Array(0);
  let padding = 0;
  if (padded === "require") {
    if (len % 4 !== 0) throw new EncodingError("invalid base64 length");
    if (text.endsWith("==")) padding = 2;
    else if (text.endsWith("=")) padding = 1;
    if (padding > 0 && len < 4) throw new EncodingError("invalid base64 padding");
  } else if (len % 4 === 1) {
    throw new EncodingError("invalid base64 length");
  }
  const dataLen = len - padding;
  const outLen = Math.floor((dataLen * 3) / 4);
  const out = new Uint8Array(outLen);
  let outPos = 0;
  let acc = 0;
  let bits = 0;
  for (let i = 0; i < dataLen; i++) {
    const c = text.charCodeAt(i);
    const v = c < 128 ? values[c] : -1;
    if (v < 0) throw new EncodingError("invalid base64 character");
    acc = (acc << 6) | v;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out[outPos++] = (acc >>> bits) & 0xff;
    }
  }
  // Canonical encoding: leftover bits of the final character must be zero.
  if (bits > 0 && (acc & ((1 << bits) - 1)) !== 0) {
    throw new EncodingError("non-canonical base64");
  }
  return out;
}

export function base64UrlEncode(bytes: Uint8Array): string {
  return encodeBase64(bytes, B64_URL, false);
}

/** Strict base64url without padding (URL_SAFE_NO_PAD). */
export function base64UrlDecode(text: string): Uint8Array<ArrayBuffer> {
  return decodeBase64(text, B64_URL_VALUES, "forbid");
}

/** Standard base64 with canonical `=` padding (STANDARD). */
export function base64StandardEncode(bytes: Uint8Array): string {
  return encodeBase64(bytes, B64_STD, true);
}

export function base64StandardDecode(text: string): Uint8Array<ArrayBuffer> {
  return decodeBase64(text, B64_STD_VALUES, "require");
}

// ---------------------------------------------------------------------------
// Unicode helpers mirroring Rust `char` semantics
// ---------------------------------------------------------------------------

export function codePoints(text: string): string[] {
  return Array.from(text);
}

export function takeCodePoints(text: string, count: number): string {
  const cps = Array.from(text);
  return cps.length <= count ? text : cps.slice(0, count).join("");
}

/** Unicode Cc category, like Rust's `char::is_control`. */
export function isControlCodePoint(cp: number): boolean {
  return cp <= 0x1f || (cp >= 0x7f && cp <= 0x9f);
}

export function filterControls(text: string): string {
  let out = "";
  for (const ch of text) {
    if (!isControlCodePoint(ch.codePointAt(0)!)) out += ch;
  }
  return out;
}

/** Unicode White_Space property, like Rust's `char::is_whitespace`. */
export function isWhitespaceCodePoint(cp: number): boolean {
  return (
    (cp >= 0x09 && cp <= 0x0d) ||
    cp === 0x20 ||
    cp === 0x85 ||
    cp === 0xa0 ||
    cp === 0x1680 ||
    (cp >= 0x2000 && cp <= 0x200a) ||
    cp === 0x2028 ||
    cp === 0x2029 ||
    cp === 0x202f ||
    cp === 0x205f ||
    cp === 0x3000
  );
}

/** Rust `str::trim` (Unicode White_Space on both ends). */
export function trimRust(text: string): string {
  const cps = Array.from(text);
  let start = 0;
  let end = cps.length;
  while (start < end && isWhitespaceCodePoint(cps[start].codePointAt(0)!)) start++;
  while (end > start && isWhitespaceCodePoint(cps[end - 1].codePointAt(0)!)) end--;
  return cps.slice(start, end).join("");
}

export function trimEndRust(text: string): string {
  const cps = Array.from(text);
  let end = cps.length;
  while (end > 0 && isWhitespaceCodePoint(cps[end - 1].codePointAt(0)!)) end--;
  return cps.slice(0, end).join("");
}

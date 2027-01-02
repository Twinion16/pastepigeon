// Pairing link parsing, mirroring `pigeon_core::pairing::PairingUri`.
// The phone page receives the link inside the URL fragment:
//   http://<lan-ip>:<web-port>/#pair=<base64url(pastepigeon://pair?... )>
// Fragments are never sent to the HTTP server, so the single-use pairing
// token stays out of request logs.

import {
  base64UrlDecode,
  base64UrlEncode,
  filterControls,
  takeCodePoints,
  trimRust,
  utf8ByteLength,
  utf8Decode,
  utf8Encode,
} from "./bytes";

export const PAIRING_URI_PREFIX = "pastepigeon://pair?";
export const PAIRING_URI_VERSION = "1";
export const DEFAULT_HOST_NAME = "PastePigeon host";

export class PairingUriError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PairingUriError";
  }
}

export interface PairingUri {
  /** Canonical host:port text (IPv6 stays bracketed, hostnames lowercased). */
  host: string;
  /**
   * Host without the port: an IPv4 literal, a canonical IPv6 literal, or a
   * lowercased DNS hostname (LAN, VPN/Tailscale, or DDNS name).
   */
  hostIp: string;
  hostPort: number;
  /** base64url (no padding) of 16 random bytes. */
  token: string;
  name: string;
  /** base64url (no padding) X25519 static public key of the host. */
  publicKey: string;
}

const HOST_ERROR = "host must be a hostname or IP address and port";
const WHITESPACE_OR_CONTROL = /[\s\u0085\u0000-\u001f\u007f-\u009f]/;

function hexDigit(code: number): number {
  if (code >= 48 && code <= 57) return code - 48;
  if (code >= 97 && code <= 102) return code - 87;
  if (code >= 65 && code <= 70) return code - 55;
  return -1;
}

/** Percent-decode like Rust's `percent_decode_str(..).decode_utf8()`. `+` stays `+`. */
function percentDecode(input: string): string {
  const bytes: number[] = [];
  for (let i = 0; i < input.length; ) {
    const ch = input[i];
    if (ch === "%") {
      if (i + 2 >= input.length) throw new PairingUriError("query parameter is not UTF-8");
      const hi = hexDigit(input.charCodeAt(i + 1));
      const lo = hexDigit(input.charCodeAt(i + 2));
      if (hi < 0 || lo < 0) throw new PairingUriError("query parameter is not UTF-8");
      bytes.push((hi << 4) | lo);
      i += 3;
      continue;
    }
    const cp = input.codePointAt(i)!;
    const encoded = utf8Encode(String.fromCodePoint(cp));
    for (const b of encoded) bytes.push(b);
    i += cp > 0xffff ? 2 : 1;
  }
  try {
    return utf8Decode(new Uint8Array(bytes));
  } catch {
    throw new PairingUriError("query parameter is not UTF-8");
  }
}

function parseIpv4Bytes(text: string): number[] | null {
  const parts = text.split(".");
  if (parts.length !== 4) return null;
  const bytes: number[] = [];
  for (const part of parts) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(part)) return null;
    const value = Number(part);
    if (value > 255) return null;
    bytes.push(value);
  }
  return bytes;
}

function parseIpv4(text: string): boolean {
  return parseIpv4Bytes(text) !== null;
}

/** Parse an IPv6 literal (optionally with an embedded IPv4 tail) into 8 groups. */
function ipv6Groups(text: string): number[] | null {
  if (text.length === 0 || text.length > 45 || !/^[0-9a-fA-F:.]+$/.test(text)) return null;
  let working = text;
  let tail: number[] | null = null;
  if (working.includes(".")) {
    const lastColon = working.lastIndexOf(":");
    if (lastColon < 0) return null;
    const bytes = parseIpv4Bytes(working.slice(lastColon + 1));
    if (!bytes) return null;
    tail = [(bytes[0] << 8) | bytes[1], (bytes[2] << 8) | bytes[3]];
    working = `${working.slice(0, lastColon + 1)}0:0`;
  }
  const parseSide = (part: string): number[] | null => {
    if (part === "") return [];
    const out: number[] = [];
    for (const seg of part.split(":")) {
      if (!/^[0-9a-fA-F]{1,4}$/.test(seg)) return null;
      out.push(parseInt(seg, 16));
    }
    return out;
  };
  const sides = working.split("::");
  if (sides.length > 2) return null;
  let groups: number[];
  if (sides.length === 2) {
    const left = parseSide(sides[0]);
    const right = parseSide(sides[1]);
    if (left === null || right === null) return null;
    const missing = 8 - left.length - right.length;
    if (missing < 1) return null;
    groups = [...left, ...new Array<number>(missing).fill(0), ...right];
  } else {
    const all = parseSide(working);
    if (all === null || all.length !== 8) return null;
    groups = all;
  }
  if (tail !== null) {
    groups[6] = tail[0];
    groups[7] = tail[1];
  }
  return groups;
}

/** Canonical text form, matching Rust's `Ipv6Addr::to_string()` (RFC 5952). */
function formatIpv6(groups: number[]): string {
  const hex = groups.map((g) => g.toString(16));
  if (groups.slice(0, 5).every((g) => g === 0) && groups[5] === 0xffff) {
    const hi = groups[6];
    const lo = groups[7];
    return `::ffff:${(hi >> 8) & 0xff}.${hi & 0xff}.${(lo >> 8) & 0xff}.${lo & 0xff}`;
  }
  let bestStart = -1;
  let bestLen = 1; // only runs of two or more zero groups are compressed
  for (let i = 0; i < 8; ) {
    if (groups[i] !== 0) {
      i++;
      continue;
    }
    let j = i;
    while (j < 8 && groups[j] === 0) j++;
    if (j - i > bestLen) {
      bestStart = i;
      bestLen = j - i;
    }
    i = j;
  }
  if (bestStart < 0) return hex.join(":");
  const head = hex.slice(0, bestStart).join(":");
  const tail = hex.slice(bestStart + bestLen).join(":");
  return `${head}::${tail}`;
}

/** Mirror of Rust's `normalize_host`: canonical IP literal or lowercased DNS name. */
function normalizeHost(input: string): string {
  if (input.length === 0 || WHITESPACE_OR_CONTROL.test(input)) {
    throw new PairingUriError(HOST_ERROR);
  }
  if (input.startsWith("[") || input.endsWith("]")) {
    if (!input.startsWith("[") || !input.endsWith("]")) throw new PairingUriError(HOST_ERROR);
    const groups = ipv6Groups(input.slice(1, -1));
    if (groups === null) throw new PairingUriError(HOST_ERROR);
    return formatIpv6(groups);
  }
  if (parseIpv4(input)) return input;
  if (input.includes(":")) {
    const groups = ipv6Groups(input);
    if (groups === null) throw new PairingUriError(HOST_ERROR);
    return formatIpv6(groups);
  }
  const name = input.endsWith(".") ? input.slice(0, -1) : input;
  if (name.length === 0 || name.length > 253) throw new PairingUriError(HOST_ERROR);
  for (const label of name.split(".")) {
    if (label.length === 0 || label.length > 63) throw new PairingUriError(HOST_ERROR);
    if (!/^[A-Za-z0-9-]+$/.test(label)) throw new PairingUriError(HOST_ERROR);
    if (label.startsWith("-") || label.endsWith("-")) throw new PairingUriError(HOST_ERROR);
  }
  const last = name.slice(name.lastIndexOf(".") + 1);
  if (/^[0-9]+$/.test(last)) throw new PairingUriError(HOST_ERROR);
  return name.toLowerCase();
}

function parseHost(text: string): { hostIp: string; hostPort: number; host: string } {
  const trimmed = trimRust(text);
  if (trimmed.length === 0 || WHITESPACE_OR_CONTROL.test(trimmed)) {
    throw new PairingUriError(HOST_ERROR);
  }
  let hostIp: string;
  let portText: string;
  if (trimmed.startsWith("[")) {
    const close = trimmed.indexOf("]");
    if (close < 0 || trimmed[close + 1] !== ":") throw new PairingUriError(HOST_ERROR);
    hostIp = normalizeHost(trimmed.slice(0, close + 1));
    portText = trimmed.slice(close + 2);
  } else {
    const colon = trimmed.lastIndexOf(":");
    if (colon < 0) throw new PairingUriError(HOST_ERROR);
    const rawHost = trimmed.slice(0, colon);
    if (rawHost.includes(":")) throw new PairingUriError(HOST_ERROR);
    hostIp = normalizeHost(rawHost);
    portText = trimmed.slice(colon + 1);
  }
  if (!/^[0-9]{1,5}$/.test(portText)) throw new PairingUriError(HOST_ERROR);
  const port = Number(portText);
  if (port < 1 || port > 65535) throw new PairingUriError(HOST_ERROR);
  const host = hostIp.includes(":") ? `[${hostIp}]:${port}` : `${hostIp}:${port}`;
  return { hostIp, hostPort: port, host };
}

/** Mirror of `PairingUri::parse`: same accepted inputs and defaults. */
export function parsePairingUri(input: string): PairingUri {
  const trimmed = trimRust(input);
  if (!trimmed.startsWith(PAIRING_URI_PREFIX)) {
    throw new PairingUriError("link must start with pastepigeon://pair?");
  }
  const rest = trimmed.slice(PAIRING_URI_PREFIX.length);
  const restBytes = utf8ByteLength(rest);
  if (restBytes === 0 || restBytes > 2048) {
    throw new PairingUriError("link has an invalid length");
  }

  let version: string | null = null;
  let host: string | null = null;
  let token: string | null = null;
  let name: string | null = null;
  let publicKey: string | null = null;
  let versionSeen = false;
  let hostSeen = false;
  let tokenSeen = false;
  let nameSeen = false;
  let publicKeySeen = false;

  for (const pair of rest.split("&")) {
    const eq = pair.indexOf("=");
    if (eq < 0) throw new PairingUriError("malformed query parameter");
    const rawKey = pair.slice(0, eq);
    const rawValue = pair.slice(eq + 1);
    const value = percentDecode(rawValue);
    if (rawKey === "v") {
      if (versionSeen) throw new PairingUriError("duplicate query parameter");
      versionSeen = true;
      version = value;
    } else if (rawKey === "host") {
      if (hostSeen) throw new PairingUriError("duplicate query parameter");
      hostSeen = true;
      host = value;
    } else if (rawKey === "token") {
      if (tokenSeen) throw new PairingUriError("duplicate query parameter");
      tokenSeen = true;
      token = value;
    } else if (rawKey === "name") {
      if (nameSeen) throw new PairingUriError("duplicate query parameter");
      nameSeen = true;
      name = value;
    } else if (rawKey === "pk") {
      if (publicKeySeen) throw new PairingUriError("duplicate query parameter");
      publicKeySeen = true;
      publicKey = value;
    }
    // Unknown parameters are ignored for forward compatibility.
  }

  if (version === null) throw new PairingUriError("missing v");
  if (version !== PAIRING_URI_VERSION) {
    throw new PairingUriError(`unsupported pairing link version ${version}`);
  }
  if (host === null) throw new PairingUriError("missing host");
  const parsedHost = parseHost(host);
  if (token === null) throw new PairingUriError("missing token");
  let tokenBytes: Uint8Array;
  try {
    tokenBytes = base64UrlDecode(token);
  } catch {
    throw new PairingUriError("token is not base64url");
  }
  if (tokenBytes.length !== 16) throw new PairingUriError("token must be 16 bytes");
  if (publicKey === null) throw new PairingUriError("missing pk");
  let publicBytes: Uint8Array;
  try {
    publicBytes = base64UrlDecode(publicKey);
  } catch {
    throw new PairingUriError("pk is not a 32-byte base64url key");
  }
  if (publicBytes.length !== 32) throw new PairingUriError("pk is not a 32-byte base64url key");

  const rawName = name === null ? DEFAULT_HOST_NAME : name;
  const cleaned = trimRust(takeCodePoints(filterControls(rawName), 64));
  return {
    host: parsedHost.host,
    hostIp: parsedHost.hostIp,
    hostPort: parsedHost.hostPort,
    token,
    name: cleaned.length === 0 ? DEFAULT_HOST_NAME : cleaned,
    publicKey,
  };
}

/** Decode a `#pair=<base64url(uri)>` URL fragment. */
export function parsePairFragment(fragment: string): PairingUri {
  const raw = fragment.startsWith("#") ? fragment.slice(1) : fragment;
  if (!raw.startsWith("pair=")) throw new PairingUriError("missing pairing code");
  const encoded = raw.slice("pair=".length);
  if (encoded.length === 0) throw new PairingUriError("missing pairing code");
  let uriText: string;
  try {
    uriText = utf8Decode(base64UrlDecode(encoded));
  } catch {
    throw new PairingUriError("pairing code is not valid");
  }
  return parsePairingUri(uriText);
}

/** Build the fragment payload used by the host's web QR code (for tests/tools). */
export function encodePairFragment(uriText: string): string {
  return `pair=${base64UrlEncode(utf8Encode(uriText))}`;
}

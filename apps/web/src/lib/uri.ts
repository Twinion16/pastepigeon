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
  /** IP:port text exactly as parsed (IPv6 stays bracketed). */
  host: string;
  hostIp: string;
  hostPort: number;
  /** base64url (no padding) of 16 random bytes. */
  token: string;
  name: string;
  /** base64url (no padding) X25519 static public key of the host. */
  publicKey: string;
}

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

function parseIpv4(text: string): boolean {
  const parts = text.split(".");
  if (parts.length !== 4) return false;
  for (const part of parts) {
    if (!/^(0|[1-9][0-9]{0,2})$/.test(part)) return false;
    if (Number(part) > 255) return false;
  }
  return true;
}

function parseIpv6(text: string): boolean {
  // Plain hex-group IPv6 (including "::" compression); embedded IPv4 forms are
  // rejected (irrelevant for LAN pairing links).
  if (text.length === 0 || text.length > 45 || !/^[0-9a-fA-F:]+$/.test(text)) return false;
  const parseGroups = (part: string): string[] | null => {
    if (part === "") return [];
    const segs = part.split(":");
    if (segs.some((seg) => !/^[0-9a-fA-F]{1,4}$/.test(seg))) return null;
    return segs;
  };
  const parts = text.split("::");
  if (parts.length > 2) return false;
  if (parts.length === 2) {
    const left = parseGroups(parts[0]);
    const right = parseGroups(parts[1]);
    if (left === null || right === null) return false;
    return left.length + right.length <= 7;
  }
  const groups = parseGroups(text);
  return groups !== null && groups.length === 8;
}

function parseHost(text: string): { hostIp: string; hostPort: number; host: string } {
  let ip: string;
  let portText: string;
  if (text.startsWith("[")) {
    const close = text.indexOf("]");
    if (close < 0 || text[close + 1] !== ":") {
      throw new PairingUriError("host must be an IP address and port");
    }
    ip = text.slice(1, close);
    portText = text.slice(close + 2);
    if (!parseIpv6(ip)) throw new PairingUriError("host must be an IP address and port");
    if (!/^[0-9]{1,5}$/.test(portText)) {
      throw new PairingUriError("host must be an IP address and port");
    }
    const port = Number(portText);
    if (port > 65535) throw new PairingUriError("host must be an IP address and port");
    return { hostIp: ip, hostPort: port, host: `[${ip}]:${port}` };
  }
  const colon = text.lastIndexOf(":");
  if (colon < 0 || text.indexOf(":") !== colon) {
    throw new PairingUriError("host must be an IP address and port");
  }
  ip = text.slice(0, colon);
  portText = text.slice(colon + 1);
  if (!parseIpv4(ip) || !/^[0-9]{1,5}$/.test(portText)) {
    throw new PairingUriError("host must be an IP address and port");
  }
  const port = Number(portText);
  if (port > 65535) throw new PairingUriError("host must be an IP address and port");
  return { hostIp: ip, hostPort: port, host: `${ip}:${port}` };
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

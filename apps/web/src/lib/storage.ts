// Local persistence for the phone web client.
//
// Only two things are ever stored in the browser, both under this origin
// (the PC's LAN server):
//   * the browser's own X25519 identity (so the PC can recognise the phone on
//     the next visit), and
//   * the paired host's public identity/address (for trusted reconnects).
// Clipboard contents, file names and file bytes are never written to
// localStorage; they live in memory for the lifetime of the page.

import { x25519 } from "@noble/curves/ed25519";

import {
  base64UrlDecode,
  base64UrlEncode,
  filterControls,
  isLowerHex,
  randomBytes,
  takeCodePoints,
  trimRust,
  utf8ByteLength,
} from "./bytes";
import { deviceIdFromPublic } from "./blake3";

export const IDENTITY_STORAGE_KEY = "pigeon-web-identity-v1";
export const HOST_STORAGE_KEY = "pigeon-web-host-v1";
export const STORAGE_VERSION = 1;

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** In-memory storage used by tests and as a fallback when localStorage is blocked. */
export class MemoryStorage implements StorageLike {
  private map = new Map<string, string>();

  getItem(key: string): string | null {
    return this.map.has(key) ? this.map.get(key)! : null;
  }

  setItem(key: string, value: string): void {
    this.map.set(key, value);
  }

  removeItem(key: string): void {
    this.map.delete(key);
  }
}

export interface WebIdentity {
  version: 1;
  /** base64url (no padding) X25519 static private key. */
  privateKey: string;
  /** base64url (no padding) X25519 static public key. */
  publicKey: string;
  name: string;
}

export interface StoredHost {
  version: 1;
  /** 32 lowercase hex characters derived from the host static key. */
  hostId: string;
  name: string;
  platform: string;
  /** base64url (no padding) X25519 static public key of the PC. */
  publicKey: string;
  /** IP:port from the pairing link (informational). */
  address: string;
}

export interface LoadedIdentity {
  identity: WebIdentity;
  deviceId: string;
  privateKey: Uint8Array;
  publicKey: Uint8Array;
}

export function sanitizeName(input: string, fallback: string): string {
  const cleaned = trimRust(takeCodePoints(filterControls(input), 64));
  return cleaned.length === 0 ? fallback : cleaned;
}

export function defaultBrowserName(userAgent: string): string {
  if (/iPhone/i.test(userAgent)) return "iPhone browser";
  if (/iPad/i.test(userAgent)) return "iPad browser";
  if (/Android/i.test(userAgent)) return "Android browser";
  if (/Windows/i.test(userAgent)) return "Windows browser";
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "Mac browser";
  if (/Linux/i.test(userAgent)) return "Linux browser";
  return "Phone browser";
}

function trySet(storage: StorageLike, key: string, value: string): void {
  try {
    storage.setItem(key, value);
  } catch {
    // Private browsing / quota errors: the session still works in memory.
  }
}

function tryRemove(storage: StorageLike, key: string): void {
  try {
    storage.removeItem(key);
  } catch {
    // ignore
  }
}

function tryGet(storage: StorageLike, key: string): string | null {
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

function decodeIdentity(raw: unknown, defaultName: string): LoadedIdentity | null {
  if (typeof raw !== "object" || raw === null) return null;
  const obj = raw as Record<string, unknown>;
  if (obj.version !== STORAGE_VERSION) return null;
  if (typeof obj.privateKey !== "string" || typeof obj.publicKey !== "string") return null;
  let privateKey: Uint8Array;
  let storedPublic: Uint8Array;
  try {
    privateKey = base64UrlDecode(obj.privateKey);
    storedPublic = base64UrlDecode(obj.publicKey);
  } catch {
    return null;
  }
  if (privateKey.length !== 32 || storedPublic.length !== 32) return null;
  let publicKey: Uint8Array;
  try {
    publicKey = x25519.getPublicKey(privateKey);
  } catch {
    return null;
  }
  // The public key is always recomputed from the private key; a mismatch means
  // the stored blob was corrupted or edited.
  if (publicKey.length !== 32) return null;
  for (let i = 0; i < 32; i++) {
    if (publicKey[i] !== storedPublic[i]) return null;
  }
  const name =
    typeof obj.name === "string" ? sanitizeName(obj.name, defaultName) : defaultName;
  return {
    identity: {
      version: STORAGE_VERSION,
      privateKey: base64UrlEncode(privateKey),
      publicKey: base64UrlEncode(publicKey),
      name,
    },
    deviceId: deviceIdFromPublic(publicKey),
    privateKey,
    publicKey,
  };
}

/** Load the browser identity from storage or generate and persist a new one. */
export function loadOrCreateIdentity(storage: StorageLike, defaultName: string): LoadedIdentity {
  const fallbackName = sanitizeName(defaultName, "Browser");
  const raw = tryGet(storage, IDENTITY_STORAGE_KEY);
  if (raw !== null) {
    try {
      const loaded = decodeIdentity(JSON.parse(raw), fallbackName);
      if (loaded) return loaded;
    } catch {
      // fall through and regenerate
    }
  }
  const privateKey = randomBytes(32);
  const publicKey = x25519.getPublicKey(privateKey);
  const identity: WebIdentity = {
    version: STORAGE_VERSION,
    privateKey: base64UrlEncode(privateKey),
    publicKey: base64UrlEncode(publicKey),
    name: fallbackName,
  };
  trySet(storage, IDENTITY_STORAGE_KEY, JSON.stringify(identity));
  // A corrupt/absent identity can no longer match any stored host.
  tryRemove(storage, HOST_STORAGE_KEY);
  return {
    identity,
    deviceId: deviceIdFromPublic(publicKey),
    privateKey,
    publicKey,
  };
}

export function saveIdentity(storage: StorageLike, identity: WebIdentity): void {
  trySet(storage, IDENTITY_STORAGE_KEY, JSON.stringify(identity));
}

export function loadStoredHost(storage: StorageLike): StoredHost | null {
  const raw = tryGet(storage, HOST_STORAGE_KEY);
  if (raw === null) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) throw new Error("bad host record");
    const obj = parsed as Record<string, unknown>;
    if (obj.version !== STORAGE_VERSION) throw new Error("unsupported version");
    if (typeof obj.hostId !== "string" || !isLowerHex(obj.hostId, 32)) {
      throw new Error("bad host id");
    }
    if (typeof obj.publicKey !== "string") throw new Error("bad public key");
    const publicKey = base64UrlDecode(obj.publicKey);
    if (publicKey.length !== 32) throw new Error("bad public key");
    if (deviceIdFromPublic(publicKey) !== obj.hostId) throw new Error("host id mismatch");
    if (typeof obj.name !== "string" || utf8ByteLength(obj.name) === 0 || utf8ByteLength(obj.name) > 256) {
      throw new Error("bad host name");
    }
    if (typeof obj.platform !== "string" || typeof obj.address !== "string") {
      throw new Error("bad host metadata");
    }
    return {
      version: STORAGE_VERSION,
      hostId: obj.hostId,
      name: obj.name,
      platform: obj.platform,
      publicKey: obj.publicKey,
      address: obj.address,
    };
  } catch {
    tryRemove(storage, HOST_STORAGE_KEY);
    return null;
  }
}

export function saveStoredHost(storage: StorageLike, host: StoredHost): void {
  trySet(storage, HOST_STORAGE_KEY, JSON.stringify(host));
}

export function clearStoredHost(storage: StorageLike): void {
  tryRemove(storage, HOST_STORAGE_KEY);
}

import { blake3 } from "@noble/hashes/blake3";

import { toHex } from "./bytes";

/** 32-byte BLAKE3 digest. */
export function blake3Hash(data: Uint8Array): Uint8Array {
  return blake3(data);
}

export function blake3Hex(data: Uint8Array): string {
  return toHex(blake3Hash(data));
}

export interface Blake3Stream {
  update(chunk: Uint8Array): void;
  digest(): Uint8Array;
}

/** Incremental BLAKE3 hasher for file transfer integrity checks. */
export function createBlake3(): Blake3Stream {
  const hasher = blake3.create();
  return {
    update(chunk: Uint8Array) {
      hasher.update(chunk);
    },
    digest() {
      return hasher.digest();
    },
  };
}

export const SAS_CONTEXT = "PastePigeon SAS v1";

/** First 16 bytes of BLAKE3(static public key) as 32 lowercase hex characters. */
export function deviceIdFromPublic(publicKey: Uint8Array): string {
  if (publicKey.length !== 32) throw new Error("public key must be 32 bytes");
  return toHex(blake3Hash(publicKey).subarray(0, 16));
}

/**
 * Six-digit short authentication string derived from the Noise handshake hash.
 * Mirrors `pigeon_core::crypto::derive_sas`:
 * `BLAKE3::derive_key("PastePigeon SAS v1", handshake_hash)`, first 4 bytes as
 * big-endian u32 modulo 1_000_000, zero-padded.
 */
export function deriveSas(handshakeHash: Uint8Array): string {
  const digest = blake3(handshakeHash, { context: SAS_CONTEXT, dkLen: 32 });
  const value =
    (((digest[0] << 24) | (digest[1] << 16) | (digest[2] << 8) | digest[3]) >>> 0) % 1_000_000;
  return value.toString().padStart(6, "0");
}

// Initiator side of Noise_XX_25519_ChaChaPoly_BLAKE2s, byte-compatible with
// the Rust core (`snow` 0.9.7). The browser is always the initiator (phone ->
// PC); the responder lives in `pigeon-core::crypto`.
//
// Details that matter for byte compatibility with snow:
//  * `EncryptAndHash`/`DecryptAndHash` always mix the (possibly empty)
//    plaintext/ciphertext into `h`, even before any key is set.
//  * Handshake and transport nonces are 4 zero bytes followed by a little-endian
//    u64 counter.
//  * `MixKey` runs HKDF(ck, ikm, 2) -> (ck, k) and resets the cipher nonce; it
//    does not mix the hash.

import { chacha20poly1305 } from "@noble/ciphers/chacha";
import { x25519 } from "@noble/curves/ed25519";
import { blake2s } from "@noble/hashes/blake2s";
import { hmac } from "@noble/hashes/hmac";

import { deriveSas } from "./blake3";
import { bytesEqual, concatBytes, randomBytes, utf8Encode } from "./bytes";

export const NOISE_PARAMS = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
export const NOISE_PROLOGUE = utf8Encode("PastePigeon/1 pairwise channel");

const PROTOCOL_NAME = utf8Encode(NOISE_PARAMS);
const HASH_LEN = 32;
const TAG_LEN = 16;
const MAX_NONCE = 0xffffffffffffffffn;

/** Maximum Noise message length including the AEAD tag (snow `MAXMSGLEN`). */
export const MAX_NOISE_MESSAGE_BYTES = 65535;
/** Largest plaintext that fits into one Noise transport message. */
export const MAX_NOISE_PLAINTEXT_BYTES = MAX_NOISE_MESSAGE_BYTES - TAG_LEN;

export class NoiseError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "NoiseError";
  }
}

function hash(data: Uint8Array): Uint8Array {
  return blake2s(data, { dkLen: HASH_LEN });
}

function hmacBlake2s(key: Uint8Array, data: Uint8Array): Uint8Array {
  return hmac(blake2s, key, data);
}

/** Noise HKDF with HMAC-BLAKE2s, matching snow's `Hasher::hkdf`. */
function hkdf(chainingKey: Uint8Array, inputKeyMaterial: Uint8Array): [Uint8Array, Uint8Array] {
  const tempKey = hmacBlake2s(chainingKey, inputKeyMaterial);
  const out1 = hmacBlake2s(tempKey, new Uint8Array([0x01]));
  const out2 = hmacBlake2s(tempKey, concatBytes(out1, new Uint8Array([0x02])));
  return [out1, out2];
}

function nonceBytes(counter: bigint): Uint8Array {
  const nonce = new Uint8Array(12);
  let value = counter;
  for (let i = 4; i < 12; i++) {
    nonce[i] = Number(value & 0xffn);
    value >>= 8n;
  }
  return nonce;
}

const EMPTY = new Uint8Array(0);

/** Transport-phase cipher state after a completed handshake. */
export class NoiseTransport {
  private txNonce = 0n;
  private rxNonce = 0n;

  constructor(
    private readonly txKey: Uint8Array,
    private readonly rxKey: Uint8Array,
  ) {}

  encrypt(plaintext: Uint8Array): Uint8Array {
    if (plaintext.length > MAX_NOISE_PLAINTEXT_BYTES) {
      throw new NoiseError(
        `message is ${plaintext.length} bytes; the encrypted limit is ${MAX_NOISE_PLAINTEXT_BYTES} bytes`,
      );
    }
    if (this.txNonce > MAX_NONCE) throw new NoiseError("transport nonce exhausted");
    const ciphertext = chacha20poly1305(this.txKey, nonceBytes(this.txNonce), EMPTY).encrypt(
      plaintext,
    );
    this.txNonce += 1n;
    return ciphertext;
  }

  decrypt(ciphertext: Uint8Array): Uint8Array {
    if (ciphertext.length < TAG_LEN || ciphertext.length > MAX_NOISE_MESSAGE_BYTES) {
      throw new NoiseError("invalid encrypted message length");
    }
    if (this.rxNonce > MAX_NONCE) throw new NoiseError("transport nonce exhausted");
    try {
      const plaintext = chacha20poly1305(this.rxKey, nonceBytes(this.rxNonce), EMPTY).decrypt(
        ciphertext,
      );
      this.rxNonce += 1n;
      return plaintext;
    } catch {
      throw new NoiseError("could not decrypt message");
    }
  }
}

export interface HandshakeResult {
  /** Third handshake message (64 bytes) to send to the responder. */
  message: Uint8Array;
  handshakeHash: Uint8Array;
  sas: string;
  transport: NoiseTransport;
}

interface SymmetricState {
  h: Uint8Array;
  ck: Uint8Array;
  k: Uint8Array | null;
  n: bigint;
}

function mixHash(state: SymmetricState, data: Uint8Array): void {
  state.h = hash(concatBytes(state.h, data));
}

function mixKey(state: SymmetricState, ikm: Uint8Array): void {
  const [ck, k] = hkdf(state.ck, ikm);
  state.ck = ck;
  state.k = k;
  state.n = 0n;
}

function encryptAndHash(state: SymmetricState, plaintext: Uint8Array): Uint8Array {
  if (state.k === null) {
    mixHash(state, plaintext);
    return plaintext;
  }
  const ciphertext = chacha20poly1305(state.k, nonceBytes(state.n), state.h).encrypt(plaintext);
  state.n += 1n;
  mixHash(state, ciphertext);
  return ciphertext;
}

function decryptAndHash(state: SymmetricState, data: Uint8Array): Uint8Array {
  if (state.k === null) {
    mixHash(state, data);
    return data;
  }
  if (data.length < TAG_LEN) throw new NoiseError("encrypted handshake message is too short");
  let plaintext: Uint8Array;
  try {
    plaintext = chacha20poly1305(state.k, nonceBytes(state.n), state.h).decrypt(data);
  } catch {
    throw new NoiseError("could not decrypt handshake message");
  }
  state.n += 1n;
  mixHash(state, data);
  return plaintext;
}

function dh(privateKey: Uint8Array, publicKey: Uint8Array): Uint8Array {
  try {
    return x25519.getSharedSecret(privateKey, publicKey);
  } catch {
    throw new NoiseError("invalid X25519 key material");
  }
}

/** Noise XX initiator handshake. */
export class NoiseInitiator {
  private readonly staticPrivate: Uint8Array;
  private readonly staticPublic: Uint8Array;
  private ephemeralPrivate: Uint8Array | null = null;
  private remoteEphemeral: Uint8Array | null = null;
  private state: SymmetricState;
  private step = 0;

  constructor(privateKey: Uint8Array) {
    if (privateKey.length !== 32) throw new NoiseError("private key must be 32 bytes");
    this.staticPrivate = privateKey.slice();
    try {
      this.staticPublic = x25519.getPublicKey(this.staticPrivate);
    } catch {
      throw new NoiseError("invalid private key");
    }
    const h = hash(PROTOCOL_NAME);
    this.state = { h, ck: h.slice(), k: null, n: 0n };
    mixHash(this.state, NOISE_PROLOGUE);
  }

  /** -> e */
  writeMessage1(): Uint8Array {
    if (this.step !== 0) throw new NoiseError("unexpected handshake step");
    const ephemeralPrivate = randomBytes(32);
    const ephemeralPublic = x25519.getPublicKey(ephemeralPrivate);
    this.ephemeralPrivate = ephemeralPrivate;
    mixHash(this.state, ephemeralPublic);
    // snow always runs EncryptAndHash over the (here empty) payload and mixes
    // it into h, even while no key is set. Skipping this desynchronises h and
    // makes message 2 fail to decrypt.
    mixHash(this.state, EMPTY);
    this.step = 1;
    return ephemeralPublic;
  }

  /** <- e, ee, s, es */
  readMessage2(message: Uint8Array): Uint8Array {
    if (this.step !== 1 || this.ephemeralPrivate === null) {
      throw new NoiseError("unexpected handshake step");
    }
    // e (32) + encrypted static key (32 + 16) + encrypted empty payload (16).
    if (message.length !== 96) throw new NoiseError("unexpected handshake message length");
    const remoteEphemeral = message.slice(0, 32);
    this.remoteEphemeral = remoteEphemeral;
    mixHash(this.state, remoteEphemeral);
    mixKey(this.state, dh(this.ephemeralPrivate, remoteEphemeral)); // ee
    const remoteStatic = decryptAndHash(this.state, message.slice(32, 80));
    if (remoteStatic.length !== 32) throw new NoiseError("responder static key has wrong length");
    mixKey(this.state, dh(this.ephemeralPrivate, remoteStatic)); // es
    const payload = decryptAndHash(this.state, message.slice(80));
    if (payload.length !== 0) throw new NoiseError("unexpected payload in handshake");
    this.step = 2;
    return remoteStatic.slice();
  }

  /** -> s, se */
  writeMessage3(): HandshakeResult {
    if (this.step !== 2 || this.ephemeralPrivate === null || this.remoteEphemeral === null) {
      throw new NoiseError("unexpected handshake step");
    }
    const encryptedStatic = encryptAndHash(this.state, this.staticPublic);
    mixKey(this.state, dh(this.staticPrivate, this.remoteEphemeral)); // se
    const encryptedPayload = encryptAndHash(this.state, EMPTY);
    const message = concatBytes(encryptedStatic, encryptedPayload);
    const handshakeHash = this.state.h.slice();
    const [txKey, rxKey] = hkdf(this.state.ck, EMPTY);
    const transport = new NoiseTransport(txKey, rxKey);
    this.ephemeralPrivate = null;
    this.step = 3;
    return {
      message,
      handshakeHash,
      sas: deriveSas(handshakeHash),
      transport,
    };
  }
}

/** Constant-time comparison re-export for pin checks. */
export { bytesEqual };

import { blake3 } from "@noble/hashes/blake3";
import { describe, expect, it } from "vitest";

import { blake3Hex, createBlake3, deviceIdFromPublic, deriveSas } from "../src/lib/blake3";

describe("blake3", () => {
  it("matches the official test vectors", () => {
    expect(blake3Hex(new Uint8Array())).toBe(
      "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
    );
    expect(blake3Hex(new TextEncoder().encode("abc"))).toBe(
      "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
    );
  });

  it("streaming equals one-shot", () => {
    const data = new Uint8Array(1000).map((_, i) => (i * 13) & 0xff);
    const stream = createBlake3();
    stream.update(data.subarray(0, 300));
    stream.update(data.subarray(300, 301));
    stream.update(data.subarray(301));
    expect(Buffer.from(stream.digest()).toString("hex")).toBe(blake3Hex(data));
  });

  it("SAS derivation matches the pinned derive_key vector", () => {
    // Pinned output of blake3::derive_key("PastePigeon SAS v1", [1u8; 32]);
    // the interop test proves the Rust core derives the identical digest.
    const digest = blake3(new Uint8Array(32).fill(1), { context: "PastePigeon SAS v1", dkLen: 32 });
    expect(Buffer.from(digest).toString("hex")).toBe(
      "e2570edf64c0b644c1fca696336d8e3e54b8d0c77dfb903deb664ff033ce98ea",
    );
    const value = (((digest[0] << 24) | (digest[1] << 16) | (digest[2] << 8) | digest[3]) >>> 0) % 1_000_000;
    expect(deriveSas(new Uint8Array(32).fill(1))).toBe(value.toString().padStart(6, "0"));
  });

  it("deriveSas is stable, six digits and input-sensitive", () => {
    const a = deriveSas(new Uint8Array(32).fill(1));
    const b = deriveSas(new Uint8Array(32).fill(1));
    const c = deriveSas(new Uint8Array(32).fill(2));
    expect(a).toBe(b);
    expect(a).toMatch(/^\d{6}$/);
    expect(a).not.toBe(c);
  });

  it("deviceIdFromPublic is 32 lowercase hex characters", () => {
    const id = deviceIdFromPublic(new Uint8Array(32).fill(7));
    expect(id).toMatch(/^[0-9a-f]{32}$/);
    expect(() => deviceIdFromPublic(new Uint8Array(31))).toThrow();
  });
});

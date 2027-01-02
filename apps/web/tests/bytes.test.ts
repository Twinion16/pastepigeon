import { describe, expect, it } from "vitest";

import {
  base64StandardDecode,
  base64StandardEncode,
  base64UrlDecode,
  base64UrlEncode,
  bytesEqual,
  concatBytes,
  filterControls,
  fromHex,
  isLowerHex,
  takeCodePoints,
  toHex,
  trimRust,
  utf8ByteLength,
  utf8Decode,
  utf8Encode,
} from "../src/lib/bytes";

describe("utf8", () => {
  it("round-trips arbitrary text", () => {
    const text = "pigeon 🐦 — ünïcodé 中文";
    expect(utf8Decode(utf8Encode(text))).toBe(text);
    expect(utf8ByteLength(text)).toBe(Buffer.from(text, "utf8").length);
  });

  it("rejects malformed byte sequences", () => {
    expect(() => utf8Decode(new Uint8Array([0xff, 0xfe, 0xfd]))).toThrow();
    expect(() => utf8Decode(new Uint8Array([0xc3]))).toThrow();
  });
});

describe("hex", () => {
  it("encodes lowercase and decodes back", () => {
    const bytes = new Uint8Array([0, 1, 15, 16, 255, 128]);
    const text = toHex(bytes);
    expect(text).toBe("00010f10ff80");
    expect(fromHex(text)).toEqual(bytes);
  });

  it("isLowerHex rejects uppercase, wrong length and non-hex", () => {
    expect(isLowerHex("0123456789abcdef", 16)).toBe(true);
    expect(isLowerHex("0123456789ABCDEF", 16)).toBe(false);
    expect(isLowerHex("0123456789abcde", 16)).toBe(false);
    expect(isLowerHex("0123456789abcdeg", 16)).toBe(false);
    expect(isLowerHex("0123456789abcdef")).toBe(true);
  });

  it("bytesEqual is length-aware and content-aware", () => {
    expect(bytesEqual(new Uint8Array([1, 2]), new Uint8Array([1, 2]))).toBe(true);
    expect(bytesEqual(new Uint8Array([1, 2]), new Uint8Array([1, 3]))).toBe(false);
    expect(bytesEqual(new Uint8Array([1]), new Uint8Array([1, 0]))).toBe(false);
  });

  it("concatBytes preserves order", () => {
    expect(concatBytes(new Uint8Array([1]), new Uint8Array(), new Uint8Array([2, 3]))).toEqual(
      new Uint8Array([1, 2, 3]),
    );
  });
});

describe("base64", () => {
  it("url-safe no-padding round-trips", () => {
    for (const length of [0, 1, 2, 3, 16, 31, 32, 100]) {
      const bytes = new Uint8Array(length).map((_, i) => (i * 7) & 0xff);
      const encoded = base64UrlEncode(bytes);
      expect(encoded).not.toContain("=");
      expect(encoded).not.toMatch(/[+/]/);
      expect(base64UrlDecode(encoded)).toEqual(bytes);
    }
  });

  it("standard padding round-trips and rejects missing padding", () => {
    const bytes = new Uint8Array([1, 2, 3, 4, 5]);
    const encoded = base64StandardEncode(bytes);
    expect(encoded).toBe("AQIDBAU=");
    expect(base64StandardDecode(encoded)).toEqual(bytes);
    expect(() => base64StandardDecode("AQIDBAU")).toThrow();
  });

  it("rejects non-canonical trailing bits", () => {
    // "QQ" is canonical (Q=16, Q=16 => 0x41 with zero leftover bits).
    expect(base64UrlDecode("QQ")).toEqual(new Uint8Array([0x41]));
    expect(() => base64UrlDecode("AB")).toThrow(); // leftover bits non-zero
  });

  it("rejects invalid characters and lengths", () => {
    expect(() => base64UrlDecode("A===")).toThrow();
    expect(() => base64UrlDecode("AAAA*")).toThrow();
    expect(() => base64StandardDecode("AAAA+")).toThrow();
    expect(() => base64UrlDecode("AAAA+")).toThrow();
  });
});

describe("unicode helpers", () => {
  it("trimRust matches Rust str::trim", () => {
    expect(trimRust("  hi  ")).toBe("hi");
    expect(trimRust("\u{00a0}x\u{3000}")).toBe("x");
    expect(trimRust("plain")).toBe("plain");
  });

  it("filterControls strips Cc like Rust char::is_control", () => {
    expect(filterControls("a\u{0000}b\u{007f}c\u{009f}d")).toBe("abcd");
    // Rust char::is_control() includes tab/newline, so they are stripped.
    expect(filterControls("keep \t newline\n")).toBe("keep  newline");
  });

  it("takeCodePoints counts scalar values, not utf-16 units", () => {
    expect(takeCodePoints("🐦🐦🐦x", 3)).toBe("🐦🐦🐦");
    expect(takeCodePoints("abc", 10)).toBe("abc");
  });
});

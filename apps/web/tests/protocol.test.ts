import { describe, expect, it } from "vitest";

import {
  classify,
  createClipboardItem,
  decodeMessage,
  encodeMessage,
  sanitizeFileName,
  uniqueFileName,
  validateClipboardItem,
  type WireMessage,
} from "../src/lib/protocol";

describe("classify (mirrors pigeon_core::model)", () => {
  it("matches the Rust vectors", () => {
    expect(classify("https://example.com/path?q=1")).toBe("link");
    expect(classify("hello world")).toBe("text");
    expect(classify("https://example.com has spaces")).toBe("text");
    expect(classify('fn main() {\n    println!("hi");\n}')).toBe("code");
    expect(classify("line one\nline two")).toBe("text");
    // Three lines but no code cues => text.
    expect(classify("first line\nsecond line\nthird line")).toBe("text");
    // Indented multi-line with '=' is treated as code.
    expect(classify("  a\n  b = 1\n  c")).toBe("code");
  });

  it("treats uppercase schemes and long urls correctly", () => {
    expect(classify("HTTPS://EXAMPLE.COM/X")).toBe("link");
    expect(classify("http://")).toBe("text");
    expect(classify("https://user@host.example:8080/a/b?c=d#e")).toBe("link");
  });
});

describe("validateClipboardItem", () => {
  const good = () => createClipboardItem("a".repeat(32), "PC", "hello", 42);

  it("accepts locally created items", () => {
    const item = good();
    const result = validateClipboardItem(item);
    expect(result.ok).toBe(true);
  });

  it("rejects with the exact Rust error strings", () => {
    const cases: [object, string][] = [
      [{ ...good(), id: "XYZ" }, "id must be 32 hex characters"],
      [{ ...good(), origin_device_id: "A".repeat(32) }, "origin_device_id must be 32 hex characters"],
      [{ ...good(), origin_device_name: "" }, "invalid origin device name"],
      [{ ...good(), text: "" }, "text is empty"],
      [{ ...good(), content_hash: "0".repeat(63) }, "malformed content hash"],
      [{ ...good(), content_hash: "0".repeat(64) }, "content hash mismatch"],
      [{ ...good(), kind: "link" }, "kind does not match clipboard content"],
    ];
    for (const [item, reason] of cases) {
      const result = validateClipboardItem(item);
      expect(result).toEqual({ ok: false, reason });
    }
    expect(validateClipboardItem("not-an-item")).toEqual({
      ok: false,
      reason: "invalid clipboard item",
    });
    expect(validateClipboardItem({ ...good(), created_at_ms: -1 })).toEqual({
      ok: false,
      reason: "invalid clipboard item",
    });
  });

  it("assigns fresh ids and stable hashes", () => {
    const a = createClipboardItem("a".repeat(32), "PC", "same", 1);
    const b = createClipboardItem("a".repeat(32), "PC", "same", 1);
    expect(a.id).not.toBe(b.id);
    expect(a.content_hash).toBe(b.content_hash);
  });
});

describe("sanitizeFileName (mirrors pigeon_core::transfer)", () => {
  it("matches the Rust vectors", () => {
    expect(sanitizeFileName("report.pdf")).toBe("report.pdf");
    expect(sanitizeFileName("../../etc/passwd")).toBe("passwd");
    expect(sanitizeFileName("C:\\Users\\me\\AppData\\secret.txt")).toBe("secret.txt");
    expect(sanitizeFileName('a<b>c:d"e|f?g*h.txt')).toBe("a_b_c_d_e_f_g_h.txt");
    expect(sanitizeFileName("notes.txt...  ")).toBe("notes.txt");
    expect(sanitizeFileName("..")).toBe("file");
    expect(sanitizeFileName("")).toBe("file");
    expect(sanitizeFileName("CON")).toBe("_CON");
    expect(sanitizeFileName("nul.txt")).toBe("_nul.txt");
    expect(sanitizeFileName("COM1")).toBe("_COM1");
    expect(sanitizeFileName("com10.txt")).toBe("com10.txt");
    expect(sanitizeFileName("tab\there\nname.txt")).toBe("tabherename.txt");
  });

  it("caps length at 128 code points and re-trims", () => {
    const long = sanitizeFileName("x".repeat(300));
    expect(Array.from(long).length).toBe(128);
    expect(sanitizeFileName("y".repeat(127) + "...")).toBe("y".repeat(127));
  });

  it("collapses names made only of dots and spaces", () => {
    expect(sanitizeFileName(" . . ")).toBe("file");
  });
});

describe("uniqueFileName", () => {
  it("appends (1), (2), ... before the extension", () => {
    const taken = new Set(["photo.bin"]);
    const next = (name: string) => uniqueFileName(name, (c) => taken.has(c));
    expect(next("photo.bin")).toBe("photo (1).bin");
    taken.add("photo (1).bin");
    expect(next("photo.bin")).toBe("photo (2).bin");
  });

  it("handles extensionless names", () => {
    const taken = new Set(["notes"]);
    expect(uniqueFileName("notes", (c) => taken.has(c))).toBe("notes (1)");
  });
});

describe("wire messages", () => {
  it("encode with the serde tag names", () => {
    const hello: WireMessage = {
      type: "hello",
      protocol: "pastepigeon/1",
      device_id: "a".repeat(32),
      device_name: "Phone",
      platform: "web",
      pairing_token: null,
      capabilities: ["file_transfer_v1"],
    };
    expect(new TextDecoder().decode(encodeMessage(hello))).toContain('"type":"hello"');
    const ack: WireMessage = {
      type: "clipboard_ack",
      item_id: "b".repeat(32),
      status: "blocked_sensitive",
      reason: "api_token",
    };
    expect(new TextDecoder().decode(encodeMessage(ack))).toContain('"type":"clipboard_ack"');
    expect(new TextDecoder().decode(encodeMessage(ack))).toContain('"status":"blocked_sensitive"');
    // Empty capability lists are skipped like serde skip_serializing_if.
    const bare = { ...hello, capabilities: [] };
    expect(new TextDecoder().decode(encodeMessage(bare))).not.toContain("capabilities");
  });

  it("round-trip through encode/decode", () => {
    const messages: WireMessage[] = [
      {
        type: "file_offer",
        transfer_id: "c".repeat(32),
        name: "doc.txt",
        size: 123,
        blake3: "d".repeat(64),
      },
      { type: "file_response", transfer_id: "c".repeat(32), accepted: false, reason: "invalid file hash" },
      { type: "file_chunk", transfer_id: "c".repeat(32), index: 4, data: "QUJD" },
      { type: "file_complete", transfer_id: "c".repeat(32) },
      { type: "file_result", transfer_id: "c".repeat(32), ok: true, saved_name: "doc (1).txt", reason: null },
      { type: "ping", nonce: 7 },
      { type: "pong", nonce: 7 },
      { type: "goodbye", reason: "host closing" },
      { type: "sas_confirm", approved: true },
      { type: "hello_ack", protocol: "pastepigeon/1", device_id: "a".repeat(32), device_name: "PC", platform: "windows", accepted: true, pairing_required: true, trusted: false, reason: null, capabilities: [] },
    ];
    for (const message of messages) {
      expect(decodeMessage(encodeMessage(message))).toEqual(message);
    }
  });

  it("rejects malformed frames", () => {
    expect(() => decodeMessage(new TextEncoder().encode("not json"))).toThrow();
    expect(() => decodeMessage(new TextEncoder().encode("[1,2]"))).toThrow();
    expect(() => decodeMessage(new TextEncoder().encode('{"type":"nope"}'))).toThrow();
    expect(() =>
      decodeMessage(new TextEncoder().encode('{"type":"clipboard_ack","item_id":"x","status":"weird","reason":null}')),
    ).toThrow(/status/);
    expect(() =>
      decodeMessage(new TextEncoder().encode('{"type":"ping","nonce":-1}')),
    ).toThrow();
  });
});

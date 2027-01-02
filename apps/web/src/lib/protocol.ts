// Protocol constants, wire messages, clipboard/file validation and the file
// name sanitiser. Every rule here mirrors `pigeon-core` so the browser client
// behaves exactly like the native ones.

import {
  codePoints,
  isLowerHex,
  isWhitespaceCodePoint,
  randomBytes,
  toHex,
  trimEndRust,
  trimRust,
  utf8ByteLength,
  utf8Decode,
  utf8Encode,
} from "./bytes";
import { blake3Hex } from "./blake3";

export const PROTOCOL_VERSION = "pastepigeon/1";
export const MAX_MESSAGE_BYTES = 128 * 1024;
export const MAX_FRAME_BYTES = MAX_MESSAGE_BYTES + 64;
export const MAX_HANDSHAKE_FRAME_BYTES = 4096;
export const MAX_TEXT_BYTES = 64 * 1024;

export const FILE_TRANSFER_CAPABILITY = "file_transfer_v1";
export const MAX_FILE_BYTES = 50 * 1024 * 1024;
export const FILE_CHUNK_BYTES = 44 * 1024;
export const MAX_FILE_NAME_CHARS = 128;

export class ProtocolError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ProtocolError";
  }
}

export type ContentKind = "text" | "link" | "code";
export type AckStatus = "stored" | "duplicate" | "blocked_sensitive" | "rejected";

export interface ClipboardItem {
  id: string;
  origin_device_id: string;
  origin_device_name: string;
  kind: ContentKind;
  content_hash: string;
  text: string;
  created_at_ms: number;
}

export type WireMessage =
  | {
      type: "hello";
      protocol: string;
      device_id: string;
      device_name: string;
      platform: string;
      pairing_token: string | null;
      capabilities: string[];
    }
  | {
      type: "hello_ack";
      protocol: string;
      device_id: string;
      device_name: string;
      platform: string;
      accepted: boolean;
      pairing_required: boolean;
      trusted: boolean;
      reason: string | null;
      capabilities: string[];
    }
  | { type: "sas_confirm"; approved: boolean }
  | { type: "clipboard_update"; item: unknown }
  | { type: "clipboard_ack"; item_id: string; status: AckStatus; reason: string | null }
  | { type: "file_offer"; transfer_id: string; name: string; size: number; blake3: string }
  | { type: "file_response"; transfer_id: string; accepted: boolean; reason: string | null }
  | { type: "file_chunk"; transfer_id: string; index: number; data: string }
  | { type: "file_complete"; transfer_id: string }
  | {
      type: "file_result";
      transfer_id: string;
      ok: boolean;
      saved_name: string | null;
      reason: string | null;
    }
  | { type: "ping"; nonce: number }
  | { type: "pong"; nonce: number }
  | { type: "goodbye"; reason: string | null };

// ---------------------------------------------------------------------------
// Clipboard classification and validation
// ---------------------------------------------------------------------------

/** Rust `str::lines()` semantics (splits on `\n`, strips a trailing `\r`). */
function rustLines(text: string): string[] {
  if (text === "") return [];
  const parts = text.split("\n");
  if (parts[parts.length - 1] === "") parts.pop();
  return parts.map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

function hasUnicodeWhitespace(text: string): boolean {
  for (const ch of text) {
    if (isWhitespaceCodePoint(ch.codePointAt(0)!)) return true;
  }
  return false;
}

function asciiLower(text: string): string {
  let out = "";
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    out += c >= 65 && c <= 90 ? String.fromCharCode(c + 32) : text[i];
  }
  return out;
}

function isSingleUrl(trimmed: string): boolean {
  if (trimmed.length === 0 || utf8ByteLength(trimmed) > 2048) return false;
  if (hasUnicodeWhitespace(trimmed)) return false;
  const lower = asciiLower(trimmed);
  if (!lower.startsWith("http://") && !lower.startsWith("https://")) return false;
  const marker = trimmed.indexOf("://");
  const rest = marker >= 0 ? trimmed.slice(marker + 3) : "";
  let end = rest.length;
  for (const stop of ["/", "?", "#"]) {
    const idx = rest.indexOf(stop);
    if (idx >= 0 && idx < end) end = idx;
  }
  return rest.slice(0, end).length > 0;
}

const CODE_MARKERS = [
  "fn ",
  "def ",
  "function ",
  "class ",
  "import ",
  "#include",
  "public ",
  "private ",
  "const ",
  "let ",
  "var ",
  "return ",
  "=>",
  "{\n",
  "{\r\n",
  ";\n",
  ";\r\n",
  "</",
];

function looksLikeCode(text: string): boolean {
  if (!text.includes("\n")) return false;
  const trimmed = trimRust(text);
  if (trimmed.startsWith("http://") || trimmed.startsWith("https://")) return false;
  if (CODE_MARKERS.some((marker) => text.includes(marker))) return true;
  const lines = rustLines(text);
  const indented = lines.filter((l) => l.startsWith("  ") || l.startsWith("\t")).length;
  return indented >= 2 && lines.length >= 3 && (text.includes("{") || text.includes("="));
}

/** Best-effort content kind, identical to `pigeon_core::model::classify`. */
export function classify(text: string): ContentKind {
  const trimmed = trimRust(text);
  if (isSingleUrl(trimmed)) return "link";
  if (looksLikeCode(text)) return "code";
  return "text";
}

export function contentHash(text: string): string {
  return blake3Hex(utf8Encode(text));
}

export function randomHexId(bytes = 16): string {
  return toHex(randomBytes(bytes));
}

export type ValidationResult =
  | { ok: true; item: ClipboardItem }
  | { ok: false; reason: string };

/** Validate an item received inside `clipboard_update` (mirrors `ClipboardItem::validate`). */
export function validateClipboardItem(value: unknown): ValidationResult {
  const invalid = (reason: string): ValidationResult => ({ ok: false, reason });
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return invalid("invalid clipboard item");
  }
  const raw = value as Record<string, unknown>;
  const strings = [
    "id",
    "origin_device_id",
    "origin_device_name",
    "kind",
    "content_hash",
    "text",
  ] as const;
  for (const key of strings) {
    if (typeof raw[key] !== "string") return invalid("invalid clipboard item");
  }
  if (
    typeof raw.created_at_ms !== "number" ||
    !Number.isInteger(raw.created_at_ms) ||
    raw.created_at_ms < 0
  ) {
    return invalid("invalid clipboard item");
  }
  const item = raw as unknown as ClipboardItem;
  if (!isLowerHex(item.id, 32)) return invalid("id must be 32 hex characters");
  if (!isLowerHex(item.origin_device_id, 32)) {
    return invalid("origin_device_id must be 32 hex characters");
  }
  if (item.origin_device_name.length === 0 || utf8ByteLength(item.origin_device_name) > 128) {
    return invalid("invalid origin device name");
  }
  if (item.text.length === 0) return invalid("text is empty");
  if (utf8ByteLength(item.text) > MAX_TEXT_BYTES) return invalid("text exceeds limit");
  if (!isLowerHex(item.content_hash, 64)) return invalid("malformed content hash");
  if (item.content_hash !== contentHash(item.text)) return invalid("content hash mismatch");
  if (item.kind !== "text" && item.kind !== "link" && item.kind !== "code") {
    return invalid("kind does not match clipboard content");
  }
  if (item.kind !== classify(item.text)) return invalid("kind does not match clipboard content");
  return { ok: true, item };
}

/** Create a new local clipboard item (fresh random id, hash and kind). */
export function createClipboardItem(
  originDeviceId: string,
  originDeviceName: string,
  text: string,
  createdAtMs: number,
): ClipboardItem {
  return {
    id: randomHexId(16),
    origin_device_id: originDeviceId,
    origin_device_name: originDeviceName,
    kind: classify(text),
    content_hash: contentHash(text),
    text,
    created_at_ms: createdAtMs,
  };
}

// ---------------------------------------------------------------------------
// File transfer helpers
// ---------------------------------------------------------------------------

export function validTransferId(id: string): boolean {
  return isLowerHex(id, 32);
}

export function validFileHash(hash: string): boolean {
  return isLowerHex(hash, 64);
}

function isReservedWindowsName(stem: string): boolean {
  const upper = stem.toUpperCase();
  if (upper === "CON" || upper === "PRN" || upper === "AUX" || upper === "NUL") return true;
  if (upper.length !== 4) return false;
  const head = upper.slice(0, 3);
  const last = upper.charCodeAt(3);
  return (head === "COM" || head === "LPT") && last >= 49 && last <= 57;
}

/** Mirror of `pigeon_core::transfer::sanitize_file_name`. */
export function sanitizeFileName(raw: string): string {
  const segments = raw.split(/[/\\]/);
  const base = segments[segments.length - 1] ?? raw;
  let cleaned = "";
  for (const ch of base) {
    const cp = ch.codePointAt(0)!;
    if (cp <= 0x1f || (cp >= 0x7f && cp <= 0x9f)) continue;
    if (ch === "<" || ch === ">" || ch === ":" || ch === '"' || ch === "|" || ch === "?" || ch === "*") {
      cleaned += "_";
    } else {
      cleaned += ch;
    }
  }
  cleaned = trimRust(cleaned);
  while (cleaned.endsWith(".") || cleaned.endsWith(" ")) cleaned = cleaned.slice(0, -1);
  const allDotsOrSpace = codePoints(cleaned).every(
    (ch) => ch === "." || isWhitespaceCodePoint(ch.codePointAt(0)!),
  );
  if (allDotsOrSpace) cleaned = "";
  if (cleaned.length === 0) return "file";
  const stem = trimEndRust(cleaned.split(".")[0] ?? cleaned);
  if (isReservedWindowsName(stem)) cleaned = "_" + cleaned;
  const cps = codePoints(cleaned);
  if (cps.length > MAX_FILE_NAME_CHARS) {
    cleaned = cps.slice(0, MAX_FILE_NAME_CHARS).join("");
    while (cleaned.endsWith(".") || cleaned.endsWith(" ")) cleaned = cleaned.slice(0, -1);
    if (cleaned.length === 0) return "file";
  }
  return cleaned;
}

/** Split "name.ext" at the last dot, keeping the dot with the extension. */
export function splitStemExt(name: string): [string, string] {
  const pos = name.lastIndexOf(".");
  if (pos > 0) return [name.slice(0, pos), name.slice(pos)];
  return [name, ""];
}

/**
 * Pick a download name that does not collide with an already received file:
 * `name`, `stem (1).ext`, `stem (2).ext`, ...
 */
export function uniqueFileName(
  name: string,
  exists: (candidate: string) => boolean,
  randomSuffix: () => string = () => toHex(randomBytes(4)),
): string {
  if (!exists(name)) return name;
  const [stem, ext] = splitStemExt(name);
  for (let index = 1; index <= 999; index++) {
    const candidate = `${stem} (${index})${ext}`;
    if (!exists(candidate)) return candidate;
  }
  return `${stem}-${randomSuffix()}${ext}`;
}

/** UTF-8 byte length of a text item, and whether an item still fits in a Noise message. */
export function fitsNoisePlaintext(plaintext: Uint8Array): boolean {
  return plaintext.length <= 65535 - 16;
}

// ---------------------------------------------------------------------------
// Wire message JSON encoding/decoding
// ---------------------------------------------------------------------------

/** Serialize a wire message as compact JSON, matching serde's field names. */
export function encodeMessage(message: WireMessage): Uint8Array {
  let value: Record<string, unknown>;
  switch (message.type) {
    case "hello":
      value = {
        type: "hello",
        protocol: message.protocol,
        device_id: message.device_id,
        device_name: message.device_name,
        platform: message.platform,
        pairing_token: message.pairing_token,
      };
      if (message.capabilities.length > 0) value.capabilities = message.capabilities;
      break;
    case "hello_ack":
      value = {
        type: "hello_ack",
        protocol: message.protocol,
        device_id: message.device_id,
        device_name: message.device_name,
        platform: message.platform,
        accepted: message.accepted,
        pairing_required: message.pairing_required,
        trusted: message.trusted,
        reason: message.reason,
      };
      if (message.capabilities.length > 0) value.capabilities = message.capabilities;
      break;
    case "sas_confirm":
      value = { type: "sas_confirm", approved: message.approved };
      break;
    case "clipboard_update":
      value = { type: "clipboard_update", item: message.item };
      break;
    case "clipboard_ack":
      value = {
        type: "clipboard_ack",
        item_id: message.item_id,
        status: message.status,
        reason: message.reason,
      };
      break;
    case "file_offer":
      value = {
        type: "file_offer",
        transfer_id: message.transfer_id,
        name: message.name,
        size: message.size,
        blake3: message.blake3,
      };
      break;
    case "file_response":
      value = {
        type: "file_response",
        transfer_id: message.transfer_id,
        accepted: message.accepted,
        reason: message.reason,
      };
      break;
    case "file_chunk":
      value = {
        type: "file_chunk",
        transfer_id: message.transfer_id,
        index: message.index,
        data: message.data,
      };
      break;
    case "file_complete":
      value = { type: "file_complete", transfer_id: message.transfer_id };
      break;
    case "file_result":
      value = {
        type: "file_result",
        transfer_id: message.transfer_id,
        ok: message.ok,
        saved_name: message.saved_name,
        reason: message.reason,
      };
      break;
    case "ping":
      value = { type: "ping", nonce: message.nonce };
      break;
    case "pong":
      value = { type: "pong", nonce: message.nonce };
      break;
    case "goodbye":
      value = { type: "goodbye", reason: message.reason };
      break;
  }
  return utf8Encode(JSON.stringify(value));
}

function reqString(obj: Record<string, unknown>, key: string): string {
  const v = obj[key];
  if (typeof v !== "string") throw new ProtocolError(`field '${key}' must be a string`);
  return v;
}

function optString(obj: Record<string, unknown>, key: string): string | null {
  const v = obj[key];
  if (v === null || v === undefined) return null;
  if (typeof v !== "string") throw new ProtocolError(`field '${key}' must be a string or null`);
  return v;
}

function reqBool(obj: Record<string, unknown>, key: string): boolean {
  const v = obj[key];
  if (typeof v !== "boolean") throw new ProtocolError(`field '${key}' must be a boolean`);
  return v;
}

function reqUInt(obj: Record<string, unknown>, key: string): number {
  const v = obj[key];
  if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || !Number.isSafeInteger(v)) {
    throw new ProtocolError(`field '${key}' must be a non-negative integer`);
  }
  return v;
}

function optStringArray(obj: Record<string, unknown>, key: string): string[] {
  const v = obj[key];
  if (v === undefined || v === null) return [];
  if (!Array.isArray(v) || v.some((x) => typeof x !== "string")) {
    throw new ProtocolError(`field '${key}' must be an array of strings`);
  }
  return v as string[];
}

export function decodeMessage(bytes: Uint8Array): WireMessage {
  let parsed: unknown;
  try {
    parsed = JSON.parse(utf8Decode(bytes));
  } catch {
    throw new ProtocolError("message is not valid UTF-8 JSON");
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
    throw new ProtocolError("message must be a JSON object");
  }
  const obj = parsed as Record<string, unknown>;
  const type = obj.type;
  switch (type) {
    case "hello":
      return {
        type: "hello",
        protocol: reqString(obj, "protocol"),
        device_id: reqString(obj, "device_id"),
        device_name: reqString(obj, "device_name"),
        platform: reqString(obj, "platform"),
        pairing_token: optString(obj, "pairing_token"),
        capabilities: optStringArray(obj, "capabilities"),
      };
    case "hello_ack":
      return {
        type: "hello_ack",
        protocol: reqString(obj, "protocol"),
        device_id: reqString(obj, "device_id"),
        device_name: reqString(obj, "device_name"),
        platform: reqString(obj, "platform"),
        accepted: reqBool(obj, "accepted"),
        pairing_required: reqBool(obj, "pairing_required"),
        trusted: reqBool(obj, "trusted"),
        reason: optString(obj, "reason"),
        capabilities: optStringArray(obj, "capabilities"),
      };
    case "sas_confirm":
      return { type: "sas_confirm", approved: reqBool(obj, "approved") };
    case "clipboard_update":
      return { type: "clipboard_update", item: obj.item };
    case "clipboard_ack": {
      const status = obj.status;
      if (
        status !== "stored" &&
        status !== "duplicate" &&
        status !== "blocked_sensitive" &&
        status !== "rejected"
      ) {
        throw new ProtocolError("unknown clipboard ack status");
      }
      return {
        type: "clipboard_ack",
        item_id: reqString(obj, "item_id"),
        status,
        reason: optString(obj, "reason"),
      };
    }
    case "file_offer":
      return {
        type: "file_offer",
        transfer_id: reqString(obj, "transfer_id"),
        name: reqString(obj, "name"),
        size: reqUInt(obj, "size"),
        blake3: reqString(obj, "blake3"),
      };
    case "file_response":
      return {
        type: "file_response",
        transfer_id: reqString(obj, "transfer_id"),
        accepted: reqBool(obj, "accepted"),
        reason: optString(obj, "reason"),
      };
    case "file_chunk":
      return {
        type: "file_chunk",
        transfer_id: reqString(obj, "transfer_id"),
        index: reqUInt(obj, "index"),
        data: reqString(obj, "data"),
      };
    case "file_complete":
      return { type: "file_complete", transfer_id: reqString(obj, "transfer_id") };
    case "file_result":
      return {
        type: "file_result",
        transfer_id: reqString(obj, "transfer_id"),
        ok: reqBool(obj, "ok"),
        saved_name: optString(obj, "saved_name"),
        reason: optString(obj, "reason"),
      };
    case "ping":
      return { type: "ping", nonce: reqUInt(obj, "nonce") };
    case "pong":
      return { type: "pong", nonce: reqUInt(obj, "nonce") };
    case "goodbye":
      return { type: "goodbye", reason: optString(obj, "reason") };
    default:
      throw new ProtocolError("unknown message type");
  }
}

// Shared state shapes for the phone web client (framework-free).

import type { ClipboardItem } from "./protocol";

export type Phase =
  | "boot"
  | "welcome"
  | "confirm"
  | "connecting"
  | "pairing"
  | "connected"
  | "reconnecting"
  | "error";

export interface HostInfo {
  hostId: string;
  name: string;
  /** "windows", "web", "unknown", ... (informational only). */
  platform: string;
  /** base64url (no padding) X25519 static public key. */
  publicKey: string;
  /** IP:port text from the pairing link. */
  address: string;
}

export interface PendingPairing {
  name: string;
  platform: string;
  hostId: string;
  publicKey: string;
  /** IP:port text from the pairing link (shown as the server address). */
  address: string;
  token: string;
}

export interface ReceivedClipboardEntry {
  item: ClipboardItem;
  receivedAt: number;
}

export type SentStatus = "pending" | "stored" | "duplicate" | "blocked" | "rejected" | "failed";

export interface SentClipboardEntry {
  item: ClipboardItem;
  status: SentStatus;
  reason: string | null;
  sentAt: number;
}

export type OutgoingFilePhase =
  | "hashing"
  | "offering"
  | "transferring"
  | "verifying"
  | "done"
  | "failed";

export interface OutgoingFileEntry {
  transferId: string;
  name: string;
  size: number;
  sentBytes: number;
  phase: OutgoingFilePhase;
  savedName: string | null;
  error: string | null;
}

export interface ReceivedFileEntry {
  transferId: string;
  /** Final, collision-free download name chosen on this device. */
  name: string;
  size: number;
  blake3: string;
  url: string;
  receivedAt: number;
}

export interface IncomingFileProgress {
  transferId: string;
  name: string;
  receivedBytes: number;
  size: number;
}

export interface AppErrorInfo {
  kind: string;
  title: string;
  message: string;
  /** Show "Try again" on the error screen (pairing confirm screen exists). */
  canRetryPairing: boolean;
}

export interface PigeonSnapshot {
  phase: Phase;
  /** Sanitized identity name that will be sent to the PC. */
  deviceName: string;
  /** Editable draft shown on the pairing confirm screen. */
  deviceNameDraft: string;
  deviceId: string;
  host: HostInfo | null;
  pendingPairing: PendingPairing | null;
  pairingSas: string | null;
  /** null = waiting for the user, true = user approved (waiting for PC). */
  pairingApproved: boolean | null;
  pairingNotice: string | null;
  error: AppErrorInfo | null;
  connected: boolean;
  pingMs: number | null;
  retryInMs: number | null;
  retryAttempt: number;
  supportsFiles: boolean;
  clipboard: ReceivedClipboardEntry[];
  sent: SentClipboardEntry[];
  files: ReceivedFileEntry[];
  outgoingFiles: OutgoingFileEntry[];
  incomingFile: IncomingFileProgress | null;
  /** Connected and able to send clipboard text. */
  canSendText: boolean;
  /** Connected, PC supports files, and no outgoing file is active. */
  canSendFile: boolean;
}

export interface TextSendResult {
  ok: boolean;
  id?: string;
  error?: string;
}

export interface FileSendResult {
  ok: boolean;
  error?: string;
}

export interface FileLike {
  name: string;
  size: number;
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface PigeonClientOptions {
  dialer: import("./channel").Dialer;
  storage: import("./storage").StorageLike;
  /** Initial display name for a brand-new browser identity (for example from the user agent). */
  defaultDeviceName: string;
  now?: () => number;
  createObjectUrl?: (blob: Blob) => string;
  revokeObjectUrl?: (url: string) => void;
  pingIntervalMs?: number;
  pingTimeoutMs?: number;
  reconnectBaseMs?: number;
  reconnectMaxMs?: number;
  clipboardAckTimeoutMs?: number;
  handshakeTimeoutMs?: number;
  sasDecisionTimeoutMs?: number;
  maxRetainedClipboard?: number;
  maxRetainedSent?: number;
  maxRetainedFiles?: number;
  maxRetainedOutgoingFiles?: number;
}

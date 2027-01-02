// PigeonClient: the framework-free controller behind the phone page.
//
// It owns the browser identity, the stored host record, the connection state
// machine (pairing / trusted reconnect / exponential backoff) and all
// retained session data (clipboard items, sent items, received files).
// React only renders `getSnapshot()`; every state change goes through `emit()`.

import {
  ConnectionClosedError,
  Connection,
  ConnectionTimeoutError,
  type Dialer,
} from "./channel";
import { createBlake3, deviceIdFromPublic } from "./blake3";
import {
  base64StandardDecode,
  base64StandardEncode,
  base64UrlDecode,
  base64UrlEncode,
  randomBytes,
  toHex,
  utf8ByteLength,
} from "./bytes";
import { NoiseInitiator } from "./noise";
import {
  FILE_CHUNK_BYTES,
  FILE_TRANSFER_CAPABILITY,
  MAX_FILE_BYTES,
  MAX_TEXT_BYTES,
  PROTOCOL_VERSION,
  createClipboardItem,
  decodeMessage,
  encodeMessage,
  sanitizeFileName,
  uniqueFileName,
  validFileHash,
  validTransferId,
  validateClipboardItem,
  type AckStatus,
  type WireMessage,
} from "./protocol";
import {
  clearStoredHost,
  loadOrCreateIdentity,
  loadStoredHost,
  saveIdentity,
  saveStoredHost,
  sanitizeName,
  type LoadedIdentity,
  type StorageLike,
  type StoredHost,
} from "./storage";
import { parsePairFragment } from "./uri";
import type {
  AppErrorInfo,
  FileLike,
  FileSendResult,
  IncomingFileProgress,
  OutgoingFileEntry,
  PigeonClientOptions,
  PigeonSnapshot,
  ReceivedClipboardEntry,
  ReceivedFileEntry,
  SentClipboardEntry,
  SentStatus,
  TextSendResult,
} from "./types";

const DEFAULT_OPTIONS = {
  pingIntervalMs: 20_000,
  pingTimeoutMs: 70_000,
  reconnectBaseMs: 600,
  reconnectMaxMs: 8_000,
  clipboardAckTimeoutMs: 15_000,
  handshakeTimeoutMs: 20_000,
  sasDecisionTimeoutMs: 130_000,
  fileResponseTimeoutMs: 20_000,
  fileResultTimeoutMs: 120_000,
  maxRetainedClipboard: 100,
  maxRetainedSent: 50,
  maxRetainedFiles: 20,
  maxRetainedOutgoingFiles: 10,
};

export class AdmissionRejectedError extends Error {
  constructor(public reason: string) {
    super(reason);
    this.name = "AdmissionRejectedError";
  }
}

export class PairingFailureError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PairingFailureError";
  }
}

/** The PC's static key differs from the pinned key in the pairing link. */
export class HostKeyMismatchError extends Error {
  constructor() {
    super("host identity key does not match the pairing link");
    this.name = "HostKeyMismatchError";
  }
}

/** The PC no longer trusts this browser; the stored host record is cleared. */
export class TrustRevokedError extends Error {
  constructor(message = "the PC no longer trusts this browser") {
    super(message);
    this.name = "TrustRevokedError";
  }
}

interface AckWaiter {
  resolve(status: AckStatus, reason: string | null): void;
  reject(error: Error): void;
}

interface IncomingState {
  transferId: string;
  name: string;
  size: number;
  blake3: string;
  parts: Uint8Array<ArrayBuffer>[];
  received: number;
  nextIndex: number;
  hasher: ReturnType<typeof createBlake3>;
}

interface OutgoingState {
  entry: OutgoingFileEntry;
  buffer: Uint8Array;
  offset: number;
  /** Set by the reader loop when a file_result/error aborts the pump. */
  abortReason: string | null;
}

interface SasBridge {
  sas: string;
  decide(approved: boolean): void;
}

type SessionEnd = "closed" | "untrusted" | "goodbye";

function friendlyConnectError(error: unknown): string {
  if (error instanceof ConnectionTimeoutError) {
    return "could not reach the PC in time; make sure it is awake and reachable over Wi-Fi, VPN or tunnel";
  }
  if (error instanceof ConnectionClosedError) {
    return "the connection to the PC was closed";
  }
  if (error instanceof Error && error.message) return error.message;
  return "could not connect to the PC";
}

export class PigeonClient {
  private readonly opts: typeof DEFAULT_OPTIONS;
  private readonly dialer: Dialer;
  private readonly storage: StorageLike;
  private readonly now: () => number;
  private readonly createObjectUrl: (blob: Blob) => string;
  private readonly revokeObjectUrl: (url: string) => void;

  private listeners = new Set<() => void>();
  private snapshot: PigeonSnapshot;
  private identity: LoadedIdentity;
  private storedHost: StoredHost | null;
  private conn: Connection | null = null;
  /** Increments on every intentional stop; async loops bail when it changes. */
  private runToken = 0;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private tickTimer: ReturnType<typeof setInterval> | null = null;
  private retryAt = 0;

  private phaseInternal: PigeonSnapshot["phase"] = "boot";
  private deviceNameDraft = "";
  private pairingSas: string | null = null;
  private pairingApproved: boolean | null = null;
  private pairingNotice: string | null = null;
  private errorInfo: AppErrorInfo | null = null;
  private pingMsValue: number | null = null;
  private supportsFiles = false;
  private connectedHost: StoredHost | null = null;
  private retainedHostId: string | null = null;
  private clipboardInternal: ReceivedClipboardEntry[] = [];
  private sentInternal: SentClipboardEntry[] = [];
  private filesInternal: ReceivedFileEntry[] = [];
  private outgoingFilesInternal: OutgoingFileEntry[] = [];
  private incoming: IncomingState | null = null;
  private outgoing: OutgoingState | null = null;
  /** Set synchronously while a sendFile call is in flight. */
  private sendFileDialog = false;
  private ackWaiters = new Map<string, AckWaiter>();
  private sasBridge: SasBridge | null = null;
  private pingNonce = 0;
  private pendingPing: { nonce: number; sentAt: number } | null = null;
  private lastReadAt = 0;

  constructor(options: PigeonClientOptions) {
    this.opts = { ...DEFAULT_OPTIONS, ...options };
    this.dialer = options.dialer;
    this.storage = options.storage;
    this.now = options.now ?? (() => Date.now());
    this.createObjectUrl = options.createObjectUrl ?? ((blob) => URL.createObjectURL(blob));
    this.revokeObjectUrl = options.revokeObjectUrl ?? ((url) => URL.revokeObjectURL(url));
    this.identity = loadOrCreateIdentity(this.storage, options.defaultDeviceName);
    this.storedHost = loadStoredHost(this.storage);
    this.deviceNameDraft = this.identity.identity.name;
    this.snapshot = this.buildSnapshot();
  }

  // -- external store plumbing ------------------------------------------------

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  getSnapshot = (): PigeonSnapshot => this.snapshot;

  private buildSnapshot(): PigeonSnapshot {
    const phase = this.phaseInternal;
    const now = this.now();
    return {
      phase,
      deviceName: this.identity.identity.name,
      deviceNameDraft: this.deviceNameDraft,
      deviceId: this.identity.deviceId,
      host: this.storedHost
        ? {
            hostId: this.storedHost.hostId,
            name: this.storedHost.name,
            platform: this.storedHost.platform,
            publicKey: this.storedHost.publicKey,
            address: this.storedHost.address,
          }
        : null,
      pendingPairing: this.pendingPairingValue,
      pairingSas: this.pairingSas,
      pairingApproved: this.pairingApproved,
      pairingNotice: this.pairingNotice,
      error: this.errorInfo,
      connected: phase === "connected",
      pingMs: this.pingMsValue,
      retryInMs: phase === "reconnecting" ? Math.max(0, this.retryAt - now) : null,
      retryAttempt: phase === "reconnecting" ? this.retryAttemptValue : 0,
      supportsFiles: this.supportsFiles,
      clipboard: this.clipboardInternal,
      sent: this.sentInternal,
      files: this.filesInternal,
      outgoingFiles: this.outgoingFilesInternal,
      incomingFile: this.incomingProgress(),
      canSendText: phase === "connected",
      canSendFile:
        phase === "connected" && this.supportsFiles && this.outgoing === null && !this.incoming,
    };
  }

  private retryAttemptValue = 0;

  private incomingProgress(): IncomingFileProgress | null {
    if (!this.incoming) return null;
    return {
      transferId: this.incoming.transferId,
      name: this.incoming.name,
      receivedBytes: this.incoming.received,
      size: this.incoming.size,
    };
  }

  private emit(): void {
    this.snapshot = this.buildSnapshot();
    for (const listener of this.listeners) listener();
  }

  private setPhase(phase: PigeonSnapshot["phase"]): void {
    this.phaseInternal = phase;
    this.emit();
  }

  // -- boot --------------------------------------------------------------------

  /** Start from a `#pair=` fragment (or none for trusted reconnect/welcome). */
  init(fragment: string | null): void {
    if (this.phaseInternal !== "boot") return;
    const trimmed = fragment === null ? "" : fragment.trim();
    if (trimmed !== "" && trimmed !== "#") {
      try {
        const uri = parsePairFragment(trimmed);
        this.pendingPairingValue = {
          name: uri.name,
          platform: "unknown",
          hostId: deviceIdFromPublic(base64UrlDecode(uri.publicKey)),
          publicKey: uri.publicKey,
          address: uri.host,
          token: uri.token,
        };
        this.setPhase("confirm");
        return;
      } catch (error) {
        const detail = error instanceof Error ? error.message : "invalid pairing code";
        this.errorInfo = {
          kind: "pairing-link",
          title: "Pairing link is not valid",
          message: detail,
          canRetryPairing: false,
        };
        this.setPhase("error");
        return;
      }
    }
    if (this.storedHost) {
      void this.beginTrustedConnect();
    } else {
      this.setPhase("welcome");
    }
  }

  private pendingPairingValue: PigeonSnapshot["pendingPairing"] = null;

  // -- user actions -------------------------------------------------------------

  /** Confirm screen: start pairing with the host from the scanned link. */
  startPairing(): void {
    const pending = this.pendingPairingValue;
    if (this.phaseInternal !== "confirm" || !pending) return;
    this.pairingNotice = null;
    this.setPhase("connecting");
    void this.runPairing(pending);
  }

  /** SAS screen: the user compared the 6-digit code. */
  respondPairing(approved: boolean): void {
    if (this.phaseInternal !== "pairing" || !this.sasBridge) return;
    this.pairingApproved = approved;
    this.emit();
    this.sasBridge.decide(approved);
  }

  /** Abandon the current attempt and go back to the welcome screen. */
  cancelToWelcome(): void {
    this.abortRun();
    this.forgetPendingPairing();
    this.errorInfo = null;
    this.pairingSas = null;
    this.pairingApproved = null;
    this.pairingNotice = null;
    this.setPhase("welcome");
  }

  /** Error screen / reconnecting: try again now. */
  retry(): void {
    if (this.phaseInternal === "reconnecting") {
      this.abortRun();
      if (this.storedHost) void this.beginTrustedConnect();
      else this.setPhase("welcome");
      return;
    }
    if (this.phaseInternal !== "error") return;
    const pending = this.pendingPairingValue;
    if (pending) {
      this.errorInfo = null;
      this.pairingNotice = null;
      this.setPhase("connecting");
      void this.runPairing(pending);
      return;
    }
    if (this.storedHost) {
      this.errorInfo = null;
      this.setPhase("connecting");
      void this.beginTrustedConnect();
      return;
    }
    this.setPhase("welcome");
  }

  retryNow(): void {
    this.retry();
  }

  /** Remove the saved host and everything retained for it. */
  forgetHost(): void {
    this.abortRun();
    this.forgetPendingPairing();
    clearStoredHost(this.storage);
    this.storedHost = null;
    this.connectedHost = null;
    this.clearRetained();
    this.errorInfo = null;
    this.pairingSas = null;
    this.pairingApproved = null;
    this.pairingNotice = null;
    this.setPhase("welcome");
  }

  setDeviceName(name: string): void {
    const cleaned = sanitizeName(name, "Browser");
    if (cleaned === this.identity.identity.name && cleaned === this.deviceNameDraft) return;
    this.identity.identity.name = cleaned;
    this.deviceNameDraft = name;
    saveIdentity(this.storage, this.identity.identity);
    this.emit();
  }

  stop(): void {
    this.abortRun();
  }

  // -- internal plumbing ---------------------------------------------------------

  private abortRun(): void {
    this.runToken += 1;
    if (this.retryTimer !== null) {
      clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
    if (this.tickTimer !== null) {
      clearInterval(this.tickTimer);
      this.tickTimer = null;
    }
    this.sasBridge = null;
    this.pendingPing = null;
    this.pingMsValue = null;
    this.failPendingSends();
    this.incoming = null;
    this.abortOutgoing("connection closed");
    if (this.conn) {
      this.conn.close("cancelled");
      this.conn = null;
    }
  }

  private forgetPendingPairing(): void {
    this.pendingPairingValue = null;
  }

  private clearRetained(): void {
    for (const entry of this.filesInternal) this.revokeObjectUrl(entry.url);
    this.clipboardInternal = [];
    this.sentInternal = [];
    this.filesInternal = [];
    this.outgoingFilesInternal = [];
    this.retainedHostId = null;
    this.emit();
  }

  /** Drop retained data when the connected host changes. */
  private syncRetainedHost(hostId: string): void {
    if (this.retainedHostId === hostId) return;
    this.clearRetained();
    this.retainedHostId = hostId;
  }

  private failPendingSends(): void {
    for (const entry of this.sentInternal) {
      if (entry.status === "pending") {
        entry.status = "failed";
        entry.reason = "connection lost";
      }
    }
    for (const waiter of this.ackWaiters.values()) waiter.reject(new Error("connection lost"));
    this.ackWaiters.clear();
  }

  private abortOutgoing(reason: string): void {
    const state = this.outgoing;
    this.outgoing = null;
    const responseDeferred = this.outgoingResponseDeferred;
    this.outgoingResponseDeferred = null;
    const resultDeferred = this.outgoingResultDeferred;
    this.outgoingResultDeferred = null;
    if (state) {
      state.entry.phase = "failed";
      state.entry.error = reason;
      this.emit();
    }
    responseDeferred?.reject(new Error(reason));
    resultDeferred?.reject(new Error(reason));
  }

  private async readWire(timeoutMs: number): Promise<WireMessage> {
    if (!this.conn) throw new ConnectionClosedError();
    return decodeMessage(await this.conn.recvEncrypted(timeoutMs));
  }

  private async sendWire(message: WireMessage): Promise<void> {
    if (!this.conn) throw new ConnectionClosedError();
    await this.conn.sendEncrypted(encodeMessage(message));
  }

  /** Full Noise XX initiator handshake, returning the authenticated session. */
  private async handshake(expectedRemote: Uint8Array): Promise<Connection> {
    const channel = await this.dialer.dial();
    const connection = new Connection(channel);
    this.conn = connection;
    const noise = new NoiseInitiator(this.identity.privateKey);
    await connection.writePlainFrame(noise.writeMessage1());
    const message2 = await connection.readFrame(4096, this.opts.handshakeTimeoutMs);
    const remoteStatic = noise.readMessage2(message2);
    for (let i = 0; i < 32; i++) {
      if (remoteStatic[i] !== expectedRemote[i]) {
        connection.close("host key mismatch");
        throw new HostKeyMismatchError();
      }
    }
    const finished = noise.writeMessage3();
    await connection.writePlainFrame(finished.message);
    connection.enableTransport(finished.transport);
    this.lastSas = finished.sas;
    return connection;
  }

  private helloMessage(pairingToken: string | null): WireMessage {
    return {
      type: "hello",
      protocol: PROTOCOL_VERSION,
      device_id: this.identity.deviceId,
      device_name: this.identity.identity.name,
      platform: "web",
      pairing_token: pairingToken,
      capabilities: [FILE_TRANSFER_CAPABILITY],
    };
  }

  // -- pairing -------------------------------------------------------------------

  private async runPairing(pending: NonNullable<PigeonSnapshot["pendingPairing"]>): Promise<void> {
    const token = ++this.runToken;
    try {
      const remoteStatic = base64UrlDecode(pending.publicKey);
      await this.handshake(remoteStatic);
      if (token !== this.runToken) return;
      await this.sendWire(this.helloMessage(pending.token));
      const ack = await this.readWire(this.opts.handshakeTimeoutMs);
      if (ack.type !== "hello_ack") throw new PairingFailureError("unexpected response from the PC");
      if (ack.protocol !== PROTOCOL_VERSION) {
        throw new PairingFailureError("the PC speaks a newer protocol; update the app");
      }
      if (ack.device_id !== pending.hostId) {
        throw new PairingFailureError("the PC's device id changed; scan a fresh QR code");
      }
      if (!ack.accepted) {
        throw new AdmissionRejectedError(ack.reason ?? "the PC refused the connection");
      }
      if (!ack.pairing_required) {
        throw new PairingFailureError("unexpected host state; scan a fresh QR code");
      }
      const approvedBoth = await this.runSasExchange(token);
      if (!approvedBoth) return;
      const host: StoredHost = {
        version: 1,
        hostId: pending.hostId,
        name: sanitizeName(ack.device_name, "PastePigeon host"),
        platform: ack.platform,
        publicKey: base64UrlEncode(remoteStatic),
        address: pending.address,
      };
      saveStoredHost(this.storage, host);
      this.storedHost = host;
      this.forgetPendingPairing();
      this.pairingSas = null;
      this.pairingApproved = null;
      this.enterSession(token, host, ack.capabilities);
    } catch (error) {
      if (token !== this.runToken) return;
      this.conn?.close("pairing failed");
      this.conn = null;
      this.pairingNotice = null;
      this.errorInfo = this.pairingErrorInfo(error);
      this.setPhase("error");
    }
  }

  /**
   * SAS comparison: wait for the user's decision and the PC's decision. Either
   * side declining (or the PC leaving) fails the pairing. Both must approve.
   */
  private async runSasExchange(token: number): Promise<boolean> {
    if (!this.conn) throw new ConnectionClosedError();
    const sas = this.lastSas;
    if (!sas) throw new PairingFailureError("pairing state lost");
    this.pairingSas = sas;
    this.pairingApproved = null;
    this.setPhase("pairing");

    const hostDecision = (async () => {
      const message = await this.readWire(this.opts.sasDecisionTimeoutMs);
      return message.type === "sas_confirm" ? message.approved : false;
    })();

    const userDecision = new Promise<{ kind: "user"; value: boolean }>((resolve) => {
      this.sasBridge = {
        sas,
        decide: (approved) => resolve({ kind: "user", value: approved }),
      };
    });

    const hostOutcome = hostDecision.then(
      (approved) => ({ kind: "host" as const, approved }),
      (error: unknown) => ({ kind: "hostError" as const, error }),
    );

    const first = await Promise.race([userDecision, hostOutcome]);
    if (first.kind === "hostError") {
      this.sasBridge = null;
      throw new PairingFailureError("the PC closed the pairing before you answered");
    }
    if (first.kind === "host" && !first.approved) {
      this.sasBridge = null;
      throw new PairingFailureError("the PC declined the pairing code");
    }
    // Either the user decided first, or the PC approved and we still need the user.
    const userApproved = first.kind === "user" ? first.value : (await userDecision).value;
    if (token !== this.runToken) return false;
    this.sasBridge = null;
    await this.sendWire({ type: "sas_confirm", approved: userApproved });
    let hostApproved: boolean;
    if (first.kind === "host") {
      hostApproved = first.approved;
    } else {
      try {
        hostApproved = await hostDecision;
      } catch {
        throw new PairingFailureError("the PC closed the pairing");
      }
    }
    if (!userApproved || !hostApproved) {
      throw new PairingFailureError(
        userApproved && !hostApproved ? "the PC declined the pairing code" : "pairing_not_confirmed",
      );
    }
    return true;
  }

  private lastSas: string | null = null;

  private pairingErrorInfo(error: unknown): AppErrorInfo {
    if (error instanceof HostKeyMismatchError) {
      return {
        kind: "key-mismatch",
        title: "This is not the PC from the QR code",
        message:
          "The PC's identity key does not match the pairing link. Do not retry over this network; someone may be impersonating your PC.",
        canRetryPairing: false,
      };
    }
    if (error instanceof AdmissionRejectedError) {
      const reason = error.reason;
      if (reason === "pairing_invalid_or_expired") {
        return {
          kind: "rejected",
          title: "Pairing code expired",
          message: "Open a fresh pairing window on the PC and scan the new QR code.",
          canRetryPairing: true,
        };
      }
      if (reason === "pairing_not_open") {
        return {
          kind: "rejected",
          title: "Pairing is not open",
          message: "The PC is not accepting new devices right now. Open pairing on the PC first.",
          canRetryPairing: true,
        };
      }
      if (reason === "not_trusted") {
        return {
          kind: "rejected",
          title: "The PC does not trust this browser",
          message: "Pair again with a fresh QR code from the PC.",
          canRetryPairing: true,
        };
      }
      return {
        kind: "rejected",
        title: "The PC refused the connection",
        message: reason,
        canRetryPairing: true,
      };
    }
    if (error instanceof PairingFailureError) {
      if (error.message === "pairing_not_confirmed") {
        return {
          kind: "not-confirmed",
          title: "Pairing was not confirmed",
          message: "The codes did not match or one side declined. Try again with a fresh QR code.",
          canRetryPairing: true,
        };
      }
      return {
        kind: "pairing",
        title: "Pairing failed",
        message: error.message,
        canRetryPairing: true,
      };
    }
    if (error instanceof TrustRevokedError) {
      return {
        kind: "untrusted",
        title: "The PC removed this browser",
        message:
          "This browser is no longer trusted on the PC. Pair again with a fresh QR code from the PC.",
        canRetryPairing: false,
      };
    }
    return {
      kind: "connect",
      title: "Could not pair",
      message: friendlyConnectError(error),
      canRetryPairing: true,
    };
  }

  // -- trusted reconnect -----------------------------------------------------------

  private beginTrustedConnect(): void {
    const host = this.storedHost;
    if (!host) {
      this.setPhase("welcome");
      return;
    }
    this.retryAttemptValue = 0;
    this.errorInfo = null;
    this.setPhase("connecting");
    void this.runTrusted(this.runToken + 1, host);
  }

  private async runTrusted(token: number, host: StoredHost): Promise<void> {
    this.runToken = token;
    try {
      const remoteStatic = base64UrlDecode(host.publicKey);
      await this.handshake(remoteStatic);
      if (token !== this.runToken) return;
      await this.sendWire(this.helloMessage(null));
      const ack = await this.readWire(this.opts.handshakeTimeoutMs);
      if (ack.type !== "hello_ack") throw new PairingFailureError("unexpected response from the PC");
      if (ack.protocol !== PROTOCOL_VERSION) {
        throw new PairingFailureError("the PC speaks a newer protocol; update the app");
      }
      if (!ack.accepted || !ack.trusted || ack.pairing_required) {
        const reason = ack.reason ?? "trusted_reconnect_rejected";
        if (reason === "not_trusted") throw new TrustRevokedError();
        throw new PairingFailureError(reason);
      }
      if (ack.device_id !== host.hostId) {
        throw new PairingFailureError("the PC's device id changed; pair again with a fresh QR code");
      }
      const refreshed: StoredHost = {
        ...host,
        name: sanitizeName(ack.device_name, host.name),
        platform: ack.platform,
      };
      this.storedHost = refreshed;
      saveStoredHost(this.storage, refreshed);
      this.enterSession(token, refreshed, ack.capabilities);
    } catch (error) {
      if (token !== this.runToken) return;
      this.conn?.close("reconnect failed");
      this.conn = null;
      if (error instanceof HostKeyMismatchError) {
        // Should never happen for a stored key; treat as trust revoked.
        this.revokeTrust();
        this.errorInfo = this.pairingErrorInfo(new TrustRevokedError());
        this.setPhase("error");
        return;
      }
      if (error instanceof TrustRevokedError) {
        this.revokeTrust();
        this.errorInfo = this.pairingErrorInfo(error);
        this.setPhase("error");
        return;
      }
      this.scheduleReconnect(token);
    }
  }

  private revokeTrust(): void {
    clearStoredHost(this.storage);
    this.storedHost = null;
    this.connectedHost = null;
    this.clearRetained();
  }

  private scheduleReconnect(token: number): void {
    if (!this.storedHost || token !== this.runToken) {
      this.setPhase(this.storedHost ? "reconnecting" : "welcome");
      return;
    }
    const attempt = Math.min(this.retryAttemptValue, 8);
    const delay = Math.min(
      this.opts.reconnectBaseMs * 2 ** attempt,
      this.opts.reconnectMaxMs,
    );
    this.retryAttemptValue += 1;
    this.retryAt = this.now() + delay;
    this.phaseInternal = "reconnecting";
    this.emit();
    if (this.tickTimer === null) {
      this.tickTimer = setInterval(() => {
        if (this.phaseInternal === "reconnecting") this.emit();
      }, 500);
    }
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      if (token !== this.runToken) return;
      if (this.tickTimer !== null) {
        clearInterval(this.tickTimer);
        this.tickTimer = null;
      }
      void this.runTrusted(token + 1, this.storedHost!);
    }, delay);
  }

  // -- connected session -----------------------------------------------------------

  private enterSession(token: number, host: StoredHost, capabilities: string[]): void {
    if (token !== this.runToken || !this.conn) {
      this.conn?.close("aborted");
      this.conn = null;
      return;
    }
    this.connectedHost = host;
    this.supportsFiles = capabilities.includes(FILE_TRANSFER_CAPABILITY);
    this.syncRetainedHost(host.hostId);
    this.retryAttemptValue = 0;
    this.pingMsValue = null;
    this.lastSas = null;
    this.lastReadAt = this.now();
    this.setPhase("connected");
    void this.runSessionLoop(token);
  }

  private async runSessionLoop(token: number): Promise<void> {
    const conn = this.conn;
    if (!conn) return;
    let end: SessionEnd = "closed";
    while (token === this.runToken && !conn.isClosed) {
      let message: WireMessage;
      try {
        message = await this.readWire(this.opts.pingIntervalMs);
      } catch (error) {
        if (error instanceof ConnectionTimeoutError) {
          if (this.now() - this.lastReadAt > this.opts.pingTimeoutMs) break;
          this.maybeSendPing();
          continue;
        }
        break;
      }
      this.lastReadAt = this.now();
      const result = await this.handleSessionMessage(message);
      if (result !== "continue") {
        end = result;
        break;
      }
    }
    if (token !== this.runToken) return;
    this.sessionEnded(token, end);
  }

  private maybeSendPing(): void {
    if (this.pendingPing || !this.conn) return;
    this.pingNonce += 1;
    this.pendingPing = { nonce: this.pingNonce, sentAt: this.now() };
    void this.sendWire({ type: "ping", nonce: this.pingNonce }).catch(() => undefined);
  }

  private async handleSessionMessage(message: WireMessage): Promise<"continue" | SessionEnd> {
    switch (message.type) {
      case "clipboard_update":
        await this.handleClipboardUpdate(message.item);
        return "continue";
      case "clipboard_ack": {
        const waiter = this.ackWaiters.get(message.item_id);
        if (waiter) {
          this.ackWaiters.delete(message.item_id);
          waiter.resolve(message.status, message.reason);
        }
        return "continue";
      }
      case "file_offer":
        await this.handleFileOffer(message.transfer_id, message.name, message.size, message.blake3);
        return "continue";
      case "file_chunk":
        await this.handleFileChunk(message.transfer_id, message.index, message.data);
        return "continue";
      case "file_complete":
        await this.handleFileComplete(message.transfer_id);
        return "continue";
      case "file_response":
      case "file_result":
        this.dispatchOutgoingControl(message);
        return "continue";
      case "ping":
        await this.sendWire({ type: "pong", nonce: message.nonce });
        return "continue";
      case "pong":
        if (this.pendingPing && this.pendingPing.nonce === message.nonce) {
          this.pingMsValue = this.now() - this.pendingPing.sentAt;
          this.pendingPing = null;
          this.emit();
        }
        return "continue";
      case "goodbye":
        if (message.reason === "device is no longer trusted") return "untrusted";
        return "goodbye";
      default:
        // hello/hello_ack/sas_confirm are admission-only; ignore if replayed.
        return "continue";
    }
  }

  private sessionEnded(token: number, end: SessionEnd): void {
    this.conn?.close("session ended");
    this.conn = null;
    this.pendingPing = null;
    this.pingMsValue = null;
    this.supportsFiles = false;
    this.failPendingSends();
    this.incoming = null;
    this.abortOutgoing("connection lost");
    if (end === "untrusted") {
      this.revokeTrust();
      this.errorInfo = {
        kind: "untrusted",
        title: "The PC removed this browser",
        message:
          "This browser is no longer trusted on the PC. Pair again with a fresh QR code from the PC.",
        canRetryPairing: false,
      };
      this.setPhase("error");
      return;
    }
    if (this.storedHost) {
      this.scheduleReconnect(token);
    } else {
      this.setPhase("welcome");
    }
  }

  // -- receiving clipboard ----------------------------------------------------------

  private isDuplicateItem(id: string, contentHash: string): boolean {
    return this.clipboardInternal.some(
      (entry) => entry.item.id === id || entry.item.content_hash === contentHash,
    );
  }

  private async handleClipboardUpdate(value: unknown): Promise<void> {
    const rawId =
      typeof value === "object" && value !== null && typeof (value as { id?: unknown }).id === "string"
        ? (value as { id: string }).id
        : "";
    const result = validateClipboardItem(value);
    if (!result.ok) {
      await this.sendWire({
        type: "clipboard_ack",
        item_id: rawId,
        status: "rejected",
        reason: result.reason,
      });
      return;
    }
    const item = result.item;
    const hostId = this.connectedHost?.hostId ?? "";
    let status: AckStatus;
    let reason: string | null = null;
    if (item.origin_device_id !== hostId) {
      status = "rejected";
      reason = "origin device does not match authenticated peer";
    } else if (item.origin_device_id === this.identity.deviceId) {
      status = "rejected";
      reason = "refusing to accept our own item from a peer";
    } else if (this.isDuplicateItem(item.id, item.content_hash)) {
      status = "duplicate";
    } else {
      status = "stored";
      const entry: ReceivedClipboardEntry = { item, receivedAt: this.now() };
      this.clipboardInternal.unshift(entry);
      if (this.clipboardInternal.length > this.opts.maxRetainedClipboard) {
        this.clipboardInternal.pop();
      }
      this.emit();
    }
    await this.sendWire({ type: "clipboard_ack", item_id: item.id, status, reason });
  }

  // -- sending clipboard -----------------------------------------------------------

  async sendText(text: string): Promise<TextSendResult> {
    if (this.phaseInternal !== "connected" || !this.conn) {
      return { ok: false, error: "not connected to the PC" };
    }
    if (text.length === 0) return { ok: false, error: "clipboard text is empty" };
    const byteLength = utf8ByteLength(text);
    if (byteLength > MAX_TEXT_BYTES) {
      return { ok: false, error: `clipboard text is ${byteLength} bytes, limit is ${MAX_TEXT_BYTES}` };
    }
    const item = createClipboardItem(
      this.identity.deviceId,
      this.identity.identity.name,
      text,
      this.now(),
    );
    const encoded = encodeMessage({ type: "clipboard_update", item });
    if (encoded.length > 65535 - 16) {
      return { ok: false, error: "text is too large to send" };
    }
    const entry: SentClipboardEntry = {
      item,
      status: "pending",
      reason: null,
      sentAt: this.now(),
    };
    this.sentInternal.unshift(entry);
    if (this.sentInternal.length > this.opts.maxRetainedSent) this.sentInternal.pop();
    const waiter = new Promise<{ status: AckStatus; reason: string | null }>((resolve, reject) => {
      this.ackWaiters.set(item.id, {
        resolve: (status, reason) => resolve({ status, reason }),
        reject,
      });
    });
    this.emit();
    try {
      await this.sendWire({ type: "clipboard_update", item });
      const ack = await withTimeout(waiter, this.opts.clipboardAckTimeoutMs, "no response from the PC");
      entry.status = sentStatusFromAck(ack.status);
      entry.reason = ack.reason;
      this.emit();
      if (ack.status === "stored" || ack.status === "duplicate") {
        return { ok: true, id: item.id };
      }
      return { ok: false, id: item.id, error: ack.reason ?? "the PC rejected the text" };
    } catch (error) {
      this.ackWaiters.delete(item.id);
      if (entry.status === "pending") {
        entry.status = "failed";
        entry.reason = error instanceof Error ? error.message : "sending failed";
      }
      this.emit();
      return { ok: false, id: item.id, error: entry.reason ?? "sending failed" };
    }
  }

  // -- receiving files ----------------------------------------------------------------

  private async rejectIncoming(transferId: string, reason: string): Promise<void> {
    this.incoming = null;
    this.emit();
    await this.sendWire({
      type: "file_result",
      transfer_id: transferId,
      ok: false,
      saved_name: null,
      reason,
    });
  }

  private async handleFileOffer(
    transferId: string,
    name: string,
    size: number,
    blake3: string,
  ): Promise<void> {
    if (!validTransferId(transferId)) {
      await this.sendWire({
        type: "file_response",
        transfer_id: transferId,
        accepted: false,
        reason: "invalid transfer id",
      });
      return;
    }
    if (this.incoming) {
      await this.sendWire({
        type: "file_response",
        transfer_id: transferId,
        accepted: false,
        reason: "another file transfer is already in progress",
      });
      return;
    }
    if (!validFileHash(blake3)) {
      await this.sendWire({
        type: "file_response",
        transfer_id: transferId,
        accepted: false,
        reason: "invalid file hash",
      });
      return;
    }
    if (!Number.isSafeInteger(size) || size < 0 || size > MAX_FILE_BYTES) {
      await this.sendWire({
        type: "file_response",
        transfer_id: transferId,
        accepted: false,
        reason: "file is larger than the receiver allows",
      });
      return;
    }
    this.incoming = {
      transferId,
      name: sanitizeFileName(name),
      size,
      blake3,
      parts: [],
      received: 0,
      nextIndex: 0,
      hasher: createBlake3(),
    };
    this.emit();
    await this.sendWire({
      type: "file_response",
      transfer_id: transferId,
      accepted: true,
      reason: null,
    });
  }

  private async handleFileChunk(transferId: string, index: number, data: string): Promise<void> {
    const incoming = this.incoming;
    if (!incoming) return this.rejectIncoming(transferId, "no active transfer");
    if (incoming.transferId !== transferId) {
      return this.rejectIncoming(transferId, "unknown transfer id");
    }
    if (index !== incoming.nextIndex) {
      return this.rejectIncoming(transferId, "unexpected chunk index");
    }
    let bytes: Uint8Array<ArrayBuffer>;
    try {
      bytes = base64StandardDecode(data);
    } catch {
      return this.rejectIncoming(transferId, "invalid chunk encoding");
    }
    if (bytes.length === 0 || bytes.length > FILE_CHUNK_BYTES) {
      return this.rejectIncoming(transferId, "invalid chunk size");
    }
    if (incoming.received + bytes.length > incoming.size) {
      return this.rejectIncoming(transferId, "transfer exceeds offered size");
    }
    incoming.parts.push(bytes);
    incoming.hasher.update(bytes);
    incoming.received += bytes.length;
    incoming.nextIndex += 1;
    this.emit();
  }

  private async handleFileComplete(transferId: string): Promise<void> {
    const incoming = this.incoming;
    if (!incoming || incoming.transferId !== transferId) {
      return this.rejectIncoming(transferId, "no active transfer");
    }
    if (incoming.received !== incoming.size) {
      return this.rejectIncoming(transferId, "incomplete file: size does not match the offer");
    }
    const digest = toHex(incoming.hasher.digest());
    if (digest !== incoming.blake3) {
      return this.rejectIncoming(transferId, "integrity check failed");
    }
    const blob = new Blob(incoming.parts, { type: "application/octet-stream" });
    const url = this.createObjectUrl(blob);
    const name = uniqueFileName(incoming.name, (candidate) =>
      this.filesInternal.some((entry) => entry.name === candidate),
    );
    const entry: ReceivedFileEntry = {
      transferId,
      name,
      size: incoming.size,
      blake3: incoming.blake3,
      url,
      receivedAt: this.now(),
    };
    this.incoming = null;
    this.filesInternal.unshift(entry);
    if (this.filesInternal.length > this.opts.maxRetainedFiles) {
      const evicted = this.filesInternal.pop();
      if (evicted) this.revokeObjectUrl(evicted.url);
    }
    this.emit();
    await this.sendWire({
      type: "file_result",
      transfer_id: transferId,
      ok: true,
      saved_name: name,
      reason: null,
    });
  }

  // -- sending files --------------------------------------------------------------------

  private deferred<T>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: Error) => void } {
    let resolve!: (v: T) => void;
    let reject!: (e: Error) => void;
    const promise = new Promise<T>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }

  private outgoingResponseDeferred: { promise: Promise<{ accepted: boolean; reason: string | null }>; resolve: (v: { accepted: boolean; reason: string | null }) => void; reject: (e: Error) => void } | null = null;
  private outgoingResultDeferred: { promise: Promise<{ ok: boolean; savedName: string | null; reason: string | null }>; resolve: (v: { ok: boolean; savedName: string | null; reason: string | null }) => void; reject: (e: Error) => void } | null = null;

  private dispatchOutgoingControl(message: WireMessage): void {
    const state = this.outgoing;
    if (!state) return;
    const transferId = state.entry.transferId;
    if (message.type === "file_response" && message.transfer_id === transferId) {
      const deferred = this.outgoingResponseDeferred;
      this.outgoingResponseDeferred = null;
      deferred?.resolve({ accepted: message.accepted, reason: message.reason });
      return;
    }
    if (message.type === "file_result" && message.transfer_id === transferId) {
      if (!message.ok) {
        state.abortReason = message.reason ?? "the PC reported an error";
      }
      const deferred = this.outgoingResultDeferred;
      this.outgoingResultDeferred = null;
      deferred?.resolve({
        ok: message.ok,
        savedName: message.saved_name,
        reason: message.reason,
      });
    }
  }

  async sendFile(file: FileLike): Promise<FileSendResult> {
    if (this.phaseInternal !== "connected" || !this.conn) {
      return { ok: false, error: "not connected to the PC" };
    }
    if (!this.supportsFiles) {
      return { ok: false, error: "the PC does not support file transfer" };
    }
    if (this.sendFileDialog || this.outgoing) {
      return { ok: false, error: "a file transfer is already in progress" };
    }
    this.sendFileDialog = true;
    try {
      return await this.sendFileLocked(file);
    } finally {
      this.sendFileDialog = false;
    }
  }

  private async sendFileLocked(file: FileLike): Promise<FileSendResult> {
    if (typeof file.size !== "number" || !Number.isSafeInteger(file.size) || file.size < 0) {
      return { ok: false, error: "could not read the file" };
    }
    if (file.size > MAX_FILE_BYTES) {
      return { ok: false, error: "files can be at most 50 MiB" };
    }
    let buffer: Uint8Array;
    try {
      buffer = new Uint8Array(await file.arrayBuffer());
    } catch {
      return { ok: false, error: "could not read the file" };
    }
    if (buffer.length !== file.size) {
      return { ok: false, error: "could not read the file" };
    }
    const hasher = createBlake3();
    hasher.update(buffer);
    const transferId = toHex(randomBytes(16));
    const entry: OutgoingFileEntry = {
      transferId,
      name: sanitizeFileName(file.name),
      size: file.size,
      sentBytes: 0,
      phase: "offering",
      savedName: null,
      error: null,
    };
    this.outgoingFilesInternal.unshift(entry);
    if (this.outgoingFilesInternal.length > this.opts.maxRetainedOutgoingFiles) {
      this.outgoingFilesInternal.pop();
    }
    const state: OutgoingState = { entry, buffer, offset: 0, abortReason: null };
    this.outgoing = state;
    this.emit();
    const finish = (phase: OutgoingFileEntry["phase"], error?: string): FileSendResult => {
      entry.phase = phase;
      if (error) entry.error = error;
      this.outgoing = null;
      this.outgoingResponseDeferred = null;
      this.outgoingResultDeferred = null;
      this.emit();
      return phase === "done" ? { ok: true } : { ok: false, error: entry.error ?? "sending failed" };
    };
    try {
      const responseDeferred = this.deferred<{ accepted: boolean; reason: string | null }>();
      this.outgoingResponseDeferred = responseDeferred;
      await this.sendWire({
        type: "file_offer",
        transfer_id: transferId,
        name: entry.name,
        size: file.size,
        blake3: toHex(hasher.digest()),
      });
      const response = await withTimeout(
        responseDeferred.promise,
        this.opts.fileResponseTimeoutMs,
        "no response from the PC",
      );
      if (!response.accepted) {
        return finish("failed", response.reason ?? "the PC declined the file");
      }
      entry.phase = "transferring";
      this.emit();
      let index = 0;
      while (state.offset < buffer.length) {
        if (state.abortReason) return finish("failed", state.abortReason);
        if (this.phaseInternal !== "connected") throw new ConnectionClosedError();
        const end = Math.min(state.offset + FILE_CHUNK_BYTES, buffer.length);
        const chunk = buffer.subarray(state.offset, end);
        await this.sendWire({
          type: "file_chunk",
          transfer_id: transferId,
          index,
          data: base64StandardEncode(chunk),
        });
        state.offset = end;
        entry.sentBytes = end;
        index += 1;
        this.emit();
      }
      if (state.abortReason) return finish("failed", state.abortReason);
      entry.phase = "verifying";
      this.emit();
      const resultDeferred = this.deferred<{
        ok: boolean;
        savedName: string | null;
        reason: string | null;
      }>();
      this.outgoingResultDeferred = resultDeferred;
      await this.sendWire({ type: "file_complete", transfer_id: transferId });
      const result = await withTimeout(
        resultDeferred.promise,
        this.opts.fileResultTimeoutMs,
        "no response from the PC",
      );
      if (!result.ok) {
        return finish("failed", result.reason ?? "the PC reported an error");
      }
      entry.savedName = result.savedName;
      return finish("done");
    } catch (error) {
      const message = error instanceof Error ? error.message : "sending failed";
      return finish("failed", message);
    }
  }
}

function sentStatusFromAck(status: AckStatus): SentStatus {
  switch (status) {
    case "stored":
      return "stored";
    case "duplicate":
      return "duplicate";
    case "blocked_sensitive":
      return "blocked";
    default:
      return "rejected";
  }
}

function withTimeout<T>(promise: Promise<T>, ms: number, message: string): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(message)), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error: Error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

// Transport abstraction, length-prefixed framing and the encrypted protocol
// connection. The browser uses a WebSocket to the PC's LAN server; the Node
// interop tests plug a raw TCP socket into the same `Channel` interface.

import { NoiseError, NoiseTransport, MAX_NOISE_MESSAGE_BYTES } from "./noise";
import { MAX_FRAME_BYTES, ProtocolError } from "./protocol";

export class ConnectionClosedError extends Error {
  constructor(message = "connection closed") {
    super(message);
    this.name = "ConnectionClosedError";
  }
}

export class ConnectionTimeoutError extends Error {
  constructor(message = "connection timed out") {
    super(message);
    this.name = "ConnectionTimeoutError";
  }
}

export class ConnectionProtocolError extends ProtocolError {
  constructor(message: string) {
    super(message);
    this.name = "ConnectionProtocolError";
  }
}

/** A bidirectional byte pipe to the PC (WebSocket in the browser). */
export interface Channel {
  /** Queue bytes for delivery. Throws if the channel is not open. */
  write(data: Uint8Array): void;
  /** Close the channel (idempotent). */
  close(): void;
  /** Bytes accepted locally but not yet handed to the network. */
  bufferedAmount(): number;
  onData: ((data: Uint8Array) => void) | null;
  onClose: ((error?: Error) => void) | null;
}

export interface Dialer {
  dial(): Promise<Channel>;
}

/** Browser WebSocket channel (binary frames only). */
export class WebSocketChannel implements Channel {
  onData: ((data: Uint8Array) => void) | null = null;
  onClose: ((error?: Error) => void) | null = null;
  private closed = false;

  private constructor(private readonly ws: WebSocket) {
    ws.binaryType = "arraybuffer";
    ws.onmessage = (event: MessageEvent) => {
      if (typeof event.data === "string") {
        this.finish(new ConnectionProtocolError("unexpected text frame from server"));
        return;
      }
      const data =
        event.data instanceof ArrayBuffer
          ? new Uint8Array(event.data)
          : new Uint8Array((event.data as ArrayBufferView).buffer.slice(0));
      this.onData?.(data);
    };
    ws.onclose = () => {
      this.finish(undefined);
    };
    ws.onerror = () => {
      // A close event always follows; nothing extra to do here.
    };
  }

  static connect(url: string, timeoutMs = 10_000): Promise<WebSocketChannel> {
    return new Promise((resolve, reject) => {
      let ws: WebSocket;
      try {
        ws = new WebSocket(url);
      } catch (error) {
        reject(error instanceof Error ? error : new Error("could not open the connection"));
        return;
      }
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        try {
          ws.close();
        } catch {
          // ignore
        }
        reject(new ConnectionTimeoutError("timed out connecting to the PC"));
      }, timeoutMs);
      ws.onopen = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        resolve(new WebSocketChannel(ws));
      };
      ws.onerror = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(new Error("could not connect to the PC"));
      };
      ws.onclose = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(new Error("connection closed before it opened"));
      };
    });
  }

  private finish(error?: Error): void {
    if (this.closed) return;
    this.closed = true;
    this.onData = null;
    const callback = this.onClose;
    this.onClose = null;
    callback?.(error);
  }

  write(data: Uint8Array): void {
    if (this.closed || this.ws.readyState !== WebSocket.OPEN) {
      throw new ConnectionClosedError("connection is not open");
    }
    this.ws.send(data);
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.onData = null;
    this.onClose = null;
    try {
      this.ws.close();
    } catch {
      // ignore
    }
  }

  bufferedAmount(): number {
    return this.ws.bufferedAmount;
  }
}

export function createWebSocketDialer(url: string): Dialer {
  return { dial: () => WebSocketChannel.connect(url) };
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export interface ConnectionOptions {
  /** Pause sending when this many bytes are queued locally (default 1 MiB). */
  highWaterMark?: number;
}

/**
 * Length-prefixed framed connection with the Noise transport layered on top.
 * Handshake messages are written/read as plain frames; after
 * `enableTransport`, `sendMessage`/`recvEncrypted` use the cipher.
 */
export class Connection {
  sendChain: Promise<void> = Promise.resolve();
  private channel: Channel | null;
  private transport: NoiseTransport | null = null;
  private chunks: Uint8Array[] = [];
  private bufferedBytes = 0;
  private waiters = new Set<() => void>();
  private closedError: Error | null = null;
  private readonly highWaterMark: number;

  constructor(channel: Channel, options: ConnectionOptions = {}) {
    this.channel = channel;
    this.highWaterMark = options.highWaterMark ?? 1024 * 1024;
    channel.onData = (data) => {
      if (this.closedError) return;
      if (data.length === 0) return;
      // Copy: WebSocket buffers may be reused by the runtime between events.
      const copy = data.slice();
      this.chunks.push(copy);
      this.bufferedBytes += copy.length;
      this.notifyWaiters();
    };
    channel.onClose = (error) => {
      this.markClosed(
        new ConnectionClosedError(error ? error.message : "connection closed by the PC"),
      );
    };
  }

  get isClosed(): boolean {
    return this.closedError !== null;
  }

  enableTransport(transport: NoiseTransport): void {
    this.transport = transport;
  }

  private notifyWaiters(): void {
    if (this.waiters.size === 0) return;
    const waiters = Array.from(this.waiters);
    this.waiters.clear();
    for (const wake of waiters) wake();
  }

  private markClosed(error: Error): void {
    if (this.closedError) return;
    this.closedError = error;
    this.notifyWaiters();
  }

  /** Close the connection locally; safe to call more than once. */
  close(reason?: string): void {
    this.markClosed(new ConnectionClosedError(reason ?? "connection closed"));
    const channel = this.channel;
    this.channel = null;
    if (channel) {
      channel.onData = null;
      channel.onClose = null;
      channel.close();
    }
  }

  private throwIfClosed(): void {
    if (this.closedError) throw this.closedError;
  }

  private enqueue(operation: () => Promise<void>): Promise<void> {
    const run = this.sendChain.then(operation, operation);
    // Keep the chain alive even when one send fails.
    this.sendChain = run.then(
      () => undefined,
      () => undefined,
    );
    return run;
  }

  private async waitForData(deadline: number | null): Promise<void> {
    if (deadline === null) {
      await new Promise<void>((resolve) => this.waiters.add(resolve));
      return;
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) throw new ConnectionTimeoutError("timed out waiting for the PC");
    await new Promise<void>((resolve, reject) => {
      let done = false;
      const wake = () => {
        if (done) return;
        done = true;
        clearTimeout(timer);
        this.waiters.delete(wake);
        resolve();
      };
      const timer = setTimeout(() => {
        if (done) return;
        done = true;
        this.waiters.delete(wake);
        reject(new ConnectionTimeoutError("timed out waiting for the PC"));
      }, remaining);
      this.waiters.add(wake);
    });
  }

  private async readExact(length: number, timeoutMs: number): Promise<Uint8Array> {
    const deadline = timeoutMs > 0 ? Date.now() + timeoutMs : null;
    while (this.bufferedBytes < length) {
      this.throwIfClosed();
      await this.waitForData(deadline);
    }
    const out = new Uint8Array(length);
    let offset = 0;
    while (offset < length) {
      const chunk = this.chunks[0];
      const take = Math.min(chunk.length, length - offset);
      out.set(chunk.subarray(0, take), offset);
      offset += take;
      if (take === chunk.length) {
        this.chunks.shift();
      } else {
        this.chunks[0] = chunk.subarray(take);
      }
    }
    this.bufferedBytes -= length;
    return out;
  }

  /** Read one length-prefixed frame, enforcing a maximum body size. */
  async readFrame(maxLength: number, timeoutMs = 0): Promise<Uint8Array> {
    const header = await this.readExact(4, timeoutMs);
    const length = ((header[0] << 24) | (header[1] << 16) | (header[2] << 8) | header[3]) >>> 0;
    if (length === 0) throw new ConnectionProtocolError("empty frame");
    if (length > maxLength) throw new ConnectionProtocolError("frame exceeds the size limit");
    return this.readExact(length, timeoutMs);
  }

  /** Send one plain (handshake) frame. */
  writePlainFrame(body: Uint8Array): Promise<void> {
    return this.enqueue(async () => {
      this.throwIfClosed();
      const channel = this.channel;
      if (!channel) throw new ConnectionClosedError();
      if (body.length === 0 || body.length > MAX_FRAME_BYTES) {
        throw new ConnectionProtocolError("invalid frame size");
      }
      const frame = new Uint8Array(4 + body.length);
      frame[0] = (body.length >>> 24) & 0xff;
      frame[1] = (body.length >>> 16) & 0xff;
      frame[2] = (body.length >>> 8) & 0xff;
      frame[3] = body.length & 0xff;
      frame.set(body, 4);
      channel.write(frame);
    });
  }

  private async waitForDrain(): Promise<void> {
    for (;;) {
      this.throwIfClosed();
      const channel = this.channel;
      if (!channel) throw new ConnectionClosedError();
      if (channel.bufferedAmount() <= this.highWaterMark) return;
      await sleep(5);
    }
  }

  private async writeEncrypted(plaintext: Uint8Array): Promise<void> {
    this.throwIfClosed();
    const transport = this.transport;
    if (!transport) throw new ConnectionProtocolError("encryption is not enabled");
    let ciphertext: Uint8Array;
    try {
      ciphertext = transport.encrypt(plaintext);
    } catch (error) {
      if (error instanceof NoiseError) throw new ConnectionProtocolError(error.message);
      throw error;
    }
    await this.waitForDrain();
    const channel = this.channel;
    if (!channel) throw new ConnectionClosedError();
    const frame = new Uint8Array(4 + ciphertext.length);
    frame[0] = (ciphertext.length >>> 24) & 0xff;
    frame[1] = (ciphertext.length >>> 16) & 0xff;
    frame[2] = (ciphertext.length >>> 8) & 0xff;
    frame[3] = ciphertext.length & 0xff;
    frame.set(ciphertext, 4);
    channel.write(frame);
  }

  /** Encrypt and queue an application message (JSON bytes supplied by caller). */
  sendEncrypted(plaintext: Uint8Array): Promise<void> {
    return this.enqueue(() => this.writeEncrypted(plaintext));
  }

  /** Read and decrypt one application message. */
  async recvEncrypted(timeoutMs = 0): Promise<Uint8Array> {
    const frame = await this.readFrame(MAX_FRAME_BYTES, timeoutMs);
    const transport = this.transport;
    if (!transport) throw new ConnectionProtocolError("encryption is not enabled");
    if (frame.length > MAX_NOISE_MESSAGE_BYTES) {
      throw new ConnectionProtocolError("encrypted frame exceeds the size limit");
    }
    try {
      return transport.decrypt(frame);
    } catch (error) {
      if (error instanceof NoiseError) throw new ConnectionProtocolError(error.message);
      throw error;
    }
  }
}

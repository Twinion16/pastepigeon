// Test harness: drives the REAL `pigeon` CLI host over TCP using the same
// `Channel` interface the browser uses for WebSockets. Nothing is mocked.

import { spawn, type ChildProcess } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import net from "node:net";
import { fileURLToPath } from "node:url";

import type { Channel, Dialer } from "../src/lib/channel";

export const REPO_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
  "..",
  "..",
);

export function pigeonBin(): string {
  const override = process.env.PIGEON_BIN;
  if (override) return override;
  const exe = process.platform === "win32" ? "pigeon.exe" : "pigeon";
  return path.join(REPO_ROOT, "target", "debug", exe);
}

export function makeTempDir(label: string): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), `pigeon-web-${label}-`));
}

export function removeDir(dir: string): void {
  fs.rmSync(dir, { recursive: true, force: true });
}

/** TCP adapter with the same shape as the browser WebSocket channel. */
export class TcpChannel implements Channel {
  onData: ((data: Uint8Array) => void) | null = null;
  onClose: ((error?: Error) => void) | null = null;

  private constructor(private readonly socket: net.Socket) {}

  static connect(host: string, port: number, timeoutMs = 10_000): Promise<TcpChannel> {
    return new Promise((resolve, reject) => {
      const socket = net.createConnection({ host, port });
      let settled = false;
      const fail = (error: Error) => {
        if (settled) return;
        settled = true;
        socket.destroy();
        reject(error);
      };
      socket.setTimeout(timeoutMs, () => fail(new Error("TCP connect timed out")));
      socket.once("connect", () => {
        if (settled) return;
        settled = true;
        socket.setTimeout(0);
        resolve(new TcpChannel(socket));
      });
      socket.once("error", (error: Error) => fail(error));
    });
  }

  attach(): void {
    this.socket.on("data", (chunk: Buffer) => {
      this.onData?.(new Uint8Array(chunk));
    });
    this.socket.on("close", () => {
      const callback = this.onClose;
      this.onData = null;
      this.onClose = null;
      callback?.();
    });
    this.socket.on("error", () => {
      // A close event always follows.
    });
  }

  write(data: Uint8Array): void {
    if (!this.socket.writable) throw new Error("socket is not writable");
    this.socket.write(Buffer.from(data));
  }

  close(): void {
    this.onData = null;
    this.onClose = null;
    this.socket.destroy();
  }

  bufferedAmount(): number {
    return this.socket.writableLength ?? 0;
  }
}

/** Dialer that remembers the last live channel so tests can drop connections. */
export class RecordingDialer implements Dialer {
  channels: TcpChannel[] = [];

  constructor(private readonly host: string, private readonly port: number) {}

  async dial(): Promise<Channel> {
    const channel = await TcpChannel.connect(this.host, this.port);
    channel.attach();
    this.channels.push(channel);
    return channel;
  }

  last(): TcpChannel | null {
    return this.channels[this.channels.length - 1] ?? null;
  }
}

/** A `pigeon host` subprocess with line-oriented stdout parsing. */
export class CliHost {
  private proc: ChildProcess;
  private lines: string[] = [];
  private waiters: { match: (line: string) => boolean; resolve: (line: string) => void; reject: (error: Error) => void; timer: NodeJS.Timeout }[] = [];
  private readonly exited: Promise<void>;
  private stdoutClosed = false;
  output = "";

  private constructor(proc: ChildProcess) {
    this.proc = proc;
    this.exited = new Promise((resolve) => {
      proc.once("exit", () => resolve());
    });
    const stdout = proc.stdout;
    if (!stdout) throw new Error("no stdout pipe");
    let buffer = "";
    stdout.setEncoding("utf8");
    stdout.on("data", (chunk: string) => {
      this.output += chunk;
      buffer += chunk;
      const parts = buffer.split("\n");
      buffer = parts.pop() ?? "";
      for (const part of parts) this.pushLine(part.replace(/\r$/, ""));
    });
    stdout.on("end", () => {
      this.stdoutClosed = true;
      if (buffer) this.pushLine(buffer.replace(/\r$/, ""));
      this.flushWaiters(new Error("host stdout closed"));
    });
    const stderr = proc.stderr;
    stderr?.setEncoding("utf8");
    stderr?.on("data", (chunk: string) => {
      this.output += chunk;
    });
  }

  static spawn(args: string[]): CliHost {
    const proc = spawn(pigeonBin(), args, {
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    const host = new CliHost(proc);
    proc.stdin?.on("error", () => {
      // Host may exit before we finish writing; ignore EPIPE.
    });
    return host;
  }

  private pushLine(line: string): void {
    this.lines.push(line);
    for (let i = 0; i < this.waiters.length; ) {
      const waiter = this.waiters[i];
      if (waiter.match(line)) {
        this.waiters.splice(i, 1);
        clearTimeout(waiter.timer);
        waiter.resolve(line);
      } else {
        i += 1;
      }
    }
  }

  private flushWaiters(error: Error): void {
    const waiters = this.waiters;
    this.waiters = [];
    for (const waiter of waiters) {
      clearTimeout(waiter.timer);
      waiter.reject(error);
    }
  }

  /** Wait for the first matching output line. */
  waitFor(match: (line: string) => boolean, label: string, timeoutMs = 30_000): Promise<string> {
    for (const line of this.lines) {
      if (match(line)) return Promise.resolve(line);
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        const index = this.waiters.findIndex((w) => w.timer === timer);
        if (index >= 0) this.waiters.splice(index, 1);
        reject(new Error(`timed out waiting for ${label}; output so far:\n${this.output.slice(-800)}`));
      }, timeoutMs);
      this.waiters.push({ match, resolve, reject, timer });
    });
  }

  waitForText(text: string, label: string, timeoutMs = 30_000): Promise<string> {
    return this.waitFor((line) => line.includes(text), label, timeoutMs);
  }

  send(text: string): void {
    this.proc.stdin?.write(text);
  }

  async kill(): Promise<void> {
    if (this.proc.exitCode !== null) return;
    this.proc.kill();
    await Promise.race([this.exited, sleep(5000).then(() => undefined)]);
  }

  get exitedAlready(): boolean {
    return this.proc.exitCode !== null || this.stdoutClosed;
  }
}

export function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export interface HostHandle {
  cli: CliHost;
  dataDir: string;
  saveDir: string;
  uriText: string;
  address: string;
  sas(): Promise<string>;
}

/** Spawn a `pigeon host` on a free loopback port; pairing window is optional. */
export async function startPairingHost(options: {
  dataDir: string;
  saveDir?: string;
  name?: string;
  autoApprove?: boolean;
  pair?: boolean;
  /** Fixed port (used when a test replaces the host process). */
  port?: number;
  extraArgs?: string[];
}): Promise<HostHandle> {
  const pair = options.pair !== false;
  const args = [
    "--data-dir",
    options.dataDir,
    "host",
    "--name",
    options.name ?? "Interop PC",
    "--bind",
    `127.0.0.1:${options.port ?? 0}`,
    "--save-dir",
    options.saveDir ?? path.join(options.dataDir, "received"),
  ];
  if (pair) args.push("--pair", "--ttl", "120");
  if (options.autoApprove !== false) args.push("--yes");
  args.push(...(options.extraArgs ?? []));
  const cli = CliHost.spawn(args);
  let uriText = "";
  if (pair) {
    const uriLine = await cli.waitForText("PAIRING_URI=", "PAIRING_URI");
    uriText = uriLine.slice("PAIRING_URI=".length).trim();
  }
  const listening = await cli.waitForText("LISTENING addr=", "LISTENING");
  const address = listening.slice("LISTENING addr=".length).split(" ")[0];
  return {
    cli,
    dataDir: options.dataDir,
    saveDir: options.saveDir ?? path.join(options.dataDir, "received"),
    uriText,
    address,
    sas: async () => {
      const line = await cli.waitFor((l) => l.includes("Code:"), "SAS code");
      return line.trim().split(/\s+/).pop() ?? "";
    },
  };
}

export function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(`assert failed: ${message}`);
}

export function assertEqual<T>(actual: T, expected: T, label: string): void {
  if (actual !== expected) {
    throw new Error(`assert failed: ${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

export function makeFakeObjectUrls(): {
  createObjectUrl: (blob: Blob) => string;
  revokeObjectUrl: (url: string) => void;
  blobOf: (url: string) => Blob | undefined;
} {
  let counter = 0;
  const map = new Map<string, Blob>();
  return {
    createObjectUrl: (blob: Blob) => {
      counter += 1;
      const url = `blob:interop:${counter}`;
      map.set(url, blob);
      return url;
    },
    revokeObjectUrl: (url: string) => {
      map.delete(url);
    },
    blobOf: (url: string) => map.get(url),
  };
}

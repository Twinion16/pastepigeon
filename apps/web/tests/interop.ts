// End-to-end interop test: the web client talks to the REAL pigeon-cli host
// over TCP. Run with:  npm run test:interop   (from apps/web)
//
// It exercises byte-exact Noise XX pairing (both SAS values must match),
// admission, clipboard both ways with every ack status, chunked file transfer
// in both directions, trusted reconnect, revocation and SAS declines.

import * as fs from "node:fs";
import * as net from "node:net";
import * as path from "node:path";

import { PigeonClient } from "../src/lib/client";
import { MemoryStorage } from "../src/lib/storage";
import { encodePairFragment, parsePairingUri } from "../src/lib/uri";
import type { PigeonSnapshot } from "../src/lib/types";
import {
  RecordingDialer,
  assert,
  assertEqual,
  makeFakeObjectUrls,
  makeTempDir,
  pigeonBin,
  removeDir,
  sleep,
  startPairingHost,
  type HostHandle,
} from "./helpers";

const fakeUrls = makeFakeObjectUrls();

interface TestClient {
  client: PigeonClient;
  dialer: RecordingDialer;
  storage: MemoryStorage;
  snapshot: () => PigeonSnapshot;
}

function makeClient(dialer: RecordingDialer, storage = new MemoryStorage()): TestClient {
  const client = new PigeonClient({
    dialer,
    storage,
    defaultDeviceName: "Node Phone",
    createObjectUrl: fakeUrls.createObjectUrl,
    revokeObjectUrl: fakeUrls.revokeObjectUrl,
    pingIntervalMs: 250,
    pingTimeoutMs: 5_000,
    reconnectBaseMs: 150,
    reconnectMaxMs: 1_500,
  });
  return {
    client,
    dialer,
    storage,
    snapshot: () => client.getSnapshot(),
  };
}

async function waitUntil(
  condition: () => boolean,
  label: string,
  timeoutMs = 20_000,
): Promise<void> {
  const start = Date.now();
  for (;;) {
    if (condition()) return;
    if (Date.now() - start > timeoutMs) {
      throw new Error(`timed out waiting for: ${label}`);
    }
    await sleep(25);
  }
}

function fileLike(name: string, bytes: Uint8Array): File {
  return {
    name,
    size: bytes.length,
    arrayBuffer: async () => bytes.slice().buffer,
  } as unknown as File;
}

function randomBytes(length: number, seed: number): Uint8Array {
  const out = new Uint8Array(length);
  let state = seed >>> 0 || 1;
  for (let i = 0; i < length; i++) {
    state = (state * 1664525 + 1013904223) >>> 0;
    out[i] = (state >>> 24) & 0xff;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

async function testInvalidFragment(): Promise<void> {
  const dialer = new RecordingDialer("127.0.0.1", 1);
  const { client } = makeClient(dialer);
  client.init("#pair=this-is-not-base64");
  const error = client.getSnapshot().error;
  assert(error !== null, "invalid fragment produces an error");
  assertEqual(error!.kind, "pairing-link", "invalid fragment error kind");
  assertEqual(client.getSnapshot().phase, "error", "invalid fragment phase");
  client.stop();
}

interface PairingOptions {
  host: HostHandle;
  uriText?: string;
  client: TestClient;
  approve: boolean;
}

/** Drive the client from the pairing link to the SAS screen (no decision yet). */
async function reachSasScreen(options: PairingOptions): Promise<string> {
  const { host, client } = options;
  const uriText = options.uriText ?? host.uriText;
  client.client.init(`#${encodePairFragment(uriText)}`);
  assertEqual(client.snapshot().phase, "confirm", "client shows host details");
  client.client.startPairing();
  await waitUntil(() => client.snapshot().phase === "pairing", "SAS screen");
  const webSas = client.snapshot().pairingSas ?? "";
  const hostSas = await host.sas();
  assertEqual(webSas, hostSas, "web SAS matches host SAS byte-for-byte");
  return webSas;
}

async function testPairingAndClipboard(): Promise<{ host: HostHandle; client: TestClient; dataDir: string; saveDir: string }> {
  const dataDir = makeTempDir("pair");
  const saveDir = makeTempDir("saved");
  const host = await startPairingHost({ dataDir, saveDir, name: "Interop PC" });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);

  await reachSasScreen({ host, client, approve: true });
  client.client.respondPairing(true);
  await waitUntil(() => client.snapshot().phase === "connected", "connected after pairing");
  await host.cli.waitForText("SESSION_ESTABLISHED", "host session established");

  // Ping/pong keeps the session alive and reports latency.
  await waitUntil(() => client.snapshot().pingMs !== null, "ping latency reported");

  // web -> CLI clipboard, stored. (The [clipboard] print is the host applying
  // a RECEIVED item; the ack travels back inside sendText's result.)
  let result = await client.client.sendText("hello from the web client");
  assert(result.ok, `first sendText ok: ${result.error}`);
  await host.cli.waitForText("[clipboard] hello from the web client", "host received web text");

  // Same text again: duplicate by content hash (new item id).
  result = await client.client.sendText("hello from the web client");
  assert(result.ok, "duplicate is still delivered");
  await host.cli.waitForText("[duplicate] item", "host saw the duplicate");

  // Kind classification parity: link and code items round-trip.
  result = await client.client.sendText("https://example.com/from-web");
  assert(result.ok, `link send ok: ${result.error}`);
  const linkItem = client.snapshot().sent.find((e) => e.item.text === "https://example.com/from-web");
  assert(linkItem !== undefined, "link item retained");
  assertEqual(linkItem!.item.kind, "link", "URL classified as link on the web side");
  await host.cli.waitForText("[clipboard] https://example.com/from-web", "host stored the link");
  result = await client.client.sendText('fn main() {\n    println!("hi");\n}');
  assert(result.ok, `code send ok: ${result.error}`);
  await host.cli.waitForText("[clipboard] fn main() {", "host stored the code (classifiers agree)");

  // Sensitive content is blocked by the host's default policy.
  result = await client.client.sendText("AKIAIOSFODNN7EXAMPLE");
  assert(!result.ok, "sensitive token is not stored");
  assert(
    (result.error ?? "").length > 0,
    "sensitive rejection carries a reason",
  );
  await host.cli.waitForText("[blocked] sensitive clipboard content", "host blocked the token");

  // Empty text is refused client-side without touching the network.
  result = await client.client.sendText("");
  assert(!result.ok && result.error === "clipboard text is empty", "empty text refused");

  return { host, client, dataDir, saveDir };
}

async function testWebToHostFiles(context: { host: HostHandle; client: TestClient; saveDir: string }): Promise<void> {
  const { host, client, saveDir } = context;

  const photo = randomBytes(100_000, 12345); // 3 chunks (44 KiB each)
  let result = await client.client.sendFile(fileLike("interop-photo.bin", photo));
  assert(result.ok, `multi-chunk file send: ${result.error}`);
  const savedLine = await host.cli.waitForText("FILE_SAVED id=", "host saved multi-chunk file");
  assert(savedLine.includes('name="interop-photo.bin"'), "saved under the offered name");
  const onDisk = fs.readFileSync(path.join(saveDir, "interop-photo.bin"));
  assertEqual(onDisk.length, photo.length, "saved size matches");
  for (let i = 0; i < photo.length; i++) {
    if (onDisk[i] !== photo[i]) throw new Error("saved bytes differ from the sent bytes");
  }

  // Zero-byte file needs zero chunks.
  result = await client.client.sendFile(fileLike("empty.txt", new Uint8Array(0)));
  assert(result.ok, `zero-byte file send: ${result.error}`);
  await host.cli.waitForText('name="empty.txt"', "host saved the zero-byte file");
  assertEqual(fs.readFileSync(path.join(saveDir, "empty.txt")).length, 0, "zero-byte on disk");

  // Untrusted names are sanitised on both ends identically.
  result = await client.client.sendFile(fileLike("..\\..\\evil<>:name.bin", randomBytes(10, 7)));
  assert(result.ok, `sanitised name send: ${result.error}`);
  await host.cli.waitForText('name="evil___name.bin"', "host sanitised the name");
  assert(fs.existsSync(path.join(saveDir, "evil___name.bin")), "sanitised file exists");

  // Oversize files are refused before any bytes move.
  const huge = {
    name: "huge.bin",
    size: 50 * 1024 * 1024 + 1,
    arrayBuffer: () => {
      throw new Error("must not be read");
    },
  } as unknown as File;
  result = await client.client.sendFile(huge);
  assert(!result.ok, "oversize refused");
  assertEqual(result.error, "files can be at most 50 MiB", "oversize reason");

  // Only one outgoing transfer at a time (checked before hashing starts).
  const first = client.client.sendFile(fileLike("slow.bin", randomBytes(60_000, 3)));
  const second = await client.client.sendFile(fileLike("second.bin", randomBytes(10, 4)));
  assert(
    !second.ok && second.error === "a file transfer is already in progress",
    "second concurrent transfer refused",
  );
  assert((await first).ok, "first concurrent transfer still succeeds");
}

async function testHostToWebFilesAndRevocation(): Promise<void> {
  const dataDir = makeTempDir("hostfile");
  const photoPath = path.join(dataDir, "photo.bin");
  const photo = randomBytes(150_000, 999); // 4 chunks from the host
  fs.writeFileSync(photoPath, photo);

  const host = await startPairingHost({
    dataDir,
    name: "File PC",
    extraArgs: ["--send-file", photoPath],
  });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);
  try {
    await reachSasScreen({ host, client, approve: true });
    client.client.respondPairing(true);
    await waitUntil(() => client.snapshot().phase === "connected", "connected for file test");
    await waitUntil(() => client.snapshot().files.length === 1, "file arrives from the host");
    const first = client.snapshot().files[0];
    assertEqual(first.name, "photo.bin", "web uses the offered name");
    assertEqual(first.size, photo.length, "web sees the offered size");
    const blob = fakeUrls.blobOf(first.url);
    assert(blob !== undefined, "file has a blob url");
    const received = new Uint8Array(await blob!.arrayBuffer());
    assertEqual(received.length, photo.length, "received file size");
    for (let i = 0; i < photo.length; i++) {
      if (received[i] !== photo[i]) throw new Error("received bytes differ from the host file");
    }
    const resultLine = await host.cli.waitForText("FILE_RESULT id=", "host file result");
    assert(resultLine.includes("ok=true") && resultLine.includes("saved_name=photo.bin"), "host reports success");

    // Drop the TCP connection: the client must reconnect as a trusted device
    // (no new SAS), and the host re-sends the file on the new session.
    const clipboardBefore = client.snapshot().clipboard.length;
    dialer.last()?.close();
    await waitUntil(() => client.snapshot().phase === "reconnecting", "reconnecting after drop");
    await waitUntil(() => client.snapshot().phase === "connected", "trusted reconnect");
    await host.cli.waitForText("newly_paired=false", "host session without pairing");
    await waitUntil(() => client.snapshot().files.length === 2, "file re-sent after reconnect");
    assertEqual(client.snapshot().files[0].name, "photo (1).bin", "web collision suffix");
    assertEqual(client.snapshot().files[1].name, "photo.bin", "original file kept");
    assertEqual(client.snapshot().clipboard.length, clipboardBefore, "clipboard retained");

    // Revocation: the host loses its trust store; the next trusted reconnect
    // must terminate with cleared state instead of looping forever. The
    // revived process must listen on the same port the client dials.
    const firstUrl = first.url;
    const hostPort = parsed.hostPort;
    await host.cli.kill();
    fs.rmSync(path.join(dataDir, "trust.json"));
    const revived = await startPairingHost({
      dataDir,
      name: "File PC",
      pair: false,
      port: hostPort,
    });
    try {
      await waitUntil(() => client.snapshot().phase === "error", "not_trusted terminal error");
      const error = client.snapshot().error;
      assert(error !== null, "revocation shows an error");
      assertEqual(error!.kind, "untrusted", "untrusted error kind");
      assertEqual(client.snapshot().host, null, "stored host cleared");
      assertEqual(client.snapshot().clipboard.length, 0, "retained clipboard cleared");
      assertEqual(client.snapshot().files.length, 0, "retained files cleared");
      assert(fakeUrls.blobOf(firstUrl) === undefined, "blob url revoked");
      await revived.cli.waitForText("not_trusted", "host refused the stranger");
    } finally {
      await revived.cli.kill();
    }
  } finally {
    await host.cli.kill();
    client.client.stop();
    removeDir(dataDir);
  }
}

async function testSasDeclineByHost(): Promise<void> {
  const dataDir = makeTempDir("decline-host");
  const host = await startPairingHost({ dataDir, name: "Decline PC", autoApprove: false });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);
  try {
    await reachSasScreen({ host, client, approve: true });
    client.client.respondPairing(true);
    host.cli.send("n\n");
    await waitUntil(() => client.snapshot().phase === "error", "decline by host ends in error");
    const error = client.snapshot().error!;
    assertEqual(error.kind, "pairing", "host-decline error kind");
    assert(error.message.includes("declined"), `host-decline message: ${error.message}`);
    await host.cli.waitForText("REFUSED", "host refused pairing");
    assertEqual(client.snapshot().host, null, "no host stored after decline");
  } finally {
    await host.cli.kill();
    client.client.stop();
    removeDir(dataDir);
  }
}

async function testSasDeclineByWeb(): Promise<void> {
  const dataDir = makeTempDir("decline-web");
  const host = await startPairingHost({ dataDir, name: "Decline PC" });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);
  try {
    await reachSasScreen({ host, client, approve: false });
    client.client.respondPairing(false);
    await waitUntil(() => client.snapshot().phase === "error", "decline by web ends in error");
    const error = client.snapshot().error!;
    assertEqual(error.kind, "not-confirmed", "web-decline error kind");
    await host.cli.waitForText("REFUSED", "host refused pairing");
    assertEqual(client.snapshot().host, null, "no host stored after decline");
  } finally {
    await host.cli.kill();
    client.client.stop();
    removeDir(dataDir);
  }
}

async function testTamperedHostKey(): Promise<void> {
  const dataDir = makeTempDir("tamper");
  const host = await startPairingHost({ dataDir, name: "Tamper PC" });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);
  try {
    const tampered =
      `pastepigeon://pair?v=1&host=${parsed.host}&token=${parsed.token}` +
      `&name=${encodeURIComponent(parsed.name)}&pk=${"A".repeat(43)}`;
    client.client.init(`#${encodePairFragment(tampered)}`);
    client.client.startPairing();
    await waitUntil(() => client.snapshot().phase === "error", "key mismatch ends in error");
    const error = client.snapshot().error!;
    assertEqual(error.kind, "key-mismatch", "key mismatch error kind");
    assert(!error.canRetryPairing, "key mismatch is not retryable");
    await host.cli.waitForText("REFUSED", "host saw the aborted handshake");
    assertEqual(client.snapshot().host, null, "no host stored on mismatch");
  } finally {
    await host.cli.kill();
    client.client.stop();
    removeDir(dataDir);
  }
}

// The CLI host treats the ack for its one-shot `--send` as the end of the
// session (documented alpha.5 behaviour), so this scenario runs on its own:
// pair, receive the pushed text, ack it, and observe the host closing the
// session while the web client moves to trusted reconnect.
async function testHostSentClipboard(): Promise<void> {
  const dataDir = makeTempDir("hostsend");
  const host = await startPairingHost({
    dataDir,
    name: "Push PC",
    extraArgs: ["--send", "hello from the CLI host"],
  });
  const parsed = parsePairingUri(host.uriText);
  const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
  const client = makeClient(dialer);
  try {
    await reachSasScreen({ host, client, approve: true });
    client.client.respondPairing(true);
    await waitUntil(() => client.snapshot().phase === "connected", "connected for push test");
    await waitUntil(
      () => client.snapshot().clipboard.some((e) => e.item.text === "hello from the CLI host"),
      "host --send text arrives on the web client",
    );
    // The web acked `stored`; the host prints the ack it received.
    await host.cli.waitFor(
      (line) => line.startsWith("ACK item=") && line.includes("status=stored"),
      "web acked stored",
    );
    // The one-shot send is complete; the host closes the session.
    await host.cli.waitForText("SESSION_CLOSED", "host closed after one-shot send");
    await waitUntil(() => client.snapshot().phase === "reconnecting", "web moves to reconnecting");
    await waitUntil(() => client.snapshot().phase === "connected", "web reconnects as trusted");
    await host.cli.waitForText("newly_paired=false", "reconnect without pairing");
    // The re-sent text is a duplicate by content hash: acked duplicate and
    // not duplicated in the retained list.
    await host.cli.waitFor(
      (line) => line.startsWith("ACK item=") && line.includes("status=duplicate"),
      "web acked duplicate on the reconnect push",
    );
    await waitUntil(
      () =>
        client.snapshot().clipboard.filter((e) => e.item.text === "hello from the CLI host")
          .length === 1,
      "duplicate push does not duplicate the retained list",
    );
  } finally {
    await host.cli.kill();
    client.client.stop();
    removeDir(dataDir);
  }
}

function freeTcpPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (address === null || typeof address === "string") {
        server.close();
        reject(new Error("no TCP port assigned"));
        return;
      }
      const port = address.port;
      server.close(() => resolve(port));
    });
  });
}

// Far-from-home addressing: the host advertises a DNS name (here `localhost`)
// instead of its LAN IP, and the web client parses and dials that hostname.
async function testHostnamePairing(): Promise<void> {
  const dataDir = makeTempDir("hostname");
  const port = await freeTcpPort();
  const host = await startPairingHost({
    dataDir,
    name: "Far PC",
    port,
    extraArgs: ["--advertise", `LocalHost.:${port}`],
  });
  try {
    const parsed = parsePairingUri(host.uriText);
    assertEqual(parsed.host, `localhost:${port}`, "advertised URI uses the normalized hostname");
    assertEqual(parsed.hostIp, "localhost", "hostIp is the hostname without port");
    assertEqual(parsed.hostPort, port, "hostPort matches the advertised port");
    assertEqual(host.address, `127.0.0.1:${port}`, "host still listens on its bind address");
    const dialer = new RecordingDialer(parsed.hostIp, parsed.hostPort);
    const client = makeClient(dialer);
    try {
      await reachSasScreen({ host, client, approve: true });
      client.client.respondPairing(true);
      await waitUntil(() => client.snapshot().phase === "connected", "connected via hostname");
      const result = await client.client.sendText("hello via hostname");
      assert(result.ok, `send via hostname: ${result.error}`);
      await host.cli.waitForText("[clipboard] hello via hostname", "host received text over hostname");
    } finally {
      client.client.stop();
    }
  } finally {
    await host.cli.kill();
    removeDir(dataDir);
  }
}

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

async function runScenario(name: string, fn: () => Promise<void>): Promise<boolean> {
  const start = Date.now();
  try {
    await fn();
    console.log(`ok   ${name} (${Date.now() - start} ms)`);
    return true;
  } catch (error) {
    console.error(`FAIL ${name}`);
    console.error(error instanceof Error ? error.stack ?? error.message : error);
    return false;
  }
}

async function main(): Promise<void> {
  console.log(`pigeon binary: ${pigeonBin()}`);
  let failures = 0;

  failures += !(await runScenario("invalid pairing fragment", testInvalidFragment)) ? 1 : 0;

  failures += !(await runScenario("pairing, clipboard both ways, ack statuses", async () => {
    const context = await testPairingAndClipboard();
    try {
      await testWebToHostFiles(context);
    } finally {
      await context.host.cli.kill();
      context.client.client.stop();
      removeDir(context.dataDir);
      removeDir(context.saveDir);
    }
  }))
    ? 1
    : 0;

  failures += !(await runScenario("host->web file, reconnect, revocation", testHostToWebFilesAndRevocation)) ? 1 : 0;
  failures += !(await runScenario("host pushes text once, web reconnects", testHostSentClipboard)) ? 1 : 0;
  failures += !(await runScenario("SAS declined by the host", testSasDeclineByHost)) ? 1 : 0;
  failures += !(await runScenario("SAS declined by the web user", testSasDeclineByWeb)) ? 1 : 0;
  failures += !(await runScenario("tampered host key in the link", testTamperedHostKey)) ? 1 : 0;
  failures += !(await runScenario("pairing over an advertised hostname", testHostnamePairing)) ? 1 : 0;

  if (failures > 0) {
    console.error(`\n${failures} scenario(s) failed`);
    process.exit(1);
  }
  console.log("\nall interop scenarios passed");
}

void main();

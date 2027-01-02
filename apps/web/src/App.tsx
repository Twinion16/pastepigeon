// Phone web client UI. Every screen renders straight from the client snapshot;
// all protocol behaviour lives in `lib/`.
import React, { useRef, useState, useSyncExternalStore } from "react";

import {
  AlertIcon,
  CheckIcon,
  ComputerIcon,
  CopyIcon,
  DownloadIcon,
  FileIcon,
  PhoneIcon,
  PigeonMark,
  SendIcon,
  ShieldIcon,
  SpinnerIcon,
  TrashIcon,
} from "./icons";
import { PigeonClient } from "./lib/client";
import { copyText } from "./lib/copy";
import { formatBytes, formatClockTime, kindLabel, platformLabel, previewText } from "./lib/format";
import type { OutgoingFileEntry, PigeonSnapshot, SentClipboardEntry } from "./lib/types";

function KindChip({ kind }: { kind: string }) {
  return <span className={`chip chip-${kind}`}>{kindLabel(kind)}</span>;
}

function SentBadge({ entry }: { entry: SentClipboardEntry }) {
  if (entry.status === "pending") {
    return (
      <span className="badge badge-pending">
        <SpinnerIcon className="badge-spin" /> sending
      </span>
    );
  }
  if (entry.status === "stored") {
    return (
      <span className="badge badge-ok">
        <CheckIcon className="badge-icon" /> delivered
      </span>
    );
  }
  if (entry.status === "duplicate") {
    return <span className="badge badge-muted">already on the PC</span>;
  }
  if (entry.status === "blocked") {
    return <span className="badge badge-warn" title={entry.reason ?? ""}>blocked by the PC</span>;
  }
  if (entry.status === "rejected") {
    return <span className="badge badge-warn" title={entry.reason ?? ""}>rejected by the PC</span>;
  }
  return <span className="badge badge-warn" title={entry.reason ?? ""}>failed</span>;
}

function CopyButton({ text }: { text: string }) {
  const [state, setState] = useState<"idle" | "ok" | "manual" | "fail">("idle");
  return (
    <button
      className="btn btn-ghost btn-copy"
      onClick={() => {
        void copyText(text).then((outcome) => {
          if (outcome.ok) setState("ok");
          else if (outcome.usedFallback) setState("manual");
          else setState("fail");
          window.setTimeout(() => setState("idle"), 2500);
        });
      }}
      title={state === "manual" ? "Copy blocked by the browser — the text is selected for you" : "Copy"}
    >
      {state === "ok" ? <CheckIcon className="btn-icon" /> : <CopyIcon className="btn-icon" />}
      {state === "ok" ? "Copied" : state === "manual" ? "Select & copy" : state === "fail" ? "Copy failed" : "Copy"}
    </button>
  );
}

function ProgressBar({ value, total }: { value: number; total: number }) {
  const pct = total > 0 ? Math.min(100, Math.round((value / total) * 100)) : 100;
  return (
    <div className="progress">
      <div className="progress-fill" style={{ width: `${pct}%` }} />
    </div>
  );
}

function SectionCard({
  icon,
  title,
  children,
  hint,
}: {
  icon?: React.ReactNode;
  title: string;
  children: React.ReactNode;
  hint?: string;
}) {
  return (
    <section className="card">
      <h2>
        {icon}
        {title}
      </h2>
      {children}
      {hint ? <p className="hint">{hint}</p> : null}
    </section>
  );
}

function Header({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const host = snapshot.host;
  return (
    <header className="header">
      <PigeonMark className="logo" />
      <div className="header-text">
        <h1>PastePigeon</h1>
        {host ? (
          <p>
            {host.name}
            <span className="header-platform"> · {platformLabel(host.platform)}</span>
          </p>
        ) : (
          <p>clipboard between your phone and PC</p>
        )}
      </div>
      {host ? (
        <button
          className="btn btn-ghost btn-header"
          onClick={() => client.forgetHost()}
          title="Remove this PC from this browser"
        >
          <TrashIcon className="btn-icon" />
          Forget
        </button>
      ) : null}
    </header>
  );
}

function MainButton({
  onClick,
  disabled,
  tone = "primary",
  children,
}: {
  onClick: () => void;
  disabled?: boolean;
  tone?: "primary" | "danger" | "ghost";
  children: React.ReactNode;
}) {
  return (
    <button className={`btn btn-lg btn-${tone}`} onClick={onClick} disabled={disabled}>
      {children}
    </button>
  );
}

function Note({ children }: { children: React.ReactNode }) {
  return <p className="note">{children}</p>;
}

export function App({ client }: { client: PigeonClient }) {
  const snapshot = useSyncExternalStore(client.subscribe, client.getSnapshot);
  const header = (
    <Header snapshot={snapshot} client={client} />
  );
  let screen: React.ReactNode;
  switch (snapshot.phase) {
    case "boot":
      screen = (
        <div className="splash">
          <PigeonMark className="splash-logo" />
          <p>Opening the pigeon coop…</p>
        </div>
      );
      break;
    case "welcome":
      screen = <WelcomeScreen snapshot={snapshot} client={client} />;
      break;
    case "confirm":
      screen = <ConfirmScreen snapshot={snapshot} client={client} />;
      break;
    case "connecting":
      screen = <ConnectingScreen snapshot={snapshot} client={client} />;
      break;
    case "pairing":
      screen = <PairingScreen snapshot={snapshot} client={client} />;
      break;
    case "connected":
    case "reconnecting":
      screen = <ConnectedScreen snapshot={snapshot} client={client} />;
      break;
    case "error":
      screen = <ErrorScreen snapshot={snapshot} client={client} />;
      break;
    default:
      screen = null;
  }
  return (
    <div className="app">
      {snapshot.phase === "boot" ? null : header}
      <main className="content">{screen}</main>
      <footer className="footer">
        <p>
          End-to-end encrypted over your Wi-Fi, VPN or tunnel — no relay server.
          The page must stay open to stay connected; nothing syncs in the
          background.
        </p>
      </footer>
    </div>
  );
}

// -- screens ---------------------------------------------------------------------

function WelcomeScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const host = snapshot.host;
  return (
    <>
      <section className="card card-hero">
        <div className="hero-icons">
          <PhoneIcon className="hero-icon" />
          <span className="hero-link" aria-hidden="true" />
          <ComputerIcon className="hero-icon" />
        </div>
        <h2>Scan the QR code on your PC</h2>
        <ol className="steps">
          <li>Open the PastePigeon app on your PC.</li>
          <li>
            Start pairing (<em>“Add a device”</em> → <em>“Phone browser”</em>).
          </li>
          <li>Point your phone camera at the QR code.</li>
        </ol>
        <Note>
          Your phone must be able to reach the PC — on the same Wi-Fi, a shared
          VPN/overlay, or a tunnel address. The connection is end-to-end
          encrypted; the PC shows a 6-digit code you compare before trusting.
          Keep this page open while you use it — nothing syncs in the background,
          and the PC remembers this browser as a trusted device until you forget
          it there.
        </Note>
      </section>
      {host ? (
        <section className="card">
          <h2>
            <ComputerIcon className="card-icon" />
            Previously paired
          </h2>
          <p className="host-line">{host.name}</p>
          <MainButton onClick={() => client.retryNow()}>
            <CheckIcon className="btn-icon" /> Connect to this PC
          </MainButton>
        </section>
      ) : null}
    </>
  );
}

function ConfirmScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const pending = snapshot.pendingPairing;
  if (!pending) return null;
  return (
    <>
      <section className="card">
        <h2>
          <ShieldIcon className="card-icon" />
          Pair with this PC?
        </h2>
        <dl className="host-details">
          <div>
            <dt>Name</dt>
            <dd>{pending.name}</dd>
          </div>
          <div>
            <dt>Address</dt>
            <dd>{pending.address}</dd>
          </div>
          <div>
            <dt>Device ID</dt>
            <dd className="mono">{pending.hostId}</dd>
          </div>
          <div>
            <dt>This browser appears as</dt>
            <dd>
              <input
                className="input"
                type="text"
                value={snapshot.deviceNameDraft}
                maxLength={64}
                onChange={(event) => client.setDeviceName(event.target.value)}
                onBlur={(event) => client.setDeviceName(event.target.value.trim())}
                placeholder="Phone browser"
              />
            </dd>
          </div>
        </dl>
        <div className="btn-row">
          <MainButton onClick={() => client.startPairing()}>
            <ShieldIcon className="btn-icon" /> Start pairing
          </MainButton>
          <MainButton tone="ghost" onClick={() => client.cancelToWelcome()}>
            Cancel
          </MainButton>
        </div>
      </section>
      <Note>
        Next, both screens show a 6-digit code. Approve it only if the codes
        match exactly — that proves no one on the network is listening in.
      </Note>
    </>
  );
}

function ConnectingScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const target = snapshot.pendingPairing?.name ?? snapshot.host?.name ?? "the PC";
  return (
    <section className="card card-center">
      <SpinnerIcon className="spinner-lg" />
      <h2>Connecting to {target}…</h2>
      <Note>Make sure the PC is awake and reachable over Wi-Fi, VPN or tunnel.</Note>
      <MainButton tone="ghost" onClick={() => client.cancelToWelcome()}>
        Cancel
      </MainButton>
    </section>
  );
}

function PairingScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const sas = snapshot.pairingSas ?? "";
  const digits = [sas.slice(0, 3), sas.slice(3, 6)];
  const waiting = snapshot.pairingApproved !== null;
  return (
    <>
      <section className="card card-center">
        <h2>Compare the code</h2>
        <p className="sas-prompt">
          Does your PC show <strong>the same 6 digits</strong>?
        </p>
        <div className="sas">
          {digits.map((group, index) => (
            <span key={index} className="sas-group">
              {group.split("").map((digit, i) => (
                <span key={i} className="sas-digit">
                  {digit}
                </span>
              ))}
            </span>
          ))}
        </div>
        {waiting ? (
          <p className="sas-waiting">
            <SpinnerIcon className="badge-spin" /> Waiting for the PC to answer…
          </p>
        ) : (
          <div className="btn-row">
            <MainButton onClick={() => client.respondPairing(true)}>
              <CheckIcon className="btn-icon" /> Yes, they match
            </MainButton>
            <MainButton tone="danger" onClick={() => client.respondPairing(false)}>
              No, they differ
            </MainButton>
          </div>
        )}
      </section>
      <Note>
        A man-in-the-middle on the network would make the codes differ. If they
        do not match, tap “No” and pair again over a trusted network.
      </Note>
    </>
  );
}

function ErrorScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const error = snapshot.error;
  if (!error) return null;
  return (
    <section className="card card-center">
      <AlertIcon className="alert-lg" />
      <h2>{error.title}</h2>
      <p className="error-message">{error.message}</p>
      <div className="btn-row">
        {error.canRetryPairing ? (
          <MainButton onClick={() => client.retry()}>Try again</MainButton>
        ) : null}
        {!error.canRetryPairing && snapshot.host ? (
          <MainButton onClick={() => client.retry()}>
            Connect to {snapshot.host.name}
          </MainButton>
        ) : null}
        <MainButton tone="ghost" onClick={() => client.cancelToWelcome()}>
          Start over
        </MainButton>
      </div>
    </section>
  );
}

function OutgoingFileRow({ entry }: { entry: OutgoingFileEntry }) {
  const label =
    entry.phase === "hashing"
      ? "preparing"
      : entry.phase === "offering"
        ? "waiting for the PC"
        : entry.phase === "transferring"
          ? `sending · ${formatBytes(entry.sentBytes)} / ${formatBytes(entry.size)}`
          : entry.phase === "verifying"
            ? "verifying on the PC"
            : entry.phase === "done"
              ? `sent${entry.savedName ? ` as ${entry.savedName}` : ""}`
              : entry.error ?? "failed";
  return (
    <li className="row row-file">
      <FileIcon className="row-icon" />
      <div className="row-main">
        <p className="row-title">{entry.name}</p>
        <p className="row-sub">{label}</p>
        {entry.phase === "transferring" ? (
          <ProgressBar value={entry.sentBytes} total={entry.size} />
        ) : null}
      </div>
      {entry.phase === "done" ? <CheckIcon className="row-status ok" /> : null}
      {entry.phase === "failed" ? <AlertIcon className="row-status warn" /> : null}
    </li>
  );
}

function ConnectedScreen({ snapshot, client }: { snapshot: PigeonSnapshot; client: PigeonClient }) {
  const [text, setText] = useState("");
  const [sendNote, setSendNote] = useState<string | null>(null);
  const [fileNote, setFileNote] = useState<string | null>(null);
  const fileInput = useRef<HTMLInputElement | null>(null);
  const reconnecting = snapshot.phase === "reconnecting";
  const host = snapshot.host;

  const sendText = () => {
    const value = text;
    if (value.trim().length === 0) return;
    setSendNote(null);
    void client.sendText(value).then((result) => {
      if (result.ok) {
        setText("");
        setSendNote(null);
      } else {
        setSendNote(result.error ?? "sending failed");
      }
    });
  };

  const sendFile = (file: File) => {
    setFileNote(null);
    void client.sendFile(file).then((result) => {
      if (!result.ok) setFileNote(result.error ?? "could not send the file");
    });
  };

  return (
    <>
      {reconnecting ? (
        <section className="card card-status card-warn">
          <SpinnerIcon className="badge-spin" />
          <p>
            Connection lost. Trying to reach {host?.name ?? "the PC"} again
            {snapshot.retryInMs !== null && snapshot.retryInMs > 0
              ? ` in ${Math.ceil(snapshot.retryInMs / 1000)} s`
              : ""}
            . Keep this page open.
          </p>
          <div className="btn-row">
            <button className="btn btn-ghost" onClick={() => client.retryNow()}>
              Try now
            </button>
          </div>
        </section>
      ) : (
        <section className="card card-status card-ok">
          <span className="status-dot" />
          <p>
            Connected to {host?.name ?? "the PC"}
            {snapshot.pingMs !== null ? ` · ${snapshot.pingMs} ms` : ""}
          </p>
        </section>
      )}

      <SectionCard title="Send text to the PC" icon={<SendIcon className="card-icon" />}>
        <textarea
          className="input textarea"
          value={text}
          rows={4}
          maxLength={64 * 1024}
          placeholder="Paste or type here…"
          onChange={(event) => setText(event.target.value)}
          disabled={!snapshot.canSendText}
        />
        <div className="btn-row">
          <button
            className="btn btn-lg btn-primary"
            disabled={!snapshot.canSendText || text.trim().length === 0}
            onClick={sendText}
          >
            <SendIcon className="btn-icon" /> Send
          </button>
        </div>
        {sendNote ? <p className="hint hint-error">{sendNote}</p> : null}
        {!snapshot.canSendText ? (
          <p className="hint">Reconnect to send text.</p>
        ) : (
          <p className="hint">
            Phone browsers can&rsquo;t read your clipboard automatically — copy on your phone,
            paste here, then tap Send. Up to 64 KiB of text.
          </p>
        )}
      </SectionCard>

      <SectionCard title="Send a file" icon={<FileIcon className="card-icon" />}>
        <input
          ref={fileInput}
          type="file"
          hidden
          onChange={(event) => {
            const file = event.target.files?.[0];
            if (file) sendFile(file);
            event.target.value = "";
          }}
        />
        <div className="btn-row">
          <button
            className="btn btn-lg btn-primary"
            disabled={!snapshot.canSendFile}
            onClick={() => fileInput.current?.click()}
          >
            <FileIcon className="btn-icon" /> Choose file
          </button>
        </div>
        {snapshot.incomingFile ? (
          <div className="incoming">
            <p className="row-title">
              Receiving {snapshot.incomingFile.name} ·{" "}
              {formatBytes(snapshot.incomingFile.receivedBytes)} /{" "}
              {formatBytes(snapshot.incomingFile.size)}
            </p>
            <ProgressBar
              value={snapshot.incomingFile.receivedBytes}
              total={snapshot.incomingFile.size}
            />
          </div>
        ) : null}
        {snapshot.outgoingFiles.length > 0 ? (
          <ul className="rows">
            {snapshot.outgoingFiles.map((entry) => (
              <OutgoingFileRow key={entry.transferId} entry={entry} />
            ))}
          </ul>
        ) : null}
        {fileNote ? <p className="hint hint-error">{fileNote}</p> : null}
        {!snapshot.supportsFiles ? (
          <p className="hint">The PC does not support file transfer (update the app).</p>
        ) : (
          <p className="hint">Files go directly to the PC, up to 50 MiB each.</p>
        )}
      </SectionCard>

      <SectionCard
        title="From your PC"
        icon={<ComputerIcon className="card-icon" />}
        hint="Received text lives only in this tab's memory and disappears when you close the page. Files you save from the PC go to your browser's Downloads folder."
      >
        {snapshot.clipboard.length === 0 ? (
          <p className="empty">Clipboard items the PC sends will appear here.</p>
        ) : (
          <ul className="rows">
            {snapshot.clipboard.map((entry) => (
              <li key={entry.item.id} className="row">
                <div className="row-main">
                  <p className="row-title">
                    <KindChip kind={entry.item.kind} />
                    {previewText(entry.item.text, 160)}
                  </p>
                  <p className="row-sub">
                    {formatClockTime(entry.receivedAt)} · {formatBytes(entry.item.text.length)}
                  </p>
                  <details className="row-details">
                    <summary>full text</summary>
                    <pre>{entry.item.text}</pre>
                  </details>
                </div>
                <CopyButton text={entry.item.text} />
              </li>
            ))}
          </ul>
        )}
        {snapshot.files.length === 0 ? null : (
          <>
            <h3 className="files-title">Files from the PC</h3>
            <ul className="rows">
              {snapshot.files.map((entry) => (
                <li key={entry.transferId} className="row">
                  <FileIcon className="row-icon" />
                  <div className="row-main">
                    <p className="row-title">{entry.name}</p>
                    <p className="row-sub">
                      {formatBytes(entry.size)} · {formatClockTime(entry.receivedAt)}
                    </p>
                  </div>
                  <a
                    className="btn btn-ghost"
                    href={entry.url}
                    download={entry.name}
                    title={`Download ${entry.name}`}
                  >
                    <DownloadIcon className="btn-icon" />
                    Save
                  </a>
                </li>
              ))}
            </ul>
          </>
        )}
      </SectionCard>

      <SectionCard title="Sent from this phone" icon={<PhoneIcon className="card-icon" />}>
        {snapshot.sent.length === 0 ? (
          <p className="empty">Your sent items and their delivery status will appear here.</p>
        ) : (
          <ul className="rows">
            {snapshot.sent.map((entry) => (
              <li key={entry.item.id} className="row">
                <div className="row-main">
                  <p className="row-title">
                    <KindChip kind={entry.item.kind} />
                    {previewText(entry.item.text, 120)}
                  </p>
                  <p className="row-sub">{formatClockTime(entry.sentAt)}</p>
                </div>
                <SentBadge entry={entry} />
              </li>
            ))}
          </ul>
        )}
      </SectionCard>

      <Note>
        This browser is <strong>{snapshot.deviceName}</strong> ·{" "}
        <span className="mono">{snapshot.deviceId}</span>. The PC remembers this
        browser as a trusted device until you forget it there. Received clipboard
        text stays in this tab&rsquo;s memory only; files you save go to your
        browser&rsquo;s Downloads folder. Keep this page open while you use it.
      </Note>
    </>
  );
}

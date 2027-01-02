import { useEffect, useMemo, useRef, useState } from "react";
import * as api from "../api";
import { Icon } from "../icons";
import type { PairingInfoDto, StatusDto, WebCandidateDto } from "../types";
import { ProgressBar } from "../ui";
import { countdown, errorText } from "../util";

function candidateHost(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

function candidatePort(url: string): string {
  try {
    return new URL(url).port || "80";
  } catch {
    return "47825";
  }
}

function PairingQrCard({
  pairing,
  onClose,
  onExpired,
}: {
  pairing: PairingInfoDto;
  onClose: () => void;
  onExpired: () => void;
}) {
  const expiresAt = useMemo(
    () => Date.now() + pairing.expires_in_ms,
    [pairing.uri, pairing.expires_in_ms],
  );
  const [now, setNow] = useState(Date.now());
  const [copied, setCopied] = useState<"web" | "app" | null>(null);
  const firedExpired = useRef(false);
  const [mode, setMode] = useState<"web" | "app">(pairing.web_url ? "web" : "app");
  const [candidateIndex, setCandidateIndex] = useState(0);

  // Prefer the candidate list (one entry per LAN adapter, best first) and fall
  // back to the top-level fields for older backends.
  const candidates = useMemo(() => {
    const list: WebCandidateDto[] = pairing.web_candidates?.length
      ? pairing.web_candidates
      : pairing.web_url
        ? [{ url: pairing.web_url, qr_svg: pairing.web_qr_svg }]
        : [];
    return list.filter(
      (candidate): candidate is WebCandidateDto & { qr_svg: string } => !!candidate.qr_svg,
    );
  }, [pairing.web_candidates, pairing.web_url, pairing.web_qr_svg]);

  useEffect(() => {
    setCandidateIndex(0);
  }, [pairing.uri]);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, []);

  const remaining = Math.max(0, expiresAt - now);
  useEffect(() => {
    if (remaining === 0 && !firedExpired.current) {
      firedExpired.current = true;
      onExpired();
    }
  }, [remaining, onExpired]);

  const copy = async (value: string, which: "web" | "app") => {
    try {
      await api.copyText(value);
      setCopied(which);
      window.setTimeout(() => setCopied(null), 1800);
    } catch {
      /* selectable below */
    }
  };

  if (remaining === 0) {
    return (
      <div className="pair-card expired">
        <div className="pair-expired-art" aria-hidden="true">
          <Icon name="clock" size={26} />
        </div>
        <h3>This pairing window has closed</h3>
        <p>Open a new pairing window to get a fresh one-time link.</p>
        <button className="button primary" onClick={onClose}>
          <Icon name="pair" size={16} /> Open a new window
        </button>
      </div>
    );
  }

  const expiringSoon = remaining < 30_000;
  const webAvailable = candidates.length > 0;
  const safeIndex = Math.min(candidateIndex, Math.max(0, candidates.length - 1));
  const activeCandidate = candidates[safeIndex] ?? null;
  const activeMode = mode === "web" && webAvailable ? "web" : "app";
  const activeQr = activeMode === "web" ? activeCandidate!.qr_svg : pairing.qr_svg;
  const activeUri = activeMode === "web" ? activeCandidate!.url : pairing.uri;
  const activeWebPort = activeMode === "web" ? candidatePort(activeUri) : "47825";

  return (
    <div className="pair-card">
      <div className="pair-qr">
        <img
          src={`data:image/svg+xml;utf8,${encodeURIComponent(activeQr)}`}
          alt="Pairing QR code"
          width={236}
          height={236}
        />
        <div className="pair-mode-toggle" style={{ display: "flex", gap: 8, marginTop: 10, justifyContent: "center" }}>
          <button className={`button ${activeMode === "web" ? "primary" : "ghost"}`} disabled={!webAvailable} onClick={() => setMode("web")}>
            Phone web
          </button>
          <button className={`button ${activeMode === "app" ? "primary" : "ghost"}`} onClick={() => setMode("app")}>
            App / CLI
          </button>
        </div>
      </div>
      <div className="pair-details">
        <span className="eyebrow">
          <Icon name="zap" size={12} /> Pairing window open
        </span>
        <h3>{activeMode === "web" ? "Scan with your phone camera" : "Scan with the PastePigeon app"}</h3>
        <p>
          {activeMode === "web" ? (
            <>Open this link on your phone (same Wi-Fi). It opens a local web page on this PC and pairs with a 6-digit code. The page must stay open while you use it.</>
          ) : (
            <>On the other device choose <strong>Join with pairing link</strong> and scan the QR code, or paste the link. This also works with the <span className="mono">pigeon</span> CLI.</>
          )}{" "}
          Only one device can use this link, and it expires in <strong className="mono">{countdown(remaining)}</strong>.
        </p>
        {!webAvailable && (
          <p className="muted small">The phone web link is unavailable (web server disabled or not running). You can still pair with the PastePigeon app or CLI link.</p>
        )}
        {activeMode === "web" && candidates.length > 1 && (
          <label className="field inline pair-address">
            <span>Network address</span>
            <select
              value={safeIndex}
              onChange={(e) => setCandidateIndex(Number(e.target.value))}
              aria-label="Phone web network address"
            >
              {candidates.map((candidate, index) => (
                <option key={candidate.url} value={index}>
                  {candidateHost(candidate.url)}
                  {index === 0 ? " (recommended)" : ""}
                </option>
              ))}
            </select>
          </label>
        )}
        {activeMode === "web" && (
          <p className="muted small">
            If your phone can&apos;t open the page, make sure both devices are on the same Wi-Fi
            (guest networks and AP isolation block them) and allow PastePigeon through Windows
            Firewall on TCP 47823 and TCP {activeWebPort}. The phone browser can&apos;t read its
            own clipboard automatically — paste copied text into the page to send it.
          </p>
        )}
        <div className="pair-timer">
          <ProgressBar
            value={remaining}
            max={Math.max(1, pairing.expires_in_ms)}
            tone={expiringSoon ? "warning" : "accent"}
          />
          <div className="pair-timer-meta">
            <span>One-time link</span>
            <strong className={`mono ${expiringSoon ? "warn-text" : ""}`}>
              {countdown(remaining)}
            </strong>
          </div>
        </div>
        <div className="uri-box">
          <code>{activeUri}</code>
        </div>
        <div className="pair-actions">
          <button className="button primary" onClick={() => void copy(activeUri, activeMode)}>
            {copied === activeMode ? <Icon name="check" size={16} /> : <Icon name="copy" size={16} />}
            {copied === activeMode ? "Copied" : activeMode === "web" ? "Copy web link" : "Copy app link"}
          </button>
          <button className="button ghost" onClick={onClose}>
            Close window
          </button>
        </div>
        <div className="pair-note">
          <Icon name="shield" size={17} />
          <span>
            Both screens show a 6-digit code after connecting. Approve only when the codes match exactly. Clipboard content is end-to-end encrypted and never sent through a server.
          </span>
        </div>
        <p className="muted small">
          Listening at <span className="mono">{pairing.host}</span> - devices must be on the same local network (or reachable VPN). {activeMode === "web" ? "The web page is served by this PC over plain HTTP; the pairing/data is still end-to-end encrypted inside that page." : ""}
        </p>
      </div>
    </div>
  );
}

const STEPS = [
  {
    title: "Open a pairing window",
    text: "A one-time QR code and link appear on this screen.",
    icon: "zap",
  },
  {
    title: "Scan from the other device",
    text: "A phone can use the web link; apps/CLI use the app link.",
    icon: "smartphone",
  },
  {
    title: "Compare the 6-digit code",
    text: "Approve on both devices only if the codes are identical.",
    icon: "shield",
  },
  {
    title: "Copy once, paste anywhere",
    text: "Copied text syncs automatically to trusted devices with clipboard sync on.",
    icon: "sparkles",
  },
];

export function PairView({
  status,
  refresh,
  onError,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [ttl, setTtl] = useState(300);

  const open = async () => {
    setBusy(true);
    try {
      await api.openPairing(ttl);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const close = async () => {
    setBusy(true);
    try {
      await api.closePairing();
      await refresh();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="view">
      {status.listen_error && (
        <div className="banner warning" role="alert">
          <Icon name="wifi" size={18} />
          <div>
            <strong>Not listening for connections.</strong> {status.listen_error}
          </div>
        </div>
      )}
      {status.pairing ? (
        <PairingQrCard
          pairing={status.pairing}
          onClose={() => void close()}
          onExpired={() => void refresh()}
        />
      ) : (
        <div className="pair-intro">
          <div className="pair-intro-art" aria-hidden="true">
            <Icon name="shield" size={28} />
          </div>
          <span className="eyebrow">Pairing</span>
          <h2>Pair another device</h2>
          <p>
            Open a short-lived pairing window on this PC, then scan the QR code with your phone camera for the web client, or use the app/CLI link on another device. The link is single-use and pins this PC&apos;s encryption key.
          </p>
          <div className="pair-controls">
            <label className="field inline">
              <span>Window length</span>
              <select
                value={ttl}
                onChange={(e) => setTtl(Number(e.target.value))}
              >
                <option value={120}>2 minutes</option>
                <option value={300}>5 minutes</option>
                <option value={600}>10 minutes</option>
              </select>
            </label>
            <button
              className="button primary large"
              disabled={busy || !!status.listen_error}
              onClick={() => void open()}
            >
              <Icon name="pair" size={18} /> {busy ? "Opening..." : "Open pairing window"}
            </button>
          </div>
          <div className="steps">
            {STEPS.map((step, index) => (
              <div className="step" key={step.title}>
                <span className="step-num">{index + 1}</span>
                <div>
                  <strong>{step.title}</strong>
                  <p>{step.text}</p>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as api from "../api";
import { Icon } from "../icons";
import type { NetworkCandidateDto, PairingInfoDto, StatusDto, WebCandidateDto } from "../types";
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
    const parsed = new URL(url);
    return parsed.port || (parsed.protocol === "https:" ? "443" : "80");
  } catch {
    return "47825";
  }
}

function isHttpsUrl(url: string): boolean {
  try {
    return new URL(url).protocol === "https:";
  } catch {
    return false;
  }
}

const CANDIDATE_KIND_LABELS: Record<string, string> = {
  vpn: "VPN / overlay",
  wifi: "Wi-Fi",
  wired: "Wired",
  virtual: "Virtual",
  loopback: "Loopback",
  other: "Network",
};

function candidateKindLabel(kind: string): string {
  return CANDIDATE_KIND_LABELS[kind] ?? "Network";
}

function PairingQrCard({
  pairing,
  listenPort,
  onClose,
  onExpired,
}: {
  pairing: PairingInfoDto;
  listenPort: number;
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

  // Prefer the candidate list (one entry per address, best first) and fall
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
  const far = pairing.far_from_home;
  const webAvailable = candidates.length > 0;
  const safeIndex = Math.min(candidateIndex, Math.max(0, candidates.length - 1));
  const activeCandidate = candidates[safeIndex] ?? null;
  const activeMode = mode === "web" && webAvailable ? "web" : "app";
  const activeQr = activeMode === "web" ? activeCandidate!.qr_svg : pairing.qr_svg;
  const activeUri = activeMode === "web" ? activeCandidate!.url : pairing.uri;
  const activeWebPort = activeMode === "web" ? candidatePort(activeUri) : String(listenPort);
  const httpsWeb = activeMode === "web" && isHttpsUrl(activeUri);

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
          <Icon name={far ? "globe" : "zap"} size={12} /> {far ? "Far-from-home pairing window open" : "Pairing window open"}
        </span>
        <h3>{activeMode === "web" ? "Scan with your phone camera" : "Scan with the PastePigeon app"}</h3>
        <p>
          {activeMode === "web" ? (
            far ? (
              <>Open this link on your phone — it works away from home through the address you configured. It opens the web client served by this PC and pairs with a 6-digit code. The page must stay open while you use it.</>
            ) : (
              <>Open this link on your phone (same Wi-Fi). It opens a local web page on this PC and pairs with a 6-digit code. The page must stay open while you use it.</>
            )
          ) : (
            <>On the other device choose <strong>Join with pairing link</strong> and scan the QR code, or paste the link. This also works with the <span className="mono">pigeon</span> CLI.{far ? " It connects straight to the address shown below — no relay is involved." : ""}</>
          )}{" "}
          Only one device can use this link, and it expires in <strong className="mono">{countdown(remaining)}</strong>.
        </p>
        {!webAvailable && (
          <p className="muted small">
            {far
              ? "The phone web link is unavailable (web server disabled or not running). Enable the phone web client in Settings, or pair the PastePigeon app / CLI with the app link."
              : "The phone web link is unavailable (web server disabled or not running). You can still pair with the PastePigeon app or CLI link."}
          </p>
        )}
        {activeMode === "web" && candidates.length > 1 && (
          <label className="field inline pair-address">
            <span>{far ? "Reachable web address" : "Network address"}</span>
            <select
              value={safeIndex}
              onChange={(e) => setCandidateIndex(Number(e.target.value))}
              aria-label={far ? "Reachable phone web address" : "Phone web network address"}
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
          far ? (
            <p className="muted small">
              If your phone can&apos;t open the page, check that your VPN, tunnel or port forward
              reaches this PC on TCP {activeWebPort} and keeps the same hostname for WebSockets, and
              allow PastePigeon through Windows Firewall on TCP {listenPort} and TCP{" "}
              {activeWebPort}. The phone browser can&apos;t read its own clipboard automatically —
              paste copied text into the page to send it.
            </p>
          ) : (
            <p className="muted small">
              If your phone can&apos;t open the page, make sure both devices are on the same Wi-Fi
              (guest networks and AP isolation block them) and allow PastePigeon through Windows
              Firewall on TCP {listenPort} and TCP {activeWebPort}. The phone browser can&apos;t read its
              own clipboard automatically — paste copied text into the page to send it.
            </p>
          )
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
          {far ? (
            <>
              Advertised at <span className="mono">{pairing.host}</span> — the other device needs a
              working network path to this address (a shared VPN/overlay, port forwarding, or a
              tunnel reaching this PC).{" "}
              {activeMode === "web" ? (
                httpsWeb ? (
                  "The link uses HTTPS, which also protects the web page itself from tampering on the network. "
                ) : (
                  "This link uses plain HTTP (for example over a VPN or forwarded port): an active attacker on the path could tamper with the web page. Prefer an HTTPS tunnel when you can. "
                )
              ) : null}
              Clipboard and file data stay end-to-end encrypted.
            </>
          ) : (
            <>
              Listening at <span className="mono">{pairing.host}</span> - devices must be on the same local network (or reachable VPN).{" "}
              {activeMode === "web" ? "The web page is served by this PC over plain HTTP; the pairing/data is still end-to-end encrypted inside that page." : ""}
            </>
          )}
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

type PairMode = "lan" | "far";

export function PairView({
  status,
  refresh,
  onError,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
}) {
  const [mode, setMode] = useState<PairMode>("lan");
  const [busy, setBusy] = useState(false);
  const [ttl, setTtl] = useState(300);
  const [farHost, setFarHost] = useState(status.settings.remote_host);
  const [farWebUrl, setFarWebUrl] = useState(status.settings.remote_web_url);
  const [candidates, setCandidates] = useState<NetworkCandidateDto[] | null>(null);
  const [candidatesLoading, setCandidatesLoading] = useState(false);
  const [candidatesError, setCandidatesError] = useState<string | null>(null);

  // Saved far-from-home values change after a window is opened (the backend
  // canonicalises them). Mirror them while the fields are otherwise at rest.
  useEffect(() => {
    setFarHost(status.settings.remote_host);
    setFarWebUrl(status.settings.remote_web_url);
  }, [status.settings.remote_host, status.settings.remote_web_url]);

  const loadCandidates = useCallback(async () => {
    setCandidatesLoading(true);
    setCandidatesError(null);
    try {
      setCandidates(await api.listNetworkCandidates());
    } catch (e) {
      setCandidatesError(errorText(e));
    } finally {
      setCandidatesLoading(false);
    }
  }, []);

  // Fetch the list when the far-from-home tab is opened, and again if the
  // listening socket or the phone web server changes while it is open.
  useEffect(() => {
    if (mode !== "far" || status.listen_error) return;
    void loadCandidates();
  }, [mode, status.listen_error, status.listen_port, status.web_urls.length, loadCandidates]);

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
  const openFar = async () => {
    setBusy(true);
    try {
      await api.openPairing(ttl, {
        farFromHome: true,
        remoteHost: farHost.trim(),
        remoteWebUrl: farWebUrl.trim(),
      });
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

  const applyCandidate = (candidate: NetworkCandidateDto) => {
    setFarHost(candidate.pair_addr);
    setFarWebUrl((current) => {
      const trimmed = current.trim();
      const matchesCandidate = (candidates ?? []).some(
        (other) => other.web_url !== null && other.web_url === trimmed,
      );
      // Keep a custom tunnel/DDNS URL; only fill when empty or still showing
      // one of the detected candidate URLs.
      if (trimmed === "" || matchesCandidate) return candidate.web_url ?? "";
      return current;
    });
  };

  const listening = !status.listen_error;
  const webRunning = status.web_url !== null;
  const syncPort = status.listen_port;
  const webPort = status.settings.web_port;
  const webFieldHint = webRunning
    ? `Public https:// tunnel or http(s):// VPN/forwarded address that reaches this PC's web port${webPort > 0 ? ` (TCP ${webPort})` : ""}. Leave blank to use the detected addresses.`
    : farWebUrl.trim() !== ""
      ? "The phone web client is not running, so this URL can't be used. Clear it to open a window without the phone web link, or start the web client in Settings first."
      : "The phone web client is not running. App/CLI pairing still works; enable the web client in Settings to include a phone web link.";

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
          listenPort={status.listen_port}
          onClose={() => void close()}
          onExpired={() => void refresh()}
        />
      ) : (
        <div className={`pair-intro ${mode === "far" ? "pair-intro-far" : ""}`}>
          <div className="pair-mode-tabs" role="group" aria-label="Pairing mode">
            <button
              type="button"
              className={`pair-mode-tab ${mode === "lan" ? "is-active" : ""}`}
              aria-pressed={mode === "lan"}
              onClick={() => setMode("lan")}
            >
              <Icon name="wifi" size={15} /> Same Wi-Fi
            </button>
            <button
              type="button"
              className={`pair-mode-tab ${mode === "far" ? "is-active" : ""}`}
              aria-pressed={mode === "far"}
              onClick={() => setMode("far")}
            >
              <Icon name="globe" size={16} /> Far from home
            </button>
          </div>
          {mode === "lan" ? (
            <>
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
            </>
          ) : (
            <>
              <div className="pair-intro-art far-art" aria-hidden="true">
                <Icon name="globe" size={28} />
              </div>
              <span className="eyebrow">Far from home</span>
              <h2>Pair across networks</h2>
              <p>
                For a device on a different Wi-Fi or cellular. PastePigeon runs no relay server, so
                the other device needs a network path to this PC: a shared VPN or overlay, a
                forwarded port or public address, or an HTTPS tunnel for the phone web client.
              </p>
              <div className="far-panel">
                <div className="far-guide">
                  <div className="far-guide-item">
                    <span className="far-guide-icon" aria-hidden="true">
                      <Icon name="shield" size={16} />
                    </span>
                    <div>
                      <strong>Shared VPN or overlay</strong>
                      <p>
                        Install the same VPN or overlay — Tailscale, ZeroTier, WireGuard and
                        similar — on both devices. Each gets a private address that works from
                        anywhere; pick this PC&apos;s VPN address below.
                      </p>
                    </div>
                  </div>
                  <div className="far-guide-item">
                    <span className="far-guide-icon" aria-hidden="true">
                      <Icon name="globe" size={16} />
                    </span>
                    <div>
                      <strong>Port forward + public IP or DDNS</strong>
                      <p>
                        Forward TCP {syncPort} (device sync)
                        {webPort > 0 ? ` and TCP ${webPort} (phone web client)` : ""} on your
                        router to this PC, then use your public IP or a DDNS hostname. Many ISPs
                        use CGNAT, which blocks incoming port forwards.
                      </p>
                    </div>
                  </div>
                  <div className="far-guide-item">
                    <span className="far-guide-icon" aria-hidden="true">
                      <Icon name="link" size={16} />
                    </span>
                    <div>
                      <strong>HTTPS tunnel for the phone web client</strong>
                      <p>
                        Run a tunnel such as cloudflared or ngrok that forwards an https:// URL to
                        this PC&apos;s web port{webPort > 0 ? ` (TCP ${webPort})` : ""}, then paste
                        that URL as the phone web URL. The app/CLI link can&apos;t use a web
                        tunnel; it needs a VPN or a forwarded port.
                      </p>
                    </div>
                  </div>
                </div>
                <p className="far-note">
                  <Icon name="info" size={14} />
                  <span>
                    PastePigeon can&apos;t invent a public address for you: the link below only
                    works if the address is genuinely reachable from the other device&apos;s
                    network.
                  </span>
                </p>
                <div className="far-candidates-head">
                  <div>
                    <strong>This PC&apos;s addresses</strong>
                    <span className="muted small">
                      VPN/overlay addresses are listed first. A Wi-Fi or wired address only works
                      from outside this network if you forward a port or tunnel it.
                    </span>
                  </div>
                  <button
                    type="button"
                    className="button ghost small"
                    onClick={() => void loadCandidates()}
                    disabled={candidatesLoading || !listening}
                  >
                    <Icon name="refresh" size={14} className={candidatesLoading ? "spin" : undefined} />{" "}
                    Refresh
                  </button>
                </div>
                {!listening ? (
                  <p className="muted small far-empty">
                    Fix the listening problem above to see network addresses.
                  </p>
                ) : candidatesError ? (
                  <p className="muted small far-empty" role="alert">
                    {candidatesError}
                  </p>
                ) : candidates === null ? (
                  <p className="muted small far-empty">
                    <Icon name="loader" size={14} className="spin" /> Checking network adapters…
                  </p>
                ) : (
                  <div className="far-candidates">
                    {candidates.map((candidate) => (
                      <div
                        key={`${candidate.name}-${candidate.ip}`}
                        className={`far-candidate ${candidate.recommended ? "is-recommended" : ""}`}
                      >
                        <div className="far-candidate-info">
                          <div className="far-candidate-top">
                            <strong className="mono">{candidate.ip}</strong>
                            <span className={`candidate-kind kind-${candidate.kind}`}>
                              {candidateKindLabel(candidate.kind)}
                            </span>
                            {candidate.recommended && (
                              <span className="candidate-rec">Recommended</span>
                            )}
                            {candidate.kind === "loopback" && (
                              <span className="candidate-warn">
                                Same PC only — not reachable from another device
                              </span>
                            )}
                            {candidate.kind === "virtual" && (
                              <span className="candidate-warn">
                                Usually not reachable from other devices
                              </span>
                            )}
                          </div>
                          <span className="far-candidate-meta">
                            {candidate.name} · sync{" "}
                            <span className="mono">{candidate.pair_addr}</span>
                            {candidate.web_url && (
                              <>
                                {" "}
                                · web <span className="mono">{candidate.web_url}</span>
                              </>
                            )}
                          </span>
                        </div>
                        <button
                          type="button"
                          className="button small"
                          onClick={() => applyCandidate(candidate)}
                          aria-label={`Use ${candidate.ip} (${candidateKindLabel(candidate.kind)})`}
                        >
                          Use
                        </button>
                      </div>
                    ))}
                  </div>
                )}
                <div className="far-fields">
                  <label className="field">
                    <span>This PC&apos;s reachable address (optional)</span>
                    <input
                      value={farHost}
                      placeholder={`my-pc.tailnet.ts.net:${syncPort} or 203.0.113.5:${syncPort}`}
                      spellCheck={false}
                      autoCapitalize="off"
                      autoCorrect="off"
                      onChange={(e) => setFarHost(e.target.value)}
                    />
                    <small className="field-hint">
                      Advertised to the other device as <span className="mono">hostname:port</span>.
                      Leave blank to use the best detected address (VPN/overlay first).
                    </small>
                  </label>
                  <label className="field">
                    <span>Phone web URL (optional)</span>
                    <input
                      value={farWebUrl}
                      placeholder="https://pc.example.com or http://my-pc.tailnet.ts.net:47825"
                      spellCheck={false}
                      autoCapitalize="off"
                      autoCorrect="off"
                      onChange={(e) => setFarWebUrl(e.target.value)}
                    />
                    <small className="field-hint">{webFieldHint}</small>
                  </label>
                </div>
                <div className="pair-controls far-controls">
                  <label className="field inline">
                    <span>Window length</span>
                    <select value={ttl} onChange={(e) => setTtl(Number(e.target.value))}>
                      <option value={120}>2 minutes</option>
                      <option value={300}>5 minutes</option>
                      <option value={600}>10 minutes</option>
                    </select>
                  </label>
                  <button
                    type="button"
                    className="button primary large"
                    disabled={busy || !!status.listen_error}
                    onClick={() => void openFar()}
                  >
                    <Icon name="globe" size={18} />{" "}
                    {busy ? "Opening..." : "Open far-from-home window"}
                  </button>
                </div>
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

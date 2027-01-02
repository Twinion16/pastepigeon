import { useCallback, useEffect, useMemo, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import * as api from "./api";
import type {
  HistoryDto,
  HistoryUiFilter,
  PairingInfoDto,
  PairingRequest,
  StatusDto,
  ToastPayload,
  View,
} from "./types";

type ToastItem = ToastPayload & { id: number };

const VIEW_META: Record<View, { title: string; subtitle: string }> = {
  clipboard: { title: "Clipboard", subtitle: "Everything you copy, one search away." },
  devices: { title: "Devices", subtitle: "Trusted devices and live encrypted links." },
  pair: { title: "Pair a device", subtitle: "Scan once, compare the code, stay connected." },
  settings: { title: "Settings", subtitle: "Privacy, history and this device." },
};

function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong.";
}

function relativeTime(ts: number): string {
  const diff = Date.now() - ts;
  if (diff < 45_000) return "just now";
  const mins = Math.floor(diff / 60_000);
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days} d ago`;
  return new Date(ts).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function shortId(id: string): string {
  return id.length > 12 ? `${id.slice(0, 6)}…${id.slice(-4)}` : id;
}

function countdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}

/* ------------------------------------------------------------------ icons */

function Icon({ name, size = 18 }: { name: string; size?: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (name) {
    case "clipboard":
      return (
        <svg {...common}>
          <rect x="5" y="4" width="14" height="17" rx="2.5" />
          <path d="M9 4.5V3.5h6v1M9 10h6M9 14h6M9 18h4" />
        </svg>
      );
    case "devices":
      return (
        <svg {...common}>
          <rect x="2.5" y="5" width="13" height="10" rx="1.8" />
          <path d="M6.5 19h5M9 15v4" />
          <rect x="16" y="9" width="5.5" height="10" rx="1.4" />
        </svg>
      );
    case "pair":
      return (
        <svg {...common}>
          <path d="M12 5v14M5 12h14" />
          <rect x="3.5" y="3.5" width="17" height="17" rx="4" />
        </svg>
      );
    case "settings":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="3.2" />
          <path d="M19.4 15a1.6 1.6 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.6 1.6 0 0 0-1.8-.3 1.6 1.6 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.6 1.6 0 0 0-1-1.5 1.6 1.6 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.6 1.6 0 0 0 .3-1.8 1.6 1.6 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.6 1.6 0 0 0 1.5-1 1.6 1.6 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.6 1.6 0 0 0 1.8.3H9a1.6 1.6 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.6 1.6 0 0 0 1 1.5 1.6 1.6 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.6 1.6 0 0 0-.3 1.8V9a1.6 1.6 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.6 1.6 0 0 0-1.5 1z" />
        </svg>
      );
    case "copy":
      return (
        <svg {...common}>
          <rect x="9" y="9" width="11" height="11" rx="2" />
          <path d="M5 15V6a2 2 0 0 1 2-2h9" />
        </svg>
      );
    case "pin":
      return (
        <svg {...common}>
          <path d="M9 4h6l-1 5 3.5 3v2H6.5v-2L10 9 9 4zM12 14v6" />
        </svg>
      );
    case "star":
      return (
        <svg {...common}>
          <path d="m12 3.5 2.6 5.4 5.9.8-4.3 4.1 1 5.9L12 16.9l-5.2 2.8 1-5.9L3.5 9.7l5.9-.8L12 3.5z" />
        </svg>
      );
    case "trash":
      return (
        <svg {...common}>
          <path d="M4 7h16M9.5 7V4.5h5V7M6.5 7l.8 12.5h9.4L17.5 7M10 11v5M14 11v5" />
        </svg>
      );
    case "search":
      return (
        <svg {...common}>
          <circle cx="11" cy="11" r="6.5" />
          <path d="m16 16 4.5 4.5" />
        </svg>
      );
    case "link":
      return (
        <svg {...common}>
          <path d="M10 14a4 4 0 0 0 5.6 0l3-3a4 4 0 0 0-5.6-5.6l-1.2 1.2M14 10a4 4 0 0 0-5.6 0l-3 3a4 4 0 0 0 5.6 5.6l1.2-1.2" />
        </svg>
      );
    case "code":
      return (
        <svg {...common}>
          <path d="m8 7-5 5 5 5M16 7l5 5-5 5M13.5 4.5l-3 15" />
        </svg>
      );
    case "text":
      return (
        <svg {...common}>
          <path d="M5 6h14M12 6v13M8.5 19h7" />
        </svg>
      );
    case "folder":
      return (
        <svg {...common}>
          <path d="M3.5 6.5A2 2 0 0 1 5.5 4.5h4l2 2.2h7a2 2 0 0 1 2 2v8.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V6.5z" />
        </svg>
      );
    case "send":
      return (
        <svg {...common}>
          <path d="M21 3.5 10.5 14M21 3.5l-6.5 17-4-6.5-6.5-4L21 3.5z" />
        </svg>
      );
    case "close":
      return (
        <svg {...common}>
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      );
    case "check":
      return (
        <svg {...common}>
          <path d="m4.5 12.5 5 5 10-11" />
        </svg>
      );
    case "shield":
      return (
        <svg {...common}>
          <path d="M12 3 4.5 6v6c0 4.5 3.2 7.6 7.5 9 4.3-1.4 7.5-4.5 7.5-9V6L12 3z" />
          <path d="m8.8 12.2 2.2 2.2 4.2-4.6" />
        </svg>
      );
    case "wifi":
      return (
        <svg {...common}>
          <path d="M3 9.5a13.5 13.5 0 0 1 18 0M6 13a9 9 0 0 1 12 0M9 16.4a4.5 4.5 0 0 1 6 0" />
          <circle cx="12" cy="19.5" r="0.8" fill="currentColor" />
        </svg>
      );
    default:
      return null;
  }
}

function KindIcon({ kind }: { kind: HistoryDto["kind"] }) {
  return <Icon name={kind === "link" ? "link" : kind === "code" ? "code" : "text"} size={15} />;
}

/* ---------------------------------------------------------------- toasts */

function Toasts({ items, dismiss }: { items: ToastItem[]; dismiss: (id: number) => void }) {
  return (
    <div className="toast-stack" aria-live="polite">
      {items.map((t) => (
        <div key={t.id} className={`toast toast-${t.kind}`}>
          <span className="toast-dot" />
          <span className="toast-text">{t.message}</span>
          <button className="icon-button" onClick={() => dismiss(t.id)} aria-label="Dismiss">
            <Icon name="close" size={14} />
          </button>
        </div>
      ))}
    </div>
  );
}

/* ---------------------------------------------------------- history view */

function matchesFilter(entry: HistoryDto, filter: HistoryUiFilter): boolean {
  if (filter.kind !== "all" && entry.kind !== filter.kind) return false;
  switch (filter.source) {
    case "local":
      if (entry.source !== "local") return false;
      break;
    case "remote":
      if (entry.source !== "remote") return false;
      break;
    case "pinned":
      if (!entry.pinned) return false;
      break;
    case "favorites":
      if (!entry.favorite) return false;
      break;
  }
  if (filter.collection && entry.collection !== filter.collection) return false;
  const terms = filter.query.toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length) {
    const hay = `${entry.text}\n${entry.origin_device_name}\n${entry.source_device_name ?? ""}`.toLowerCase();
    if (!terms.every((t) => hay.includes(t))) return false;
  }
  return true;
}

function HistoryCard({
  entry,
  onAction,
}: {
  entry: HistoryDto;
  onAction: (
    action: string,
    opts?: { id?: string; flag?: boolean; value?: string },
  ) => Promise<void>;
}) {
  const [editingCollection, setEditingCollection] = useState(false);
  const [collectionDraft, setCollectionDraft] = useState(entry.collection ?? "");
  const deviceLabel =
    entry.source === "remote" && entry.source_device_name
      ? `from ${entry.source_device_name}`
      : `copied on ${entry.origin_device_name}`;

  const saveCollection = async () => {
    await onAction("set_collection", { id: entry.id, value: collectionDraft.trim() });
    setEditingCollection(false);
  };

  return (
    <article className={`history-card ${entry.pinned ? "is-pinned" : ""}`}>
      <div className="history-main">
        <div className="history-meta">
          <span className={`kind-badge kind-${entry.kind}`}>
            <KindIcon kind={entry.kind} />
            {entry.kind}
          </span>
          <span className={`source-pill ${entry.source === "remote" ? "remote" : "local"}`}>
            {entry.source === "remote" ? "received" : "local"}
          </span>
          {entry.pinned && (
            <span className="flag-pill">
              <Icon name="pin" size={12} /> pinned
            </span>
          )}
          {entry.favorite && (
            <span className="flag-pill star">
              <Icon name="star" size={12} /> favourite
            </span>
          )}
          {entry.collection && (
            <span className="flag-pill collection">
              <Icon name="folder" size={12} /> {entry.collection}
            </span>
          )}
          <span className="meta-spacer" />
          <span className="meta-text">{deviceLabel}</span>
          <span className="meta-dot">·</span>
          <span className="meta-text" title={new Date(entry.received_at_ms).toLocaleString()}>
            {relativeTime(entry.received_at_ms)}
          </span>
          <span className="meta-dot">·</span>
          <span className="meta-text">{entry.byte_len.toLocaleString()} B</span>
        </div>
        <pre className="history-text">{entry.text}</pre>
        {editingCollection && (
          <form
            className="collection-form"
            onSubmit={(e) => {
              e.preventDefault();
              void saveCollection();
            }}
          >
            <input
              autoFocus
              value={collectionDraft}
              maxLength={48}
              placeholder="Collection name (empty to remove)"
              onChange={(e) => setCollectionDraft(e.target.value)}
            />
            <button type="submit" className="button small primary">
              Save
            </button>
            <button
              type="button"
              className="button small ghost"
              onClick={() => setEditingCollection(false)}
            >
              Cancel
            </button>
          </form>
        )}
      </div>
      <div className="history-actions">
        <button
          className="icon-button"
          title="Copy to clipboard"
          onClick={() => void onAction("copy", { id: entry.id })}
        >
          <Icon name="copy" />
        </button>
        <button
          className={`icon-button ${entry.pinned ? "active" : ""}`}
          title={entry.pinned ? "Unpin" : "Pin"}
          onClick={() => void onAction("pin", { id: entry.id, flag: !entry.pinned })}
        >
          <Icon name="pin" />
        </button>
        <button
          className={`icon-button ${entry.favorite ? "active star" : ""}`}
          title={entry.favorite ? "Remove favourite" : "Favourite"}
          onClick={() => void onAction("favorite", { id: entry.id, flag: !entry.favorite })}
        >
          <Icon name="star" />
        </button>
        <button
          className="icon-button"
          title="Collection"
          onClick={() => {
            setCollectionDraft(entry.collection ?? "");
            setEditingCollection((v) => !v);
          }}
        >
          <Icon name="folder" />
        </button>
        <button
          className="icon-button danger"
          title="Delete from history"
          onClick={() => void onAction("delete", { id: entry.id })}
        >
          <Icon name="trash" />
        </button>
      </div>
    </article>
  );
}

function ClipboardView({
  history,
  onAction,
  goPair,
}: {
  history: HistoryDto[];
  onAction: (
    action: string,
    opts?: { id?: string; flag?: boolean; value?: string },
  ) => Promise<void>;
  goPair: () => void;
}) {
  const [filter, setFilter] = useState<HistoryUiFilter>({
    query: "",
    kind: "all",
    source: "all",
    collection: null,
  });

  const collections = useMemo(() => {
    const names = new Set<string>();
    history.forEach((h) => h.collection && names.add(h.collection));
    return [...names].sort((a, b) => a.localeCompare(b));
  }, [history]);

  const filtered = useMemo(() => {
    const list = history.filter((h) => matchesFilter(h, filter));
    return list.sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      return b.received_at_ms - a.received_at_ms;
    });
  }, [history, filter]);

  const kinds: Array<{ key: HistoryUiFilter["kind"]; label: string }> = [
    { key: "all", label: "All types" },
    { key: "text", label: "Text" },
    { key: "link", label: "Links" },
    { key: "code", label: "Code" },
  ];
  const sources: Array<{ key: HistoryUiFilter["source"]; label: string }> = [
    { key: "all", label: "Everywhere" },
    { key: "local", label: "This PC" },
    { key: "remote", label: "Received" },
    { key: "pinned", label: "Pinned" },
    { key: "favorites", label: "Favourites" },
  ];

  return (
    <div className="view">
      <div className="toolbar">
        <div className="search-box">
          <Icon name="search" />
          <input
            type="search"
            placeholder="Search clipboard history…"
            value={filter.query}
            onChange={(e) => setFilter((f) => ({ ...f, query: e.target.value }))}
          />
          {filter.query && (
            <button
              className="icon-button"
              aria-label="Clear search"
              onClick={() => setFilter((f) => ({ ...f, query: "" }))}
            >
              <Icon name="close" size={14} />
            </button>
          )}
        </div>
        <div className="toolbar-right">
          {history.length > 0 && (
            <button
              className="button ghost"
              onClick={() => {
                if (window.confirm("Delete all history entries that are not pinned or favourite?")) {
                  void onAction("clear_unpinned");
                }
              }}
            >
              Clear unpinned
            </button>
          )}
        </div>
      </div>

      <div className="filter-row">
        <div className="chip-group" role="group" aria-label="Content type">
          {kinds.map((k) => (
            <button
              key={k.key}
              className={`chip ${filter.kind === k.key ? "selected" : ""}`}
              onClick={() => setFilter((f) => ({ ...f, kind: k.key }))}
            >
              {k.label}
            </button>
          ))}
        </div>
        <div className="chip-group" role="group" aria-label="Source">
          {sources.map((s) => (
            <button
              key={s.key}
              className={`chip ${filter.source === s.key ? "selected" : ""}`}
              onClick={() => setFilter((f) => ({ ...f, source: s.key }))}
            >
              {s.label}
            </button>
          ))}
        </div>
        {collections.length > 0 && (
          <div className="chip-group" role="group" aria-label="Collection">
            <button
              className={`chip ${filter.collection === null ? "selected" : ""}`}
              onClick={() => setFilter((f) => ({ ...f, collection: null }))}
            >
              All collections
            </button>
            {collections.map((c) => (
              <button
                key={c}
                className={`chip ${filter.collection === c ? "selected" : ""}`}
                onClick={() =>
                  setFilter((f) => ({ ...f, collection: f.collection === c ? null : c }))
                }
              >
                {c}
              </button>
            ))}
          </div>
        )}
      </div>

      {history.length === 0 ? (
        <div className="empty-state">
          <div className="empty-art">
            <Icon name="clipboard" size={34} />
          </div>
          <h3>Your clipboard history starts here</h3>
          <p>
            Copy any text on this PC and it appears here instantly. Pair a phone or another PC to
            continue where you left off — encrypted end to end.
          </p>
          <button className="button primary" onClick={goPair}>
            <Icon name="pair" size={16} /> Pair a device
          </button>
        </div>
      ) : filtered.length === 0 ? (
        <div className="empty-state compact">
          <h3>No matches</h3>
          <p>Try a different search term or clear the filters.</p>
          <button
            className="button ghost"
            onClick={() => setFilter({ query: "", kind: "all", source: "all", collection: null })}
          >
            Reset filters
          </button>
        </div>
      ) : (
        <div className="history-list">
          {filtered.map((entry) => (
            <HistoryCard key={entry.id} entry={entry} onAction={onAction} />
          ))}
        </div>
      )}
    </div>
  );
}

/* ----------------------------------------------------------- pairing view */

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
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 500);
    return () => window.clearInterval(timer);
  }, []);

  const remaining = Math.max(0, expiresAt - now);
  useEffect(() => {
    if (remaining === 0) onExpired();
  }, [remaining, onExpired]);

  const copyUri = async () => {
    try {
      // Use the native clipboard command so the copy also works without
      // browser clipboard permissions and is not captured into history.
      await api.copyText(pairing.uri);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      /* the URI stays selectable below if the clipboard is busy */
    }
  };

  if (remaining === 0) {
    return (
      <div className="pair-card expired">
        <h3>This pairing window has closed</h3>
        <p>Open a new pairing window to get a fresh one-time link.</p>
      </div>
    );
  }

  return (
    <div className="pair-card">
      <div className="pair-qr">
        <img
          src={`data:image/svg+xml;utf8,${encodeURIComponent(pairing.qr_svg)}`}
          alt="Pairing QR code"
          width={236}
          height={236}
        />
      </div>
      <div className="pair-details">
        <span className="eyebrow">Pairing window open</span>
        <h3>Scan this code with the PastePigeon app</h3>
        <p>
          On the other device choose <strong>Join with pairing link</strong> and scan the QR code,
          or paste the link. Only one device can use this link, and it expires in{" "}
          <strong className="mono">{countdown(remaining)}</strong>.
        </p>
        <div className="uri-box">
          <code>{pairing.uri}</code>
        </div>
        <div className="pair-actions">
          <button className="button primary" onClick={() => void copyUri()}>
            {copied ? <Icon name="check" size={16} /> : <Icon name="copy" size={16} />}
            {copied ? "Copied" : "Copy pairing link"}
          </button>
          <button className="button ghost" onClick={onClose}>
            Close window
          </button>
        </div>
        <div className="pair-note">
          <Icon name="shield" size={16} />
          <span>
            Both screens show a 6-digit code after connecting. Approve only when the codes match
            exactly. Clipboard content is end-to-end encrypted and never sent through a server.
          </span>
        </div>
        <p className="muted small">
          Listening at <span className="mono">{pairing.host}</span> — devices must be on the same
          local network (or reachable VPN).
        </p>
      </div>
    </div>
  );
}

function PairView({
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
        <div className="banner warning">
          <Icon name="wifi" size={18} />
          <div>
            <strong>Not listening for connections.</strong> {status.listen_error}
          </div>
        </div>
      )}
      {status.pairing ? (
        <PairingQrCard pairing={status.pairing} onClose={() => void close()} onExpired={() => void refresh()} />
      ) : (
        <div className="pair-intro">
          <div className="pair-intro-art">
            <Icon name="shield" size={28} />
          </div>
          <h2>Pair another device</h2>
          <p>
            Open a short-lived pairing window on this PC, then scan the QR code from PastePigeon on
            your phone or enter the link on another computer. The link is single-use and pins this
            PC&apos;s encryption key.
          </p>
          <div className="pair-controls">
            <label className="field inline">
              <span>Window length</span>
              <select value={ttl} onChange={(e) => setTtl(Number(e.target.value))}>
                <option value={120}>2 minutes</option>
                <option value={300}>5 minutes</option>
                <option value={600}>10 minutes</option>
              </select>
            </label>
            <button className="button primary large" disabled={busy || !!status.listen_error} onClick={() => void open()}>
              <Icon name="pair" size={18} /> {busy ? "Opening…" : "Open pairing window"}
            </button>
          </div>
          <div className="steps">
            <div className="step">
              <span className="step-num">1</span>
              <div>
                <strong>Open a pairing window</strong>
                <p>A one-time QR code and link appear on this screen.</p>
              </div>
            </div>
            <div className="step">
              <span className="step-num">2</span>
              <div>
                <strong>Scan from the other device</strong>
                <p>The other device connects directly over your local network.</p>
              </div>
            </div>
            <div className="step">
              <span className="step-num">3</span>
              <div>
                <strong>Compare the 6-digit code</strong>
                <p>Approve on both devices only if the codes are identical.</p>
              </div>
            </div>
            <div className="step">
              <span className="step-num">4</span>
              <div>
                <strong>Copy once, paste anywhere</strong>
                <p>Copied text syncs automatically to trusted devices with clipboard sync on.</p>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

/* ----------------------------------------------------------- devices view */

function DevicesView({
  status,
  refresh,
  onError,
  pushToast,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
  pushToast: (t: ToastPayload) => void;
}) {
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [connectDevice, setConnectDevice] = useState("");
  const [connectAddr, setConnectAddr] = useState("");
  const [connecting, setConnecting] = useState(false);

  const send = async () => {
    const text = draft;
    if (!text.trim()) {
      pushToast({ kind: "warning", message: "Type some text to send first." });
      return;
    }
    setSending(true);
    try {
      const peers = await api.sendText(text);
      setDraft("");
      await refresh();
      if (peers > 0) {
        pushToast({ kind: "success", message: `Sent to ${peers} connected device${peers === 1 ? "" : "s"} and saved to history.` });
      } else {
        pushToast({ kind: "info", message: "Saved to history. No trusted device is connected right now — it stays available to copy from history." });
      }
    } catch (e) {
      onError(errorText(e));
    } finally {
      setSending(false);
    }
  };

  const togglePermission = async (
    deviceId: string,
    current: { clipboard_sync: boolean; auto_apply: boolean; receive_files: boolean },
    key: "clipboard_sync" | "auto_apply" | "receive_files",
  ) => {
    try {
      await api.updatePermissions(
        deviceId,
        key === "clipboard_sync" ? !current.clipboard_sync : current.clipboard_sync,
        key === "auto_apply" ? !current.auto_apply : current.auto_apply,
        key === "receive_files" ? !current.receive_files : current.receive_files,
      );
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const pickAndSendFile = async (deviceId: string, deviceName: string) => {
    try {
      const picked = await openFileDialog({
        title: `Send a file to ${deviceName}`,
        multiple: false,
        directory: false,
      });
      if (!picked || Array.isArray(picked)) return;
      await api.sendFile(deviceId, picked);
      pushToast({
        kind: "info",
        message: `Offering ${picked.split(/[\\/]/).pop() ?? "file"} to ${deviceName}…`,
      });
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const forget = async (id: string, name: string) => {
    if (!window.confirm(`Forget "${name}"? Clipboard sync stops immediately and you will need to pair again.`)) return;
    try {
      await api.forgetDevice(id);
      await refresh();
      pushToast({ kind: "info", message: `Forgot ${name}.` });
    } catch (e) {
      onError(errorText(e));
    }
  };

  const submitConnect = async () => {
    if (!connectDevice || !connectAddr.trim()) {
      pushToast({ kind: "warning", message: "Choose a trusted device and enter its IP:port address." });
      return;
    }
    setConnecting(true);
    try {
      await api.connectTrustedDevice(connectDevice, connectAddr.trim());
      pushToast({ kind: "info", message: "Connecting… You will see a notification when the encrypted link is up." });
      setConnectAddr("");
    } catch (e) {
      onError(errorText(e));
    } finally {
      setConnecting(false);
    }
  };

  const offlineDevices = status.devices.filter((d) => !d.online);

  return (
    <div className="view">
      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>Quick send</h3>
            <p>Send text right now to every connected, trusted device — even if it looks sensitive.</p>
          </div>
        </div>
        <textarea
          className="send-box"
          rows={3}
          maxLength={64 * 1024}
          placeholder="Paste or type text to send to your devices…"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <div className="panel-foot">
          <span className="muted small">
            {status.peers.length === 0
              ? "No devices connected. It will still be saved to history."
              : `${status.peers.length} device${status.peers.length === 1 ? "" : "s"} connected.`}
          </span>
          <button className="button primary" disabled={sending} onClick={() => void send()}>
            <Icon name="send" size={16} /> {sending ? "Sending…" : "Send"}
          </button>
        </div>
      </section>

      <section className="section">
        <h3 className="section-title">Trusted devices</h3>
        {status.devices.length === 0 ? (
          <div className="empty-state compact">
            <h3>No trusted devices yet</h3>
            <p>Open a pairing window and scan it from your phone or another computer.</p>
          </div>
        ) : (
          <div className="device-grid">
            {status.devices.map((d) => {
              const peer = status.peers.find((p) => p.device_id === d.device_id);
              return (
              <div key={d.device_id} className="device-card">
                <div className="device-head">
                  <div className="device-avatar" data-platform={d.platform}>
                    {d.name.slice(0, 1).toUpperCase()}
                  </div>
                  <div className="device-title">
                    <div className="device-name-row">
                      <strong>{d.name}</strong>
                      <span className="platform-tag">{d.platform}</span>
                      {d.online ? (
                        <span className="online-pill">
                          <span className="pulse" /> connected
                        </span>
                      ) : (
                        <span className="offline-pill">offline</span>
                      )}
                    </div>
                    <span className="device-id mono" title={d.device_id}>
                      {shortId(d.device_id)}
                    </span>
                  </div>
                </div>
                <div className="permission-list">
                  <label className="toggle-row">
                    <div>
                      <span>Clipboard sync</span>
                      <small>Exchange copied text and links with this device</small>
                    </div>
                    <input
                      type="checkbox"
                      checked={d.permissions.clipboard_sync}
                      onChange={() => void togglePermission(d.device_id, d.permissions, "clipboard_sync")}
                    />
                  </label>
                  <label className="toggle-row">
                    <div>
                      <span>Auto-apply received items</span>
                      <small>Put text received from this device straight onto the clipboard</small>
                    </div>
                    <input
                      type="checkbox"
                      checked={d.permissions.auto_apply}
                      onChange={() => void togglePermission(d.device_id, d.permissions, "auto_apply")}
                    />
                  </label>
                  <label className="toggle-row">
                    <div>
                      <span>File transfer</span>
                      <small>
                        Accept files from this device (up to 50 MiB), saved to the received folder
                        after size and BLAKE3 verification
                      </small>
                    </div>
                    <input
                      type="checkbox"
                      checked={d.permissions.receive_files}
                      onChange={() => void togglePermission(d.device_id, d.permissions, "receive_files")}
                    />
                  </label>
                </div>
                <div className="device-foot">
                  <span className="muted small">Paired {new Date(d.paired_at_ms).toLocaleDateString()}</span>
                  <div className="device-actions">
                    {d.online && peer?.supports_files && (
                      <button
                        className="button small"
                        disabled={peer.sending_file}
                        onClick={() => void pickAndSendFile(d.device_id, d.name)}
                      >
                        <Icon name="folder" size={14} /> {peer.sending_file ? "Sending…" : "Send file…"}
                      </button>
                    )}
                    <button className="button danger-ghost small" onClick={() => void forget(d.device_id, d.name)}>
                      Forget
                    </button>
                  </div>
                </div>
                {d.online && peer && !peer.supports_files && (
                  <p className="muted small device-note">
                    This device&rsquo;s version doesn&rsquo;t support file transfer yet.
                  </p>
                )}
              </div>
              );
            })}
          </div>
        )}
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>Connect to a trusted device</h3>
            <p>
              If the other device runs a PastePigeon host (for example the CLI node on another PC),
              connect to it without pairing again. Both devices must already trust each other. A
              successful address is remembered and redialled automatically when auto-reconnect is
              on.
            </p>
          </div>
        </div>
        <div className="connect-row">
          <label className="field">
            <span>Trusted device</span>
            <select value={connectDevice} onChange={(e) => setConnectDevice(e.target.value)}>
              <option value="">Select a device…</option>
              {offlineDevices.map((d) => (
                <option key={d.device_id} value={d.device_id}>
                  {d.name} ({d.platform}) — {shortId(d.device_id)}
                </option>
              ))}
            </select>
          </label>
          <label className="field grow">
            <span>Address (IP:port)</span>
            <input
              placeholder="192.168.1.25:47823"
              value={connectAddr}
              onChange={(e) => setConnectAddr(e.target.value)}
            />
          </label>
          <button className="button primary" disabled={connecting} onClick={() => void submitConnect()}>
            {connecting ? "Starting…" : "Connect"}
          </button>
        </div>
      </section>
    </div>
  );
}

/* ---------------------------------------------------------- settings view */

function SettingsView({
  status,
  refresh,
  onError,
  pushToast,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
  pushToast: (t: ToastPayload) => void;
}) {
  const [name, setName] = useState(status.device_name);
  const [savingName, setSavingName] = useState(false);

  useEffect(() => {
    setName(status.device_name);
  }, [status.device_name]);

  const saveName = async () => {
    if (!name.trim()) {
      pushToast({ kind: "warning", message: "Device name cannot be empty." });
      return;
    }
    setSavingName(true);
    try {
      await api.updateProfile(name.trim());
      await refresh();
      pushToast({ kind: "success", message: "Device name updated." });
    } catch (e) {
      onError(errorText(e));
    } finally {
      setSavingName(false);
    }
  };

  const setPolicy = async (policy: "block" | "allow") => {
    try {
      await api.setSettings(policy, status.settings.retention_days);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setRetention = async (days: number) => {
    try {
      await api.setSettings(status.settings.sensitive_policy, days);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setPaused = async (paused: boolean) => {
    try {
      await api.setSyncPaused(paused);
      await refresh();
      pushToast({
        kind: paused ? "info" : "success",
        message: paused ? "Clipboard sync paused." : "Clipboard sync resumed.",
      });
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setReconnect = async (enabled: boolean) => {
    try {
      await api.setAutoReconnect(enabled);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setDiscovery = async (enabled: boolean) => {
    try {
      await api.setLanDiscovery(enabled);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setAutostart = async (enabled: boolean) => {
    try {
      await api.setAutostart(enabled);
      await refresh();
      pushToast({
        kind: "success",
        message: enabled
          ? "PastePigeon will start hidden in the tray when you sign in."
          : "PastePigeon will no longer start when you sign in.",
      });
    } catch (e) {
      onError(errorText(e));
    }
  };

  const openReceived = async () => {
    try {
      await api.openReceivedFolder();
    } catch (e) {
      onError(errorText(e));
    }
  };

  return (
    <div className="view settings-view">
      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>This device</h3>
            <p>The name trusted devices see when you pair and sync.</p>
          </div>
        </div>
        <div className="inline-form">
          <label className="field grow">
            <span>Device name</span>
            <input value={name} maxLength={64} onChange={(e) => setName(e.target.value)} />
          </label>
          <button className="button primary" disabled={savingName || name.trim() === status.device_name} onClick={() => void saveName()}>
            {savingName ? "Saving…" : "Save name"}
          </button>
        </div>
        <dl className="info-list">
          <div>
            <dt>Device ID</dt>
            <dd className="mono">{status.device_id}</dd>
          </div>
          <div>
            <dt>Platform</dt>
            <dd>{status.platform}</dd>
          </div>
          <div>
            <dt>Listening</dt>
            <dd className="mono">{status.listen_addr ?? "not listening"}</dd>
          </div>
          <div>
            <dt>Protocol</dt>
            <dd className="mono">{status.protocol}</dd>
          </div>
          <div>
            <dt>Data folder</dt>
            <dd className="mono small wrap">{status.data_dir}</dd>
          </div>
        </dl>
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>Startup</h3>
            <p>
              Keep sync running from the moment you sign in. This writes a per-user entry for the
              current executable under Windows&rsquo; startup apps; no administrator rights are
              needed.
            </p>
          </div>
        </div>
        <div className="permission-list">
          <label className="toggle-row">
            <div>
              <span>Start PastePigeon when I sign in</span>
              <small>
                Launches hidden in the tray, so no window pops up. Move the app and turn this off
                and on again to refresh the stored path.
              </small>
            </div>
            <input
              type="checkbox"
              checked={status.settings.autostart}
              onChange={() => void setAutostart(!status.settings.autostart)}
            />
          </label>
        </div>
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>File transfer</h3>
            <p>
              Files from trusted devices (up to 50 MiB each) travel over the same encrypted link.
              The name is sanitised, the size and BLAKE3 checksum are verified, and only then is
              the file saved. Incoming files are never added to clipboard history.
            </p>
          </div>
          <button className="button" onClick={() => void openReceived()}>
            <Icon name="folder" size={16} /> Open received folder
          </button>
        </div>
        <dl className="info-list">
          <div>
            <dt>Received files</dt>
            <dd className="mono small wrap">{status.received_dir}</dd>
          </div>
        </dl>
        <p className="muted small">
          Whether a device may send you files is controlled by the <em>File transfer</em> toggle on
          its card in the Devices tab. Received files are stored unencrypted, like anything else
          you save to disk.
        </p>
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>Clipboard sync</h3>
            <p>
              Control automatic capture and connections. Quick send and local history keep working
              while sync is paused.
            </p>
          </div>
        </div>
        <div className="permission-list">
          <label className="toggle-row">
            <div>
              <span>Pause clipboard sync</span>
              <small>
                Copies on this PC are not captured or sent, and received items are saved to history
                without replacing the clipboard.
              </small>
            </div>
            <input
              type="checkbox"
              checked={status.settings.sync_paused}
              onChange={() => void setPaused(!status.settings.sync_paused)}
            />
          </label>
          <label className="toggle-row">
            <div>
              <span>Auto-reconnect to trusted devices</span>
              <small>
                Quietly connect to offline trusted devices using their remembered address or a LAN
                discovery answer. Turn off to connect only manually from the Devices tab.
              </small>
            </div>
            <input
              type="checkbox"
              checked={status.settings.auto_reconnect}
              onChange={() => void setReconnect(!status.settings.auto_reconnect)}
            />
          </label>
          <label className="toggle-row">
            <div>
              <span>Discover devices on the local network</span>
              <small>
                Answer discovery probes and look for trusted devices on your LAN. Probes carry no
                clipboard data; announcements only share this PC&rsquo;s device ID, name and listen
                port, and connections still require the paired encryption keys.
              </small>
            </div>
            <input
              type="checkbox"
              checked={status.settings.lan_discovery}
              onChange={() => void setDiscovery(!status.settings.lan_discovery)}
            />
          </label>
        </div>
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>Sensitive content</h3>
            <p>
              PastePigeon scans clipboard text on this device for passwords, one-time codes, API
              keys, private keys and card numbers. This is a best-effort guard, not a guarantee.
            </p>
          </div>
        </div>
        <div className="radio-cards">
          <label className={`radio-card ${status.settings.sensitive_policy === "block" ? "selected" : ""}`}>
            <input
              type="radio"
              name="sensitive-policy"
              checked={status.settings.sensitive_policy === "block"}
              onChange={() => void setPolicy("block")}
            />
            <div>
              <strong>Block automatically (recommended)</strong>
              <p>
                Flagged text is not saved to history, not synced and never replaces a remote
                clipboard. You can still share it with <em>Quick send</em>.
              </p>
            </div>
          </label>
          <label className={`radio-card ${status.settings.sensitive_policy === "allow" ? "selected" : ""}`}>
            <input
              type="radio"
              name="sensitive-policy"
              checked={status.settings.sensitive_policy === "allow"}
              onChange={() => void setPolicy("allow")}
            />
            <div>
              <strong>Allow automatic sync</strong>
              <p>Flagged text is treated like any other clipboard item and synced to trusted devices.</p>
            </div>
          </label>
        </div>
      </section>

      <section className="panel">
        <div className="panel-head">
          <div>
            <h3>History retention</h3>
            <p>Older unpinned, non-favourite entries are removed automatically. Pinned entries stay.</p>
          </div>
          <label className="field inline">
            <select
              value={status.settings.retention_days}
              onChange={(e) => void setRetention(Number(e.target.value))}
            >
              <option value={0}>Keep forever</option>
              <option value={7}>7 days</option>
              <option value={30}>30 days</option>
              <option value={90}>90 days</option>
            </select>
          </label>
        </div>
        <p className="muted small">
          Clipboard history is stored only on this device and is never uploaded anywhere. History is
          not encrypted at rest yet — protect your Windows account and disk encryption.
        </p>
      </section>

      <section className="about-card">
        <div>
          <strong>PastePigeon</strong> <span className="muted">v{status.version}</span>
          <p>One clipboard. All your devices. Open source under the MIT licence.</p>
        </div>
      </section>
    </div>
  );
}

/* -------------------------------------------------------- pairing modal */

function PairingModal({
  request,
  onRespond,
}: {
  request: PairingRequest;
  onRespond: (approve: boolean) => void;
}) {
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="pairing-title">
      <div className="modal">
        <span className="eyebrow">New device wants to pair</span>
        <h2 id="pairing-title">{request.peer_name}</h2>
        <p className="muted">
          {request.peer_platform} · <span className="mono">{shortId(request.peer_device_id)}</span>
        </p>
        <p className="modal-lead">Make sure the other device shows this exact code:</p>
        <div className="sas-display" aria-label={`Verification code ${request.sas}`}>
          {request.sas.split("").map((digit, i) => (
            <span key={i} className={`sas-digit ${i === 3 ? "gap" : ""}`}>
              {digit}
            </span>
          ))}
        </div>
        <p className="modal-warning">
          Only approve if both screens show the same six digits. A mismatch can mean someone is
          intercepting the connection.
        </p>
        <div className="modal-actions">
          <button className="button ghost" onClick={() => onRespond(false)}>
            Decline
          </button>
          <button className="button primary" onClick={() => onRespond(true)}>
            <Icon name="check" size={16} /> Codes match — approve
          </button>
        </div>
      </div>
    </div>
  );
}

/* -------------------------------------------------------------------- app */

export default function App() {
  const [status, setStatus] = useState<StatusDto | null>(null);
  const [history, setHistory] = useState<HistoryDto[]>([]);
  const [view, setView] = useState<View>("clipboard");
  const [pairingRequest, setPairingRequest] = useState<PairingRequest | null>(null);
  const [toasts, setToasts] = useState<ToastItem[]>([]);
  const [fatal, setFatal] = useState<string | null>(null);

  const pushToast = useCallback((toast: ToastPayload) => {
    const id = Date.now() + Math.random();
    setToasts((prev) => [...prev.slice(-3), { ...toast, id }]);
    window.setTimeout(() => setToasts((prev) => prev.filter((t) => t.id !== id)), 5200);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const [s, h] = await Promise.all([api.getStatus(), api.getHistory()]);
      setStatus(s);
      setHistory(h);
      setFatal(null);
    } catch (e) {
      setFatal(errorText(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    const poll = window.setInterval(() => void refresh(), 4000);
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    void (async () => {
      try {
        const u1 = await listen("refresh", () => void refresh());
        const u2 = await listen<ToastPayload>("toast", (e) => pushToast(e.payload));
        const u3 = await listen<PairingRequest>("pairing-request", (e) => setPairingRequest(e.payload));
        const u4 = await listen<number>("pairing-request-resolved", (e) =>
          setPairingRequest((prev) => (prev && prev.id === e.payload ? null : prev)),
        );
        const u5 = await listen<string>("navigate", (e) => {
          const target = e.payload;
          if (target === "clipboard" || target === "devices" || target === "pair" || target === "settings") {
            setView(target);
          }
        });
        if (disposed) {
          u1();
          u2();
          u3();
          u4();
          u5();
        } else {
          unlisteners.push(u1, u2, u3, u4, u5);
        }
      } catch {
        /* events are only available inside the Tauri webview */
      }
    })();
    return () => {
      disposed = true;
      window.clearInterval(poll);
      unlisteners.forEach((u) => u());
    };
  }, [refresh, pushToast]);

  const onError = useCallback(
    (message: string) => pushToast({ kind: "error", message }),
    [pushToast],
  );

  const setPaused = useCallback(
    async (paused: boolean) => {
      try {
        await api.setSyncPaused(paused);
        await refresh();
        pushToast({
          kind: paused ? "info" : "success",
          message: paused ? "Clipboard sync paused." : "Clipboard sync resumed.",
        });
      } catch (e) {
        onError(errorText(e));
      }
    },
    [onError, pushToast, refresh],
  );

  const onHistoryAction = useCallback(
    async (
      action: string,
      opts: { id?: string; flag?: boolean; value?: string } = {},
    ) => {
      try {
        const s = await api.historyAction(action, opts);
        setStatus(s);
        const h = await api.getHistory();
        setHistory(h);
        if (action === "copy") pushToast({ kind: "success", message: "Copied to clipboard." });
      } catch (e) {
        onError(errorText(e));
      }
    },
    [onError, pushToast],
  );

  const respond = async (approve: boolean) => {
    if (!pairingRequest) return;
    const request = pairingRequest;
    setPairingRequest(null);
    try {
      await api.respondPairing(request.id, approve);
    } catch (e) {
      onError(errorText(e));
    }
  };

  if (!status) {
    return (
      <div className="loading-screen">
        <div className="brand-mark large">
          <Icon name="clipboard" size={28} />
        </div>
        {fatal ? (
          <>
            <h2>PastePigeon could not load</h2>
            <p className="muted">{fatal}</p>
          </>
        ) : (
          <p className="muted">Opening PastePigeon…</p>
        )}
      </div>
    );
  }

  const meta = VIEW_META[view];
  const connected = status.peers.length > 0;

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">
            <Icon name="clipboard" size={20} />
          </div>
          <div className="brand-text">
            <strong>PastePigeon</strong>
            <span>One clipboard. All your devices.</span>
          </div>
        </div>

        <nav className="nav">
          <button className={`nav-item ${view === "clipboard" ? "active" : ""}`} onClick={() => setView("clipboard")}>
            <Icon name="clipboard" />
            <span>Clipboard</span>
            {history.length > 0 && <span className="nav-count">{history.length}</span>}
          </button>
          <button className={`nav-item ${view === "devices" ? "active" : ""}`} onClick={() => setView("devices")}>
            <Icon name="devices" />
            <span>Devices</span>
            {connected && <span className="nav-dot" title="A device is connected" />}
          </button>
          <button className={`nav-item ${view === "pair" ? "active" : ""}`} onClick={() => setView("pair")}>
            <Icon name="pair" />
            <span>Pair device</span>
          </button>
          <button className={`nav-item ${view === "settings" ? "active" : ""}`} onClick={() => setView("settings")}>
            <Icon name="settings" />
            <span>Settings</span>
          </button>
        </nav>

        <div className="sidebar-foot">
          <div className="this-device">
            <div className="this-device-avatar">{status.device_name.slice(0, 1).toUpperCase()}</div>
            <div className="this-device-text">
              <strong title={status.device_name}>{status.device_name}</strong>
              <span className="mono" title={status.device_id}>
                {shortId(status.device_id)}
              </span>
            </div>
          </div>
          <div
            className={`listen-status ${
              status.listen_error
                ? "error"
                : status.settings.sync_paused
                  ? "paused"
                  : connected
                    ? "connected"
                    : "idle"
            }`}
          >
            <span className="status-dot" />
            {status.listen_error
              ? "Not listening"
              : status.settings.sync_paused
                ? "Sync paused"
                : connected
                  ? `${status.peers.length} device${status.peers.length === 1 ? "" : "s"} connected`
                  : status.listen_addr
                    ? "Ready for trusted devices"
                    : "Starting…"}
          </div>
        </div>
      </aside>

      <main className="content">
        <header className="page-head">
          <div>
            <h1>{meta.title}</h1>
            <p>{meta.subtitle}</p>
          </div>
          {view !== "pair" && (
            <button className="button primary" onClick={() => setView("pair")}>
              <Icon name="pair" size={16} /> Pair a device
            </button>
          )}
        </header>

        {status.settings.sync_paused && (
          <div className="banner warning sync-banner" role="status">
            <span>
              <strong>Clipboard sync is paused.</strong> Copies on this PC are not captured or sent,
              and incoming items are saved to history only.
            </span>
            <button className="button small" onClick={() => void setPaused(false)}>
              Resume sync
            </button>
          </div>
        )}

        {view === "clipboard" && (
          <ClipboardView history={history} onAction={onHistoryAction} goPair={() => setView("pair")} />
        )}
        {view === "devices" && (
          <DevicesView status={status} refresh={refresh} onError={onError} pushToast={pushToast} />
        )}
        {view === "pair" && <PairView status={status} refresh={refresh} onError={onError} />}
        {view === "settings" && (
          <SettingsView status={status} refresh={refresh} onError={onError} pushToast={pushToast} />
        )}
      </main>

      {pairingRequest && <PairingModal request={pairingRequest} onRespond={(approve) => void respond(approve)} />}
      <Toasts items={toasts} dismiss={(id) => setToasts((prev) => prev.filter((t) => t.id !== id))} />
    </div>
  );
}

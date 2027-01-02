import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import * as api from "./api";
import { CommandPalette } from "./CommandPalette";
import { DropOverlay, type DragState } from "./DropOverlay";
import { Icon } from "./icons";
import type {
  HistoryDto,
  PairingRequest,
  PeerDto,
  StatusDto,
  ThemePref,
  ToastPayload,
  TransferProgressEvent,
  View,
} from "./types";
import { Toasts, TransferDock, type ToastItem, type TransferRow } from "./ui";
import {
  eligibleFileTargets,
  errorText,
  fileName,
  isTerminalPhase,
  shortId,
} from "./util";
import { checkForUpdate, type UpdateInfo } from "./update";
import { ClipboardView } from "./views/ClipboardView";
import { DevicesView } from "./views/DevicesView";
import { PairView } from "./views/PairView";
import { SettingsView } from "./views/SettingsView";

const VIEW_META: Record<View, { title: string; subtitle: string }> = {
  clipboard: { title: "Clipboard", subtitle: "Everything you copy, one search away." },
  devices: { title: "Devices", subtitle: "Trusted devices, live encrypted links and file transfer." },
  pair: { title: "Pair a device", subtitle: "Scan once, compare the code, stay connected." },
  settings: { title: "Settings", subtitle: "Privacy, history, appearance and this device." },
};

const IDLE_DRAG: DragState = { active: false, targetId: null, count: 0 };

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
        <div className="modal-art" aria-hidden="true">
          <Icon name="shield" size={22} />
        </div>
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
  const [transfers, setTransfers] = useState<TransferRow[]>([]);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [theme, setTheme] = useState<ThemePref>("system");
  const [receivedTick, setReceivedTick] = useState(0);
  const [drag, setDrag] = useState<DragState>(IDLE_DRAG);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [updateChecking, setUpdateChecking] = useState(false);

  const pushToast = useCallback((toast: ToastPayload) => {
    const id = Date.now() + Math.random();
    setToasts((prev) => [...prev.slice(-3), { ...toast, id }]);
    window.setTimeout(() => setToasts((prev) => prev.filter((t) => t.id !== id)), 5200);
  }, []);

  const onError = useCallback(
    (message: string) => pushToast({ kind: "error", message }),
    [pushToast],
  );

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

  const runUpdateCheck = useCallback(async (quiet: boolean) => {
    if (!status?.version) return;
    setUpdateChecking(true);
    setUpdateError(null);
    try {
      const info = await checkForUpdate(status.version);
      setUpdateInfo(info);
      if (!quiet) {
        pushToast({
          kind: info.hasUpdate ? "info" : "success",
          message: info.hasUpdate
            ? `Update available: v${info.latest} (you have v${info.current}).`
            : `PastePigeon is up to date (v${info.current}).`,
        });
      }
    } catch (e) {
      const message = errorText(e);
      setUpdateError(message);
      if (!quiet) pushToast({ kind: "warning", message: `Couldn't check for updates: ${message}` });
    } finally {
      setUpdateChecking(false);
    }
  }, [pushToast, status?.version]);

  /* ------------------------------------------------------------ theme */

  // The backend `settings.json` is the single source of truth so the chosen
  // theme survives reinstalls and is shared by every window.
  const savedTheme = status?.settings.theme;
  useEffect(() => {
    if (savedTheme) setTheme(savedTheme);
  }, [savedTheme]);

  useEffect(() => {
    const root = document.documentElement;
    if (theme === "system") delete root.dataset.theme;
    else root.dataset.theme = theme;
  }, [theme]);

  const changeTheme = useCallback(
    async (next: ThemePref) => {
      const previous = theme;
      if (next === previous) return;
      setTheme(next);
      try {
        const updated = await api.setTheme(next);
        setStatus(updated);
        setTheme(updated.settings.theme);
      } catch (e) {
        setTheme(previous);
        onError(errorText(e));
      }
    },
    [theme, onError],
  );

  /* -------------------------------------------------- transfer progress */

  const transferTimers = useRef<number[]>([]);
  useEffect(
    () => () => {
      transferTimers.current.forEach((id) => window.clearTimeout(id));
    },
    [],
  );

  const handleTransferProgress = useCallback((event: TransferProgressEvent) => {
    const key = `${event.direction}:${event.transfer_id}`;
    const row: TransferRow = { ...event, key, updatedAt: Date.now() };
    setTransfers((prev) => [...prev.filter((t) => t.key !== key), row].slice(-4));
    if (event.phase === "done" && event.direction === "receive") {
      setReceivedTick((tick) => tick + 1);
    }
    if (isTerminalPhase(event.phase)) {
      const delay = event.phase === "failed" ? 5200 : 2800;
      const timer = window.setTimeout(() => {
        setTransfers((prev) => prev.filter((t) => t.key !== key));
      }, delay);
      transferTimers.current.push(timer);
    }
  }, []);

  const dismissTransfer = useCallback((key: string) => {
    setTransfers((prev) => prev.filter((t) => t.key !== key));
  }, []);

  const didAutoUpdateCheck = useRef(false);
  useEffect(() => {
    if (!status?.version || didAutoUpdateCheck.current) return;
    didAutoUpdateCheck.current = true;
    void runUpdateCheck(true);
  }, [runUpdateCheck, status?.version]);

  /* ------------------------------------------- backend events + polling */

  useEffect(() => {
    void refresh();
    const poll = window.setInterval(() => void refresh(), 4000);
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    void (async () => {
      try {
        const u1 = await listen("refresh", () => void refresh());
        const u2 = await listen<ToastPayload>("toast", (e) => pushToast(e.payload));
        const u3 = await listen<PairingRequest>("pairing-request", (e) =>
          setPairingRequest(e.payload),
        );
        const u4 = await listen<number>("pairing-request-resolved", (e) =>
          setPairingRequest((prev) => (prev && prev.id === e.payload ? null : prev)),
        );
        const u5 = await listen<string>("navigate", (e) => {
          const target = e.payload;
          if (
            target === "clipboard" ||
            target === "devices" ||
            target === "pair" ||
            target === "settings"
          ) {
            setView(target);
          }
        });
        const u6 = await listen<TransferProgressEvent>("transfer-progress", (e) =>
          handleTransferProgress(e.payload),
        );
        if (disposed) {
          u1();
          u2();
          u3();
          u4();
          u5();
          u6();
        } else {
          unlisteners.push(u1, u2, u3, u4, u5, u6);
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
  }, [refresh, pushToast, handleTransferProgress]);

  /* ------------------------------------------------ command palette key */

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  /* --------------------------------------------- global drag & drop send */

  const eligiblePeers = useMemo(
    () => (status ? eligibleFileTargets(status.peers) : []),
    [status],
  );

  const dropCtx = useRef<{
    peers: PeerDto[];
    send: (deviceId: string, path: string, count: number) => void;
    toast: (toast: ToastPayload) => void;
  }>({ peers: [], send: () => {}, toast: () => {} });

  const sendDroppedFile = useCallback(
    async (deviceId: string, path: string, count: number) => {
      const peer = dropCtx.current.peers.find((p) => p.device_id === deviceId);
      const name = peer?.name ?? "device";
      try {
        await api.sendFile(deviceId, path);
        pushToast({ kind: "info", message: `Offering ${fileName(path)} to ${name}…` });
        if (count > 1) {
          pushToast({
            kind: "info",
            message: `Only ${fileName(path)} was sent — drop files one at a time.`,
          });
        }
        await refresh();
      } catch (e) {
        onError(errorText(e));
      }
    },
    [onError, pushToast, refresh],
  );

  useEffect(() => {
    dropCtx.current = {
      peers: eligiblePeers,
      send: (deviceId, path, count) => void sendDroppedFile(deviceId, path, count),
      toast: pushToast,
    };
  });

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;

    // Tauri reports drag positions in physical pixels relative to the webview.
    const toLogical = (position: { x: number; y: number }) => {
      const dpr = window.devicePixelRatio || 1;
      return { x: position.x / dpr, y: position.y / dpr };
    };
    // The overlay uses `pointer-events: none` (except device chips) so the
    // browser sees whatever device chip or device card is under the cursor.
    const resolveTarget = (x: number, y: number): string | null => {
      const peers = dropCtx.current.peers;
      if (peers.length === 0) return null;
      const el = document.elementFromPoint(x, y);
      const holder = el?.closest("[data-drop-device]");
      const id = holder?.getAttribute("data-drop-device") ?? null;
      return id && peers.some((p) => p.device_id === id) ? id : null;
    };

    void (async () => {
      try {
        const stop = await getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === "enter") {
            const pos = toLogical(payload.position);
            setDrag({
              active: true,
              targetId: resolveTarget(pos.x, pos.y),
              count: payload.paths.length,
            });
          } else if (payload.type === "over") {
            const pos = toLogical(payload.position);
            const targetId = resolveTarget(pos.x, pos.y);
            setDrag((prev) =>
              prev.active && prev.targetId !== targetId ? { ...prev, targetId } : prev,
            );
          } else if (payload.type === "drop") {
            const pos = toLogical(payload.position);
            const peers = dropCtx.current.peers;
            const target =
              resolveTarget(pos.x, pos.y) ?? (peers.length === 1 ? peers[0].device_id : null);
            setDrag(IDLE_DRAG);
            const first = payload.paths[0];
            if (target && first) {
              dropCtx.current.send(target, first, payload.paths.length);
            } else if (peers.length === 0) {
              dropCtx.current.toast({
                kind: "warning",
                message: "No connected device can receive files right now.",
              });
            } else {
              dropCtx.current.toast({
                kind: "warning",
                message: "Drop the file onto a device chip to send it.",
              });
            }
          } else {
            setDrag(IDLE_DRAG);
          }
        });
        if (disposed) stop();
        else unlisten = stop;
      } catch {
        /* drag & drop events are only available inside the Tauri webview */
      }
    })();

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  /* ---------------------------------------------------------- callbacks */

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

  const onCopyHistory = useCallback(
    (entry: HistoryDto) => onHistoryAction("copy", { id: entry.id }),
    [onHistoryAction],
  );

  const onSendHistory = useCallback(
    async (entry: HistoryDto) => {
      try {
        const queued = await api.sendHistoryItem(entry.id);
        if (queued > 0) {
          pushToast({
            kind: "success",
            message: `Sent to ${queued} connected device${queued === 1 ? "" : "s"}.`,
          });
        } else {
          pushToast({
            kind: "info",
            message: "No connected device has clipboard sync on — nothing was sent.",
          });
        }
      } catch (e) {
        onError(errorText(e));
      }
    },
    [onError, pushToast],
  );

  const openReceived = useCallback(async () => {
    try {
      await api.openReceivedFolder();
    } catch (e) {
      onError(errorText(e));
    }
  }, [onError]);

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

  /* -------------------------------------------------------------- render */

  if (!status) {
    return (
      <div className="loading-screen">
        <div className="brand-mark large">
          <Icon name="clipboard" size={30} />
        </div>
        {fatal ? (
          <div className="loading-card">
            <h2>PastePigeon could not load</h2>
            <p className="muted">{fatal}</p>
            <button className="button" onClick={() => void refresh()}>
              <Icon name="refresh" size={15} /> Try again
            </button>
          </div>
        ) : (
          <>
            <strong className="loading-title">PastePigeon</strong>
            <p className="muted">Opening your clipboard…</p>
          </>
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

        <button
          className="cmd-trigger"
          onClick={() => setPaletteOpen(true)}
          title="Quick actions (Ctrl+K)"
          aria-label="Open quick actions"
        >
          <Icon name="search" size={15} />
          <span>Quick actions…</span>
          <kbd>Ctrl K</kbd>
        </button>

        <div className="nav-label">Workspace</div>
        <nav className="nav" aria-label="Main">
          <button
            className={`nav-item ${view === "clipboard" ? "active" : ""}`}
            aria-current={view === "clipboard" ? "page" : undefined}
            onClick={() => setView("clipboard")}
          >
            <Icon name="clipboard" />
            <span>Clipboard</span>
            {history.length > 0 && <span className="nav-count">{history.length}</span>}
          </button>
          <button
            className={`nav-item ${view === "devices" ? "active" : ""}`}
            aria-current={view === "devices" ? "page" : undefined}
            onClick={() => setView("devices")}
          >
            <Icon name="devices" />
            <span>Devices</span>
            {connected && <span className="nav-dot" title="A device is connected" />}
          </button>
          <button
            className={`nav-item ${view === "pair" ? "active" : ""}`}
            aria-current={view === "pair" ? "page" : undefined}
            onClick={() => setView("pair")}
          >
            <Icon name="pair" />
            <span>Pair device</span>
            {status.pairing && <span className="nav-dot pairing" title="Pairing window open" />}
          </button>
          <button
            className={`nav-item ${view === "settings" ? "active" : ""}`}
            aria-current={view === "settings" ? "page" : undefined}
            onClick={() => setView("settings")}
          >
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
          <div className="sidebar-quick">
            <button
              className="sidebar-toggle"
              onClick={() => void setPaused(!status.settings.sync_paused)}
            >
              <Icon name={status.settings.sync_paused ? "play" : "pause"} size={13} />
              {status.settings.sync_paused ? "Resume sync" : "Pause sync"}
            </button>
            <span className="sidebar-version">v{status.version}</span>
          </div>
        </div>
      </aside>

      <main className="content">
        <header className="page-head">
          <div>
            <h1>{meta.title}</h1>
            <p>{meta.subtitle}</p>
          </div>
          <div className="page-actions">
            {updateInfo?.hasUpdate && (
              <button
                className="button ghost update-available-btn"
                onClick={() => setView("settings")}
                title={`Update available: v${updateInfo.latest}`}
              >
                <Icon name="download" size={15} /> <span>Update v{updateInfo.latest}</span>
              </button>
            )}
            <button
              className="button ghost cmd-hint"
              onClick={() => setPaletteOpen(true)}
              title="Quick actions (Ctrl+K)"
            >
              <Icon name="command" size={15} /> <span>Quick actions</span> <kbd>Ctrl K</kbd>
            </button>
            {view !== "pair" && (
              <button className="button primary" onClick={() => setView("pair")}>
                <Icon name="pair" size={16} /> Pair a device
              </button>
            )}
          </div>
        </header>

        {status.settings.sync_paused && (
          <div className="banner warning sync-banner" role="status">
            <Icon name="pause" size={17} />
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
          <ClipboardView
            history={history}
            status={status}
            onAction={onHistoryAction}
            onSendHistory={onSendHistory}
            goPair={() => setView("pair")}
          />
        )}
        {view === "devices" && (
          <DevicesView
            status={status}
            refresh={refresh}
            onError={onError}
            pushToast={pushToast}
            transfers={transfers}
            dropTargetId={drag.active ? drag.targetId : null}
            goPair={() => setView("pair")}
          />
        )}
        {view === "pair" && <PairView status={status} refresh={refresh} onError={onError} />}
        {view === "settings" && (
          <SettingsView
            status={status}
            refresh={refresh}
            onError={onError}
            pushToast={pushToast}
            theme={theme}
            onThemeChange={(next) => void changeTheme(next)}
            receivedTick={receivedTick}
            updateInfo={updateInfo}
            updateError={updateError}
            updateChecking={updateChecking}
            onCheckForUpdates={() => void runUpdateCheck(false)}
          />
        )}
      </main>

      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        status={status}
        history={history}
        theme={theme}
        setView={setView}
        onCopyHistory={onCopyHistory}
        onTogglePause={setPaused}
        onOpenReceived={openReceived}
        onThemeChange={(next) => void changeTheme(next)}
        onError={onError}
      />

      <TransferDock
        items={transfers}
        onDismiss={dismissTransfer}
        onOpenReceived={() => void openReceived()}
      />

      <DropOverlay drag={drag} peers={eligiblePeers} />

      {pairingRequest && (
        <PairingModal request={pairingRequest} onRespond={(approve) => void respond(approve)} />
      )}
      <Toasts items={toasts} dismiss={(id) => setToasts((prev) => prev.filter((t) => t.id !== id))} />
    </div>
  );
}

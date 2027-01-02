import { useMemo, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import * as api from "../api";
import { Icon, PlatformIcon } from "../icons";
import type { PeerDto, StatusDto, ToastPayload } from "../types";
import { ProgressBar, Switch, transferTone, type TransferRow } from "../ui";
import {
  clampPercent,
  eligibleFileTargets,
  errorText,
  fileName,
  formatBytes,
  isTerminalPhase,
  phaseLabel,
  platformFamily,
  platformLabel,
  shortId,
} from "../util";

type PermissionKey = "clipboard_sync" | "auto_apply" | "receive_files";

function DeviceTransfer({ row }: { row: TransferRow }) {
  const pct = clampPercent(row.bytes_done, row.bytes_total);
  const tone = transferTone(row);
  const terminal = isTerminalPhase(row.phase);
  const badge =
    row.phase === "done"
      ? "Done"
      : row.phase === "failed"
        ? "Failed"
        : row.phase === "declined"
          ? "Declined"
          : row.phase === "offering"
            ? "…"
            : `${pct}%`;
  return (
    <div className={`device-transfer tone-${tone} is-${row.phase}`} aria-live="polite">
      <div className="device-transfer-head">
        <Icon name={row.direction === "send" ? "upload" : "download"} size={14} />
        <strong title={row.file_name}>{row.file_name}</strong>
        <span className="device-transfer-phase">{badge}</span>
      </div>
      <ProgressBar
        value={row.bytes_done}
        max={row.bytes_total}
        tone={tone}
        indeterminate={row.phase === "offering"}
      />
      <span className="device-transfer-sub">
        {row.direction === "send" ? "To" : "From"} {row.peer_name} · {phaseLabel(row)}
        {!terminal && row.bytes_total > 0
          ? ` · ${formatBytes(row.bytes_done)} / ${formatBytes(row.bytes_total)}`
          : ""}
      </span>
    </div>
  );
}

export function DevicesView({
  status,
  refresh,
  onError,
  pushToast,
  transfers,
  dropTargetId,
  goPair,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
  pushToast: (t: ToastPayload) => void;
  transfers: TransferRow[];
  dropTargetId: string | null;
  goPair: () => void;
}) {
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [connectDevice, setConnectDevice] = useState("");
  const [connectAddr, setConnectAddr] = useState("");
  const [connecting, setConnecting] = useState(false);
  const [fileTarget, setFileTarget] = useState("");
  const [fileBusy, setFileBusy] = useState(false);
  const [pickingFor, setPickingFor] = useState<string | null>(null);

  const eligible = useMemo(() => eligibleFileTargets(status.peers), [status.peers]);
  const activeTarget = eligible.find((peer) => peer.device_id === fileTarget) ?? eligible[0] ?? null;

  const latestByDevice = useMemo(() => {
    const map = new Map<string, TransferRow>();
    for (const row of transfers) {
      const existing = map.get(row.peer_id);
      if (!existing || row.updatedAt >= existing.updatedAt) map.set(row.peer_id, row);
    }
    return map;
  }, [transfers]);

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
        pushToast({
          kind: "success",
          message: `Sent to ${peers} connected device${peers === 1 ? "" : "s"} and saved to history.`,
        });
      } else {
        pushToast({
          kind: "info",
          message:
            "Saved to history. No trusted device is connected right now — it stays available to copy from history.",
        });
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
    key: PermissionKey,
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
      setPickingFor(deviceId);
      await api.sendFile(deviceId, picked);
      pushToast({ kind: "info", message: `Offering ${fileName(picked)} to ${deviceName}…` });
      await refresh();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setPickingFor(null);
    }
  };

  const browseAndSend = async () => {
    if (!activeTarget) return;
    const target = activeTarget;
    try {
      const picked = await openFileDialog({
        title: `Send a file to ${target.name}`,
        multiple: false,
        directory: false,
      });
      if (!picked || Array.isArray(picked)) return;
      setFileBusy(true);
      await api.sendFile(target.device_id, picked);
      pushToast({ kind: "info", message: `Offering ${fileName(picked)} to ${target.name}…` });
      await refresh();
    } catch (e) {
      onError(errorText(e));
    } finally {
      setFileBusy(false);
    }
  };

  const forget = async (id: string, name: string) => {
    if (
      !window.confirm(
        `Forget "${name}"? Clipboard sync stops immediately and you will need to pair again.`,
      )
    ) {
      return;
    }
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
      pushToast({
        kind: "warning",
        message: "Choose a trusted device and enter its address as hostname:port or IP:port.",
      });
      return;
    }
    setConnecting(true);
    try {
      await api.connectTrustedDevice(connectDevice, connectAddr.trim());
      pushToast({
        kind: "info",
        message: "Connecting… You will see a notification when the encrypted link is up.",
      });
      setConnectAddr("");
    } catch (e) {
      onError(errorText(e));
    } finally {
      setConnecting(false);
    }
  };

  const offlineDevices = status.devices.filter((d) => !d.online);
  const onlinePeers = status.peers.length;
  const dropzoneTarget = activeTarget && dropTargetId === activeTarget.device_id;

  return (
    <div className="view">
      <div className="send-grid">
        <section className="panel" aria-labelledby="quick-send-title">
          <div className="panel-head">
            <div>
              <h3 id="quick-send-title">Quick send text</h3>
              <p>
                Send text right now to every connected, trusted device — even if it looks
                sensitive.
              </p>
            </div>
          </div>
          <textarea
            className="send-box"
            rows={4}
            maxLength={64 * 1024}
            placeholder="Paste or type text to send to your devices…"
            aria-label="Text to send"
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
          />
          <div className="panel-foot">
            <span className="muted small">
              {onlinePeers === 0
                ? "No devices connected. It will still be saved to history."
                : `${onlinePeers} device${onlinePeers === 1 ? "" : "s"} connected.`}
            </span>
            <button className="button primary" disabled={sending} onClick={() => void send()}>
              <Icon name="send" size={15} /> {sending ? "Sending…" : "Send"}
            </button>
          </div>
        </section>

        <section className="panel" aria-labelledby="send-file-title">
          <div className="panel-head">
            <div>
              <h3 id="send-file-title">Send a file</h3>
              <p>
                Encrypted end to end. The receiver checks size and BLAKE3 before saving — up to
                50 MiB per file.
              </p>
            </div>
          </div>
          <div
            className={`dropzone ${dropzoneTarget ? "is-drop-target" : ""}`}
            data-drop-device={activeTarget ? activeTarget.device_id : undefined}
          >
            <span className="dropzone-icon" aria-hidden="true">
              <Icon name="upload" size={20} />
            </span>
            {activeTarget ? (
              <>
                <strong>Drop a file here, or pick one to send</strong>
                <span className="dropzone-sub">
                  While you drag from Explorer, a quick-send overlay shows every connected device
                  that accepts files — drop onto a device chip to send to it.
                </span>
                <div className="dropzone-controls">
                  <select
                    className="dropzone-select"
                    value={activeTarget.device_id}
                    aria-label="File recipient"
                    onChange={(e) => setFileTarget(e.target.value)}
                  >
                    {eligible.map((peer: PeerDto) => (
                      <option key={peer.device_id} value={peer.device_id}>
                        {peer.name} ({platformLabel(peer.platform)})
                      </option>
                    ))}
                  </select>
                  <button
                    className="button primary"
                    disabled={fileBusy}
                    onClick={() => void browseAndSend()}
                  >
                    <Icon name="folder" size={15} /> {fileBusy ? "Opening…" : "Choose file…"}
                  </button>
                </div>
              </>
            ) : (
              <>
                <strong>No device is ready to receive files</strong>
                <span className="dropzone-sub">
                  {status.peers.length === 0
                    ? "Connect a trusted device that supports file transfer, then run a send from here."
                    : "Connected devices are busy sending or don’t support file transfer yet."}
                </span>
                <button className="button" onClick={goPair}>
                  <Icon name="pair" size={15} /> Pair a device
                </button>
              </>
            )}
          </div>
        </section>
      </div>

      <section className="section">
        <div className="section-head">
          <h3 className="section-title">
            Trusted devices
            {status.devices.length > 0 && (
              <span className="section-count">{status.devices.length}</span>
            )}
          </h3>
          <button className="button ghost small" onClick={goPair}>
            <Icon name="plus" size={14} /> Pair a device
          </button>
        </div>
        {status.devices.length === 0 ? (
          <div className="empty-state compact">
            <div className="empty-art" aria-hidden="true">
              <Icon name="devices" size={24} />
            </div>
            <h3>No trusted devices yet</h3>
            <p>Open a pairing window and scan it from your phone or another computer.</p>
            <div className="empty-action">
              <button className="button primary" onClick={goPair}>
                <Icon name="pair" size={16} /> Open pairing
              </button>
            </div>
          </div>
        ) : (
          <div className="device-grid">
            {status.devices.map((d) => {
              const peer = status.peers.find((p) => p.device_id === d.device_id);
              const canDrop = Boolean(peer?.supports_files && !peer.sending_file);
              const activeTransfer = latestByDevice.get(d.device_id);
              const sending = Boolean(peer?.sending_file) || pickingFor === d.device_id;
              return (
                <article
                  key={d.device_id}
                  className={`device-card ${d.online ? "is-online" : ""} ${
                    dropTargetId === d.device_id && canDrop ? "is-drop-target" : ""
                  }`}
                  data-drop-device={canDrop ? d.device_id : undefined}
                >
                  <div className="device-head">
                    <span
                      className={`device-avatar family-${platformFamily(d.platform)}`}
                      aria-hidden="true"
                    >
                      <PlatformIcon platform={d.platform} size={20} />
                    </span>
                    <div className="device-title">
                      <div className="device-name-row">
                        <strong title={d.name}>{d.name}</strong>
                        <span className="platform-tag">{platformLabel(d.platform)}</span>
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
                      <Switch
                        label="Clipboard sync"
                        checked={d.permissions.clipboard_sync}
                        onChange={() =>
                          void togglePermission(d.device_id, d.permissions, "clipboard_sync")
                        }
                      />
                    </label>
                    <label className="toggle-row">
                      <div>
                        <span>Auto-apply received items</span>
                        <small>Put text received from this device straight onto the clipboard</small>
                      </div>
                      <Switch
                        label="Auto-apply received items"
                        checked={d.permissions.auto_apply}
                        onChange={() =>
                          void togglePermission(d.device_id, d.permissions, "auto_apply")
                        }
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
                      <Switch
                        label="File transfer"
                        checked={d.permissions.receive_files}
                        onChange={() =>
                          void togglePermission(d.device_id, d.permissions, "receive_files")
                        }
                      />
                    </label>
                  </div>

                  {activeTransfer && <DeviceTransfer row={activeTransfer} />}

                  <div className="device-foot">
                    <span className="muted small">
                      Paired {new Date(d.paired_at_ms).toLocaleDateString()}
                    </span>
                    <div className="device-actions">
                      {d.online && peer?.supports_files && (
                        <button
                          className="button small"
                          disabled={sending}
                          onClick={() => void pickAndSendFile(d.device_id, d.name)}
                        >
                          <Icon name="upload" size={14} /> {sending ? "Sending…" : "Send file…"}
                        </button>
                      )}
                      <button
                        className="button danger-ghost small"
                        onClick={() => void forget(d.device_id, d.name)}
                      >
                        <Icon name="trash" size={14} /> Forget
                      </button>
                    </div>
                  </div>
                  {d.online && peer && !peer.supports_files && (
                    <p className="muted small device-note">
                      This device&rsquo;s version doesn&rsquo;t support file transfer yet.
                    </p>
                  )}
                </article>
              );
            })}
          </div>
        )}
      </section>

      <section className="panel" aria-labelledby="connect-title">
        <div className="panel-head">
          <div>
            <h3 id="connect-title">Connect to a trusted device</h3>
            <p>
              If the other device runs a PastePigeon host (for example the CLI node on another PC),
              connect to it without pairing again. Both devices must already trust each other. Enter
              a LAN address, or a reachable address for far-from-home links — a VPN/Tailscale IP or
              hostname, public IP, or DDNS name. A successful address is remembered and redialled
              automatically when auto-reconnect is on.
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
                  {d.name} ({platformLabel(d.platform)}) — {shortId(d.device_id)}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            <span>Address (hostname:port or IP:port)</span>
            <input
              placeholder="192.168.1.25:47823 or my-pc.tailnet.ts.net:47823"
              value={connectAddr}
              spellCheck={false}
              autoComplete="off"
              autoCapitalize="off"
              autoCorrect="off"
              onChange={(e) => setConnectAddr(e.target.value)}
            />
          </label>
          <button
            className="button primary"
            disabled={connecting}
            onClick={() => void submitConnect()}
          >
            {connecting ? "Starting…" : "Connect"}
          </button>
        </div>
        {offlineDevices.length === 0 && (
          <p className="muted small">
            {status.devices.length === 0
              ? "Pair a device first — it will then show up here when it is offline."
              : "All trusted devices are connected right now."}
          </p>
        )}
      </section>
    </div>
  );
}

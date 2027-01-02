import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { Icon } from "../icons";
import type { ReceivedFileDto, StatusDto, ThemePref, ToastPayload } from "../types";
import { Switch } from "../ui";
import { errorText, formatBytes, relativeTime } from "../util";
import type { UpdateInfo } from "../update";
import { LATEST_RELEASE_URL } from "../update";

const THEME_OPTIONS: Array<{ key: ThemePref; label: string; hint: string; icon: string }> = [
  { key: "system", label: "System", hint: "Match Windows", icon: "monitor" },
  { key: "light", label: "Light", hint: "Bright surfaces", icon: "sun" },
  { key: "dark", label: "Dark", hint: "Low-light comfort", icon: "moon" },
];

export function SettingsView({
  status,
  refresh,
  onError,
  pushToast,
  theme,
  onThemeChange,
  receivedTick,
  updateInfo,
  updateError,
  updateChecking,
  onCheckForUpdates,
}: {
  status: StatusDto;
  refresh: () => Promise<void>;
  onError: (message: string) => void;
  pushToast: (t: ToastPayload) => void;
  theme: ThemePref;
  onThemeChange: (theme: ThemePref) => void;
  receivedTick: number;
  updateInfo: UpdateInfo | null;
  updateError: string | null;
  updateChecking: boolean;
  onCheckForUpdates: () => void;
}) {
  const [name, setName] = useState(status.device_name);
  const [savingName, setSavingName] = useState(false);
  const [received, setReceived] = useState<ReceivedFileDto[]>([]);
  const [receivedLoading, setReceivedLoading] = useState(true);
  const [receivedError, setReceivedError] = useState<string | null>(null);
  const [webPortDraft, setWebPortDraft] = useState(String(status.settings.web_port));
  const [webPortError, setWebPortError] = useState<string | null>(null);

  useEffect(() => {
    setName(status.device_name);
  }, [status.device_name]);

  useEffect(() => {
    setWebPortDraft(String(status.settings.web_port));
    setWebPortError(null);
  }, [status.settings.web_port]);

  const loadReceived = useCallback(async () => {
    setReceivedLoading(true);
    try {
      const files = await api.listReceivedFiles();
      setReceived(files);
      setReceivedError(null);
    } catch (e) {
      setReceivedError(errorText(e));
    } finally {
      setReceivedLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadReceived();
  }, [loadReceived, status.received_dir, receivedTick]);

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

  const setWebEnabled = async (enabled: boolean) => {
    try {
      await api.setSettings(status.settings.sensitive_policy, status.settings.retention_days, enabled, status.settings.web_port);
      await refresh();
      pushToast({ kind: "success", message: enabled ? "Phone web client enabled." : "Phone web client disabled." });
    } catch (e) {
      onError(errorText(e));
    }
  };

  const setWebPort = async (port: number) => {
    try {
      await api.setSettings(status.settings.sensitive_policy, status.settings.retention_days, status.settings.web_enabled, port);
      await refresh();
    } catch (e) {
      onError(errorText(e));
    }
  };

  const commitWebPort = async () => {
    const trimmed = webPortDraft.trim();
    if (!/^\d+$/.test(trimmed)) {
      setWebPortError("Web port must be 0 (disabled) or between 1024 and 65535.");
      return;
    }
    const port = Number(trimmed);
    if (!Number.isSafeInteger(port) || (port !== 0 && (port < 1024 || port > 65535))) {
      setWebPortError("Web port must be 0 (disabled) or between 1024 and 65535.");
      return;
    }
    setWebPortError(null);
    if (port === status.settings.web_port) {
      setWebPortDraft(String(port));
      return;
    }
    await setWebPort(port);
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
      <section className="panel" aria-labelledby="this-device-title">
        <div className="panel-head">
          <div>
            <h3 id="this-device-title">This device</h3>
            <p>The name trusted devices see when you pair and sync.</p>
          </div>
        </div>
        <div className="inline-form">
          <label className="field grow">
            <span>Device name</span>
            <input
              value={name}
              maxLength={64}
              aria-label="Device name"
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          <button
            className="button primary"
            disabled={savingName || name.trim() === status.device_name}
            onClick={() => void saveName()}
          >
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
          <div className="info-wide">
            <dt>Data folder</dt>
            <dd className="mono small wrap">{status.data_dir}</dd>
          </div>
        </dl>
      </section>

      <section className="panel" aria-labelledby="appearance-title">
        <div className="panel-head">
          <div>
            <h3 id="appearance-title">Appearance</h3>
            <p>Choose how PastePigeon looks. System follows your Windows light or dark setting.</p>
          </div>
        </div>
        <div className="theme-cards" role="radiogroup" aria-label="Theme">
          {THEME_OPTIONS.map((opt) => (
            <label
              key={opt.key}
              className={`theme-card ${theme === opt.key ? "selected" : ""}`}
            >
              <input
                type="radio"
                name="pigeon-theme"
                className="theme-radio"
                checked={theme === opt.key}
                onChange={() => onThemeChange(opt.key)}
              />
              <span className="theme-icon" aria-hidden="true">
                <Icon name={opt.icon} size={19} />
              </span>
              <strong>{opt.label}</strong>
              <small>{opt.hint}</small>
              {theme === opt.key && (
                <span className="theme-check" aria-hidden="true">
                  <Icon name="check" size={12} />
                </span>
              )}
            </label>
          ))}
        </div>
      </section>

      <section className="panel" aria-labelledby="file-transfer-title">
        <div className="panel-head">
          <div>
            <h3 id="file-transfer-title">File transfer</h3>
            <p>
              Files from trusted devices (up to 50 MiB each) travel over the same encrypted link.
              The name is sanitised, the size and BLAKE3 checksum are verified, and only then is the
              file saved. Incoming files are never added to clipboard history.
            </p>
          </div>
          <button className="button" onClick={() => void openReceived()}>
            <Icon name="folder" size={16} /> Open received folder
          </button>
        </div>

        <div className="file-list-head">
          <span className="field-label">
            Received files
            {received.length > 0 && <span className="section-count">{received.length}</span>}
          </span>
          <button
            className="icon-button"
            title="Refresh list"
            aria-label="Refresh received files"
            onClick={() => void loadReceived()}
          >
            <Icon name="refresh" size={15} className={receivedLoading ? "spin" : undefined} />
          </button>
        </div>
        <div className="file-list" aria-live="polite">
          {receivedLoading && received.length === 0 ? (
            <div className="file-empty">
              <Icon name="loader" size={18} className="spin" />
              <span>Checking the received folder…</span>
            </div>
          ) : receivedError ? (
            <div className="file-empty">
              <Icon name="alert" size={18} />
              <span>{receivedError}</span>
            </div>
          ) : received.length === 0 ? (
            <div className="file-empty">
              <Icon name="file" size={18} />
              <span>No files received yet</span>
              <small>Files from trusted devices land here after size and BLAKE3 verification.</small>
            </div>
          ) : (
            received.map((file) => (
              <div className="file-row" key={file.name}>
                <span className="file-icon" aria-hidden="true">
                  <Icon name="file" size={16} />
                </span>
                <div className="file-info">
                  <strong title={file.name}>{file.name}</strong>
                  <small>
                    {formatBytes(file.size)} ·{" "}
                    <span title={new Date(file.modified_at_ms).toLocaleString()}>
                      {relativeTime(file.modified_at_ms)}
                    </span>
                  </small>
                </div>
              </div>
            ))
          )}
        </div>
        <div className="folder-path">
          <Icon name="folder" size={14} />
          <span className="mono wrap">{status.received_dir}</span>
        </div>
        <p className="muted small">
          Whether a device may send you files is controlled by the <em>File transfer</em> toggle on
          its card in the Devices tab. Received files are stored unencrypted, like anything else
          you save to disk.
        </p>
      </section>

      <section className="panel" aria-labelledby="startup-title">
        <div className="panel-head">
          <div>
            <h3 id="startup-title">Startup</h3>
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
            <Switch
              label="Start PastePigeon when I sign in"
              checked={status.settings.autostart}
              onChange={() => void setAutostart(!status.settings.autostart)}
            />
          </label>
        </div>
      </section>

      <section className="panel" aria-labelledby="sync-title">
        <div className="panel-head">
          <div>
            <h3 id="sync-title">Clipboard sync</h3>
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
            <Switch
              label="Pause clipboard sync"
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
            <Switch
              label="Auto-reconnect to trusted devices"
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
            <Switch
              label="Discover devices on the local network"
              checked={status.settings.lan_discovery}
              onChange={() => void setDiscovery(!status.settings.lan_discovery)}
            />
          </label>
        </div>
      </section>

      <section className="panel" aria-labelledby="web-title">
        <div className="panel-head">
          <div>
            <h3 id="web-title">Phone web client</h3>
            <p>
              Lets a phone connect from its browser on the same Wi-Fi, or from far away through a
              VPN/Tailscale address or an HTTPS tunnel you set up to this PC. The page is served by
              this PC; clipboard and file data is still end-to-end encrypted inside the page.
            </p>
          </div>
        </div>
        <div className="permission-list">
          <label className="toggle-row">
            <div>
              <span>Enable phone web client</span>
              <small>Shows a web QR code in Pair a device. Turn off to disable the local web page.</small>
            </div>
            <Switch
              label="Enable phone web client"
              checked={status.settings.web_enabled}
              onChange={() => void setWebEnabled(!status.settings.web_enabled)}
            />
          </label>
          <label className="field inline">
            <span>Web port</span>
            <input
              className="input"
              type="number"
              min={0}
              max={65535}
              value={webPortDraft}
              aria-invalid={webPortError ? true : undefined}
              onChange={(e) => {
                setWebPortDraft(e.target.value);
                setWebPortError(null);
              }}
              onBlur={() => void commitWebPort()}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void commitWebPort();
                } else if (e.key === "Escape") {
                  setWebPortDraft(String(status.settings.web_port));
                  setWebPortError(null);
                }
              }}
            />
          </label>
          {webPortError && (
            <p className="muted small danger" role="alert">
              {webPortError}
            </p>
          )}
          <p className="muted small">
            <strong>Web address{status.web_urls.length > 1 ? "es" : ""}:</strong>{" "}
            {status.web_urls.length > 0 ? (
              status.web_urls.map((url, index) => (
                <span key={url}>
                  {index > 0 ? " · " : ""}
                  <span className="mono">{url}</span>
                  {index === 0 && status.web_urls.length > 1 ? " (recommended)" : ""}
                </span>
              ))
            ) : (
              <span className="mono">not running</span>
            )}
            {status.web_error ? <span className="danger"> — {status.web_error}</span> : null}
          </p>
          <p className="muted small">
            <strong>Far from home:</strong>{" "}
            {status.settings.remote_host || status.settings.remote_web_url ? (
              <>
                {status.settings.remote_host ? (
                  <>
                    last address{" "}
                    <span className="mono">{status.settings.remote_host}</span>
                  </>
                ) : (
                  "address auto-detected"
                )}
                {status.settings.remote_web_url ? (
                  <>
                    {status.settings.remote_host ? " · " : ""}
                    phone web URL{" "}
                    <span className="mono">{status.settings.remote_web_url}</span>
                  </>
                ) : null}
                . Change or clear these in{" "}
                <strong>Pair a device → Far from home</strong>.
              </>
            ) : (
              <>
                nothing saved yet. Open <strong>Pair a device → Far from home</strong> to pair
                across networks using a VPN/Tailscale address, a forwarded port, or an HTTPS
                tunnel.
              </>
            )}
          </p>
          <p className="muted small">
            If a phone can&rsquo;t open the page, allow PastePigeon through Windows Firewall on TCP{" "}
            {status.listen_port} (device sync)
            {status.settings.web_port > 0
              ? ` and TCP ${status.settings.web_port} (web page)`
              : ""}
            , and make sure both devices are on the same Wi-Fi. Guest networks and AP isolation
            block device-to-device traffic. For far from home, your VPN, tunnel or port forward
            must reach those ports on this PC.
          </p>
          <p className="muted small">
            Browser limits: the page must stay open while you use it — there is no background
            sync. Phone browsers can&rsquo;t read their own clipboard automatically, so paste
            copied text into the page to send it. Received text lives only in the tab&rsquo;s
            memory; received files are saved to the browser&rsquo;s Downloads folder.
          </p>
          <p className="muted small">
            Security note: on plain HTTP the browser cannot guarantee the page JavaScript was not
            modified by an active attacker on the network. That applies on untrusted Wi-Fi and to
            plain-HTTP far-from-home paths such as a forwarded port or VPN address; an HTTPS
            tunnel to the web port protects the page itself. Only use plain HTTP on networks you
            trust and confirm the 6-digit code on this PC. The browser&rsquo;s identity and pairing
            trust are kept in this page&rsquo;s localStorage and in this PC&rsquo;s trust store
            until you forget the browser in Devices.
          </p>
        </div>
      </section>

      <section className="panel" aria-labelledby="sensitive-title">
        <div className="panel-head">
          <div>
            <h3 id="sensitive-title">Sensitive content</h3>
            <p>
              PastePigeon scans clipboard text on this device for passwords, one-time codes, API
              keys, private keys and card numbers. This is a best-effort guard, not a guarantee.
            </p>
          </div>
        </div>
        <div className="radio-cards">
          <label
            className={`radio-card ${status.settings.sensitive_policy === "block" ? "selected" : ""}`}
          >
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
          <label
            className={`radio-card ${status.settings.sensitive_policy === "allow" ? "selected" : ""}`}
          >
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

      <section className="panel" aria-labelledby="retention-title">
        <div className="panel-head">
          <div>
            <h3 id="retention-title">History retention</h3>
            <p>Older unpinned, non-favourite entries are removed automatically. Pinned entries stay.</p>
          </div>
          <label className="field inline">
            <span>Keep history for</span>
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
        <div className="about-mark" aria-hidden="true">
          <Icon name="clipboard" size={22} />
        </div>
        <div>
          <strong>PastePigeon</strong>{" "}
          <span className="version-pill">v{status.version}</span>
          <p>One clipboard. All your devices. Open source under the MIT licence.</p>
        </div>
        <div className="about-badges">
          <span className="mini-badge">
            <Icon name="shield" size={12} /> End-to-end encrypted
          </span>
          <span className="mini-badge">
            <Icon name="globe" size={12} /> Local-first
          </span>
        </div>
        <div className="about-update">
          <div className="about-update-head">
            <strong>Updates</strong>
            <button
              type="button"
              className="button ghost small"
              onClick={onCheckForUpdates}
              disabled={updateChecking}
            >
              <Icon name="refresh" size={14} className={updateChecking ? "spin" : undefined} />
              {updateChecking ? "Checking…" : "Check for updates"}
            </button>
          </div>
          {updateInfo ? (
            updateInfo.hasUpdate ? (
              <div className="update-available" role="status">
                <p>
                  <strong>v{updateInfo.latest}</strong> is available (you have v{updateInfo.current}).
                  Download and install the update manually — in-app auto-install isn&apos;t enabled for
                  these unsigned preview builds.
                </p>
                <div className="update-actions">
                  {updateInfo.setupUrl && (
                    <a className="button primary small" href={updateInfo.setupUrl} target="_blank" rel="noreferrer">
                      <Icon name="download" size={14} /> Download installer
                    </a>
                  )}
                  {updateInfo.portableUrl && (
                    <a className="button small" href={updateInfo.portableUrl} target="_blank" rel="noreferrer">
                      <Icon name="download" size={14} /> Portable exe
                    </a>
                  )}
                  <a className="button ghost small" href={updateInfo.url} target="_blank" rel="noreferrer">
                    <Icon name="external" size={14} /> Release notes
                  </a>
                </div>
              </div>
            ) : (
              <p className="muted small" role="status">
                You&apos;re up to date (v{updateInfo.current}). Last checked{" "}
                {new Date(updateInfo.checkedAt).toLocaleTimeString()}.
              </p>
            )
          ) : (
            <p className="muted small">
              Checks the latest GitHub release. No auto-install.
              {updateError ? <span className="danger"> {updateError}</span> : null}
            </p>
          )}
          {!updateInfo && (
            <a className="muted small update-link" href={LATEST_RELEASE_URL} target="_blank" rel="noreferrer">
              Open releases page
            </a>
          )}
        </div>
      </section>
    </div>
  );
}

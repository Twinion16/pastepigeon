import { invoke } from "@tauri-apps/api/core";
import type {
  HistoryDto,
  NetworkCandidateDto,
  ReceivedFileDto,
  StatusDto,
  ThemePref,
} from "./types";

export async function getStatus(): Promise<StatusDto> {
  return invoke<StatusDto>("get_status");
}

export async function getHistory(): Promise<HistoryDto[]> {
  return invoke<HistoryDto[]>("get_history");
}

export async function updateProfile(name: string): Promise<StatusDto> {
  return invoke<StatusDto>("update_profile", { name });
}

export async function setSettings(
  sensitivePolicy: "block" | "allow",
  retentionDays: number,
  webEnabled?: boolean,
  webPort?: number,
): Promise<StatusDto> {
  return invoke<StatusDto>("set_settings", {
    sensitivePolicy,
    retentionDays,
    webEnabled: webEnabled ?? null,
    webPort: webPort ?? null,
  });
}

export async function setSyncPaused(paused: boolean): Promise<StatusDto> {
  return invoke<StatusDto>("set_sync_paused", { paused });
}

export async function setTheme(theme: ThemePref): Promise<StatusDto> {
  return invoke<StatusDto>("set_theme", { theme });
}

export async function setAutoReconnect(enabled: boolean): Promise<StatusDto> {
  return invoke<StatusDto>("set_auto_reconnect", { enabled });
}

export async function setLanDiscovery(enabled: boolean): Promise<StatusDto> {
  return invoke<StatusDto>("set_lan_discovery", { enabled });
}

export async function setAutostart(enabled: boolean): Promise<StatusDto> {
  return invoke<StatusDto>("set_autostart", { enabled });
}

export interface OpenPairingOptions {
  /** Advertise a user-supplied reachable address instead of the LAN address. */
  farFromHome?: boolean;
  /** Reachable `hostname:port` (VPN/Tailscale IP, public IP or DDNS name). */
  remoteHost?: string;
  /** `https://…` tunnel or `http(s)://…` VPN/forwarded origin for the phone web client. */
  remoteWebUrl?: string;
}

export async function openPairing(
  ttlSecs?: number,
  opts?: OpenPairingOptions,
): Promise<StatusDto> {
  // LAN calls omit the far options (null), so saved far-from-home values are
  // left untouched; passing empty strings in far mode clears them.
  return invoke<StatusDto>("open_pairing", {
    ttlSecs: ttlSecs ?? null,
    farFromHome: opts?.farFromHome ?? null,
    remoteHost: opts?.remoteHost ?? null,
    remoteWebUrl: opts?.remoteWebUrl ?? null,
  });
}

/** Network addresses this PC can advertise when pairing from another network. */
export async function listNetworkCandidates(): Promise<NetworkCandidateDto[]> {
  return invoke<NetworkCandidateDto[]>("list_network_candidates");
}

export async function closePairing(): Promise<StatusDto> {
  return invoke<StatusDto>("close_pairing");
}

export async function respondPairing(id: number, approve: boolean): Promise<void> {
  return invoke<void>("respond_pairing", { id, approve });
}

export async function historyAction(
  action: string,
  opts: { id?: string; flag?: boolean; value?: string } = {},
): Promise<StatusDto> {
  return invoke<StatusDto>("history_action", {
    action,
    id: opts.id ?? null,
    flag: opts.flag ?? null,
    value: opts.value ?? null,
  });
}

export async function forgetDevice(deviceId: string): Promise<StatusDto> {
  return invoke<StatusDto>("forget_device", { deviceId });
}

export async function updatePermissions(
  deviceId: string,
  clipboardSync: boolean,
  autoApply: boolean,
  receiveFiles: boolean,
): Promise<StatusDto> {
  return invoke<StatusDto>("update_permissions", {
    deviceId,
    clipboardSync,
    autoApply,
    receiveFiles,
  });
}

export async function sendText(text: string): Promise<number> {
  return invoke<number>("send_text", { text });
}

export async function sendFile(deviceId: string, path: string): Promise<void> {
  return invoke<void>("send_file", { deviceId, path });
}

/** Re-send an existing history entry to connected devices (no new entry). */
export async function sendHistoryItem(id: string): Promise<number> {
  return invoke<number>("send_history_item", { id });
}

/** Verified files currently in the received folder, newest first. */
export async function listReceivedFiles(): Promise<ReceivedFileDto[]> {
  return invoke<ReceivedFileDto[]>("list_received_files");
}

export async function openReceivedFolder(): Promise<void> {
  return invoke<void>("open_received_folder");
}

export async function connectTrustedDevice(
  deviceId: string,
  addr: string,
): Promise<void> {
  return invoke<void>("connect_trusted_device", { deviceId, addr });
}

export async function copyHistoryItem(id: string): Promise<void> {
  return invoke<void>("copy_history_item", { id });
}

export async function copyText(text: string): Promise<void> {
  return invoke<void>("copy_text", { text });
}

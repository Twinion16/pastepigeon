export type Kind = "text" | "link" | "code";

export interface DevicePermissions {
  clipboard_sync: boolean;
  auto_apply: boolean;
  receive_files: boolean;
}

export interface DeviceDto {
  device_id: string;
  name: string;
  platform: string;
  paired_at_ms: number;
  online: boolean;
  permissions: DevicePermissions;
}

export interface PeerDto {
  device_id: string;
  name: string;
  platform: string;
  connected_at_ms: number;
  supports_files: boolean;
  sending_file: boolean;
}

export interface WebCandidateDto {
  url: string;
  qr_svg: string | null;
}

export interface PairingInfoDto {
  uri: string;
  qr_svg: string;
  web_url: string | null;
  web_qr_svg: string | null;
  /** Phone-web pairing links for every candidate address, best first. */
  web_candidates: WebCandidateDto[];
  host: string;
  expires_in_ms: number;
  name: string;
  /** True when this pairing window advertises a far-from-home address. */
  far_from_home: boolean;
}

/** One network address this PC can advertise for far-from-home pairing. */
export interface NetworkCandidateDto {
  /** Interface display name as reported by the OS. */
  name: string;
  /** "vpn", "wifi", "wired", "virtual", "other" or "loopback". */
  kind: string;
  ip: string;
  /** `ip:listen_port` to paste into another device's manual connect field. */
  pair_addr: string;
  /** `http://ip:web_port` while the phone web server is running. */
  web_url: string | null;
  /** True for VPN/overlay addresses (Tailscale, WireGuard, ZeroTier, …). */
  recommended: boolean;
}

export interface SettingsDto {
  listen_port: number;
  sensitive_policy: "block" | "allow";
  retention_days: number;
  sync_paused: boolean;
  auto_reconnect: boolean;
  lan_discovery: boolean;
  autostart: boolean;
  web_enabled: boolean;
  web_port: number;
  /** Persisted appearance preference (`settings.json`). */
  theme: ThemePref;
  /** Last far-from-home address (`host:port`) used for pairing, or empty. */
  remote_host: string;
  /** Last far-from-home phone web URL (`https://…`), or empty. */
  remote_web_url: string;
}

export interface StatusDto {
  device_id: string;
  device_name: string;
  platform: string;
  listen_addr: string | null;
  listen_error: string | null;
  listen_port: number;
  pairing: PairingInfoDto | null;
  peers: PeerDto[];
  devices: DeviceDto[];
  history_count: number;
  settings: SettingsDto;
  data_dir: string;
  received_dir: string;
  web_url: string | null;
  /** Every candidate phone-web base URL, best first. */
  web_urls: string[];
  web_error: string | null;
  version: string;
  protocol: string;
}

export interface HistoryDto {
  id: string;
  text: string;
  kind: Kind;
  origin_device_id: string;
  origin_device_name: string;
  source: "local" | "remote";
  source_device_name: string | null;
  created_at_ms: number;
  received_at_ms: number;
  pinned: boolean;
  favorite: boolean;
  collection: string | null;
  byte_len: number;
}

export interface PairingRequest {
  id: number;
  sas: string;
  peer_name: string;
  peer_platform: string;
  peer_device_id: string;
}

export interface ToastPayload {
  kind: "info" | "success" | "warning" | "error";
  message: string;
}

export type View = "clipboard" | "devices" | "pair" | "settings";

export interface HistoryUiFilter {
  query: string;
  kind: "all" | Kind;
  source: "all" | "local" | "remote" | "pinned" | "favorites";
  collection: string | null;
}

/* ------------------------------------------------------ file transfer UI */

export type TransferPhase =
  | "offering"
  | "transferring"
  | "verifying"
  | "done"
  | "failed"
  | "declined";

/** Mirrors `TransferProgressEvent` in `src-tauri/src/dto.rs`. */
export interface TransferProgressEvent {
  peer_id: string;
  peer_name: string;
  direction: "send" | "receive";
  transfer_id: string;
  file_name: string;
  bytes_done: number;
  bytes_total: number;
  phase: TransferPhase;
}

/** One file in the received folder (`list_received_files`). */
export interface ReceivedFileDto {
  name: string;
  size: number;
  modified_at_ms: number;
}

export type ThemePref = "system" | "light" | "dark";

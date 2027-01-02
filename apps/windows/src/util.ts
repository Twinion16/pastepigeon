import type {
  HistoryDto,
  HistoryUiFilter,
  PeerDto,
  TransferPhase,
  TransferProgressEvent,
} from "./types";

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return "Something went wrong.";
}

export function relativeTime(ts: number): string {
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

export function shortId(id: string): string {
  return id.length > 12 ? `${id.slice(0, 6)}…${id.slice(-4)}` : id;
}

export function countdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  if (kib < 1024) return `${kib < 10 ? kib.toFixed(1) : Math.round(kib)} KiB`;
  const mib = kib / 1024;
  return `${mib.toFixed(1)} MiB`;
}

/** Last path segment, for display in toasts (never logged or stored). */
export function fileName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

export function platformLabel(platform: string): string {
  const key = platform.toLowerCase();
  if (key === "windows") return "Windows";
  if (key === "android") return "Android";
  if (key === "ios") return "iOS";
  if (key === "macos" || key === "mac" || key === "darwin") return "macOS";
  if (key === "linux") return "Linux";
  if (key === "web") return "Web browser";
  return platform;
}

/** Coarse platform family used to pick an icon and accent colour. */
export function platformFamily(platform: string): "windows" | "android" | "apple" | "linux" | "web" | "other" {
  switch (platform.toLowerCase()) {
    case "windows":
      return "windows";
    case "android":
      return "android";
    case "ios":
    case "macos":
    case "mac":
    case "darwin":
      return "apple";
    case "linux":
      return "linux";
    case "web":
      return "web";
    default:
      return "other";
  }
}

export function matchesFilter(entry: HistoryDto, filter: HistoryUiFilter): boolean {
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

/** Connected peers that can receive a file right now (drag & drop, dropzone). */
export function eligibleFileTargets(peers: PeerDto[]): PeerDto[] {
  return peers.filter((peer) => peer.supports_files && !peer.sending_file);
}

export function isTerminalPhase(phase: TransferPhase): boolean {
  return phase === "done" || phase === "failed" || phase === "declined";
}

/** Short, human phase label for transfer rows. */
export function phaseLabel(event: Pick<TransferProgressEvent, "phase" | "direction">): string {
  switch (event.phase) {
    case "offering":
      return event.direction === "send" ? "Waiting for the other device…" : "Offer received";
    case "transferring":
      return event.direction === "send" ? "Sending" : "Receiving";
    case "verifying":
      return event.direction === "send" ? "Waiting for verification…" : "Verifying checksum…";
    case "done":
      return event.direction === "send" ? "Sent" : "Saved to received folder";
    case "failed":
      return "Failed";
    case "declined":
      return "Declined";
  }
}

export function clampPercent(done: number, total: number): number {
  if (total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.round((done / total) * 100)));
}

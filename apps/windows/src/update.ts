export interface UpdateInfo {
  current: string;
  latest: string;
  url: string;
  notes: string;
  setupUrl: string | null;
  portableUrl: string | null;
  hasUpdate: boolean;
  checkedAt: number;
}

const REPO = "Twinion16/pastepigeon";
const RELEASES_URL = `https://github.com/${REPO}/releases/latest`;
const API_URL = `https://api.github.com/repos/${REPO}/releases/latest`;

function normalizeVersion(value: string): string {
  return value.trim().replace(/^v/i, "");
}

function parseVersion(value: string): number[] | null {
  const clean = normalizeVersion(value);
  const match = clean.match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/);
  if (!match) return null;
  const parts = [Number(match[1]), Number(match[2]), Number(match[3])];
  if (parts.some((n) => !Number.isFinite(n))) return null;
  // Pre-release sorts before the same release version.
  if (match[4]) {
    // Keep a simple, stable ordering for our alpha.N tags.
    const alpha = match[4].match(/^alpha\.(\d+)$/i);
    parts.push(0, alpha ? Number(alpha[1]) : 0);
  } else {
    parts.push(1, 0);
  }
  return parts;
}

export function compareVersions(a: string, b: string): number {
  const pa = parseVersion(a);
  const pb = parseVersion(b);
  if (pa && pb) {
    for (let i = 0; i < Math.max(pa.length, pb.length); i += 1) {
      const da = pa[i] ?? 0;
      const db = pb[i] ?? 0;
      if (da !== db) return da > db ? 1 : -1;
    }
    return 0;
  }
  const na = normalizeVersion(a);
  const nb = normalizeVersion(b);
  return na === nb ? 0 : na > nb ? 1 : -1;
}

function pickAsset(assets: unknown, name: string): string | null {
  if (!Array.isArray(assets)) return null;
  for (const asset of assets) {
    if (!asset || typeof asset !== "object") continue;
    const record = asset as Record<string, unknown>;
    if (record.name === name && typeof record.browser_download_url === "string") {
      return record.browser_download_url;
    }
  }
  return null;
}

export async function checkForUpdate(currentVersion: string): Promise<UpdateInfo> {
  const response = await fetch(API_URL, {
    headers: {
      Accept: "application/vnd.github+json",
    },
  });
  if (!response.ok) {
    throw new Error(`Update check failed (${response.status})`);
  }
  const data = (await response.json()) as Record<string, unknown>;
  const latestRaw =
    typeof data.tag_name === "string"
      ? data.tag_name
      : typeof data.name === "string"
        ? data.name
        : "";
  const latest = normalizeVersion(latestRaw);
  const current = normalizeVersion(currentVersion);
  const url = typeof data.html_url === "string" ? data.html_url : RELEASES_URL;
  const notes = typeof data.body === "string" ? data.body : "";
  const setupUrl = pickAsset(data.assets, "PastePigeon-Windows-x64-setup.exe");
  const portableUrl = pickAsset(data.assets, "PastePigeon-Windows-x64-portable.exe");
  return {
    current,
    latest: latest || current,
    url,
    notes,
    setupUrl,
    portableUrl,
    hasUpdate: latest ? compareVersions(latest, current) > 0 : false,
    checkedAt: Date.now(),
  };
}

export const LATEST_RELEASE_URL = RELEASES_URL;

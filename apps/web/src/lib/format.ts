// Small display helpers for the phone UI.

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KiB", "MiB", "GiB"];
  let value = bytes;
  let unit = "B";
  for (const next of units) {
    if (value < 1024) break;
    value /= 1024;
    unit = next;
  }
  return `${value >= 100 ? value.toFixed(0) : value.toFixed(1)} ${unit}`;
}

export function formatClockTime(ms: number): string {
  return new Date(ms).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}

/** Single-line preview with a Unicode ellipsis, safe for any content. */
export function previewText(text: string, maxChars = 200): string {
  const flattened = text.replace(/\s+/g, " ").trim();
  const cps = Array.from(flattened);
  return cps.length <= maxChars ? flattened : cps.slice(0, maxChars - 1).join("") + "…";
}

export function kindLabel(kind: string): string {
  if (kind === "link") return "Link";
  if (kind === "code") return "Code";
  return "Text";
}

export function platformLabel(platform: string): string {
  switch (platform) {
    case "windows":
      return "Windows";
    case "android":
      return "Android";
    case "ios":
      return "iOS";
    case "macos":
      return "macOS";
    case "linux":
      return "Linux";
    case "web":
      return "Web";
    default:
      return "Unknown";
  }
}

// Clipboard write helper with an honest fallback.
//
// `navigator.clipboard` only exists in secure contexts. The PC's LAN server is
// plain http:// (no TLS on a private network), so on most phones the API is
// unavailable and we fall back to a hidden-textarea `document.execCommand`.
// If neither works we show the text for manual selection.

export interface CopyOutcome {
  ok: boolean;
  usedFallback: boolean;
  error?: string;
}

function hasClipboardApi(): boolean {
  return (
    typeof navigator !== "undefined" &&
    typeof navigator.clipboard === "object" &&
    navigator.clipboard !== null &&
    typeof navigator.clipboard.writeText === "function" &&
    typeof window !== "undefined" &&
    window.isSecureContext
  );
}

function legacyCopy(text: string): CopyOutcome {
  if (typeof document === "undefined") {
    return { ok: false, usedFallback: false, error: "no clipboard available" };
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  // Keep it usable for manual selection if execCommand fails.
  textarea.setAttribute("readonly", "");
  textarea.style.position = "fixed";
  textarea.style.top = "0";
  textarea.style.width = "1px";
  textarea.style.height = "1px";
  textarea.style.padding = "0";
  textarea.style.border = "none";
  textarea.style.outline = "none";
  textarea.style.boxShadow = "none";
  textarea.style.background = "transparent";
  textarea.style.opacity = "0";
  document.body.appendChild(textarea);
  const selected = document.getSelection();
  const previousRange = selected && selected.rangeCount > 0 ? selected.getRangeAt(0) : null;
  textarea.focus();
  textarea.select();
  textarea.setSelectionRange(0, text.length);
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  if (previousRange && selected) {
    selected.removeAllRanges();
    selected.addRange(previousRange);
  }
  document.body.removeChild(textarea);
  if (!ok) {
    return { ok: false, usedFallback: true, error: "copy failed" };
  }
  return { ok: true, usedFallback: true };
}

export async function copyText(text: string): Promise<CopyOutcome> {
  if (hasClipboardApi()) {
    try {
      await navigator.clipboard.writeText(text);
      return { ok: true, usedFallback: false };
    } catch {
      // fall through to the legacy path
    }
  }
  return legacyCopy(text);
}

export function clipboardApiAvailable(): boolean {
  return hasClipboardApi();
}

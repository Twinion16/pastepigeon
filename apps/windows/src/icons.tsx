import type { HistoryDto } from "./types";
import { platformFamily } from "./util";

/**
 * Hand-drawn 24px stroke icon set (no external icon package, so the UI stays
 * offline and tiny). Every icon inherits `currentColor`.
 */
export function Icon({
  name,
  size = 18,
  className,
}: {
  name: string;
  size?: number;
  className?: string;
}) {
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
    className,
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
    case "command":
      return (
        <svg {...common}>
          <path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3" />
        </svg>
      );
    case "upload":
      return (
        <svg {...common}>
          <path d="M12 15.5V4.5M7.5 9 12 4.5 16.5 9" />
          <path d="M4 16v1.5a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V16" />
        </svg>
      );
    case "download":
      return (
        <svg {...common}>
          <path d="M12 4v11M7.5 10.5 12 15l4.5-4.5" />
          <path d="M4 16v1.5a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V16" />
        </svg>
      );
    case "sparkles":
      return (
        <svg {...common}>
          <path d="M12 3.5 13.7 8l4.5 1.7-4.5 1.7L12 16l-1.7-4.6L5.8 9.7 10.3 8 12 3.5z" />
          <path d="M18.5 15.5 19.3 17.7 21.5 18.5 19.3 19.3 18.5 21.5 17.7 19.3 15.5 18.5 17.7 17.7 18.5 15.5z" />
          <path d="M5 3.5v3M3.5 5h3" />
        </svg>
      );
    case "smartphone":
      return (
        <svg {...common}>
          <rect x="6.5" y="2.5" width="11" height="19" rx="2.6" />
          <path d="M10.5 18.3h3" />
        </svg>
      );
    case "monitor":
      return (
        <svg {...common}>
          <rect x="2.5" y="4" width="19" height="12.5" rx="2.2" />
          <path d="M8 20.5h8M12 16.5v4" />
        </svg>
      );
    case "laptop":
      return (
        <svg {...common}>
          <path d="M4.5 5.5h15A1.5 1.5 0 0 1 21 7v8.5H3V7a1.5 1.5 0 0 1 1.5-1.5z" />
          <path d="M2 18.5h20" />
        </svg>
      );
    case "clock":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8.5" />
          <path d="M12 7.5V12l3 2" />
        </svg>
      );
    case "zap":
      return (
        <svg {...common}>
          <path d="M13 2.5 4.5 13.5H11l-1 8 8.5-11H12l1-8z" />
        </svg>
      );
    case "chevronRight":
      return (
        <svg {...common}>
          <path d="m9.5 6 6 6-6 6" />
        </svg>
      );
    case "chevronDown":
      return (
        <svg {...common}>
          <path d="m6 9.5 6 6 6-6" />
        </svg>
      );
    case "arrowRight":
      return (
        <svg {...common}>
          <path d="M4.5 12h15M13.5 6l6 6-6 6" />
        </svg>
      );
    case "sun":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="4" />
          <path d="M12 2.5v2.2M12 19.3v2.2M4.9 4.9l1.6 1.6M17.5 17.5l1.6 1.6M2.5 12h2.2M19.3 12h2.2M4.9 19.1l1.6-1.6M17.5 6.5l1.6-1.6" />
        </svg>
      );
    case "moon":
      return (
        <svg {...common}>
          <path d="M20 14.2A8.2 8.2 0 1 1 9.8 4a6.6 6.6 0 0 0 10.2 10.2z" />
        </svg>
      );
    case "info":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8.8" />
          <path d="M12 11v5M12 7.8v.2" />
        </svg>
      );
    case "alert":
      return (
        <svg {...common}>
          <path d="M12 3.5 2.8 19.5h18.4L12 3.5z" />
          <path d="M12 10v4.5M12 17.2v.2" />
        </svg>
      );
    case "file":
      return (
        <svg {...common}>
          <path d="M13.5 3.5H7A1.5 1.5 0 0 0 5.5 5v14A1.5 1.5 0 0 0 7 20.5h10a1.5 1.5 0 0 0 1.5-1.5V8.5l-5-5z" />
          <path d="M13.5 3.5v5h5" />
        </svg>
      );
    case "checkCircle":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8.8" />
          <path d="m8.2 12.3 2.6 2.6 5-5.4" />
        </svg>
      );
    case "xCircle":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8.8" />
          <path d="m9 9 6 6M15 9l-6 6" />
        </svg>
      );
    case "refresh":
      return (
        <svg {...common}>
          <path d="M20 11a8 8 0 0 0-14.6-4.2L4 8.5M4 4.5v4h4M4 13a8 8 0 0 0 14.6 4.2L20 15.5M20 19.5v-4h-4" />
        </svg>
      );
    case "history":
      return (
        <svg {...common}>
          <path d="M4 12a8 8 0 1 0 2.4-5.7L4 8.5M4 4.5v4h4" />
          <path d="M12 8v4.2l2.8 1.8" />
        </svg>
      );
    case "layers":
      return (
        <svg {...common}>
          <path d="M12 3.5 3.5 8l8.5 4.5L20.5 8 12 3.5z" />
          <path d="m3.5 12.2 8.5 4.5 8.5-4.5M3.5 16.4l8.5 4.5 8.5-4.5" />
        </svg>
      );
    case "pause":
      return (
        <svg {...common}>
          <rect x="6.5" y="4.5" width="3.5" height="15" rx="1.2" />
          <rect x="14" y="4.5" width="3.5" height="15" rx="1.2" />
        </svg>
      );
    case "play":
      return (
        <svg {...common}>
          <path d="M7.5 4.8v14.4L19.5 12 7.5 4.8z" />
        </svg>
      );
    case "globe":
      return (
        <svg {...common}>
          <circle cx="12" cy="12" r="8.8" />
          <path d="M3.2 12h17.6M12 3.2c2.4 2.4 3.6 5.4 3.6 8.8s-1.2 6.4-3.6 8.8c-2.4-2.4-3.6-5.4-3.6-8.8S9.6 5.6 12 3.2z" />
        </svg>
      );
    case "external":
      return (
        <svg {...common}>
          <path d="M13.5 5H19v5.5M19 5l-8 8" />
          <path d="M18 13.5V18a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 18V7a1.5 1.5 0 0 1 1.5-1.5H10" />
        </svg>
      );
    case "plus":
      return (
        <svg {...common}>
          <path d="M12 5v14M5 12h14" />
        </svg>
      );
    case "loader":
      return (
        <svg {...common}>
          <path d="M12 3.5a8.5 8.5 0 1 0 8.5 8.5" />
        </svg>
      );
    default:
      return null;
  }
}

export function KindIcon({ kind, size = 15 }: { kind: HistoryDto["kind"]; size?: number }) {
  return <Icon name={kind === "link" ? "link" : kind === "code" ? "code" : "text"} size={size} />;
}

/** Platform family -> matching line icon. */
export function PlatformIcon({ platform, size = 20 }: { platform: string; size?: number }) {
  switch (platformFamily(platform)) {
    case "windows":
      return <Icon name="monitor" size={size} />;
    case "android":
    case "apple":
      return <Icon name="smartphone" size={size} />;
    case "linux":
      return <Icon name="laptop" size={size} />;
    case "web":
      return <Icon name="globe" size={size} />;
    default:
      return <Icon name="devices" size={size} />;
  }
}

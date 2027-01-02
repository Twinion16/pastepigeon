import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Icon } from "./icons";
import type { HistoryDto, StatusDto, ThemePref, View } from "./types";
import { errorText, relativeTime } from "./util";

interface CommandItem {
  id: string;
  group: "Navigate" | "Actions" | "Appearance" | "Clipboard history";
  title: string;
  subtitle?: string;
  icon: string;
  hint?: string;
  run: () => void | Promise<void>;
}

const GROUP_ORDER: CommandItem["group"][] = [
  "Navigate",
  "Actions",
  "Appearance",
  "Clipboard history",
];

function snippet(text: string): string {
  const oneLine = text.replace(/\s+/g, " ").trim();
  if (!oneLine) return "(empty)";
  return oneLine.length > 76 ? `${oneLine.slice(0, 75)}…` : oneLine;
}

export function CommandPalette({
  open,
  onClose,
  status,
  history,
  theme,
  setView,
  onCopyHistory,
  onTogglePause,
  onOpenReceived,
  onThemeChange,
  onError,
}: {
  open: boolean;
  onClose: () => void;
  status: StatusDto | null;
  history: HistoryDto[];
  theme: ThemePref;
  setView: (view: View) => void;
  onCopyHistory: (entry: HistoryDto) => void | Promise<void>;
  onTogglePause: (paused: boolean) => void | Promise<void>;
  onOpenReceived: () => void | Promise<void>;
  onThemeChange: (theme: ThemePref) => void;
  onError: (message: string) => void;
}) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  // Reset the query each time the palette opens and focus the input.
  useEffect(() => {
    if (!open) return;
    setQuery("");
    setActive(0);
    const timer = window.setTimeout(() => inputRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [open]);

  const { grouped, flat } = useMemo(() => {
    const commands: CommandItem[] = [
      {
        id: "go-clipboard",
        group: "Navigate",
        title: "Go to Clipboard",
        subtitle: "History, search and collections",
        icon: "clipboard",
        run: () => setView("clipboard"),
      },
      {
        id: "go-devices",
        group: "Navigate",
        title: "Go to Devices",
        subtitle: "Trusted devices, quick send and file transfer",
        icon: "devices",
        run: () => setView("devices"),
      },
      {
        id: "go-pair",
        group: "Navigate",
        title: "Go to Pair a device",
        subtitle: "Open a pairing window and show the QR code",
        icon: "pair",
        run: () => setView("pair"),
      },
      {
        id: "go-settings",
        group: "Navigate",
        title: "Go to Settings",
        subtitle: "Appearance, privacy, history and received files",
        icon: "settings",
        run: () => setView("settings"),
      },
    ];
    if (status) {
      const paused = status.settings.sync_paused;
      commands.push({
        id: "toggle-pause",
        group: "Actions",
        title: paused ? "Resume clipboard sync" : "Pause clipboard sync",
        subtitle: paused
          ? "Capture copies and apply incoming items again"
          : "Keep history locally without capturing or sending copies",
        icon: paused ? "play" : "pause",
        run: () => onTogglePause(!paused),
      });
    }
    commands.push({
      id: "open-received",
      group: "Actions",
      title: "Open received files folder",
      subtitle: "Show verified incoming files in File Explorer",
      icon: "folder",
      run: () => onOpenReceived(),
    });
    const themes: Array<{ key: ThemePref; label: string; icon: string }> = [
      { key: "system", label: "System", icon: "monitor" },
      { key: "light", label: "Light", icon: "sun" },
      { key: "dark", label: "Dark", icon: "moon" },
    ];
    for (const option of themes) {
      commands.push({
        id: `theme-${option.key}`,
        group: "Appearance",
        title: `Theme: ${option.label}`,
        subtitle:
          option.key === "system"
            ? "Follow the Windows light or dark setting"
            : option.key === "light"
              ? "Always use the light palette"
              : "Always use the dark palette",
        icon: option.icon,
        hint: theme === option.key ? "Active" : undefined,
        run: () => onThemeChange(option.key),
      });
    }

    const q = query.trim().toLowerCase();
    const terms = q.split(/\s+/).filter(Boolean);
    const matches = (fields: string) =>
      terms.every((term) => fields.toLowerCase().includes(term));

    const visibleCommands = commands.filter((item) =>
      matches(`${item.title} ${item.subtitle ?? ""} ${item.group}`),
    );

    const orderedHistory = [...history].sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      return b.received_at_ms - a.received_at_ms;
    });
    const historyItems: CommandItem[] = orderedHistory
      .filter((entry) =>
        matches(
          `${entry.text} ${entry.origin_device_name} ${entry.source_device_name ?? ""} ${
            entry.collection ?? ""
          } ${entry.kind}`,
        ),
      )
      .slice(0, q ? 8 : 4)
      .map((entry) => ({
        id: `history-${entry.id}`,
        group: "Clipboard history",
        title: snippet(entry.text),
        subtitle: `${
          entry.source === "remote" && entry.source_device_name
            ? `from ${entry.source_device_name}`
            : "copied on this PC"
        } · ${relativeTime(entry.received_at_ms)} · Enter to copy`,
        icon: entry.kind === "link" ? "link" : entry.kind === "code" ? "code" : "text",
        hint: entry.pinned ? "Pinned" : entry.favorite ? "Favourite" : undefined,
        run: () => onCopyHistory(entry),
      }));

    let index = 0;
    const groupedItems = GROUP_ORDER.map((name) => ({
      name,
      items: [...visibleCommands, ...historyItems]
        .filter((item) => item.group === name)
        .map((item) => ({ item, index: index++ })),
    })).filter((group) => group.items.length > 0);

    return {
      grouped: groupedItems,
      flat: groupedItems.flatMap((group) => group.items.map((entry) => entry.item)),
    };
  }, [history, onCopyHistory, onOpenReceived, onThemeChange, onTogglePause, query, setView, status, theme]);

  const boundedActive = flat.length === 0 ? 0 : Math.min(active, flat.length - 1);

  useEffect(() => {
    setActive(0);
  }, [query]);

  useEffect(() => {
    if (!open) return;
    const el = listRef.current?.querySelector<HTMLElement>(`[data-index="${boundedActive}"]`);
    el?.scrollIntoView({ block: "nearest" });
  }, [boundedActive, open, query]);

  if (!open) return null;

  const runItem = (item: CommandItem) => {
    onClose();
    void (async () => {
      try {
        await item.run();
      } catch (e) {
        onError(errorText(e));
      }
    })();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (flat.length) setActive((boundedActive + 1) % flat.length);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      if (flat.length) setActive((boundedActive - 1 + flat.length) % flat.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const item = flat[boundedActive];
      if (item) runItem(item);
    } else if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "Tab") {
      // Keep keyboard focus inside the palette while it is open.
      e.preventDefault();
    }
  };

  return (
    <div
      className="palette-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Quick actions"
        onKeyDown={onKeyDown}
      >
        <div className="palette-input-row">
          <Icon name="search" size={18} />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Type a command or search clipboard history…"
            aria-label="Search commands and clipboard history"
            autoComplete="off"
            spellCheck={false}
          />
          <kbd>Esc</kbd>
        </div>
        <div className="palette-list" ref={listRef} role="listbox" aria-label="Commands and clips">
          {flat.length === 0 ? (
            <div className="palette-empty">
              No commands or clips match &ldquo;{query.trim()}&rdquo;.
            </div>
          ) : (
            grouped.map((group) => (
              <div key={group.name} className="palette-group">
                <div className="palette-group-label">{group.name}</div>
                {group.items.map(({ item, index }) => {
                  const isActive = index === boundedActive;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      role="option"
                      aria-selected={isActive}
                      data-index={index}
                      className={`palette-item ${isActive ? "active" : ""}`}
                      onMouseMove={() => {
                        if (boundedActive !== index) setActive(index);
                      }}
                      onClick={() => runItem(item)}
                    >
                      <span className="palette-item-icon">
                        <Icon name={item.icon} size={15} />
                      </span>
                      <span className="palette-item-text">
                        <strong>{item.title}</strong>
                        {item.subtitle && <span>{item.subtitle}</span>}
                      </span>
                      {item.hint && <span className="palette-item-hint">{item.hint}</span>}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>
        <div className="palette-foot">
          <span>
            <kbd>↑</kbd> <kbd>↓</kbd> navigate
          </span>
          <span>
            <kbd>Enter</kbd> run
          </span>
          <span>
            <kbd>Esc</kbd> close
          </span>
        </div>
      </div>
    </div>
  );
}

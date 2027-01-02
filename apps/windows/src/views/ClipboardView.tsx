import { useMemo, useState } from "react";
import { Icon, KindIcon } from "../icons";
import type { HistoryDto, HistoryUiFilter, StatusDto } from "../types";
import { EmptyState } from "../ui";
import { matchesFilter, relativeTime } from "../util";

type HistoryAction = (
  action: string,
  opts?: { id?: string; flag?: boolean; value?: string },
) => Promise<void>;

function HistoryCard({
  entry,
  onAction,
  onSend,
}: {
  entry: HistoryDto;
  onAction: HistoryAction;
  onSend: (entry: HistoryDto) => Promise<void>;
}) {
  const [editingCollection, setEditingCollection] = useState(false);
  const [collectionDraft, setCollectionDraft] = useState(entry.collection ?? "");
  const [expanded, setExpanded] = useState(false);
  const lines = entry.text.split("\n").length;
  const canExpand = entry.text.length > 280 || lines > 5;
  const deviceLabel =
    entry.source === "remote" && entry.source_device_name
      ? `from ${entry.source_device_name}`
      : `copied on ${entry.origin_device_name}`;

  const saveCollection = async () => {
    await onAction("set_collection", { id: entry.id, value: collectionDraft.trim() });
    setEditingCollection(false);
  };

  return (
    <article className={`history-card ${entry.pinned ? "is-pinned" : ""}`}>
      <span className={`kind-orb kind-${entry.kind}`} title={entry.kind} aria-hidden="true">
        <KindIcon kind={entry.kind} size={16} />
      </span>
      <div className="history-main">
        <div className="history-meta">
          <span className="kind-label">{entry.kind}</span>
          <span className={`source-pill ${entry.source === "remote" ? "remote" : "local"}`}>
            {entry.source === "remote" ? "received" : "local"}
          </span>
          {entry.pinned && (
            <span className="flag-pill">
              <Icon name="pin" size={11} /> pinned
            </span>
          )}
          {entry.favorite && (
            <span className="flag-pill star">
              <Icon name="star" size={11} /> favourite
            </span>
          )}
          {entry.collection && (
            <span className="flag-pill collection">
              <Icon name="folder" size={11} /> {entry.collection}
            </span>
          )}
          <span className="meta-spacer" />
          <span className="meta-text">{deviceLabel}</span>
          <span className="meta-dot">·</span>
          <span className="meta-text" title={new Date(entry.received_at_ms).toLocaleString()}>
            {relativeTime(entry.received_at_ms)}
          </span>
          <span className="meta-dot">·</span>
          <span className="meta-text">{entry.byte_len.toLocaleString()} B</span>
        </div>
        <pre className={`history-text kind-${entry.kind} ${expanded ? "is-expanded" : ""}`}>
          {entry.text}
        </pre>
        {canExpand && (
          <button
            className="text-button"
            onClick={() => setExpanded((value) => !value)}
            aria-expanded={expanded}
          >
            {expanded ? "Show less" : "Show more"}
            <Icon name={expanded ? "chevronDown" : "chevronRight"} size={13} />
          </button>
        )}
        {editingCollection && (
          <form
            className="collection-form"
            onSubmit={(e) => {
              e.preventDefault();
              void saveCollection();
            }}
          >
            <input
              autoFocus
              value={collectionDraft}
              maxLength={48}
              placeholder="Collection name (empty to remove)"
              aria-label="Collection name"
              onChange={(e) => setCollectionDraft(e.target.value)}
            />
            <button type="submit" className="button small primary">
              Save
            </button>
            <button
              type="button"
              className="button small ghost"
              onClick={() => setEditingCollection(false)}
            >
              Cancel
            </button>
          </form>
        )}
      </div>
      <div className="history-actions">
        <button
          className="icon-button"
          title="Copy to clipboard"
          aria-label="Copy to clipboard"
          onClick={() => void onAction("copy", { id: entry.id })}
        >
          <Icon name="copy" size={17} />
        </button>
        <button
          className="icon-button"
          title="Send to connected devices"
          aria-label="Send to connected devices"
          onClick={() => void onSend(entry)}
        >
          <Icon name="send" size={17} />
        </button>
        <button
          className={`icon-button ${entry.pinned ? "active" : ""}`}
          title={entry.pinned ? "Unpin" : "Pin"}
          aria-label={entry.pinned ? "Unpin" : "Pin"}
          onClick={() => void onAction("pin", { id: entry.id, flag: !entry.pinned })}
        >
          <Icon name="pin" size={17} />
        </button>
        <button
          className={`icon-button ${entry.favorite ? "active star" : ""}`}
          title={entry.favorite ? "Remove favourite" : "Favourite"}
          aria-label={entry.favorite ? "Remove favourite" : "Favourite"}
          onClick={() => void onAction("favorite", { id: entry.id, flag: !entry.favorite })}
        >
          <Icon name="star" size={17} />
        </button>
        <button
          className="icon-button"
          title="Collection"
          aria-label="Edit collection"
          onClick={() => {
            setCollectionDraft(entry.collection ?? "");
            setEditingCollection((value) => !value);
          }}
        >
          <Icon name="folder" size={17} />
        </button>
        <button
          className="icon-button danger"
          title="Delete from history"
          aria-label="Delete from history"
          onClick={() => void onAction("delete", { id: entry.id })}
        >
          <Icon name="trash" size={17} />
        </button>
      </div>
    </article>
  );
}

export function ClipboardView({
  history,
  status,
  onAction,
  onSendHistory,
  goPair,
}: {
  history: HistoryDto[];
  status: StatusDto;
  onAction: HistoryAction;
  onSendHistory: (entry: HistoryDto) => Promise<void>;
  goPair: () => void;
}) {
  const [filter, setFilter] = useState<HistoryUiFilter>({
    query: "",
    kind: "all",
    source: "all",
    collection: null,
  });

  const collections = useMemo(() => {
    const names = new Set<string>();
    history.forEach((h) => h.collection && names.add(h.collection));
    return [...names].sort((a, b) => a.localeCompare(b));
  }, [history]);

  const filtered = useMemo(() => {
    const list = history.filter((h) => matchesFilter(h, filter));
    return list.sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      return b.received_at_ms - a.received_at_ms;
    });
  }, [history, filter]);

  const stats = useMemo(
    () => ({
      total: history.length,
      pinned: history.filter((h) => h.pinned).length,
      favorites: history.filter((h) => h.favorite).length,
      online: status.peers.length,
      trusted: status.devices.length,
    }),
    [history, status.peers.length, status.devices.length],
  );

  const kinds: Array<{ key: HistoryUiFilter["kind"]; label: string }> = [
    { key: "all", label: "All types" },
    { key: "text", label: "Text" },
    { key: "link", label: "Links" },
    { key: "code", label: "Code" },
  ];
  const sources: Array<{ key: HistoryUiFilter["source"]; label: string }> = [
    { key: "all", label: "Everywhere" },
    { key: "local", label: "This PC" },
    { key: "remote", label: "Received" },
    { key: "pinned", label: "Pinned" },
    { key: "favorites", label: "Favourites" },
  ];

  return (
    <div className="view">
      <div className="stats-grid">
        <div className="stat-card tone-indigo">
          <span className="stat-icon">
            <Icon name="clipboard" size={18} />
          </span>
          <div className="stat-body">
            <span className="stat-label">Saved clips</span>
            <strong className="stat-value">{stats.total}</strong>
            <span className="stat-sub">
              {stats.total === 0 ? "Nothing captured yet" : "Stored on this PC only"}
            </span>
          </div>
        </div>
        <div className="stat-card tone-amber">
          <span className="stat-icon">
            <Icon name="pin" size={18} />
          </span>
          <div className="stat-body">
            <span className="stat-label">Pinned</span>
            <strong className="stat-value">{stats.pinned}</strong>
            <span className="stat-sub">Kept through cleanup</span>
          </div>
        </div>
        <div className="stat-card tone-rose">
          <span className="stat-icon">
            <Icon name="star" size={18} />
          </span>
          <div className="stat-body">
            <span className="stat-label">Favourites</span>
            <strong className="stat-value">{stats.favorites}</strong>
            <span className="stat-sub">Starred for later</span>
          </div>
        </div>
        <div className="stat-card tone-emerald">
          <span className="stat-icon">
            <Icon name="zap" size={18} />
          </span>
          <div className="stat-body">
            <span className="stat-label">Connected now</span>
            <strong className="stat-value">{stats.online}</strong>
            <span className="stat-sub">
              {stats.trusted === 0
                ? "No trusted devices yet"
                : `${stats.trusted} trusted device${stats.trusted === 1 ? "" : "s"}`}
            </span>
          </div>
        </div>
      </div>

      <div className="toolbar toolbar-card">
        <div className="search-box">
          <Icon name="search" size={17} />
          <input
            type="search"
            placeholder="Search clipboard history…"
            aria-label="Search clipboard history"
            value={filter.query}
            onChange={(e) => setFilter((f) => ({ ...f, query: e.target.value }))}
          />
          {filter.query && (
            <button
              className="icon-button"
              aria-label="Clear search"
              onClick={() => setFilter((f) => ({ ...f, query: "" }))}
            >
              <Icon name="close" size={14} />
            </button>
          )}
        </div>
        <div className="toolbar-right">
          {history.length > 0 && (
            <button
              className="button ghost danger-text"
              onClick={() => {
                if (window.confirm("Delete all history entries that are not pinned or favourite?")) {
                  void onAction("clear_unpinned");
                }
              }}
            >
              <Icon name="trash" size={15} /> Clear unpinned
            </button>
          )}
        </div>
      </div>

      <div className="filter-row">
        <div className="chip-group" role="group" aria-label="Content type">
          {kinds.map((k) => (
            <button
              key={k.key}
              className={`chip ${filter.kind === k.key ? "selected" : ""}`}
              aria-pressed={filter.kind === k.key}
              onClick={() => setFilter((f) => ({ ...f, kind: k.key }))}
            >
              {k.label}
            </button>
          ))}
        </div>
        <div className="chip-group" role="group" aria-label="Source">
          {sources.map((s) => (
            <button
              key={s.key}
              className={`chip ${filter.source === s.key ? "selected" : ""}`}
              aria-pressed={filter.source === s.key}
              onClick={() => setFilter((f) => ({ ...f, source: s.key }))}
            >
              {s.label}
            </button>
          ))}
        </div>
        {collections.length > 0 && (
          <div className="chip-group" role="group" aria-label="Collection">
            <button
              className={`chip ${filter.collection === null ? "selected" : ""}`}
              aria-pressed={filter.collection === null}
              onClick={() => setFilter((f) => ({ ...f, collection: null }))}
            >
              All collections
            </button>
            {collections.map((c) => (
              <button
                key={c}
                className={`chip ${filter.collection === c ? "selected" : ""}`}
                aria-pressed={filter.collection === c}
                onClick={() =>
                  setFilter((f) => ({ ...f, collection: f.collection === c ? null : c }))
                }
              >
                {c}
              </button>
            ))}
          </div>
        )}
        {history.length > 0 && (
          <span className="filter-count" aria-live="polite">
            {filtered.length} of {history.length}
          </span>
        )}
      </div>

      {history.length === 0 ? (
        <EmptyState
          icon="clipboard"
          title="Your clipboard history starts here"
          action={
            <button className="button primary" onClick={goPair}>
              <Icon name="pair" size={16} /> Pair a device
            </button>
          }
        >
          Copy any text on this PC and it appears here instantly. Pair a phone or another PC to
          continue where you left off — encrypted end to end.
        </EmptyState>
      ) : filtered.length === 0 ? (
        <EmptyState
          compact
          title="No matches"
          action={
            <button
              className="button ghost"
              onClick={() =>
                setFilter({ query: "", kind: "all", source: "all", collection: null })
              }
            >
              Reset filters
            </button>
          }
        >
          Try a different search term or clear the filters.
        </EmptyState>
      ) : (
        <div className="history-list">
          {filtered.map((entry) => (
            <HistoryCard key={entry.id} entry={entry} onAction={onAction} onSend={onSendHistory} />
          ))}
        </div>
      )}

      {history.length > 0 && (
        <div className="tip-bar">
          <Icon name="sparkles" size={15} />
          <span>
            Tip: press <kbd>Ctrl</kbd> <kbd>K</kbd> for quick actions, or drag a file from
            Explorer onto a connected device chip to send it.
          </span>
        </div>
      )}
    </div>
  );
}

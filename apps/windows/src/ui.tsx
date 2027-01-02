import type { ReactNode } from "react";
import { Icon } from "./icons";
import type { ToastPayload, TransferProgressEvent } from "./types";
import { clampPercent, formatBytes, isTerminalPhase, phaseLabel } from "./util";

export type ToastItem = ToastPayload & { id: number };

/** A transfer row kept by the app while it is active or briefly after it ends. */
export type TransferRow = TransferProgressEvent & { key: string; updatedAt: number };

/* ------------------------------------------------------------------ switch */

/**
 * Accessible pill switch. Renders a real checkbox with `role="switch"` so it
 * works inside a surrounding `<label>` row (clicking the row toggles it).
 */
export function Switch({
  checked,
  onChange,
  disabled = false,
  label,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  label: string;
}) {
  return (
    <span className={`switch ${checked ? "on" : ""}`}>
      <input
        type="checkbox"
        role="switch"
        aria-label={label}
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span className="switch-track" aria-hidden="true">
        <span className="switch-thumb" />
      </span>
    </span>
  );
}

/* -------------------------------------------------------------- progress */

export function ProgressBar({
  value,
  max,
  tone = "accent",
  indeterminate = false,
}: {
  value: number;
  max: number;
  tone?: "accent" | "success" | "danger" | "warning";
  indeterminate?: boolean;
}) {
  const pct = indeterminate ? 0 : clampPercent(value, max);
  return (
    <div
      className={`progress tone-${tone} ${indeterminate ? "is-indeterminate" : ""}`}
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={indeterminate ? undefined : pct}
    >
      <span className="progress-fill" style={indeterminate ? undefined : { width: `${pct}%` }} />
    </div>
  );
}

/* ---------------------------------------------------------------- toasts */

const TOAST_ICON: Record<ToastPayload["kind"], string> = {
  info: "info",
  success: "checkCircle",
  warning: "alert",
  error: "xCircle",
};

export function Toasts({
  items,
  dismiss,
}: {
  items: ToastItem[];
  dismiss: (id: number) => void;
}) {
  return (
    <div className="toast-stack" aria-live="polite">
      {items.map((t) => (
        <div
          key={t.id}
          className={`toast toast-${t.kind}`}
          role={t.kind === "error" || t.kind === "warning" ? "alert" : "status"}
        >
          <span className="toast-icon">
            <Icon name={TOAST_ICON[t.kind]} size={15} />
          </span>
          <span className="toast-text">{t.message}</span>
          <button
            className="icon-button"
            onClick={() => dismiss(t.id)}
            aria-label="Dismiss notification"
          >
            <Icon name="close" size={13} />
          </button>
          <span className="toast-life" aria-hidden="true" />
        </div>
      ))}
    </div>
  );
}

/* ---------------------------------------------------------- transfer dock */

export function transferTone(
  row: Pick<TransferProgressEvent, "phase">,
): "accent" | "success" | "danger" {
  if (row.phase === "done") return "success";
  if (row.phase === "failed" || row.phase === "declined") return "danger";
  return "accent";
}

/**
 * Floating live progress panel for file transfers (bottom-left, clear of the
 * bottom-right toasts). Finished rows stay briefly and can be dismissed.
 */
export function TransferDock({
  items,
  onDismiss,
  onOpenReceived,
}: {
  items: TransferRow[];
  onDismiss: (key: string) => void;
  onOpenReceived: () => void;
}) {
  if (items.length === 0) return null;
  return (
    <aside className="transfer-dock" aria-label="File transfers" aria-live="polite">
      <div className="transfer-dock-head">
        <span>
          <Icon name="layers" size={14} /> Transfers
        </span>
        <button className="link-button" onClick={onOpenReceived}>
          <Icon name="folder" size={13} /> Received folder
        </button>
      </div>
      {items.map((t) => {
        const terminal = isTerminalPhase(t.phase);
        const pct = clampPercent(t.bytes_done, t.bytes_total);
        const searching = t.phase === "offering";
        return (
          <div key={t.key} className={`transfer-row is-${t.phase}`}>
            <div className="transfer-row-head">
              <span className="transfer-dir">
                <Icon name={t.direction === "send" ? "upload" : "download"} size={15} />
              </span>
              <div className="transfer-info">
                <strong title={t.file_name}>{t.file_name}</strong>
                <small>
                  {t.direction === "send" ? "To" : "From"} {t.peer_name} · {phaseLabel(t)}
                </small>
              </div>
              {terminal ? (
                <button
                  className="icon-button tiny"
                  aria-label="Dismiss transfer"
                  onClick={() => onDismiss(t.key)}
                >
                  <Icon name="close" size={12} />
                </button>
              ) : (
                <span className="transfer-pct">{searching ? "…" : `${pct}%`}</span>
              )}
            </div>
            <ProgressBar
              value={t.bytes_done}
              max={t.bytes_total}
              tone={transferTone(t)}
              indeterminate={searching}
            />
            <div className="transfer-row-foot">
              <span>
                {t.bytes_total > 0
                  ? `${formatBytes(t.bytes_done)} of ${formatBytes(t.bytes_total)}`
                  : "Empty file"}
              </span>
              <span>{pct}%</span>
            </div>
          </div>
        );
      })}
    </aside>
  );
}

/* ------------------------------------------------------------ empty state */

export function EmptyState({
  icon,
  title,
  children,
  action,
  compact = false,
}: {
  icon?: string;
  title: string;
  children?: ReactNode;
  action?: ReactNode;
  compact?: boolean;
}) {
  return (
    <div className={`empty-state ${compact ? "compact" : ""}`}>
      {icon && (
        <div className="empty-art" aria-hidden="true">
          <Icon name={icon} size={compact ? 24 : 32} />
        </div>
      )}
      <h3>{title}</h3>
      {children && <p>{children}</p>}
      {action && <div className="empty-action">{action}</div>}
    </div>
  );
}

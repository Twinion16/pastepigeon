import { Icon, PlatformIcon } from "./icons";
import type { PeerDto } from "./types";
import { platformLabel } from "./util";

export interface DragState {
  active: boolean;
  targetId: string | null;
  count: number;
}

/**
 * Full-window overlay shown while files are dragged over the app. The veil
 * ignores pointer events, and the device chips are real hit targets: the app
 * resolves the hovered chip with `elementFromPoint` against `[data-drop-device]`,
 * so the user can drop directly onto the device they want.
 */
export function DropOverlay({ drag, peers }: { drag: DragState; peers: PeerDto[] }) {
  if (!drag.active) return null;
  const files = drag.count === 1 ? "1 file" : `${drag.count} files`;
  const single = peers.length === 1 && !drag.targetId ? peers[0] : null;

  return (
    <div className="drop-overlay" aria-hidden="true">
      <div className="drop-veil" />
      <div className="drop-panel">
        <span className="drop-art">
          <Icon name="upload" size={24} />
        </span>
        {peers.length === 0 ? (
          <>
            <div className="drop-heading">
              <strong>No device can receive files right now</strong>
              <span>
                Connect a trusted device that supports file transfer, then drag the file again to
                send it encrypted end to end.
              </span>
            </div>
          </>
        ) : (
          <>
            <div className="drop-heading">
              <strong>
                {drag.targetId || single
                  ? `Drop to send ${files} to ${
                      (peers.find((p) => p.device_id === (drag.targetId ?? single?.device_id))
                        ?.name ?? "this device")
                    }`
                  : `Drop ${files} onto a device to send`}
              </strong>
              <span>
                {drag.targetId || single
                  ? "Release to offer the file over your encrypted link. Only the first file is sent."
                  : "Move the pointer over a device below and release. Only the first file is sent."}
              </span>
            </div>
            <div className="drop-targets">
              {peers.map((peer) => (
                <span
                  key={peer.device_id}
                  data-drop-device={peer.device_id}
                  className={`drop-target ${
                    drag.targetId === peer.device_id ||
                    (single && peer.device_id === single.device_id)
                      ? "is-target"
                      : ""
                  }`}
                >
                  <PlatformIcon platform={peer.platform} size={17} />
                  <span>{peer.name}</span>
                  <small>{platformLabel(peer.platform)}</small>
                </span>
              ))}
            </div>
            <span className="drop-hint">
              {drag.count > 1
                ? "Multiple files dropped — PastePigeon sends one file per transfer."
                : "Files stay private: encrypted in transit, never added to clipboard history."}
            </span>
          </>
        )}
      </div>
    </div>
  );
}

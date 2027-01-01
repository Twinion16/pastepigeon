# PastePigeon protocol v1 — encrypted clipboard sync

**Status:** implemented in `crates/pigeon-core` (wire version `pastepigeon/1`)  
**Applies to:** `pigeon-core`, `pigeon-cli`, Windows desktop app; Android and iOS clients are expected to implement the same wire protocol.

This document is the normative description of how two PastePigeon devices pair and exchange clipboard items in protocol v1. The reference implementation lives in `crates/pigeon-core/src/`.

---

## 1. Goals and non-goals

**Goals**

- Mutual authentication and end-to-end confidentiality/integrity for every clipboard item using a single, well-reviewed Noise suite.
- First-time pairing by QR code or link with an explicit, user-verified 6-digit short authentication string (SAS) on **both** devices.
- Trusted reconnects that do not require re-pairing.
- Loop-safe bidirectional text sync with per-device permissions.
- Small, auditable surface: pairwise sessions, one JSON message per encrypted Noise frame, no custom cryptography.

**Non-goals for v1**

- Images, files, rich clipboard formats (planned for later protocol versions).
- Multi-hop relay, NAT traversal, store-and-forward servers. v1 runs directly over TCP on a LAN or reachable VPN.
- Discovery (mDNS). Users supply the host address via the pairing link or the devices list.
- Group/mesh sessions. Every session is strictly pairwise.
- Hiding traffic metadata (IP addresses, timing, message sizes, and the fact that two devices talk) from the local network.

---

## 2. Cryptographic profile

| Primitive | Choice |
|---|---|
| Handshake | Noise XX (`Noise_XX_25519_ChaChaPoly_BLAKE2s`, `snow` 0.9) |
| Prologue | ASCII `PastePigeon/1 pairwise channel` |
| Device identity | Static X25519 key pair generated at first launch; private key never leaves the device |
| Transport cipher | ChaCha20-Poly1305 with Noise transport nonces (one message per frame) |
| Hashing | BLAKE3 (device ids, content hashes, SAS key derivation) |
| SAS | `BLAKE3::derive_key("PastePigeon SAS v1", handshake_hash)`, first 4 bytes as big-endian `u32` mod `1_000_000`, zero-padded to 6 digits |
| Randomness | OS CSPRNG via `rand::thread_rng()` (device keys via `snow`) |

**Device ID.** `device_id = hex(BLAKE3(static_public_key)[0..16])` — 32 lowercase hex characters. It is an identifier derived from the key, not a secret and not an authenticator on its own; authentication comes from the Noise handshake and the trust store.

**Session properties.** Noise XX authenticates both static keys, provides forward secrecy through ephemeral keys, and hides the identity keys from passive observers. Every transport frame is a separate Noise transport message; because Noise transport nonces are implicit and sequential, replayed, reordered, or truncated frames fail decryption and break the session.

**No custom cryptography.** SAS derivation, frame layout, and trust persistence are the only bespoke pieces.

---

## 3. Pairing link and QR code

A host opens a **pairing window** (one-time offer) and shows a QR code plus the equivalent link:

```text
pastepigeon://pair?v=1&host=<ip:port>&token=<token>&name=<name>&pk=<host-static-public-key>
```

| Parameter | Encoding | Meaning |
|---|---|---|
| `v` | decimal | Link version, must be `1` |
| `host` | percent-encoded `IP:port` | Address the joining device connects to (IPv6 in `[..]:port` form) |
| `token` | percent-encoded base64url (no padding) | 16 random bytes, single-use, valid only while the window is open |
| `name` | percent-encoded UTF-8 | Host display name shown during pairing (1–64 chars, control characters stripped) |
| `pk` | percent-encoded base64url (no padding) | Host static X25519 public key, 32 bytes |

All parameter values are percent-encoded with the non-alphanumeric set (`.` becomes `%2E`, etc.). Parsers must reject duplicate parameters, unknown versions, malformed addresses/tokens/keys, and links longer than 2048 characters; unknown extra parameters are ignored for forward compatibility.

**What the link protects against.** `pk` pins the host's static key, so a joining device rejects any responder whose Noise static key differs from `pk` before the user is asked anything. `token` authorises the pairing attempt: only a device that scanned/saw the current QR can start pairing, and the token is consumed after one successful pairing. The token is **not** an encryption key and does not replace the SAS check.

**Lifetime.** The host chooses a TTL (Windows UI: 120–3600 s, default 300 s; CLI: `--ttl`, default 300 s). A closed or expired window can never be reopened with the same token. Opening a new window invalidates any unused old one.

---

## 4. Transport and framing

- **Transport:** TCP. Default listening port `47823` (`0.0.0.0`). Clients connect outgoing to `host:port` from the link.
- **Roles:** the accepting side (`host`, Noise responder / XX initiator pattern-wise the **responder**) and the connecting side (`guest`, Noise **initiator**). Note the Noise term "initiator" is the connecting device.
- **Framing:** every message is preceded by a 4-byte big-endian unsigned length.
  - During the handshake, frames are raw Noise handshake messages capped at `MAX_HANDSHAKE_FRAME_BYTES = 4096` bytes.
  - After the handshake, each frame is one Noise transport ciphertext carrying one JSON `WireMessage`; plaintext is capped at `MAX_MESSAGE_BYTES = 131072` (128 KiB) and the wire frame at `MAX_FRAME_BYTES = 131136` bytes. Zero-length frames are a protocol error. A length larger than the applicable cap must be rejected before allocating the buffer.
- **Timeouts:** connect (8 s), handshake read/write (20 s) in the core. After admission, the CLI bounds idle sessions (30 min); the Windows app keeps sessions open while the peer stays connected.
- **Direction:** messages are independent; request/response pairs (`ClipboardUpdate`/`ClipboardAck`, `Ping`/`Pong`) may be interleaved with unrelated messages.

---

## 5. Handshake and admission

```text
guest (Noise initiator)                              host (Noise responder)
──────────────────────                              ─────────────────────
  ── e ──────────────────────────────────────────────▶
  ◀──────────────────────────── e, ee, s, es ────────
  (guest verifies host static key == pk from link)
  ── s, se ──────────────────────────────────────────▶
  ══════ both derive handshake_hash → SAS (6 digits) ══════
  ── Hello {protocol, device_id, name, platform,
            pairing_token} ──────────────────────────▶
  ◀─────────────────────────── HelloAck {accepted, …}
  ... pairing only: SasConfirm exchange, see §5.2 ...
```

The Noise handshake itself carries no payload. Completing it proves possession of both static private keys and yields the session keys and handshake hash.

### 5.1 Hello / HelloAck

After the handshake, the guest sends **`Hello`** over the encrypted channel:

```json
{
  "type": "hello",
  "protocol": "pastepigeon/1",
  "device_id": "…32 hex…",
  "device_name": "My phone",
  "platform": "android",
  "pairing_token": "…base64url 16 bytes, or null…"
}
```

The host checks:

1. `protocol == "pastepigeon/1"` — otherwise rejects with `unsupported_protocol`.
2. `device_id` equals the id derived from the **authenticated** Noise remote static key — otherwise `device_id_mismatch`. Self-reported identity fields are never trusted without this check.
3. Routes on `pairing_token`:
   - `null` → **trusted reconnect** path (§5.3).
   - present → **pairing** path (§5.2).

Rejections are sent as `HelloAck { accepted: false, reason: "<code>" }` over the encrypted channel before the connection is closed. The defined reason codes are: `expected_hello`, `unsupported_protocol`, `device_id_mismatch`, `not_trusted`, `pairing_not_open`, `pairing_invalid_or_expired`, `pairing_not_confirmed`.

`HelloAck`:

```json
{
  "type": "hello_ack",
  "protocol": "pastepigeon/1",
  "device_id": "…32 hex…",
  "device_name": "My PC",
  "platform": "windows",
  "accepted": true,
  "pairing_required": true,
  "trusted": false,
  "reason": null
}
```

`HelloAck` is not itself encrypted proof of the host key — that proof is the Noise handshake, with the guest pinning the expected host key from either the pairing link (`pk`) or the trust store entry for the requested `host_device_id`.

### 5.2 Pairing path (`pairing_token` present)

1. The host requires an open offer. Missing offer → `pairing_not_open`. The token must match the current offer in constant time, be unused, and be unexpired (`now_ms <= expires_at_ms`) → otherwise `pairing_invalid_or_expired`.
2. Host replies `HelloAck { accepted: true, pairing_required: true, trusted: false }`.
3. Both sides compute the same 6-digit SAS from the Noise handshake hash and show it to their users, along with the peer's claimed name, platform, and device id.
4. Each side obtains a local approve/decline decision (the Windows app shows a modal that brings the window to the front; the CLI prompts on stdin unless `--yes`; the prompt times out after 120 s in the Windows app).
5. Each side sends `SasConfirm { approved: <bool> }` and waits for the peer's `SasConfirm`. A non-`SasConfirm` reply or disconnect counts as decline.
6. The session is admitted **only if both sides approved**. Otherwise both sides fail with `pairing_not_confirmed`, the token is **not** consumed, and no trust entries are written.
7. On success the host marks the offer used and the pairing window closes; both sides upsert the peer into their local trust store with default permissions (`clipboard_sync=true`, `auto_apply=true`, `receive_files=true` — file transfer is not implemented yet and the permission is reserved). Guest trust entries record the host's static key and display name.

The SAS comparison is what protects against a man-in-the-middle on first pairing. The pairing link already pins the host key, so an active attacker would need to have the guest connect to a different host key, which the pin check rejects. The reverse direction matters too: the host does not know the guest's key in advance, which is why **both** sides compare the SAS before trusting.

### 5.3 Trusted reconnect (`pairing_token: null`)

- The host looks up the **authenticated** remote static key in its trust store. No entry → `HelloAck { accepted: false, reason: "not_trusted" }`.
- A match → `HelloAck { accepted: true, pairing_required: false, trusted: true }` and the session is immediately active. No SAS prompt is shown and no new trust entry is created.
- The connecting side (`connect_trusted`) must know the host's device id up front. It looks up that device in its own trust store, pins the stored static key during the handshake, and verifies `HelloAck.protocol`, `HelloAck.device_id == device_id_from_public(remote_static) == requested host id`, `accepted && trusted && !pairing_required`.
- `connect_to_host` (using a fresh link) also accepts a `pairing_required: false, trusted: true` reply only if the pinned static key is already in the local trust store under the same device id — this handles re-scanning a link for an already-paired device without creating a duplicate trust entry.

Trust is symmetric: forgetting a device on either side causes `not_trusted` on the next reconnect and the pair must be established again with a fresh link.

---

## 6. Session messages

All messages are JSON objects with a `"type"` tag (`snake_case`).

| `type` | Fields | Direction | Purpose |
|---|---|---|---|
| `hello` | `protocol`, `device_id`, `device_name`, `platform`, `pairing_token?` | guest → host | Admission request |
| `hello_ack` | `protocol`, `device_id`, `device_name`, `platform`, `accepted`, `pairing_required`, `trusted`, `reason?` | host → guest | Admission result |
| `sas_confirm` | `approved: bool` | both | SAS decision during pairing |
| `clipboard_update` | `item: ClipboardItem` | both | A copied item to store (and optionally apply) |
| `clipboard_ack` | `item_id`, `status`, `reason?` | both | Result of a `clipboard_update` |
| `ping` | `nonce: u64` | both | Liveness check |
| `pong` | `nonce: u64` | both | Echoes `ping.nonce` |
| `goodbye` | `reason?` | both | Graceful close; receiver closes the session |

`ClipboardItem`:

```json
{
  "id": "…32 lowercase hex (random 16 bytes per copy)…",
  "origin_device_id": "…32 hex — device where the user copied it…",
  "origin_device_name": "My PC",
  "kind": "text | link | code",
  "content_hash": "…64 lowercase hex — BLAKE3(UTF-8 text)…",
  "text": "the clipboard text, 1 byte … 64 KiB",
  "created_at_ms": 1767225600000
}
```

`ClipboardAck.status` is one of `stored`, `duplicate`, `blocked_sensitive`, `rejected`. `reason` carries the blocking pattern names (e.g. `secret_assignment,api_token`) or a short rejection description.

After admission, `hello`, `hello_ack`, and `sas_confirm` are unexpected and must not be acted on. `goodbye` closes the session gracefully; any transport/decryption error closes it immediately.

**Item validation (mandatory before acting on any `clipboard_update`):**

1. `id`, `origin_device_id` are 32 lowercase hex characters.
2. `origin_device_name` is 1–128 bytes.
3. `text` is non-empty and at most `65536` bytes (UTF-8).
4. `content_hash` is 64 lowercase hex characters and equals `BLAKE3(text)`.
5. `kind` equals the deterministic classifier output for `text` (a single `http(s)://` URL → `link`; multi-line code-like text → `code`; otherwise `text`).
6. `origin_device_id` equals the authenticated peer's device id — protocol v1 is pairwise and never relays third-party items.

Violations produce `clipboard_ack { status: rejected }` and the item is not stored.

---

## 7. Sync semantics

`pigeon-core`'s `SyncEngine` is shared by all clients so these rules are identical everywhere.

### 7.1 Local capture (automatic sync)

Input: text currently on the local clipboard, observed by the OS-specific client (Windows: clipboard sequence-number watcher; Android: foreground-only clipboard listener / share target / explicit button; iOS: explicit pasteboard actions or Share Extension).

1. Empty text → `Empty` (nothing stored).
2. Larger than 64 KiB → `TooLarge` (nothing stored; client may show a notice).
3. Hash equals the engine's known current clipboard hash, or equals the last locally captured hash while no current hash is tracked → `Unchanged` (no duplicate broadcast).
4. Record the new hash as the current clipboard state **even if a later step refuses the item**, so repeated OS notifications for the same text are treated as unchanged.
5. If the sensitive policy is `block` (default) and the local heuristic flags the text → `BlockedSensitive`; it is not stored and not broadcast. The user may still send it explicitly via Quick send (manual send).
6. Otherwise create a `ClipboardItem` (`origin_device_id` = this device, random id, `created_at_ms` = now), add it to local history as source `local`, and return `Stored { item }`. The client sends `clipboard_update` to every connected peer whose trust entry has `clipboard_sync` enabled.
7. History duplicate rule: if the new item is identical (same content) to the most recent history entry, history keeps one row and the engine reports `Unchanged`.

### 7.2 Receiving a remote item

For each `clipboard_update` from an authenticated peer:

1. If the peer's trust entry is missing (forgotten mid-session) → `goodbye("device is no longer trusted")` and close.
2. If the peer's `clipboard_sync` permission is off → ack `rejected` (`clipboard sync is disabled for this device`).
3. Validate the item as in §6 (including origin == authenticated peer). Invalid → ack `rejected`.
4. Duplicate checks, in order: same item `id` already in history; content hash equals the latest history entry's hash; content hash equals the engine's known current clipboard hash → ack `duplicate`.
5. Sensitive check under the **receiver's** policy: if policy is `block` and the heuristic flags the text → ack `blocked_sensitive`; nothing is stored or applied.
6. Otherwise store in history with source `remote { device_id, device_name }`, ack `stored`. If the peer's `auto_apply` permission is on, the client writes the text to the OS clipboard. Before writing, it calls `note_applied_to_clipboard(item)` so the resulting OS clipboard-change notification is classified as `Unchanged` and never echoed back.
7. If applying to the clipboard fails, the client forgets the engine's clipboard state (`forget_clipboard_state`) so the engine stays honest; the item remains in history and an informational notice is shown (received text never appears in notifications or logs).

Clients send a `clipboard_ack` for every accepted `clipboard_update`, including on failure paths that reach step 2 or later.

**Client-side pause (Windows app).** Pausing sync is a local UI state, not a wire message. While paused the client skips local capture (priming the engine's clipboard hash so copies made during the pause are not synced when sync resumes), does not auto-apply incoming items, and stores accepted remote items in history only. Quick send (manual send) still works. Peers see normal `stored` acknowledgements and are not told that the other side is paused.

### 7.3 Manual send ("Quick send")

`SyncEngine::manual_item(text, now)` creates and stores a `ClipboardItem` directly, bypassing the automatic sensitive block and automatic dedupe, because the user is explicitly looking at the content and chose to send it. Size (≤ 64 KiB) and non-empty checks still apply, and the item is still validated by the receiver. Clients must make manual-send UI distinct from automatic capture.

### 7.4 Permissions

Per trusted device, stored locally on each side:

| Permission | Default | Meaning |
|---|---|---|
| `clipboard_sync` | `true` | Exchange automatic clipboard items with this device (both directions from this device's point of view) |
| `auto_apply` | `true` | Place items received from this device on the local clipboard automatically; when off they are only saved to history |
| `receive_files` | `true` | Reserved for the future file-transfer engine; no file transfer exists in v1 |

Permissions are local policy: they are never transmitted to the peer. Changing a permission takes effect for live sessions immediately on the receiving side (evaluated per incoming item) and for broadcasts on the sending side. Forgetting a device removes the trust entry, closes any live session with it, and requires a fresh pairing to reconnect.

---

## 8. Sensitive-content detection (best effort)

Detection runs **locally** on the device that captures an item and again on the device that receives it. It is a conservative pattern matcher, not a guarantee, and never phones home. Current flag reasons:

| Reason | Detects |
|---|---|
| `private_key` | Text containing a PEM/OpenPGP private key block marker |
| `jwt` | Three-segment `eyJ…` JSON Web Token-shaped strings |
| `api_token` | Common long token prefixes (`sk-`, `ghp_`, `github_pat_`, `xoxb-`, `glpat-`, `AKIA…`, `AIza…`, …) |
| `secret_assignment` | Password/secret/API-key style `keyword = value` or `keyword: value` assignments with non-trivial values |
| `one_time_code` | Short numeric codes near OTP/verification keywords |
| `payment_card` | 13–19 digit candidates passing the Luhn check |

The default policy is **block**. Users can explicitly switch to **allow** in Settings; manual Quick send always works regardless of policy.

---

## 9. Persistence formats (informative)

All files are UTF-8 JSON in the platform data directory (Windows app: `%APPDATA%\com.pastepigeon.desktop` or `PIGEON_DATA_DIR`; CLI: `--data-dir` or `PIGEON_DATA_DIR`).

- `identity.json` — `version`, `private_key` (base64url), `public_key`, `name`, `platform`.
- `trust.json` — `version`, `devices[]` with `device_id`, `name`, `platform`, `static_public_key`, `paired_at_ms`, `last_seen_at_ms`, `permissions`.
- `history.json` — `version`, `max_entries`, `entries[]` with `item`, `source` (`local` or `remote { device_id, device_name }`), `received_at_ms`, `pinned`, `favorite`, `collection`.
- `settings.json` (Windows app) — `listen_port`, `sensitive_policy`, `retention_days` (`0` = keep forever), `sync_paused`, `auto_reconnect`, `known_addrs` (`device_id → IP:port` remembered from successful connections; never transmitted to peers), `lan_discovery` (default `true`), `discovery_port` (default `47824`; `0` disables discovery). `autostart` is not stored in `settings.json`: it mirrors the per-user Windows Run value `PastePigeon` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, written as `"<current exe>" --hidden`; `StatusDto.settings.autostart` is true only when that value matches the running executable. Launching the app with `--hidden` keeps the main window hidden in the tray.

History metadata (pins, favourites, collections) is local-only and never transmitted. History is never synced as a whole; only individual items travel. Retention removes unpinned, non-favourite entries older than the configured age; capacity keeps the newest entries and protects pinned/favourite entries.

The Windows app additionally binds the listener and serialises pairing admissions so two simultaneous scanners cannot both consume one pairing offer.

---

## 10. Limits and robustness

| Limit | Value |
|---|---|
| Maximum text item | 64 KiB UTF-8 |
| Maximum plaintext message | 128 KiB |
| Maximum handshake frame | 4 KiB |
| Maximum transport frame on wire | 131136 bytes |
| Maximum pairing-link length | 2048 characters |
| Device name length | 1–64 characters on the wire; 128 bytes max in `ClipboardItem.origin_device_name` |
| Simultaneous inbound handshakes (Windows app) | 16; excess connections are dropped |
| SAS prompt timeout (Windows app) | 120 s (auto-decline) |
| CLI idle session timeout | 30 minutes |
| History default capacity | 500 entries (pinned/favourite protected) |

Note that `MAX_MESSAGE_BYTES` applies to the JSON message as a whole, so a 64 KiB text plus envelope and a multi-byte-per-character JSON escape for control characters can in principle exceed 128 KiB; the protocol rejects such oversized messages at the framing layer (`TooLarge`). Clients should treat a failed send as a closed/failed session for that item.

---

## 11. Versioning

- The Noise prologue (`PastePigeon/1 pairwise channel`) and the `protocol` field (`pastepigeon/1`) are both version markers for protocol v1. A future version changes both and bumps the pairing URI `v` parameter if the link format changes.
- Unknown message `type` values and unknown JSON fields must be ignored by forward-compatible parsers where practical; unknown pairing-link parameters are ignored.
- File and image transfers are planned as an extension of the same encrypted channel and will be documented in a separate protocol document before implementation.

---

## 12. Threat model summary

| Threat | Mitigation |
|---|---|
| Passive network eavesdropper | Noise XX transport encryption hides all wire messages and items after the handshake; identity keys are also hidden from passive observers |
| Man-in-the-middle during first pairing | Host static key pinned via QR/link `pk`; 6-digit SAS derived from the complete Noise handshake hash is compared and approved on both devices |
| Replay or tampering of clipboard frames | Per-frame AEAD with sequential Noise transport nonces; tampered/replayed/reordered frames fail authentication and terminate the session |
| Unauthorised device connecting | Noise static-key authentication + trust-store lookup by key; open ports reject unknown devices with `not_trusted` |
| One-time pairing link leaked | TTL, single use, consumption only after mutual SAS approval, and closing the window invalidates it |
| Spoofed origin / relay injection | `origin_device_id` must equal the authenticated peer's device id; self-reported ids in `Hello` are checked against the handshake key |
| Clipboard echo loops | Applied items prime the clipboard hash before the OS write; duplicate/unchanged classification stops rebroadcast |
| Secrets accidentally copied | On-device sensitive-content heuristics block automatic storage/sync by default; users can still manual-send deliberately |
| Copies of secrets from the peer's history | Not solved in v1: all trusted clipboard items in history are stored as plain JSON on disk (see `SECURITY.md`) |
| Spoofed LAN discovery announcement | Announcements are unauthenticated hints only: the device id must already be in the trust store, the datagram's source IP is used as the peer address, and the connection must pass the pinned-key Noise XX handshake. Spoofing can cause a failed connection attempt, never an unauthenticated session. Responders rate-limit replies per source IP. |
| LAN information disclosure via discovery | Probes contain no identifiers or clipboard data. Announcements contain only the device id (a public-key fingerprint), the user-chosen display name and the TCP listen port, are sent only in response to a probe, and can be disabled (CLI hosts opt in with `--discover`; the Windows app has a `lan_discovery` setting). |

Residual risks and known limitations are listed in [`SECURITY.md`](../../SECURITY.md).

---

## 13. LAN discovery (v1, hint only)

Discovery helps already-paired devices find each other on the local network without typing `IP:port`. It is **not** an authenticated channel and must never carry clipboard items, keys, pairing tokens or permissions.

- Transport: UDP, default port `47824` (configurable). A responder binds `0.0.0.0:<discovery_port>`; browsers bind an ephemeral local UDP port and enable broadcast.
- Probe (browser → `255.255.255.255:<discovery_port>`): the exact 24-byte ASCII payload `PASTEPIGEON_DISCOVER_V1`. Probes are repeated every ~600 ms by `pigeon discover` / `send --discover` and every reconnect round (~6 s) by the Windows app while auto-reconnect and LAN discovery are enabled.
- Announcement (responder → probe's source address and port): ASCII prefix `PASTEPIGEON_ANNOUNCE_V1 ` followed by a compact JSON object:

  ```json
  {"v":1,"protocol":"pastepigeon/1","device_id":"<32 lowercase hex>","name":"<display name>","port":47823}
  ```

  `device_id` is the device's 128-bit fingerprint (identifying hint only, not an authenticator); `name` is sanitised to the same 64-character display limit as elsewhere; `port` is the TCP listen port on which the responder accepts PastePigeon sessions. Datagrams larger than 512 bytes are invalid.
- Responders answer only to the exact probe, only while they have a bound TCP listener and discovery enabled, and at most once per ~750 ms per source IP (reply throttling bounds reflection/amplification).
- Browsers accept an announcement only if `v == 1`, `protocol == "pastepigeon/1"`, `device_id` is 32 lowercase hex characters and not their own id, and `port != 0`. The peer address is always the UDP datagram's source IP combined with the announced TCP `port`; an announcement cannot redirect the browser to a third-party IP. Browsers keep only device ids present in the local trust store.
- Any resulting connection is a normal trusted reconnect (`connect_trusted`, Noise XX with the pinned static key, `pairing_token: null`). Browsers rate-limit connection attempts per device (Windows app: at most one attempt per device per 20 s) and fall back to the remembered address in `settings.json` when no announcement arrives.
- Privacy and availability: probes are anonymous; responders reveal their device id, display name and listen port to anyone on the same broadcast domain who probes. `lan_discovery` can be turned off in the Windows app; a CLI host answers probes only with `--discover`. Broadcast is limited to the local broadcast domain and may be blocked by network policy; discovery is an optimisation, not a requirement for manual connects.
- Encoding rules follow the rest of protocol v1: the literal prefix and JSON schema are versioned independently (`v`, `protocol`) so a future discovery version can coexist or replace this one.

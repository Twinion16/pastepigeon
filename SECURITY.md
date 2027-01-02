# Security policy

PastePigeon is pre-release software that handles clipboard data, which frequently contains secrets. We take security reports seriously and we prefer to be explicit about what is and is not protected.

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Use GitHub's private vulnerability reporting on this repository:

- <https://github.com/Twinion16/pastepigeon/security/advisories/new>

Include the affected component (core protocol, CLI, Windows app, phone web client, Android app), version/commit, reproduction steps or a proof of concept, and the impact you believe it has. We aim to acknowledge reports within 72 hours and to agree on a disclosure timeline with you. Please give us a reasonable opportunity to ship a fix before publishing details.

## Supported versions

| Version | Supported |
|---|---|
| `main` (pre-release `0.1.0-alpha`) | ✅ best effort |
| Older pre-release snapshots | ❌ |

There are no stable releases yet. Until a stable release and an independent security review exist, do not rely on PastePigeon for secrets you cannot afford to lose.

## What v1 protects against

Details and wire formats are in [`docs/protocol/clipboard-sync.md`](docs/protocol/clipboard-sync.md).

- **Confidentiality and integrity in transit.** Every session runs Noise XX (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) with a versioned prologue. Clipboard items are sent only inside these encrypted, authenticated frames. There is no plaintext transport mode.
- **Device authentication.** Each device has a long-term X25519 key pair generated at first run. The private key never leaves the device. Trust is keyed to the static public key, and the `device_id` advertised in `Hello` is verified against the key proven in the Noise handshake.
- **Man-in-the-middle protection on first pairing.** The QR/link contains the host's static public key (pinned by the joining device) and a one-time 16-byte token. After the handshake both devices display the same 6-digit SAS derived from `BLAKE3::derive_key("PastePigeon SAS v1", handshake_hash)`. Both users must approve before any trust entry is written and before the token is consumed. A MITM would produce different codes on the two screens.
- **One-time pairing windows.** Tokens are random 128-bit values, compared in constant time, expire after a host-chosen TTL (default 300 s, Windows UI clamps to 30–3600 s), are invalidated when the window is closed/replaced, and are single-use. A closed or expired token cannot be reused.
- **Session hardening.** 20 s handshake timeout, 8 s connect timeout, 4 KiB handshake frame cap, 128 KiB plaintext message cap, 131136-byte transport frame cap, zero-length frames rejected. Replayed, reordered, or tampered frames fail AEAD verification and terminate the session. The Windows app caps simultaneous inbound handshakes at 16, serialises pairing admissions, and applies an application-level per-IP rate limit to new connections on the device port (30 per 10 s per source IP) in addition to the global admission cap.
- **Phone web bridge hardening.** The Windows app serves the phone client only from the PC itself. The server exposes static embedded assets (`/`, `/app.js`, `/app.css`) with a strict Content-Security-Policy, `no-store`, `nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, and cross-origin isolation headers. `/ws` accepts either the local origin (IP literal or `localhost` on the bound port, `http://`) or, when configured for far-from-home use, the single saved remote web origin (`http(s)://host[:port]`, exact scheme/host/port match). When present (browsers always send it), `Origin` must match the same allowed origin as `Host`; foreign origins, DNS-rebinding hostnames, mixed local/remote headers and wrong ports receive `403`. Non-browser clients may omit `Origin` but still need a valid allowed `Host`. WebSocket upgrades are capped at 20 per 10 s per source IP and 16 simultaneous bridge connections globally; shutdown broadcasts to active WebSockets and waits at most 1.5 s, so toggling web settings cannot hang. The web port must be `0` (disabled) or `1024–65535`.
- **Least-privilege sync.** Per-device permissions (`clipboard_sync`, `auto_apply`, and the reserved `receive_files`) stay local, default to explicit values, and can be revoked at any time; forgetting a device closes its live session and requires re-pairing. Forgetting on either side breaks the trust relationship (the other side's connection is rejected with `not_trusted`).
- **Relay/origin enforcement.** An item's `origin_device_id` must equal the authenticated peer's device id, so a peer cannot inject items attributed to a third device. Protocol v1 is strictly pairwise.
- **Loop prevention.** Items applied to the local clipboard prime the clipboard hash before the OS write, so the resulting clipboard notification is not re-captured or echoed back.
- **Sensitive-content blocking by default.** On-device heuristics flag common secrets (private key blocks, JWTs, API tokens, secret assignments, OTP-like codes, Luhn-valid payment cards) and stop automatic capture, storage, and sync (`block` policy) on both sender and receiver. Manual Quick send is intentionally allowed because the user explicitly chooses to send visible content.
- **No secrets in logs or notifications.** PastePigeon writes no clipboard content to logs, toasts, or (planned) telemetry; logs contain only protocol state, error strings, and counts. The app makes no analytics/network calls other than device-to-device protocol traffic.

## Known limitations and accepted risks (v1)

These are deliberate trade-offs or unsolved problems, documented so users can make informed choices:

1. **No independent security audit.** The protocol design and implementation have not been reviewed by external cryptographers. The primitives (`snow` Noise, `blake3`) are established, but PastePigeon's protocol composition, SAS derivation, admission logic, and clients are new code.
2. **Data at rest is not application-encrypted.** `identity.json` (including the private key), `trust.json`, `history.json`, and `settings.json` are plain JSON in the user's profile (`%APPDATA%\com.pastepigeon.desktop` on Windows). They rely on OS account separation and file/disk permissions. History contains every synced/captured text item, including anything that passed the sensitive filter. Full-disk encryption and a locked OS account are strongly recommended. Encrypting data at rest with OS keystores is a roadmap item.
3. **Sensitive-content detection is heuristic and best effort.** It catches common shapes of secrets; it will miss custom formats, passphrases, personal data, or transformed secrets, and it may flag harmless content. `allow` policy disables the block. Even blocked content may exist in OS clipboard history/clipboard managers outside PastePigeon's control.
4. **Received content is trusted at the protocol level.** A paired device is trusted by key; if it is compromised, it can send any clipboard text to you (subject to your `clipboard_sync` / `auto_apply` permissions and your sensitive filter), and can read anything you automatically send it. Pair only devices you control.
5. **Auto-apply replaces the clipboard.** With `auto_apply` on (default), incoming items replace the local clipboard without an additional confirmation prompt. Turn it off per device to keep incoming items in history only. A hostile paired device could attempt clipboard substitution; only pair your own devices.
6. **Network metadata is visible.** An observer on the LAN can see that two IP addresses exchange TCP traffic, timing, and frame sizes (roughly the item size). v1 does not pad traffic. It also does not hide the host's IP/port/token from anyone who can see the QR code or link while the pairing window is open.
7. **LAN/VPN/far-from-home scope.** The listener binds `0.0.0.0:47823` (configurable) and the optional phone web client binds `0.0.0.0:47825` (configurable, `0` disables). Without a pairing window, only devices whose static keys are in the trust store can get past admission, but the ports are reachable by anyone on the network. Application-level per-IP connection rate limits, admission caps, handshake timeouts and token TTL reduce casual abuse but are not a firewall; firewall rules are your first line of defence. Alpha.8 can advertise a user-supplied reachable address/hostname (VPN/overlay, forwarded public IP/DDNS, or a tunnel to the web port) for direct connections, but PastePigeon does **not** provide rendezvous, NAT traversal, or a relay server - you must make the path reachable yourself.
8. **Phone web client over plain HTTP (active attacker on the path).** The web page is served by this PC's local web server. On plain `http://` (common on LAN/Wi-Fi, VPN addresses, or forwarded ports) browsers do not treat the page as a secure context, so there is no guarantee its JavaScript was not modified in transit by an active attacker on the same network or on the forwarded path. Such an attacker could alter the served page to capture the pairing link, the 6-digit code, or clipboard/file contents inside the page before encryption. For far-from-home web use, prefer an `https://` tunnel to the web port (HTTPS protects the page itself; the PastePigeon payload remains end-to-end encrypted inside it). Use plain HTTP only on trusted networks, confirm the 6-digit code on the PC, and prefer a native app/CLI over untrusted networks. Passive observers still see only encrypted Noise traffic.
9. **Browser limits of the phone web client.** The page must stay open; there is no background sync and closing the tab ends the session. Phone browsers cannot read the phone's clipboard automatically, so the user pastes text into the page to send it. Clipboard text and received files live in the tab's memory only (files are saved through the browser's Downloads folder), and the browser's device key/pairing trust live in `localStorage` on the phone (or memory in private browsing) while the PC records the browser as a trusted device until forgotten. Clearing site data removes the browser key and requires pairing again.
10. **Phone web candidate addresses / remote origin.** The PC advertises every usable LAN IPv4 candidate, ranking physical Wi-Fi/wired private addresses first and virtual adapters/VPN overlays last; the user picks the address that works on their network. In far-from-home mode the UI can also show VPN-first candidates and accept one configured remote web origin (`http(s)://host[:port]`, no path) which the `/ws` allowlist accepts in addition to local origins. Firewall rules, guest-network/AP isolation, CGNAT, missing port forwards, or a misconfigured tunnel can still block the phone from reaching the PC (allow TCP 47823 for device sync and TCP 47825 for the web page, or your chosen ports; UDP 47824 for LAN discovery).
11. **Trust-on-first-pairing UX depends on the user.** The SAS check only protects you if you actually compare the 6-digit code on both screens and decline on mismatch. The CLI `--yes` flag and the SAS prompt auto-decline behavior (120 s) exist for testing/usability; the Windows app shows the code prominently and requires an explicit Approve.
12. **The pairing link and token are sensitive while the window is open.** Anyone who obtains the live link during its TTL can reach the pairing stage and show up as a pairing request; they still cannot complete pairing without the user on the host approving the matching SAS code. Do not share screenshots of an open pairing window.
13. **Local attacker / other apps on the same device.** Any process running as the same user can read the JSON state files, attach to the clipboard, or call the same OS clipboard APIs; PastePigeon does not defend against same-user malware. Other apps' clipboard managers may also record clipboard contents independently of PastePigeon.
14. **No remote wipe or device attestation.** Forgetting a device removes it locally and future connections are refused, but a previously paired device still holds the items it already received.
15. **Dependency risk.** The build depends on third-party crates (notably `snow`, `blake3`, `tauri`, `windows-sys`, `qrcode`, `if-addrs`) and npm packages. We pin via lockfiles; dependency advisories are triaged as they are reported.
16. **Pre-release builds are unsigned / debug-built in CI.** Windows release installers are not yet code-signed. Verify binaries you download or build from source yourself.

## Hardening checklist for users

- Keep Windows and your phone updated; use full-disk encryption and a locked account.
- Enable `block` sensitive policy (default) and keep `auto_apply` off for any device you do not fully trust.
- Close the pairing window when done; never share a live pairing link.
- Compare the 6-digit code on both screens and approve only on an exact match.
- Use PastePigeon on a trusted private network or VPN; at the firewall allow only TCP 47823 (device sync), TCP 47825 (optional phone web page) and UDP 47824 (LAN discovery) on trusted networks, and block them from untrusted networks.
- For the phone web client, use trusted Wi-Fi only, keep the page open, and disable “Enable phone web client” in Settings when you do not need it. Forget the browser in Devices if you stop using that phone.
- Clear unpinned history and remove the app data folder if you are decommissioning a machine.
- Do not use pre-release builds for highly sensitive secrets until the project has a stable release and an independent audit.

## Disclosure and research

We welcome good-faith security research on your own devices and networks. Please avoid privacy violations, data destruction, and service disruption on networks or devices you do not own. Report findings privately as described above; we will credit reporters in release notes unless you prefer otherwise.

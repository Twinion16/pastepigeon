# PastePigeon roadmap

This roadmap tracks the phases from the original project brief. Status reflects what is **actually in the repository and verified**, not aspirations.

**Legend:** ✅ done · 🟡 in progress / partial · ⬜ not started · ⏸ blocked on hardware/tooling

**MVP definition:** Windows + Android text sync with QR/link pairing, mutual 6-digit SAS confirmation, encrypted transport, shared clipboard history and per-device permissions.

---

## Phase 0 — Research and clean-room teardown ✅

- Reverse-engineered SlightDrop 0.9.5 with REA plus static fallbacks; artifacts kept outside the repository.
- Published the clean-room teardown and lessons learned: [`docs/research/slightdrop-teardown.md`](docs/research/slightdrop-teardown.md).
- Decided what to adopt conceptually (visible SAS, manual `IP:port` fallback, foreground-only Android honesty, clear warnings) and what to do differently (our own protocol, no unencrypted mode, clipboard history as a first-class feature, native clients on all platforms, MIT/open source).

## Phase 1 — Protocol and shared Rust core ✅

- `crates/pigeon-core`: clipboard item model, BLAKE3 content hashing and classification, on-device sensitive-content heuristics, Noise XX handshake (`snow`), 6-digit SAS, pairing URI/QR payload, encrypted framed sessions, trust store with per-device permissions, local history store (search, filters, pin, favourite, collections, retention, capacity), loop-safe `SyncEngine`, unauthenticated-hint-only LAN discovery (UDP broadcast probe/announce, trust-filtered), and the chunked `file_transfer_v1` extension (sender/receiver with filename sanitisation, `.part` staging, size + BLAKE3 verification and collision renaming).
- Protocol specification: [`docs/protocol/clipboard-sync.md`](docs/protocol/clipboard-sync.md) (§14 specifies file transfer; capabilities are negotiated in `hello`/`hello_ack`).
- 55 unit tests covering crypto/SAS, pairing, admission rules, loop prevention, dedupe, sensitive blocking, history, trust, identity, LAN discovery parsing/trust filtering/throttling and file transfer (sanitiser, multi-chunk round-trip, zero-byte files, permission/size rejection, tampering, protocol violations, cancellation, and the `FileReceiver::active_progress` snapshot that tracks received bytes and clears on completion).

## Phase 2 — Headless reference node and end-to-end tests ✅

- `crates/pigeon-cli` (`pigeon`): real protocol participant with `info`, `devices`, `forget`, `history`, `host`, `join`, `send`, `send-file`, `discover`; `host --discover` answers LAN discovery probes, `send --discover` resolves a trusted host without typing its address, `send-file` streams a regular file (≤ 50 MiB) to a peer that advertised `file_transfer_v1`, and hosts receive files into `<data-dir>/received` or `--save-dir`.
- `scripts/e2e_smoke.py`: two-process tests over real TCP covering pairing + SAS + encrypted exchange, trusted reconnect without pairing, sensitive blocking on both devices, rejection of untrusted devices, LAN discovery probe/announce + `send --discover`, and file transfer (multi-chunk file with BLAKE3 verification + zero-byte file, no leftover `.part` files).

## Phase 3 — Windows desktop app ✅ (v0.1 scope)

- `apps/windows`: Tauri 2 tray utility with a Rust backend and React/TypeScript UI.
- Real Windows clipboard integration (`windows-sys`, Unicode text, `GetClipboardSequenceNumber` polling every 350 ms, retry-on-busy open, ownership transfer on write).
- Pairing view with QR code (generated in the backend) + copyable link, one-time pairing window, live countdown; approval modal with 6-digit SAS; pairing requests bring the hidden window to the front.
- Devices view: trusted devices, online status, per-device permissions (`clipboard_sync`, `auto_apply`, `receive_files`), manual connect by `IP:port` for trusted devices, forget device (closes live session), and a "Send file…" picker for connected peers that negotiated `file_transfer_v1`.
- File transfer (`file_transfer_v1`): receiving is automatic when the per-device `receive_files` permission is on — the offered name is sanitised, size and BLAKE3 are verified against a `.part` staging file inside `<data-dir>/received`, and only then is the file renamed into place (with ` (1)`, ` (2)` collision suffixes); offers are declined when the permission is off, the file exceeds the 50 MiB cap or another transfer is active. Sending streams chunks interleaved with the session loop (acks/pings/peer chunks keep flowing), reports declines/failures/results as toasts, and never puts file names or bytes into history or logs. Settings shows the received folder with an "Open received folder" button; the Devices tab carries the per-device permission toggle.
- Clipboard view: searchable history with kind/source/collection filters, pin, favourite, collections, delete, copy back to clipboard, clear unpinned; "From &lt;device&gt;" provenance; every action persisted to `history.json`.
- Quick send (manual, bypasses sensitive block/dedupe) over live encrypted sessions.
- Pause clipboard sync toggle: stops local capture/send and auto-applying remote items (incoming items still land in history); a banner shows the paused state with a one-click resume.
- Auto-reconnect: addresses that worked for a trusted device are remembered in `settings.json` and redialled quietly in the background while the device is offline (toggle in Settings, default on).
- LAN discovery: the app answers UDP discovery probes (device id, display name, listen port; no clipboard data or pairing tokens), broadcasts probes for trusted devices, and auto-connects to offline trusted devices it finds. Can be turned off in Settings; without a remembered address or discovery answer, a manual connect from the Devices tab still works.
- Start with Windows: Settings → Startup writes (or removes) the per-user Run key value `PastePigeon` as `"<current exe>" --hidden`; `--hidden` launches straight into the tray (the window is created hidden and only shown on a normal launch). The status reports whether the stored command matches the running executable. No elevation required; unit tests cover the registry round-trip.
- Settings: device name, appearance (System / Light / Dark, persisted in `settings.json` through the `set_theme` command so every window and restart shares it), received-files list, pause sync, auto-reconnect, LAN discovery, start with Windows, sensitive policy (`block` default / `allow`), retention days, listen status with honest error banner, data folder and version info.
- Tray: Open, Pair a device…, Quit; closing the window hides it so sync keeps running.
- UI refresh (alpha.5): frontend split into modules (`icons.tsx`, `ui.tsx`, `util.ts`, `CommandPalette.tsx`, `DropOverlay.tsx`, `views/ClipboardView|DevicesView|PairView|SettingsView.tsx`) with a rewritten plain-CSS design system (light and dark tokens, `data-theme` override, glassy sidebar, stat cards, pill chip filters, accessible switches with `role="switch"`, gradient progress bars, sonner-style toasts with life bars, glow empty states, pairing modal, responsive and reduced-motion styles). Visual patterns were inspired by public 21st.dev community component pages but implemented natively without adding a UI framework or copying source.
  - Command palette (`Ctrl+K` / Quick actions buttons): grouped Navigate, Actions, Appearance and Clipboard history results; arrow/Enter/Esc keyboard navigation, search over history with Enter-to-copy.
  - Drag & drop file send: Tauri webview drag-drop events drive a full-window overlay listing connected file-capable peers; dropping on a device chip (or on a target in the Devices tab) calls `send_file` for the first dropped file; honest toasts when no peer is eligible or several files were dropped (one file per transfer).
  - Live transfer progress: `session_loop` and `handle_peer_message` emit `transfer-progress` events (`offering`, `transferring`, `verifying`, `done`, `failed`, `declined`; incoming events throttled to ~80 ms) built on the core `active_progress()` snapshot. The UI shows a floating Transfers dock and per-device progress bars, auto-dismissing finished rows.
  - History cards gained a "send to connected devices" action backed by the new `send_history_item` command (re-sends an existing entry without adding history) and a "Copy to clipboard" toast.
  - Settings lists verified files in the received folder via the new `list_received_files` command (skips dotfiles, directories and `*.part`, newest first, capped at 50) and offers a theme picker.
- Verified locally: frontend `tsc --noEmit && vite build`; backend `cargo clippy -- -D warnings`, debug build (with the `custom-protocol` feature so the webview serves `dist/` like a release build), autostart and command unit tests; `scripts/smoke_windows_app.py` exercised the real app (UI loaded, not just the backend) + real Windows clipboard against a CLI peer: receive → history + clipboard write, no echo, local capture, sensitive block, paused sync behaviour, auto-reconnect via remembered address, LAN discovery auto-connect to a trusted CLI host, visible window on a normal launch and no visible window with `--hidden` while sync keeps working, file receive with the permission on and off, a file sent from the real `send_file` command, `list_received_files` reporting `photo.bin` without partials, `send_history_item` re-sending a local history entry without changing history count, live-webview DOM checks for the command palette, view navigation, received-files list and backend-persisted theme switch, plus (alpha.7) startup clipboard import without broadcasting, web candidate DTOs, web server CSP/security headers, `Origin`/`Host` rejection on `/ws` and a real Noise XX handshake bridged over the LAN WebSocket. Screenshots of every view in light and dark themes (plus the transfer dock and drop overlay) were reviewed for visual regressions.
- Alpha.7 hardening pass (review follow-up):
  - Security documentation covers the phone web client threat model (plain-HTTP JS tampering by an active LAN attacker, browser/`localStorage` trust, memory-only received items, Downloads), ports (TCP 47823, UDP 47824, TCP 47825) and application-level per-IP rate limits.
  - `/ws` validates `Host` and `Origin` before upgrading (only IP literals/`localhost` on the exact bound port; foreign origin/host → 403), rate-limits upgrades (20 per 10 s per IP), adds COOP/CORP headers, and shuts down with a bounded wait while closing active WebSockets.
  - The device listener rate-limits new TCP connections (30 per 10 s per IP) in addition to the global admission cap; web port validation accepts only `0` or `1024–65535`.
  - LAN pairing/web links enumerate usable IPv4 interfaces: physical Wi-Fi/wired private addresses rank first, virtual adapters/VPN overlays last, default-route IP only breaks ties. Pair and Settings views let the user pick another candidate address and show Windows Firewall/same-Wi-Fi troubleshooting hints.
  - Startup clipboard import saves text already on the clipboard into local history without broadcasting it (while paused it only primes the engine). Theme persists in `settings.json`. Web client UI documents browser limits (no background sync, no automatic phone clipboard read, memory-only incoming text, Downloads for files).
  - Tests: web client unit tests and real-CLI interop tests now run in CI on Windows (platform-aware `pigeon` binary path), alongside new `web.rs`, `net.rs`, `state.rs`, `rate_limit.rs` and command unit tests in the Tauri backend.
- Alpha.8 far-from-home direct pairing (no relay):
  - Pairing supports an advertised reachable `hostname:port` (Tailscale/VPN overlay address, forwarded public IP or DDNS hostname) in the Windows app and CLI (`host --advertise`); `pigeon-core` validates/normalises hostnames and resolves them on connect. Manual trusted-device connect also accepts hostnames.
  - The Windows app adds a “Far from home” pairing mode with a VPN-first candidate picker, saved remote host/phone-web URL, and an honest reachability guide (VPN/overlay, port forwarding, HTTPS tunnel for the phone web client). No PastePigeon relay/signalling server is used.
  - The phone web client can be reached through a user-configured remote web origin (`https://` tunnel recommended, or `http(s)://` VPN/forwarded URL); the server accepts only that one configured origin on `/ws` in addition to local LAN/loopback origins. Plain HTTP remains a tampering risk; HTTPS tunnels protect the page itself.
  - Tests: core host parsing/resolution, CLI hostname advertise/resolve e2e, web URI hostname parsing + real-CLI hostname interop, Windows backend far-input/network-candidate/remote-origin allowlist tests.
- Honest correction: earlier smoke runs (alpha.1–3) launched the debug exe without the `custom-protocol` feature, so the webview pointed at the vite dev server and showed an error page — everything verified then was real, but only on the backend side; the UI itself was not exercised. Release builds were always production builds with embedded assets and unaffected. The smoke test now builds/launches the app like a release build and additionally drives a real UI command.
- Not in this phase: code-signed installers, mDNS/service-record discovery, NAT traversal.

## Phase 4 — Open-source project hygiene and CI ✅

- ✅ MIT license, README, protocol spec, ADR, roadmap, security policy, contributing guide.
- ✅ GitHub Actions workflow: Rust fmt/clippy/test + E2E smoke, Windows Tauri check (frontend build, web unit + interop tests, backend clippy/tests/build), Android build job.
- ✅ Repository pushed to GitHub and CI verified green (Rust, Windows Tauri and Android debug APK jobs all passed).
- ✅ Automated release workflow (`.github/workflows/release.yml`): tagged pushes build the Windows NSIS installer, portable exe, Windows and Linux CLI, generate `SHA256SUMS.txt` and publish to GitHub Releases. Previews published: [`v0.1.0-alpha.1`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.1), [`v0.1.0-alpha.2`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.2) (LAN discovery), [`v0.1.0-alpha.3`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.3) (Start with Windows + hidden tray startup), [`v0.1.0-alpha.4`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.4) (encrypted file transfer in the core, CLI and Windows app), [`v0.1.0-alpha.5`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.5) (redesigned Windows UI, command palette, drag-and-drop file sending, live transfer progress and received-files list), [`v0.1.0-alpha.6`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.6) (built-in phone web client over LAN with Noise-encrypted WebSocket bridge, web server settings, and static landing page source), [`v0.1.0-alpha.7`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.7) (security hardening: Origin/Host checks, rate limits, bounded web shutdown, multi-NIC pairing candidates, persisted theme, startup history import, web UX limits, expanded CI/tests and landing-page CLI/checksum downloads) and [`v0.1.0-alpha.8`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.8) (far-from-home direct pairing via reachable VPN/Tailscale/DDNS/public address or HTTPS tunnel; no relay) — unsigned pre-releases, all five assets attached.
- ⬜ Authenticode code-signing for Windows binaries, signed Android release builds and an automated update mechanism.

## Phase 5 — Android app 🟡 (scaffold)

- `apps/android`: Kotlin + Jetpack Compose project (Gradle Kotlin DSL, Material 3, `minSdk 26`, `targetSdk 35`).
- Implemented in the scaffold: foreground-only clipboard capture (explicit "Capture clipboard" action and lifecycle-resume refresh while the app is visible), `ACTION_SEND` share target for text, local history stored on-device, sensitive-content warning via a conservative local check, and an honest "Device sync — not available yet in this build" status panel.
- Not implemented yet: pairing/crypto transport on Android. The intended path is binding `pigeon-core` (Rust) through JNI so sync policy and cryptography stay single-sourced; this requires the Android NDK toolchain and a dedicated milestone.
- ✅ Compiled by the CI `android` job (debug APK artifact); not compiled locally on the original Windows workstation (no JDK/Android SDK there). Not yet tested on a device or emulator.

## Phase 6 — MVP: Windows + Android text sync ⬜

- Android transport using `pigeon-core`: QR scanning screen, pairing link import, SAS approval, encrypted LAN sessions, trusted-device store, permissions, quick send.
- Cross-platform test matrix: Windows host ↔ Android guest and Android host ↔ Windows guest; Android ↔ CLI reference tests.
- First tagged MVP release (Windows installer + Android APK, unsigned preview builds).

## Phase 7 — Images and cross-file transfer 🟡 (file transfer shipped)

- ✅ Chunked file transfer over the existing encrypted sessions (`file_transfer_v1`, protocol spec §14): offer → response → ordered 44 KiB chunks → completion → size + BLAKE3 verification → staged `.part` file → rename into the receiver's folder, honouring `receive_files`; remote paths are never trusted (single sanitised component only). Implemented in `pigeon-core`, the CLI (`send-file`, `--save-dir`) and the Windows app (permission-gated receive, per-device "Send file…" picker); negotiated through the `capabilities` handshake field so older peers never see file messages. No resume, no parallel transfers, no directories, 50 MiB cap.
- ⬜ Image clipboard support where the OS allows it (size cap, memory-only for images), respecting the existing opt-in/permissions model.
- ⬜ Resumable transfers, multiple concurrent offers and a Bubble Drop–style quick-share surface can be layered on top once transfer is solid; these require new capability tokens and a protocol revision.

## Phase 8 — Beyond the LAN ⬜

- Rendezvous/signalling so paired devices on different networks can establish direct connections (NAT traversal), with a relay fallback that only forwards end-to-end encrypted frames.
- No server ever stores clipboard contents or history; relay is opt-in and clearly explained.

## Phase 9 — iOS + macOS, polish and 1.0 ⏸/⬜

- ⏸ Native iOS app (SwiftUI) and macOS client need a Mac with Xcode; placeholder notes live in [`apps/ios/README.md`](apps/ios/README.md). iOS will use Share Extension and explicit pasteboard actions, never claiming background clipboard access.
- ⬜ Shared-core FFI for Swift (or a documented wire-compatible implementation validated against the CLI).
- ⬜ Encryption at rest for history/identity using OS keystores, accessibility/localization pass, performance and battery polish, independent security review, 1.0 release.

---

## Known limitations in the current code (honest list)

- Protocol v1 has no PastePigeon relay/rendezvous server. LAN discovery is a UDP broadcast probe/announce hint on the local subnet (no mDNS, no cross-subnet discovery, no offline delivery — items are sent to currently connected peers only). For different networks, alpha.8 supports direct pairing/connect only when the user supplies a reachable address/path (shared VPN/overlay such as Tailscale/ZeroTier/WireGuard, router port forwarding/public IP/DDNS, or an HTTPS tunnel to the phone web port); PastePigeon does not create that path or traverse NAT automatically. Discovery announcements expose this device's id, display name and listen port to the local network; they can be disabled in Settings.
- Windows app does not persist the live clipboard across restarts; on launch, text already on the clipboard is imported once into local history without broadcasting, then history only contains items captured while the app ran (plus synced items). While sync is paused at launch, that initial text only primes the watcher.
- Clipboard sync is text only (no images). File transfer is chunked and verified but single-file, one at a time per direction, capped at 50 MiB, without resume; received files land unencrypted in the receiver's `received` folder and are never added to clipboard history. Dragging several files at once offers only the first one, and dropping a folder is rejected by the core (regular files only).
- The phone web client is served by this PC's local web server. On plain `http://` (typical LAN, VPN address or forwarded port) browsers give no secure-context guarantee and an active attacker on the path could tamper with the served JavaScript to steal the pairing link/SAS/clipboard data inside the page. For far-from-home web use, an `https://` tunnel to the web port protects the page itself (clipboard/file payloads remain end-to-end encrypted inside the page). The tab must stay open (no background sync), phone browsers cannot read the phone clipboard automatically, incoming text is memory-only, files go to the browser's Downloads folder, and the browser's identity/trust live in `localStorage` while the PC remembers the browser as a trusted device until forgotten. Use trusted networks / HTTPS tunnels and confirm the 6-digit code; native clients remain the safer option.
- Identity keys, trust store and history are plain JSON protected by OS account/disk permissions, not application-level encryption.
- Sensitive-content detection is heuristic and best effort; it can miss secrets and can flag benign text. Manual Quick send is intentionally not blocked.
- Auto-apply replaces the local clipboard without an extra confirmation prompt when the device permission `auto_apply` is on (the default); users can turn it off per device, or pause sync globally so received items only land in history.
- Rate limits are per-IP fixed windows (30 new device connections/10 s; 20 web WebSocket upgrades/10 s) and caps are global (16 inbound handshakes, 16 web bridges); they slow casual abuse but do not replace firewall rules. On a PC with multiple adapters (Hyper-V/WSL/Docker/VMware/VPN), the pairing UI lists every candidate LAN address and lets you pick the one your phone can reach; Windows Firewall must allow TCP 47823 (sync), TCP 47825 (web page, or your chosen web port) and UDP 47824 (LAN discovery).
- Auto-reconnect uses addresses remembered from earlier successful connections plus LAN discovery answers; if broadcast is blocked on the network or the peer is on another subnet, a paired device needs one manual connect from the Devices tab.
- "Start with Windows" writes a per-user Run entry with the absolute path of the executable you toggled it from; after moving the portable exe, toggle it off and on again. It does not register a scheduled task or service.
- Android app is a scaffold without sync transport; iOS/macOS are not started.
- No independent security audit; pre-release builds are not recommended for highly sensitive data.

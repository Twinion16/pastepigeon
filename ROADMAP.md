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

- `crates/pigeon-core`: clipboard item model, BLAKE3 content hashing and classification, on-device sensitive-content heuristics, Noise XX handshake (`snow`), 6-digit SAS, pairing URI/QR payload, encrypted framed sessions, trust store with per-device permissions, local history store (search, filters, pin, favourite, collections, retention, capacity), loop-safe `SyncEngine`, and unauthenticated-hint-only LAN discovery (UDP broadcast probe/announce, trust-filtered).
- Protocol specification: [`docs/protocol/clipboard-sync.md`](docs/protocol/clipboard-sync.md).
- 46 unit tests covering crypto/SAS, pairing, admission rules, loop prevention, dedupe, sensitive blocking, history, trust, identity and LAN discovery parsing/trust filtering/throttling.

## Phase 2 — Headless reference node and end-to-end tests ✅

- `crates/pigeon-cli` (`pigeon`): real protocol participant with `info`, `devices`, `forget`, `history`, `host`, `join`, `send`, `discover`; `host --discover` answers LAN discovery probes and `send --discover` resolves a trusted host without typing its address.
- `scripts/e2e_smoke.py`: two-process tests over real TCP covering pairing + SAS + encrypted exchange, trusted reconnect without pairing, sensitive blocking on both devices, rejection of untrusted devices, and LAN discovery probe/announce + `send --discover`.

## Phase 3 — Windows desktop app ✅ (v0.1 scope)

- `apps/windows`: Tauri 2 tray utility with a Rust backend and React/TypeScript UI.
- Real Windows clipboard integration (`windows-sys`, Unicode text, `GetClipboardSequenceNumber` polling every 350 ms, retry-on-busy open, ownership transfer on write).
- Pairing view with QR code (generated in the backend) + copyable link, one-time pairing window, live countdown; approval modal with 6-digit SAS; pairing requests bring the hidden window to the front.
- Devices view: trusted devices, online status, per-device permissions (`clipboard_sync`, `auto_apply`, `receive_files` reserved), manual connect by `IP:port` for trusted devices, forget device (closes live session).
- Clipboard view: searchable history with kind/source/collection filters, pin, favourite, collections, delete, copy back to clipboard, clear unpinned; "From &lt;device&gt;" provenance; every action persisted to `history.json`.
- Quick send (manual, bypasses sensitive block/dedupe) over live encrypted sessions.
- Pause clipboard sync toggle: stops local capture/send and auto-applying remote items (incoming items still land in history); a banner shows the paused state with a one-click resume.
- Auto-reconnect: addresses that worked for a trusted device are remembered in `settings.json` and redialled quietly in the background while the device is offline (toggle in Settings, default on).
- LAN discovery: the app answers UDP discovery probes (device id, display name, listen port; no clipboard data or pairing tokens), broadcasts probes for trusted devices, and auto-connects to offline trusted devices it finds. Can be turned off in Settings; without a remembered address or discovery answer, a manual connect from the Devices tab still works.
- Start with Windows: Settings → Startup writes (or removes) the per-user Run key value `PastePigeon` as `"<current exe>" --hidden`; `--hidden` launches straight into the tray (the window is created hidden and only shown on a normal launch). The status reports whether the stored command matches the running executable. No elevation required; unit tests cover the registry round-trip.
- Settings: device name, pause sync, auto-reconnect, LAN discovery, start with Windows, sensitive policy (`block` default / `allow`), retention days, listen status with honest error banner, data folder and version info.
- Tray: Open, Pair a device…, Quit; closing the window hides it so sync keeps running.
- Verified locally: frontend `tsc --noEmit && vite build`; backend `cargo clippy -- -D warnings`, debug build, autostart unit tests; `scripts/smoke_windows_app.py` exercised the real app + real Windows clipboard against a CLI peer (receive → history + clipboard write, no echo, local capture, sensitive block, paused sync behaviour, auto-reconnect via remembered address, LAN discovery auto-connect to a trusted CLI host, visible window on a normal launch and no visible window with `--hidden` while sync keeps working).
- Not in this phase: code-signed installers, mDNS/service-record discovery, NAT traversal.

## Phase 4 — Open-source project hygiene and CI ✅

- ✅ MIT license, README, protocol spec, ADR, roadmap, security policy, contributing guide.
- ✅ GitHub Actions workflow: Rust fmt/clippy/test + E2E smoke, Windows Tauri check, Android build job.
- ✅ Repository pushed to GitHub and CI verified green (Rust, Windows Tauri and Android debug APK jobs all passed).
- ✅ Automated release workflow (`.github/workflows/release.yml`): tagged pushes build the Windows NSIS installer, portable exe, Windows and Linux CLI, generate `SHA256SUMS.txt` and publish to GitHub Releases. Previews published: [`v0.1.0-alpha.1`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.1), [`v0.1.0-alpha.2`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.2) (LAN discovery) and [`v0.1.0-alpha.3`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.3) (Start with Windows + hidden tray startup) — unsigned pre-releases, all five assets attached.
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

## Phase 7 — Images and cross-file transfer ⬜

- Image clipboard support where the OS allows it (size cap, memory-only for images), respecting the existing opt-in/permissions model.
- Chunked, resumable file transfer over the existing encrypted sessions: offer → approval → chunked transfer with integrity check → staged local file, honoring `receive_files`; never trust remote paths. A Bubble Drop–style quick-share surface can be layered on top once transfer is solid.
- Protocol extension documented before implementation. (The UI currently shows file transfer as disabled / coming later rather than faking it.)

## Phase 8 — Beyond the LAN ⬜

- Rendezvous/signalling so paired devices on different networks can establish direct connections (NAT traversal), with a relay fallback that only forwards end-to-end encrypted frames.
- No server ever stores clipboard contents or history; relay is opt-in and clearly explained.

## Phase 9 — iOS + macOS, polish and 1.0 ⏸/⬜

- ⏸ Native iOS app (SwiftUI) and macOS client need a Mac with Xcode; placeholder notes live in [`apps/ios/README.md`](apps/ios/README.md). iOS will use Share Extension and explicit pasteboard actions, never claiming background clipboard access.
- ⬜ Shared-core FFI for Swift (or a documented wire-compatible implementation validated against the CLI).
- ⬜ Encryption at rest for history/identity using OS keystores, accessibility/localization pass, performance and battery polish, independent security review, 1.0 release.

---

## Known limitations in the current code (honest list)

- Protocol v1 is LAN/VPN only; LAN discovery is a UDP broadcast probe/announce hint on the local subnet (no mDNS, no cross-subnet discovery, no relay, no offline delivery — items are sent to currently connected peers only). Discovery announcements expose this device's id, display name and listen port to the local network; they can be disabled in Settings.
- Windows app does not persist clipboard across restarts; history only contains items captured while the app ran (plus synced items).
- Clipboard support is text only (no images or files).
- Identity keys, trust store and history are plain JSON protected by OS account/disk permissions, not application-level encryption.
- Sensitive-content detection is heuristic and best effort; it can miss secrets and can flag benign text. Manual Quick send is intentionally not blocked.
- Auto-apply replaces the local clipboard without an extra confirmation prompt when the device permission `auto_apply` is on (the default); users can turn it off per device, or pause sync globally so received items only land in history.
- Auto-reconnect uses addresses remembered from earlier successful connections plus LAN discovery answers; if broadcast is blocked on the network or the peer is on another subnet, a paired device needs one manual connect from the Devices tab.
- "Start with Windows" writes a per-user Run entry with the absolute path of the executable you toggled it from; after moving the portable exe, toggle it off and on again. It does not register a scheduled task or service.
- Android app is a scaffold without sync transport; iOS/macOS are not started.
- No independent security audit; pre-release builds are not recommended for highly sensitive data.

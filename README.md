# PastePigeon

**One clipboard. All your devices.**  
*Copy once. Continue anywhere.*

PastePigeon is an open-source (MIT) universal clipboard and device-sharing ecosystem for **Windows, Android, iOS and macOS**, built on a shared Rust core.

> **Status: early development (pre-0.1).** The protocol core, encrypted pairing/channel, clipboard history model, headless CLI node and Windows app are being built in the open. Nothing in this repository is a finished consumer product yet, and we never ship mocked or simulated features as real ones.

---

## Why PastePigeon

Most cross-device tools are file-transfer utilities with a text box bolted on. PastePigeon is **clipboard-first**:

- Copy text, links, code or images on one trusted device and paste them on another.
- A **shared, searchable clipboard history** with pins, favourites, filters, retention rules and device-of-origin labels.
- **End-to-end encrypted** device-to-device sync with QR pairing and a 6-digit verification code (SAS).
- **Local-first**: clipboard content lives on your devices. Signalling (when needed) only introduces devices and never stores clipboard contents.
- **Honest platform support**: Android 10+ restricts background clipboard reads and iOS heavily restricts background pasteboard access. PastePigeon adapts to what each OS actually permits instead of pretending otherwise.
- Sensitive-content detection happens **on-device** and can block automatic sync of passwords, OTPs, keys and tokens.

## Repository layout

```text
apps/
  windows/              Windows desktop app (Tauri 2 + Rust + React/TypeScript)
  web/                  Phone web client (React + TypeScript + Noise XX, served by the Windows app)
  android/              Android app (Kotlin + Jetpack Compose)
  ios/                  Native iOS companion (SwiftUI, planned — requires macOS/Xcode)
site/                   Static landing / download page (deployed on Vercel)
crates/
  pigeon-core/          Shared Rust core: model, crypto, pairing, protocol, history, sync, discovery
  pigeon-cli/           Headless node / `pigeon` CLI for real two-process testing
docs/
  research/             Clean-room competitor teardown (SlightDrop 0.9.5)
  protocol/             Clipboard sync protocol specification
  adr/                  Architecture decision records
scripts/                E2E smoke tests (CLI, real Windows app), icon generator
.github/workflows/      CI (Rust fmt/clippy/test + E2E, Windows app, Android APK) and tagged releases
```

## What works today

See [`ROADMAP.md`](ROADMAP.md) for the milestone checklist. At the time of writing:

- Protocol specification and security model: [`docs/protocol/clipboard-sync.md`](docs/protocol/clipboard-sync.md)
- Clean-room SlightDrop teardown: [`docs/research/slightdrop-teardown.md`](docs/research/slightdrop-teardown.md)
- `pigeon-core` Rust crate: clipboard item model, BLAKE3 content hashing, sensitive-content heuristics, Noise XX encrypted channel, 6-digit SAS, trusted-device store, history store, sync engine with loop prevention, LAN discovery for trusted devices, and the chunked `file_transfer_v1` extension with integrity verification and incoming progress snapshots. Unit-tested.
- `pigeon` CLI: headless node that can act as a pairing host or joining device over a LAN TCP link and exchange clipboard items and files with real end-to-end encryption. Supports LAN discovery (`pigeon discover`, `pigeon send --discover`) and file transfer (`pigeon send-file`, `host --save-dir`). Covered by the two-process `scripts/e2e_smoke.py`.
- Windows app: Tauri 2 tray utility with real Windows clipboard monitoring, QR pairing with 6-digit SAS approval, device list with per-device permissions, clipboard history, quick send, pause-sync toggle, auto-reconnect to remembered trusted devices, automatic connection to trusted devices found via LAN discovery, an optional "Start with Windows" toggle (hidden tray startup), and end-to-end encrypted file transfer (send via a file picker or by dragging a file onto a device, receive into a verified `received` folder, per-device permission, 50 MiB cap). The refreshed UI adds a **command palette (`Ctrl+K`)**, **drag & drop file sending** from Explorer, **live transfer progress** (floating dock and per-device progress bars), **re-send from history**, a **received files list** in Settings, a **System/Light/Dark theme switcher** persisted in `settings.json`, stat cards, pill filters and sonner-style toasts. In alpha.7 the app also **imports text already on the clipboard at startup** into local history (without broadcasting it), validates the web port (only `0` or `1024–65535`), rate-limits new inbound connections per source IP (30 per 10 s, on top of the 16-admission cap), and lists every candidate LAN address (best first) when pairing for the phone web client. Alpha.8 adds **Far from home** direct pairing: the app/CLI can advertise a reachable `hostname:port` (Tailscale/VPN overlay, forwarded public IP or DDNS), and the phone web client can use a configured `https://` tunnel (or `http(s)://` VPN/forwarded URL) to the PC's web port; no PastePigeon relay server is involved and the UI explains the reachability requirement honestly. Verified locally with `scripts/smoke_windows_app.py` (real app + real Windows clipboard + CLI peer: receive → history + clipboard write, no echo, local capture, sensitive block, paused sync, remembered-address auto-reconnect, LAN discovery, `--hidden` startup, file transfer in both directions, `list_received_files`, `send_history_item`, startup clipboard import without broadcasting, web-candidate DTOs, web server CSP/headers and `Origin`/`Host` rejection, a real Noise XX handshake through the LAN WebSocket bridge, and live-webview DOM checks for the command palette, view navigation, received-files list, web URLs and backend-persisted theme switch).
- Phone web client (LAN / far-from-home): the Windows app can serve a local web page (default port `47825`) so a phone can scan the QR code, pair with the same 6-digit SAS, and send/receive clipboard text and files in the browser. On the same Wi‑Fi it works over the LAN; far from home it can work through a shared VPN/overlay address or through a user-configured `https://` tunnel / `http(s)://` forwarded URL that reaches this PC's web port (the web client always connects to the same origin that served the page). The web client uses the same Noise-encrypted protocol over a local WebSocket bridge; the page must stay open, phone browsers can't read their own clipboard automatically (paste copied text into the page), incoming text stays in the tab's memory and received files go to the browser's Downloads folder. The server validates `Host`/`Origin` on `/ws` (local IP literals/`localhost` on the bound port, or the single configured remote web origin; foreign origin or DNS-rebinding host → 403), sends a strict CSP and isolation headers, limits upgrades to 20 per 10 s per IP and 16 bridges total, and shuts down within 1.5 s. **Plain `http://` gives no secure-context guarantee: an active attacker on the same network or on a plain-HTTP forwarded path could tamper with the served JavaScript — prefer an `https://` tunnel for far-from-home web use, and only use plain HTTP on trusted networks with the 6-digit code confirmed on the PC.** See [`SECURITY.md`](SECURITY.md) and [`apps/web/README.md`](apps/web/README.md).
- Landing page & downloads: static site in [`site/`](site/) (live at <https://pastepigeon.vercel.app>), configured by [`vercel.json`](vercel.json). Download cards resolve the newest GitHub release for the Windows installer, portable exe, CLI (Windows and Linux) and `SHA256SUMS.txt`, falling back to the Releases page; there is no backend, relay or proxy.
- **Preview downloads:** unsigned Windows installer, portable exe, CLI builds and checksums are published on the [Releases page](https://github.com/Twinion16/pastepigeon/releases). The latest preview is [`v0.1.0-alpha.8`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.8) (far-from-home direct pairing: use a reachable VPN/Tailscale/DDNS/public address or an HTTPS tunnel for the phone web client — no relay server; hostname-aware pairing/manual connect and candidate picker). Previous previews: [`v0.1.0-alpha.7`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.7) (security hardening: `/ws` Origin/Host checks, per-IP rate limits, bounded web shutdown, multi-NIC pairing candidates, theme persisted in `settings.json`, startup clipboard import, web limits docs, expanded CI/tests and landing-page CLI/checksum downloads), [`v0.1.0-alpha.6`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.6) (phone web client served by the Windows app over the LAN, plus the static landing page source) and [`v0.1.0-alpha.5`](https://github.com/Twinion16/pastepigeon/releases/tag/v0.1.0-alpha.5) (redesigned Windows UI, command palette, drag-and-drop file sending, live transfer progress and received-files list).
- Android app: **scaffold only** — local-only history, foreground capture, Share Sheet text target, no sync transport yet. See [`apps/android/README.md`](apps/android/README.md).
- iOS: **not started**; native SwiftUI client requires a Mac with Xcode. See [`apps/ios/README.md`](apps/ios/README.md).

**Not implemented yet:** image clipboard sync, mDNS/service-record discovery (a lightweight UDP broadcast probe/announce is implemented instead), NAT traversal/relay, Android/iOS sync transport, encryption at rest, signed release installers. The UI shows these honestly rather than faking them.

## Design in one minute

| Layer | Choice |
|---|---|
| Crypto | Noise XX handshake (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) via `snow`; static X25519 device identity |
| Pairing | QR/link payload with host address + one-time token + host static public key; both screens show a 6-digit SAS derived from the Noise handshake hash |
| Trust | Trusted devices stored locally with per-device permissions (`clipboard_sync`, `auto_apply`, `receive_files`) |
| Transport | Length-prefixed Noise messages over TCP on the local network now, plus UDP broadcast discovery (hint only, never trusted); remote P2P / relay later |
| Sync | Immutable clipboard items (`id`, `origin_device`, content hash); echo suppression and dedupe by item id + hash window |
| History | Local store with search, filters, pin, favourite, collections, retention and device-of-origin metadata |
| Platform limits | Windows full monitoring; Android foreground capture + Share Sheet (no background clipboard reads on Android 10+); iOS Share Sheet + explicit pasteboard actions; macOS later |

### Security notes

- Clipboard content is **never** written to diagnostic logs by PastePigeon code.
- The pairing token is one-time and the QR is meant to be shown only while pairing.
- On first pairing both devices must show the **same 6-digit code** and the user approves on both.
- This project has not yet had an independent security audit. Do not use pre-release builds for secrets you cannot afford to lose.

See [`SECURITY.md`](SECURITY.md) for reporting vulnerabilities.

## Build & run

### Rust core and CLI

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p pigeon-cli
python scripts/e2e_smoke.py
```

`pigeon --help` lists every command (`info`, `devices`, `forget`, `history`, `host`, `join`, `send`, `send-file`, `discover`). Two-process local demo in PowerShell terminals (the `--yes` flag auto-approves the SAS code for demos; omit it to confirm the 6-digit code manually on each side):

```powershell
# Terminal 1 — host (Windows PC role); prints PAIRING_URI=...
# Add --discover to answer LAN discovery probes on UDP 47824.
.\target\debug\pigeon.exe host --pair --name "My PC" --bind 127.0.0.1:47823 --discover

# Terminal 2 — join using the URI printed by the host
.\target\debug\pigeon.exe join "pastepigeon://pair?..." --name "Demo node" --send "hello from the guest"

# Later, send to the trusted host again (use the host's device id from `pigeon devices`)
.\target\debug\pigeon.exe send 127.0.0.1:47823 --device <host-device-id> --text "trusted reconnect"

# Or find the trusted host on the local network and send without typing its address
.\target\debug\pigeon.exe discover
.\target\debug\pigeon.exe send --discover --device <host-device-id> --text "found you"

# Send a file (up to 50 MiB) to a trusted host; it lands in <data-dir>/received
# on the receiver after size + BLAKE3 verification (use --save-dir on `host` to
# choose another folder, and --discover to resolve the address automatically)
.\target\debug\pigeon.exe send-file 127.0.0.1:47823 --device <host-device-id> --file report.pdf
```

By default the CLI stores data in `%APPDATA%\PastePigeon` (or `$HOME/.local/share/pastepigeon`); pass `--data-dir <path>` or set `PIGEON_DATA_DIR` to keep demos isolated.

### Windows app (Tauri 2)

Requirements: Rust (MSVC toolchain + Visual Studio C++ Build Tools), Node.js 20+, WebView2 Runtime (built into Windows 11).

```powershell
cd apps/windows
npm install
npm run tauri build      # or: npm run tauri dev
```

For a fast debug build without bundling, build the frontend first (`npm install && npm run build`) so `../dist` exists, then:

```powershell
cargo build --manifest-path apps/windows/src-tauri/Cargo.toml --features custom-protocol
```

(`custom-protocol` embeds the built `dist/` in the binary. Without it, a debug build points the webview at the vite dev server on `http://127.0.0.1:1420`, so run `npm run tauri dev` or a vite dev server if you omit the feature.)

The default debug binary is `apps/windows/src-tauri/target/debug/pastepigeon.exe`. To run it in the foreground with a console log and an isolated data folder:

```powershell
$env:PIGEON_DATA_DIR = "$env:TEMP\pigeon-dev"
.\apps\windows\src-tauri\target\debug\pastepigeon.exe
```

Setting `PIGEON_DATA_DIR` is optional and useful for throwaway test profiles (the smoke test uses it); debug builds print `pastepigeon:` status lines to stdout/stderr, never clipboard contents. The phone web client is embedded into the app binary, so build `apps/web` before building the backend:

```powershell
cd apps/web
npm ci
npm test              # unit tests (39)
npm run build         # emits apps/web/dist, embedded by the backend
npm run test:interop  # later, after `cargo build -p pigeon-cli` from the repo root
```

Build the app for the smoke test with `cargo build --manifest-path apps/windows/src-tauri/Cargo.toml --features custom-protocol` so the debug exe serves the built frontend from `dist/` (without the feature it points at the vite dev server and shows an error page). `cargo test --manifest-path apps/windows/src-tauri/Cargo.toml` runs the backend unit tests (`web.rs` asset headers, Host/Origin validation, rate limiting and real binary WebSocket bridge, `net.rs` LAN ranking, `rate_limit.rs`, web port validation, autostart). `python scripts/smoke_windows_app.py` runs the real app against a seeded identity and exercises the phases above, including the alpha.7 checks (startup clipboard import, pairing web candidates, Settings web URLs, theme persisted through the backend and `settings.json` with no `localStorage`, embedded web assets/CSP/headers, `/ws` 403 checks and a real Noise XX handshake over the WebSocket bridge).

A quick tour of the Windows app UI:

- **Command palette** — `Ctrl+K` (or the sidebar/header "Quick actions" button) opens grouped results: navigate views, pause/resume sync, open the received folder, switch theme, or search clipboard history and press `Enter` to copy a clip. Arrow keys navigate, `Esc` closes.
- **Drag & drop file sending** — drag files from Explorer onto the window. A full-window overlay lists every connected device that can receive files; drop onto a device chip (or, on the Devices tab, onto the target dropzone or device card) to offer the first dropped file. One file is offered per drop; if several files are dropped the app tells you only the first was sent.
- **Live transfer progress** — the backend emits `transfer-progress` events (`offering`, `transferring`, `verifying`, `done`, `failed`, `declined`) for real sends and receives. The UI shows them in a floating Transfers dock (bottom-left, with a shortcut to the received folder) and as a progress bar inside the matching device card. Finished rows dismiss themselves after a few seconds. Clipboard contents and file names are never logged.
- **History actions** — every history card can copy, pin, favourite, edit its collection, delete, or **send to connected devices** (re-sends the existing entry without creating a duplicate; peers that already originated the item ignore it by protocol).
- **Settings** — received-files list (newest first, skipped partial `.part` files, refresh button), System / Light / Dark appearance, device info, startup toggle, sync controls, sensitive-content policy, retention, phone web client toggle/port (validated: `0` or `1024–65535`, with all candidate web addresses and firewall hints) and browser-limit notes.
- **Transfers and theming** — the appearance preference is stored in `settings.json` through the `set_theme` command and applied via `data-theme` from the backend's status snapshot (no `localStorage`), so it survives restarts and webview data clears; "System" follows your Windows light/dark setting. Motion is reduced automatically when Windows asks for reduced motion.

`pastepigeon.exe --hidden` starts straight into the tray without showing the window; it is the same flag the Settings → Startup toggle stores in the per-user Windows Run key (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `PastePigeon`). No administrator rights are needed. The portable exe stores its absolute path, so turn the toggle off and on again after moving the file.

### Releases

Pushing a `v*` tag runs [`.github/workflows/release.yml`](.github/workflows/release.yml), which builds the NSIS installer, a portable Windows executable, the `pigeon` CLI for Windows and Linux, generates `SHA256SUMS.txt` and publishes a GitHub Release. Pre-release builds are unsigned; verify checksums and read [`SECURITY.md`](SECURITY.md) before using them with sensitive data. See the [Releases page](https://github.com/Twinion16/pastepigeon/releases) for downloads.

### Android app (scaffold)

Source and Gradle configuration live in [`apps/android/`](apps/android/README.md). Building requires JDK 17, Android SDK platform 35 and Gradle 8.9+. The Windows machine used for this scaffold had no JDK/Android SDK installed, so Android has not been compiled locally; the CI `android` job builds `assembleDebug` and uploads the APK. The app currently offers local-only history and no sync transport (no `INTERNET` permission).

### iOS (planned)

[`apps/ios/README.md`](apps/ios/README.md) describes the intended native SwiftUI client. It requires macOS and Xcode and is not started.

## Honest platform limitations

| Platform | Clipboard monitoring | What PastePigeon does |
|---|---|---|
| Windows | Full (`GetClipboardSequenceNumber` polling) | Automatic capture, dedupe, encrypted sync, history, quick send, tray operation |
| Android 10+ | Foreground only for third-party apps | Scaffold today: capture on app resume / button tap, Share Sheet text target, local history. Planned: sync via shared core, notification tap-to-copy on receive |
| iOS | No reliable background pasteboard reading; pasteboard privacy prompts | Planned native app with Share Extension and explicit pasteboard actions; never claims background sync |
| macOS | Full (future) | Planned after Windows/Android/iOS |

## License

MIT © Twinion16 and PastePigeon contributors. See [`LICENSE`](LICENSE).

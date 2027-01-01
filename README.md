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
  android/              Android app (Kotlin + Jetpack Compose)
  ios/                  Native iOS companion (SwiftUI, planned — requires macOS/Xcode)
crates/
  pigeon-core/          Shared Rust core: model, crypto, pairing, protocol, history, sync
  pigeon-cli/           Headless node / `pigeon` CLI for real two-process testing
docs/
  research/             Clean-room competitor teardown (SlightDrop 0.9.5)
  protocol/             Clipboard sync protocol specification
  adr/                  Architecture decision records
.github/workflows/      CI (Rust fmt/clippy/test; Android build when SDK available)
```

## What works today

See [`ROADMAP.md`](ROADMAP.md) for the milestone checklist. At the time of writing:

- Protocol specification and security model: [`docs/protocol/clipboard-sync.md`](docs/protocol/clipboard-sync.md)
- Clean-room SlightDrop teardown: [`docs/research/slightdrop-teardown.md`](docs/research/slightdrop-teardown.md)
- `pigeon-core` Rust crate: clipboard item model, BLAKE3 content hashing, sensitive-content heuristics, Noise XX encrypted channel, 6-digit SAS, trusted-device store, history store, sync engine with loop prevention.
- `pigeon` CLI: headless node that can act as a pairing host or joining device over a LAN TCP link and exchange clipboard items with real end-to-end encryption.
- Windows app: Tauri 2 tray utility with Windows clipboard monitoring, pairing, device list and clipboard history. (Build instructions below.)

## Design in one minute

| Layer | Choice |
|---|---|
| Crypto | Noise XX handshake (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) via `snow`; static X25519 device identity |
| Pairing | QR/link payload with host address + one-time token + host static public key; both screens show a 6-digit SAS derived from the Noise handshake hash |
| Trust | Trusted devices stored locally with per-device permissions (`clipboard_sync`, `auto_apply`, `receive_files`) |
| Transport | Length-prefixed Noise messages over TCP on the local network now; remote P2P / relay later |
| Sync | Immutable clipboard items (`id`, `origin_device`, content hash); echo suppression and dedupe by item id + hash window |
| History | Local store with search, filters, pin, favourite, retention and device-of-origin metadata |
| Platform limits | Windows full monitoring; Android foreground/Share Sheet/quick settings + optional IME later; iOS Share Sheet + explicit pasteboard actions; macOS later |

### Security notes

- Clipboard content is **never** written to diagnostic logs by PastePigeon code.
- The pairing token is one-time and the QR is meant to be shown only while pairing.
- On first pairing both devices must show the **same 6-digit code** and the user approves on both.
- This project has not yet had an independent security audit. Do not use pre-release builds for secrets you cannot afford to lose.

See [`SECURITY.md`](SECURITY.md) for reporting vulnerabilities.

## Build & run

### Rust core and CLI

```powershell
cargo test --workspace
cargo run -p pigeon-cli -- --help
```

Two-process local demo (after `cargo build -p pigeon-cli`):

```powershell
# Terminal 1 — host (Windows PC role)
pigeon host --name "My PC" --listen 0.0.0.0:47823

# Terminal 2 — join using the URI printed by the host
pigeon join "pastepigeon://pair?..."
```

### Windows app (Tauri 2)

Requirements: Rust (MSVC toolchain), Node.js 20+, WebView2 Runtime (built into Windows 11).

```powershell
cd apps/windows
npm install
npm run tauri build      # or: npm run tauri dev
```

`cargo build -p pastepigeon-windows` compiles the Rust backend without bundling.

### Android app

Source and Gradle configuration live in `apps/android/`. Building requires JDK 17 and the Android SDK (platform 35). The local Windows machine used for the initial commit did not have the Android toolchain installed, so Android has not been compiled locally yet; CI is wired to compile it.

## Honest platform limitations

| Platform | Clipboard monitoring | What PastePigeon does |
|---|---|---|
| Windows | Full (clipboard sequence number / listener) | Automatic capture, dedupe, sync, history |
| Android 10+ | Foreground only for third-party apps | Capture while the app is open, Share Sheet target, "Send copied item" action; notification tap-to-copy on receive; Quick Settings tile; IME is investigated as an optional companion |
| iOS | No reliable background pasteboard reading; pasteboard privacy prompts | Native app with Share Sheet extension and explicit "Copy from PastePigeon" actions; never claims background sync |
| macOS | Full (future) | Planned after Windows/Android/iOS |

## License

MIT © Twinion16 and PastePigeon contributors. See [`LICENSE`](LICENSE).

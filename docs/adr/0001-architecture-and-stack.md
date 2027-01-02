# ADR 0001 — Architecture and stack for PastePigeon

- **Status:** Accepted
- **Date:** 2027-01-01
- **Deciders:** Twinion16 and PastePigeon contributors
- **Related:** [`docs/protocol/clipboard-sync.md`](../protocol/clipboard-sync.md), [`docs/research/slightdrop-teardown.md`](../research/slightdrop-teardown.md)

## Context

PastePigeon is a clipboard-first, local-first, end-to-end encrypted sync tool for Windows, Android, iOS, and later macOS. Before writing code we did a clean-room teardown of SlightDrop 0.9.5 (see the research document) and took these lessons:

- Users expect clipboard features to be focused, fast, and explicit about privacy; SlightDrop's clipboard is bounded (64 KB text / 2 MB PNG, no history integration) and Android capture is foreground-only.
- A visible 6-digit SAS confirmation on first pairing is good UX and strong against man-in-the-middle attacks.
- Honest warnings about OS limits (Android 10+ background clipboard restrictions, iOS pasteboard restrictions) are necessary; pretending to offer background access would be dishonest.
- For clipboard sync, the amount of data is small (text), so a compact, well-understood cryptographic protocol and a shared policy engine matter more than a complex transport.
- We must not copy SlightDrop code, assets, branding, or protocol; our protocol, identifiers, and visual identity are original.

The first milestone must deliver a working **MVP: Windows + Android text sync with pairing and secure communication** while the codebase is small enough for a single maintainer to keep clean and correct. Native platforms are required (a browser PWA cannot reliably read the clipboard in the background, and the user has a Mac for native iOS later).

## Decision

### 1. One shared protocol core in Rust (`crates/pigeon-core`)

- All protocol, cryptographic, policy, and storage logic lives in a platform-neutral Rust crate: the modal, protocol messages, Noise XX handshake (`snow`), pairing URIs, trust store, history store, and the loop-safe `SyncEngine`.
- Clients do not re-implement sync policy. The Windows app and CLI link `pigeon-core` directly. Android and iOS either link the core as a native library (Rust JNI / C ABI) or, initially, implement the documented wire protocol and validate it against the CLI (see "Consequences").
- Cryptography uses a single Noise suite (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) via `snow`, BLAKE3 for hashing/SAS derivation, and OS randomness. No custom primitives. The protocol spec is normative and public.

### 2. Transport: length-prefixed Noise frames over LAN TCP first

- Protocol v1 opens a direct TCP connection (default port `47823`) to a reachable address: a local-network/VPN address, or a user-supplied public/DDNS/tunnel-forwarded hostname when the user has made that path reachable. Pairing links carry `host:port`, a one-time token, and the host's static public key; QR codes encode that link. PastePigeon does not provide rendezvous, NAT traversal, or a relay.
- Each Noise transport message is one JSON `WireMessage` in a 4-byte big-endian length-prefixed frame, with a hard 128 KiB plaintext cap.
- Remote connectivity (NAT traversal, relay, rendezvous) is deliberately deferred. When added, signalling will introduce devices only; clipboard items will remain end-to-end encrypted and are never stored by any server.

### 3. Windows client: Tauri 2 + Rust backend + React/TypeScript frontend

- The Rust backend owns the listener, sessions, clipboard access (`windows-sys` Win32 clipboard APIs + `GetClipboardSequenceNumber` polling), persistence, and tray. The React/TS frontend is a thin, strictly typed view layer calling Tauri commands; it never touches secrets or performs crypto.
- Tauri 2 was chosen over Electron (much smaller binaries and lower memory, no bundled Chromium; WebView2 is built into Windows 11) and over WPF (reuses the Rust core directly and shares UI skills with web tooling). The UI uses a custom light/dark design system and hides to the system tray so clipboard capture continues while the window is closed.
- The tray menu offers Open, Pair a device…, and Quit. Closing the window hides it; quitting exits.

### 4. A real headless CLI node (`crates/pigeon-cli`, binary `pigeon`)

- The CLI is not a mock: it is a full protocol participant (`host`, `join`, `send`, `info`, `devices`, `forget`, `history`) using the same `pigeon-core`. It acts as the reference implementation for test vectors and for CI end-to-end tests (`scripts/e2e_smoke.py`) covering pairing, SAS agreement, encrypted exchange, trusted reconnect, sensitive blocking, and rejection of untrusted devices.
- The CLI is also the first cross-platform build target, proving `pigeon-core` stays platform-neutral.

### 5. Android client: Kotlin + Jetpack Compose (foreground-honest)

- Native Kotlin with Jetpack Compose, `minSdk 26`, targeting Android 10+ behaviour honestly: clipboard capture happens while the app is in the foreground (plus Share Sheet `ACTION_SEND` intents and explicit user actions). No accessibility-service or hidden background clipboard reading.
- The Android client is scaffolded in `apps/android`. To keep the crypto implementation single-sourced, the plan is to bind the Rust core via JNI in a later milestone; until then the Android app ships no fake "pairing" or "sync" UI and clearly labels sync as not yet available.

### 6. iOS/macOS: native SwiftUI, built on a Mac

- Native iOS (and later macOS) requires macOS and Xcode, which the maintainer has. The repository carries `apps/ios/README.md` describing the intended design; no placeholder Xcode project is checked in from Windows. iOS will use explicit pasteboard actions and Share Extension flows rather than claiming background clipboard access.

### 7. Repository and licensing

- Public GitHub repository `Twinion16/pastepigeon`, MIT licensed, conventional commits, CI on GitHub Actions for Rust (fmt, clippy `-D warnings`, tests, E2E smoke, Windows Tauri check) and Android.

## Consequences

**Positive**

- One security-sensitive implementation (`pigeon-core`) shared by desktop and CLI; identical sync policy and cryptography across platforms.
- Fast feedback loop: `cargo test` (40 unit tests), `scripts/e2e_smoke.py` (two real processes over TCP), and `scripts/smoke_windows_app.py` (real Tauri app + real Windows clipboard + CLI peer).
- Small attack surface: pairwise sessions only, strict caps, no relay server, no telemetry.
- Tauri keeps the Windows app lightweight and native-feeling; tray support is first-class.

**Negative / trade-offs**

- Two languages on the desktop (Rust + TypeScript) and three on Android once JNI is added; contributors need Rust and either web or mobile experience.
- No automatic NAT traversal/relay means cross-network pairing only works when the user supplies a reachable path (VPN/overlay, port forwarding, DDNS/public IP, or a tunnel to the web port); users must also deal with firewall prompts on first listen.
- Identity keys and history are stored as plain JSON under the user's profile (protected by OS account and disk permissions, not application-level encryption). This is documented in `SECURITY.md`; encrypting at rest with OS keystores is a future milestone.
- The Android scaffold cannot be compiled on the original Windows machine (no JDK/SDK); CI is the first place it compiles. iOS code cannot even be written on Windows.
- `snow` and `blake3` are well-regarded RustCrypto ecosystem crates, but PastePigeon has not yet had an independent security audit.

**Alternatives considered and rejected**

- **Electron + Node crypto:** larger, heavier, slower startup, more memory; no reuse of Rust core without native modules anyway.
- **.NET/WPF like SlightDrop:** would fragment protocol logic into C# and Kotlin and slow the open-source contributor base; less natural for Rust core reuse.
- **Flutter for both mobile apps:** single UI codebase, but Rust interop is heavier than simple JNI, and it conflicts with the goal of a native SwiftUI iOS client.
- **Browser/PWA iPhone client like SlightDrop:** requires WebRTC signalling and cannot provide honest background clipboard or native pasteboard workflows; native iOS on the maintainer's Mac is the better long-term answer, PWA only as a possible stopgap.
- **TLS with self-signed certificates (as SlightDrop Android appears to use):** certificate pinning and key confirmation are easy to get subtly wrong; Noise XX gives us a small, standard, mutually authenticated protocol with SAS built from the handshake hash.
- **Central relay/cloud clipboard (like commercial universal clipboards):** contradicts local-first and privacy-by-design goals; deferred P2P or relay signalling may be layered on later without servers ever seeing clipboard contents.

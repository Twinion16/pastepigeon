# SlightDrop 0.9.5 — clean-room teardown

**Research date:** 2027-01-01  
**Target:** https://slightdrop.com/ (version 0.9.5 at time of capture)  
**Purpose:** Understand the competitor's architecture, security model and UX so PastePigeon can make different, better-informed decisions. This is competitive research, not a copying exercise.

> **Clean-room boundary.** All artifacts were kept outside the PastePigeon repository. We recorded observations, protocol facts and lessons learned; no SlightDrop source, binaries, images, copy, visual assets or trademarks were copied into PastePigeon. PastePigeon uses its own protocol, code, naming, visual identity and UX.

---

## 1. Artifacts & method

Downloaded from the vendor's public download endpoints and matched against the vendor's published checksums:

| Artifact | Size | SHA-256 | Checksum |
|---|---:|---|---|
| `Slightdrop-0.9.5.apk` | 267,023 B | `50b0bee7335635fb9b797b38015247c0ded3b29774cefd1ca8b621ae4186dbb7` | matches `SHA256SUMS.txt` |
| `Slightdrop-0.9.5.exe` | 1,373,696 B | `2e3e2a844508dfc95ac1dba4490b04a4ccbb168367fd1eaa50e412d4cd56f1dd` | matches `SHA256SUMS.txt` |
| `Slightdrop-0.9.5-Mac-Beta.dmg` | 1,126,196 B | `318e5665be5c58d68f3ebaa720c18c614ca66a562eaa32b0ee2bfaa9d18a8027` | matches `MAC-SHA256SUMS.txt` |

Public web assets were fetched directly (`/iphone`, `/connect`, `theme.js`, `jsQR.js`, `scan.js`, `pair-ui.js`, `peer-files.js`, `pair.js`, `qrcode.js`). The Mac DMG was hash-verified but not analysed.

**REA 6.4.0 (CLI)** was used for the primary static analysis:

| REA command | Result |
|---|---|
| `rea doctor --json` | environment healthy |
| `rea inspect-managed-artifact Slightdrop-0.9.5.exe` | success — `ev_76ee6deebbcbb5f5cb4d9ae59a46f0d6189fe3c13d2a0b3628b9ee7b9e91e63c` |
| `rea inspect-managed-native-boundaries Slightdrop-0.9.5.exe` | success — `ev_0d7c64e5aefd4b07ffb1a268bedc64e1473111cc0eb138f2732ba27133e4fd52` |
| `rea inspect-managed-members Slightdrop-0.9.5.exe` | partial: `resource-limit` — CLI metadata exceeded the provider's representation budget; evidence `ev_32c81f06154ed8f0c33d7b4e4f25068b9199399eb1b59fa3c09cfee5af5ace9c` |
| `rea analyze-javascript-application web/` | success — `ev_f86586df48f3429998610c93bbd69d0fdc44f59848f52228699388ec08919596`; static graph + 40 findings; semantic graph for `pair.js`/`peer-files.js` hit result-budget limits, source read directly |
| `rea inspect-android-package` / `search-android-classes` | blocked: no `REA_JADX_MCP_JAR` (caller-supplied jadx-headless-mcp 0.7.1) configured |
| `rea analyze <exe|apk>` | provider unavailable (no Ghidra/Java) / capability unavailable, which pointed to the managed and Android-specific providers above |

**Fallback inspection (outside REA):**
- Windows EXE: CLI manifest resource extraction (23 embedded gzip-compressed resources verified byte-for-byte) and .NET metadata/type/method/string reads via `dnfile`.
- APK: manifest decoding and DEX class/string inventory via `androguard` (pure static read; app never installed or executed).
- Web JS: direct source reading (all public, readable JavaScript).

**What was not done:** no app was installed on a phone, no live pairing session was created against the vendor's signalling server, and no traffic was captured from the vendor's servers. Runtime claims below are therefore marked as inference.

---

## 2. Summary of findings

1. **SlightDrop is a file-transfer tool that now ships clipboard features.** The public site is dominated by Bubble Drop and file sharing, but the 0.9.5 Windows and Android binaries contain explicit "Universal Clipboard" functionality (text/PNG sync between trusted paired devices). It is bounded and opt-in, and clipboard content is kept out of transfer history.
2. **Windows is a single small .NET Framework 4.8 WPF executable** (~1.37 MB) with no native application code of its own beyond 12 P/Invoke calls. It embeds WebView2 managed DLLs/loaders and a gzip-compressed copy of its iPhone web app, unpacked at runtime for the "Pair iPhone" window.
3. **Android is a compact Java/Kotlin app** (single 571 KB DEX, no native libraries) that implements the LAN peer protocol itself over TCP/UDP/TLS with AES-GCM, mDNS (`_slightdrop._tcp.local`), Wi-Fi Aware and local-only hotspot fallbacks.
4. **iPhone support is a Safari PWA**, not a native iOS app. It uses browser WebRTC data channels (DTLS) with ECDSA P-256 device identities, and a cloud signalling service used only for introduction. There is no TURN relay — if direct connectivity fails, pairing fails.
5. **Two pairing paths exist:** an encrypted "Pair iPhone" flow (QR or six-digit code + SAS-style number matching) and an older **Guest QR** flow that is plainly labelled **unencrypted local HTTP**.
6. **Relative to SlightDrop's public positioning, PastePigeon's differentiation remains strong:** clipboard-first UX, shared searchable clipboard history, native iOS (when built on a Mac), open source/MIT, and a protocol we control end-to-end.

---

## 3. Public surface

- Landing page tagline: "Drag here. *Drop there.*" — "Move files between nearby devices on the same Wi-Fi." Sections: Demo, Devices, Sizes, Pair iPhone, FAQ, Download.
- Downloads: `/get/android` → `/downloads/Slightdrop-0.9.5.apk`; `/get/windows` → `/downloads/Slightdrop-0.9.5.exe`; `/get/mac` → `/mac-beta/Slightdrop-0.9.5-Mac-Beta.dmg`; `/get/iphone` → `/iphone` (HTML PWA guide).
- `/connect` is a desktop-browser host page for pairing an iPhone; `/iphone` is the phone side. Both load the same modules: `pair.js`, `pair-ui.js`, `peer-files.js`, plus `qrcode.js` (PC) or `jsQR.js` + `scan.js` (phone).
- Site copy explicitly describes the older Guest QR as "a separate, unencrypted session"; `/connect` CSP allows WebSocket connections to `wss://slightdrop.com` and `wss://slightdrop.pages.dev`.

---

## 4. Windows application (managed PE/CLI)

### 4.1 Identity and packaging (`inspect-managed-artifact`, evidence `ev_76ee6dee…`)

| Property | Observed value |
|---|---|
| Format | PE32, x86 (AnyCPU managed), 3 sections, CIL only, not ReadyToRun, not strong-name signed |
| Assembly | `Slightdrop`, version `0.9.5.0`, .NET Framework 4.8 (`v4.0.30319`) |
| Metadata | 337 TypeDefs, 1,997 MethodDefs, 682 custom attributes, 23 manifest resources |
| UI stack | WPF (`PresentationFramework`/`PresentationCore`/`WindowsBase`) + `System.Windows.Forms` + **Microsoft.Web.WebView2.Wpf/Core 1.0.3537.50** embedded as resources |
| WinRT | References `Windows.Data`, `Windows.Storage`, `Windows.ApplicationModel` (WinRT interop for file pickers/storage) |
| Other | `System.Security`, `System.Web.Extensions` (JSON), no third-party crypto library |

**Inference:** WPF is the main shell; WebView2 is bootstrapped from embedded managed DLLs plus `sdphone.loader-{x86,x64,arm64}` native loaders, so the PC does not require the WebView2 SDK at build time and can show the bundled iPhone web app inside the app ("Pair iPhone").

### 4.2 Embedded resources (extracted outside repo, all 23 hashes verified)

- `Guest.html` — plain HTML/JS "Guest transfer" page for uploading files from a phone browser to the PC over local HTTP. UI explicitly warns: *"Guest transfer uses unencrypted local HTTP. Only use this link on a private network you trust, with non-sensitive files."* Each upload is approved on the PC ("45 seconds" prompt); limits: 1 GiB per file, 50 files, 32,000-char notes.
- `sdphone.*` — **gzip-compressed** copies of the iPhone web app (`connect.html`, `iphone.html`, CSS, `pair.js`, `pair-ui.js`, `peer-files.js`, `scan.js`, `jsQR.js`, `qrcode.js`, icons, manifest) plus the two WebView2 managed assemblies and three native loader DLLs. Plain sizes match the live public files (e.g. `pair.js` 19,707 B, `peer-files.js` 20,639 B).
- The bundled resources are written to a local cache by `PhoneAssets` (class name) and served/loaded into WebView2. A `PhoneWindow` class hosts it.

### 4.3 Native boundaries (`inspect-managed-native-boundaries`, evidence `ev_0d7c64e5…`)

Only 12 P/Invoke declarations, all standard user32/kernel32/shell32/gdi32:

- `AddClipboardFormatListener`, `RemoveClipboardFormatListener`, `GetClipboardSequenceNumber` → real Windows clipboard change notifications, not polling.
- `RegisterHotKey` / `UnregisterHotKey`, `GetAsyncKeyState` → global hotkeys and modifier inspection.
- `GetCursorPos`, `GetWindowLongW`/`SetWindowLongW` → cursor tracking for Bubble Drop / overlay windows and window subclassing.
- `MoveFileEx` (atomic-ish file replacement), `SHCreateItemFromParsingName` (shell file reveal/preview), `DeleteObject` (GDI cleanup).

### 4.4 Application architecture (from .NET metadata and user strings)

Readable type names recovered despite the provider budget limit (method names only, no C# decompilation):

| Type | Methods | What it indicates |
|---|---:|---|
| `Slightdrop.Drop` | 108 | Core coordinator: listener, discovery, pairing, trust, clipboard, transfers, outbox, guest server, mesh |
| `Slightdrop.MainWindow` | 391 | Main WPF window + views (Devices, Settings, Diagnostics, etc.) |
| `Slightdrop.Mesh77` (+ `MeshDns`, `MeshPeer`, `MeshJob`, `MeshGroup`, …) | 103 | "Mesh" subsystem — multi-device groups, group publishing, mDNS |
| `Slightdrop.Overlay`, `BubbleSurface`, `FloatingShelf`, `SpatialGrip`, `Drop`, `DragPoint` | 73 / 38 / 28 | Bubble Drop overlay, floating shelf/drag interactions, spatial edge/drop logic |
| `Slightdrop.Identity`, `Delivery`, `LocalRecord`, `Preferences` | 24 / 17 | Device identity, delivery queue/outbox, local persistence |
| `Slightdrop.PhoneWindow`, `PhoneAssets`, `PhoneFiles`, `ShareBridge`, `SendToLink`, `GuestServer`, `GuestQr` | — | iPhone WebView2 host, native file bridge for the web app, guest upload server/QR |
| `Slightdrop.DesktopRelease`, `DesktopUpgrade`, `UpdateProtocol` | — | Self-update: checks `https://slightdrop.pages.dev/updates/windows.json`; staged update helper |

Selected user strings and what they establish:

- **Identity / binding:** `Slightdrop.LocalTrust.2` (trust store/version), "Select Remember on both devices to keep this pairing", "Pairing again replaces the saved connection, permissions and pending deliveries", "The device identity changed. Check both screens and pair again."
- **LAN discovery / transport:** `_slightdrop._tcp.local`, `.local`, `Slightdrop/0.9.5` (HTTP User-Agent or service TXT), `/sd77/` HTTP endpoints (from APK; Windows has `GuestServer` + `Drop.Listen`/`BindListener`), fields `Port`, `SecondaryPort`, `listenPort`, UDP field `udp`, `ManualOnly`, "Enter a private IPv4 address with the port shown on the other device" → **mDNS plus manual IP:port fallback and a UDP discovery/beacon channel**.
- **Clipboard (shipped, opt-in):** "Clipboard text", "Clipboard.png", "Allow copied text and screenshots from this device to replace your clipboard. Send copies manually.", "Allow clipboard", "Enable clipboard sharing on this device and keep it nearby", "Replace your clipboard?", "This clipboard item is private. Choose another item.", "To send a screenshot, enable Universal Clipboard on both trusted devices.", "The image will replace the clipboard on …", "Clipboard sharing is off." Android strings add the concrete limits: **"Up to 64 KB of text or 2 MB as PNG. Paste received images within 10 minutes. Clipboard content stays out of history."** and "Sensitive clipboard content stayed on this phone." / "Possible code or password blocked. Clipboard unchanged on PC."
- **Mesh / multi-device:** "Publish to paired devices", "This replaces the clipboard on … if it allows clipboard sharing", "All paired nearby devices can download these copies while this PC is available. Removing the original won't remove its published copy", "Select Remember on both devices to keep this pairing", "Select between 1 and 20 paired devices", "up to 32 paired devices" for groups. **Inference:** clipboard "publish to all" and file "publish" are pull-based copies hosted by the PC/mesh, separate from direct sends.
- **Onboarding / modes:** "Allow pairing", "Only saved devices can pair", "Allow nearby devices to request pairing until you change this setting. You still approve each request", "Everyone" vs trusted-only visibility mode, "Auto-save accepts files and text without asking in My devices or Everyone mode."
- **Telemetry / update:** `https://slightdrop.pages.dev/api/event` with header `X-Slightdrop-Batch`; `SLIGHTDROP_QA`, `--slightdrop-qa`, `--slightdrop-production` flags; update JSON hosted on `slightdrop.pages.dev`.
- **iPhone bridge:** `wss://slightdrop.com/api/pair/watch`, `/api/pair`, `https://phone.slightdrop.invalid`, `https://pc.slightdrop.invalid` (inferred: virtual hosts used by WebView2/WebRTC context), "Use the internet to pair. Files go directly between devices."

**Conclusion (Windows):** A deliberate "thin native shell + web UI for iPhone pairing" design. Core LAN logic, clipboard, Bubble Drop and mesh live in C#; the iPhone browser conversation is hosted in WebView2 using the same JS as the public site. The embedded WebView2 DLLs are gzip-packed to keep the single EXE small.

---

## 5. Android application

### 5.1 Manifest (decoded from APK)

| Property | Value |
|---|---|
| Package / version | `com.slightdrop.app`, versionName `0.9.5`, versionCode `95` |
| SDK | minSdk 29 (Android 10), targetSdk 34, compileSdk 34 |
| Permissions | `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, `CHANGE_WIFI_STATE`, `CHANGE_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`, `POST_NOTIFICATIONS`, `NEARBY_WIFI_DEVICES` (neverForLocation flag), `ACCESS_FINE_LOCATION`/`ACCESS_COARSE_LOCATION` (maxSdk 32), `RECEIVE_BOOT_COMPLETED`, `REQUEST_INSTALL_PACKAGES` |
| Notable | **No `READ_CLIPBOARD`/foreground-service clipboard permission exists on Android**; clipboard access relies on being a foreground app / default IME-like timing (Android 10+ restriction). `usesCleartextTraffic="false"` in manifest (guest HTTP is Windows-hosted). `allowBackup=false`. |
| Activity | `MainActivity` (portrait, exported): launcher, `ACTION_SEND`/`ACTION_SEND_MULTIPLE` for `*/*`, and custom scheme `sd77://` (deep links / pairing) |
| Services | `TransferService` (foreground, `connectedDevice`, `stopWithTask=false`), `ReceiveTile` + `ShelfShortcut` (Quick Settings tiles: "Slightdrop" and "Bubble Drop"), `UpdateJob` (JobService for update checks) |
| Receivers | `ReceiveBoot` (BOOT_COMPLETED → restore receiving/background behaviour) |
| Providers | `ClipProvider` (authority `com.slightdrop.app.clip`, not exported, grantUriPermissions — internal content for sharing clipboard/file items), `UpdateProvider` (update APK delivery) |

### 5.2 Code structure (DEX classes and strings)

No native `.so` files; single 571 KB `classes.dex`; code is heavily R8-minified with synthetic lambdas removed, leaving readable app classes:

`MainActivity`, `TransferService`, `AwarePilot` (Wi-Fi Aware publish/subscribe + `DirectLink`), `MeshHttp`, `Trusted`, `Wire` (frame writer/reader: `Wire$Frame`, `Wire$Point`, `Wire$Tokens`), `ClipboardBridge` (ClipboardManager `OnPrimaryClipChangedListener`, reading text/PNG), `ClipProvider`, `Shelf` / `ShelfTile` / `ShelfShortcut` (Bubble Drop shelf items + tiles), `SpatialEdge` (drag-to-edge geometry), `BubblePage` / `BubbleGlass` (UI), `Art`, `SoftChime`, `Usage`, `Recovery`, `UpdateProtocol`/`UpdateProvider`/`UpdateJob`, `ReceiveTile`/`ReceiveBoot`.

Observed crypto/network primitives in DEX strings:

- `AES/GCM/NoPadding` + `GCMParameterSpec`, `KeyPairGenerator`, `KeyPair` → session encryption uses AES-GCM; key agreement class not directly visible in strings (likely ECDH via `KeyPairGenerator`, or TLS).
- `SSLServerSocketFactory` / `SSLSocketFactory` / `SSLSocket` → TLS-style socket layer in addition to app-level AES-GCM, with a note string "Client certificates not supported".
- `NsdManager` (+ `DiscoveryListener`, `RegistrationListener`, `ResolveListener`) with service type `_slightdrop._tcp.` → mDNS/DNS-SD discovery/registration.
- `WifiAwareManager` publication/subscription and `WifiAwareNetworkSpecifier` / `WifiAwareNetworkInfo` → Wi-Fi Aware (NAN) direct links where hardware supports it.
- `LocalOnlyHotspotCallback`/`LocalOnlyHotspotReservation`, `SoftApConfiguration`, `WifiConfiguration` → local-only hotspot fallback (with a UI string explaining Android requires precise location permission for hotspot setup).
- `DatagramSocket` / `DatagramPacket` (UDP discovery/beacons), `ServerSocket` / `Socket` (LAN TCP).
- HTTP paths on the LAN service: `/sd77/info`, `/sd77/offer`, `/sd77/pair`, `/sd77/shelf`, `/sd77/shelf/…`; pairing wire tokens include `PAIR`, `PAIR_SUCCESS`, `ACCEPT`; frame constants `CHUNK`, `PORT`, `SECONDARY_PORT`.
- Local SQLite table: `history (stamp, peer, name, direction, bytes, rate, event, error, uri, message)`.
- Preferences/trust marker: `Slightdrop.LocalTrust.2` (matching Windows).
- A large body of user-facing strings covers device visibility ("Everyone" vs trusted only), auto-accept rules, background receiving, update verification, guest links, clipboard approvals, and Bubble Drop preview/allow prompts.

### 5.3 Android clipboard behaviour (as evidenced by strings)

- `ClipboardBridge` listens for clipboard changes while the app is in foreground; UI guides say "Keep Slightdrop open" / "Copy again and tap Send copied item", consistent with Android 10+ background limits.
- Text capped at **64 KB**; images capped at **2 MB PNG**; received images must be pasted within 10 minutes; clipboard items are not added to transfer history.
- Clipboard transfer requires explicit enabling ("Universal Clipboard"/"Allow clipboard") on both devices, remembered pairing (not session-only), and approval; local sensitive-content blocking for OTPs/passwords is hinted by strings ("Possible code or password blocked", "Sensitive clipboard content stayed on this phone").
- **Inference:** no accessibility-service or IME-based background capture is present in the manifest (no `InputMethodService`, no accessibility service declaration), so Android capture only happens while the app is open or via share targets.

---

## 6. iPhone PWA & pairing protocol

### 6.1 Roles and hosting

- `/iphone` (phone role) and `/connect` or the Windows WebView2 window (host role) run the same modules.
- `pair.js` header comment: *"Browser-to-browser pairing. Only connection descriptions cross the signaling service. File offers are enabled after the two DTLS peers verify each other."*
- CSP is strict (`default-src 'none'; script-src 'self'; connect-src 'self'` on `/iphone`; `/connect` adds `wss://slightdrop.com wss://slightdrop.pages.dev`).

### 6.2 Transport and signaling

- WebRTC `RTCPeerConnection` with `iceServers: [{urls:'stun:stun.cloudflare.com:3478'}]`; comment: *"No TURN server. The STUN service helps discover addresses, never relays files."* Data flow is direct WebRTC data channel `slightdrop-v1` (`{ordered:true}`).
- Signaling over HTTPS `POST /api/pair` (same origin), JSON ops:
  - host: `{op:'create', sdp}` → room `{code, id, owner, ...}`; QR/link is `https://slightdrop.com/iphone#pair=<code>.<qrPin>` where `qrPin = base64url(SHA-256(SDP DTLS fingerprint)[0..16])`.
  - phone: `{op:'lookup', code}` → host offer SDP + id; verifies `qrPin` against offer SDP fingerprint; creates answer; `{op:'answer', code, id, sdp}`.
  - host learns the answer via `wss://<host>/api/pair/watch` (`{op:'poll', owner, code}`) with HTTP polling fallback; closes room via `{op:'close', code, owner}`.
  - Error handling covers 400/403/404/409/410/429/503 with friendly messages; codes expire after 10 minutes on host ("create another code").
- Session details: six-digit numeric code as room key; code plus QR pin identifies the session. The QR pin only pins the DTLS fingerprint (prevents swapping the offer in transit via the signaling service).

### 6.3 Application-layer authentication ("SAS" pattern)

After the data channel opens, both sides run an authenticated key-confirmation exchange inside the DTLS channel:

1. Each side generates/loads a non-exportable **ECDSA P-256** identity key pair (`crypto.subtle.generateKey`, sign/verify) and sends `{op:'hello', pub, commit}` where `commit = SHA-256(nonce)`.
2. Context string binds role, room id, pairing code and **both DTLS fingerprints** in host/phone order: `JSON.stringify(['Slightdrop-Web-1', id, code, fpHost, fpPhone])`.
3. Each side signs a transcript over `[context, pubKey, commit, ownPub, ownCommit, role, nonce, knownFlag]` with its P-256 key and sends `{op:'proof', nonce, known, proof}` (commit-then-reveal).
4. Peer verifies the commit, signature, then derives a 6-digit verification number: `SHA-256(JSON.stringify([bound, nonceHost, noncePhone]))` → first 32-bit big-endian word `mod 1_000_000`, zero-padded. Users compare this number on both screens and approve (`{op:'ok', streaming:true}`).
5. Peer ID is `base64url(SHA-256(pubKey))`; "remembered" devices are stored in IndexedDB `slightdrop-pairs` (store `trust`), keyed by role and peer ID. If both sides already remember each other, the manual comparison is skipped (`confirm(true)`); otherwise the UI shows the number. Signing keys are non-exportable; the comment notes they are independent of the site analytics ID.

### 6.4 File transport

- Ordered, reliable data channel; JSON control messages and binary chunk frames.
- Frame constants: `HEADER=20`, `CHUNK = 16384 - 20 = 16364` bytes of payload, `BATCH = CHUNK*16`; outgoing windows `WINDOW = BATCH*4`, backpressure high-water `HIGH = 512 KiB`; `MAX_FILES=50`, in-memory threshold `16 MiB`.
- 20-byte header = 16-byte transfer token + 32-bit low word of chunk offset (cursors/ACKs carry full offsets).
- Flow control: explicit `offer` → user accepts/declines → `accept`/`decline` control messages; batched `ack`; resumable "paused too long" and interruption handling; final integrity/confirmation step; staging in OPFS (`slightdrop-incoming-v1`, random `sd-<32 hex>.part`) with a worker fallback for older Safari; filenames sanitised (Windows reserved names, control/bidi chars stripped). Remote never supplies a path or existing handle.
- Fire-and-forget errors produce user-friendly messages for no direct route, quota, disconnect, and timeout.

### 6.5 Guest QR path

- `Guest.html` (embedded in Windows EXE) shows "Share with this PC" and sends files via `XMLHttpRequest POST upload` with `X-File-Name` to the PC's local HTTP server. No encryption; link has a deadline (`__MILLIS__`) and uploaded downloads are revoked from the DOM at expiry. Each upload is approved on the PC. This is explicitly documented as unencrypted and is suitable only for non-sensitive files on trusted networks.

---

## 7. Comparative assessment vs. PastePigeon

| Dimension | SlightDrop 0.9.5 (observed) | PastePigeon plan |
|---|---|---|
| Primary job | File transfer + Bubble Drop | Universal clipboard first; files later |
| Clipboard | Shipped but bounded: opt-in, approval, 64 KB text / 2 MB PNG, 10-minute images, no history integration, sensitive-content blocking | Core loop: instant text/link sync, images later, shared **searchable history** with pins/filters/collections and device-of-origin |
| iPhone | Safari PWA, WebRTC needs internet for signalling; no TURN | Native iOS companion (developer has a Mac) + explicit pasteboard workflows; PWA only as a stopgap if needed |
| Android | Foreground-only capture, Share target, quick tiles | Same honest OS limits; richer history UI, optional IME explored later, no fake background claims |
| Pairing | QR/6-digit room code + DTLS fingerprint pin + ECDSA key confirmation + 6-digit SAS; or unencrypted Guest QR | QR/link with one-time token + host static key + Noise XX + 6-digit SAS confirmed both sides; no unencrypted guest path |
| Transport | WebRTC (browser), LAN TCP/UDP/TLS + Wi-Fi Aware/hotspot (Android–Windows), mDNS `_slightdrop._tcp.local`; signalling server for iPhone | Noise-encrypted framed protocol over LAN TCP first; remote P2P/relay later; signalling never sees content |
| Crypto | Web: DTLS-SRTP + ECDSA P-256 proofs; Android strings: AES-GCM, TLS sockets; Windows relies on .NET crypto (no third-party crypto lib) | Single audited-style Noise XX suite (X25519 + ChaCha20-Poly1305 + BLAKE2s), identity keys never leave device, SAS binds handshake |
| Multi-device | Mesh groups (2–32 devices), publish-to-all pull model, "Remember" required for clipboard/mesh | Trusted device store with per-device permissions; multi-device sync and shared history designed in from the protocol level |
| Openness | Closed source, closed protocol | MIT, public protocol spec, public repo, clean-room implementation |
| Telemetry | `slightdrop.pages.dev/api/event` batched events | No clipboard content in telemetry; opt-in diagnostics only (planned), local-first |

### Lessons worth adopting (concepts, not code)

1. **User-visible SAS confirmation with transcript binding** (including channel fingerprints) is good UX and strong against MITM on first pairing.
2. **Strict separation of control, chunking, ACKs and staging** for large transfers (random local staging names, never trust remote paths).
3. **Explicit, honest warnings on weaker modes** (the unencrypted Guest QR warning is clear and prominent).
4. **Manual IP:port fallback** when discovery fails is valuable for real-world networks.
5. **Sensitive-content blocking on-device** and "clipboard content stays out of history" reflect real user concerns; PastePigeon goes further with history that users control, including per-item private/pinned policies.
6. **Foreground-only Android capture** is the honest baseline; build workflows around "keep the app open" and share targets instead of promising background clipboard monitoring.

### Things we deliberately do differently

- Protocol identifiers, pairing link scheme, SAS derivation, frame formats and trust store format are original to PastePigeon (`pastepigeon://` links, `PastePigeon/1` Noise prologue, BLAKE3-based SAS, our own frame layout).
- No unencrypted transfer mode.
- Clipboard history is a first-class shared, searchable feature rather than excluded from history.
- Native clients on all target platforms (including iOS) and a single shared Rust core rather than a .NET shell + web wrapper.

---

## 8. Open questions / not verified

- Runtime behaviour of SlightDrop's clipboard sync, mesh publishing and Bubble Drop was not tested on devices; UI strings establish intent/limits, not reliability or edge-case behaviour.
- Windows uses `Inspect-managed-members` only partially; method bodies and exact key-exchange/trust-store record formats on Windows were not decompiled.
- Android key agreement details (which curve, how AES-GCM keys are derived, TLS certificate handling) were not reconstructed from DEX bytecode.
- Mac beta DMG was hash-verified only.
- The vendor's signalling server implementation is not public; only the client-observed API and messages are documented here.

# PastePigeon phone web client

A small, dependency-light browser client for PastePigeon. The Windows app
serves this bundle from the PC itself; there is **no cloud relay and no hosted
service**. A phone can load it on the same Wi-Fi/LAN, over a shared VPN or
overlay network (for example Tailscale or WireGuard), or through a tunnel /
port-forward that you point at the PC's web port. The same protocol (Noise XX /
ChaCha20-Poly1305) runs inside the browser page, so the PC and the phone still
verify a 6-digit code before any clipboard data is exchanged.

## How it works

- `src/lib/noise.ts`, `src/lib/protocol.ts`, `src/lib/channel.ts` and
  `src/lib/client.ts` implement the encrypted protocol, framing and state
  machine. The browser uses a WebSocket to the PC (`/ws`); the PC bridges
  binary frames to the same loopback TCP handler desktop devices use.
- The bundle (`dist/index.html`, `dist/app.js`, `dist/app.css`) is embedded
  into the Windows app at compile time (`include_bytes!` in
  `apps/windows/src-tauri/src/web.rs`), so build this app before building the
  Tauri app.
- Pairing links look like
  `http://<pc-lan-ip>:47825/#pair=<base64url pairing URI>`, or
  `https://<your-tunnel-host>/#pair=<base64url pairing URI>` when a phone web
  URL is configured for far-from-home use. The PC's web server validates `Host`
  and `Origin` on `/ws` (LAN IP / `localhost` on the bound port, or exactly the
  one configured remote web URL), serves only the embedded static assets with a
  strict CSP, and rate-limits new connections per source IP.

## Browser and OS limits (by design, not bugs)

- **Reachability, not magic.** There is no PastePigeon relay, signalling server
  or NAT traversal. Both devices need a network path between them: the same
  Wi-Fi/LAN (guest networks and AP isolation block device-to-device traffic), a
  shared VPN/overlay such as Tailscale or WireGuard, or a router port-forward /
  tunnel that reaches the PC's web port. On the LAN the page is served over
  plain `http://`.
- **No background sync.** The tab must stay open; closing it ends the session.
- **No automatic phone clipboard access.** Browsers cannot read the phone's
  clipboard in the background, so copy on the phone, paste into the page and
  tap **Send**. Copying an item from the PC uses the browser clipboard API and
  falls back to manual selection when the browser blocks it.
- **Plain-HTTP limitation.** Over `http://` (LAN, VPN or a port-forwarded IP)
  the browser cannot guarantee the page JavaScript was not tampered with by an
  active attacker on the network path, and some clipboard APIs need a secure
  context. Prefer an `https://` tunnel for far-from-home phone use, and always
  compare the 6-digit code on the PC. Noise XX protects the session contents,
  not the initial page load over plain HTTP.
- **Trust location.** This browser's device key and pairing trust live in the
  page's `localStorage` (or memory in private browsing). The PC remembers the
  browser as a trusted device until you forget it in the Devices tab. Clearing
  site data removes the browser key and requires pairing again.
- **Memory-only incoming items.** Clipboard text received from the PC lives
  only in the tab's memory and disappears when the page closes. Received files
  are downloaded through the browser into its Downloads folder.

## Develop and test

```sh
cd apps/web
npm ci
npm run dev          # Vite dev server (use for UI work; the PC bridge is not attached)
npm run typecheck
npm run build        # emits dist/ embedded by the Windows app
npm test             # vitest unit tests
npm run test:interop # drives the real pigeon CLI host over TCP
```

`npm run test:interop` needs the Rust CLI built first:

```sh
cargo build -p pigeon-cli   # from the repository root
```

It uses `target/debug/pigeon` (`pigeon.exe` on Windows) or the path in
`PIGEON_BIN`.

# PastePigeon for iOS (planned)

**Status: not started — requires macOS and Xcode.**

PastePigeon's iOS client is planned as a native SwiftUI app. The project is
developed on Windows, where iOS apps cannot be built or tested, so no Xcode
project or Swift source is checked in until development moves to a Mac.

## Intended design

- **Native SwiftUI app** for iOS 16+ (exact deployment target to be decided on
  the Mac), sharing the same protocol (`pastepigeon/1`) as the Windows app and
  the `pigeon` CLI.
- **Pairing:** scan the desktop pairing QR code with the camera (AVFoundation),
  or paste/import a `pastepigeon://pair?...` link; show the same 6-digit SAS and
  require an explicit Approve on both devices before persisting trust.
- **Encrypted sync:** Noise XX channels over TCP on the local network (or a
  VPN), implemented either by linking `crates/pigeon-core` through a C ABI /
  Swift Package binary target or by a Swift implementation validated against
  the CLI's end-to-end tests. The shared core is preferred so cryptography and
  sync policy stay single-sourced.
- **Clipboard integration, honestly scoped:** iOS does not allow arbitrary
  background pasteboard reads, and reading the pasteboard programmatically
  triggers the system paste banner/permission prompt on modern iOS. The app
  will therefore use:
  - a **Share Extension** so text from any app can be sent to PastePigeon and
    then to paired devices;
  - explicit **"Copy" / "Copy from PastePigeon"** buttons in the app;
  - optional user-triggered pasteboard import using `UIPasteboard` /
    `PasteButton` (which does not show the prompt when the user taps the
    system paste control).
  It will not claim background clipboard sync.
- **History:** local, searchable, with pins/favourites, matching the
  Windows/Android model. Sensitive-content heuristics run on-device.
- **No telemetry.** Clipboard content never leaves the device except in
  end-to-end encrypted frames to paired devices, and is never logged.

## What is needed to start

1. A Mac with Xcode (the maintainer has one).
2. Decide on the integration path for the Rust core: JNI/`uniffi`/C ABI
   bindings for `pigeon-core` (the same question applies to Android JNI).
3. Create the Xcode project, add the Share Extension target, configure
   App Groups for sharing local state with the extension, and hook up CI
   (`macos-latest` runner) for building.

## Tracking

- Roadmap: [`ROADMAP.md`](../../ROADMAP.md) phase 9.
- Protocol specification: [`docs/protocol/clipboard-sync.md`](../../docs/protocol/clipboard-sync.md).
- Platform limits and security notes: [`SECURITY.md`](../../SECURITY.md).

macOS is planned after iOS and will share the same SwiftUI codebase and core
bindings where practical.

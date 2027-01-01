# Contributing to PastePigeon

Thanks for helping build PastePigeon! This project is early (pre-0.1) and MIT licensed. Contributions of code, docs, design, tests and honest bug reports are welcome.

## Ground rules

1. **Be honest about what works.** Never ship mocked, simulated, or stubbed functionality presented as real. If a platform or feature is not implemented, the UI and docs must say so. No fake device lists, no fake "connected" states, no fake sync.
2. **Clean-room.** We did a competitor teardown of SlightDrop for research only (see `docs/research/slightdrop-teardown.md`). Do not copy, port, decompile-and-retype, or paste any third-party code, assets, copy, icons, protocol constants, or trademarks into this repository. Concepts and general UX lessons are fine; original implementations only.
3. **Privacy by design.** Clipboard contents must never appear in logs, error messages, analytics, notifications, or crash reports. Toasts must say things like "Copied from Phone" — never the text itself.
4. **Respect the OS limits.** Do not add accessibility-service hacks, hidden background clipboard polling on Android, or background pasteboard tricks on iOS. Foreground-only capture and explicit user actions are features, not bugs.
5. **No secrets in the repo.** Never commit real pairing links/tokens, identity keys, trust stores, history files, or user data.

## Prerequisites

| Area | Need |
|---|---|
| Rust core / CLI | Rust 1.80+ (MSVC toolchain on Windows), `rustfmt`, `clippy` |
| Windows app | Rust, Node.js 20+, WebView2 runtime (built into Windows 11), Visual Studio C++ Build Tools |
| E2E scripts | Python 3.10+ |
| Android app | JDK 17, Android SDK platform 35, Gradle 8.9+ (not required for core work) |
| iOS / macOS | macOS with Xcode (not buildable on Windows/Linux) |

## Repository layout

```text
crates/pigeon-core/      shared Rust protocol/security/history/sync library
crates/pigeon-cli/       `pigeon` headless reference node
apps/windows/            Tauri 2 desktop app (frontend in src/, backend in src-tauri/)
apps/android/            Kotlin + Jetpack Compose app (scaffold)
apps/ios/                iOS notes (implementation requires macOS/Xcode)
scripts/                 icon generator, E2E smoke tests
docs/protocol/           protocol specification (normative)
docs/adr/                architecture decision records
docs/research/           clean-room competitor teardown
```

## Development workflow

### Rust core and CLI

```powershell
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p pigeon-cli
python scripts/e2e_smoke.py
```

`scripts/e2e_smoke.py` launches real `pigeon` processes, pairs them over TCP, verifies the SAS, and exercises encrypted exchange, trusted reconnect, sensitive blocking, and untrusted rejection.

### Windows app

```powershell
cd apps/windows
npm install
npm run build          # tsc --noEmit && vite build (must run before Tauri backend builds)
cd src-tauri
cargo clippy --all-targets -- -D warnings
cargo build            # debug pastepigeon.exe
```

For an installer bundle use the Tauri CLI (included as an npm devDependency):

```powershell
cd apps/windows
npm run tauri build    # produces NSIS installer under src-tauri/target/release/bundle/
```

Interactive/manual smoke test against the real app and real Windows clipboard (requires an interactive desktop session):

```powershell
python scripts/smoke_windows_app.py
```

You can run the app against a throwaway data directory with `PIGEON_DATA_DIR=C:\temp\pigeon-dev` and change the listening port in `settings.json` (or the Settings view).

### Android app

```bash
cd apps/android
gradle assembleDebug
```

CI installs JDK 17 and the Android SDK. If you add dependencies or change versions, make sure the CI `android` job and local builds both use the same Gradle version documented in `apps/android/README.md`.

## Coding conventions

### Rust

- Edition 2021, `rustfmt` formatting, no clippy warnings (`-D warnings` in CI).
- Keep `pigeon-core` platform-neutral (no OS APIs, no `cfg(windows)` shortcuts) — OS-specific code belongs in the client apps.
- State machines and policy live in `pigeon-core` so every client behaves identically. Put tests next to the code (`#[cfg(test)] mod tests`).
- Never `unwrap()`/`expect()` on network input, file contents, or user input in library code; return `Result` with a descriptive error.
- Every behaviour change in the protocol, sync engine, sensitive detection, history or trust store needs a unit test; wire/admission changes also need an E2E scenario or core integration test.

### Frontend (TypeScript/React)

- Strict TypeScript (`noUnusedLocals`, `noUnusedParameters`); DTO field names use `snake_case` to match Rust structs (`src/types.ts` ↔ `src-tauri/src/dto.rs`), command arguments use camelCase in JS and snake_case in Rust.
- All sensitive operations go through Tauri commands (`src/api.ts`); the UI never handles keys, tokens (other than displaying the pairing link), or crypto.
- Respect the CSP in `tauri.conf.json`; do not `eval`, load remote scripts, or add unvetted dependencies.
- Keep light and dark themes working; animations must respect `prefers-reduced-motion`.

### Protocol changes

- The wire protocol is versioned (`pastepigeon/1` and the Noise prologue `PastePigeon/1 pairwise channel`). Breaking changes require a new version, updating `docs/protocol/clipboard-sync.md`, and a new ADR when architecture-level decisions change.
- Do not invent cryptography. Use the existing Noise suite and BLAKE3 derivation unless an ADR justifies a change and a knowledgeable reviewer has signed off.

### UI copy

- Be clear and calm; explain limits honestly (for example, why Android cannot read the clipboard in the background).
- Never show clipboard content in notifications, toasts, or window titles. History text is shown only inside the app window.

## Commit and pull-request conventions

- Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/): `feat(core): …`, `fix(windows): …`, `docs: …`, `ci: …`, `test: …`, `chore: …`, `refactor: …`.
- Keep commits scoped and buildable; describe user-visible changes in the body when helpful.
- PR checklist:
  - [ ] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` pass.
  - [ ] If core/networking changed: `python scripts/e2e_smoke.py` passes.
  - [ ] If the Windows app changed: `npm run build` and `cargo clippy --all-targets -- -D warnings` pass in `apps/windows` / `apps/windows/src-tauri`; screenshots for UI changes.
  - [ ] If Android changed: CI `android` job passes (or `gradle assembleDebug` locally).
  - [ ] Docs updated (protocol spec, ADR, ROADMAP, README) when behaviour, limits, or architecture change.
  - [ ] No secrets, pairing links, identity/history files, or clipboard content in code, logs, tests that could be mistaken for real data, or screenshots.

## Reporting bugs and requesting features

Use GitHub Issues. For security vulnerabilities follow [`SECURITY.md`](SECURITY.md) instead of opening a public issue. When reporting a bug, include the component, version/commit, steps to reproduce, expected vs actual behaviour, and OS versions. Redact any clipboard text and device IDs you consider sensitive.

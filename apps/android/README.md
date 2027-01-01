# PastePigeon for Android

Native Android client (Kotlin + Jetpack Compose).

> **Status: UI scaffold — local history only.** This build captures clipboard
> text and shows local history, but it has **no network transport, no pairing
> and no sync**. The Sync tab says so explicitly. Never treat a "sync" feature
> here as real until the encrypted transport milestone lands.

## What is implemented

- **Local-only clipboard history** stored in app-private `SharedPreferences`
  (JSON, up to 200 entries, 64 KiB per text item). Search, copy back to the
  clipboard and delete.
- **Honest foreground capture (Android 10+):** the clipboard is read when the
  activity resumes and when the user taps **History → Capture → Save clipboard
  to local history**. Android 10+ only allows ordinary apps to read the
  clipboard while they are visible; PastePigeon does not use accessibility
  services, overlay hacks or background polling to pretend otherwise.
- **Share Sheet target** for `text/plain` (`ACTION_SEND`), so other apps can
  share text into PastePigeon.
- **Best-effort sensitive-content block** mirroring the core categories
  (private keys, JWTs, API tokens, password/token assignments, OTP-like codes,
  Luhn-valid payment cards). Sensitive text is not saved automatically; the UI
  explains why.
- Light/dark Material 3 theme matching the desktop app, adaptive launcher icon.
- **No `INTERNET` permission** is declared in the manifest yet, because there is
  no sync code to use it.

## What is *not* implemented (yet)

- Pairing (QR scan / `pastepigeon://pair` link), SAS confirmation, Noise XX
  encrypted sessions, trusted-device store, per-device permissions, quick send
  and receiving text from a desktop or CLI peer.
- A Rust JNI bridge to `crates/pigeon-core`. The plan is to bind `pigeon-core`
  through JNI (with the Android NDK) so the cryptography, sync policy, history
  model and sensitive-content detector stay single-sourced across Windows,
  Android and iOS. The Kotlin `Sensitive.kt` / `LocalHistory.kt` files are
  temporary stand-ins that will be replaced by the shared core.
- Background capture, Quick Settings tile, notification quick actions and
  images/files. (Android does not allow background clipboard reads; any future
  convenience entry points must still be explicit user actions.)

See [`ROADMAP.md`](../../ROADMAP.md) phases 5–7.

## Requirements

| Tool | Version |
|---|---|
| JDK | 17 |
| Android SDK | Platform `android-35`, Build-Tools `35.0.0` |
| Gradle | 8.9+ (CI installs 8.9; no wrapper jar is committed yet) |
| Kotlin / AGP | Kotlin 2.0.21 (with Compose compiler plugin), AGP 8.7.3 |
| Min / target SDK | 26 / 35 |

`compileSdk 35` requires AGP 8.6+ (the project uses 8.7.3).

## Build

With `ANDROID_HOME` (or `ANDROID_SDK_ROOT`) and JDK 17 on `PATH`:

```bash
cd apps/android
gradle assembleDebug
```

The debug APK is written to `app/build/outputs/apk/debug/app-debug.apk`.

Install on a connected device or emulator:

```bash
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

CI compiles this app in the `android` job (`.github/workflows/ci.yml`) and
uploads the debug APK as an artifact.

> The initial scaffold was written on a Windows machine without a JDK or
> Android SDK installed. It is compiled by the GitHub Actions `android` job
> (debug APK artifact) but has not yet been run on a device or emulator; expect
> rough edges in the UI. If a build error is found, please open an issue or PR.

## Project layout

```text
apps/android/
  settings.gradle.kts, build.gradle.kts, gradle.properties
  app/
    build.gradle.kts
    proguard-rules.pro
    src/main/AndroidManifest.xml      # launcher + ACTION_SEND text/plain, no INTERNET
    src/main/res/                     # strings, theme, adaptive icon
    src/main/java/com/pastepigeon/app/
      MainActivity.kt                 # Compose host, handles ACTION_SEND intents
      LocalHistory.kt                 # local JSON history, classifier match with core
      Sensitive.kt                    # temporary heuristic mirror of core
      ui/PastePigeonApp.kt            # History / Capture / Sync tabs
      ui/theme/Theme.kt               # light + dark Material 3 colors
```

## Honest limitations

- Android 10+ blocks background clipboard access for ordinary apps. PastePigeon
  only captures while the activity is visible, via the Share Sheet, or when the
  user explicitly asks. That is a platform rule, not a missing toggle.
- The sensitive-content check is heuristic and best effort; it can miss
  secrets and flag harmless text.
- The local history is not encrypted beyond Android's app sandbox. Data at rest
  protection with the Android Keystore is planned together with the core
  integration.
- Do not use this preview build for secrets.

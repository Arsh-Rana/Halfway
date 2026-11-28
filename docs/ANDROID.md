# Fold on Android

Guide to building, testing, and running Fold's Rust core and Tauri 2 Android shell (`app.fold.archiver`).

## Prerequisites

- **Rust**: `1.80+` with Android targets:
  ```bash
  rustup target add aarch64-linux-android x86_64-linux-android
  ```
- **Rust CLI tools**:
  - `cargo-ndk` (`v4.1+`)
  - `cargo-tauri` (`v2.x`)
- **Java**: JDK 17 or JDK 21 (`JAVA_HOME`)
- **Android SDK & NDK**:
  - `platform-tools` (`adb`)
  - `platforms;android-34` (plus `android-36`/`android-37` required by Tauri/AGP 9)
  - `build-tools;34.0.0`
  - `ndk;27.2.12479018` (`NDK_HOME` / `ANDROID_NDK_HOME`)
- **Node.js**: Node 20+ for building the React + TypeScript UI in `ui/`

### Low-`C:` Drive Environment Setup (Windows PowerShell)

If `C:` has limited free space, place the toolchain, SDK, Gradle cache, and AVDs on `D:`:

```powershell
$base = "D:\repo to app\.toolchain"
$sdk  = "$base\android-sdk"
$env:RUSTUP_HOME       = "$base\rustup"
$env:CARGO_HOME        = "$base\cargo"
$env:TEMP              = "$base\temp"
$env:TMP               = "$base\temp"
$env:npm_config_cache  = "$base\npm-cache"
$env:ANDROID_HOME      = $sdk
$env:ANDROID_SDK_ROOT  = $sdk
$env:NDK_HOME          = "$sdk\ndk\27.2.12479018"
$env:ANDROID_NDK_HOME  = "$sdk\ndk\27.2.12479018"
$env:ANDROID_USER_HOME = "$base\android-home"
$env:ANDROID_AVD_HOME  = "$base\avd"
$env:GRADLE_USER_HOME  = "$base\gradle"
$env:JAVA_HOME         = "C:\Program Files\Microsoft\jdk-21.0.13.102-hotspot"
$env:PATH              = "$base\cargo\bin;$base\llvm-mingw\llvm-mingw-20261117-ucrt-x86_64\bin;$sdk\platform-tools;$sdk\emulator;$env:PATH"
```

## 1. Run Host Tests & Cross-Compile the Rust Core

```powershell
# Host workspace tests (storage, engine, worker, cli)
cargo test --workspace

# Cross-compile the workspace for 64-bit ARM & x86_64 Android
cargo ndk -t arm64-v8a -t x86_64 check --workspace
cargo ndk -t arm64-v8a -t x86_64 build -p fold-storage -p fold-engine -p fold-worker -p fold-cli
```

Platform gating notes (`crates/storage`):
- Windows `FSCTL_SET_ZERO_DATA` (`DeviceIoControl`) and NTFS Mark-of-the-Web (`:Zone.Identifier`) streams are gated behind `#[cfg(target_os = "windows")]`.
- Hole punching (`libc::fallocate` with `FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE`) is gated behind `#[cfg(any(target_os = "linux", target_os = "android"))]`.
- Free-space probing (`free_bytes_at`) uses `GetDiskFreeSpaceExW` on Windows and `libc::statvfs` on `#[cfg(unix)]` (including Android).
- `DeletePolicy::RecycleBin` currently moves deleted sources into `.fold_recycle/` using cross-platform `std::fs` calls (no Windows shell COM dependency).

## 2. Initialize & Build the Android Debug APK

If `src-tauri/gen/android` does not exist yet:

```powershell
cargo tauri android init --ci --skip-targets-install
```

Build a debug APK containing both `arm64-v8a` (`aarch64-linux-android`) and `x86_64` (`x86_64-linux-android`) native libraries:

```powershell
cargo tauri android build --debug --apk -t aarch64 -t x86_64
```

Output path:
```text
src-tauri/gen/android/app/build/outputs/apk/universal/debug/app-universal-debug.apk
```

## 3. Run on an Android Emulator

Install the emulator and an API 34 system image:

```powershell
& "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" "emulator" "system-images;android-34;default;x86_64"
New-Item -ItemType Directory -Force -Path $env:ANDROID_AVD_HOME | Out-Null
echo "no" | & "$env:ANDROID_HOME\cmdline-tools\latest\bin\avdmanager.bat" create avd -n fold-api34 -k "system-images;android-34;default;x86_64" --device pixel_6 --force
```

Boot the emulator, install the debug APK, and launch the activity:

```powershell
Start-Process -FilePath "$env:ANDROID_HOME\emulator\emulator.exe" -ArgumentList @("-avd", "fold-api34", "-no-snapshot-load", "-gpu", "swiftshader_indirect")
adb wait-for-device
# Wait for boot completion
while ((adb shell getprop sys.boot_completed).Trim() -ne "1") { Start-Sleep -Seconds 2 }

adb install -r "src-tauri\gen\android\app\build\outputs\apk\universal\debug\app-universal-debug.apk"
adb shell am start -n "app.fold.archiver/.MainActivity"
```

## 4. Run Instrumented Storage Tests (`androidTest`)

After building the native libraries with `cargo tauri android build --debug --apk -t aarch64 -t x86_64` and booting `fold-api34`:

```powershell
Set-Location "src-tauri\gen\android"
.\gradlew.bat :app:connectedX86_64DebugAndroidTest -x :app:rustBuildX86_64Debug --no-daemon --console=plain
```

`FoldStorageInstrumentedTest` covers:
- `testTruncateOnDetachedSafFd`: `ParcelFileDescriptor.detachFd()` -> `SafFdStorage::from_raw_fd` (`pread`/`pwrite`/`ftruncate`/`fsync`).
- `testProbeOnRealStorageAndNonTruncatablePipe`: `probe_space_saver` on app storage and non-truncatable pipe fallback (`supported = false` with reason string).
- `testSafOutputPartRenameAndFallbackAndPrivateJournal`: `engine::extract_zip` into `MockSafDocumentsProvider` covering `.part` + `DocumentsContract.renameDocument`, fallback to `filesDir/tmp` staging when `renameDocument` throws `UnsupportedOperationException`, and `FileJournal` placement strictly inside `filesDir/journals`.
- `testJournalSurvivesRealProcessKill`: checkpoints a journal in `:killtest` (`JournalKillTestService`), sends `SIGKILL` (`Process.killProcess`), waits for Binder death, and recovers via `engine::describe_recovery_state`.
- `testForegroundServiceDataSyncNotificationAndPauseCancel`: validates `dataSync` foreground service notification progress/freed bytes plus `Pause`/`Resume`/`Cancel` actions.
- `testWakeLockHeldOnlyDuringActiveWritesAndReleasedOnFinish`: confirms `PARTIAL_WAKE_LOCK` (`Fold::ActiveWrite`) is acquired only during active writes and released on finish/pause/cancel.
- `testPermissionRevokedMidJobPausesSafelyAndResumesWithoutDataLoss`: simulates mid-job SAF permission revocation, confirms safe pause without blind truncation, validates `RecoveryReport` persistence, and resumes to 100% file integrity.
- `testIncomingContentUriMagicBytesIgnoreExtensionAndDirectFd`: inspects `.zip` disguised as `.jpg` and `.tar.gz` disguised as `.dat` over `content://` using `SafFdStorage` directly (`used_direct_fd == true`, `spooled_copy == false`).
- `testRejectUnknownAndHostileArchivesViaContentUriAndIsolatedService`: rejects unknown magic bytes (PNG disguised as `.zip`), rejects zip-slip paths (`../../evil.txt`) using `SafetyPolicy::default()`, and verifies `IsolatedParserService` runs with `ServiceInfo.FLAG_ISOLATED_PROCESS`.

## Current Android Status (Steps 3–5)

- **Step 3 — Background Survival**:
  - `FoldForegroundService` (`foregroundServiceType="dataSync"`, `START_STICKY`) registered in `AndroidManifest.xml` with persistent progress + bytes-freed notification and `Pause`/`Resume`/`Cancel` actions; `MainActivity` requests `POST_NOTIFICATIONS` on Android 13+.
  - Background engine execution via `tauri::async_runtime::spawn_blocking` and `FoldJni`, routing `fold://progress` and `fold://job-state` events to both Android notification and Tauri UI (`ResumeCard` renders `RecoveryReport.plain_language_summary` on restart).
  - `PARTIAL_WAKE_LOCK` (`Fold::ActiveWrite`) acquired via `GuardedStorage`/`GuardedOutput` + `WriteWakeScopeGuard` during active writes and released immediately on pause, media loss, cancel, or finish.
  - Safe pause on mid-job SAF permission revocation or `ACTION_MEDIA_*` unmount without truncating unextracted archive bytes blindly.
- **Step 4 — Mobile UI**:
  - Phone-adapted React UI (`360-412 px`), 44 px minimum touch targets, sticky bottom action bars, hold-to-confirm for destructive modes, Android back-gesture navigation, system dark/light theme following, `prefers-reduced-motion`, and TanStack Virtual scrolling verified at 50,000 entries.
- **Step 5 — Android Intents & Untrusted Archive Isolation**:
  - `MainActivity` handles `ACTION_VIEW` and `ACTION_SEND` (`"Open with Fold"`) for `.zip`, `.fold`, and `.tar.gz` MIME types (`content://` and `file://` schemes).
  - Content URIs open via detached file descriptor (`SafFdStorage`) with zero copy when seekable; non-seekable streams spool to app-private `filesDir/tmp` capped at `SafetyPolicy::default().max_total_size`.
  - Archive format is detected strictly by magic bytes after opening (ignoring filenames/extensions); unknown formats and external-worker formats are rejected clearly, and `SafetyPolicy::default()` path + zip-bomb checks apply identically to desktop.
  - `IsolatedParserService` is registered with `android:isolatedProcess="true"` as the boundary for future C/C++ parser workers (no C/C++ parsers bundled in this step).
- **Verified**:
  - All `9/9` `FoldStorageInstrumentedTest` tests passed on `fold-api34`, plus live `adb shell am kill`, `adb shell am force-stop` (`PASS:450/450` verified files on resume), and `am start` `ACTION_VIEW` / `ACTION_SEND` delivery checks.
- **Still Pending / Not Covered on Emulator**:
  - External C/C++ worker drivers (`7z`, `rar`, `wim`, `dar`) remain unlinked stubs in `crates/worker`.
  - Real device coverage needed for: hardware Doze / vendor battery savers (OneUI/MIUI/ColorOS), physical SD card ejection broadcasts, OEM `ExternalStorageProvider` & third-party browser download/Files app `content://` chooser URIs, `arm64-v8a` runtime execution, and genuine kernel low-memory killer (`LMK`) pressure.

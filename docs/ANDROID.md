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

## Current Android Scaffold Status (Step 2)

- **Working**:
  - Rust workspace + Android targets (`aarch64-linux-android`, `x86_64-linux-android`) and debug universal APK (`app-universal-debug.apk`).
  - `fold-storage` SAF backend (`SafFdStorage`, `SafOutput`, `SafSourceManager`, `probe_storage_provider`) without touching `fold-engine`.
  - JNI bridge (`src-tauri/src/android_saf.rs`) and Kotlin SAF tree helper (`SafTreeHelper.kt`, `FoldJni.kt`) strictly using SAF `ContentResolver` + `DocumentsContract` + `ParcelFileDescriptor.detachFd()` and app-private `filesDir` for journals/temp files (no `MANAGE_EXTERNAL_STORAGE`).
  - All 4 `FoldStorageInstrumentedTest` cases passing on `fold-api34` (`x86_64` API 34 emulator).
- **Still Pending (Later Steps)**:
  - `src-tauri/android/FoldForegroundService.kt` manifest registration / Tauri command bindings so the React UI triggers SAF pickers and extraction jobs end-to-end.
  - External C/C++ worker drivers (`7z`, `rar`, `wim`, `dar`) remain unlinked stubs in `crates/worker`.
- **Emulator-Only vs Real Device Coverage**:
  - Verified on `x86_64` API 34 emulator (`MockSafDocumentsProvider` + pipe fd): detached fd read/write/`ftruncate`/`fsync`, `.part` + `renameDocument` + `filesDir/tmp` fallback, `filesDir/journals` durability across `SIGKILL`.
  - Requires a physical Android device to verify: OEM `ExternalStorageProvider`, removable SD card (exFAT/FAT32) `ftruncate`/`fstatvfs` reclaim thresholds, cloud `DocumentsProvider` virtual/non-seekable fds (Google Drive, OneDrive), and `arm64-v8a` runtime execution.

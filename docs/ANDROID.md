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

## Current Android Scaffold Status (Step 1)

- **Working**: Rust core crates (`fold-storage`, `fold-engine`, `fold-worker`, `fold-cli`) and `fold-tauri` compile for `aarch64-linux-android` and `x86_64-linux-android`; generated Tauri 2 Gradle project in `src-tauri/gen/android/` produces a debug APK with the React UI.
- **Stubbed / Not Yet Wired**:
  - `src-tauri/android/FoldForegroundService.kt` defines a foreground service and `openSafDescriptor(uri)` helper, but is not yet registered in `src-tauri/gen/android/app/src/main/AndroidManifest.xml` or bridged via JNI.
  - SAF `content://` URI picking and passing duped file descriptors into `FileStorage` / `DirOutput` are not yet wired from Kotlin/Tauri to Rust.
  - External C/C++ worker drivers (`7z`, `rar`, `wim`, `dar`) remain unlinked stubs in `crates/worker`.

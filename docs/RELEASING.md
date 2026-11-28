# Releasing Fold

Guide for creating the Android signing keystore, backing it up safely, configuring GitHub repository secrets, verifying builds locally with `bundletool`, and tagging a release (such as `v0.1.0-alpha`).

## 1. Create the Signing Keystore (One-Time)

Run `keytool` from JDK 17/21 in a private directory **outside** the git repository:

```powershell
keytool -genkeypair -v `
  -keystore "$HOME\fold-release.jks" `
  -storetype PKCS12 `
  -keyalg RSA -keysize 4096 -validity 10000 `
  -alias fold
```

> [!CAUTION]
> **Never commit `fold-release.jks`, key passwords, or decrypted secret files into git.** `.github/workflows/android-release.yml` decodes the keystore only at build time inside `$RUNNER_TEMP` and removes it in an `if: always()` cleanup step.

## 2. Back Up the Keystore

Losing the upload/signing keystore permanently blocks publishing app updates under `app.fold.archiver`.

1. Store `fold-release.jks` and both passwords (`storepass` and `keypass`) in at least two offline/encrypted locations (for example, an encrypted password manager attachment plus an offline encrypted backup).
2. Record the certificate SHA-256 fingerprint for future verification:
   ```powershell
   keytool -list -v -keystore "$HOME\fold-release.jks" -alias fold
   ```

## 3. Configure GitHub Repository Secrets

Encode `fold-release.jks` as a single-line base64 string:

- **PowerShell**:
  ```powershell
  [Convert]::ToBase64String([IO.File]::ReadAllBytes("$HOME\fold-release.jks")) | Set-Clipboard
  ```
- **Linux / macOS**:
  ```bash
  base64 -w 0 ~/fold-release.jks   # macOS: base64 -i ~/fold-release.jks | tr -d '\n'
  ```

In GitHub: **Settings -> Secrets and variables -> Actions -> New repository secret**, add:

| Secret Name | Value |
|---|---|
| `ANDROID_KEYSTORE_BASE64` | Single-line base64 of `fold-release.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore store password |
| `ANDROID_KEY_ALIAS` | Key alias (e.g., `fold`) |
| `ANDROID_KEY_PASSWORD` | Key password |

## 4. Bump Version & Verify `.aab` Locally with `bundletool`

Android `versionName` and `versionCode` are read directly from `src-tauri/Cargo.toml` (`versionCode = major * 1_000_000 + minor * 1_000 + patch`).

1. Align `version` in `Cargo.toml` workspace/crates, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, and `ui/package.json`.
2. Build the release `.apk` and `.aab` locally using a temporary scratch keystore (or private local keystore outside the repo):
   ```powershell
   $env:ANDROID_KEYSTORE_PATH = "$HOME\fold-release.jks"
   $env:ANDROID_KEYSTORE_PASSWORD = "<store-password>"
   $env:ANDROID_KEY_ALIAS = "fold"
   $env:ANDROID_KEY_PASSWORD = "<key-password>"
   cargo tauri android build --apk --aab -t aarch64 -t x86_64
   ```
3. Generate split APKs and test installation on an emulator or device:
   ```powershell
   java -jar bundletool-all.jar build-apks `
     --bundle="src-tauri/gen/android/app/build/outputs/bundle/universalRelease/app-universal-release.aab" `
     --output="$env:TEMP\fold-release.apks" `
     --local-testing `
     --ks="$HOME\fold-release.jks" `
     --ks-key-alias=fold
   java -jar bundletool-all.jar install-apks --apks="$env:TEMP\fold-release.apks"
   ```
4. Complete the physical-device checks in [ANDROID_TEST_PLAN.md](ANDROID_TEST_PLAN.md) before promoting Android beyond `Scaffold`.

## 5. Tag & Publish

Push an annotated tag to trigger [android-release.yml](../.github/workflows/android-release.yml) and [release.yml](../.github/workflows/release.yml):

```bash
git checkout main
git pull --ff-only origin main
git tag -a v0.1.0-alpha -m "Pre-release v0.1.0-alpha"
git push origin v0.1.0-alpha
```

GitHub Actions builds CLI binaries (`x86_64` Linux & Windows), unsigned Windows NSIS/MSI desktop installers, and signed Android `.apk` / `.aab` artifacts, attaching them to the GitHub Release for that tag.

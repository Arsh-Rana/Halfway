# Installing Fold on Windows (Early Test Build)

Fold desktop installers for Windows (`x64`) are distributed as an **unsigned** NSIS installer (`Fold_<version>_x64-setup.exe`) and Windows Installer package (`Fold_<version>_x64_en-US.msi`).

## System Requirements

- Windows 10 (version 1809+) or Windows 11 (`x86_64`)
- Microsoft Edge WebView2 Runtime (preinstalled on Windows 11 and modern Windows 10; NSIS/MSI bootstrap checks if missing)

## Unsigned Installer Notice (Microsoft Defender SmartScreen)

Current Windows test builds are **not signed** with an EV/OV Authenticode code-signing certificate. There is **no** self-signed or fake signature. Because the executable has no commercial publisher signature yet, Windows displays **Microsoft Defender SmartScreen** on first run:

> *"Windows protected your PC — Microsoft Defender SmartScreen prevented an unrecognized app from starting. Running this app might put your PC at risk."*

To verify and proceed intentionally:

1. Download only from an official [GitHub Releases](https://github.com/Arsh-Rana/fold/releases) tag or build from source with `cargo tauri build --bundles nsis,msi`.
2. Optionally check the SHA-256 hash before running:
   ```powershell
   Get-FileHash .\Fold_0.1.0_x64-setup.exe -Algorithm SHA256
   ```
3. In the SmartScreen prompt, select **More info**, confirm **Publisher: Unknown publisher** (expected for unsigned alpha builds), and click **Run anyway**.

## Installer Options

### Option A: NSIS Setup (`Fold_0.1.0_x64-setup.exe`)
- Installs per-user by default without requiring administrator elevation.
- Adds Start Menu shortcut and **Add or remove programs** uninstaller (`uninstall.exe`).

### Option B: Windows Installer (`Fold_0.1.0_x64_en-US.msi`)
- Double-click to install interactively, or install silently from an elevated prompt:
  ```powershell
  msiexec /i Fold_0.1.0_x64_en-US.msi /qn
  ```

## Safe Defaults & Data Safety

- **Default mode is Safe**: extracting leaves the original archive intact; compressing leaves source files untouched.
- **Space-saver & Move-on-finish**: explicitly opt in via the segmented selector and **hold-to-confirm** control before any source deletion or in-place archive truncation runs.
- Back up important archives before testing early builds (`v0.1.0`).

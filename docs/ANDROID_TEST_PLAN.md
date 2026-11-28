# Android Manual Hardware Test Plan

Pre-release checklist for validating Fold (`app.fold.archiver`) on physical Android devices (Android 8.0+ / API 26+). Emulator runs cover unit, SAF mock, `SIGKILL`, and R8 packaging, **not** hardware power management or OEM storage providers.

| Field | Value |
|---|---|
| Device Model & Android Version | e.g., Pixel 7 (Android 14) / Galaxy A54 (OneUI 6 / Android 14) |
| Build Variant & Version | `release` (`v0.1.0`, `versionCode` from `src-tauri/Cargo.toml`) |
| Available Internal Storage | Before tests: \_\_\_ GB |

---

## 1. Internal Storage (Primary Shared / Documents SAF Tree)
- [ ] Pick a folder in primary shared storage (`Documents/FoldTest`) and a mixed `.zip` + `.fold` + `.tar.gz` test set.
- [ ] Run **Preflight**: verify exact `Needs X free, peak Y, saves Z vs normal` numbers render without horizontal overflow (`360 px` and portrait/landscape).
- [ ] Extract in **Safe** mode -> verify all files match source SHA-256 and source archive is untouched.
- [ ] Extract in **Space-saver** mode -> confirm probe succeeds (`truncate` reclaims space) and original archive shrinks cleanly as entries graduate.
- [ ] Compress a multi-folder directory into `.zip` and `.fold` in **Space-saver** mode -> confirm originals delete only after archive read-back verification.

## 2. Removable SD Card
- [ ] Select an external microSD folder via SAF (`ACTION_OPEN_DOCUMENT_TREE`).
- [ ] Confirm preflight probe behavior on FAT32/exFAT SD: either **Space-saver** runs cleanly OR automatically falls back to **Safe** with a clear plain-language reason if `truncate`/atomic `.part` rename is unsupported.
- [ ] Verify extracted files survive re-mounting the SD card on a PC/card reader.
- [ ] **Mid-job ejection test**: pull the SD card (or unmount via Settings -> Storage) mid-extraction -> verify Fold immediately releases the wake lock, pauses cleanly (`ACTION_MEDIA_*` / `ENODEV`), never truncates the archive blindly, and shows `Resume` with a clear error banner.

## 3. USB OTG Flash Drive
- [ ] Attach a USB-C flash drive (exFAT and FAT32) and grant SAF tree permission.
- [ ] Extract a nested folder `.zip` to the USB OTG drive -> check `.part` temporary write + `renameDocument` behavior (or fallback from `filesDir/tmp` if the MTP/OTG DocumentProvider rejects `renameDocument`).
- [ ] Unplug USB OTG mid-job -> verify Fold pauses safely without corrupting the source archive.

## 4. Google Drive / Cloud Document Providers
- [ ] From Google Drive (or Nextcloud / Files "Open with Fold" + picker), open a `.zip` and a `.fold` via `content://`.
- [ ] Confirm inspection opens the detached file descriptor directly (or spools within `SafetyPolicy` limits if the provider returns a non-seekable pipe).
- [ ] Confirm **Space-saver** preflight refuses space-saver cleanly with a clear fallback message if the cloud provider `content://` fd is read-only / non-truncatable.
- [ ] Confirm extraction completes cleanly to local internal storage in **Safe** mode.

## 5. Large File (`> 4 GB` ZIP64 & `.fold`)
- [ ] Prepare a `> 4.5 GB` ZIP64 archive (multi-file mix + a single `> 2 GB` entry).
- [ ] Inspect via `Home` and confirm 64-bit offsets/sizes display accurately without 32-bit overflow.
- [ ] Extract on a device with `< 6 GB` free internal space using **Space-saver** (Impossible on normal 2× unpackers) -> confirm notification progress + `FreedCounter` advance steadily without WebView/Rust OOM.
- [ ] Verify extracted output hashes match the original dataset 100%.

## 6. Kill During Extract
- [ ] Start a large Space-saver extract (`>= 500` files).
- [ ] **Swipe away** Fold from Recents mid-extract -> confirm `FoldForegroundService` notification stays active and extraction finishes normally.
- [ ] **Force-stop / LMK kill** mid-extract (Settings -> Apps -> Force Stop, or launch heavy camera/game workloads until Android kills Fold).
- [ ] Reopen Fold -> confirm **Resume** card displays `RecoveryReport` (`"Completed X of Y files..."`) with zero lost files or corrupted `.part` artifacts, and **Resume** finishes with 100% file verification.

## 7. Kill During Compress
- [ ] Start a **Space-saver** compress on a 300+ file dataset (`>= 200 MB`).
- [ ] Kill/force-stop Fold after ~30–50% of files have been packed and deleted.
- [ ] Reopen Fold -> confirm **Resume** card lists remaining unpacked files alongside already-packed entries.
- [ ] Resume to completion -> unpack the resulting archive and verify every original file hash matches.

## 8. Low Battery, Battery Saver, & Doze Mode
- [ ] Drop battery below 15% and toggle **Battery Saver** ON.
- [ ] Start a multi-minute extraction, lock screen, and leave untouched for 15+ minutes (`Doze`).
- [ ] Confirm active `dataSync` notification updates smoothly via `PARTIAL_WAKE_LOCK` while writing, and tapping **Pause** in the notification immediately releases the wake lock (verify via `adb shell dumpsys power`).
- [ ] Resume and finish; check OEM-specific background limits (Samsung Sleeping Apps, Xiaomi MIUI Battery Saver, ColorOS Auto-launch) and record whether manual "Unrestricted" battery exception was required.

## 9. Full Disk / Low Free Space (`ENOSPC`)
- [ ] Fill internal storage until less than `1.2×` uncompressed size remains (enough for Space-saver with margin, or intentionally less than minimum required).
- [ ] Case A (Insufficient even for Space-saver): verify preflight blocks with exact shortfall (`Needs X free`) before modifying the archive.
- [ ] Case B (Sudden `ENOSPC` mid-job from background downloads/camera): verify Fold pauses immediately, preserves unextracted archive bytes + `.part` rollback safety, shows an actionable error, and resumes cleanly after freeing space.

## 10. Intents ("Open with Fold") & Hostile Inputs
- [ ] Tap a `.zip`, `.tar.gz`, and `.fold` download in Chrome/Firefox/Files -> choose **Fold** -> inspect directly without copying.
- [ ] Rename a PNG to `fake.zip` and open with Fold -> confirm clear magic-byte rejection message.
- [ ] Attempt to inspect a zip-slip (`../../evil`) or zip-bomb test fixture -> confirm rejection before extraction.

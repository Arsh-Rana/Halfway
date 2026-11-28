# Testing & Verification

## What Is Tested Today

1. **Checksum Vectors (`cargo test --workspace`)**:
   - CRC32(`"123456789"`) == `0xCBF43926`
   - SHA-256(`"abc"`) == `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`
2. **Exhaustive Crash-Injection (`FakeWorld`)**:
   - Both `extract_zip` and `compress_zip` (Space-saver) inject `StorageError::SimulatedCrash` at every single I/O operation index `0..total_ops`.
   - Uncommitted `.part` writes are discarded on restart; `inspect_recovery_state` + `resume_*` finish with zero data loss and byte-identical files.
3. **Hostile Input & Safety Checks**:
   - Zip-slip (`../`, `/etc/passwd`, `C:\evil.exe`), Windows reserved names (`CON`, `nul.txt`, `com1.log`), illegal chars (`?`), trailing dots/spaces.
   - Zip-bomb limits (`max_file_count`, `max_total_size`, `max_compression_ratio`).
   - Bad-CRC check verifying archive truncation never happens on checksum failure.
   - Magic-byte detection distinguishing ambiguous headers (e.g. `.pak` `PACK` vs `ARC`).
4. **Property-Based Tests (`proptest`)**:
   - Random filenames and binary payloads round-trip through compress + reverse-extract to byte-identical outputs and a `0`-byte final archive.
5. **Differential Testing & Journal Hardening**:
   - Cross-checks ZIP and `.tar.gz` extraction SHA-256 trees against `bsdtar` (`libarchive`), Python `zipfile`, and `7z` (when installed).
   - Verifies per-record CRC32 journal envelopes, `.bak` mirror self-healing, double-corruption abort, and the `4 MiB` write+truncate filesystem reclaim probe.
6. **Sandboxed Worker & Batch Queue**:
   - Verifies worker sandbox rejects network access, out-of-scope paths, and traversal paths; verifies batch continue-on-error and low-storage recommendation.
7. **Tauri Command Layer (`src-tauri`)**:
   - End-to-end test in `src-tauri` exercising `compress`, `detect_format`, `dry_run` preflight + filesystem probe, `extract`, and byte-identical recovery.
   - UI design-system and responsive layout verification via Chromium (`/styleguide`, desktop viewports, and `360×800` / `412×915` mobile viewports with `44 px` touch targets and `50,000`-entry virtualized scroll).
8. **Windows Desktop Packaging (Windows 11 x64)**:
   - Verified `cargo tauri dev`, NSIS (`Fold_0.1.0_x64-setup.exe`) and MSI (`Fold_0.1.0_x64_en-US.msi`) builds, clean-profile NSIS installation and launch, and CLI release round-trip (`fold compress` -> `fold extract`) hash equality.
9. **Android Emulator (`fold-api34`, Android 14 API 34 `x86_64`)**:
   - `9/9` `FoldStorageInstrumentedTest` cases passed (`SafFdStorage` `ftruncate`, `probe_space_saver`, `MockSafDocumentsProvider` `.part` rename fallback, `filesDir/journals` isolation, `:killtest` `SIGKILL` recovery, `dataSync` notification + Pause/Cancel, active-write wake lock release, SAF permission revocation pause, `content://` magic-byte detection, zip-slip rejection, `IsolatedParserService`).
   - Live `adb shell am kill` and `adb shell am force-stop` process kills mid-job verified full recovery without lost files (`PASS:450/450` checksum match), plus `ACTION_VIEW` and `ACTION_SEND` intent delivery.

## What Is NOT Tested Yet

- **Physical Android Hardware**: Not run on real phones, `arm64-v8a` silicon, OEM battery savers (OneUI/MIUI/ColorOS), physical SD card ejection, USB OTG drives, or Google Drive / third-party cloud providers. See [docs/ANDROID_TEST_PLAN.md](ANDROID_TEST_PLAN.md).
- **macOS & Linux Desktop Bundles**: `.dmg` / `.app`, `.deb` / `.AppImage`, and real Linux `fallocate(FALLOC_FL_PUNCH_HOLE)` on ext4/xfs remain untested locally.
- **External Worker Decoders**: `unrar`, `7z`, `libarchive`, `libdar`, and `wimlib` are not linked yet.
- **Fuzzing (`cargo-fuzz`)**: Nightly libFuzzer targets in `fuzz/` and `.github/workflows/fuzz.yml` have not run in CI yet.
- **Authenticode Signing & SmartScreen**: Windows installers are unsigned alpha artifacts; EV/OV signing is not configured.

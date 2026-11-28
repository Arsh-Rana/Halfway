# Testing & Verification

## What Is Tested Today (`cargo test --workspace`)

1. **Known-Answer Checksum Tests**:
   - CRC32(`"123456789"`) == `0xCBF43926`
   - SHA-256(`"abc"`) == `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`
2. **Exhaustive Crash-Injection Tests (`FakeWorld`)**:
   - Both `extract_zip` and `compress_zip` (Space-saver) are executed in a loop injecting `StorageError::SimulatedCrash` at **every single I/O operation index** `0..total_ops`.
   - After every simulated power loss, uncommitted `.part` writes are discarded, the engine resumes via `inspect_recovery_state` + `resume_*`, and asserts zero data loss and 100% byte-identical output.
3. **Hostile Input & Safety Tests**:
   - Zip-slip (`../`, `/etc/passwd`, `C:\evil.exe`), Windows reserved names (`CON`, `nul.txt`, `com1.log`), illegal chars (`?`), trailing dots/spaces.
   - Zip-bomb limits (`max_file_count`, `max_total_size`, `max_compression_ratio`).
   - Bad-CRC test ensuring archive is never truncated on checksum failure.
   - Magic-byte detection including ambiguous `.pak` (`PACK` vs `ARC`).
4. **Property-Based Tests (`proptest`)**:
   - Arbitrary filenames and binary payloads compressed in Space-saver mode and reverse-extracted back to verify byte-identical round-trips and 0-byte final archive size.
5. **Real Filesystem Integration Test**:
   - Compresses and reverse-extracts files on the real OS filesystem via `FileStorage`, `DirOutput`, `FileJournal`, and `FileSourceManager`.
6. **Sandboxed Worker & Batch Queue**:
   - Verifies worker sandbox rejects network access, out-of-scope paths, and traversal paths.
   - Verifies batch queue continues after individual job failure and low-storage advisor recommends `SpaceSaver`.

## What Is NOT Tested Yet

- **Android Devices & SAF Providers**: `FoldForegroundService.kt` and SAF file descriptor `ftruncate`/`fallocate` behavior have not been run on physical Android hardware or an emulator.
- **Tauri Desktop Runtime**: `ui/` builds cleanly with `tsc && vite build`, but `src-tauri` full native bundle (`cargo tauri build`) and WebView2 runtime integration were not executed locally.
- **Fuzzing (`cargo-fuzz`)**: Nightly libFuzzer targets (`fuzz_zip_cd`, `fuzz_zip_payload`, `fuzz_salvage`) are configured in `fuzz/` and `.github/workflows/fuzz.yml`, waiting for workflow push (`workflow` PAT scope).
- **Differential Testing**: `crates/engine/tests/differential_tests.rs` extracts identical ZIP and `.tar.gz` archives with Fold, `bsdtar` (`libarchive`), Python `zipfile`, and `7z` (when installed) and asserts identical SHA-256 trees.
- **Journal Hardening & Filesystem Probe**: Tested per-record CRC32 envelopes, `.bak` mirror self-healing, double-corruption abort, and 4 MiB write+truncate disk reclaim probe.
- **External Worker Drivers**: `unrar`, `7z`, `libarchive`, `libdar`, `wimlib` are not linked yet.

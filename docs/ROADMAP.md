# Roadmap

| # | Milestone | Status | Notes |
|---|---|---|---|
| 1 | Engine core, extract (ZIP stored) + `FakeWorld` crash tests + bad-CRC + zip-slip | **Done** | Tested at every I/O operation |
| 2 | Real ZIP extract: Central Directory, Deflate, UTF-8 names, ZIP64, bit-3 Data Descriptors | **Done** | Deflate + UTF-8 + >4 GiB sparse ZIP64 + bit-3 tested |
| 3 | Engine core, compress (ZIP): verify-then-delete, journal, resume, crash tests | **Done** | Tested at every I/O operation + proptest |
| 4 | Modes & tools: Safe / Space-saver / Move-on-finish, dry-run, verify-only, selective extract, SHA-256 dedup | **Done** | Implemented and unit/integration tested |
| 5 | More formats: `.tar.gz`, `.tar.zst`, `.7z`, `.rar`, hole punching, sandboxed worker | **In Progress** | `.tar.gz`, format matrix, and worker IPC done; external C/C++ drivers pending |
| 6 | Recovery & salvage: journal state inspection, resume, stop-and-keep, local header salvage | **Done** | Implemented & tested |
| 7 | Batch queue & low-storage advisor | **Done** | Implemented & tested |
| 8 | Password handling: `PasswordStore` trait + OS keystore bindings (Win Cred / Android Keystore) | **Scaffold** | Trait defined; OS FFI & ZIP crypto pending; `.fold` AES-256-GCM uses caller key/passphrase |
| 9 | Desktop UI (Tauri 2 + React + TS): design system, preflight, space meter, virtual browser | **Alpha (Windows)** | Tested on Windows 11 x64 (`cargo tauri dev`, NSIS `.exe` & `.msi` clean-profile install); macOS/Linux untested |
| 10 | Android build: SAF FD `Storage` impl, `ForegroundService`, mobile layout, intents | **Scaffold** | Tested on Android 14 API 34 `x86_64` emulator (`9/9` `androidTest` + `am kill`/`force-stop`); real devices untested |
| 11 | Packaging & CI: GitHub Actions (Windows + Linux tests, installers, signed AAB/APK) | **Pending Push** | Requires PAT `workflow` scope and repository signing secrets |
| 12 | Benchmark: 50 ms sampled disk usage & time vs `bsdtar` (`64 MB` & `2.00 GB`) | **Done** | Measured CSVs & chart published in `docs/BENCHMARK.md`; `7-Zip` / `WinRAR` comparison not run |

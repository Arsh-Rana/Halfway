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
| 8 | Password handling: `PasswordStore` trait + OS keystore bindings (Win Cred / Android Keystore) | **Scaffold** | Trait defined; OS FFI & ZIP crypto pending |
| 9 | Desktop UI (Tauri 2 + React + TS): drag-drop, live meter, virtual browser, theme, modal | **Scaffold** | Compiles cleanly via Vite/TSC; full Tauri bundle untested |
| 10 | Android build: SAF FD `Storage` impl, ForegroundService, open-with/share intents | **Scaffold** | Kotlin service written; untested on device |
| 11 | Packaging & CI: GitHub Actions (Windows + Linux tests, installers, APK) | **In Progress** | `ci.yml` written locally; push requires PAT `workflow` scope; installer/APK signing pending |
| 12 | Benchmark: peak extra disk usage & time vs 7-Zip / WinRAR | **Scaffold** | `scripts/benchmark.ps1` created; full dataset comparison pending |

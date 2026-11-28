# Changelog

All notable changes to Fold are documented in this file.

## [0.0.1] - 2026-11-28 (Early Scaffold)

### Added
- `crates/storage`: `Storage`, `Output`, `Journal`, and `SourceManager` traits, real OS implementations (`FileStorage` with `FSCTL_SET_ZERO_DATA` / `fallocate`, atomic `DirOutput`, fsynced `FileJournal`), and `FakeWorld` with deterministic crash injection.
- `crates/engine`: Reverse in-place ZIP extraction (Stored, Deflate, ZIP64, UTF-8), verify-then-delete ZIP compression, `.tar.gz` hole-punching support, hostile archive checks (zip-slip, zip bombs, Windows reserved names), selective extraction, SHA-256 deduplication, local-header salvage, batch queue, low-storage advisor, and `FakeWorld` crash-injection + `proptest` suites.
- `crates/worker`: Sandboxed JSON IPC worker scaffold enforcing path and network isolation.
- `crates/cli`: `fold-cli` supporting `extract`, `compress`, `dry-run`, `verify`, `resume-extract`, `resume-compress`, `salvage`, and `detect`.
- `src-tauri`, `ui`, `src-tauri/android`: Tauri 2 + React + TypeScript (strict) UI scaffold and Android `FoldForegroundService.kt`.
- GitHub Actions CI, `deny.toml`, dual `MIT OR Apache-2.0` licensing, and documentation.

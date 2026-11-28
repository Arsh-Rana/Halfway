# Changelog

All notable changes to Fold are documented in this file.

## [0.1.0-alpha] - 2026-11-29 (Unpublished Local Work)

### Added
- **Design system & shared UI**: CSS variable tokens for light/dark themes (`ui/`), `6 px` max radius, `120-200 ms` transform/opacity motion with `prefers-reduced-motion`, base primitives (`Button`, `Card`, `Badge`, `ProgressBar`, `Mono`), `/styleguide` route, hold-to-confirm destructive controls, virtualized 50k-entry file browser, and `ResumeCard` wired to `RecoveryReport`.
- **Tauri command layer (`src-tauri`)**: Exposed `detect_format`, `dry_run`, `compress`, `extract`, `cancel`, and `resume` with filesystem probe status and end-to-end command-layer tests.
- **Windows desktop packaging**: Configured `Fold_0.1.0_x64-setup.exe` (NSIS) and `Fold_0.1.0_x64_en-US.msi` bundling (`WebView2Loader.dll` + GNU linker export fix) and documented unsigned SmartScreen installation steps in `docs/INSTALL.md`.
- **Android background survival & mobile UI**: Added `FoldForegroundService` (`dataSync` notification with Pause/Resume/Cancel), Android 13+ notification permission request, write-scoped `PARTIAL_WAKE_LOCK`, safe pause on SAF permission loss or media unmount, `ACTION_VIEW`/`ACTION_SEND` content-URI inspection with `IsolatedParserService`, Cargo-driven `versionCode`/`versionName`, R8 rules, and `360-412 px` phone layout.
- **Documentation & diagrams**: Added architecture, journal state-machine, and crash-recovery SVG diagrams in `docs/diagrams/`, 50 ms sampled `64 MB` and `2.00 GB` disk-usage benchmarks + `matplotlib` comparison chart in `docs/BENCHMARK.md`, and manual test checklist in `docs/ANDROID_TEST_PLAN.md`.

## [0.0.1] - 2026-11-28 (Initial Scaffold)

### Added
- `crates/storage`: `Storage`, `Output`, `Journal`, and `SourceManager` traits, OS implementations (`FileStorage`, atomic `DirOutput`, fsynced `FileJournal`), and `FakeWorld` with deterministic crash injection.
- `crates/engine`: Reverse in-place ZIP extraction, verify-then-delete ZIP compression, native `.fold` format, `.tar.gz` hole-punching support, hostile-input checks, selective extraction, SHA-256 deduplication, local-header salvage, batch queue, low-storage advisor, and `FakeWorld` + `proptest` suites.
- `crates/worker`: Sandboxed JSON IPC worker scaffold enforcing path and network isolation.
- `crates/cli`: `fold` CLI supporting `extract`, `compress`, `dry-run`, `verify`, `resume-extract`, `resume-compress`, `salvage`, and `detect`.

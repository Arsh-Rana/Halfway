![Halfway — Pack and unpack archives without doubling disk usage](docs/assets/halfway-banner.svg)

# Halfway

**Pack and unpack archives without doubling your disk usage.**

[![Latest Release](https://img.shields.io/github/v/release/Arsh-Rana/Halfway)](https://github.com/Arsh-Rana/Halfway/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0B6B56.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-0B6B56.svg)](https://www.rust-lang.org/)

> **Status: Alpha on Windows desktop; Scaffold on Android & worker formats.** Halfway's core Rust crates (`fold-storage`, `fold-engine`, `fold-worker`, `fold-cli`) pass all 41 workspace tests plus 4 `src-tauri` tests, covering reverse ZIP extraction, verify-then-delete ZIP compression, native `.fold`, `.tar.gz`, Windows MotW propagation, nested preview, differential checks, and `FakeWorld` crash-injection loops. Desktop packaging (`Halfway_0.6.1_x64-setup.exe`, unsigned) is verified on Windows 11 x64; Android (`Halfway-0.6.1-release.apk`, `12.99 MiB`) has been tested on the `fold-api34` emulator (`9/9` instrumented tests) and includes automatic previous-version data cleanup on update, while external C/C++ worker decoders (`7z`, `rar`, `cab`, etc.) remain unlinked.

## Why Halfway Exists

Standard archivers require extra disk headroom up to the full extracted or compressed copy: unpacking an archive leaves both the archive and all extracted files on disk until you delete the archive, and packing a folder keeps both copies until the archive finishes. Halfway frees space incrementally during both operations using a crash-safe, checksummed redundant journal, trading per-entry `fsync` time (batched via 4 MiB group commit and 4-way parallel decode) for bounded peak disk overhead.

![Fold vs Standard Extract Disk Usage (64 MB and 2.00 GB Measured at 50 ms)](docs/assets/benchmark_disk_usage.png)

## Mobile UI (360–412 px, One-Handed)

| Screen | 360 px (Dark) | 412 px (Light) |
|---|---|---|
| Home | ![Home 360px](docs/assets/mobile/home-360.png) | ![Home 412px](docs/assets/mobile/home-412.png) |
| Preflight | ![Preflight 360px](docs/assets/mobile/preflight-360.png) | ![Preflight 412px](docs/assets/mobile/preflight-412.png) |
| Progress | ![Progress 360px](docs/assets/mobile/progress-360.png) | ![Progress 412px](docs/assets/mobile/progress-412.png) |
| Resume | ![Resume 360px](docs/assets/mobile/resume-360.png) | ![Resume 412px](docs/assets/mobile/resume-412.png) |
| Done | ![Done 360px](docs/assets/mobile/done-360.png) | ![Done 412px](docs/assets/mobile/done-412.png) |
| Settings | ![Settings 360px](docs/assets/mobile/settings-360.png) | ![Settings 412px](docs/assets/mobile/settings-412.png) |

### Measured Benchmark (50 ms Polling, NVMe SSD)

| Workload | Operation | Tool / Mode | Time | Peak Disk Used | Extra Overhead Over Dataset |
|---|---|---|---:|---:|---:|
| `64.00 MB` (`8 × 8 MB`) | Compress | **Fold (`--space-saver`)** | `1.27 s` | `64.00 MB` | `+0.00 MB` (`+0.0%`) |
| `64.00 MB` (`32.04 MB` ZIP) | Extract | **Fold (`--space-saver --fast`)** | `0.26 s` | `72.02 MB` | `+8.02 MB` (`+12.5%`) |
| `64.00 MB` (`32.04 MB` ZIP) | Extract | Normal (`bsdtar` / `libarchive`) | `0.13 s` | `96.04 MB` | `+32.04 MB` (`+50.1%`) |
| `2,048.00 MB` (`32 × 64 MB`) | Compress | **Fold (`--space-saver`)** | `38.92 s` | `2,080.04 MB` | `+32.04 MB` (`+1.56%`) |
| `2,048.00 MB` (`1,025.16 MB` ZIP) | Extract | **Fold (`--space-saver --fast`)** | `4.85 s` | `2,080.11 MB` | `+32.11 MB` (`+1.57%`) |
| `2,048.00 MB` (`1,025.16 MB` ZIP) | Extract | Normal (`bsdtar` / `libarchive`) | `1.22 s` | `3,073.16 MB` | `+1,025.16 MB` (`+50.1%`) |

See [docs/BENCHMARK.md](docs/BENCHMARK.md) and [scripts/benchmark.ps1](scripts/benchmark.ps1) for methodology and speed/durability trade-offs.

## How It Works

### Extract (Reverse Truncation)
1. Parse the ZIP Central Directory at the end of the archive and write a copy + original length + `BeginExtract` to the journal (`fsync`).
2. Sort entries by offset descending (end of file toward start).
3. For each entry: read raw bytes, decode, verify CRC32 and SHA-256, write `<name>.part`, `fsync`, atomically rename, append `ExtractDone` (`fsync`), and **truncate** the archive to that entry's offset (`fsync`).
4. On sequential streams (`.tar.gz`, `.tar.zst`, `.7z`, `.rar`), Fold uses OS hole punching (`FSCTL_SET_ZERO_DATA` on Windows, `fallocate(PUNCH_HOLE)` on Linux/Android) and falls back to **Safe** mode if unsupported.

### Compress (Verify-Then-Delete)
1. Scan source files, write the file plan (names, sizes, checksums) and `BeginCompress` to the journal (`fsync`).
2. For each file: compress and write local header + payload into the archive, `fsync`, **read back from the archive and verify** CRC32 and SHA-256 against the source.
3. Append `CompressPacked` (offset, size, checksum) to the journal (`fsync`), then delete (or move to recycle bin) the source file.
4. Once all entries are packed (or on cancel in Space-saver mode), write the Central Directory / EOCD, `fsync`, and append `Finished`.

## Modes

| Mode | Extract | Compress |
|---|---|---|
| **Safe** *(default)* | Archive is never modified | Sources are never deleted |
| **Space-saver** | Archive is truncated/hole-punched as entries are verified | Sources deleted/recycled after verified read-back inside archive |
| **Move-on-finish** | Archive deleted only after all entries verify | Sources deleted only after whole archive is finalized |

## Architecture

![Halfway System Architecture](docs/diagrams/architecture.svg)

Full component, journal state-machine, and crash-recovery diagrams live in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Feature Status

| Feature | Status | Verified By |
|---|---|---|
| Storage traits (`Storage`, `Output`, `Journal`, `SourceManager`) + `FakeWorld` | **Done** | Unit tests + `FakeWorld` crash loop |
| Hardened journal (per-record CRC32, sequence #, `.bak` mirror, self-heal) | **Done** | Corruption & torn-write tests + real disk test |
| Filesystem Space-saver probe (4 MiB write+truncate reclaim check) | **Done** | Local NTFS test + CoW mock fallback test |
| Differential tests (Fold vs `libarchive`/`bsdtar`, Python `zipfile`, `7z`) | **Done** | Cross-tool SHA-256 tree comparison |
| Reverse in-place ZIP extraction (Stored, Deflate, UTF-8, bit-3 Data Descriptors) | **Done** | `FakeWorld` + real disk + differential tests |
| Native `.fold` format (seekable Zstd frames, Reed-Solomon recovery, AES-256-GCM) | **Done** | Encrypted + bit-rot repair + reverse extract tests |
| Windows Mark-of-the-Web (`:Zone.Identifier`) propagation | **Done** | Real NTFS ADS test on Windows |
| Nested archive preview (`.zip`, `.tar.gz`, `.fold`) without extracting | **Done** | In-memory recursive preview test |
| Plain-language crash recovery summary (`RecoveryReport`) | **Done** | `describe_recovery_state` + UI card |
| ZIP64 extraction (>4 GiB offset, EOCD/Locator/`0x0001` extra field) | **Done** | Sparse >4 GiB virtual `Storage` test |
| Exact space preflight (`Needs X free, peak Y, saves Z vs normal`) | **Done** | Step-by-step reverse simulation + CLI/UI |
| Parallel decode + ordered commit, group commit, and rollback lag window | **Done** | `FakeWorld` crash-injection + lag rollback tests |
| Verify-then-delete ZIP compression + cancel partial index | **Done** | `FakeWorld` + real disk + `proptest` |
| Crash-injection tests at every I/O op (extract & compress) + resume | **Done** | `FakeWorld` exhaustive op loop |
| Hostile archive defense (zip-slip, zip bombs, Windows reserved names) | **Done** | Unit tests (tar symlinks rejected; ZIP symlink tests planned) |
| Safe / Space-saver / Move-on-finish, selective extract, dry-run, verify-only, dedup | **Done** | Unit/integration tests |
| Salvage damaged ZIPs via local file header scan | **Done** | Truncated-CD fixture test |
| `.tar.gz` extract/compress + hole-punch fallback | **Partial** | `FakeWorld` tested; real OS `FSCTL_SET_ZERO_DATA`/`fallocate` untested |
| Recycle-bin delete option | **Scaffold** | Moves to `.fold_recycle/` dir; native OS Trash API planned |
| Magic-bytes format detector, batch queue, low-storage advisor | **Done** | Unit tests |
| Sandboxed worker IPC protocol & path/network isolation | **Scaffold** | Sandbox policy unit test; external decoders not linked |
| Tauri 2 + React + TS desktop UI (`Halfway.exe`) | **Alpha** | Tested on Windows 11 x64 (`cargo tauri dev`, NSIS `Halfway_0.6.1_x64-setup.exe` + `.msi`, 4 MiB group commit + 40 ms UI throttle); macOS/Linux bundles untested — see [docs/INSTALL.md](docs/INSTALL.md) |
| Android SAF FD + ForegroundService + Intents | **Scaffold** | `12.99 MiB` signed release APK; stops cleanly when closed from Recents (`START_NOT_STICKY`), cleans up old previous-version app data on update; tested on `fold-api34` emulator (`9/9` `androidTest` + `am kill`/`force-stop` chaos + `360/412 px` UI) — see [docs/ANDROID_TEST_PLAN.md](docs/ANDROID_TEST_PLAN.md) |
| In-app GitHub Releases updater | **Done** | Checks `Arsh-Rana/Halfway` releases with HTTPS/host allowlists (`updater.rs`, `FoldUpdater.kt`); 3 unit tests pass; live phone upgrade unverified |
| External C/C++ parsers (`rar`, `7z`, `tar.zst`, `cab`, `lzh`, `wim`, `dar`) | **Planned** | Policy table defined only |
| OS Keystore integration (Windows Credential Manager / Android Keystore) | **Planned** | `PasswordStore` trait only |

## Supported Formats (Summary)

- **Native Rust (Done)**: `.zip` (extract & create), `.fold` (seekable Zstd + Reed-Solomon recovery + optional AES-256-GCM), `.tar.gz` (extract & create).
- **Planned / Sandboxed Worker**: `.zipx`, `.7z`, `.rar`/`.r00`/`.rev`, `.tar.zst`, `.cab`, `.lzh`/`.lha`, and Safe-only legacy formats (`.arj`, `.arc`, `.zoo`, `.pak`, `.sit`, `.sitx`, `.pea`, `.ace`). `.uha` is rejected as unsupported. See [docs/FORMATS.md](docs/FORMATS.md).

## Install & Usage

### Prebuilt Installers (`v0.6.1`)
Download the latest Windows installers (`Halfway_0.6.1_x64-setup.exe`, `.msi`), Android APK (`Halfway-0.6.1-release.apk`, `12.99 MiB`), and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Arsh-Rana/Halfway/releases/latest). See [docs/INSTALL.md](docs/INSTALL.md) for the unsigned Windows SmartScreen notice.

### Install CLI via Cargo
```bash
# Install CLI directly from GitHub:
cargo install --git https://github.com/Arsh-Rana/Halfway fold-cli
```

`crates.io` publication is pending.

### Build from Source & Quick Examples
```bash
# Run all core workspace tests (storage, engine, worker, cli)
cargo test --workspace

# Inspect an archive (magic bytes + capabilities)
fold detect archive.zip

# Dry-run & exact space preflight ("Needs X free, peak Y, saves Z vs normal")
fold dry-run archive.zip

# Preview nested archives without extracting to disk
fold preview outer.zip

# Extract in Space-saver mode (--fast enables parallel decode, group commit & lag window)
fold extract archive.zip ./out --space-saver --fast

# Compress into native .fold with Reed-Solomon recovery & AES-256-GCM encryption
fold compress ./source_dir archive.fold --space-saver --recovery --password mypass
```

## Safety Guarantees

- **CRC32 + SHA-256 verified** before any truncation or deletion.
- **Journal synced before first destructive op**; truncation/deletion is always last and idempotent on resume.
- **Hostile archive protection**: rejects `..`, absolute/drive paths, control characters, illegal Windows chars (`< > : " | ? *`), Windows reserved device names (`CON`, `NUL`, `COM1`..`LPT9`), symlinks escaping target, and zip bombs.
- **Default is Safe**: destructive modes require explicit opt-in (`--space-saver` or confirmation modal in UI).

## Documentation

- [Architecture & Diagrams](docs/ARCHITECTURE.md)
- [Windows Installation & SmartScreen Notice](docs/INSTALL.md)
- [Design & Threat Model](docs/DESIGN.md)
- [Benchmarks](docs/BENCHMARK.md)
- [Format Matrix & Licensing](docs/FORMATS.md)
- [Testing & Known Gaps](docs/TESTING.md)
- [Android Setup & Release Signing](docs/ANDROID.md)
- [Releasing & Keystore Setup](docs/RELEASING.md)
- [Android Manual Test Plan](docs/ANDROID_TEST_PLAN.md)
- [Roadmap](docs/ROADMAP.md)

## License & Credits

Dual-licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE). See [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Inspired by [HatchZip](https://github.com/xevrion/hatchzip), a Rust in-place ZIP extractor. No code from HatchZip was copied.

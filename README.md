# Fold

**Pack and unpack archives without doubling your disk usage.**

[![CI](https://github.com/Arsh-Rana/fold/actions/workflows/ci.yml/badge.svg)](https://github.com/Arsh-Rana/fold/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg)](https://www.rust-lang.org/)

> **Status: early.** The core Rust crates (`storage`, `engine`, `worker`, `fold-cli`) have 19 passing tests covering reverse ZIP extraction, verify-then-delete ZIP compression, `.tar.gz` round-trips, and `FakeWorld` crash-injection loops. ZIP64 >4 GiB fixtures, real OS hole-punching (`FSCTL_SET_ZERO_DATA` / `fallocate`), the Tauri 2 desktop bundle, Android SAF/ForegroundService, and external C/C++ workers (`7z`, `rar`, `cab`, etc.) are scaffolds or untested on real hardware.

## Why Fold Exists

Standard archivers require up to **2× disk space**: unpacking a 10 GB archive needs 10 GB more free space before you can delete the archive, and packing a 10 GB folder needs another 10 GB before you can delete the originals. Fold frees space incrementally during both operations using a crash-safe write-ahead journal.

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
| Tauri 2 + React + TS desktop UI | **Scaffold** | `ui/` builds via `tsc && vite build`; `src-tauri` binary untested |
| Android SAF FD + ForegroundService | **Scaffold** | Kotlin service written; untested on Android hardware |
| External C/C++ parsers (`rar`, `7z`, `tar.zst`, `cab`, `lzh`, `wim`, `dar`) | **Planned** | Policy table defined only |
| OS Keystore integration (Windows Credential Manager / Android Keystore) | **Planned** | `PasswordStore` trait only |

## Supported Formats (Summary)

- **Native Rust (Done)**: `.zip` (extract & create), `.tar.gz` (extract & create).
- **Planned / Sandboxed Worker**: `.zipx`, `.7z`, `.rar`/`.r00`/`.rev`, `.tar.zst`, `.cab`, `.lzh`/`.lha`, and Safe-only legacy formats (`.arj`, `.arc`, `.zoo`, `.pak`, `.sit`, `.sitx`, `.pea`, `.ace`). `.uha` is rejected as unsupported. See [docs/FORMATS.md](docs/FORMATS.md).

## Build & Usage

```bash
# Run all core workspace tests (storage, engine, worker, cli)
cargo test --workspace

# Inspect an archive (magic bytes + capabilities)
cargo run -p fold-cli -- detect archive.zip

# Dry-run & safety check
cargo run -p fold-cli -- dry-run archive.zip

# Extract in Space-saver mode
cargo run -p fold-cli -- extract archive.zip ./out --space-saver

# Compress in Space-saver mode (moving originals to .fold_recycle)
cargo run -p fold-cli -- compress ./source_dir archive.zip --space-saver --recycle
```

## Safety Guarantees

- **CRC32 + SHA-256 verified** before any truncation or deletion.
- **Journal synced before first destructive op**; truncation/deletion is always last and idempotent on resume.
- **Hostile archive protection**: rejects `..`, absolute/drive paths, control characters, illegal Windows chars (`< > : " | ? *`), Windows reserved device names (`CON`, `NUL`, `COM1`..`LPT9`), symlinks escaping target, and zip bombs.
- **Default is Safe**: destructive modes require explicit opt-in (`--space-saver` or confirmation modal in UI).

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Design & Threat Model](docs/DESIGN.md)
- [Format Matrix & Licensing](docs/FORMATS.md)
- [Testing & Known Gaps](docs/TESTING.md)
- [Roadmap](docs/ROADMAP.md)

## License & Credits

Dual-licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE). See [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Inspired by [HatchZip](https://github.com/xevrion/hatchzip), a Rust in-place ZIP extractor. No code from HatchZip was copied.

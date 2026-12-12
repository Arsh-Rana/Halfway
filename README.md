# Halfway

**Extract in place. Meet your archive halfway.**

[![Latest Release](https://img.shields.io/github/v/release/Arsh-Rana/Halfway)](https://github.com/Arsh-Rana/Halfway/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0B6B56.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-0B6B56.svg)](https://www.rust-lang.org/)

Halfway is an open-source **archive extractor** in Rust that extracts **in place**, so your disk never needs room for both the archive and its extracted contents at the same time. Halfway does not create or compress archives.

Targets Windows (`.exe` / `.msi`), Android (`.apk`), and CLI (`halfway` / `hw`), with zero networking crates enforced via [deny.toml](deny.toml).

---

## System Architecture

![Halfway System Architecture](docs/assets/halfway-architecture.svg)

[Interactive HTML diagram](docs/diagrams/halfway-architecture.html)

---

## Crash-Safe Reverse-Truncate Flow

ZIP stores file payloads sequentially followed by the Central Directory index at the end. Halfway saves the index out-of-band first, then extracts from the **last entry backwards**, verifying CRC32 and syncing to disk before truncating archive bytes:

![Crash-Safe Reverse-Truncate Flow](docs/assets/halfway-reverse-flow.svg)

[Interactive HTML diagram](docs/diagrams/halfway-reverse-flow.html)

If interrupted at any point (crash, power loss, or user **Pause**), the `.halfway` log and `.halfway.tail` index preserve exact state so either:
- **`resume`** truncates any dangling tail left before the crash boundary and completes extraction, or
- **`restore`** re-attaches a fresh Central Directory + EOCD at `last_truncated_len` so the remaining bytes become a standard `.zip` again.

---

## Workspace Layout

- [crates/halfway-core](crates/halfway-core): `Engine::plan()`, `Engine::run()`, `Engine::resume()`, `Engine::restore()`, `ProgressSink`, reverse free-space planner, `HWJRNL01` CRC32 append-only journal + `.halfway.tail` index, hostile-archive safety checks, `.halfway-replaced/` collision handling, and `HALFWAY_CRASH_AT` crash-injection hooks.
- [crates/halfway-formats](crates/halfway-formats): Read-only `ReadFormat` trait (`ZipFormat` supporting Stored and Deflate with `u64` checked offsets/sizes and 1 MiB streaming CRC32 verification).
- [crates/halfway-platform](crates/halfway-platform): `Fs` trait and `LocalFs` implementation (`free_space`, `truncate` with post-truncate size verification, `fsync_file`, `fsync_dir`, `atomic_rename`, `remove_file` with Windows sharing-violation retry, and startup `self_test`).
- [crates/halfway-cli](crates/halfway-cli): Thin CLI (`halfway` / `hw`) for `plan`, `extract`, `resume`, and `restore`, plus 7-point process-abort crash-injection integration tests.
- [crates/halfway-app](crates/halfway-app): Tauri 2 shell (`plan`, `start`, `pause`, `resume`, `restore`, `cancel`, `capabilities`) streaming events to the frontend (released in `v0.8.0`).
- [ui](ui): Svelte 5 (runes) + TypeScript + Vite frontend featuring the **Live Disk Ledger** segmented bar (`[ other files | archive remaining | extracted output | free | reserved margin ]`) and dark/light themes.

---

## Quick Start

```sh
# Run workspace unit + 7-point crash-injection integration tests
cargo test --workspace

# CLI usage
cargo run -p halfway-cli -- plan archive.zip -o ./out
cargo run -p halfway-cli -- extract archive.zip -o ./out
cargo run -p halfway-cli -- resume archive.zip
cargo run -p halfway-cli -- restore archive.zip

# Build Svelte 5 frontend
npm --prefix ui run build
```

## Roadmap

- **M1**: ZIP stored+deflate extract, crash-safe loop, journal, restore, CLI, 7-point crash-injection tests *(done; Tauri 2 + Svelte 5 `v0.8.0` shell packaged for Windows & Android)*
- **M2**: ZIP64, bzip2/LZMA/zstd, AES, split volumes
- **M3**: `tar`, `.tar.gz` (hole-punch path)
- **M4**: `7z` (solid blocks)
- **M5**: Hardening, fuzzing, installers, docs, release

## Documentation

- [How It Works](docs/how-it-works.md)
- [Journal Format](docs/journal-format.md)

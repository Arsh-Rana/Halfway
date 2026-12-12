# Halfway

**Extract in place. Meet your archive halfway.**

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0B6B56.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-0B6B56.svg)](https://www.rust-lang.org/)

Halfway is an open-source **archive extractor** in Rust that extracts **in place**, so your disk never needs room for both the archive and its extracted contents at the same time. Halfway does not create or compress archives.

## Current Milestone: M1 (Complete)

- **Workspace**:
  - `crates/halfway-core` — `Engine::plan()`, `Engine::run()`, `Engine::resume()`, `Engine::restore()`, `ProgressSink` trait, reverse free-space planner, `HWJRNL01` CRC32 append-only journal + `.halfway.tail` index, hostile-archive safety checks, collision policies, and `HALFWAY_CRASH_AT` crash-injection hooks.
  - `crates/halfway-formats` — read-only `ReadFormat` trait (`ZipFormat` supporting Stored and Deflate with `u64` checked offsets/sizes and 1 MiB streaming CRC32 verification).
  - `crates/halfway-platform` — `Fs` trait (`LocalFs` for Windows/Unix `free_space`, `truncate`, `fsync_file`, `fsync_dir`, `atomic_rename`, `remove_file`, and `self_test`).
  - `crates/halfway-cli` — `halfway` (`hw`) CLI (`plan`, `extract`, `resume`, `restore`).
- **Roadmap**:
  - **M1**: ZIP stored+deflate extract, crash-safe loop, journal, restore, CLI, 7-point crash-injection tests *(done)*
  - **M2**: ZIP64, bzip2/LZMA/zstd, AES, split volumes
  - **M3**: `tar`, `.tar.gz` (hole-punch path)
  - **M4**: `7z` (solid blocks)
  - **M5**: Hardening, fuzzing, Svelte 5 + Tauri 2 UI, installers, release

## Quick Start (CLI)

```sh
cargo test --workspace
cargo run -p halfway-cli -- plan archive.zip -o ./out
cargo run -p halfway-cli -- extract archive.zip -o ./out
cargo run -p halfway-cli -- resume archive.zip
cargo run -p halfway-cli -- restore archive.zip
```

## Documentation

- [How It Works](docs/how-it-works.md)
- [Journal Format](docs/journal-format.md)

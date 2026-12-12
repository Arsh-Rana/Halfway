# Halfway

**Extract in place. Meet your archive halfway.**

[![Latest Release](https://img.shields.io/github/v/release/Arsh-Rana/Halfway)](https://github.com/Arsh-Rana/Halfway/releases/latest)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-0B6B56.svg)](LICENSE-MIT)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-0B6B56.svg)](https://www.rust-lang.org/)

Halfway is an open-source **archive extractor** in Rust that extracts **in place**, so your disk never needs room for both the archive and its extracted contents at the same time. Halfway does not create or compress archives.

Targets Windows (`.exe` / `.msi`), Android (`.apk`), and CLI (`halfway` / `hw`), with zero networking crates enforced via [deny.toml](deny.toml).

---

## System Architecture

```mermaid
flowchart TB
    subgraph Presentation["Presentation Layer"]
        UI["Svelte 5 UI (ui/) - Live Disk Ledger"]
        App["halfway-app (Tauri 2 Shell: plan, start, pause, resume, restore, cancel, capabilities)"]
        CLI["halfway-cli (halfway / hw)"]
    end

    subgraph Core["Engine Layer (crates/halfway-core)"]
        Engine["Engine (plan, run, resume, restore)"]
        Planner["Planner (Reverse Simulation and Peak Need)"]
        Safety["Safety (Traversal, Reserved Names, Overlap, Symlinks)"]
        Executor["Executor (Reverse-Truncate Commit Loop)"]
        Journal["Journal (HWJRNL01 + .halfway.tail)"]
        Restore["Restore (Rebuild Central Directory + EOCD)"]
        Sink["ProgressSink Trait (TauriSink / CliSink)"]
    end

    subgraph Formats["Format Layer (crates/halfway-formats)"]
        ReadFmt["ReadFormat Trait (Read-Only)"]
        Zip["ZipFormat (Stored + Deflate, u64 Checked Offsets, CRC32)"]
    end

    subgraph Platform["Platform Layer (crates/halfway-platform)"]
        FsTrait["Fs Trait"]
        LocalFs["LocalFs (Windows SetEndOfFile / GetDiskFreeSpaceExW, Unix ftruncate / statvfs)"]
    end

    UI <-->|"Tauri IPC Commands and Events"| App
    App --> Engine
    CLI --> Engine
    App -.->|"implements"| Sink
    CLI -.->|"implements"| Sink

    Engine --> Planner
    Engine --> Executor
    Engine --> Restore
    Planner --> Safety
    Executor --> Safety
    Executor --> Journal
    Executor --> Sink
    Restore --> Journal

    Planner --> ReadFmt
    Executor --> ReadFmt
    ReadFmt --> Zip

    Planner --> FsTrait
    Executor --> FsTrait
    Journal --> FsTrait
    Restore --> FsTrait
    FsTrait --> LocalFs
```

---

## Crash-Safe Reverse-Truncate Flow

ZIP stores file payloads sequentially followed by the Central Directory index at the end. Halfway saves the index out-of-band first, then extracts from the **last entry backwards**, verifying CRC32 and syncing to disk before truncating archive bytes:

```mermaid
sequenceDiagram
    autonumber
    participant Caller as CLI / halfway-app
    participant Engine as halfway-core Engine
    participant Fs as LocalFs (Fs)
    participant Disk as Archive and Output Files

    Caller->>Engine: plan(archive, output_dir, mode)
    Engine->>Fs: free_space + self_test(output_dir)
    Engine->>Engine: Check paths, overlaps, simulate reverse peak_needed
    Engine-->>Caller: Plan(fits, peak_needed, available, keep_free_margin)

    Caller->>Engine: run(req, sink, cancel)
    Engine->>Disk: Write .halfway.tail (saved index) and HWJRNL01 Header + fsync

    loop For each unit from LAST to FIRST
        Engine->>Disk: Decode & verify CRC32 to .halfway-tmp-<id>
        Engine->>Fs: fsync_file(tmp) -> atomic_rename(tmp, dest) -> fsync_dir
        Engine->>Disk: Append UnitDone + fsync(.halfway)
        alt InPlace mode
            Engine->>Fs: truncate(archive, unit.start_offset) + fsync_file(archive)
        end
        Engine-->>Caller: ProgressEvent (archive shrinking, output growing)
    end

    Engine->>Disk: Remove empty archive, .halfway-replaced/, .halfway, .halfway.tail
    Engine-->>Caller: RunSummary (completed)
```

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

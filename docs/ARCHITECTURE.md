# Architecture

## Workspace Layout

```text
fold/
├─ crates/
│  ├─ storage/     # Storage, Output, Journal, SourceManager traits + Real FS + FakeWorld
│  ├─ engine/      # Pure state machine: extract, compress, ZIP/tar.gz, safety, batch
│  ├─ worker/      # Sandboxed subprocess IPC for untrusted C/C++ format parsers
│  └─ cli/         # `fold-cli` command-line interface
├─ src-tauri/      # Tauri 2 backend commands, progress event emitter, Android Kotlin bridge
├─ ui/             # React + TypeScript (strict) + Zustand + TanStack Virtual UI
├─ scripts/        # Benchmark scripts
└─ docs/           # Architecture, design, formats, testing, roadmap
```

## Component Diagram

```mermaid
flowchart TD
    UI["UI (Tauri 2 + React + TS)"] -->|commands / progress events| API["Tauri commands (thin)"]
    API --> ENG["engine: state machine (extract, compress, safety, batch)"]
    ENG --> ST["storage traits: Storage, Output, Journal, SourceManager"]
    ST --> WIN["Real FS impl (Windows / Unix)"]
    ST --> AND["Android SAF FD + ForegroundService (Kotlin)"]
    ST --> FAKE["FakeWorld (crash injection tests)"]
    ENG --> WRK["sandboxed worker process (external C/C++ formats)"]
```

## Core Trait Design (`crates/storage`)

The `engine` crate performs **zero direct filesystem I/O**. All state transitions run against four traits:

- **`Storage`**: `len()`, `read_at(buf, offset)`, `write_at(buf, offset)`, `truncate(len)`, `sync()`, and `punch_hole(offset, len)`.
- **`Output`**: `write_file_atomic(rel_path, data, expected_crc, expected_sha256)` (verifies hashes, writes `<name>.part`, calls `sync_all()`, atomically renames), `file_exists()`, `delete_file()`, `hard_link()`.
- **`Journal`**: `append(JournalRecord)` (JSON-line append + immediate `sync_all()`), `read_records()`, `clear()`.
- **`SourceManager`**: `list_sources()` (with pre-computed CRC32 + SHA-256), `read_source()`, `delete_source()`, `recycle_source()`.

## Data Flow & Journal State Machine

### Reverse Extraction (`SpaceSaver`)
1. Pre-flight: parse Central Directory, validate all entry paths & zip-bomb limits.
2. Journal: write `ExtractHeader { original_archive_len, entries }` + `BeginExtract` (`fsync`).
3. Sort entries by `header_offset` descending.
4. Loop per entry:
   - Read local file header -> resolve exact payload offset -> decode -> check CRC32 + SHA-256.
   - `Output::write_file_atomic` (`.part` -> `fsync` -> rename).
   - Journal: append `ExtractDone { entry_index, name, offset, truncated_to }` (`fsync`).
   - `Storage::truncate(truncated_to)` + `Storage::sync()`.
5. End: `Storage::truncate(0)` (or rewrite Central Directory for unextracted entries if selective/cancelled), append `Finished`.

### Compression (`SpaceSaver`)
1. Pre-flight: scan sources (`list_sources()`), validate paths.
2. Journal: write `CompressHeader { sources }` + `BeginCompress` (`fsync`).
3. Loop per source:
   - Read source, verify against scanned CRC32/SHA-256.
   - Encode Deflate (or Stored if smaller), write local header + payload to `Storage`, `Storage::sync()`.
   - **Read back** from `Storage`, decode, and verify CRC32 + SHA-256 match original source.
   - Journal: append `CompressPacked { file_index, rel_path, archive_offset, compressed_size, crc32, sha256 }` (`fsync`).
   - Delete or recycle source (`SourceManager::delete_source` / `recycle_source`).
4. End: write Central Directory + EOCD (with ZIP64 if needed), `Storage::sync()`, append `Finished`.

## Crash-Recovery Model & `FakeWorld`

`FakeWorld` wraps an in-memory `FakeStorage`, `FakeOutput`, `FakeJournal`, and `FakeSourceManager` sharing a `CrashController` counter. Every I/O operation decrements the crash budget; at `0`, `StorageError::SimulatedCrash` is returned. `FakeWorld::resume_after_crash()` drops uncommitted `.part` files while keeping durable journal and archive bytes.

- **Extract crash before `ExtractDone`**: Archive is untouched; entry is re-extracted atomically.
- **Extract crash between `ExtractDone` and `truncate`**: `resume_extract_zip` observes `storage.len() > lowest_truncated_to` and idempotently finishes truncation.
- **Compress crash before `CompressPacked`**: Source file is untouched on disk; trailing un-journaled bytes in archive are truncated on resume.
- **Compress crash between `CompressPacked` and `delete_source`**: `resume_compress_zip` detects the verified entry in the journal and completes source removal.

## Sandboxed Worker (`crates/worker`)

Untrusted C/C++ decoders (`.rar`, `.7z`, `.cab`, `.ace`, etc.) are isolated in `fold-worker`, communicating over JSON stdin/stdout with `WorkerSandboxPolicy` (`allow_network: false`, strict archive & destination path confinement).

## Platform Differences: Windows vs. Android SAF

- **Windows**: `FileStorage::punch_hole` issues `FSCTL_SET_ZERO_DATA` via `DeviceIoControl` on sparse-capable NTFS volumes.
- **Android**: Long-running jobs run inside `FoldForegroundService` (Kotlin). Storage Access Framework (`content://`) URIs are opened via `openFileDescriptor(uri, "rw")` and checked for `ftruncate` / `fallocate(FALLOC_FL_PUNCH_HOLE)` support before allowing Space-saver mode.

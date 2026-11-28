# Design Decisions & Threat Model

## Key Design Decisions

1. **Reverse Truncation for ZIP**:
   ZIP stores its Central Directory at the end of the file. Extracting from the highest `header_offset` downward lets us shrink the archive with a simple `ftruncate(entry.header_offset)` without moving earlier entries or rewriting headers after every file.
2. **Why the Central Directory is Journaled**:
   The moment the last entry and the Central Directory are truncated away, the on-disk archive no longer has a valid EOCD. Storing the full entry table and `original_archive_len` in `ExtractHeader` before the first truncate makes every intermediate state resumable and enables rewriting a valid EOCD if the user cancels midway.
3. **Verify-Then-Delete in Compression**:
   OS page caches and failing storage controllers can mask silent write errors. Fold always calls `Storage::sync()`, reads the written payload *back* from the storage handle, decompresses it, and asserts CRC32 + SHA-256 match the source before recording `CompressPacked` or deleting the source file.
4. **Group Commit / fsync Trade-off**:
   Currently Fold `fsync`s after every entry and every journal append (`O(N)` syncs). This maximizes crash safety for large media files, though very large collections of tiny files (100k+ files) pay an fsync latency penalty. Batched group-commit for small entries is a future optimization.
5. **Hole Punching vs. Truncation**:
   Sequential formats (`tar.gz`, `tar.zst`, `7z`, solid `rar`) must be decoded front-to-back. Fold issues `punch_hole` (`FSCTL_SET_ZERO_DATA` / `fallocate`) to release physical blocks; if the filesystem or Android SAF provider refuses hole punching, Fold falls back to **Safe** mode rather than risking silent failure.

## Threat Model

Archives are treated as untrusted hostile inputs:
- **Zip-Slip**: `validate_entry_path` rejects `..`, `/`, `\`, Windows drive letters (`C:`), and NUL bytes.
- **Symlink / Hardlink Escape**: Tar extraction explicitly rejects symlink and hardlink entries pointing to arbitrary targets.
- **Zip Bombs**: Pre-flight and streaming decompression enforce `SafetyPolicy` limits (`max_file_count`, `max_total_size`, `max_compression_ratio`).
- **Windows Path Smuggling**: Rejects reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, with or without extensions), illegal characters (`< > : " | ? *`), control chars, and trailing spaces or dots.
- **Format Confusion**: `detect_format` inspects magic bytes only (never file extensions, distinguishing e.g. Quake `PACK` from `ARC` `.pak`).

## Known Limitations

- **Copy-on-Write (CoW) Filesystems & Snapshots**: On Btrfs, ZFS, APFS, or VSS-snapshotted NTFS volumes, truncating or hole-punching a file may not immediately free physical blocks if a filesystem snapshot pins the old extents.
- **Android SAF Providers**: Some third-party Android `DocumentProvider` implementations expose virtual streams or read-only file descriptors that cannot `ftruncate` or `fallocate`; Fold detects this and disables Space-saver mode there.
- **Solid Blocks**: Solid `.7z` / `.tar.gz` compression cannot delete individual source files mid-stream safely; sources are removed only after the entire solid block is written and verified.

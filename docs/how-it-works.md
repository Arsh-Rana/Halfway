# How Halfway Works

Halfway extracts archives **in place** without needing room for both the archive and its extracted contents.

## High-Level Data & Control Flow

![Crash-Safe Reverse-Truncate Flow](assets/halfway-reverse-flow.svg)

*(Source: [halfway-reverse-flow.html](diagrams/halfway-reverse-flow.html) · [halfway-architecture.html](diagrams/halfway-architecture.html))*

## Execution Steps

1. **Plan**: `Engine::plan()` inspects the archive index (`ReadFormat`), runs safety checks (path traversal, reserved Windows names, backslash/drive-letter rejection, overlapping spans), probes filesystem `truncate` and `free_space` (`Fs::self_test`), and simulates free space over time from the last entry backwards to compute `peak_needed` and `keep_free_margin`.
2. **Journal + Tail**: Before any bytes are truncated, Halfway writes `<archive>.halfway.tail` (saved index) and `<archive>.halfway` (append-only binary-framed journal with magic `HWJRNL01` and per-record CRC32).
3. **Reverse Extract Loop**: Entries are processed from last to first (`local_header_offset` descending):
   - Decode & verify CRC32 to a temp file (`.halfway-tmp-<id>`) using a bounded 1 MiB buffer
   - `fsync` temp file -> atomic rename into place (`fsync` directory; in `Replace` mode existing destinations move to `.halfway-replaced/` until completion)
   - Append `UnitDone` to `<archive>.halfway` + `fsync`
   - Truncate the archive to `unit.start_offset` + `fsync` (strictly forbidden in `KeepArchive` mode)
   - Create deferred symlinks last, after all regular files are verified
4. **Resume & Restore**:
   - `Engine::resume()` replays `<archive>.halfway`, truncates any trailing bytes left by a crash between journal commit and archive truncate, safely handles a crash right after `atomic_rename` (`after_rename` / `mid_journal`), and finishes remaining units.
   - `Engine::restore()` truncates to `last_truncated_len` and appends a fresh Central Directory + EOCD for remaining entries so the leftover archive is a valid `.zip` again.

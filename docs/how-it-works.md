# How Halfway Works (M1)

Halfway extracts archives **in place** without needing room for both the archive and its extracted contents.

1. **Plan**: `Engine::plan()` inspects the archive index (`ReadFormat`), runs safety checks (path traversal, reserved Windows names, overlapping spans), probes filesystem `truncate` and `free_space` (`Fs::self_test`), and simulates free space over time from the last entry backwards to compute `peak_needed`.
2. **Journal + Tail**: Before any bytes are truncated, Halfway writes `<archive>.halfway.tail` (saved index) and `<archive>.halfway` (append-only binary-framed journal with magic `HWJRNL01` and per-record CRC32).
3. **Reverse Extract Loop**: Entries are processed from last to first (`local_header_offset` descending):
   - Decode & verify CRC32 to a temp file (`.halfway-tmp-<id>`)
   - `fsync` temp file -> atomic rename into place -> `fsync` directory
   - Append `UnitDone` to `<archive>.halfway` + `fsync`
   - Truncate the archive to `unit.start_offset` + `fsync`
4. **Resume & Restore**:
   - `Engine::resume()` replays `<archive>.halfway`, truncates any trailing bytes left by a crash between journal and truncate, and finishes remaining units.
   - `Engine::restore()` truncates to `last_truncated_len` and appends a fresh Central Directory + EOCD for remaining entries so the archive is a standard `.zip` again.

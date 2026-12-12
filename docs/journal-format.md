# Journal Format (`HWJRNL01`)

- **Files**: `<archive>.halfway` (append-only record log) and `<archive>.halfway.tail` (saved index).
- **Header**: 8-byte magic `b"HWJRNL01"` + 4-byte little-endian `u32` version (`1`). Older builds refuse unknown versions.
- **Records**: `[len: u32 LE][crc32: u32 LE][json_payload: len bytes]`.
  - `Header`: `archive_path`, `output_dir`, `initial_archive_size`, `initial_index_offset`, `mode`, `collision`.
  - `UnitDone`: `unit_id`, `rel_path`, `archive_new_len`, `extracted_bytes`.
  - `Completed` / `Restored`.
- Partial or CRC-mismatched trailing records (from a crash mid-journal write) are ignored on `load_journal`.

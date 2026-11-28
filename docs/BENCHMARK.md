# Benchmarks (Early Measurement)

Measured locally on Windows 11 x64 (`D:\`, NTFS) using `target\release\fold.exe` (`scripts/benchmark.ps1`) against `bsdtar 3.8.9` (`libarchive 3.8.9`).

## Dataset

- **Source data**: `8 × 8 MB` (`64.00 MB` total) mixed binary files (~2:1 Deflate compressibility)
- **Archive size**: `32.04 MB` (`33,597,397` bytes)

## Results

| Operation | Tool / Mode | Elapsed Time | Peak Total Disk Used | Extra Disk Over Dataset | Notes |
|---|---|---:|---:|---:|---|
| **Compress** | **Fold (`--space-saver`)** | `1.20 s` | **64.01 MB** | **+0.01 MB** | Includes `fsync` + read-back verification |
| **Compress** | Normal (`--safe` / standard) | — | **96.04 MB** | `+32.04 MB` | Sources + full archive on disk simultaneously |
| **Extract** | **Fold (`--space-saver --fast`)** | `0.23 s` | **68.02 MB** | `+4.02 MB` | 2-entry lag window + 4 MiB group commit; archive ends at `0 B` |
| **Extract** | Normal (`bsdtar` / `libarchive`) | `0.07 s` | **96.04 MB** | `+32.04 MB` | Archive + all extracted files on disk simultaneously |

## Key Takeaways

- **Compression**: Peak total disk usage stayed essentially flat at **64.01 MB** (saving **32.03 MB** vs keeping both sources and the 32.04 MB archive).
- **Extraction**: Even with a 2-entry rollback lag window (`--fast`), Fold peaked at **68.02 MB** vs **96.04 MB** for `bsdtar` (and on incompressible/Stored archives such as media or `.iso`/`.pak` packs, normal tools hit **2.0×** while Fold remains near **1.0×** + largest single entry).
- **Throughput trade-off**: Fold is ~3× slower than `bsdtar` on this small 64 MB run due to SHA-256 verification and `fsync` durability guarantees.
- **Not yet benchmarked**: `7z.exe` and `WinRAR` were not installed on this test machine; `1 GB–10 GB` multi-gigabyte runs are tracked in [Issue #15](https://github.com/Arsh-Rana/fold/issues/15).

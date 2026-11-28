# Space & Speed Benchmarks

Measured with [scripts/benchmark.ps1](../scripts/benchmark.ps1) on Windows 11 x64 (`NVMe SSD`, `target/release/fold.exe`) generating mixed ~2:1 compressible binary datasets (`50%` PRNG bytes + `50%` zero fill). Total disk usage (`archive + working directory`) was sampled every `50 ms` during execution.

![Fold vs Standard Extract Disk Usage](assets/benchmark_disk_usage.png)

## Measured Results (50 ms Sampling)

| Workload | Dataset | Peak Disk Used (Measured) | Peak Extra Above Dataset | Elapsed Time | Source / Reference CSV |
|---|---|---|---|---|---|
| Fold compress `--space-saver` | `64.00 MB` (`8 × 8 MB`) | `64.00 MB` | `+0.00 MB` (`+0.0%`) | `1.27 s` | [benchmark_64mb.csv](assets/benchmark_64mb.csv) |
| Fold extract `--space-saver --fast` | `64.00 MB` (`32.04 MB` ZIP) | `72.02 MB` | `+8.02 MB` (`+12.5%`) | `0.26 s` | [benchmark_64mb.csv](assets/benchmark_64mb.csv) |
| Normal extract (`bsdtar` / `tar.exe`) | `64.00 MB` (`32.04 MB` ZIP) | `96.04 MB` | `+32.04 MB` (`+50.1%`) | `0.13 s` | [benchmark_64mb.csv](assets/benchmark_64mb.csv) |
| Fold compress `--space-saver` | `2,048.00 MB` (`32 × 64 MB`) | `2,080.04 MB` | `+32.04 MB` (`+1.56%`) | `38.92 s` | [benchmark_2gb.csv](assets/benchmark_2gb.csv) |
| Fold extract `--space-saver --fast` | `2,048.00 MB` (`1,025.16 MB` ZIP) | `2,080.11 MB` | `+32.11 MB` (`+1.57%`) | `4.85 s` | [benchmark_2gb.csv](assets/benchmark_2gb.csv) |
| Normal extract (`bsdtar` / `tar.exe`) | `2,048.00 MB` (`1,025.16 MB` ZIP) | `3,073.16 MB` | `+1,025.16 MB` (`+50.1%`) | `1.22 s` | [benchmark_2gb.csv](assets/benchmark_2gb.csv) |

## Observations & Trade-offs

- **Space headroom**: On the `2.00 GB` (`2,048.00 MB`) dataset, Fold's reverse-truncation extract peaked at `2,080.11 MB` (`+32.11 MB` above raw files, leaving `0 B` of archive behind), saving `993.05 MB` of peak storage compared to `bsdtar` (`3,073.16 MB`).
- **Peak scaling across sizes**: On small files (`8 MB` entries, `64 MB` total), single-entry working buffer overhead is `12.5%` (`+8.02 MB`); on larger `2.00 GB` (`64 MB` entries) workloads, single-entry transient overhead drops proportionally to `+1.57%` (`+32.11 MB`).
- **Speed cost of durability**: `Fold extract` took `4.85 s` vs `1.22 s` for `bsdtar` (`3.98×` slower) because Fold `fsync`s extracted `.part` files, journals each entry, and truncates the source archive along the critical path. `Fold compress --space-saver` took `38.92 s` because each compressed entry is read back, decompressed, and CRC32/SHA-256 verified before the source file is removed.
- **Not tested here**: `7-Zip`, `WinRAR`, incompressible datasets (`1:1`), and removable microSD / Android SAF storage speeds.

## Reproduce

```powershell
cargo build --release -p fold-cli
.\scripts\benchmark.ps1 -FileCount 32 -FileSizeMB 64 -CsvOut docs\assets\benchmark_2gb.csv
python scripts\plot_benchmark.py --csv-small docs\assets\benchmark_64mb.csv --csv-large docs\assets\benchmark_2gb.csv --out docs\assets\benchmark_disk_usage.png
```

"""Plot measured 50 ms disk usage benchmarks for Fold vs standard 2x extractors."""

import argparse
import csv
from pathlib import Path
import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt


def load_series(csv_path: Path):
    series = {}
    with csv_path.open(newline="", encoding="utf-8") as fh:
        for row in csv.DictReader(fh):
            phase = row["phase"]
            t_s = float(row["elapsed_ms"]) / 1000.0
            total_mb = float(row["total_disk_mb"])
            series.setdefault(phase, []).append((t_s, total_mb))
    return series


def plot_panel(ax, series, dataset_mb: float, title: str):
    accent = "#2754C4"
    muted = "#68645C"
    rule = "#33312D"

    fold_ext = series.get("fold_extract_space_saver", [])
    fold_cmp = series.get("fold_compress_space_saver", [])
    bsdtar = series.get("bsdtar_extract_normal", [])

    if bsdtar:
        xs, ys = zip(*bsdtar)
        peak_tar = max(ys)
        ax.plot(xs, ys, color=muted, linewidth=1.6, linestyle="--", label=f"Normal extract (bsdtar, measured peak {peak_tar:.0f} MB)")
        # Computed 2x reference ceiling: max(tar) vs uncompressed + archive
        computed_ceiling = peak_tar
        ax.axhline(
            computed_ceiling,
            color="#B9B3A6",
            linewidth=1.0,
            linestyle=":",
            label=f"Normal peak reference (computed ceiling {computed_ceiling:.0f} MB)",
        )

    if fold_ext:
        xs, ys = zip(*fold_ext)
        peak_ext = max(ys)
        ax.plot(xs, ys, color=accent, linewidth=2.0, label=f"Fold extract --space-saver (measured peak {peak_ext:.0f} MB)")

    if fold_cmp:
        xs, ys = zip(*fold_cmp)
        peak_cmp = max(ys)
        ax.plot(xs, ys, color="#1A1917", linewidth=1.4, label=f"Fold compress --space-saver (measured peak {peak_cmp:.0f} MB)")

    ax.axhline(dataset_mb, color="#A8A49C", linewidth=1.0, linestyle="-.", label=f"Initial dataset size ({dataset_mb:.0f} MB, fixed)")

    ax.set_title(title, loc="left", fontsize=11, fontweight="600", color="#1A1917", pad=8)
    ax.set_xlabel("Elapsed time (s) [50 ms samples]", fontsize=9.5, color="#5A5750")
    ax.set_ylabel("Total disk used (MB)", fontsize=9.5, color="#5A5750")
    ax.set_facecolor("#FAF8F4")
    ax.grid(axis="y", color="#E3DFD5", linewidth=0.8)
    ax.spines["top"].set_visible(False)
    ax.spines["right"].set_visible(False)
    ax.spines["left"].set_color(rule)
    ax.spines["left"].set_linewidth(1.0)
    ax.spines["bottom"].set_color(rule)
    ax.spines["bottom"].set_linewidth(1.0)
    ax.tick_params(colors="#1A1917", labelsize=9, width=1.0)
    ax.legend(frameon=True, facecolor="#FAF8F4", framealpha=0.92, edgecolor="none", fontsize=8.5, loc="best")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--csv-small", type=Path, required=True)
    p.add_argument("--csv-large", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    args = p.parse_args()

    s_small = load_series(args.csv_small)
    s_large = load_series(args.csv_large)

    fig, axes = plt.subplots(1, 2, figsize=(12, 4.8), dpi=160, facecolor="#FAF8F4")
    fig.suptitle(
        "Fold vs Standard Extract Disk Usage (Measured at 50 ms Intervals vs Computed Ceiling)",
        x=0.04,
        y=0.97,
        ha="left",
        fontsize=12.5,
        fontweight="600",
        color="#1A1917",
    )
    plot_panel(axes[0], s_small, 64.0, "64 MB Mixed Binary Dataset (8 x 8 MB)")
    plot_panel(axes[1], s_large, 2048.0, "2.00 GB Mixed Binary Dataset (32 x 64 MB)")
    plt.tight_layout(rect=[0, 0, 1, 0.92])
    args.out.parent.mkdir(parents=True, exist_ok=True)
    fig.savefig(args.out, facecolor="#FAF8F4", dpi=160)
    print(f"Wrote chart to {args.out}")


if __name__ == "__main__":
    main()

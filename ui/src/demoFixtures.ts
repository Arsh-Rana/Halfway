import {
  ArchiveOverview,
  FileRowState,
  JournalEntryMeta,
  Screen,
} from "./types";
import { useFoldStore } from "./store";

function buildEntries(count: number): JournalEntryMeta[] {
  const dirs = ["assets", "models", "textures", "audio", "src", "docs"];
  const exts = ["bin", "png", "json", "wav", "dat", "txt"];
  const out: JournalEntryMeta[] = new Array(count);
  let off = 0;
  for (let i = 0; i < count; i += 1) {
    const dir = dirs[i % dirs.length];
    const ext = exts[(i >> 2) % exts.length];
    const size = 4096 + ((i * 7919) % 262144);
    out[i] = {
      index: i,
      name: `${dir}/batch-${Math.floor(i / 250)}/file_${String(i).padStart(5, "0")}.${ext}`,
      header_offset: off,
      data_offset: off + 48,
      compressed_size: Math.floor(size * 0.72),
      uncompressed_size: size,
      crc32: (0x10000000 + i * 2654435761) >>> 0,
      compression_method: 8,
    };
    off += Math.floor(size * 0.72) + 48;
  }
  return out;
}

function buildOverview(entryCount: number): ArchiveOverview {
  const entries = buildEntries(entryCount);
  const archiveBytes = 3_120_000_000;
  const totalUncompressed = 5_840_000_000;
  return {
    format: "Zip",
    capabilities: {
      can_extract: true,
      can_create: true,
      space_free_strategy: "ReverseTruncate",
      requires_sandboxed_worker: false,
      security_warning: null,
      notes: "Native Rust reverse-truncation engine",
    },
    entries,
    dry_run: {
      file_count: entryCount,
      archive_bytes: archiveBytes,
      total_uncompressed: totalUncompressed,
      total_compressed: archiveBytes,
      unsafe_paths: [],
      space_needed_safe: totalUncompressed + archiveBytes,
      space_needed_space_saver: 2_820_000_000,
      needs_extra_free_bytes: 16_777_216,
      peak_bytes_space_saver: 3_136_777_216,
      peak_bytes_normal: 6_240_000_000,
      saves_bytes_vs_normal: 3_103_222_784,
      preflight_summary:
        "Needs 16.0 MB extra free, peak 2.92 GB vs 5.81 GB normal (saves 2.89 GB).",
    },
    space_saver_probe: {
      supported: true,
      free_before: 18_400_000_000,
      free_after_write: 18_395_800_000,
      free_after_truncate: 18_400_000_000,
      bytes_reclaimed: 4_194_304,
      reason: "ftruncate freed 4.00 MB cleanly on SAF destination.",
    },
  };
}

export function applyDemoFromQuery(): boolean {
  if (typeof window === "undefined") return false;
  const params = new URLSearchParams(window.location.search);
  const demo = params.get("demo") as (Screen | "progress50k") | null;
  if (!demo) return false;

  const themeParam = params.get("theme");
  const s = useFoldStore.getState();

  if (themeParam === "light" || themeParam === "dark") {
    s.setThemePreference(themeParam);
  }

  if (demo === "home") {
    s.clearDropped();
    s.setScreen("home", false);
    return true;
  }

  if (demo === "settings") {
    s.setScreen("settings", false);
    return true;
  }

  if (demo === "preflight") {
    const ov = buildOverview(1_204);
    s.setArchivePath("content://downloads/dataset-2026.zip");
    s.setDestDir("content://tree/primary:Extracted/dataset");
    s.setOverview(ov);
    s.setMode("SpaceSaver");
    s.setStatusMessage(ov.dry_run!.preflight_summary);
    s.setScreen("preflight", false);
    return true;
  }

  if (demo === "progress" || demo === "progress50k") {
    const count = demo === "progress50k" ? 50_000 : 1_204;
    const ov = buildOverview(count);
    const doneCount = demo === "progress50k" ? 21_400 : 482;
    const statuses: Record<number, FileRowState> = {};
    for (let i = 0; i < doneCount; i += 1) {
      statuses[i] = i === 12 ? { status: "failed", reason: "CRC32 mismatch, expected CBF43926" } : { status: "done" };
    }
    statuses[doneCount] = { status: "verifying" };
    statuses[doneCount + 1] = { status: "decoding" };

    useFoldStore.setState({
      screen: "progress",
      archivePath: "content://downloads/dataset-2026.zip",
      destDir: "content://tree/primary:Extracted/dataset",
      direction: "extract",
      mode: "SpaceSaver",
      overview: ov,
      selectedIndices: new Set(ov.entries.map((e) => e.index)),
      fileStatuses: statuses,
      isRunning: true,
      journalSeq: doneCount + 2,
      progress: {
        done: doneCount,
        total: count,
        bytes_freed: 1_240_000_000,
        bytes_left: 1_880_000_000,
        bytes_processed: 2_310_000_000,
        peak_extra_bytes: 16_777_216,
        current_file: ov.entries[doneCount]?.name ?? "",
        entry_index: doneCount,
        file_status: "verifying",
        journal_seq: doneCount + 2,
      },
      statusMessage: `Extracting in Space-saver mode (${count.toLocaleString()} entries)...`,
    });
    return true;
  }

  if (demo === "resume") {
    s.setStartupRecovery({
      archive_path: "content://downloads/dataset-2026.zip",
      archive_name: "dataset-2026.zip",
      target_dir: "content://tree/primary:Extracted/dataset",
      journal_path: "/data/user/0/app.fold.archiver/files/journals/dataset-2026.fold-journal",
      direction: "extract",
      completed_count: 812,
      remaining_count: 392,
      bytes_freed: 2_140_000_000,
      last_record_epoch_ms: Date.UTC(2026, 10, 28, 17, 40, 0),
      last_record_seq: 814,
      pause_reason: null,
      report: {
        state: { InProgress: { direction: "extract", completed: 812, total: 1204 } },
        direction: "extract",
        completed_items: ["assets/mesh_01.bin", "assets/mesh_02.bin"],
        remaining_items: ["textures/diffuse_01.png", "textures/normal_01.png"],
        bytes_preserved: 2_140_000_000,
        plain_language_summary:
          "Interrupted extract: 812 of 1,204 file(s) (1.99 GB) are safely extracted on disk (assets/mesh_01.bin, assets/mesh_02.bin (+810 more)). 392 remaining file(s) (textures/diffuse_01.png, textures/normal_01.png (+390 more)) are still intact inside the archive.",
      },
    });
    s.setStatusMessage("Interrupted extract found in journal.");
    s.setScreen("resume", false);
    return true;
  }

  if (demo === "done") {
    s.setLastSummary({
      direction: "extract",
      count: 1_204,
      total: 1_204,
      bytesFreed: 3_120_000_000,
      bytesProcessed: 5_840_000_000,
      duplicatesLinked: 46,
      cancelled: false,
      archiveName: "dataset-2026.zip",
      targetPath: "content://tree/primary:Extracted/dataset",
    });
    s.setStatusMessage("Extracted 1,204 files. Freed 2.91 GB.");
    s.setScreen("done", false);
    return true;
  }

  return false;
}

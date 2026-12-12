export type Screen = "home" | "plan" | "running" | "done" | "settings";
export type ExtractMode = "InPlace" | "KeepArchive";
export type CollisionPolicy = "Refuse" | "Replace" | "Skip" | "KeepBoth";
export type ThemeMode = "system" | "dark" | "light";

export interface Plan {
  format: string;
  fits: boolean;
  in_place_supported: boolean;
  mode: ExtractMode;
  entry_count: number;
  archive_bytes: number;
  total_uncompressed_bytes: number;
  peak_needed: number;
  available: number;
  keep_free_margin: number;
  largest_unit: number;
  steps_count: number;
  warnings: string[];
  reason: string | null;
}

export interface ProgressEvent {
  units_done: number;
  units_total: number;
  archive_remaining_bytes: number;
  extracted_bytes: number;
  total_uncompressed_bytes: number;
  current_path: string;
  crossed_halfway: boolean;
}

export interface RunSummary {
  units_extracted: number;
  units_skipped: number;
  bytes_extracted: number;
  bytes_freed: number;
  paused: boolean;
  completed: boolean;
}

export interface RestoreSummary {
  remaining_entries: number;
  restored_archive_size: number;
}

export interface Capabilities {
  platform: string;
  truncate_ok: boolean;
  free_space_ok: boolean;
  punch_hole_supported: boolean;
  available_bytes: number;
  details: string;
  version: string;
}

export interface RecentItem {
  archivePath: string;
  outputDir: string;
  status: "done" | "paused" | "restored";
  timestamp: number;
}

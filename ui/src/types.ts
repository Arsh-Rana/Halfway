export type OperationMode = "Safe" | "SpaceSaver" | "MoveOnFinish";
export type Direction = "extract" | "compress";
export type ThemePreference = "system" | "dark" | "light";
export type Screen = "home" | "preflight" | "progress" | "resume" | "done" | "settings";
export type FileStatus = "waiting" | "decoding" | "verifying" | "done" | "failed";

export interface JobDoneSummary {
  direction: Direction;
  count: number;
  total: number;
  bytesFreed: number;
  bytesProcessed: number;
  duplicatesLinked: number;
  cancelled: boolean;
  archiveName: string;
  targetPath: string;
}

export interface FileRowState {
  status: FileStatus;
  reason?: string;
}

export interface JournalEntryMeta {
  index: number;
  name: string;
  header_offset: number;
  data_offset: number;
  compressed_size: number;
  uncompressed_size: number;
  crc32: number;
  compression_method: number;
}

export interface ProgressEvent {
  done: number;
  total: number;
  bytes_freed: number;
  bytes_left: number;
  bytes_processed: number;
  peak_extra_bytes: number;
  current_file: string;
  entry_index?: number | null;
  file_status?: FileStatus | null;
  failure_reason?: string | null;
  journal_seq?: number | null;
}

export interface DryRunReport {
  file_count: number;
  archive_bytes: number;
  total_uncompressed: number;
  total_compressed: number;
  unsafe_paths: string[];
  space_needed_safe: number;
  space_needed_space_saver: number;
  needs_extra_free_bytes: number;
  peak_bytes_space_saver: number;
  peak_bytes_normal: number;
  saves_bytes_vs_normal: number;
  preflight_summary: string;
}

export interface FormatCapabilities {
  can_extract: boolean;
  can_create: boolean;
  space_free_strategy: string;
  requires_sandboxed_worker: boolean;
  security_warning: string | null;
  notes: string;
}

export interface SpaceSaverProbeResult {
  supported: boolean;
  free_before: number;
  free_after_write: number;
  free_after_truncate: number;
  bytes_reclaimed: number;
  reason: string;
}

export interface ArchiveOverview {
  format: string;
  capabilities: FormatCapabilities;
  entries: JournalEntryMeta[];
  dry_run: DryRunReport | null;
  space_saver_probe?: SpaceSaverProbeResult | null;
}

export interface DroppedItemInfo {
  path: string;
  name: string;
  kind: "archive" | "directory" | "file";
  detected_type: string;
  size: number;
  accepted: boolean;
  rejection_reason: string | null;
}

export interface CompressDryRunInfo {
  file_count: number;
  total_source_bytes: number;
  peak_bytes_space_saver: number;
  peak_bytes_normal: number;
  summary: string;
}

export interface DropInspectionResult {
  items: DroppedItemInfo[];
  suggested_direction: Direction;
  overview: ArchiveOverview | null;
  compress_dry_run: CompressDryRunInfo | null;
  space_saver_probe: SpaceSaverProbeResult | null;
}

export type RecoveryState =
  | "Fresh"
  | "Finished"
  | { InProgress: { direction: string; completed: number; total: number } };

export interface RecoveryReport {
  state: RecoveryState;
  direction: string;
  completed_items: string[];
  remaining_items: string[];
  bytes_preserved: number;
  plain_language_summary: string;
}

export interface StartupRecoveryInfo {
  archive_path: string;
  archive_name: string;
  target_dir: string;
  journal_path: string;
  direction: string;
  completed_count: number;
  remaining_count: number;
  bytes_freed: number;
  last_record_epoch_ms: number | null;
  last_record_seq: number | null;
  pause_reason?: string | null;
  report: RecoveryReport;
}

export interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  tag_name: string;
  update_available: boolean;
  platform: string;
  asset_name: string | null;
  asset_url: string | null;
  asset_size_bytes: number | null;
  release_url: string | null;
  release_notes: string | null;
}

export type UpdateStatus =
  | "idle"
  | "checking"
  | "available"
  | "up_to_date"
  | "installing"
  | "error";

export interface ProfileSettings {
  theme: ThemePreference;
  default_mode: OperationMode;
  enable_dedup: boolean;
  use_recycle_bin: boolean;
  auto_check_updates: boolean;
}

export interface RecentItem {
  path: string;
  name: string;
  direction: string;
  bytes_saved: number;
  timestamp_ms: number;
}

export interface Profile {
  id: string;
  name: string;
  color: string;
  avatar: string;
  created_at_ms: number;
  settings: ProfileSettings;
  recent_files: RecentItem[];
}

export interface ProfileCatalog {
  active_profile_id: string;
  profiles: Profile[];
}

export interface JobRecord {
  job_id: string;
  profile_id: string;
  direction: string;
  source_path: string;
  target_path: string;
  status: string;
  done: number;
  total: number;
  bytes_freed: number;
  error: string | null;
  updated_at_ms: number;
}

export type OperationMode = "Safe" | "SpaceSaver" | "MoveOnFinish";
export type Direction = "extract" | "compress";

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
  bytes_remaining: number;
  current_file: string;
}

export interface DryRunReport {
  file_count: number;
  total_uncompressed: number;
  total_compressed: number;
  unsafe_paths: string[];
  space_needed_safe: number;
  space_needed_space_saver: number;
}

export interface FormatCapabilities {
  can_extract: boolean;
  can_create: boolean;
  space_free_strategy: string;
  requires_sandboxed_worker: boolean;
  security_warning: string | null;
  notes: string;
}

export interface ArchiveOverview {
  format: string;
  capabilities: FormatCapabilities;
  entries: JournalEntryMeta[];
  dry_run: DryRunReport | null;
}

export type RecoveryState =
  | "Fresh"
  | "Finished"
  | { InProgress: { direction: string; completed: number; total: number } };

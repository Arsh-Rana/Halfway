use crate::safety::SafetyPolicy;
use serde::{Deserialize, Serialize};
use storage::SpaceSaverProbeResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OperationMode {
    /// Archive is never modified (extract) / Sources are never deleted (compress).
    #[default]
    Safe,
    /// Archive shrinks as files are verified (extract) / Sources deleted after verified inside archive (compress).
    SpaceSaver,
    /// Archive deleted only after everything is extracted and verified / Sources deleted only after full archive finalized.
    MoveOnFinish,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractOptions {
    pub mode: OperationMode,
    pub policy: SafetyPolicy,
    pub enable_dedup: bool,
    /// Flush journal + storage truncate every `group_commit_bytes` (0 = sync every entry).
    pub group_commit_bytes: u64,
    /// Number of verified entries kept un-truncated behind the head so a bad entry rolls back cleanly.
    pub lag_window_entries: usize,
    /// Max entries to read & decode concurrently before committing strictly in reverse offset order.
    pub parallel_decode_batch: usize,
    /// Emit intermediate `Decoding` / `Verifying` progress events before entry completion.
    pub emit_stage_events: bool,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            mode: OperationMode::Safe,
            policy: SafetyPolicy::default(),
            enable_dedup: false,
            group_commit_bytes: 0,
            lag_window_entries: 0,
            parallel_decode_batch: 1,
            emit_stage_events: false,
        }
    }
}

impl ExtractOptions {
    pub fn fast(mode: OperationMode) -> Self {
        Self {
            mode,
            policy: SafetyPolicy::default(),
            enable_dedup: false,
            group_commit_bytes: 4 * 1024 * 1024, // 4 MiB group commit
            lag_window_entries: 2,               // 2-entry rollback lag window
            parallel_decode_batch: 4,            // 4-way parallel decode
            emit_stage_events: false,
        }
    }
}

/// Checks probe results before enabling Space-saver: disables Space-saver and falls back to Safe
/// on CoW snapshot volumes or providers that fail to reclaim free space on truncate.
pub fn enforce_probe_for_mode(
    requested: OperationMode,
    probe: &SpaceSaverProbeResult,
) -> (OperationMode, Option<String>) {
    if requested == OperationMode::SpaceSaver && !probe.supported {
        (OperationMode::Safe, Some(probe.reason.clone()))
    } else {
        (requested, None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DeletePolicy {
    #[default]
    PermanentDelete,
    RecycleBin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    #[default]
    Waiting,
    Decoding,
    Verifying,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub done: usize,
    pub total: usize,
    pub bytes_freed: u64,
    /// For extract: bytes left in archive; for compress: bytes of sources left.
    pub bytes_left: u64,
    /// Bytes extracted to destination (extract) or packed into archive (compress) so far.
    pub bytes_processed: u64,
    /// Peak extra disk bytes over initial dataset/archive observed so far.
    pub peak_extra_bytes: u64,
    pub current_file: String,
    #[serde(default)]
    pub entry_index: Option<usize>,
    #[serde(default)]
    pub file_status: Option<FileStatus>,
    #[serde(default)]
    pub failure_reason: Option<String>,
    #[serde(default)]
    pub journal_seq: Option<u64>,
}

pub(crate) fn format_failure_reason(err: &crate::EngineError) -> String {
    match err {
        crate::EngineError::Storage(storage::StorageError::CrcMismatch {
            expected_crc, ..
        }) => {
            format!("CRC32 mismatch, expected {expected_crc:08X}")
        }
        crate::EngineError::Storage(storage::StorageError::Sha256Mismatch { .. }) => {
            "SHA-256 mismatch".to_string()
        }
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DryRunReport {
    pub file_count: usize,
    pub archive_bytes: u64,
    pub total_uncompressed: u64,
    pub total_compressed: u64,
    pub unsafe_paths: Vec<String>,
    pub space_needed_safe: u64,
    pub space_needed_space_saver: u64,
    pub needs_extra_free_bytes: u64,
    pub peak_bytes_space_saver: u64,
    pub peak_bytes_normal: u64,
    pub saves_bytes_vs_normal: u64,
    pub preflight_summary: String,
}

pub fn format_human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryState {
    Fresh,
    InProgress {
        direction: String,
        completed: usize,
        total: usize,
    },
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub state: RecoveryState,
    pub direction: String,
    pub completed_items: Vec<String>,
    pub remaining_items: Vec<String>,
    pub bytes_preserved: u64,
    pub plain_language_summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractSummary {
    pub extracted_count: usize,
    pub total_entries: usize,
    pub bytes_extracted: u64,
    pub bytes_freed: u64,
    pub cancelled: bool,
    pub duplicates_linked: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressSummary {
    pub packed_count: usize,
    pub total_sources: usize,
    pub archive_bytes: u64,
    pub bytes_freed: u64,
    pub cancelled: bool,
}

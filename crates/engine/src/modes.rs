use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DeletePolicy {
    #[default]
    PermanentDelete,
    RecycleBin,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub done: usize,
    pub total: usize,
    pub bytes_freed: u64,
    /// For extract: bytes remaining in archive; for compress: bytes of sources remaining.
    pub bytes_remaining: u64,
    pub current_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DryRunReport {
    pub file_count: usize,
    pub total_uncompressed: u64,
    pub total_compressed: u64,
    pub unsafe_paths: Vec<String>,
    pub space_needed_safe: u64,
    pub space_needed_space_saver: u64,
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

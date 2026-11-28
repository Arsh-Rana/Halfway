use crate::error::EngineError;
use crate::modes::OperationMode;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JobKind {
    Extract {
        archive_path: String,
        dest_dir: String,
    },
    Compress {
        source_dir: String,
        archive_path: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJob {
    pub id: String,
    pub kind: JobKind,
    pub mode: OperationMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJobOutcome {
    pub id: String,
    pub success: bool,
    pub error: Option<String>,
    pub bytes_freed: u64,
}

/// Runs a batch queue where one job failing never stops subsequent jobs.
pub fn run_batch_queue<F>(jobs: &[BatchJob], mut executor: F) -> Vec<BatchJobOutcome>
where
    F: FnMut(&BatchJob) -> Result<u64, EngineError>,
{
    let mut outcomes = Vec::with_capacity(jobs.len());
    for job in jobs {
        match executor(job) {
            Ok(freed) => outcomes.push(BatchJobOutcome {
                id: job.id.clone(),
                success: true,
                error: None,
                bytes_freed: freed,
            }),
            Err(e) => outcomes.push(BatchJobOutcome {
                id: job.id.clone(),
                success: false,
                error: Some(e.to_string()),
                bytes_freed: 0,
            }),
        }
    }
    outcomes
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageAdvice {
    pub recommended_mode: OperationMode,
    pub reason: String,
    pub free_bytes: u64,
    pub safe_needed_bytes: u64,
    pub space_saver_needed_bytes: u64,
}

/// Suggests SpaceSaver when free disk space is insufficient for Safe mode.
pub fn advise_operation_mode(
    free_bytes: u64,
    archive_or_source_bytes: u64,
    uncompressed_or_estimated_bytes: u64,
) -> StorageAdvice {
    let safe_needed = archive_or_source_bytes + uncompressed_or_estimated_bytes;
    // SpaceSaver only needs the max of archive vs output plus headroom for largest single entry
    let space_saver_needed = archive_or_source_bytes.max(uncompressed_or_estimated_bytes);

    if free_bytes >= safe_needed {
        StorageAdvice {
            recommended_mode: OperationMode::Safe,
            reason: "Enough free disk space for non-destructive Safe mode.".into(),
            free_bytes,
            safe_needed_bytes: safe_needed,
            space_saver_needed_bytes: space_saver_needed,
        }
    } else if free_bytes >= space_saver_needed {
        StorageAdvice {
            recommended_mode: OperationMode::SpaceSaver,
            reason: "Low disk space: Safe mode would run out of space; Space-saver recommended."
                .into(),
            free_bytes,
            safe_needed_bytes: safe_needed,
            space_saver_needed_bytes: space_saver_needed,
        }
    } else {
        StorageAdvice {
            recommended_mode: OperationMode::SpaceSaver,
            reason: "Critical disk space: even Space-saver may run low depending on largest file."
                .into(),
            free_bytes,
            safe_needed_bytes: safe_needed,
            space_saver_needed_bytes: space_saver_needed,
        }
    }
}

/// OS Keystore abstraction (Windows Credential Manager / Android Keystore).
/// Fold never implements its own on-disk crypto password storage.
pub trait PasswordStore: Send + Sync {
    fn save_password(&mut self, archive_key: &str, password: &str) -> Result<(), EngineError>;
    fn get_password(&self, archive_key: &str) -> Result<Option<String>, EngineError>;
    fn delete_password(&mut self, archive_key: &str) -> Result<(), EngineError>;
}

#[derive(Default)]
pub struct InMemoryPasswordStore {
    entries: std::collections::HashMap<String, String>,
}

impl PasswordStore for InMemoryPasswordStore {
    fn save_password(&mut self, archive_key: &str, password: &str) -> Result<(), EngineError> {
        self.entries
            .insert(archive_key.to_string(), password.to_string());
        Ok(())
    }

    fn get_password(&self, archive_key: &str) -> Result<Option<String>, EngineError> {
        Ok(self.entries.get(archive_key).cloned())
    }

    fn delete_password(&mut self, archive_key: &str) -> Result<(), EngineError> {
        self.entries.remove(archive_key);
        Ok(())
    }
}

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum WorkerError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Protocol serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Sandboxed path violation: {0}")]
    SandboxViolation(String),

    #[error("Worker execution failed: {0}")]
    ExecutionFailed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerSandboxPolicy {
    pub allowed_archive: PathBuf,
    pub allowed_dest_dir: PathBuf,
    pub allow_network: bool, // Always false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd")]
pub enum WorkerRequest {
    ListEntries {
        archive_path: PathBuf,
        format: String,
    },
    ExtractEntry {
        archive_path: PathBuf,
        dest_dir: PathBuf,
        entry_name: String,
        format: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerEntryInfo {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
    pub supported: bool,
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum WorkerResponse {
    Entries {
        entries: Vec<WorkerEntryInfo>,
    },
    Extracted {
        entry_name: String,
        bytes_written: u64,
    },
    Error {
        message: String,
    },
}

/// Validates that a worker request stays strictly inside its sandboxed archive and destination.
pub fn validate_worker_request(
    req: &WorkerRequest,
    policy: &WorkerSandboxPolicy,
) -> Result<(), WorkerError> {
    if policy.allow_network {
        return Err(WorkerError::SandboxViolation(
            "Network access is strictly forbidden in worker".into(),
        ));
    }

    match req {
        WorkerRequest::ListEntries { archive_path, .. } => {
            if archive_path != &policy.allowed_archive {
                return Err(WorkerError::SandboxViolation(format!(
                    "Archive {:?} outside allowed sandbox {:?}",
                    archive_path, policy.allowed_archive
                )));
            }
        }
        WorkerRequest::ExtractEntry {
            archive_path,
            dest_dir,
            entry_name,
            ..
        } => {
            if archive_path != &policy.allowed_archive {
                return Err(WorkerError::SandboxViolation(
                    "Archive path outside sandbox".into(),
                ));
            }
            if dest_dir != &policy.allowed_dest_dir {
                return Err(WorkerError::SandboxViolation(
                    "Dest dir outside sandbox".into(),
                ));
            }
            if entry_name.contains("..")
                || entry_name.starts_with('/')
                || entry_name.starts_with('\\')
            {
                return Err(WorkerError::SandboxViolation(format!(
                    "Unsafe entry name rejected by worker: {}",
                    entry_name
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_worker_sandbox_enforces_paths_and_no_network() {
        let policy = WorkerSandboxPolicy {
            allowed_archive: PathBuf::from("/tmp/test.rar"),
            allowed_dest_dir: PathBuf::from("/tmp/out"),
            allow_network: false,
        };

        let ok_req = WorkerRequest::ExtractEntry {
            archive_path: PathBuf::from("/tmp/test.rar"),
            dest_dir: PathBuf::from("/tmp/out"),
            entry_name: "safe.txt".into(),
            format: "rar".into(),
        };
        assert!(validate_worker_request(&ok_req, &policy).is_ok());

        let bad_archive = WorkerRequest::ListEntries {
            archive_path: PathBuf::from("/etc/shadow"),
            format: "rar".into(),
        };
        assert!(validate_worker_request(&bad_archive, &policy).is_err());

        let bad_entry = WorkerRequest::ExtractEntry {
            archive_path: PathBuf::from("/tmp/test.rar"),
            dest_dir: PathBuf::from("/tmp/out"),
            entry_name: "../../evil.exe".into(),
            format: "rar".into(),
        };
        assert!(validate_worker_request(&bad_entry, &policy).is_err());
    }
}

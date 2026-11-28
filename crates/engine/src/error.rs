use storage::StorageError;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum EngineError {
    #[error("Storage error: {0}")]
    Storage(#[from] StorageError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid or corrupt archive: {0}")]
    InvalidArchive(String),

    #[error("Unsupported archive format: {0}")]
    UnsupportedFormat(String),

    #[error("Unsupported compression method {0}")]
    UnsupportedMethod(u16),

    #[error("Unsafe path rejected: {0}")]
    UnsafePath(String),

    #[error("Zip bomb limit exceeded: {0}")]
    ZipBomb(String),

    #[error("Operation cancelled by user")]
    Cancelled,

    #[error("Password required for encrypted archive")]
    PasswordRequired,

    #[error("Incorrect password")]
    WrongPassword,

    #[error("No active journal found for resume")]
    NoJournal,
}

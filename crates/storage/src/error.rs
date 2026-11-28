use std::path::PathBuf;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Simulated crash triggered (power loss simulation)")]
    SimulatedCrash,

    #[error("Path traversal / Zip-slip detected: {0}")]
    ZipSlip(String),

    #[error("Reserved Windows filename: {0}")]
    ReservedName(String),

    #[error("Illegal filename characters: {0}")]
    IllegalChars(String),

    #[error("Checksum mismatch: expected CRC 0x{expected_crc:08X}, got 0x{actual_crc:08X}")]
    CrcMismatch { expected_crc: u32, actual_crc: u32 },

    #[error("SHA-256 mismatch for path {path:?}")]
    Sha256Mismatch { path: PathBuf },

    #[error("Archive size mismatch or unexpected EOF at offset {offset}")]
    UnexpectedEof { offset: u64 },

    #[error("Operation unsupported on this platform or storage: {0}")]
    Unsupported(String),

    #[error("Journal corrupted or invalid: {0}")]
    CorruptJournal(String),

    #[error("Zip bomb detected: {0}")]
    ZipBomb(String),

    #[error("Generic storage error: {0}")]
    Other(String),
}

//! Read-only archive format readers for Halfway.
//!
//! Each format implements `ReadFormat`. There is no archive creation or write path.

pub mod zip;

use std::fs::File;
use std::io;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FormatError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Corrupt or invalid archive: {0}")]
    Corruption(String),
    #[error("Unsupported compression method {0}")]
    UnsupportedMethod(u16),
    #[error("Encrypted archives are not supported in M1")]
    EncryptedUnsupported,
    #[error("Unknown or unsupported archive format")]
    UnknownFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FreeGranularity {
    ReverseTruncate,
    ForwardHolePunch,
    WholeFileOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArchiveEntry {
    pub id: u64,
    pub path: String,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
    pub method: u16,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub unix_mode: u32,
    pub local_header_offset: u64,
    pub data_offset: u64,
    pub span_len: u64,
    /// Raw Central Directory record bytes for this entry (used by journal tail & restore).
    pub raw_cd_record: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExtractUnit {
    pub unit_id: u64,
    pub entry: ArchiveEntry,
    pub start_offset: u64,
    pub end_offset: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeCheck {
    pub bytes_written: u64,
    pub crc32_computed: u32,
    pub crc32_expected: u32,
}

pub trait ReadFormat: Send + Sync {
    fn format_name(&self) -> &'static str;
    fn archive_size(&self) -> u64;
    fn free_granularity(&self) -> FreeGranularity;
    fn entry_count(&self) -> u64;
    fn index_offset(&self) -> u64;
    fn units(&self) -> &[ExtractUnit];

    fn decode_unit(
        &self,
        file: &mut File,
        unit: &ExtractUnit,
        password: Option<&[u8]>,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<DecodeCheck, FormatError>;
}

pub fn open_format(path: &Path) -> Result<Box<dyn ReadFormat>, FormatError> {
    let mut f = File::open(path)?;
    if zip::ZipFormat::looks_like_zip(&mut f)? {
        let z = zip::ZipFormat::open(path)?;
        return Ok(Box::new(z));
    }
    Err(FormatError::UnknownFormat)
}

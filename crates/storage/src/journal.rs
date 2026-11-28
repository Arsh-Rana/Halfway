use crate::error::StorageError;
use crc32fast::Hasher;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntryMeta {
    pub index: usize,
    pub name: String,
    pub header_offset: u64,
    pub data_offset: u64,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
    pub sha256: Option<[u8; 32]>,
    pub compression_method: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileInfo {
    pub rel_path: String,
    pub size: u64,
    pub crc32: u32,
    pub sha256: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum JournalRecord {
    ExtractHeader {
        original_archive_len: u64,
        entries: Vec<JournalEntryMeta>,
    },
    BeginExtract,
    ExtractDone {
        entry_index: usize,
        name: String,
        offset: u64,
        truncated_to: u64,
    },
    CompressHeader {
        sources: Vec<SourceFileInfo>,
    },
    BeginCompress,
    CompressPacked {
        file_index: usize,
        rel_path: String,
        archive_offset: u64,
        compressed_size: u64,
        crc32: u32,
        sha256: [u8; 32],
    },
    Finished,
}

/// Hardened journal envelope with monotonic sequence number and per-record CRC32.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEnvelope {
    pub seq: u64,
    pub crc32: u32,
    pub record: JournalRecord,
}

impl JournalEnvelope {
    pub fn compute_crc(seq: u64, record: &JournalRecord) -> Result<u32, StorageError> {
        let payload = serde_json::to_vec(record)?;
        let mut hasher = Hasher::new();
        hasher.update(&seq.to_le_bytes());
        hasher.update(&payload);
        Ok(hasher.finalize())
    }

    pub fn new(seq: u64, record: JournalRecord) -> Result<Self, StorageError> {
        let crc32 = Self::compute_crc(seq, &record)?;
        Ok(Self { seq, crc32, record })
    }

    pub fn verify(&self, expected_seq: u64) -> Result<(), StorageError> {
        if self.seq != expected_seq {
            return Err(StorageError::CorruptJournal(format!(
                "Sequence mismatch: expected {}, got {}",
                expected_seq, self.seq
            )));
        }
        let actual_crc = Self::compute_crc(self.seq, &self.record)?;
        if actual_crc != self.crc32 {
            return Err(StorageError::CorruptJournal(format!(
                "Journal record #{} CRC32 mismatch: expected 0x{:08X}, got 0x{:08X}",
                self.seq, self.crc32, actual_crc
            )));
        }
        Ok(())
    }
}

/// Parses and verifies every line of a serialized journal copy.
pub fn parse_and_verify_lines(lines: &[String]) -> Result<Vec<JournalEnvelope>, StorageError> {
    let mut out = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let env: JournalEnvelope = serde_json::from_str(trimmed)
            .map_err(|e| StorageError::CorruptJournal(format!("Line parse error: {}", e)))?;
        env.verify(out.len() as u64)?;
        out.push(env);
    }
    Ok(out)
}

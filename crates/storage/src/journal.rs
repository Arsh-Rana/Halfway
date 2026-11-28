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

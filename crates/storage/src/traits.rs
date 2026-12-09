use crate::error::StorageError;
use crate::journal::{JournalRecord, SourceFileInfo};
use std::path::Path;

pub trait Storage: Send {
    fn len(&self) -> Result<u64, StorageError>;
    fn is_empty(&self) -> Result<bool, StorageError> {
        Ok(self.len()? == 0)
    }
    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError>;
    fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError>;
    fn truncate(&mut self, len: u64) -> Result<(), StorageError>;
    fn sync(&mut self) -> Result<(), StorageError>;
    fn punch_hole(&mut self, _offset: u64, _len: u64) -> Result<(), StorageError> {
        Err(StorageError::Unsupported(
            "Hole punching not supported by this storage provider".into(),
        ))
    }
}

pub trait Output: Send {
    fn write_file_atomic(
        &mut self,
        rel_path: &Path,
        data: &[u8],
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<(), StorageError>;

    fn write_file_stream(
        &mut self,
        rel_path: &Path,
        reader: &mut dyn std::io::Read,
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<u64, StorageError> {
        let mut data = Vec::new();
        reader.read_to_end(&mut data)?;
        self.write_file_atomic(rel_path, &data, expected_crc, expected_sha256)?;
        Ok(data.len() as u64)
    }

    fn file_exists(&self, rel_path: &Path) -> bool;
    fn delete_file(&mut self, rel_path: &Path) -> Result<(), StorageError>;
    fn hard_link(&mut self, src: &Path, dst: &Path) -> Result<(), StorageError>;
    fn read_file(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError>;
    fn list_files(&self) -> Vec<String>;
}

pub trait Journal: Send {
    fn append(&mut self, record: &JournalRecord) -> Result<(), StorageError>;
    fn read_records(&self) -> Result<Vec<JournalRecord>, StorageError>;
    fn clear(&mut self) -> Result<(), StorageError>;
    fn last_synced_record(&self) -> Option<u64> {
        None
    }
}

pub trait SourceManager: Send {
    fn list_sources(&self) -> Result<Vec<SourceFileInfo>, StorageError>;
    fn read_source(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError>;

    fn open_source_reader(
        &self,
        rel_path: &Path,
    ) -> Result<Box<dyn std::io::Read + Send>, StorageError> {
        self.read_source(rel_path)
            .map(|v| Box::new(std::io::Cursor::new(v)) as Box<dyn std::io::Read + Send>)
    }
    fn delete_source(&mut self, rel_path: &Path) -> Result<(), StorageError>;
    fn recycle_source(&mut self, rel_path: &Path) -> Result<(), StorageError>;
    fn source_exists(&self, rel_path: &Path) -> bool;
}

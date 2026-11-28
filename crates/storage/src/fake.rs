use crc32fast::Hasher;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::error::StorageError;
use crate::journal::{parse_and_verify_lines, JournalEnvelope, JournalRecord, SourceFileInfo};
use crate::traits::{Journal, Output, SourceManager, Storage};

#[derive(Debug, Clone, Default)]
struct CrashInner {
    budget: Option<usize>,
    total_ops: usize,
    crashed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct CrashController {
    inner: Arc<Mutex<CrashInner>>,
}

impl CrashController {
    pub fn new(budget: Option<usize>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CrashInner {
                budget,
                total_ops: 0,
                crashed: false,
            })),
        }
    }

    pub fn set_budget(&self, budget: Option<usize>) {
        let mut guard = self.inner.lock().unwrap();
        guard.budget = budget;
        guard.crashed = false;
    }

    pub fn total_ops(&self) -> usize {
        self.inner.lock().unwrap().total_ops
    }

    pub fn is_crashed(&self) -> bool {
        self.inner.lock().unwrap().crashed
    }

    pub fn check_op(&self) -> Result<(), StorageError> {
        let mut guard = self.inner.lock().unwrap();
        guard.total_ops += 1;
        if let Some(b) = guard.budget {
            if b == 0 {
                guard.crashed = true;
                return Err(StorageError::SimulatedCrash);
            }
            guard.budget = Some(b - 1);
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FakeStorage {
    data: Arc<Mutex<Vec<u8>>>,
    synced_len: Arc<Mutex<usize>>,
    controller: CrashController,
}

impl FakeStorage {
    pub fn new(initial: Vec<u8>, controller: CrashController) -> Self {
        let len = initial.len();
        Self {
            data: Arc::new(Mutex::new(initial)),
            synced_len: Arc::new(Mutex::new(len)),
            controller,
        }
    }

    pub fn get_data(&self) -> Vec<u8> {
        self.data.lock().unwrap().clone()
    }
}

impl Storage for FakeStorage {
    fn len(&self) -> Result<u64, StorageError> {
        self.controller.check_op()?;
        Ok(self.data.lock().unwrap().len() as u64)
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
        self.controller.check_op()?;
        let data = self.data.lock().unwrap();
        let off = offset as usize;
        if off >= data.len() {
            return Ok(0);
        }
        let available = data.len() - off;
        let to_read = buf.len().min(available);
        buf[..to_read].copy_from_slice(&data[off..off + to_read]);
        Ok(to_read)
    }

    fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError> {
        self.controller.check_op()?;
        let mut data = self.data.lock().unwrap();
        let off = offset as usize;
        let needed = off + buf.len();
        if data.len() < needed {
            data.resize(needed, 0);
        }
        data[off..off + buf.len()].copy_from_slice(buf);
        Ok(buf.len())
    }

    fn truncate(&mut self, len: u64) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let mut data = self.data.lock().unwrap();
        data.truncate(len as usize);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let data = self.data.lock().unwrap();
        let mut synced = self.synced_len.lock().unwrap();
        *synced = data.len();
        Ok(())
    }

    fn punch_hole(&mut self, offset: u64, len: u64) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let mut data = self.data.lock().unwrap();
        let start = offset as usize;
        let end = (start + len as usize).min(data.len());
        if start < data.len() {
            for b in &mut data[start..end] {
                *b = 0;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FakeOutput {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    part_files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    controller: CrashController,
}

impl FakeOutput {
    pub fn new(controller: CrashController) -> Self {
        Self {
            files: Arc::new(Mutex::new(BTreeMap::new())),
            part_files: Arc::new(Mutex::new(BTreeMap::new())),
            controller,
        }
    }

    pub fn get_file_content(&self, path: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).cloned()
    }

    pub fn get_part_file_content(&self, path: &str) -> Option<Vec<u8>> {
        self.part_files.lock().unwrap().get(path).cloned()
    }
}

impl Output for FakeOutput {
    fn write_file_atomic(
        &mut self,
        rel_path: &Path,
        data: &[u8],
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<(), StorageError> {
        // Step 1: verify CRC32
        let mut hasher = Hasher::new();
        hasher.update(data);
        let actual_crc = hasher.finalize();
        if actual_crc != expected_crc {
            return Err(StorageError::CrcMismatch {
                expected_crc,
                actual_crc,
            });
        }

        // Step 2: verify SHA-256 if provided
        if let Some(expected_hash) = expected_sha256 {
            let mut sha = Sha256::new();
            sha.update(data);
            let actual_hash: [u8; 32] = sha.finalize().into();
            if &actual_hash != expected_hash {
                return Err(StorageError::Sha256Mismatch {
                    path: rel_path.to_path_buf(),
                });
            }
        }

        let key = rel_path.to_string_lossy().replace('\\', "/");
        let part_key = format!("{}.part", key);

        // Step 3: write to .part file
        self.controller.check_op()?;
        self.part_files
            .lock()
            .unwrap()
            .insert(part_key.clone(), data.to_vec());

        // Step 4: fsync the .part file
        self.controller.check_op()?;

        // Step 5: atomic rename .part to target
        self.controller.check_op()?;
        self.part_files.lock().unwrap().remove(&part_key);
        self.files.lock().unwrap().insert(key, data.to_vec());

        Ok(())
    }

    fn file_exists(&self, rel_path: &Path) -> bool {
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.files.lock().unwrap().contains_key(&key)
    }

    fn delete_file(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.files.lock().unwrap().remove(&key);
        Ok(())
    }

    fn hard_link(&mut self, src: &Path, dst: &Path) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let src_key = src.to_string_lossy().replace('\\', "/");
        let dst_key = dst.to_string_lossy().replace('\\', "/");
        let mut files = self.files.lock().unwrap();
        if let Some(content) = files.get(&src_key).cloned() {
            files.insert(dst_key, content);
            Ok(())
        } else {
            Err(StorageError::Other(format!(
                "Source file not found for link: {}",
                src_key
            )))
        }
    }

    fn read_file(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.files
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| StorageError::Other(format!("File not found: {}", key)))
    }

    fn list_files(&self) -> Vec<String> {
        self.files.lock().unwrap().keys().cloned().collect()
    }
}

#[derive(Debug, Clone)]
pub struct FakeJournal {
    primary_lines: Arc<Mutex<Vec<String>>>,
    backup_lines: Arc<Mutex<Vec<String>>>,
    controller: CrashController,
}

impl FakeJournal {
    pub fn new(controller: CrashController) -> Self {
        Self {
            primary_lines: Arc::new(Mutex::new(Vec::new())),
            backup_lines: Arc::new(Mutex::new(Vec::new())),
            controller,
        }
    }

    /// Test helper: corrupts the last primary record line (bitflip) while leaving backup intact.
    pub fn corrupt_primary_last_line(&self) {
        let mut p = self.primary_lines.lock().unwrap();
        if let Some(last) = p.last_mut() {
            *last = last.replace("\"seq\":", "\"seq\":999");
            if !last.contains("999") {
                last.push_str("CORRUPT");
            }
        }
    }

    /// Test helper: truncates the last primary record line (torn write simulation).
    pub fn truncate_primary_last_line(&self) {
        let mut p = self.primary_lines.lock().unwrap();
        if let Some(last) = p.last_mut() {
            let half = last.len() / 2;
            last.truncate(half);
        }
    }

    /// Test helper: corrupts the backup journal copy.
    pub fn corrupt_backup_last_line(&self) {
        let mut b = self.backup_lines.lock().unwrap();
        if let Some(last) = b.last_mut() {
            last.push_str("CORRUPT_BAK");
        }
    }
}

impl Journal for FakeJournal {
    fn append(&mut self, record: &JournalRecord) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let seq = self.primary_lines.lock().unwrap().len() as u64;
        let env = JournalEnvelope::new(seq, record.clone())?;
        let line = serde_json::to_string(&env)?;
        self.primary_lines.lock().unwrap().push(line.clone());
        // Fsync primary
        self.controller.check_op()?;
        // Mirror to backup + fsync
        self.backup_lines.lock().unwrap().push(line);
        self.controller.check_op()?;
        Ok(())
    }

    fn read_records(&self) -> Result<Vec<JournalRecord>, StorageError> {
        self.controller.check_op()?;
        let p_lines = self.primary_lines.lock().unwrap().clone();
        let b_lines = self.backup_lines.lock().unwrap().clone();

        let p_res = parse_and_verify_lines(&p_lines);
        let b_res = parse_and_verify_lines(&b_lines);

        match (p_res, b_res) {
            (Ok(p), Ok(b)) => {
                if p.len() >= b.len() {
                    Ok(p.into_iter().map(|e| e.record).collect())
                } else {
                    Ok(b.into_iter().map(|e| e.record).collect())
                }
            }
            (Ok(p), Err(_)) => Ok(p.into_iter().map(|e| e.record).collect()),
            (Err(_), Ok(b)) => Ok(b.into_iter().map(|e| e.record).collect()),
            (Err(pe), Err(be)) => Err(StorageError::CorruptJournal(format!(
                "Both primary and backup journals corrupted (primary: {}; backup: {})",
                pe, be
            ))),
        }
    }

    fn clear(&mut self) -> Result<(), StorageError> {
        self.controller.check_op()?;
        self.primary_lines.lock().unwrap().clear();
        self.backup_lines.lock().unwrap().clear();
        Ok(())
    }

    fn last_synced_record(&self) -> Option<u64> {
        self.primary_lines
            .lock()
            .unwrap()
            .len()
            .checked_sub(1)
            .map(|n| n as u64)
    }
}

#[derive(Debug, Clone)]
pub struct FakeSourceManager {
    sources: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    recycled: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    controller: CrashController,
}

impl FakeSourceManager {
    pub fn new(controller: CrashController) -> Self {
        Self {
            sources: Arc::new(Mutex::new(BTreeMap::new())),
            recycled: Arc::new(Mutex::new(BTreeMap::new())),
            controller,
        }
    }

    pub fn add_source(&mut self, rel_path: &str, data: Vec<u8>) {
        let key = rel_path.replace('\\', "/");
        self.sources.lock().unwrap().insert(key, data);
    }
}

impl SourceManager for FakeSourceManager {
    fn list_sources(&self) -> Result<Vec<SourceFileInfo>, StorageError> {
        self.controller.check_op()?;
        let sources = self.sources.lock().unwrap();
        let mut list = Vec::new();
        for (name, content) in sources.iter() {
            let mut hasher = Hasher::new();
            hasher.update(content);
            let crc = hasher.finalize();

            let mut sha = Sha256::new();
            sha.update(content);
            let hash: [u8; 32] = sha.finalize().into();

            list.push(SourceFileInfo {
                rel_path: name.clone(),
                size: content.len() as u64,
                crc32: crc,
                sha256: hash,
            });
        }
        Ok(list)
    }

    fn read_source(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        self.controller.check_op()?;
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.sources
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| StorageError::Other(format!("Source not found: {}", key)))
    }

    fn delete_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.sources.lock().unwrap().remove(&key);
        // Fsync parent dir
        self.controller.check_op()?;
        Ok(())
    }

    fn recycle_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        self.controller.check_op()?;
        let key = rel_path.to_string_lossy().replace('\\', "/");
        if let Some(content) = self.sources.lock().unwrap().remove(&key) {
            self.recycled.lock().unwrap().insert(key, content);
        }
        self.controller.check_op()?;
        Ok(())
    }

    fn source_exists(&self, rel_path: &Path) -> bool {
        let key = rel_path.to_string_lossy().replace('\\', "/");
        self.sources.lock().unwrap().contains_key(&key)
    }
}

pub struct FakeWorld {
    pub storage: FakeStorage,
    pub output: FakeOutput,
    pub journal: FakeJournal,
    pub source_manager: FakeSourceManager,
    pub controller: CrashController,
}

impl FakeWorld {
    pub fn new(archive_data: Vec<u8>, crash_budget: Option<usize>) -> Self {
        let controller = CrashController::new(crash_budget);
        Self {
            storage: FakeStorage::new(archive_data, controller.clone()),
            output: FakeOutput::new(controller.clone()),
            journal: FakeJournal::new(controller.clone()),
            source_manager: FakeSourceManager::new(controller.clone()),
            controller,
        }
    }

    /// Resumes world after crash with a clean controller (no crash limit or new budget)
    /// Discards uncommitted `.part` files as would happen on power loss / crash recovery
    pub fn resume_after_crash(&self, next_budget: Option<usize>) -> Self {
        let new_controller = CrashController::new(next_budget);

        let storage_data = self.storage.get_data();
        let p_lines = self.journal.primary_lines.lock().unwrap().clone();
        let b_lines = self.journal.backup_lines.lock().unwrap().clone();
        let files = self.output.files.lock().unwrap().clone();
        let sources = self.source_manager.sources.lock().unwrap().clone();
        let recycled = self.source_manager.recycled.lock().unwrap().clone();

        let storage = FakeStorage::new(storage_data, new_controller.clone());
        let output = FakeOutput::new(new_controller.clone());
        *output.files.lock().unwrap() = files;
        // part_files are intentionally dropped: incomplete atomic writes are wiped on crash

        let journal = FakeJournal::new(new_controller.clone());
        *journal.primary_lines.lock().unwrap() = p_lines;
        *journal.backup_lines.lock().unwrap() = b_lines;

        let source_manager = FakeSourceManager::new(new_controller.clone());
        *source_manager.sources.lock().unwrap() = sources;
        *source_manager.recycled.lock().unwrap() = recycled;

        Self {
            storage,
            output,
            journal,
            source_manager,
            controller: new_controller,
        }
    }
}

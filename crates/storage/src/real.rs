use crc32fast::Hasher;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::StorageError;
use crate::journal::{parse_and_verify_lines, JournalEnvelope, JournalRecord, SourceFileInfo};
use crate::traits::{Journal, Output, SourceManager, Storage};

pub struct FileStorage {
    file: File,
}

impl FileStorage {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self { file })
    }

    pub fn open_read_only(path: &Path) -> Result<Self, StorageError> {
        let file = OpenOptions::new().read(true).open(path)?;
        Ok(Self { file })
    }

    pub fn create(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        Ok(Self { file })
    }
}

impl Storage for FileStorage {
    fn len(&self) -> Result<u64, StorageError> {
        let meta = self.file.metadata()?;
        Ok(meta.len())
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
        let mut file_clone = self.file.try_clone()?;
        file_clone.seek(SeekFrom::Start(offset))?;
        let mut total_read = 0;
        while total_read < buf.len() {
            let n = file_clone.read(&mut buf[total_read..])?;
            if n == 0 {
                break;
            }
            total_read += n;
        }
        Ok(total_read)
    }

    fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError> {
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn truncate(&mut self, len: u64) -> Result<(), StorageError> {
        self.file.set_len(len)?;
        Ok(())
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        self.file.sync_all()?;
        Ok(())
    }

    #[cfg(target_os = "windows")]
    fn punch_hole(&mut self, offset: u64, len: u64) -> Result<(), StorageError> {
        use std::mem::size_of;
        use std::os::windows::io::AsRawHandle;

        #[repr(C)]
        struct FileZeroDataInformation {
            file_offset: i64,
            beyond_final_zero: i64,
        }

        const FSCTL_SET_ZERO_DATA: u32 = 0x000980C8;

        let handle = self.file.as_raw_handle();
        let zero_info = FileZeroDataInformation {
            file_offset: offset as i64,
            beyond_final_zero: (offset + len) as i64,
        };

        unsafe {
            extern "system" {
                fn DeviceIoControl(
                    hDevice: *mut std::ffi::c_void,
                    dwIoControlCode: u32,
                    lpInBuffer: *const std::ffi::c_void,
                    nInBufferSize: u32,
                    lpOutBuffer: *mut std::ffi::c_void,
                    nOutBufferSize: u32,
                    lpBytesReturned: *mut u32,
                    lpOverlapped: *mut std::ffi::c_void,
                ) -> i32;
            }

            let mut bytes_returned: u32 = 0;
            let success = DeviceIoControl(
                handle as *mut _,
                FSCTL_SET_ZERO_DATA,
                &zero_info as *const _ as *const _,
                size_of::<FileZeroDataInformation>() as u32,
                std::ptr::null_mut(),
                0,
                &mut bytes_returned,
                std::ptr::null_mut(),
            );
            if success == 0 {
                return Err(StorageError::Unsupported(format!(
                    "FSCTL_SET_ZERO_DATA failed (Windows err: {})",
                    std::io::Error::last_os_error()
                )));
            }
        }
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn punch_hole(&mut self, offset: u64, len: u64) -> Result<(), StorageError> {
        use std::os::unix::io::AsRawFd;
        let fd = self.file.as_raw_fd();
        // FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE = 0x02 | 0x01 = 0x03
        let res = unsafe { libc::fallocate(fd, 3, offset as libc::off_t, len as libc::off_t) };
        if res != 0 {
            return Err(StorageError::Unsupported(format!(
                "fallocate punch hole failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }
}

pub struct DirOutput {
    base_dir: PathBuf,
    motw_zone_data: Option<Vec<u8>>,
}

#[cfg(target_os = "windows")]
pub fn read_motw_stream(path: &Path) -> Option<Vec<u8>> {
    let ads_path = format!("{}:Zone.Identifier", path.display());
    fs::read(ads_path).ok()
}

#[cfg(not(target_os = "windows"))]
pub fn read_motw_stream(_path: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(target_os = "windows")]
pub fn write_motw_stream(path: &Path, zone_data: &[u8]) -> Result<(), StorageError> {
    let ads_path = format!("{}:Zone.Identifier", path.display());
    fs::write(ads_path, zone_data)?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn write_motw_stream(_path: &Path, _zone_data: &[u8]) -> Result<(), StorageError> {
    Ok(())
}

impl DirOutput {
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            motw_zone_data: None,
        }
    }

    /// Creates a `DirOutput` that propagates Windows Mark-of-the-Web (`:Zone.Identifier` ADS)
    /// from `archive_path` onto every extracted file.
    pub fn with_motw_source(base_dir: PathBuf, archive_path: &Path) -> Self {
        Self {
            base_dir,
            motw_zone_data: read_motw_stream(archive_path),
        }
    }

    pub fn sanitize_rel_path(rel_path: &Path) -> Result<PathBuf, StorageError> {
        let mut clean = PathBuf::new();
        for component in rel_path.components() {
            match component {
                std::path::Component::Normal(part) => {
                    let part_str = part.to_string_lossy();
                    // Check illegal characters on Windows
                    if part_str.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) {
                        return Err(StorageError::IllegalChars(part_str.to_string()));
                    }
                    // Check reserved names (CON, PRN, AUX, NUL, COM1-9, LPT1-9)
                    let base_upper = part_str
                        .split('.')
                        .next()
                        .unwrap_or("")
                        .to_ascii_uppercase();
                    let is_reserved = matches!(
                        base_upper.as_str(),
                        "CON"
                            | "PRN"
                            | "AUX"
                            | "NUL"
                            | "COM1"
                            | "COM2"
                            | "COM3"
                            | "COM4"
                            | "COM5"
                            | "COM6"
                            | "COM7"
                            | "COM8"
                            | "COM9"
                            | "LPT1"
                            | "LPT2"
                            | "LPT3"
                            | "LPT4"
                            | "LPT5"
                            | "LPT6"
                            | "LPT7"
                            | "LPT8"
                            | "LPT9"
                    );
                    if is_reserved {
                        return Err(StorageError::ReservedName(part_str.to_string()));
                    }
                    clean.push(part);
                }
                std::path::Component::ParentDir => {
                    return Err(StorageError::ZipSlip(format!(
                        "Parent dir traversal detected: {:?}",
                        rel_path
                    )));
                }
                std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                    return Err(StorageError::ZipSlip(format!(
                        "Absolute path detected: {:?}",
                        rel_path
                    )));
                }
                std::path::Component::CurDir => {}
            }
        }
        Ok(clean)
    }

    fn resolve_target_and_part(&self, rel_path: &Path) -> Result<(PathBuf, PathBuf), StorageError> {
        if self.base_dir.as_os_str().is_empty() {
            return Err(StorageError::Other(
                "Destination directory cannot be empty".into(),
            ));
        }
        let clean_path = Self::sanitize_rel_path(rel_path)?;
        if clean_path.as_os_str().is_empty() {
            return Err(StorageError::Other(
                "Target relative path cannot be empty".into(),
            ));
        }
        let full_target = self.base_dir.join(&clean_path);
        if let Some(parent) = full_target.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let part_target = self
            .base_dir
            .join(format!("{}.part", clean_path.to_string_lossy()));
        Ok((full_target, part_target))
    }

    fn finalize_output_file(&self, full_target: &Path) {
        // Propagate Mark-of-the-Web (Zone.Identifier ADS) on Windows if archive carried it
        if let Some(ref zone_data) = self.motw_zone_data {
            let _ = write_motw_stream(full_target, zone_data);
        }

        // Fsync parent dir if on Unix
        #[cfg(unix)]
        if let Some(parent) = full_target.parent() {
            if let Ok(dir_file) = File::open(parent) {
                let _ = dir_file.sync_all();
            }
        }
    }
}

impl Output for DirOutput {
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

        // Step 2: verify SHA-256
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

        let (full_target, part_target) = self.resolve_target_and_part(rel_path)?;

        // Step 3: write to .part file
        {
            let mut f = File::create(&part_target)?;
            f.write_all(data)?;
            // Step 4: fsync .part
            f.sync_all()?;
        }

        // Step 5: atomic rename
        fs::rename(&part_target, &full_target)?;

        self.finalize_output_file(&full_target);

        Ok(())
    }

    fn write_file_stream(
        &mut self,
        rel_path: &Path,
        reader: &mut dyn Read,
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<u64, StorageError> {
        const CHUNK_SIZE: usize = 1024 * 1024;
        let (full_target, part_target) = self.resolve_target_and_part(rel_path)?;

        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut crc_hasher = Hasher::new();
        let mut sha_hasher = expected_sha256.map(|_| Sha256::new());
        let mut total_bytes: u64 = 0;

        let stream_res: Result<(), StorageError> = (|| {
            let mut f = File::create(&part_target)?;
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(StorageError::Io(e)),
                };
                let chunk = &buf[..n];
                f.write_all(chunk)?;
                crc_hasher.update(chunk);
                if let Some(ref mut sha) = sha_hasher {
                    sha.update(chunk);
                }
                total_bytes += n as u64;
            }

            let actual_crc = crc_hasher.finalize();
            if actual_crc != expected_crc {
                return Err(StorageError::CrcMismatch {
                    expected_crc,
                    actual_crc,
                });
            }

            if let (Some(expected_hash), Some(sha)) = (expected_sha256, sha_hasher) {
                let actual_hash: [u8; 32] = sha.finalize().into();
                if &actual_hash != expected_hash {
                    return Err(StorageError::Sha256Mismatch {
                        path: rel_path.to_path_buf(),
                    });
                }
            }

            f.sync_all()?;
            Ok(())
        })();

        if let Err(e) = stream_res {
            let _ = fs::remove_file(&part_target);
            return Err(e);
        }

        if let Err(e) = fs::rename(&part_target, &full_target) {
            let _ = fs::remove_file(&part_target);
            return Err(StorageError::Io(e));
        }

        self.finalize_output_file(&full_target);
        Ok(total_bytes)
    }

    fn file_exists(&self, rel_path: &Path) -> bool {
        let clean = match Self::sanitize_rel_path(rel_path) {
            Ok(p) => p,
            Err(_) => return false,
        };
        self.base_dir.join(clean).is_file()
    }

    fn delete_file(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        let clean = Self::sanitize_rel_path(rel_path)?;
        let target = self.base_dir.join(clean);
        if target.exists() {
            fs::remove_file(target)?;
        }
        Ok(())
    }

    fn hard_link(&mut self, src: &Path, dst: &Path) -> Result<(), StorageError> {
        let clean_src = Self::sanitize_rel_path(src)?;
        let clean_dst = Self::sanitize_rel_path(dst)?;
        let src_target = self.base_dir.join(clean_src);
        let dst_target = self.base_dir.join(clean_dst);
        if let Some(parent) = dst_target.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        // Try hardlink, fallback to copy if unsupported
        if fs::hard_link(&src_target, &dst_target).is_err() {
            fs::copy(&src_target, &dst_target)?;
        }
        Ok(())
    }

    fn read_file(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        let clean = Self::sanitize_rel_path(rel_path)?;
        let target = self.base_dir.join(clean);
        let data = fs::read(target)?;
        Ok(data)
    }

    fn list_files(&self) -> Vec<String> {
        let mut list = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.base_dir) {
            for entry in entries.flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    list.push(name);
                }
            }
        }
        list
    }
}

pub struct FileJournal {
    file_path: PathBuf,
    backup_path: PathBuf,
    file: File,
    backup_file: File,
    next_seq: u64,
}

impl FileJournal {
    pub fn backup_path_for(path: &Path) -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".bak");
        PathBuf::from(os)
    }

    pub fn open_or_create(path: &Path) -> Result<Self, StorageError> {
        if path.as_os_str().is_empty() {
            return Err(StorageError::Other("Journal path cannot be empty".into()));
        }
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let backup_path = Self::backup_path_for(path);

        let file = OpenOptions::new()
            .read(true)
            .create(true)
            .append(true)
            .open(path)?;
        let backup_file = OpenOptions::new()
            .read(true)
            .create(true)
            .append(true)
            .open(&backup_path)?;

        let existing_len = Self::read_verified_pair(path, &backup_path)
            .map(|v| v.len() as u64)
            .unwrap_or(0);

        Ok(Self {
            file_path: path.to_path_buf(),
            backup_path,
            file,
            backup_file,
            next_seq: existing_len,
        })
    }

    fn read_lines_from(path: &Path) -> Result<Vec<String>, StorageError> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut lines = Vec::new();
        for l in reader.lines() {
            lines.push(l?);
        }
        Ok(lines)
    }

    fn write_all_envelopes(path: &Path, envs: &[JournalEnvelope]) -> Result<(), StorageError> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        for env in envs {
            writeln!(f, "{}", serde_json::to_string(env)?)?;
        }
        f.sync_all()?;
        Ok(())
    }

    fn read_verified_pair(
        primary_path: &Path,
        backup_path: &Path,
    ) -> Result<Vec<JournalEnvelope>, StorageError> {
        let p_res = Self::read_lines_from(primary_path).and_then(|l| parse_and_verify_lines(&l));
        let b_res = Self::read_lines_from(backup_path).and_then(|l| parse_and_verify_lines(&l));

        match (p_res, b_res) {
            (Ok(p), Ok(b)) => {
                if p.len() >= b.len() {
                    if p.len() > b.len() {
                        let _ = Self::write_all_envelopes(backup_path, &p);
                    }
                    Ok(p)
                } else {
                    let _ = Self::write_all_envelopes(primary_path, &b);
                    Ok(b)
                }
            }
            (Ok(p), Err(_)) => {
                // Heal corrupted backup from verified primary
                let _ = Self::write_all_envelopes(backup_path, &p);
                Ok(p)
            }
            (Err(_), Ok(b)) => {
                // Heal corrupted primary from verified backup
                let _ = Self::write_all_envelopes(primary_path, &b);
                Ok(b)
            }
            (Err(pe), Err(be)) => Err(StorageError::CorruptJournal(format!(
                "Both primary and backup journals corrupted (primary: {}; backup: {})",
                pe, be
            ))),
        }
    }
}

impl Journal for FileJournal {
    fn append(&mut self, record: &JournalRecord) -> Result<(), StorageError> {
        let env = JournalEnvelope::new(self.next_seq, record.clone())?;
        let json_line = serde_json::to_string(&env)?;

        writeln!(self.file, "{}", json_line)?;
        self.file.sync_all()?;

        writeln!(self.backup_file, "{}", json_line)?;
        self.backup_file.sync_all()?;

        self.next_seq += 1;
        Ok(())
    }

    fn read_records(&self) -> Result<Vec<JournalRecord>, StorageError> {
        let envs = Self::read_verified_pair(&self.file_path, &self.backup_path)?;
        Ok(envs.into_iter().map(|e| e.record).collect())
    }

    fn clear(&mut self) -> Result<(), StorageError> {
        self.file = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(true)
            .open(&self.file_path)?;
        self.file.sync_all()?;

        self.backup_file = OpenOptions::new()
            .read(true)
            .write(true)
            .truncate(true)
            .open(&self.backup_path)?;
        self.backup_file.sync_all()?;

        self.next_seq = 0;
        Ok(())
    }

    fn last_synced_record(&self) -> Option<u64> {
        self.next_seq.checked_sub(1)
    }
}

pub struct FileSourceManager {
    base_dir: PathBuf,
}

impl FileSourceManager {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    fn resolve_source_path(&self, rel_path: &Path) -> PathBuf {
        if self.base_dir.is_file() {
            self.base_dir.clone()
        } else {
            self.base_dir.join(rel_path)
        }
    }

    fn build_source_info(path: &Path, rel_path: String) -> std::io::Result<SourceFileInfo> {
        const CHUNK_SIZE: usize = 1024 * 1024;
        let file = File::open(path)?;
        let mut reader = BufReader::with_capacity(CHUNK_SIZE, file);
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut crc_hasher = Hasher::new();
        let mut sha = Sha256::new();
        let mut size: u64 = 0;

        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let chunk = &buf[..n];
            crc_hasher.update(chunk);
            sha.update(chunk);
            size += n as u64;
        }

        let crc = crc_hasher.finalize();
        let hash: [u8; 32] = sha.finalize().into();

        Ok(SourceFileInfo {
            rel_path,
            size,
            crc32: crc,
            sha256: hash,
        })
    }
}

impl SourceManager for FileSourceManager {
    fn list_sources(&self) -> Result<Vec<SourceFileInfo>, StorageError> {
        if self.base_dir.is_file() {
            let name = self
                .base_dir
                .file_name()
                .ok_or_else(|| StorageError::Other("Source file has no filename".into()))?
                .to_string_lossy()
                .into_owned();
            return Ok(vec![Self::build_source_info(&self.base_dir, name)?]);
        }

        let mut results = Vec::new();
        fn recurse(dir: &Path, base: &Path, list: &mut Vec<SourceFileInfo>) -> std::io::Result<()> {
            if dir.is_dir() {
                for entry in fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.is_dir() {
                        recurse(&path, base, list)?;
                    } else if path.is_file() {
                        let rel = path.strip_prefix(base).unwrap().to_path_buf();
                        let rel_str = rel.to_string_lossy().replace('\\', "/");
                        list.push(FileSourceManager::build_source_info(&path, rel_str)?);
                    }
                }
            }
            Ok(())
        }
        recurse(&self.base_dir, &self.base_dir, &mut results)?;
        Ok(results)
    }

    fn read_source(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        let full = self.resolve_source_path(rel_path);
        let data = fs::read(full)?;
        Ok(data)
    }

    fn open_source_reader(&self, rel_path: &Path) -> Result<Box<dyn Read + Send>, StorageError> {
        let path = self.resolve_source_path(rel_path);
        let file = File::open(&path)?;
        Ok(Box::new(BufReader::with_capacity(1024 * 1024, file)))
    }

    fn delete_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        let full = self.resolve_source_path(rel_path);
        if full.is_file() {
            fs::remove_file(&full)?;
            #[cfg(unix)]
            if let Some(parent) = full.parent() {
                if let Ok(dir_file) = File::open(parent) {
                    let _ = dir_file.sync_all();
                }
            }
        }
        Ok(())
    }

    fn recycle_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        // Recycle bin implementation: move to a .fold_recycle folder
        let full = self.resolve_source_path(rel_path);
        let recycle_root = if self.base_dir.is_file() {
            self.base_dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
        } else {
            self.base_dir.as_path()
        };
        let recycle_dir = recycle_root.join(".fold_recycle");
        fs::create_dir_all(&recycle_dir)?;
        let file_name = rel_path
            .file_name()
            .or_else(|| full.file_name())
            .ok_or_else(|| StorageError::Other("Invalid source filename".into()))?;
        let target = recycle_dir.join(file_name);
        if full.is_file() {
            fs::rename(full, target)?;
        }
        Ok(())
    }

    fn source_exists(&self, rel_path: &Path) -> bool {
        self.resolve_source_path(rel_path).is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_storage_create_creates_missing_parent_dirs_and_open_read_only_works() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b").join("test.zip");
        {
            let mut st = FileStorage::create(&nested).unwrap();
            st.write_at(b"hello", 0).unwrap();
            st.sync().unwrap();
        }
        let ro = FileStorage::open_read_only(&nested).unwrap();
        assert_eq!(ro.len().unwrap(), 5);
        let mut buf = [0u8; 5];
        assert_eq!(ro.read_at(&mut buf, 0).unwrap(), 5);
        assert_eq!(&buf, b"hello");
    }

    #[test]
    fn file_journal_open_or_create_handles_relative_and_rejects_empty() {
        assert!(FileJournal::open_or_create(Path::new("")).is_err());

        let dir = tempfile::tempdir().unwrap();
        let prev_cwd = std::env::current_dir().unwrap();
        std::env::set_current_dir(dir.path()).unwrap();
        let res = FileJournal::open_or_create(Path::new("rel-only.fold-journal"));
        std::env::set_current_dir(prev_cwd).unwrap();
        assert!(res.is_ok(), "relative journal path failed: {:?}", res.err());
    }

    #[test]
    fn dir_output_rejects_empty_base_dir() {
        let mut out = DirOutput::new(PathBuf::new());
        let mut h = Hasher::new();
        h.update(b"abc");
        let err = out
            .write_file_atomic(Path::new("file.txt"), b"abc", h.finalize(), None)
            .unwrap_err();
        assert!(matches!(err, StorageError::Other(_)));
    }

    #[test]
    fn file_source_manager_supports_single_file_source() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("single.txt");
        fs::write(&file_path, b"single-payload").unwrap();

        let mut mgr = FileSourceManager::new(file_path.clone());
        let sources = mgr.list_sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].rel_path, "single.txt");
        assert_eq!(sources[0].size, 14);
        assert!(mgr.source_exists(Path::new("single.txt")));
        assert_eq!(
            mgr.read_source(Path::new("single.txt")).unwrap(),
            b"single-payload"
        );

        mgr.recycle_source(Path::new("single.txt")).unwrap();
        assert!(!file_path.exists());
        assert!(dir
            .path()
            .join(".fold_recycle")
            .join("single.txt")
            .is_file());
    }

    #[test]
    fn dir_output_write_file_stream_and_open_source_reader_roundtrip() {
        let src_dir = tempfile::tempdir().unwrap();
        let out_dir = tempfile::tempdir().unwrap();

        // > 2 MiB payload to exercise multiple 1 MiB streaming chunks
        let payload: Vec<u8> = (0..(2 * 1024 * 1024 + 137))
            .map(|i| (i % 251) as u8)
            .collect();
        let src_path = src_dir.path().join("nested").join("big.bin");
        fs::create_dir_all(src_path.parent().unwrap()).unwrap();
        fs::write(&src_path, &payload).unwrap();

        let mut crc = Hasher::new();
        crc.update(&payload);
        let expected_crc = crc.finalize();

        let mut sha = Sha256::new();
        sha.update(&payload);
        let expected_sha: [u8; 32] = sha.finalize().into();

        let mgr = FileSourceManager::new(src_dir.path().to_path_buf());
        let mut reader = mgr.open_source_reader(Path::new("nested/big.bin")).unwrap();

        let mut out = DirOutput::new(out_dir.path().to_path_buf());
        let written = out
            .write_file_stream(
                Path::new("nested/big.bin"),
                &mut reader,
                expected_crc,
                Some(&expected_sha),
            )
            .unwrap();

        assert_eq!(written, payload.len() as u64);
        assert!(out.file_exists(Path::new("nested/big.bin")));
        assert!(!out_dir.path().join("nested/big.bin.part").exists());
        assert_eq!(out.read_file(Path::new("nested/big.bin")).unwrap(), payload);
    }

    #[test]
    fn dir_output_write_file_stream_rejects_crc_mismatch_and_deletes_part() {
        let out_dir = tempfile::tempdir().unwrap();
        let mut out = DirOutput::new(out_dir.path().to_path_buf());

        let payload = b"corrupted-stream-payload";
        let mut cursor = std::io::Cursor::new(payload.as_slice());
        let bad_crc = 0xDEADBEEF;

        let err = out
            .write_file_stream(Path::new("bad/file.bin"), &mut cursor, bad_crc, None)
            .unwrap_err();
        assert!(matches!(
            err,
            StorageError::CrcMismatch {
                expected_crc: 0xDEADBEEF,
                ..
            }
        ));
        assert!(!out.file_exists(Path::new("bad/file.bin")));
        assert!(!out_dir.path().join("bad/file.bin.part").exists());
    }
}

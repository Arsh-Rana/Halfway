use crate::error::StorageError;
use crate::journal::SourceFileInfo;
use crate::real::DirOutput;
use crate::traits::{Output, SourceManager};
use crc32fast::Hasher;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use crate::probe::{probe_storage_provider_with_size, SpaceSaverProbeResult};
#[cfg(unix)]
use crate::traits::Storage;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(unix)]
use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};

#[cfg(unix)]
pub fn available_bytes_for_fd(fd: RawFd) -> Result<u64, StorageError> {
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::fstatvfs(fd, &mut stat) };
    if res != 0 {
        return Err(StorageError::Io(std::io::Error::last_os_error()));
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// File-descriptor-backed `Storage` for Android SAF (`ParcelFileDescriptor.detachFd()`).
#[cfg(unix)]
pub struct SafFdStorage {
    file: File,
}

#[cfg(unix)]
impl SafFdStorage {
    /// Wraps a detached Unix/Android file descriptor, taking ownership so it closes on drop.
    ///
    /// # Safety
    /// `fd` must be an open, valid file descriptor whose ownership has been detached from Java/Kotlin.
    pub unsafe fn from_raw_fd(fd: RawFd) -> Self {
        Self {
            file: File::from_raw_fd(fd),
        }
    }

    pub fn from_file(file: File) -> Self {
        Self { file }
    }

    /// Returns `true` when the underlying fd supports seeking (`lseek`), so `content://` URIs
    /// can be read/truncated directly without copying to temp storage.
    pub fn is_seekable(&self) -> bool {
        use std::io::{Seek, SeekFrom};
        let mut f = &self.file;
        f.seek(SeekFrom::End(0)).is_ok()
    }

    /// Queries available bytes on the underlying filesystem via `fstatvfs(2)`.
    pub fn available_bytes(&self) -> Result<u64, StorageError> {
        available_bytes_for_fd(self.file.as_raw_fd())
    }

    /// Runs the truncate-reclaim probe directly against this detached fd.
    pub fn probe_space_saver(&mut self, probe_bytes: usize) -> SpaceSaverProbeResult {
        let fd = self.file.as_raw_fd();
        probe_storage_provider_with_size(self, probe_bytes, &|| available_bytes_for_fd(fd))
    }
}

/// Returns `true` if `err` indicates storage permission revocation or removable-media loss
/// (SD card ejected/unmounted), so callers pause safely instead of retrying or truncating.
pub fn is_permission_or_media_lost(err: &StorageError) -> bool {
    match err {
        StorageError::Io(io_err) => {
            let perm = io_err.kind() == std::io::ErrorKind::PermissionDenied;
            #[cfg(unix)]
            {
                let unix_lost = io_err.raw_os_error().is_some_and(|raw| {
                    matches!(
                        raw,
                        libc::EACCES
                            | libc::ENODEV
                            | libc::ENXIO
                            | libc::EROFS
                            | libc::EIO
                            | libc::EBADF
                            | libc::ESTALE
                    )
                });
                perm || unix_lost
            }
            #[cfg(not(unix))]
            {
                perm
            }
        }
        StorageError::Other(msg) => {
            let lower = msg.to_ascii_lowercase();
            lower.contains("securityexception")
                || lower.contains("permission denial")
                || lower.contains("permission revoked")
                || lower.contains("media_lost")
                || lower.contains("deadobjectexception")
                || lower.contains("enodev")
                || lower.contains("enxio")
                || lower.contains("erofs")
                || lower.contains("eacces")
        }
        _ => false,
    }
}

#[cfg(unix)]
impl Storage for SafFdStorage {
    fn len(&self) -> Result<u64, StorageError> {
        Ok(self.file.metadata()?.len())
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
        let mut total = 0usize;
        while total < buf.len() {
            let n = self
                .file
                .read_at(&mut buf[total..], offset + total as u64)?;
            if n == 0 {
                break;
            }
            total += n;
        }
        Ok(total)
    }

    fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError> {
        self.file.write_all_at(buf, offset)?;
        Ok(buf.len())
    }

    fn truncate(&mut self, len: u64) -> Result<(), StorageError> {
        self.file.set_len(len).map_err(|e| {
            let raw = e.raw_os_error().unwrap_or_default();
            if e.kind() == std::io::ErrorKind::Unsupported
                || raw == libc::EINVAL
                || raw == libc::EOPNOTSUPP
                || raw == libc::EPERM
            {
                StorageError::Unsupported(format!("ftruncate unsupported by provider: {}", e))
            } else {
                StorageError::Io(e)
            }
        })
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        self.file.sync_all()?;
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn punch_hole(&mut self, offset: u64, len: u64) -> Result<(), StorageError> {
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

/// Bridge to Android SAF `DocumentsContract` / `ContentResolver` (or mock in tests).
pub trait SafTreeBridge: Send {
    fn create_or_open_document(
        &mut self,
        rel_path: &str,
        mime_type: &str,
    ) -> Result<File, StorageError>;
    fn open_document_read(&self, rel_path: &str) -> Result<File, StorageError>;
    fn document_exists(&self, rel_path: &str) -> bool;
    fn delete_document(&mut self, rel_path: &str) -> Result<(), StorageError>;
    /// Renames `src_rel_path` in-place to `dst_filename` (same parent folder).
    /// Providers that do not support `DocumentsContract.renameDocument` return `StorageError::Unsupported`.
    fn rename_document(
        &mut self,
        src_rel_path: &str,
        dst_filename: &str,
    ) -> Result<(), StorageError>;
    fn list_documents(&self) -> Vec<String>;
}

/// `Output` implementation targeting an Android SAF destination directory.
/// Stages temporary `.part` files when the provider supports `renameDocument`; otherwise falls back
/// to staging & fsyncing in app-private `private_tmp_dir` before writing the verified target document.
pub struct SafOutput<B: SafTreeBridge> {
    bridge: B,
    private_tmp_dir: PathBuf,
    supports_rename: Option<bool>,
    fallback_reason: Option<String>,
}

impl<B: SafTreeBridge> SafOutput<B> {
    pub fn new(bridge: B, private_tmp_dir: PathBuf) -> Self {
        Self {
            bridge,
            private_tmp_dir,
            supports_rename: None,
            fallback_reason: None,
        }
    }

    pub fn used_rename_fallback(&self) -> bool {
        self.supports_rename == Some(false)
    }

    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    pub fn bridge(&self) -> &B {
        &self.bridge
    }

    fn normalize_rel(rel_path: &Path) -> Result<(String, String), StorageError> {
        let clean = DirOutput::sanitize_rel_path(rel_path)?;
        let rel_str = clean.to_string_lossy().replace('\\', "/");
        if rel_str.is_empty() {
            return Err(StorageError::Other("Empty relative path".into()));
        }
        let file_name = clean
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| StorageError::Other("Missing target filename".into()))?
            .to_string();
        Ok((rel_str, file_name))
    }

    fn write_verified_direct(&mut self, rel_str: &str, data: &[u8]) -> Result<(), StorageError> {
        // Stage and fsync in app-private storage before opening/writing the SAF target document
        fs::create_dir_all(&self.private_tmp_dir)?;
        let tmp_name = format!("stage-{}.tmp", std::process::id());
        let tmp_path = self.private_tmp_dir.join(tmp_name);
        {
            let mut tmp_file = File::create(&tmp_path)?;
            tmp_file.write_all(data)?;
            tmp_file.sync_all()?;
        }

        let write_res = (|| -> Result<(), StorageError> {
            let mut dst = self
                .bridge
                .create_or_open_document(rel_str, "application/octet-stream")?;
            dst.set_len(0)?;
            dst.write_all(data)?;
            dst.sync_all()?;
            Ok(())
        })();

        let _ = fs::remove_file(&tmp_path);
        write_res
    }
}

impl<B: SafTreeBridge> Output for SafOutput<B> {
    fn write_file_atomic(
        &mut self,
        rel_path: &Path,
        data: &[u8],
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<(), StorageError> {
        // Step 1: verify CRC32 before touching SAF
        let mut hasher = Hasher::new();
        hasher.update(data);
        let actual_crc = hasher.finalize();
        if actual_crc != expected_crc {
            return Err(StorageError::CrcMismatch {
                expected_crc,
                actual_crc,
            });
        }

        // Step 2: verify SHA-256 before touching SAF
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

        let (rel_str, file_name) = Self::normalize_rel(rel_path)?;
        if self.supports_rename == Some(false) {
            return self.write_verified_direct(&rel_str, data);
        }

        let part_rel = format!("{}.part", rel_str);
        {
            let mut part_file = self
                .bridge
                .create_or_open_document(&part_rel, "application/octet-stream")?;
            part_file.set_len(0)?;
            part_file.write_all(data)?;
            part_file.sync_all()?;
        }

        match self.bridge.rename_document(&part_rel, &file_name) {
            Ok(()) => {
                self.supports_rename = Some(true);
                Ok(())
            }
            Err(StorageError::Unsupported(reason)) => {
                let _ = self.bridge.delete_document(&part_rel);
                self.supports_rename = Some(false);
                self.fallback_reason = Some(reason);
                self.write_verified_direct(&rel_str, data)
            }
            Err(e) => {
                let _ = self.bridge.delete_document(&part_rel);
                Err(e)
            }
        }
    }

    fn file_exists(&self, rel_path: &Path) -> bool {
        match Self::normalize_rel(rel_path) {
            Ok((rel_str, _)) => self.bridge.document_exists(&rel_str),
            Err(_) => false,
        }
    }

    fn delete_file(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        let (rel_str, _) = Self::normalize_rel(rel_path)?;
        if self.bridge.document_exists(&rel_str) {
            self.bridge.delete_document(&rel_str)?;
        }
        Ok(())
    }

    fn hard_link(&mut self, src: &Path, dst: &Path) -> Result<(), StorageError> {
        let data = self.read_file(src)?;
        let mut h = Hasher::new();
        h.update(&data);
        let crc = h.finalize();
        self.write_file_atomic(dst, &data, crc, None)
    }

    fn read_file(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        let (rel_str, _) = Self::normalize_rel(rel_path)?;
        let mut f = self.bridge.open_document_read(&rel_str)?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn list_files(&self) -> Vec<String> {
        self.bridge.list_documents()
    }
}

/// `SourceManager` implementation backed by a SAF tree bridge.
pub struct SafSourceManager<B: SafTreeBridge> {
    bridge: B,
}

impl<B: SafTreeBridge> SafSourceManager<B> {
    pub fn new(bridge: B) -> Self {
        Self { bridge }
    }
}

impl<B: SafTreeBridge> SourceManager for SafSourceManager<B> {
    fn list_sources(&self) -> Result<Vec<SourceFileInfo>, StorageError> {
        let mut list = Vec::new();
        for rel in self.bridge.list_documents() {
            let mut f = self.bridge.open_document_read(&rel)?;
            let mut data = Vec::new();
            f.read_to_end(&mut data)?;
            let mut crc_h = Hasher::new();
            crc_h.update(&data);
            let mut sha = Sha256::new();
            sha.update(&data);
            list.push(SourceFileInfo {
                rel_path: rel,
                size: data.len() as u64,
                crc32: crc_h.finalize(),
                sha256: sha.finalize().into(),
            });
        }
        Ok(list)
    }

    fn read_source(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        let mut f = self.bridge.open_document_read(&rel_str)?;
        let mut data = Vec::new();
        f.read_to_end(&mut data)?;
        Ok(data)
    }

    fn delete_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        self.bridge.delete_document(&rel_str)
    }

    fn recycle_source(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        let file_name = rel_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| StorageError::Other("Invalid source filename".into()))?;
        let trash_rel = format!(".fold_recycle/{}", file_name);
        let data = self.read_source(rel_path)?;
        let mut dst = self
            .bridge
            .create_or_open_document(&trash_rel, "application/octet-stream")?;
        dst.write_all(&data)?;
        dst.sync_all()?;
        self.bridge.delete_document(&rel_str)
    }

    fn source_exists(&self, rel_path: &Path) -> bool {
        let rel_str = rel_path.to_string_lossy().replace('\\', "/");
        self.bridge.document_exists(&rel_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    struct LocalMockBridge {
        root: PathBuf,
        allow_rename: bool,
    }

    impl SafTreeBridge for LocalMockBridge {
        fn create_or_open_document(
            &mut self,
            rel_path: &str,
            _mime_type: &str,
        ) -> Result<File, StorageError> {
            let full = self.root.join(rel_path);
            if let Some(p) = full.parent() {
                fs::create_dir_all(p)?;
            }
            Ok(OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(full)?)
        }

        fn open_document_read(&self, rel_path: &str) -> Result<File, StorageError> {
            Ok(File::open(self.root.join(rel_path))?)
        }

        fn document_exists(&self, rel_path: &str) -> bool {
            self.root.join(rel_path).is_file()
        }

        fn delete_document(&mut self, rel_path: &str) -> Result<(), StorageError> {
            let p = self.root.join(rel_path);
            if p.exists() {
                fs::remove_file(p)?;
            }
            Ok(())
        }

        fn rename_document(
            &mut self,
            src_rel_path: &str,
            dst_filename: &str,
        ) -> Result<(), StorageError> {
            if !self.allow_rename {
                return Err(StorageError::Unsupported(
                    "SAF provider does not support renameDocument".into(),
                ));
            }
            let src = self.root.join(src_rel_path);
            let dst = src.parent().unwrap_or(&self.root).join(dst_filename);
            fs::rename(src, dst)?;
            Ok(())
        }

        fn list_documents(&self) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn test_saf_output_rename_and_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"verified saf payload";
        let mut h = Hasher::new();
        h.update(data);
        let crc = h.finalize();

        // 1. Provider supporting rename (.part -> rename)
        let mut out_rename = SafOutput::new(
            LocalMockBridge {
                root: dir.path().join("tree1"),
                allow_rename: true,
            },
            dir.path().join("priv1"),
        );
        out_rename
            .write_file_atomic(Path::new("sub/doc.txt"), data, crc, None)
            .unwrap();
        assert!(!out_rename.used_rename_fallback());
        assert_eq!(
            out_rename.read_file(Path::new("sub/doc.txt")).unwrap(),
            data
        );

        // 2. Provider rejecting rename -> falls back to app-private staging + direct write
        let mut out_fb = SafOutput::new(
            LocalMockBridge {
                root: dir.path().join("tree2"),
                allow_rename: false,
            },
            dir.path().join("priv2"),
        );
        out_fb
            .write_file_atomic(Path::new("sub/doc.txt"), data, crc, None)
            .unwrap();
        assert!(out_fb.used_rename_fallback());
        assert!(out_fb.fallback_reason().is_some());
        assert!(!out_fb.file_exists(Path::new("sub/doc.txt.part")));
        assert_eq!(out_fb.read_file(Path::new("sub/doc.txt")).unwrap(), data);
    }
}

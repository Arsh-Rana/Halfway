//! Platform filesystem shims for Halfway.
//!
//! Provides `Fs` trait abstractions for `free_space`, `truncate`, `punch_hole`,
//! `fsync_file`, `fsync_dir`, `atomic_rename`, and startup `self_test`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfTestResult {
    pub truncate_ok: bool,
    pub free_space_ok: bool,
    pub punch_hole_supported: bool,
    pub available_bytes: u64,
    pub details: String,
}

pub trait Fs: Send + Sync {
    fn free_space(&self, path: &Path) -> io::Result<u64>;
    fn truncate(&self, file: &mut File, len: u64) -> io::Result<()>;
    fn punch_hole(&self, file: &mut File, offset: u64, len: u64) -> io::Result<()>;
    fn supports_punch_hole(&self, dir: &Path) -> bool;
    fn fsync_file(&self, file: &File) -> io::Result<()>;
    fn fsync_dir(&self, dir: &Path) -> io::Result<()>;
    fn atomic_rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;

    fn self_test(&self, dir: &Path) -> SelfTestResult {
        let available_bytes = self.free_space(dir).unwrap_or(0);
        let free_space_ok = available_bytes > 0;
        let punch_hole_supported = self.supports_punch_hole(dir);

        let probe_dir = existing_ancestor(dir).unwrap_or_else(|_| dir.to_path_buf());
        let scratch = probe_dir.join(format!(".halfway-selftest-{}", std::process::id()));
        let truncate_ok = (|| -> io::Result<bool> {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(&scratch)?;
            f.write_all(&[0x5Au8; 4096])?;
            self.fsync_file(&f)?;
            self.truncate(&mut f, 1024)?;
            let actual = f.metadata()?.len();
            drop(f);
            let _ = fs::remove_file(&scratch);
            Ok(actual == 1024)
        })()
        .unwrap_or(false);
        let _ = fs::remove_file(&scratch);

        let details = format!(
            "truncate_ok={}, free_space_ok={}, available_bytes={}, punch_hole={}",
            truncate_ok, free_space_ok, available_bytes, punch_hole_supported
        );

        SelfTestResult {
            truncate_ok,
            free_space_ok,
            punch_hole_supported,
            available_bytes,
            details,
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LocalFs;

impl LocalFs {
    pub fn new() -> Self {
        Self
    }
}

fn with_retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let delays_ms = [10u64, 25, 50, 100, 200];
    let mut last_err = None;
    for delay in delays_ms {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if is_retryable(&e) => {
                last_err = Some(e);
                thread::sleep(Duration::from_millis(delay));
            }
            Err(e) => return Err(e),
        }
    }
    op().map_err(|e| last_err.unwrap_or(e))
}

fn is_retryable(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_SHARING_VIOLATION (32) or ERROR_LOCK_VIOLATION (33)
        if matches!(err.raw_os_error(), Some(32) | Some(33)) {
            return true;
        }
    }
    false
}

impl Fs for LocalFs {
    fn free_space(&self, path: &Path) -> io::Result<u64> {
        let probe = existing_ancestor(path)?;
        platform_free_space(&probe)
    }

    fn truncate(&self, file: &mut File, len: u64) -> io::Result<()> {
        with_retry(|| file.set_len(len))?;
        let actual = file.metadata()?.len();
        if actual != len {
            return Err(io::Error::other(format!(
                "truncate did not shrink file: expected {len}, got {actual}"
            )));
        }
        Ok(())
    }

    fn punch_hole(&self, file: &mut File, offset: u64, len: u64) -> io::Result<()> {
        let _ = (file, offset, len);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "punch_hole not enabled in M1",
        ))
    }

    fn supports_punch_hole(&self, _dir: &Path) -> bool {
        false
    }

    fn fsync_file(&self, file: &File) -> io::Result<()> {
        file.sync_all()
    }

    fn fsync_dir(&self, dir: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            let d = File::open(dir)?;
            d.sync_all()
        }
        #[cfg(windows)]
        {
            // Windows does not allow FlushFileBuffers on a directory handle opened via std::fs::File::open
            // without FILE_FLAG_BACKUP_SEMANTICS + write access; metadata changes from MoveFileEx/CreateFile
            // are committed by NTFS journaling and individual file sync_all().
            let _ = dir;
            Ok(())
        }
    }

    fn atomic_rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(parent) = to.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        with_retry(|| fs::rename(from, to))
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        with_retry(|| fs::remove_file(path))
    }
}

fn existing_ancestor(path: &Path) -> io::Result<std::path::PathBuf> {
    let mut cur = path.to_path_buf();
    loop {
        if cur.exists() {
            return Ok(cur);
        }
        if !cur.pop() {
            return std::env::current_dir();
        }
    }
}

#[cfg(windows)]
fn platform_free_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut avail as *mut u64,
            &mut total as *mut u64,
            &mut free as *mut u64,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(avail)
}

#[cfg(unix)]
fn platform_free_space(path: &Path) -> io::Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: u64,
        f_flag: u64,
        f_namemax: u64,
        #[cfg(target_os = "linux")]
        __f_spare: [i32; 6],
    }

    extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
    }

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL in path"))?;
    let mut buf: StatVfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { statvfs(c_path.as_ptr(), &mut buf as *mut StatVfs) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let frsize = if buf.f_frsize > 0 { buf.f_frsize } else { buf.f_bsize };
    Ok(buf.f_bavail.saturating_mul(frsize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn self_test_reports_truncate_and_free_space() {
        let dir = tempdir().unwrap();
        let fs = LocalFs::new();
        let res = fs.self_test(dir.path());
        assert!(res.truncate_ok, "truncate self-test failed: {}", res.details);
        assert!(res.free_space_ok, "free_space self-test failed: {}", res.details);
    }

    #[test]
    fn atomic_rename_and_truncate_work() {
        let dir = tempdir().unwrap();
        let fs = LocalFs::new();
        let src = dir.path().join("tmp.part");
        let dst = dir.path().join("sub").join("final.bin");
        {
            let mut f = File::create(&src).unwrap();
            f.write_all(&[7u8; 8192]).unwrap();
            fs.fsync_file(&f).unwrap();
        }
        fs.atomic_rename(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::metadata(&dst).unwrap().len(), 8192);

        let mut f = OpenOptions::new().read(true).write(true).open(&dst).unwrap();
        fs.truncate(&mut f, 2048).unwrap();
        assert_eq!(f.metadata().unwrap().len(), 2048);
    }
}

use crate::error::StorageError;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceSaverProbeResult {
    pub supported: bool,
    pub free_before: u64,
    pub free_after_write: u64,
    pub free_after_truncate: u64,
    pub bytes_reclaimed: u64,
    pub reason: String,
}

/// Evaluates whether truncating a `probe_size`-byte file actually reclaimed disk blocks.
/// On copy-on-write filesystems with pinned snapshots or virtual SAF providers,
/// `free_after_truncate` fails to increase back toward `free_before`.
pub fn evaluate_probe_measurements(
    free_before: u64,
    free_after_write: u64,
    free_after_truncate: u64,
    probe_size: u64,
) -> SpaceSaverProbeResult {
    let reclaimed = free_after_truncate.saturating_sub(free_after_write);
    // Allow small OS background noise (require at least 50% of probe_size reclaimed)
    let min_expected = probe_size / 2;

    if reclaimed >= min_expected {
        SpaceSaverProbeResult {
            supported: true,
            free_before,
            free_after_write,
            free_after_truncate,
            bytes_reclaimed: reclaimed,
            reason: format!(
                "Filesystem released {} bytes on truncate (Space-saver verified).",
                reclaimed
            ),
        }
    } else {
        SpaceSaverProbeResult {
            supported: false,
            free_before,
            free_after_write,
            free_after_truncate,
            bytes_reclaimed: reclaimed,
            reason: format!(
                "Truncate reclaimed only {} bytes (expected >= {}); disabling Space-saver (possible CoW snapshot, sparse/virtual provider, or inline storage).",
                reclaimed, min_expected
            ),
        }
    }
}

/// Probes `dir` by writing a 4 MiB temporary file, syncing, measuring free space,
/// truncating to 0, syncing, and checking whether free space actually increased.
pub fn probe_space_saver_support(dir: &Path) -> Result<SpaceSaverProbeResult, StorageError> {
    fs::create_dir_all(dir)?;
    const PROBE_SIZE: usize = 4 * 1024 * 1024;

    let probe_path = dir.join(format!(".fold-space-probe-{}.tmp", std::process::id()));
    let free_before = free_bytes_at(dir)?;

    let write_res = (|| -> Result<(u64, u64), StorageError> {
        let free_after_write = {
            let mut f = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&probe_path)?;

            // Write non-zero pattern so sparse-zero optimization does not skip block allocation
            let block = vec![0xA5u8; 64 * 1024];
            for _ in 0..(PROBE_SIZE / block.len()) {
                f.write_all(&block)?;
            }
            f.sync_all()?;
            let after_w = free_bytes_at(dir)?;

            f.set_len(0)?;
            f.sync_all()?;
            after_w
        };
        // Handle closed here: Windows NTFS commits cluster deallocation on handle close
        let free_after_truncate = free_bytes_at(dir)?;
        Ok((free_after_write, free_after_truncate))
    })();

    let _ = fs::remove_file(&probe_path);
    let (free_after_write, free_after_truncate) = write_res?;

    Ok(evaluate_probe_measurements(
        free_before,
        free_after_write,
        free_after_truncate,
        PROBE_SIZE as u64,
    ))
}

#[cfg(target_os = "windows")]
pub fn free_bytes_at(dir: &Path) -> Result<u64, StorageError> {
    use std::os::windows::ffi::OsStrExt;

    extern "system" {
        fn GetDiskFreeSpaceExW(
            lpDirectoryName: *const u16,
            lpFreeBytesAvailableToCaller: *mut u64,
            lpTotalNumberOfBytes: *mut u64,
            lpTotalNumberOfFreeBytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        return Err(StorageError::Io(std::io::Error::last_os_error()));
    }
    Ok(avail)
}

#[cfg(unix)]
pub fn free_bytes_at(dir: &Path) -> Result<u64, StorageError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c_path = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| StorageError::Other("Invalid path for statvfs".into()))?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if res != 0 {
        return Err(StorageError::Io(std::io::Error::last_os_error()));
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(not(any(target_os = "windows", unix)))]
pub fn free_bytes_at(_dir: &Path) -> Result<u64, StorageError> {
    Err(StorageError::Unsupported(
        "free_bytes_at unsupported on this OS".into(),
    ))
}

// Unused File import silencer if needed
#[allow(dead_code)]
fn _keep_file_type(_: &File) {}

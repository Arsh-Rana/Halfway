use crate::error::StorageError;
use crate::traits::Storage;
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
    if dir.as_os_str().is_empty() {
        return Err(StorageError::Other(
            "Probe directory path cannot be empty".into(),
        ));
    }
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

/// Probes any `Storage` destination (e.g. Android SAF fd) using `probe_bytes` to check whether
/// `truncate(0) + sync()` actually reclaims blocks. Providers that reject truncate or fail to
/// free blocks return `supported: false` with a clear fallback reason.
pub fn probe_storage_provider_with_size(
    storage: &mut dyn Storage,
    probe_bytes: usize,
    measure_free_bytes: &dyn Fn() -> Result<u64, StorageError>,
) -> SpaceSaverProbeResult {
    let free_before = match measure_free_bytes() {
        Ok(b) => b,
        Err(e) => {
            return SpaceSaverProbeResult {
                supported: false,
                free_before: 0,
                free_after_write: 0,
                free_after_truncate: 0,
                bytes_reclaimed: 0,
                reason: format!(
                    "Destination provider cannot report free space ({}); disabling Space-saver (using Safe mode).",
                    e
                ),
            };
        }
    };

    let block = vec![0xA5u8; 64 * 1024];
    let mut written = 0usize;
    while written < probe_bytes {
        let chunk = (probe_bytes - written).min(block.len());
        if let Err(e) = storage.write_at(&block[..chunk], written as u64) {
            return SpaceSaverProbeResult {
                supported: false,
                free_before,
                free_after_write: free_before,
                free_after_truncate: free_before,
                bytes_reclaimed: 0,
                reason: format!(
                    "Destination provider failed probe write ({}); disabling Space-saver (using Safe mode).",
                    e
                ),
            };
        }
        written += chunk;
    }

    if let Err(e) = storage.sync() {
        return SpaceSaverProbeResult {
            supported: false,
            free_before,
            free_after_write: free_before,
            free_after_truncate: free_before,
            bytes_reclaimed: 0,
            reason: format!(
                "Destination provider failed probe sync ({}); disabling Space-saver (using Safe mode).",
                e
            ),
        };
    }

    let free_after_write = measure_free_bytes().unwrap_or(free_before);

    if let Err(e) = storage.truncate(0) {
        return SpaceSaverProbeResult {
            supported: false,
            free_before,
            free_after_write,
            free_after_truncate: free_after_write,
            bytes_reclaimed: 0,
            reason: format!(
                "Destination provider cannot truncate ({}); disabling Space-saver (using Safe mode).",
                e
            ),
        };
    }

    let _ = storage.sync();
    let free_after_truncate = measure_free_bytes().unwrap_or(free_after_write);

    evaluate_probe_measurements(
        free_before,
        free_after_write,
        free_after_truncate,
        probe_bytes as u64,
    )
}

/// Runs the standard 4 MiB truncate-reclaim probe on a `Storage` destination.
pub fn probe_storage_provider(
    storage: &mut dyn Storage,
    measure_free_bytes: &dyn Fn() -> Result<u64, StorageError>,
) -> SpaceSaverProbeResult {
    probe_storage_provider_with_size(storage, 4 * 1024 * 1024, measure_free_bytes)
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

pub const FAT32_MAX_FILE_BYTES: u64 = 4_294_967_295; // 4 GiB - 1

#[cfg(target_os = "windows")]
pub fn check_fat32_4gb_limit(dir: &Path, estimated_bytes: u64) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Component;

    if estimated_bytes < FAT32_MAX_FILE_BYTES {
        return None;
    }

    extern "system" {
        fn GetVolumeInformationW(
            lpRootPathName: *const u16,
            lpVolumeNameBuffer: *mut u16,
            nVolumeNameSize: u32,
            lpVolumeSerialNumber: *mut u32,
            lpMaximumComponentLength: *mut u32,
            lpFileSystemFlags: *mut u32,
            lpFileSystemNameBuffer: *mut u16,
            nFileSystemNameSize: u32,
        ) -> i32;
    }

    let root = match dir.components().next() {
        Some(Component::Prefix(p)) => format!("{}\\", p.as_os_str().to_string_lossy()),
        _ => return None,
    };
    let wide_root: Vec<u16> = std::ffi::OsStr::new(&root)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut fs_name = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            wide_root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs_name.as_mut_ptr(),
            fs_name.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = fs_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name.len());
    let fs_str = String::from_utf16_lossy(&fs_name[..len]);
    if fs_str.eq_ignore_ascii_case("FAT32") {
        Some("This drive uses FAT32, which cannot hold a single file over 4 GB. Split the output into parts or pick another drive.".to_string())
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
pub fn check_fat32_4gb_limit(_dir: &Path, _estimated_bytes: u64) -> Option<String> {
    None
}

// Unused File import silencer if needed
#[allow(dead_code)]
fn _keep_file_type(_: &File) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_space_saver_support_rejects_empty_path() {
        let err = probe_space_saver_support(Path::new("")).unwrap_err();
        assert!(matches!(err, StorageError::Other(_)));
    }
}

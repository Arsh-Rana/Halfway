use crate::error::EngineError;
use crc32fast::Hasher;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Component, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyPolicy {
    pub max_file_count: usize,
    pub max_total_size: u64,
    pub max_compression_ratio: f64,
    pub allow_symlinks_outside: bool,
}

impl Default for SafetyPolicy {
    fn default() -> Self {
        Self {
            max_file_count: 100_000,
            max_total_size: 100 * 1024 * 1024 * 1024, // 100 GiB
            max_compression_ratio: 100.0,
            allow_symlinks_outside: false,
        }
    }
}

/// Validates and normalizes an archive entry path against zip-slip, absolute paths,
/// illegal Windows characters, and Windows reserved device names.
pub fn validate_entry_path(raw_name: &str) -> Result<PathBuf, EngineError> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(EngineError::UnsafePath(format!(
            "Empty or NUL-containing path: {:?}",
            raw_name
        )));
    }

    // Reject Windows drive letters like "C:foo" or "C:\foo" and UNC paths "\\server\share"
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(EngineError::UnsafePath(format!(
            "Absolute path rejected: {}",
            raw_name
        )));
    }
    let bytes = raw_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(EngineError::UnsafePath(format!(
            "Drive-prefixed path rejected: {}",
            raw_name
        )));
    }

    let normalized = raw_name.replace('\\', "/");
    let mut clean = PathBuf::new();

    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(EngineError::UnsafePath(format!(
                "Parent traversal '..' rejected: {}",
                raw_name
            )));
        }

        // Check illegal characters on Windows
        if segment.contains(['<', '>', ':', '"', '|', '?', '*']) {
            return Err(EngineError::UnsafePath(format!(
                "Illegal Windows filename character in: {}",
                raw_name
            )));
        }

        // Reject trailing spaces or dots (Windows silently strips them, causing collisions/bypass)
        if segment.ends_with(' ') || segment.ends_with('.') {
            return Err(EngineError::UnsafePath(format!(
                "Trailing space or dot rejected in: {}",
                raw_name
            )));
        }

        // Check Windows reserved device names (with or without extension)
        let stem = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(
            stem.as_str(),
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
        ) {
            return Err(EngineError::UnsafePath(format!(
                "Windows reserved name rejected: {}",
                raw_name
            )));
        }

        // Reject control characters
        if segment.chars().any(|c| (c as u32) < 32) {
            return Err(EngineError::UnsafePath(format!(
                "Control character rejected in: {}",
                raw_name
            )));
        }

        clean.push(segment);
    }

    // Extra sanity check using std::path::Path components
    for comp in clean.components() {
        match comp {
            Component::Normal(_) => {}
            _ => {
                return Err(EngineError::UnsafePath(format!(
                    "Non-normal component in: {}",
                    raw_name
                )))
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(EngineError::UnsafePath(format!(
            "Path resolves to empty: {}",
            raw_name
        )));
    }

    Ok(clean)
}

pub fn check_zip_bomb(
    policy: &SafetyPolicy,
    file_count: usize,
    total_uncompressed: u64,
    compressed_size: u64,
    uncompressed_size: u64,
) -> Result<(), EngineError> {
    if file_count > policy.max_file_count {
        return Err(EngineError::ZipBomb(format!(
            "File count {} exceeds limit {}",
            file_count, policy.max_file_count
        )));
    }
    if total_uncompressed > policy.max_total_size {
        return Err(EngineError::ZipBomb(format!(
            "Total uncompressed size {} exceeds limit {}",
            total_uncompressed, policy.max_total_size
        )));
    }
    if compressed_size == 0 && uncompressed_size > 1024 * 1024 {
        return Err(EngineError::ZipBomb(format!(
            "Suspicious 0-byte compressed stream claiming {} uncompressed bytes",
            uncompressed_size
        )));
    }
    if compressed_size > 0 {
        let ratio = uncompressed_size as f64 / compressed_size as f64;
        if ratio > policy.max_compression_ratio && uncompressed_size > 1024 * 1024 {
            return Err(EngineError::ZipBomb(format!(
                "Compression ratio {:.1}:1 exceeds limit {:.1}:1",
                ratio, policy.max_compression_ratio
            )));
        }
    }
    Ok(())
}

pub fn compute_crc32(data: &[u8]) -> u32 {
    let mut hasher = Hasher::new();
    hasher.update(data);
    hasher.finalize()
}

pub fn compute_sha256(data: &[u8]) -> [u8; 32] {
    let mut sha = Sha256::new();
    sha.update(data);
    sha.finalize().into()
}

pub fn is_directory_entry(raw_name: &str) -> bool {
    raw_name.ends_with('/') || raw_name.ends_with('\\')
}

/// Validates a path allowing trailing slash for directory entries
pub fn validate_entry_path_or_dir(raw_name: &str) -> Result<(PathBuf, bool), EngineError> {
    let is_dir = is_directory_entry(raw_name);
    let trimmed = raw_name.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() && is_dir {
        return Err(EngineError::UnsafePath(format!(
            "Root directory entry rejected: {}",
            raw_name
        )));
    }
    let clean = validate_entry_path(trimmed)?;
    Ok((clean, is_dir))
}

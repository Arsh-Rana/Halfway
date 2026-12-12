//! Hostile-archive safety checks: path traversal, reserved names, overlap, symlinks.

use halfway_formats::ExtractUnit;
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error("Unsafe path '{path}': {reason}")]
    UnsafePath { path: String, reason: String },
    #[error("Overlapping archive byte ranges between '{a}' and '{b}'")]
    OverlappingEntries { a: String, b: String },
    #[error("Duplicate entry path '{0}'")]
    DuplicateEntry(String),
    #[error("Symlink escape detected at '{0}'")]
    SymlinkEscape(String),
}

const RESERVED_WINDOWS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn validate_rel_path(raw: &str) -> Result<PathBuf, SafetyError> {
    if raw.is_empty() {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "empty path".into(),
        });
    }
    if raw.bytes().any(|b| b == 0 || b < 0x20) {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "control or NUL byte".into(),
        });
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "absolute or UNC path".into(),
        });
    }
    // Reject Windows drive letters like C:foo
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "Windows drive prefix".into(),
        });
    }
    if raw.contains('\\') {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "backslash in archive path".into(),
        });
    }

    let trimmed = raw.trim_end_matches('/');
    let mut out = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(SafetyError::UnsafePath {
                path: raw.to_string(),
                reason: format!("disallowed path segment '{seg}'"),
            });
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if RESERVED_WINDOWS.contains(&stem.as_str()) {
            return Err(SafetyError::UnsafePath {
                path: raw.to_string(),
                reason: format!("reserved Windows name '{seg}'"),
            });
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return Err(SafetyError::UnsafePath {
                path: raw.to_string(),
                reason: "trailing dot or space".into(),
            });
        }
        out.push(seg);
    }

    if out.as_os_str().is_empty() {
        return Err(SafetyError::UnsafePath {
            path: raw.to_string(),
            reason: "resolves to empty path".into(),
        });
    }
    Ok(out)
}

pub fn check_units_safe(units: &[ExtractUnit]) -> Result<(), SafetyError> {
    let mut seen_paths = HashSet::new();
    let mut prev_end: u64 = 0;
    let mut prev_name: Option<&str> = None;

    for u in units {
        // Validate path
        let norm = validate_rel_path(&u.entry.path)?;
        let norm_key = norm.to_string_lossy().to_string();
        if !seen_paths.insert(norm_key) {
            return Err(SafetyError::DuplicateEntry(u.entry.path.clone()));
        }

        // Units are sorted by start_offset; ensure non-overlapping spans
        if let Some(pname) = prev_name {
            if u.start_offset < prev_end {
                return Err(SafetyError::OverlappingEntries {
                    a: pname.to_string(),
                    b: u.entry.path.clone(),
                });
            }
        }
        prev_end = u.end_offset;
        prev_name = Some(&u.entry.path);
    }
    Ok(())
}

pub fn ensure_no_symlink_escape(output_root: &Path, rel: &Path) -> Result<(), SafetyError> {
    let mut cur = output_root.to_path_buf();
    for comp in rel.components() {
        if let Component::Normal(part) = comp {
            cur.push(part);
            if let Ok(meta) = fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    return Err(SafetyError::SymlinkEscape(cur.to_string_lossy().to_string()));
                }
            }
        }
    }
    Ok(())
}

pub fn strip_setuid_setgid(mode: u32) -> u32 {
    mode & !0o6000
}

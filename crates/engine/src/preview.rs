use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use storage::{Storage, StorageError};
use tar::Archive;

use crate::error::EngineError;
use crate::fold_format::parse_fold_footer;
use crate::formats::{detect_format, ArchiveFormat};
use crate::zip::{decode_entry_payload, parse_central_directory, resolve_local_data_offset};

const MAX_NESTED_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewNode {
    pub name: String,
    pub format: Option<ArchiveFormat>,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub children: Vec<PreviewNode>,
}

/// Read-only in-memory Storage wrapper for inspecting nested archives without touching disk.
struct MemoryStorage {
    data: Vec<u8>,
}

impl Storage for MemoryStorage {
    fn len(&self) -> Result<u64, StorageError> {
        Ok(self.data.len() as u64)
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
        let off = offset as usize;
        if off >= self.data.len() {
            return Ok(0);
        }
        let n = buf.len().min(self.data.len() - off);
        buf[..n].copy_from_slice(&self.data[off..off + n]);
        Ok(n)
    }

    fn write_at(&mut self, _buf: &[u8], _offset: u64) -> Result<usize, StorageError> {
        Err(StorageError::Unsupported("Read-only MemoryStorage".into()))
    }

    fn truncate(&mut self, _len: u64) -> Result<(), StorageError> {
        Err(StorageError::Unsupported("Read-only MemoryStorage".into()))
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        Ok(())
    }
}

fn looks_like_nested_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"FOLD\x01")
        || bytes.starts_with(&[0x1F, 0x8B])
}

/// Recursively previews archive entries — including nested archives (`.zip`, `.tar.gz`, `.fold`) —
/// strictly in memory without extracting a single file to disk.
pub fn preview_archive_nested(
    storage: &dyn Storage,
    max_depth: usize,
) -> Result<Vec<PreviewNode>, EngineError> {
    if max_depth == 0 {
        return Ok(Vec::new());
    }

    let fmt = detect_format(storage)?;
    match fmt {
        ArchiveFormat::Zip => {
            let entries = parse_central_directory(storage)?;
            let mut nodes = Vec::with_capacity(entries.len());
            for e in entries {
                let mut children = Vec::new();
                let mut child_fmt = None;

                if max_depth > 1
                    && e.uncompressed_size > 0
                    && e.uncompressed_size <= MAX_NESTED_PREVIEW_BYTES
                {
                    if let Ok(data_off) = resolve_local_data_offset(storage, e.header_offset) {
                        let mut raw = vec![0u8; e.compressed_size as usize];
                        if storage.read_at(&mut raw, data_off).unwrap_or(0) == raw.len() {
                            if let Ok(decoded) = decode_entry_payload(
                                &raw,
                                e.compression_method,
                                e.uncompressed_size,
                                MAX_NESTED_PREVIEW_BYTES,
                            ) {
                                if looks_like_nested_archive(&decoded) {
                                    let mem = MemoryStorage { data: decoded };
                                    if let Ok(cf) = detect_format(&mem) {
                                        child_fmt = Some(cf);
                                    }
                                    if let Ok(sub) = preview_archive_nested(&mem, max_depth - 1) {
                                        children = sub;
                                    }
                                }
                            }
                        }
                    }
                }

                nodes.push(PreviewNode {
                    name: e.name,
                    format: child_fmt,
                    compressed_size: e.compressed_size,
                    uncompressed_size: e.uncompressed_size,
                    children,
                });
            }
            Ok(nodes)
        }
        ArchiveFormat::Fold => {
            let footer = parse_fold_footer(storage)?;
            let nodes = footer
                .entries
                .into_iter()
                .map(|e| PreviewNode {
                    name: e.name,
                    format: None,
                    compressed_size: e.payload_len,
                    uncompressed_size: e.plain_size,
                    children: Vec::new(),
                })
                .collect();
            Ok(nodes)
        }
        ArchiveFormat::TarGz => {
            let len = storage.len()?;
            if len > MAX_NESTED_PREVIEW_BYTES {
                return Err(EngineError::ZipBomb(
                    "tar.gz exceeds in-memory preview cap".into(),
                ));
            }
            let mut raw = vec![0u8; len as usize];
            storage.read_at(&mut raw, 0)?;
            let gz = GzDecoder::new(Cursor::new(&raw));
            let mut archive = Archive::new(gz);
            let mut nodes = Vec::new();
            for entry_res in archive
                .entries()
                .map_err(|e| EngineError::InvalidArchive(e.to_string()))?
            {
                let mut entry =
                    entry_res.map_err(|e| EngineError::InvalidArchive(e.to_string()))?;
                let name = entry
                    .path()
                    .map_err(|e| EngineError::InvalidArchive(e.to_string()))?
                    .to_string_lossy()
                    .into_owned();
                let size = entry.header().size().unwrap_or(0);
                let mut children = Vec::new();
                let mut child_fmt = None;
                if max_depth > 1 && size > 0 && size <= MAX_NESTED_PREVIEW_BYTES {
                    let mut buf = Vec::with_capacity(size as usize);
                    if entry.read_to_end(&mut buf).is_ok() && looks_like_nested_archive(&buf) {
                        let mem = MemoryStorage { data: buf };
                        if let Ok(cf) = detect_format(&mem) {
                            child_fmt = Some(cf);
                        }
                        if let Ok(sub) = preview_archive_nested(&mem, max_depth - 1) {
                            children = sub;
                        }
                    }
                }
                nodes.push(PreviewNode {
                    name,
                    format: child_fmt,
                    compressed_size: size,
                    uncompressed_size: size,
                    children,
                });
            }
            Ok(nodes)
        }
        other => Err(EngineError::UnsupportedFormat(format!(
            "Preview not implemented for {:?}",
            other
        ))),
    }
}

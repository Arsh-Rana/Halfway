use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::{Cursor, Read};
use std::path::Path;
use storage::{Journal, JournalRecord, Output, SourceManager, Storage};
use tar::{Archive, Builder, Header};

use crate::error::EngineError;
use crate::modes::{CompressSummary, DeletePolicy, ExtractSummary, OperationMode};
use crate::safety::{
    check_zip_bomb, compute_crc32, compute_sha256, validate_entry_path_or_dir, SafetyPolicy,
};

/// Extracts a `.tar.gz` sequential stream.
/// If `mode == OperationMode::SpaceSaver`, attempts hole-punching (`punch_hole`);
/// if the platform/storage does not support hole punching, safely falls back to Safe mode
/// and reports `hole_punch_fallback = true`.
pub fn extract_tar_gz(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    mode: OperationMode,
    policy: &SafetyPolicy,
) -> Result<(ExtractSummary, bool), EngineError> {
    let total_len = storage.len()?;
    let mut raw = vec![0u8; total_len as usize];
    let n = storage.read_at(&mut raw, 0)?;
    raw.truncate(n);

    let gz = GzDecoder::new(Cursor::new(&raw));
    let mut archive = Archive::new(gz);
    let mut extracted_count = 0usize;
    let mut bytes_extracted = 0u64;
    let mut total_uncompressed = 0u64;
    let mut hole_punch_fallback = false;

    let entries = archive
        .entries()
        .map_err(|e| EngineError::InvalidArchive(e.to_string()))?;
    for (idx, entry_res) in entries.enumerate() {
        let mut entry = entry_res.map_err(|e| EngineError::InvalidArchive(e.to_string()))?;
        let raw_path = entry
            .path()
            .map_err(|e| EngineError::InvalidArchive(e.to_string()))?
            .to_string_lossy()
            .into_owned();

        let (clean_path, is_dir) = validate_entry_path_or_dir(&raw_path)?;
        let size = entry
            .header()
            .size()
            .map_err(|e| EngineError::InvalidArchive(e.to_string()))?;
        total_uncompressed = total_uncompressed.saturating_add(size);
        check_zip_bomb(
            policy,
            idx + 1,
            total_uncompressed,
            total_len.max(1),
            total_uncompressed,
        )?;

        if !is_dir && !entry.header().entry_type().is_dir() {
            // Reject symlinks escaping destination
            if entry.header().entry_type().is_symlink()
                || entry.header().entry_type().is_hard_link()
            {
                return Err(EngineError::UnsafePath(format!(
                    "Symlink/hardlink rejected in tar stream: {}",
                    raw_path
                )));
            }

            let mut buf = Vec::with_capacity(size.min(16 * 1024 * 1024) as usize);
            entry.read_to_end(&mut buf)?;
            let crc = compute_crc32(&buf);
            let sha = compute_sha256(&buf);
            output.write_file_atomic(&clean_path, &buf, crc, Some(&sha))?;
            bytes_extracted = bytes_extracted.saturating_add(buf.len() as u64);
        }
        extracted_count += 1;
    }

    let mut bytes_freed = 0u64;
    if mode == OperationMode::SpaceSaver && total_len > 0 {
        // Attempt hole punching over consumed stream; fall back to Safe mode if unsupported
        if storage.punch_hole(0, total_len).is_err() {
            hole_punch_fallback = true;
        } else {
            storage.sync()?;
            bytes_freed = total_len;
        }
    } else if mode == OperationMode::MoveOnFinish {
        storage.truncate(0)?;
        storage.sync()?;
        bytes_freed = total_len;
    }

    Ok((
        ExtractSummary {
            extracted_count,
            total_entries: extracted_count,
            bytes_extracted,
            bytes_freed,
            cancelled: false,
            duplicates_linked: 0,
        },
        hole_punch_fallback,
    ))
}

/// Compresses source files into a solid `.tar.gz` archive.
/// Solid format rule: sources are deleted ONLY AFTER the whole solid block is written,
/// fsynced, and read back / verified!
pub fn compress_tar_gz(
    storage: &mut dyn Storage,
    sources: &mut dyn SourceManager,
    journal: &mut dyn Journal,
    mode: OperationMode,
    delete_policy: DeletePolicy,
    level: u32,
) -> Result<CompressSummary, EngineError> {
    let source_list = sources.list_sources()?;
    for s in &source_list {
        crate::safety::validate_entry_path(&s.rel_path)?;
    }

    if mode != OperationMode::Safe {
        journal.clear()?;
        journal.append(&JournalRecord::CompressHeader {
            sources: source_list.clone(),
        })?;
        journal.append(&JournalRecord::BeginCompress)?;
    }

    let mut gz_buf = Vec::new();
    {
        let encoder = GzEncoder::new(&mut gz_buf, Compression::new(level));
        let mut builder = Builder::new(encoder);

        for s in &source_list {
            let data = sources.read_source(Path::new(&s.rel_path))?;
            let mut header = Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, &s.rel_path, Cursor::new(&data))?;
        }
        let encoder = builder.into_inner()?;
        encoder.finish()?;
    }

    // Write full solid block and fsync
    storage.write_at(&gz_buf, 0)?;
    storage.sync()?;

    // Read back entire solid block from storage and verify every file's checksum!
    let archive_len = storage.len()?;
    let mut read_back = vec![0u8; archive_len as usize];
    storage.read_at(&mut read_back, 0)?;
    let gz = GzDecoder::new(Cursor::new(&read_back));
    let mut verify_archive = Archive::new(gz);
    let mut verified_count = 0usize;
    for (idx, entry_res) in verify_archive
        .entries()
        .map_err(|e| EngineError::InvalidArchive(e.to_string()))?
        .enumerate()
    {
        let mut entry = entry_res.map_err(|e| EngineError::InvalidArchive(e.to_string()))?;
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        let expected = &source_list[idx];
        if compute_crc32(&buf) != expected.crc32 || compute_sha256(&buf) != expected.sha256 {
            return Err(EngineError::Storage(
                storage::StorageError::Sha256Mismatch {
                    path: Path::new(&expected.rel_path).to_path_buf(),
                },
            ));
        }
        verified_count += 1;
    }

    if verified_count != source_list.len() {
        return Err(EngineError::InvalidArchive(
            "Solid tar.gz verification entry count mismatch".into(),
        ));
    }

    // Only AFTER solid block is verified, delete/recycle sources
    let mut bytes_freed = 0u64;
    if mode != OperationMode::Safe {
        for (idx, s) in source_list.iter().enumerate() {
            journal.append(&JournalRecord::CompressPacked {
                file_index: idx,
                rel_path: s.rel_path.clone(),
                archive_offset: 0,
                compressed_size: archive_len,
                crc32: s.crc32,
                sha256: s.sha256,
            })?;
            let p = Path::new(&s.rel_path);
            match delete_policy {
                DeletePolicy::PermanentDelete => sources.delete_source(p)?,
                DeletePolicy::RecycleBin => sources.recycle_source(p)?,
            }
            bytes_freed = bytes_freed.saturating_add(s.size);
        }
        journal.append(&JournalRecord::Finished)?;
    }

    Ok(CompressSummary {
        packed_count: source_list.len(),
        total_sources: source_list.len(),
        archive_bytes: archive_len,
        bytes_freed,
        cancelled: false,
    })
}

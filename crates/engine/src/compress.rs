use crc32fast::Hasher;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use storage::{Journal, JournalRecord, SourceFileInfo, SourceManager, Storage};

use crate::error::EngineError;
use crate::modes::{
    format_failure_reason, CompressSummary, DeletePolicy, FileStatus, OperationMode, ProgressEvent,
};
use crate::safety::{compute_crc32, compute_sha256, validate_entry_path};
use crate::zip::{
    build_central_directory_and_eocd, build_local_header_and_payload, decode_entry_payload,
    encode_deflate, patch_local_header_sizes, resolve_local_data_offset,
    write_local_header_placeholder, StorageReader, StorageWriter, ZipEntryBuildInfo,
    METHOD_DEFLATE, METHOD_STORED, STREAM_CHUNK_SIZE, STREAM_THRESHOLD_BYTES,
};

#[derive(Debug, Clone)]
struct PackedRecord {
    file_index: usize,
    rel_path: String,
    archive_offset: u64,
    compressed_size: u64,
    uncompressed_size: u64,
    crc32: u32,
    _sha256: [u8; 32],
    method: u16,
}

#[allow(clippy::too_many_arguments)]
pub fn compress_zip(
    storage: &mut dyn Storage,
    sources: &mut dyn SourceManager,
    journal: &mut dyn Journal,
    mode: OperationMode,
    delete_policy: DeletePolicy,
    compression_level: u32,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<CompressSummary, EngineError> {
    let source_list = sources.list_sources()?;

    // Pre-flight validation
    for s in &source_list {
        validate_entry_path(&s.rel_path)?;
    }

    if mode != OperationMode::Safe {
        journal.clear()?;
        journal.append(&JournalRecord::CompressHeader {
            sources: source_list.clone(),
        })?;
        journal.append(&JournalRecord::BeginCompress)?;
    }

    run_compress_loop(
        storage,
        sources,
        journal,
        mode,
        delete_policy,
        compression_level,
        source_list,
        HashMap::new(),
        0,
        cancel_flag,
        &mut progress_cb,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resume_compress_zip(
    storage: &mut dyn Storage,
    sources: &mut dyn SourceManager,
    journal: &mut dyn Journal,
    mode: OperationMode,
    delete_policy: DeletePolicy,
    compression_level: u32,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<CompressSummary, EngineError> {
    let records = journal.read_records()?;
    if records.is_empty() {
        return Err(EngineError::NoJournal);
    }

    let mut source_list_opt = None;
    let mut packed_map: HashMap<usize, PackedRecord> = HashMap::new();
    let mut finished = false;
    let mut next_offset = 0u64;

    for r in records {
        match r {
            JournalRecord::CompressHeader { sources: srcs } => {
                source_list_opt = Some(srcs);
            }
            JournalRecord::CompressPacked {
                file_index,
                rel_path,
                archive_offset,
                compressed_size,
                crc32,
                sha256,
            } => {
                let uncomp = source_list_opt
                    .as_ref()
                    .and_then(|v| v.get(file_index))
                    .map(|s| s.size)
                    .unwrap_or(0);

                // Resolve exact end offset of this entry inside storage
                let data_off = resolve_local_data_offset(storage, archive_offset)?;
                let end_off = data_off + compressed_size;
                if end_off > next_offset {
                    next_offset = end_off;
                }

                // Determine method stored in LFH
                let mut lfh_method = [0u8; 2];
                storage.read_at(&mut lfh_method, archive_offset + 8)?;
                let method = u16::from_le_bytes(lfh_method);

                packed_map.insert(
                    file_index,
                    PackedRecord {
                        file_index,
                        rel_path,
                        archive_offset,
                        compressed_size,
                        uncompressed_size: uncomp,
                        crc32,
                        _sha256: sha256,
                        method,
                    },
                );
            }
            JournalRecord::Finished => {
                finished = true;
            }
            _ => {}
        }
    }

    let source_list = source_list_opt.ok_or(EngineError::NoJournal)?;
    if finished {
        let archive_len = storage.len()?;
        return Ok(CompressSummary {
            packed_count: packed_map.len(),
            total_sources: source_list.len(),
            archive_bytes: archive_len,
            bytes_freed: source_list.iter().map(|s| s.size).sum(),
            cancelled: false,
        });
    }

    // Idempotent cleanup: if crash occurred right after CompressPacked journal append
    // and before source deletion in SpaceSaver mode, delete/recycle that source now.
    if mode == OperationMode::SpaceSaver {
        for packed in packed_map.values() {
            let p = Path::new(&packed.rel_path);
            if sources.source_exists(p) {
                match delete_policy {
                    DeletePolicy::PermanentDelete => sources.delete_source(p)?,
                    DeletePolicy::RecycleBin => sources.recycle_source(p)?,
                }
            }
        }
    }

    // Truncate any un-journaled trailing garbage from a mid-write crash
    storage.truncate(next_offset)?;
    storage.sync()?;

    run_compress_loop(
        storage,
        sources,
        journal,
        mode,
        delete_policy,
        compression_level,
        source_list,
        packed_map,
        next_offset,
        cancel_flag,
        &mut progress_cb,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_compress_loop(
    storage: &mut dyn Storage,
    sources: &mut dyn SourceManager,
    journal: &mut dyn Journal,
    mode: OperationMode,
    delete_policy: DeletePolicy,
    compression_level: u32,
    source_list: Vec<SourceFileInfo>,
    mut packed_map: HashMap<usize, PackedRecord>,
    mut current_offset: u64,
    cancel_flag: Option<&AtomicBool>,
    progress_cb: &mut Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<CompressSummary, EngineError> {
    let total_sources = source_list.len();
    let total_source_bytes: u64 = source_list.iter().map(|s| s.size).sum();
    let mut bytes_freed: u64 = packed_map.values().map(|p| p.uncompressed_size).sum();
    let mut peak_extra_bytes = 0u64;

    for (idx, src) in source_list.iter().enumerate() {
        if packed_map.contains_key(&idx) {
            continue;
        }

        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                if mode == OperationMode::SpaceSaver {
                    finalize_zip_index(storage, &packed_map, current_offset)?;
                    journal.append(&JournalRecord::Finished)?;
                }
                let archive_len = storage.len()?;
                return Ok(CompressSummary {
                    packed_count: packed_map.len(),
                    total_sources,
                    archive_bytes: archive_len,
                    bytes_freed,
                    cancelled: true,
                });
            }
        }

        let emit_compress_event = |cb_opt: &mut Option<&mut dyn FnMut(ProgressEvent)>,
                                   done: usize,
                                   freed: u64,
                                   processed: u64,
                                   peak: &mut u64,
                                   status: Option<FileStatus>,
                                   reason: Option<String>,
                                   jseq: Option<u64>| {
            if let Some(cb) = cb_opt.as_deref_mut() {
                let bytes_left = total_source_bytes.saturating_sub(freed);
                *peak = (*peak).max((bytes_left + processed).saturating_sub(total_source_bytes));
                cb(ProgressEvent {
                    done,
                    total: total_sources,
                    bytes_freed: freed,
                    bytes_left,
                    bytes_processed: processed,
                    peak_extra_bytes: *peak,
                    current_file: src.rel_path.clone(),
                    entry_index: Some(idx),
                    file_status: status,
                    failure_reason: reason,
                    journal_seq: jseq,
                });
            }
        };

        emit_compress_event(
            progress_cb,
            packed_map.len(),
            bytes_freed,
            current_offset,
            &mut peak_extra_bytes,
            Some(FileStatus::Decoding),
            None,
            journal.last_synced_record(),
        );

        let src_path = Path::new(&src.rel_path);
        let entry_offset = current_offset;
        let (method, src_crc, src_sha, packed_size, next_offset) = if src.size
            > STREAM_THRESHOLD_BYTES
        {
            let method = if compression_level > 0 {
                METHOD_DEFLATE
            } else {
                METHOD_STORED
            };
            let data_offset = write_local_header_placeholder(
                storage,
                entry_offset,
                &src.rel_path,
                method,
                src.crc32,
                src.size,
            )?;

            let mut reader = sources.open_source_reader(src_path)?;
            let mut src_crc_hasher = Hasher::new();
            let mut src_sha_hasher = Sha256::new();
            let mut chunk_buf = vec![0u8; STREAM_CHUNK_SIZE];
            let mut total_read = 0u64;

            let packed_size = {
                let mut writer = StorageWriter::new(storage, data_offset);
                if method == METHOD_DEFLATE {
                    let mut encoder =
                        DeflateEncoder::new(&mut writer, Compression::new(compression_level));
                    loop {
                        let n = reader.read(&mut chunk_buf)?;
                        if n == 0 {
                            break;
                        }
                        total_read += n as u64;
                        src_crc_hasher.update(&chunk_buf[..n]);
                        src_sha_hasher.update(&chunk_buf[..n]);
                        encoder.write_all(&chunk_buf[..n])?;
                    }
                    encoder.finish()?;
                } else {
                    loop {
                        let n = reader.read(&mut chunk_buf)?;
                        if n == 0 {
                            break;
                        }
                        total_read += n as u64;
                        src_crc_hasher.update(&chunk_buf[..n]);
                        src_sha_hasher.update(&chunk_buf[..n]);
                        writer.write_all(&chunk_buf[..n])?;
                    }
                }
                writer.bytes_written()
            };

            let src_crc = src_crc_hasher.finalize();
            let src_sha: [u8; 32] = src_sha_hasher.finalize().into();
            if total_read != src.size || src_crc != src.crc32 || src_sha != src.sha256 {
                let _ = storage.truncate(entry_offset);
                let err = EngineError::Storage(storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                });
                emit_compress_event(
                    progress_cb,
                    packed_map.len(),
                    bytes_freed,
                    current_offset,
                    &mut peak_extra_bytes,
                    Some(FileStatus::Failed),
                    Some(format_failure_reason(&err)),
                    journal.last_synced_record(),
                );
                return Err(err);
            }

            patch_local_header_sizes(
                storage,
                entry_offset,
                src.rel_path.len(),
                packed_size,
                src.size,
            )?;
            storage.sync()?;

            emit_compress_event(
                progress_cb,
                packed_map.len(),
                bytes_freed,
                current_offset,
                &mut peak_extra_bytes,
                Some(FileStatus::Verifying),
                None,
                journal.last_synced_record(),
            );

            // MANDATORY READ-BACK VERIFICATION in 1 MiB chunks without whole-file buffering
            let data_off = resolve_local_data_offset(storage, entry_offset)?;
            let mut verify_crc_hasher = Hasher::new();
            let mut verify_sha_hasher = Sha256::new();
            let mut verify_len = 0u64;

            if method == METHOD_DEFLATE {
                let sr = StorageReader::new(storage, data_off, packed_size);
                let mut decoder = DeflateDecoder::new(sr);
                loop {
                    let n = decoder.read(&mut chunk_buf).map_err(|e| {
                        EngineError::InvalidArchive(format!(
                            "Read-back deflate verification failed: {}",
                            e
                        ))
                    })?;
                    if n == 0 {
                        break;
                    }
                    verify_len += n as u64;
                    verify_crc_hasher.update(&chunk_buf[..n]);
                    verify_sha_hasher.update(&chunk_buf[..n]);
                }
            } else {
                let mut sr = StorageReader::new(storage, data_off, packed_size);
                loop {
                    let n = sr.read(&mut chunk_buf)?;
                    if n == 0 {
                        break;
                    }
                    verify_len += n as u64;
                    verify_crc_hasher.update(&chunk_buf[..n]);
                    verify_sha_hasher.update(&chunk_buf[..n]);
                }
            }

            let verify_crc = verify_crc_hasher.finalize();
            let verify_sha: [u8; 32] = verify_sha_hasher.finalize().into();
            if verify_len != src.size || verify_crc != src_crc || verify_sha != src_sha {
                let err = EngineError::Storage(storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                });
                emit_compress_event(
                    progress_cb,
                    packed_map.len(),
                    bytes_freed,
                    current_offset,
                    &mut peak_extra_bytes,
                    Some(FileStatus::Failed),
                    Some(format_failure_reason(&err)),
                    journal.last_synced_record(),
                );
                return Err(err);
            }

            (
                method,
                src_crc,
                src_sha,
                packed_size,
                data_offset + packed_size,
            )
        } else {
            let raw_data = sources.read_source(src_path)?;

            // Verify source integrity against scan metadata
            let src_crc = compute_crc32(&raw_data);
            let src_sha = compute_sha256(&raw_data);
            if src_crc != src.crc32 || src_sha != src.sha256 {
                let err = EngineError::Storage(storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                });
                emit_compress_event(
                    progress_cb,
                    packed_map.len(),
                    bytes_freed,
                    current_offset,
                    &mut peak_extra_bytes,
                    Some(FileStatus::Failed),
                    Some(format_failure_reason(&err)),
                    journal.last_synced_record(),
                );
                return Err(err);
            }

            // Compress (use Deflate if level > 0 and it reduces size, otherwise Stored)
            let (method, payload) = if compression_level > 0 {
                let deflated = encode_deflate(&raw_data, compression_level)?;
                if deflated.len() < raw_data.len() {
                    (METHOD_DEFLATE, deflated)
                } else {
                    (METHOD_STORED, raw_data.clone())
                }
            } else {
                (METHOD_STORED, raw_data.clone())
            };

            let entry_blob = build_local_header_and_payload(
                &src.rel_path,
                method,
                src_crc,
                &payload,
                raw_data.len() as u64,
            );

            storage.write_at(&entry_blob, entry_offset)?;
            storage.sync()?;

            emit_compress_event(
                progress_cb,
                packed_map.len(),
                bytes_freed,
                current_offset,
                &mut peak_extra_bytes,
                Some(FileStatus::Verifying),
                None,
                journal.last_synced_record(),
            );

            // MANDATORY READ-BACK VERIFICATION before journal PACKED or deleting source!
            let data_off = resolve_local_data_offset(storage, entry_offset)?;
            let mut read_back = vec![0u8; payload.len()];
            let read_n = storage.read_at(&mut read_back, data_off)?;
            if read_n < payload.len() {
                let err = EngineError::InvalidArchive("Read-back verification truncated".into());
                emit_compress_event(
                    progress_cb,
                    packed_map.len(),
                    bytes_freed,
                    current_offset,
                    &mut peak_extra_bytes,
                    Some(FileStatus::Failed),
                    Some(format_failure_reason(&err)),
                    journal.last_synced_record(),
                );
                return Err(err);
            }

            let decoded =
                decode_entry_payload(&read_back, method, raw_data.len() as u64, u64::MAX)?;
            let verify_crc = compute_crc32(&decoded);
            let verify_sha = compute_sha256(&decoded);
            if verify_crc != src_crc || verify_sha != src_sha {
                let err = EngineError::Storage(storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                });
                emit_compress_event(
                    progress_cb,
                    packed_map.len(),
                    bytes_freed,
                    current_offset,
                    &mut peak_extra_bytes,
                    Some(FileStatus::Failed),
                    Some(format_failure_reason(&err)),
                    journal.last_synced_record(),
                );
                return Err(err);
            }

            let packed_size = payload.len() as u64;
            (
                method,
                src_crc,
                src_sha,
                packed_size,
                entry_offset + entry_blob.len() as u64,
            )
        };

        current_offset = next_offset;

        if mode != OperationMode::Safe {
            journal.append(&JournalRecord::CompressPacked {
                file_index: idx,
                rel_path: src.rel_path.clone(),
                archive_offset: entry_offset,
                compressed_size: packed_size,
                crc32: src_crc,
                sha256: src_sha,
            })?;
        }

        packed_map.insert(
            idx,
            PackedRecord {
                file_index: idx,
                rel_path: src.rel_path.clone(),
                archive_offset: entry_offset,
                compressed_size: packed_size,
                uncompressed_size: src.size,
                crc32: src_crc,
                _sha256: src_sha,
                method,
            },
        );

        // Deletion is ALWAYS the last step for a file in SpaceSaver mode
        if mode == OperationMode::SpaceSaver {
            match delete_policy {
                DeletePolicy::PermanentDelete => sources.delete_source(src_path)?,
                DeletePolicy::RecycleBin => sources.recycle_source(src_path)?,
            }
            bytes_freed = bytes_freed.saturating_add(src.size);
        }

        emit_compress_event(
            progress_cb,
            packed_map.len(),
            bytes_freed,
            current_offset,
            &mut peak_extra_bytes,
            Some(FileStatus::Done),
            None,
            journal.last_synced_record(),
        );
    }

    finalize_zip_index(storage, &packed_map, current_offset)?;

    if mode == OperationMode::MoveOnFinish {
        for src in &source_list {
            let p = Path::new(&src.rel_path);
            if sources.source_exists(p) {
                match delete_policy {
                    DeletePolicy::PermanentDelete => sources.delete_source(p)?,
                    DeletePolicy::RecycleBin => sources.recycle_source(p)?,
                }
                bytes_freed = bytes_freed.saturating_add(src.size);
            }
        }
    }

    if mode != OperationMode::Safe {
        journal.append(&JournalRecord::Finished)?;
    }

    let archive_bytes = storage.len()?;
    Ok(CompressSummary {
        packed_count: packed_map.len(),
        total_sources,
        archive_bytes,
        bytes_freed,
        cancelled: false,
    })
}

fn finalize_zip_index(
    storage: &mut dyn Storage,
    packed_map: &HashMap<usize, PackedRecord>,
    cd_offset: u64,
) -> Result<(), EngineError> {
    let mut sorted_records: Vec<&PackedRecord> = packed_map.values().collect();
    sorted_records.sort_by_key(|r| r.file_index);

    let build_infos: Vec<ZipEntryBuildInfo> = sorted_records
        .iter()
        .map(|r| ZipEntryBuildInfo {
            name: r.rel_path.clone(),
            compression_method: r.method,
            crc32: r.crc32,
            compressed_size: r.compressed_size,
            uncompressed_size: r.uncompressed_size,
            local_header_offset: r.archive_offset,
        })
        .collect();

    let cd_bytes = build_central_directory_and_eocd(&build_infos, cd_offset);
    storage.write_at(&cd_bytes, cd_offset)?;
    storage.sync()?;
    Ok(())
}

/// Finalizes an interrupted compression job by writing a valid ZIP Central Directory
/// for the entries already packed and marking the journal `Finished`.
pub fn finalize_partial_compress(
    storage: &mut dyn Storage,
    journal: &mut dyn Journal,
) -> Result<usize, EngineError> {
    let records = journal.read_records()?;
    let mut packed_records: Vec<ZipEntryBuildInfo> = Vec::new();
    let mut cd_offset = 0u64;
    let mut finished = false;
    let mut source_sizes: HashMap<usize, u64> = HashMap::new();

    for r in records {
        match r {
            JournalRecord::CompressHeader { sources } => {
                for (i, s) in sources.iter().enumerate() {
                    source_sizes.insert(i, s.size);
                }
            }
            JournalRecord::CompressPacked {
                file_index,
                rel_path,
                archive_offset,
                compressed_size,
                crc32,
                ..
            } => {
                let data_off = resolve_local_data_offset(storage, archive_offset)?;
                let mut method_buf = [0u8; 2];
                let compression_method =
                    if storage.read_at(&mut method_buf, archive_offset + 8)? == 2 {
                        u16::from_le_bytes(method_buf)
                    } else {
                        METHOD_DEFLATE
                    };
                let end_off = data_off.saturating_add(compressed_size);
                cd_offset = cd_offset.max(end_off);
                packed_records.push(ZipEntryBuildInfo {
                    name: rel_path,
                    compression_method,
                    crc32,
                    compressed_size,
                    uncompressed_size: *source_sizes.get(&file_index).unwrap_or(&compressed_size),
                    local_header_offset: archive_offset,
                });
            }
            JournalRecord::Finished => finished = true,
            _ => {}
        }
    }

    if !finished && !packed_records.is_empty() {
        let cd_bytes = build_central_directory_and_eocd(&packed_records, cd_offset);
        storage.write_at(&cd_bytes, cd_offset)?;
        storage.sync()?;
        journal.append(&JournalRecord::Finished)?;
    } else if !finished {
        journal.append(&JournalRecord::Finished)?;
    }

    Ok(packed_records.len())
}

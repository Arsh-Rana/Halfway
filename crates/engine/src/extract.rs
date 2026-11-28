use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use storage::{Journal, JournalEntryMeta, JournalRecord, Output, Storage};

use crate::error::EngineError;
use crate::modes::{DryRunReport, ExtractSummary, OperationMode, ProgressEvent, RecoveryState};
use crate::safety::{
    check_zip_bomb, compute_crc32, compute_sha256, is_directory_entry, validate_entry_path_or_dir,
    SafetyPolicy,
};
use crate::zip::{
    build_central_directory_and_eocd, decode_entry_payload, parse_central_directory,
    resolve_local_data_offset, ZipEntryBuildInfo,
};

pub fn inspect_recovery_state(journal: &dyn Journal) -> Result<RecoveryState, EngineError> {
    let records = journal.read_records()?;
    if records.is_empty() {
        return Ok(RecoveryState::Fresh);
    }

    let mut direction = String::new();
    let mut total = 0usize;
    let mut completed = 0usize;
    let mut finished = false;

    for r in records {
        match r {
            JournalRecord::ExtractHeader { entries, .. } => {
                direction = "extract".to_string();
                total = entries.len();
            }
            JournalRecord::ExtractDone { .. } => completed += 1,
            JournalRecord::CompressHeader { sources } => {
                direction = "compress".to_string();
                total = sources.len();
            }
            JournalRecord::CompressPacked { .. } => completed += 1,
            JournalRecord::Finished => finished = true,
            _ => {}
        }
    }

    if finished {
        Ok(RecoveryState::Finished)
    } else if !direction.is_empty() {
        Ok(RecoveryState::InProgress {
            direction,
            completed,
            total,
        })
    } else {
        Ok(RecoveryState::Fresh)
    }
}

pub fn dry_run_extract(
    storage: &dyn Storage,
    policy: &SafetyPolicy,
) -> Result<DryRunReport, EngineError> {
    let entries = parse_central_directory(storage)?;
    let archive_len = storage.len()?;
    let mut total_uncompressed = 0u64;
    let mut total_compressed = 0u64;
    let mut unsafe_paths = Vec::new();

    for e in &entries {
        if validate_entry_path_or_dir(&e.name).is_err() {
            unsafe_paths.push(e.name.clone());
        }
        total_uncompressed = total_uncompressed.saturating_add(e.uncompressed_size);
        total_compressed = total_compressed.saturating_add(e.compressed_size);
    }

    let _ = policy;
    let max_entry_uncomp = entries
        .iter()
        .map(|e| e.uncompressed_size)
        .max()
        .unwrap_or(0);

    Ok(DryRunReport {
        file_count: entries.len(),
        total_uncompressed,
        total_compressed,
        unsafe_paths,
        space_needed_safe: archive_len + total_uncompressed,
        space_needed_space_saver: archive_len.max(total_uncompressed) + max_entry_uncomp,
    })
}

pub fn verify_only_extract(
    storage: &dyn Storage,
    policy: &SafetyPolicy,
) -> Result<usize, EngineError> {
    let entries = parse_central_directory(storage)?;
    let mut total_uncompressed = 0u64;

    for (idx, e) in entries.iter().enumerate() {
        let (_, _is_dir) = validate_entry_path_or_dir(&e.name)?;
        total_uncompressed = total_uncompressed.saturating_add(e.uncompressed_size);
        check_zip_bomb(
            policy,
            idx + 1,
            total_uncompressed,
            e.compressed_size,
            e.uncompressed_size,
        )?;
        let data_off = resolve_local_data_offset(storage, e.header_offset)?;
        let mut raw = vec![0u8; e.compressed_size as usize];
        let n = storage.read_at(&mut raw, data_off)?;
        if n < raw.len() {
            return Err(EngineError::InvalidArchive(format!(
                "Truncated payload for {}",
                e.name
            )));
        }
        let decoded = decode_entry_payload(
            &raw,
            e.compression_method,
            e.uncompressed_size,
            policy.max_total_size,
        )?;
        let actual_crc = compute_crc32(&decoded);
        if actual_crc != e.crc32 {
            return Err(EngineError::Storage(storage::StorageError::CrcMismatch {
                expected_crc: e.crc32,
                actual_crc,
            }));
        }
    }

    Ok(entries.len())
}

#[allow(clippy::too_many_arguments)]
pub fn extract_zip(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    mode: OperationMode,
    policy: &SafetyPolicy,
    selected_indices: Option<&HashSet<usize>>,
    enable_dedup: bool,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    let entries = parse_central_directory(storage)?;
    let original_len = storage.len()?;

    // Pre-flight validation on ALL entries before any destructive operation
    let mut total_uncompressed = 0u64;
    for (idx, e) in entries.iter().enumerate() {
        validate_entry_path_or_dir(&e.name)?;
        total_uncompressed = total_uncompressed.saturating_add(e.uncompressed_size);
        check_zip_bomb(
            policy,
            idx + 1,
            total_uncompressed,
            e.compressed_size,
            e.uncompressed_size,
        )?;
    }

    if mode == OperationMode::SpaceSaver {
        journal.clear()?;
        journal.append(&JournalRecord::ExtractHeader {
            original_archive_len: original_len,
            entries: entries.clone(),
        })?;
        journal.append(&JournalRecord::BeginExtract)?;
    }

    run_extract_loop(
        storage,
        output,
        journal,
        mode,
        policy,
        entries,
        original_len,
        HashSet::new(),
        selected_indices,
        enable_dedup,
        cancel_flag,
        &mut progress_cb,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resume_extract_zip(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    mode: OperationMode,
    policy: &SafetyPolicy,
    enable_dedup: bool,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    let records = journal.read_records()?;
    if records.is_empty() {
        return Err(EngineError::NoJournal);
    }

    let mut entries_opt = None;
    let mut original_len = 0u64;
    let mut done_set = HashSet::new();
    let mut finished = false;
    let mut lowest_truncated_to = u64::MAX;

    for rec in records {
        match rec {
            JournalRecord::ExtractHeader {
                original_archive_len,
                entries,
            } => {
                original_len = original_archive_len;
                entries_opt = Some(entries);
            }
            JournalRecord::ExtractDone {
                entry_index,
                truncated_to,
                ..
            } => {
                done_set.insert(entry_index);
                if truncated_to < lowest_truncated_to {
                    lowest_truncated_to = truncated_to;
                }
            }
            JournalRecord::Finished => {
                finished = true;
            }
            _ => {}
        }
    }

    let entries = entries_opt.ok_or(EngineError::NoJournal)?;
    if finished {
        return Ok(ExtractSummary {
            extracted_count: done_set.len(),
            total_entries: entries.len(),
            bytes_extracted: entries.iter().map(|e| e.uncompressed_size).sum(),
            bytes_freed: original_len,
            cancelled: false,
            duplicates_linked: 0,
        });
    }

    // Idempotent truncate recovery: if a crash happened right after ExtractDone
    // and before storage.truncate(), complete that truncation now.
    if mode == OperationMode::SpaceSaver && lowest_truncated_to < u64::MAX {
        let cur_len = storage.len()?;
        if cur_len > lowest_truncated_to {
            storage.truncate(lowest_truncated_to)?;
            storage.sync()?;
        }
    }

    run_extract_loop(
        storage,
        output,
        journal,
        mode,
        policy,
        entries,
        original_len,
        done_set,
        None,
        enable_dedup,
        cancel_flag,
        &mut progress_cb,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_extract_loop(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    mode: OperationMode,
    policy: &SafetyPolicy,
    entries: Vec<JournalEntryMeta>,
    original_len: u64,
    mut done_set: HashSet<usize>,
    selected_indices: Option<&HashSet<usize>>,
    enable_dedup: bool,
    cancel_flag: Option<&AtomicBool>,
    progress_cb: &mut Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    // Sort entries by header_offset descending (reverse order)
    let mut sorted = entries.clone();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.header_offset));

    let target_indices: BTreeSet<usize> = match selected_indices {
        Some(sel) => sel.iter().copied().collect(),
        None => entries.iter().map(|e| e.index).collect(),
    };

    let total_targets = target_indices.len();
    let mut extracted_count = done_set.len();
    let mut bytes_extracted = 0u64;
    let mut duplicates_linked = 0usize;
    let mut seen_hashes: HashMap<[u8; 32], PathBuf> = HashMap::new();

    // Track which entries are still remaining in the archive (not extracted/truncated)
    // Used when cancelling or doing selective extraction to rewrite a valid Central Directory.
    let mut contiguous_tail_offset = storage.len()?;
    let mut can_truncate_tail = true;

    for entry in &sorted {
        if done_set.contains(&entry.index) {
            if entry.header_offset < contiguous_tail_offset {
                contiguous_tail_offset = entry.header_offset;
            }
            continue;
        }

        if !target_indices.contains(&entry.index) {
            // Selective extraction skipped this entry; we cannot truncate before its end
            can_truncate_tail = false;
            continue;
        }

        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                if mode == OperationMode::SpaceSaver {
                    rewrite_remaining_central_directory(storage, &entries, &done_set)?;
                }
                let cur_len = storage.len()?;
                return Ok(ExtractSummary {
                    extracted_count,
                    total_entries: entries.len(),
                    bytes_extracted,
                    bytes_freed: original_len.saturating_sub(cur_len),
                    cancelled: true,
                    duplicates_linked,
                });
            }
        }

        let (clean_path, is_dir) = validate_entry_path_or_dir(&entry.name)?;
        if !is_dir && !is_directory_entry(&entry.name) {
            let data_off = resolve_local_data_offset(storage, entry.header_offset)?;
            let mut raw = vec![0u8; entry.compressed_size as usize];
            let read_n = storage.read_at(&mut raw, data_off)?;
            if read_n < raw.len() {
                return Err(EngineError::InvalidArchive(format!(
                    "Truncated data for entry {}",
                    entry.name
                )));
            }

            let decoded = decode_entry_payload(
                &raw,
                entry.compression_method,
                entry.uncompressed_size,
                policy.max_total_size,
            )?;

            let actual_crc = compute_crc32(&decoded);
            if actual_crc != entry.crc32 {
                return Err(EngineError::Storage(storage::StorageError::CrcMismatch {
                    expected_crc: entry.crc32,
                    actual_crc,
                }));
            }

            let sha = compute_sha256(&decoded);

            let mut linked = false;
            if enable_dedup {
                if let Some(existing_path) = seen_hashes.get(&sha) {
                    if output.file_exists(existing_path)
                        && output.hard_link(existing_path, &clean_path).is_ok()
                    {
                        linked = true;
                        duplicates_linked += 1;
                    }
                }
            }

            if !linked {
                output.write_file_atomic(&clean_path, &decoded, entry.crc32, Some(&sha))?;
                if enable_dedup {
                    seen_hashes.entry(sha).or_insert_with(|| clean_path.clone());
                }
            }

            bytes_extracted = bytes_extracted.saturating_add(decoded.len() as u64);
        }

        extracted_count += 1;
        done_set.insert(entry.index);

        if mode == OperationMode::SpaceSaver {
            let new_truncate_target = if can_truncate_tail {
                entry.header_offset
            } else {
                contiguous_tail_offset
            };

            journal.append(&JournalRecord::ExtractDone {
                entry_index: entry.index,
                name: entry.name.clone(),
                offset: entry.header_offset,
                truncated_to: new_truncate_target,
            })?;

            // Truncate is ALWAYS the last step for an entry!
            if can_truncate_tail {
                storage.truncate(entry.header_offset)?;
                storage.sync()?;
                contiguous_tail_offset = entry.header_offset;
            }
        }

        if let Some(cb) = progress_cb.as_deref_mut() {
            let cur_len = storage.len().unwrap_or(0);
            cb(ProgressEvent {
                done: extracted_count,
                total: total_targets,
                bytes_freed: original_len.saturating_sub(cur_len),
                bytes_remaining: cur_len,
                current_file: entry.name.clone(),
            });
        }
    }

    match mode {
        OperationMode::Safe => {}
        OperationMode::SpaceSaver => {
            if selected_indices.is_some() && done_set.len() < entries.len() {
                rewrite_remaining_central_directory(storage, &entries, &done_set)?;
            } else {
                storage.truncate(0)?;
                storage.sync()?;
            }
            journal.append(&JournalRecord::Finished)?;
        }
        OperationMode::MoveOnFinish => {
            // Only remove archive content after all entries are extracted and verified
            storage.truncate(0)?;
            storage.sync()?;
        }
    }

    let final_len = storage.len()?;
    Ok(ExtractSummary {
        extracted_count,
        total_entries: entries.len(),
        bytes_extracted,
        bytes_freed: original_len.saturating_sub(final_len),
        cancelled: false,
        duplicates_linked,
    })
}

/// Rewrites a valid ZIP Central Directory + EOCD at the end of remaining non-extracted entries.
pub fn rewrite_remaining_central_directory(
    storage: &mut dyn Storage,
    all_entries: &[JournalEntryMeta],
    done_set: &HashSet<usize>,
) -> Result<(), EngineError> {
    let mut remaining: Vec<&JournalEntryMeta> = all_entries
        .iter()
        .filter(|e| !done_set.contains(&e.index))
        .collect();
    remaining.sort_by_key(|e| e.header_offset);

    if remaining.is_empty() {
        storage.truncate(0)?;
        storage.sync()?;
        return Ok(());
    }

    let last = remaining.last().unwrap();
    let last_data_off = resolve_local_data_offset(storage, last.header_offset)?;
    let cd_offset = last_data_off + last.compressed_size;

    let build_infos: Vec<ZipEntryBuildInfo> = remaining
        .iter()
        .map(|e| ZipEntryBuildInfo {
            name: e.name.clone(),
            compression_method: e.compression_method,
            crc32: e.crc32,
            compressed_size: e.compressed_size,
            uncompressed_size: e.uncompressed_size,
            local_header_offset: e.header_offset,
        })
        .collect();

    let cd_bytes = build_central_directory_and_eocd(&build_infos, cd_offset);
    storage.truncate(cd_offset)?;
    storage.write_at(&cd_bytes, cd_offset)?;
    storage.sync()?;
    Ok(())
}

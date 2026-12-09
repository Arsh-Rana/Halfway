use crc32fast::Hasher;
use flate2::read::DeflateDecoder;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use storage::{Journal, JournalEntryMeta, JournalRecord, Output, Storage};

use crate::error::EngineError;
use crate::modes::{
    format_failure_reason, format_human_bytes, DryRunReport, ExtractOptions, ExtractSummary,
    FileStatus, OperationMode, ProgressEvent, RecoveryReport, RecoveryState,
};
use crate::safety::{
    check_zip_bomb, compute_crc32, compute_sha256, is_directory_entry, validate_entry_path_or_dir,
    SafetyPolicy,
};
use crate::zip::{
    build_central_directory_and_eocd, decode_entry_payload, parse_central_directory,
    resolve_local_data_offset, StorageReader, ZipEntryBuildInfo, METHOD_DEFLATE, METHOD_STORED,
    STREAM_CHUNK_SIZE, STREAM_THRESHOLD_BYTES,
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

fn summarize_names(names: &[String]) -> String {
    if names.is_empty() {
        return "none".into();
    }
    if names.len() <= 3 {
        names.join(", ")
    } else {
        format!(
            "{}, {}, {} (+{} more)",
            names[0],
            names[1],
            names[2],
            names.len() - 3
        )
    }
}

/// Produces a human-readable summary explaining exactly which files were kept and what remains.
pub fn describe_recovery_state(journal: &dyn Journal) -> Result<RecoveryReport, EngineError> {
    let records = journal.read_records()?;
    if records.is_empty() {
        return Ok(RecoveryReport {
            state: RecoveryState::Fresh,
            direction: String::new(),
            completed_items: Vec::new(),
            remaining_items: Vec::new(),
            bytes_preserved: 0,
            plain_language_summary: "No interrupted job found.".into(),
        });
    }

    let mut direction = String::new();
    let mut extract_entries = Vec::new();
    let mut compress_sources = Vec::new();
    let mut done_indices = HashSet::new();
    let mut packed_indices = HashSet::new();
    let mut finished = false;

    for r in records {
        match r {
            JournalRecord::ExtractHeader { entries, .. } => {
                direction = "extract".to_string();
                extract_entries = entries;
            }
            JournalRecord::ExtractDone { entry_index, .. } => {
                done_indices.insert(entry_index);
            }
            JournalRecord::CompressHeader { sources } => {
                direction = "compress".to_string();
                compress_sources = sources;
            }
            JournalRecord::CompressPacked { file_index, .. } => {
                packed_indices.insert(file_index);
            }
            JournalRecord::Finished => finished = true,
            _ => {}
        }
    }

    if finished {
        return Ok(RecoveryReport {
            state: RecoveryState::Finished,
            direction: direction.clone(),
            completed_items: Vec::new(),
            remaining_items: Vec::new(),
            bytes_preserved: 0,
            plain_language_summary: format!(
                "Previous {} job completed cleanly; all files verified.",
                direction
            ),
        });
    }

    if direction == "extract" {
        let mut completed_items = Vec::new();
        let mut remaining_items = Vec::new();
        let mut bytes_preserved = 0u64;
        for e in &extract_entries {
            if done_indices.contains(&e.index) {
                completed_items.push(e.name.clone());
                bytes_preserved = bytes_preserved.saturating_add(e.uncompressed_size);
            } else {
                remaining_items.push(e.name.clone());
            }
        }
        let summary = format!(
            "Interrupted extract: {} of {} file(s) ({}) are safely extracted on disk ({}). {} remaining file(s) ({}) are still intact inside the archive.",
            completed_items.len(),
            extract_entries.len(),
            format_human_bytes(bytes_preserved),
            summarize_names(&completed_items),
            remaining_items.len(),
            summarize_names(&remaining_items),
        );
        return Ok(RecoveryReport {
            state: RecoveryState::InProgress {
                direction: "extract".into(),
                completed: completed_items.len(),
                total: extract_entries.len(),
            },
            direction: "extract".into(),
            completed_items,
            remaining_items,
            bytes_preserved,
            plain_language_summary: summary,
        });
    }

    if direction == "compress" {
        let mut completed_items = Vec::new();
        let mut remaining_items = Vec::new();
        let mut bytes_preserved = 0u64;
        for (idx, s) in compress_sources.iter().enumerate() {
            if packed_indices.contains(&idx) {
                completed_items.push(s.rel_path.clone());
                bytes_preserved = bytes_preserved.saturating_add(s.size);
            } else {
                remaining_items.push(s.rel_path.clone());
            }
        }
        let summary = format!(
            "Interrupted compress: {} of {} file(s) ({}) are safely packed and verified inside the archive ({}). {} remaining source file(s) ({}) are still untouched on disk.",
            completed_items.len(),
            compress_sources.len(),
            format_human_bytes(bytes_preserved),
            summarize_names(&completed_items),
            remaining_items.len(),
            summarize_names(&remaining_items),
        );
        return Ok(RecoveryReport {
            state: RecoveryState::InProgress {
                direction: "compress".into(),
                completed: completed_items.len(),
                total: compress_sources.len(),
            },
            direction: "compress".into(),
            completed_items,
            remaining_items,
            bytes_preserved,
            plain_language_summary: summary,
        });
    }

    Ok(RecoveryReport {
        state: RecoveryState::Fresh,
        direction: String::new(),
        completed_items: Vec::new(),
        remaining_items: Vec::new(),
        bytes_preserved: 0,
        plain_language_summary: "No interrupted job found.".into(),
    })
}

pub fn dry_run_extract(
    storage: &dyn Storage,
    _policy: &SafetyPolicy,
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

    // Exact step-by-step reverse truncation simulation
    let mut sorted = entries.clone();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.header_offset));

    let mut extracted_so_far = 0u64;
    let mut cur_archive_len = archive_len;
    let mut peak_space_saver = archive_len;

    for e in &sorted {
        // Peak while writing `<name>.part` before archive truncation
        let in_flight = extracted_so_far
            .saturating_add(cur_archive_len)
            .saturating_add(e.uncompressed_size);
        peak_space_saver = peak_space_saver.max(in_flight);

        extracted_so_far = extracted_so_far.saturating_add(e.uncompressed_size);
        cur_archive_len = cur_archive_len.min(e.header_offset);
        peak_space_saver = peak_space_saver.max(extracted_so_far.saturating_add(cur_archive_len));
    }

    let peak_normal = archive_len.saturating_add(total_uncompressed);
    let needs_extra_free = peak_space_saver.saturating_sub(archive_len);
    let saves_vs_normal = peak_normal.saturating_sub(peak_space_saver);

    let preflight_summary = format!(
        "Needs {} free, peak {}, saves {} versus normal extraction.",
        format_human_bytes(needs_extra_free),
        format_human_bytes(peak_space_saver),
        format_human_bytes(saves_vs_normal),
    );

    Ok(DryRunReport {
        file_count: entries.len(),
        archive_bytes: archive_len,
        total_uncompressed,
        total_compressed,
        unsafe_paths,
        space_needed_safe: peak_normal,
        space_needed_space_saver: peak_space_saver,
        needs_extra_free_bytes: needs_extra_free,
        peak_bytes_space_saver: peak_space_saver,
        peak_bytes_normal: peak_normal,
        saves_bytes_vs_normal: saves_vs_normal,
        preflight_summary,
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
        if e.uncompressed_size > STREAM_THRESHOLD_BYTES
            || e.compressed_size > STREAM_THRESHOLD_BYTES
        {
            let sr = StorageReader::new(storage, data_off, e.compressed_size);
            let mut hasher = Hasher::new();
            let mut total_read = 0u64;
            let mut buf = vec![0u8; STREAM_CHUNK_SIZE];
            match e.compression_method {
                METHOD_STORED => {
                    let mut r = sr;
                    loop {
                        let n = r.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        total_read += n as u64;
                        if total_read > policy.max_total_size {
                            return Err(EngineError::ZipBomb(
                                "Decompressed stream exceeded limit".into(),
                            ));
                        }
                        hasher.update(&buf[..n]);
                    }
                }
                METHOD_DEFLATE => {
                    let mut dec = DeflateDecoder::new(sr);
                    loop {
                        let n = dec.read(&mut buf).map_err(|err| {
                            EngineError::InvalidArchive(format!(
                                "Deflate decompression failed: {}",
                                err
                            ))
                        })?;
                        if n == 0 {
                            break;
                        }
                        total_read += n as u64;
                        if total_read > policy.max_total_size {
                            return Err(EngineError::ZipBomb(
                                "Decompressed stream exceeded limit".into(),
                            ));
                        }
                        hasher.update(&buf[..n]);
                    }
                }
                other => return Err(EngineError::UnsupportedMethod(other)),
            }
            if total_read != e.uncompressed_size {
                return Err(EngineError::InvalidArchive(format!(
                    "Streamed entry {} size mismatch: expected {}, got {}",
                    e.name, e.uncompressed_size, total_read
                )));
            }
            let actual_crc = hasher.finalize();
            if actual_crc != e.crc32 {
                return Err(EngineError::Storage(storage::StorageError::CrcMismatch {
                    expected_crc: e.crc32,
                    actual_crc,
                }));
            }
        } else {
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
    progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    let opts = ExtractOptions {
        mode,
        policy: policy.clone(),
        enable_dedup,
        group_commit_bytes: 0,
        lag_window_entries: 0,
        parallel_decode_batch: 1,
        emit_stage_events: false,
    };
    extract_zip_with_options(
        storage,
        output,
        journal,
        &opts,
        selected_indices,
        cancel_flag,
        progress_cb,
    )
}

pub fn extract_zip_with_options(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    opts: &ExtractOptions,
    selected_indices: Option<&HashSet<usize>>,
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
            &opts.policy,
            idx + 1,
            total_uncompressed,
            e.compressed_size,
            e.uncompressed_size,
        )?;
    }

    if opts.mode == OperationMode::SpaceSaver {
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
        opts,
        entries,
        original_len,
        HashSet::new(),
        selected_indices,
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

    let opts = ExtractOptions {
        mode,
        policy: policy.clone(),
        enable_dedup,
        group_commit_bytes: 0,
        lag_window_entries: 0,
        parallel_decode_batch: 1,
        emit_stage_events: false,
    };

    run_extract_loop(
        storage,
        output,
        journal,
        &opts,
        entries,
        original_len,
        done_set,
        None,
        cancel_flag,
        &mut progress_cb,
    )
}

struct ReadEntryRaw<'a> {
    entry: &'a JournalEntryMeta,
    clean_path: PathBuf,
    is_dir: bool,
    raw: Vec<u8>,
}

struct DecodedEntry<'a> {
    entry: &'a JournalEntryMeta,
    clean_path: PathBuf,
    is_dir: bool,
    decoded: Vec<u8>,
    sha256: [u8; 32],
}

struct PendingCommit {
    entry_index: usize,
    name: String,
    clean_path: PathBuf,
    is_dir: bool,
    header_offset: u64,
    uncompressed_size: u64,
    can_truncate_tail: bool,
}

fn decode_and_verify_entry<'a>(
    item: ReadEntryRaw<'a>,
    max_total_size: u64,
) -> Result<DecodedEntry<'a>, EngineError> {
    let payload = decode_raw_only(&item, max_total_size)?;
    verify_decoded_entry(item, payload)
}

fn decode_raw_only(item: &ReadEntryRaw<'_>, max_total_size: u64) -> Result<Vec<u8>, EngineError> {
    if item.is_dir || is_directory_entry(&item.entry.name) {
        return Ok(Vec::new());
    }
    decode_entry_payload(
        &item.raw,
        item.entry.compression_method,
        item.entry.uncompressed_size,
        max_total_size,
    )
}

fn verify_decoded_entry<'a>(
    item: ReadEntryRaw<'a>,
    decoded: Vec<u8>,
) -> Result<DecodedEntry<'a>, EngineError> {
    if item.is_dir || is_directory_entry(&item.entry.name) {
        return Ok(DecodedEntry {
            entry: item.entry,
            clean_path: item.clean_path,
            is_dir: true,
            decoded: Vec::new(),
            sha256: [0u8; 32],
        });
    }

    let actual_crc = compute_crc32(&decoded);
    if actual_crc != item.entry.crc32 {
        return Err(EngineError::Storage(storage::StorageError::CrcMismatch {
            expected_crc: item.entry.crc32,
            actual_crc,
        }));
    }

    let sha256 = compute_sha256(&decoded);
    Ok(DecodedEntry {
        entry: item.entry,
        clean_path: item.clean_path,
        is_dir: false,
        decoded,
        sha256,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_extract_event(
    progress_cb: &mut Option<&mut dyn FnMut(ProgressEvent)>,
    done: usize,
    total: usize,
    original_len: u64,
    cur_len: u64,
    bytes_extracted: u64,
    peak_extra_bytes: &mut u64,
    entry_index: Option<usize>,
    current_file: String,
    file_status: Option<FileStatus>,
    failure_reason: Option<String>,
    journal_seq: Option<u64>,
) {
    if let Some(cb) = progress_cb.as_deref_mut() {
        *peak_extra_bytes =
            (*peak_extra_bytes).max((bytes_extracted + cur_len).saturating_sub(original_len));
        cb(ProgressEvent {
            done,
            total,
            bytes_freed: original_len.saturating_sub(cur_len),
            bytes_left: cur_len,
            bytes_processed: bytes_extracted,
            peak_extra_bytes: *peak_extra_bytes,
            current_file,
            entry_index,
            file_status,
            failure_reason,
            journal_seq,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_graduated_commits(
    graduated: Vec<PendingCommit>,
    storage: &mut dyn Storage,
    journal: &mut dyn Journal,
    contiguous_tail_offset: &mut u64,
) -> Result<(), EngineError> {
    if graduated.is_empty() {
        return Ok(());
    }

    let mut min_truncate: Option<u64> = None;
    for item in &graduated {
        let trunc_target = if item.can_truncate_tail {
            item.header_offset
        } else {
            *contiguous_tail_offset
        };
        journal.append(&JournalRecord::ExtractDone {
            entry_index: item.entry_index,
            name: item.name.clone(),
            offset: item.header_offset,
            truncated_to: trunc_target,
        })?;
        if item.can_truncate_tail {
            min_truncate = Some(match min_truncate {
                Some(prev) => prev.min(item.header_offset),
                None => item.header_offset,
            });
        }
    }

    if let Some(target) = min_truncate {
        storage.truncate(target)?;
        storage.sync()?;
        *contiguous_tail_offset = target;
    }

    Ok(())
}

fn rollback_lag_window(lag_queue: &mut VecDeque<PendingCommit>, output: &mut dyn Output) {
    while let Some(item) = lag_queue.pop_back() {
        if !item.is_dir {
            let _ = output.delete_file(&item.clean_path);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_extract_loop(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    opts: &ExtractOptions,
    entries: Vec<JournalEntryMeta>,
    original_len: u64,
    mut done_set: HashSet<usize>,
    selected_indices: Option<&HashSet<usize>>,
    cancel_flag: Option<&AtomicBool>,
    progress_cb: &mut Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    let mut sorted = entries.clone();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.header_offset));

    let target_indices: BTreeSet<usize> = match selected_indices {
        Some(sel) => sel.iter().copied().collect(),
        None => entries.iter().map(|e| e.index).collect(),
    };

    let total_targets = target_indices.len();
    let mut extracted_count = done_set.len();
    let mut bytes_extracted = 0u64;
    let mut peak_extra_bytes = 0u64;
    let mut duplicates_linked = 0usize;
    let mut seen_hashes: HashMap<[u8; 32], PathBuf> = HashMap::new();

    let mut contiguous_tail_offset = storage.len()?;
    let mut can_truncate_tail = true;

    let mut lag_queue: VecDeque<PendingCommit> = VecDeque::new();
    let mut ready_to_commit: Vec<PendingCommit> = Vec::new();
    let mut unflushed_bytes = 0u64;

    let batch_limit = opts.parallel_decode_batch.max(1);
    let mut cursor = 0usize;

    while cursor < sorted.len() {
        // Advance past DONE and unselected entries first
        let mut batch_raw: Vec<ReadEntryRaw> = Vec::with_capacity(batch_limit);
        let mut batch_can_truncate: Vec<bool> = Vec::with_capacity(batch_limit);

        let mut streamed_large_entry = false;
        while cursor < sorted.len() && batch_raw.len() < batch_limit {
            let entry = &sorted[cursor];

            if done_set.contains(&entry.index) {
                cursor += 1;
                if entry.header_offset < contiguous_tail_offset {
                    contiguous_tail_offset = entry.header_offset;
                }
                continue;
            }

            if !target_indices.contains(&entry.index) {
                cursor += 1;
                can_truncate_tail = false;
                continue;
            }

            if let Some(flag) = cancel_flag {
                if flag.load(Ordering::Relaxed) {
                    if opts.mode == OperationMode::SpaceSaver {
                        // Commit everything safely extracted so far before rewriting CD
                        while let Some(item) = lag_queue.pop_front() {
                            ready_to_commit.push(item);
                        }
                        flush_graduated_commits(
                            std::mem::take(&mut ready_to_commit),
                            storage,
                            journal,
                            &mut contiguous_tail_offset,
                        )?;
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
            let is_large = !is_dir
                && !is_directory_entry(&entry.name)
                && (entry.uncompressed_size > STREAM_THRESHOLD_BYTES
                    || entry.compressed_size > STREAM_THRESHOLD_BYTES);

            if is_large {
                if !batch_raw.is_empty() {
                    // Flush prior parallel batch before streaming this large entry
                    break;
                }
                cursor += 1;
                streamed_large_entry = true;

                // Flush any pending lag_queue / ready_to_commit before truncating past this entry
                if opts.mode == OperationMode::SpaceSaver {
                    while let Some(item) = lag_queue.pop_front() {
                        ready_to_commit.push(item);
                    }
                    flush_graduated_commits(
                        std::mem::take(&mut ready_to_commit),
                        storage,
                        journal,
                        &mut contiguous_tail_offset,
                    )?;
                    unflushed_bytes = 0;
                }

                let cur_len_pre = storage.len().unwrap_or(0);
                if opts.emit_stage_events {
                    emit_extract_event(
                        progress_cb,
                        extracted_count,
                        total_targets,
                        original_len,
                        cur_len_pre,
                        bytes_extracted,
                        &mut peak_extra_bytes,
                        Some(entry.index),
                        entry.name.clone(),
                        Some(FileStatus::Decoding),
                        None,
                        journal.last_synced_record(),
                    );
                }

                let data_off = resolve_local_data_offset(storage, entry.header_offset)?;
                let write_res: Result<u64, EngineError> = match entry.compression_method {
                    METHOD_STORED => {
                        let sr = StorageReader::new(storage, data_off, entry.compressed_size);
                        let mut limited = sr.take(entry.uncompressed_size.saturating_add(1));
                        output
                            .write_file_stream(
                                &clean_path,
                                &mut limited,
                                entry.crc32,
                                entry.sha256.as_ref(),
                            )
                            .map_err(EngineError::Storage)
                    }
                    METHOD_DEFLATE => {
                        let sr = StorageReader::new(storage, data_off, entry.compressed_size);
                        let mut limited =
                            DeflateDecoder::new(sr).take(entry.uncompressed_size.saturating_add(1));
                        output
                            .write_file_stream(
                                &clean_path,
                                &mut limited,
                                entry.crc32,
                                entry.sha256.as_ref(),
                            )
                            .map_err(EngineError::Storage)
                    }
                    other => Err(EngineError::UnsupportedMethod(other)),
                };

                let written_bytes = match write_res {
                    Ok(written) if written == entry.uncompressed_size => written,
                    Ok(written) => {
                        let _ = output.delete_file(&clean_path);
                        let err = EngineError::InvalidArchive(format!(
                            "Streamed entry {} size mismatch: expected {}, got {}",
                            entry.name, entry.uncompressed_size, written
                        ));
                        let cur_len_err = storage.len().unwrap_or(0);
                        emit_extract_event(
                            progress_cb,
                            extracted_count,
                            total_targets,
                            original_len,
                            cur_len_err,
                            bytes_extracted,
                            &mut peak_extra_bytes,
                            Some(entry.index),
                            entry.name.clone(),
                            Some(FileStatus::Failed),
                            Some(format_failure_reason(&err)),
                            journal.last_synced_record(),
                        );
                        return Err(err);
                    }
                    Err(err) => {
                        let cur_len_err = storage.len().unwrap_or(0);
                        emit_extract_event(
                            progress_cb,
                            extracted_count,
                            total_targets,
                            original_len,
                            cur_len_err,
                            bytes_extracted,
                            &mut peak_extra_bytes,
                            Some(entry.index),
                            entry.name.clone(),
                            Some(FileStatus::Failed),
                            Some(format_failure_reason(&err)),
                            journal.last_synced_record(),
                        );
                        return Err(err);
                    }
                };

                bytes_extracted = bytes_extracted.saturating_add(written_bytes);
                extracted_count += 1;
                done_set.insert(entry.index);

                if opts.mode == OperationMode::SpaceSaver {
                    flush_graduated_commits(
                        vec![PendingCommit {
                            entry_index: entry.index,
                            name: entry.name.clone(),
                            clean_path,
                            is_dir: false,
                            header_offset: entry.header_offset,
                            uncompressed_size: entry.uncompressed_size,
                            can_truncate_tail,
                        }],
                        storage,
                        journal,
                        &mut contiguous_tail_offset,
                    )?;
                }

                let cur_len = storage.len().unwrap_or(0);
                emit_extract_event(
                    progress_cb,
                    extracted_count,
                    total_targets,
                    original_len,
                    cur_len,
                    bytes_extracted,
                    &mut peak_extra_bytes,
                    Some(entry.index),
                    entry.name.clone(),
                    Some(FileStatus::Done),
                    None,
                    journal.last_synced_record(),
                );
                break;
            }

            cursor += 1;
            let raw = if !is_dir && !is_directory_entry(&entry.name) {
                let data_off = resolve_local_data_offset(storage, entry.header_offset)?;
                let mut buf = vec![0u8; entry.compressed_size as usize];
                let read_n = storage.read_at(&mut buf, data_off)?;
                if read_n < buf.len() {
                    if opts.mode == OperationMode::SpaceSaver {
                        rollback_lag_window(&mut lag_queue, output);
                    }
                    return Err(EngineError::InvalidArchive(format!(
                        "Truncated data for entry {}",
                        entry.name
                    )));
                }
                buf
            } else {
                Vec::new()
            };

            batch_raw.push(ReadEntryRaw {
                entry,
                clean_path,
                is_dir,
                raw,
            });
            batch_can_truncate.push(can_truncate_tail);
        }

        if streamed_large_entry || batch_raw.is_empty() {
            continue;
        }

        let batch_metas: Vec<&JournalEntryMeta> = batch_raw.iter().map(|r| r.entry).collect();
        let cur_len_pre = storage.len().unwrap_or(0);
        if opts.emit_stage_events {
            for meta in &batch_metas {
                emit_extract_event(
                    progress_cb,
                    extracted_count,
                    total_targets,
                    original_len,
                    cur_len_pre,
                    bytes_extracted,
                    &mut peak_extra_bytes,
                    Some(meta.index),
                    meta.name.clone(),
                    Some(FileStatus::Decoding),
                    None,
                    journal.last_synced_record(),
                );
            }
        }

        // Parallel decode when batch > 1, otherwise single-threaded decode -> verifying -> verify
        let max_total = opts.policy.max_total_size;
        let decoded_results: Vec<Result<DecodedEntry, EngineError>> = if batch_raw.len() > 1 {
            let results: Vec<Result<DecodedEntry, EngineError>> = std::thread::scope(|s| {
                let handles: Vec<_> = batch_raw
                    .into_iter()
                    .map(|item| s.spawn(move || decode_and_verify_entry(item, max_total)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            Err(EngineError::InvalidArchive(
                                "Decode worker thread failed".into(),
                            ))
                        })
                    })
                    .collect()
            });
            if opts.emit_stage_events {
                for dec in results.iter().flatten() {
                    emit_extract_event(
                        progress_cb,
                        extracted_count,
                        total_targets,
                        original_len,
                        cur_len_pre,
                        bytes_extracted,
                        &mut peak_extra_bytes,
                        Some(dec.entry.index),
                        dec.entry.name.clone(),
                        Some(FileStatus::Verifying),
                        None,
                        journal.last_synced_record(),
                    );
                }
            }
            results
        } else if let Some(item) = batch_raw.pop() {
            let entry_meta = item.entry;
            let res = match decode_raw_only(&item, max_total) {
                Ok(payload) => {
                    if opts.emit_stage_events {
                        emit_extract_event(
                            progress_cb,
                            extracted_count,
                            total_targets,
                            original_len,
                            cur_len_pre,
                            bytes_extracted,
                            &mut peak_extra_bytes,
                            Some(entry_meta.index),
                            entry_meta.name.clone(),
                            Some(FileStatus::Verifying),
                            None,
                            journal.last_synced_record(),
                        );
                    }
                    verify_decoded_entry(item, payload)
                }
                Err(e) => Err(e),
            };
            vec![res]
        } else {
            Vec::new()
        };

        // Ordered commit strictly in descending offset order
        for ((res, meta), entry_can_truncate) in decoded_results
            .into_iter()
            .zip(batch_metas)
            .zip(batch_can_truncate)
        {
            let dec = match res {
                Ok(d) => d,
                Err(e) => {
                    let cur_len_err = storage.len().unwrap_or(0);
                    emit_extract_event(
                        progress_cb,
                        extracted_count,
                        total_targets,
                        original_len,
                        cur_len_err,
                        bytes_extracted,
                        &mut peak_extra_bytes,
                        Some(meta.index),
                        meta.name.clone(),
                        Some(FileStatus::Failed),
                        Some(format_failure_reason(&e)),
                        journal.last_synced_record(),
                    );
                    if opts.mode == OperationMode::SpaceSaver {
                        rollback_lag_window(&mut lag_queue, output);
                    }
                    return Err(e);
                }
            };

            if !dec.is_dir {
                let mut linked = false;
                if opts.enable_dedup {
                    if let Some(existing_path) = seen_hashes.get(&dec.sha256) {
                        if output.file_exists(existing_path)
                            && output.hard_link(existing_path, &dec.clean_path).is_ok()
                        {
                            linked = true;
                            duplicates_linked += 1;
                        }
                    }
                }

                if !linked {
                    if let Err(err) = output.write_file_atomic(
                        &dec.clean_path,
                        &dec.decoded,
                        dec.entry.crc32,
                        Some(&dec.sha256),
                    ) {
                        let engine_err = EngineError::Storage(err);
                        let cur_len_err = storage.len().unwrap_or(0);
                        emit_extract_event(
                            progress_cb,
                            extracted_count,
                            total_targets,
                            original_len,
                            cur_len_err,
                            bytes_extracted,
                            &mut peak_extra_bytes,
                            Some(dec.entry.index),
                            dec.entry.name.clone(),
                            Some(FileStatus::Failed),
                            Some(format_failure_reason(&engine_err)),
                            journal.last_synced_record(),
                        );
                        if opts.mode == OperationMode::SpaceSaver {
                            rollback_lag_window(&mut lag_queue, output);
                        }
                        return Err(engine_err);
                    }
                    if opts.enable_dedup {
                        seen_hashes
                            .entry(dec.sha256)
                            .or_insert_with(|| dec.clean_path.clone());
                    }
                }

                bytes_extracted = bytes_extracted.saturating_add(dec.decoded.len() as u64);
            }

            extracted_count += 1;
            done_set.insert(dec.entry.index);

            if opts.mode == OperationMode::SpaceSaver {
                lag_queue.push_back(PendingCommit {
                    entry_index: dec.entry.index,
                    name: dec.entry.name.clone(),
                    clean_path: dec.clean_path,
                    is_dir: dec.is_dir,
                    header_offset: dec.entry.header_offset,
                    uncompressed_size: dec.entry.uncompressed_size,
                    can_truncate_tail: entry_can_truncate,
                });

                // Graduate entries past the lag window
                while lag_queue.len() > opts.lag_window_entries {
                    if let Some(grad) = lag_queue.pop_front() {
                        unflushed_bytes = unflushed_bytes.saturating_add(grad.uncompressed_size);
                        ready_to_commit.push(grad);
                    }
                }

                // Group commit: flush journal + truncate only when byte threshold reached
                if !ready_to_commit.is_empty() && unflushed_bytes >= opts.group_commit_bytes {
                    flush_graduated_commits(
                        std::mem::take(&mut ready_to_commit),
                        storage,
                        journal,
                        &mut contiguous_tail_offset,
                    )?;
                    unflushed_bytes = 0;
                }
            }

            let cur_len = storage.len().unwrap_or(0);
            emit_extract_event(
                progress_cb,
                extracted_count,
                total_targets,
                original_len,
                cur_len,
                bytes_extracted,
                &mut peak_extra_bytes,
                Some(dec.entry.index),
                dec.entry.name.clone(),
                Some(FileStatus::Done),
                None,
                journal.last_synced_record(),
            );
        }
    }

    match opts.mode {
        OperationMode::Safe => {}
        OperationMode::SpaceSaver => {
            // Drain remaining lag window & pending group commits cleanly
            while let Some(item) = lag_queue.pop_front() {
                ready_to_commit.push(item);
            }
            flush_graduated_commits(
                std::mem::take(&mut ready_to_commit),
                storage,
                journal,
                &mut contiguous_tail_offset,
            )?;

            if selected_indices.is_some() && done_set.len() < entries.len() {
                rewrite_remaining_central_directory(storage, &entries, &done_set)?;
            } else {
                storage.truncate(0)?;
                storage.sync()?;
            }
            journal.append(&JournalRecord::Finished)?;
            if opts.emit_stage_events {
                let cur_len = storage.len().unwrap_or(0);
                emit_extract_event(
                    progress_cb,
                    extracted_count,
                    total_targets,
                    original_len,
                    cur_len,
                    bytes_extracted,
                    &mut peak_extra_bytes,
                    None,
                    String::new(),
                    None,
                    None,
                    journal.last_synced_record(),
                );
            }
        }
        OperationMode::MoveOnFinish => {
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

/// Finalizes an interrupted extraction by rebuilding a valid ZIP Central Directory for
/// un-extracted entries and marking the journal `Finished` so extracted files are kept.
pub fn finalize_partial_extract(
    storage: &mut dyn Storage,
    journal: &mut dyn Journal,
) -> Result<usize, EngineError> {
    let records = journal.read_records()?;
    let mut entries = Vec::new();
    let mut done_set = HashSet::new();
    let mut finished = false;

    for r in records {
        match r {
            JournalRecord::ExtractHeader { entries: ents, .. } => entries = ents,
            JournalRecord::ExtractDone { entry_index, .. } => {
                done_set.insert(entry_index);
            }
            JournalRecord::Finished => finished = true,
            _ => {}
        }
    }

    if entries.is_empty() {
        return Err(EngineError::NoJournal);
    }
    if !finished {
        rewrite_remaining_central_directory(storage, &entries, &done_set)?;
        journal.append(&JournalRecord::Finished)?;
    }
    Ok(done_set.len())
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

    let Some(last) = remaining.last() else {
        storage.truncate(0)?;
        storage.sync()?;
        return Ok(());
    };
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

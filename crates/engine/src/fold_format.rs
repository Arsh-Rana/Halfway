use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use storage::{Journal, JournalEntryMeta, JournalRecord, Output, SourceManager, Storage};

use crate::error::EngineError;
use crate::modes::{
    CompressSummary, DeletePolicy, ExtractSummary, FileStatus, OperationMode, ProgressEvent,
};
use crate::reed_solomon::{join_shards, split_into_shards, ReedSolomon};
use crate::safety::{
    check_zip_bomb, compute_crc32, compute_sha256, validate_entry_path, validate_entry_path_or_dir,
    SafetyPolicy,
};

const FOLD_HEADER_MAGIC: &[u8; 8] = b"FOLD\x01\0\0\0";
const FOLD_TAIL_MAGIC: &[u8; 4] = b"FOLD";
const FOLD_BLOCK_MAGIC: &[u8; 4] = b"FBLK";
const PBKDF2_ITERS: u32 = 100_000;
const SEEKABLE_FRAME_CHUNK: usize = 256 * 1024; // 256 KiB independent Zstd seekable frames

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeekableFrameMeta {
    pub offset_in_block: u64,
    pub compressed_size: u32,
    pub uncompressed_size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoldEntryMeta {
    pub index: usize,
    pub name: String,
    pub block_offset: u64,
    pub payload_offset: u64,
    pub payload_len: u64,
    pub payload_crc32: u32,
    pub plain_size: u64,
    pub plain_crc32: u32,
    pub plain_sha256: [u8; 32],
    pub nonce: [u8; 12],
    pub frames: Vec<SeekableFrameMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryMeta {
    pub data_shards: usize,
    pub parity_shards: usize,
    pub protected_start: u64,
    pub protected_len: usize,
    pub shard_sha256s: Vec<[u8; 32]>,
    pub parity_shards_data: Vec<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FoldFooter {
    pub version: u32,
    pub encrypted: bool,
    pub salt: Option<[u8; 16]>,
    pub pbkdf2_iters: u32,
    pub entries: Vec<FoldEntryMeta>,
    pub recovery: Option<RecoveryMeta>,
}

fn derive_key(password: &str, salt: &[u8; 16], iters: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iters, &mut key);
    key
}

fn random_bytes<const N: usize>() -> Result<[u8; N], EngineError> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf)
        .map_err(|e| EngineError::InvalidArchive(format!("CSPRNG failed: {}", e)))?;
    Ok(buf)
}

/// Encodes plaintext into independent Zstd seekable frames (each `SEEKABLE_FRAME_CHUNK` bytes)
/// prefixed with a frame table, allowing random-access frame seeks as well as full streaming.
fn encode_seekable_zstd_frames(
    plain: &[u8],
    level: i32,
) -> Result<(Vec<u8>, Vec<SeekableFrameMeta>), EngineError> {
    let mut frames_meta = Vec::new();
    let mut blob = Vec::new();

    if plain.is_empty() {
        let compressed = zstd::bulk::compress(&[], level)
            .map_err(|e| EngineError::InvalidArchive(format!("Zstd compress error: {}", e)))?;
        frames_meta.push(SeekableFrameMeta {
            offset_in_block: 0,
            compressed_size: compressed.len() as u32,
            uncompressed_size: 0,
        });
        blob.extend_from_slice(&compressed);
        return Ok((blob, frames_meta));
    }

    for chunk in plain.chunks(SEEKABLE_FRAME_CHUNK) {
        let off = blob.len() as u64;
        let compressed = zstd::bulk::compress(chunk, level)
            .map_err(|e| EngineError::InvalidArchive(format!("Zstd compress error: {}", e)))?;
        frames_meta.push(SeekableFrameMeta {
            offset_in_block: off,
            compressed_size: compressed.len() as u32,
            uncompressed_size: chunk.len() as u32,
        });
        blob.extend_from_slice(&compressed);
    }

    Ok((blob, frames_meta))
}

fn decode_seekable_zstd_frames(
    blob: &[u8],
    frames: &[SeekableFrameMeta],
    max_total_size: u64,
) -> Result<Vec<u8>, EngineError> {
    let mut out = Vec::new();
    for f in frames {
        let start = f.offset_in_block as usize;
        let end = start + f.compressed_size as usize;
        if end > blob.len() {
            return Err(EngineError::InvalidArchive(
                "Truncated zstd seekable frame".into(),
            ));
        }
        if out.len() as u64 + f.uncompressed_size as u64 > max_total_size {
            return Err(EngineError::ZipBomb(
                "Zstd frame exceeds safety limit".into(),
            ));
        }
        let dec = zstd::stream::decode_all(Cursor::new(&blob[start..end]))
            .map_err(|e| EngineError::InvalidArchive(format!("Zstd decompress error: {}", e)))?;
        if dec.len() != f.uncompressed_size as usize {
            return Err(EngineError::InvalidArchive(
                "Zstd frame size mismatch".into(),
            ));
        }
        out.extend_from_slice(&dec);
    }
    Ok(out)
}

fn encrypt_block(
    key: &[u8; 32],
    nonce_bytes: &[u8; 12],
    aad_name: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, EngineError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| EngineError::InvalidArchive(format!("AES-GCM key error: {}", e)))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: aad_name.as_bytes(),
            },
        )
        .map_err(|e| EngineError::InvalidArchive(format!("AES-GCM encrypt failed: {}", e)))
}

fn decrypt_block(
    key: &[u8; 32],
    nonce_bytes: &[u8; 12],
    aad_name: &str,
    ciphertext: &[u8],
) -> Result<Vec<u8>, EngineError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| EngineError::InvalidArchive(format!("AES-GCM key error: {}", e)))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: aad_name.as_bytes(),
            },
        )
        .map_err(|_| EngineError::WrongPassword)
}

/// Parses a `.fold` archive footer from the 16-byte tail.
pub fn parse_fold_footer(storage: &dyn Storage) -> Result<FoldFooter, EngineError> {
    let len = storage.len()?;
    if len < 32 {
        return Err(EngineError::InvalidArchive(
            "File too small for .fold archive".into(),
        ));
    }

    let mut hdr = [0u8; 8];
    storage.read_at(&mut hdr, 0)?;
    if &hdr != FOLD_HEADER_MAGIC {
        return Err(EngineError::InvalidArchive(
            "Invalid .fold header magic".into(),
        ));
    }

    let mut tail = [0u8; 16];
    storage.read_at(&mut tail, len - 16)?;
    if &tail[12..16] != FOLD_TAIL_MAGIC {
        return Err(EngineError::InvalidArchive(
            "Invalid .fold footer magic".into(),
        ));
    }

    let off_bytes: [u8; 8] = tail[0..8]
        .try_into()
        .map_err(|_| EngineError::InvalidArchive("Corrupt .fold footer offset".into()))?;
    let len_bytes: [u8; 4] = tail[8..12]
        .try_into()
        .map_err(|_| EngineError::InvalidArchive("Corrupt .fold footer length".into()))?;
    let footer_off = u64::from_le_bytes(off_bytes);
    let footer_len = u32::from_le_bytes(len_bytes) as usize;
    if footer_off + (footer_len as u64) + 16 > len {
        return Err(EngineError::InvalidArchive(
            "Corrupt .fold footer offsets".into(),
        ));
    }

    let mut footer_buf = vec![0u8; footer_len];
    let n = storage.read_at(&mut footer_buf, footer_off)?;
    if n < footer_len {
        return Err(EngineError::InvalidArchive("Truncated .fold footer".into()));
    }

    serde_json::from_slice(&footer_buf)
        .map_err(|e| EngineError::InvalidArchive(format!("Invalid .fold footer JSON: {}", e)))
}

#[allow(clippy::too_many_arguments)]
pub fn compress_fold(
    storage: &mut dyn Storage,
    sources: &mut dyn SourceManager,
    journal: &mut dyn Journal,
    mode: OperationMode,
    delete_policy: DeletePolicy,
    zstd_level: i32,
    password: Option<&str>,
    add_recovery_records: bool,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<CompressSummary, EngineError> {
    let source_list = sources.list_sources()?;
    for s in &source_list {
        validate_entry_path(&s.rel_path)?;
    }

    let (salt, enc_key) = if let Some(pw) = password {
        let s = random_bytes::<16>()?;
        let key = derive_key(pw, &s, PBKDF2_ITERS);
        (Some(s), Some(key))
    } else {
        (None, None)
    };

    if mode != OperationMode::Safe {
        journal.clear()?;
        journal.append(&JournalRecord::CompressHeader {
            sources: source_list.clone(),
        })?;
        journal.append(&JournalRecord::BeginCompress)?;
    }

    // Write 16-byte preamble at offset 0
    let mut header = [0u8; 16];
    header[..8].copy_from_slice(FOLD_HEADER_MAGIC);
    let flags: u32 =
        (if password.is_some() { 1 } else { 0 }) | (if add_recovery_records { 2 } else { 0 });
    header[8..12].copy_from_slice(&flags.to_le_bytes());
    storage.write_at(&header, 0)?;
    storage.sync()?;

    let mut current_offset = 16u64;
    let mut entries_meta = Vec::new();
    let total_sources = source_list.len();
    let total_source_bytes: u64 = source_list.iter().map(|s| s.size).sum();
    let mut bytes_freed = 0u64;
    let mut peak_extra_bytes = 0u64;

    for (idx, src) in source_list.iter().enumerate() {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                if mode == OperationMode::SpaceSaver {
                    finalize_fold_footer(
                        storage,
                        current_offset,
                        entries_meta,
                        salt,
                        password.is_some(),
                        false,
                    )?;
                    journal.append(&JournalRecord::Finished)?;
                }
                return Ok(CompressSummary {
                    packed_count: idx,
                    total_sources,
                    archive_bytes: storage.len()?,
                    bytes_freed,
                    cancelled: true,
                });
            }
        }

        let src_path = Path::new(&src.rel_path);
        let raw_data = sources.read_source(src_path)?;
        let src_crc = compute_crc32(&raw_data);
        let src_sha = compute_sha256(&raw_data);
        if src_crc != src.crc32 || src_sha != src.sha256 {
            return Err(EngineError::Storage(
                storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                },
            ));
        }

        let (zstd_blob, frames) = encode_seekable_zstd_frames(&raw_data, zstd_level)?;
        let nonce = random_bytes::<12>()?;
        let payload = if let Some(ref key) = enc_key {
            encrypt_block(key, &nonce, &src.rel_path, &zstd_blob)?
        } else {
            zstd_blob
        };

        let payload_crc = compute_crc32(&payload);
        // Block layout: "FBLK" (4) + payload_len (8) + nonce (12) + payload_crc (4) + payload
        let block_hdr_len = 28u64;
        let mut block = Vec::with_capacity(block_hdr_len as usize + payload.len());
        block.extend_from_slice(FOLD_BLOCK_MAGIC);
        block.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        block.extend_from_slice(&nonce);
        block.extend_from_slice(&payload_crc.to_le_bytes());
        block.extend_from_slice(&payload);

        let block_offset = current_offset;
        let payload_offset = block_offset + block_hdr_len;
        storage.write_at(&block, block_offset)?;
        storage.sync()?;

        // Mandatory read-back verification before deleting source
        let mut read_back = vec![0u8; payload.len()];
        let read_n = storage.read_at(&mut read_back, payload_offset)?;
        if read_n < payload.len() || compute_crc32(&read_back) != payload_crc {
            return Err(EngineError::InvalidArchive(
                "Read-back payload CRC mismatch in .fold block".into(),
            ));
        }
        let dec_blob = if let Some(ref key) = enc_key {
            decrypt_block(key, &nonce, &src.rel_path, &read_back)?
        } else {
            read_back
        };
        let plain_back = decode_seekable_zstd_frames(&dec_blob, &frames, u64::MAX)?;
        if compute_crc32(&plain_back) != src_crc || compute_sha256(&plain_back) != src_sha {
            return Err(EngineError::Storage(
                storage::StorageError::Sha256Mismatch {
                    path: src_path.to_path_buf(),
                },
            ));
        }

        entries_meta.push(FoldEntryMeta {
            index: idx,
            name: src.rel_path.clone(),
            block_offset,
            payload_offset,
            payload_len: payload.len() as u64,
            payload_crc32: payload_crc,
            plain_size: raw_data.len() as u64,
            plain_crc32: src_crc,
            plain_sha256: src_sha,
            nonce,
            frames,
        });

        current_offset += block.len() as u64;

        if mode != OperationMode::Safe {
            journal.append(&JournalRecord::CompressPacked {
                file_index: idx,
                rel_path: src.rel_path.clone(),
                archive_offset: block_offset,
                compressed_size: payload.len() as u64,
                crc32: src_crc,
                sha256: src_sha,
            })?;
        }

        if mode == OperationMode::SpaceSaver {
            match delete_policy {
                DeletePolicy::PermanentDelete => sources.delete_source(src_path)?,
                DeletePolicy::RecycleBin => sources.recycle_source(src_path)?,
            }
            bytes_freed = bytes_freed.saturating_add(src.size);
        }

        if let Some(cb) = progress_cb.as_deref_mut() {
            let bytes_left = total_source_bytes.saturating_sub(bytes_freed);
            peak_extra_bytes = peak_extra_bytes
                .max((bytes_left + current_offset).saturating_sub(total_source_bytes));
            cb(ProgressEvent {
                done: idx + 1,
                total: total_sources,
                bytes_freed,
                bytes_left,
                bytes_processed: current_offset,
                peak_extra_bytes,
                current_file: src.rel_path.clone(),
                entry_index: Some(idx),
                file_status: Some(FileStatus::Done),
                failure_reason: None,
                journal_seq: journal.last_synced_record(),
            });
        }
    }

    finalize_fold_footer(
        storage,
        current_offset,
        entries_meta,
        salt,
        password.is_some(),
        add_recovery_records,
    )?;

    if mode == OperationMode::MoveOnFinish {
        for s in &source_list {
            let p = Path::new(&s.rel_path);
            if sources.source_exists(p) {
                match delete_policy {
                    DeletePolicy::PermanentDelete => sources.delete_source(p)?,
                    DeletePolicy::RecycleBin => sources.recycle_source(p)?,
                }
                bytes_freed = bytes_freed.saturating_add(s.size);
            }
        }
    }

    if mode != OperationMode::Safe {
        journal.append(&JournalRecord::Finished)?;
    }

    Ok(CompressSummary {
        packed_count: total_sources,
        total_sources,
        archive_bytes: storage.len()?,
        bytes_freed,
        cancelled: false,
    })
}

fn finalize_fold_footer(
    storage: &mut dyn Storage,
    blocks_end_offset: u64,
    entries: Vec<FoldEntryMeta>,
    salt: Option<[u8; 16]>,
    encrypted: bool,
    add_recovery_records: bool,
) -> Result<(), EngineError> {
    let recovery = if add_recovery_records && blocks_end_offset > 16 {
        let protected_start = 16u64;
        let protected_len = (blocks_end_offset - protected_start) as usize;
        let mut region = vec![0u8; protected_len];
        storage.read_at(&mut region, protected_start)?;

        let data_shards = 4usize;
        let parity_shards = 2usize;
        let (shards, _) = split_into_shards(&region, data_shards);
        let rs = ReedSolomon::new(data_shards, parity_shards)?;
        let parity_shards_data = rs.encode_parity(&shards)?;
        let mut shard_sha256s: Vec<[u8; 32]> = shards.iter().map(|s| compute_sha256(s)).collect();
        for p in &parity_shards_data {
            shard_sha256s.push(compute_sha256(p));
        }

        Some(RecoveryMeta {
            data_shards,
            parity_shards,
            protected_start,
            protected_len,
            shard_sha256s,
            parity_shards_data,
        })
    } else {
        None
    };

    let footer = FoldFooter {
        version: 1,
        encrypted,
        salt,
        pbkdf2_iters: PBKDF2_ITERS,
        entries,
        recovery,
    };

    let footer_bytes = serde_json::to_vec(&footer)
        .map_err(|e| EngineError::InvalidArchive(format!("Footer serialize failed: {}", e)))?;
    let footer_off = blocks_end_offset;
    storage.write_at(&footer_bytes, footer_off)?;

    let mut tail = [0u8; 16];
    tail[0..8].copy_from_slice(&footer_off.to_le_bytes());
    tail[8..12].copy_from_slice(&(footer_bytes.len() as u32).to_le_bytes());
    tail[12..16].copy_from_slice(FOLD_TAIL_MAGIC);
    storage.write_at(&tail, footer_off + footer_bytes.len() as u64)?;
    storage.sync()?;
    Ok(())
}

/// Repairs corrupted blocks inside a `.fold` archive using its embedded Reed-Solomon recovery shards.
pub fn repair_fold_archive(storage: &mut dyn Storage) -> Result<usize, EngineError> {
    let footer = parse_fold_footer(storage)?;
    let rec = footer.recovery.ok_or_else(|| {
        EngineError::InvalidArchive("No Reed-Solomon recovery records in .fold archive".into())
    })?;

    let mut region = vec![0u8; rec.protected_len];
    storage.read_at(&mut region, rec.protected_start)?;
    let (data_shards, orig_len) = split_into_shards(&region, rec.data_shards);

    let mut all_shards: Vec<Option<Vec<u8>>> =
        Vec::with_capacity(rec.data_shards + rec.parity_shards);
    let mut damaged_count = 0usize;

    for (i, shard) in data_shards.into_iter().enumerate() {
        if compute_sha256(&shard) == rec.shard_sha256s[i] {
            all_shards.push(Some(shard));
        } else {
            damaged_count += 1;
            all_shards.push(None);
        }
    }
    for (j, p_shard) in rec.parity_shards_data.iter().enumerate() {
        let idx = rec.data_shards + j;
        if compute_sha256(p_shard) == rec.shard_sha256s[idx] {
            all_shards.push(Some(p_shard.clone()));
        } else {
            all_shards.push(None);
        }
    }

    if damaged_count == 0 {
        return Ok(0);
    }

    let rs = ReedSolomon::new(rec.data_shards, rec.parity_shards)?;
    let recovered_data = rs.reconstruct_data(&all_shards)?;
    for (i, s) in recovered_data.iter().enumerate() {
        if compute_sha256(s) != rec.shard_sha256s[i] {
            return Err(EngineError::InvalidArchive(
                "Reed-Solomon reconstructed shard failed SHA-256 verification".into(),
            ));
        }
    }

    let repaired_region = join_shards(&recovered_data, orig_len);
    storage.write_at(&repaired_region, rec.protected_start)?;
    storage.sync()?;
    Ok(damaged_count)
}

#[allow(clippy::too_many_arguments)]
pub fn extract_fold(
    storage: &mut dyn Storage,
    output: &mut dyn Output,
    journal: &mut dyn Journal,
    mode: OperationMode,
    policy: &SafetyPolicy,
    password: Option<&str>,
    cancel_flag: Option<&AtomicBool>,
    mut progress_cb: Option<&mut dyn FnMut(ProgressEvent)>,
) -> Result<ExtractSummary, EngineError> {
    let footer = parse_fold_footer(storage)?;
    let original_len = storage.len()?;

    let enc_key = if footer.encrypted {
        let pw = password.ok_or(EngineError::PasswordRequired)?;
        let salt = footer
            .salt
            .as_ref()
            .ok_or_else(|| EngineError::InvalidArchive("Missing encryption salt".into()))?;
        Some(derive_key(pw, salt, footer.pbkdf2_iters))
    } else {
        None
    };

    // Pre-flight validation on ALL entries
    let mut total_uncompressed = 0u64;
    for (idx, e) in footer.entries.iter().enumerate() {
        validate_entry_path_or_dir(&e.name)?;
        total_uncompressed = total_uncompressed.saturating_add(e.plain_size);
        check_zip_bomb(
            policy,
            idx + 1,
            total_uncompressed,
            e.payload_len,
            e.plain_size,
        )?;
    }

    // Test password on first entry BEFORE any destructive step!
    if let (Some(ref key), Some(first)) = (&enc_key, footer.entries.first()) {
        let mut raw = vec![0u8; first.payload_len as usize];
        storage.read_at(&mut raw, first.payload_offset)?;
        let _ = decrypt_block(key, &first.nonce, &first.name, &raw)?;
    }

    // Convert to JournalEntryMeta for unified journal tracking
    let journal_entries: Vec<JournalEntryMeta> = footer
        .entries
        .iter()
        .map(|e| JournalEntryMeta {
            index: e.index,
            name: e.name.clone(),
            header_offset: e.block_offset,
            data_offset: e.payload_offset,
            compressed_size: e.payload_len,
            uncompressed_size: e.plain_size,
            crc32: e.plain_crc32,
            sha256: Some(e.plain_sha256),
            compression_method: 93, // Zstd
        })
        .collect();

    if mode == OperationMode::SpaceSaver {
        journal.clear()?;
        journal.append(&JournalRecord::ExtractHeader {
            original_archive_len: original_len,
            entries: journal_entries,
        })?;
        journal.append(&JournalRecord::BeginExtract)?;
    }

    // Reverse extraction order (descending block_offset)
    let mut sorted = footer.entries.clone();
    sorted.sort_by_key(|e| std::cmp::Reverse(e.block_offset));

    let total = sorted.len();
    let mut extracted_count = 0usize;
    let mut bytes_extracted = 0u64;
    let mut peak_extra_bytes = 0u64;
    let mut done_indices = HashSet::new();

    for e in &sorted {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                let cur_len = storage.len()?;
                return Ok(ExtractSummary {
                    extracted_count,
                    total_entries: total,
                    bytes_extracted,
                    bytes_freed: original_len.saturating_sub(cur_len),
                    cancelled: true,
                    duplicates_linked: 0,
                });
            }
        }

        let (clean_path, is_dir) = validate_entry_path_or_dir(&e.name)?;
        if !is_dir {
            let mut raw = vec![0u8; e.payload_len as usize];
            let n = storage.read_at(&mut raw, e.payload_offset)?;
            if n < raw.len() || compute_crc32(&raw) != e.payload_crc32 {
                // Attempt automatic Reed-Solomon repair if recovery records exist
                if footer.recovery.is_some() && repair_fold_archive(storage).is_ok() {
                    let n2 = storage.read_at(&mut raw, e.payload_offset)?;
                    if n2 < raw.len() || compute_crc32(&raw) != e.payload_crc32 {
                        return Err(EngineError::InvalidArchive(format!(
                            "Unrecoverable .fold block corruption in {}",
                            e.name
                        )));
                    }
                } else {
                    return Err(EngineError::Storage(storage::StorageError::CrcMismatch {
                        expected_crc: e.payload_crc32,
                        actual_crc: compute_crc32(&raw),
                    }));
                }
            }

            let zstd_blob = if let Some(ref key) = enc_key {
                decrypt_block(key, &e.nonce, &e.name, &raw)?
            } else {
                raw
            };
            let plain = decode_seekable_zstd_frames(&zstd_blob, &e.frames, policy.max_total_size)?;
            if compute_crc32(&plain) != e.plain_crc32 || compute_sha256(&plain) != e.plain_sha256 {
                return Err(EngineError::Storage(
                    storage::StorageError::Sha256Mismatch { path: clean_path },
                ));
            }

            output.write_file_atomic(&clean_path, &plain, e.plain_crc32, Some(&e.plain_sha256))?;
            bytes_extracted = bytes_extracted.saturating_add(plain.len() as u64);
        }

        extracted_count += 1;
        done_indices.insert(e.index);

        if mode == OperationMode::SpaceSaver {
            journal.append(&JournalRecord::ExtractDone {
                entry_index: e.index,
                name: e.name.clone(),
                offset: e.block_offset,
                truncated_to: e.block_offset,
            })?;
            storage.truncate(e.block_offset)?;
            storage.sync()?;
        }

        if let Some(cb) = progress_cb.as_deref_mut() {
            let cur_len = storage.len().unwrap_or(0);
            peak_extra_bytes =
                peak_extra_bytes.max((bytes_extracted + cur_len).saturating_sub(original_len));
            cb(ProgressEvent {
                done: extracted_count,
                total,
                bytes_freed: original_len.saturating_sub(cur_len),
                bytes_left: cur_len,
                bytes_processed: bytes_extracted,
                peak_extra_bytes,
                current_file: e.name.clone(),
                entry_index: Some(e.index),
                file_status: Some(FileStatus::Done),
                failure_reason: None,
                journal_seq: journal.last_synced_record(),
            });
        }
    }

    if mode == OperationMode::SpaceSaver {
        storage.truncate(0)?;
        storage.sync()?;
        journal.append(&JournalRecord::Finished)?;
    } else if mode == OperationMode::MoveOnFinish {
        storage.truncate(0)?;
        storage.sync()?;
    }

    let _ = HashMap::<[u8; 32], usize>::new();
    let final_len = storage.len()?;
    Ok(ExtractSummary {
        extracted_count,
        total_entries: total,
        bytes_extracted,
        bytes_freed: original_len.saturating_sub(final_len),
        cancelled: false,
        duplicates_linked: 0,
    })
}

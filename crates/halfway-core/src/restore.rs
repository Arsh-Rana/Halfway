//! Idempotent archive restore: re-attaches a valid Central Directory + EOCD
//! for remaining unextracted entries after an interrupted in-place run.

use crate::events::{EngineState, ProgressSink, StateEvent};
use crate::journal::{
    journal_paths, load_journal, read_tail_index, JournalError, JournalRecord, JournalWriter,
};
use halfway_platform::Fs;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;
use thiserror::Error;

const EOCD_SIG: u32 = 0x0605_4b50;

#[derive(Debug, Error)]
pub enum RestoreError {
    #[error("Journal error: {0}")]
    Journal(#[from] JournalError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Restore overflow: {0}")]
    Overflow(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreSummary {
    pub remaining_entries: u64,
    pub restored_archive_size: u64,
}

pub fn restore_archive(
    fs: &dyn Fs,
    archive_path: &Path,
    sink: &dyn ProgressSink,
) -> Result<RestoreSummary, RestoreError> {
    let (j_path, t_path) = journal_paths(archive_path);
    let state = load_journal(&j_path, archive_path)?;
    let tail = read_tail_index(&t_path)?;

    let remaining: Vec<_> = tail
        .units
        .iter()
        .filter(|u| !state.done_unit_ids.contains(&u.unit_id))
        .collect();

    let mut file = OpenOptions::new().read(true).write(true).open(archive_path)?;
    // Truncate back to last_truncated_len first so restore() is idempotent across interruptions
    let cd_offset = state.last_truncated_len;
    fs.truncate(&mut file, cd_offset)?;
    file.seek(SeekFrom::Start(cd_offset))?;

    let mut cd_size: u64 = 0;
    for u in &remaining {
        file.write_all(&u.entry.raw_cd_record)?;
        cd_size = cd_size
            .checked_add(u.entry.raw_cd_record.len() as u64)
            .ok_or_else(|| RestoreError::Overflow("Central Directory size overflow".into()))?;
    }

    let count_u16 = u16::try_from(remaining.len())
        .map_err(|_| RestoreError::Overflow("Entry count exceeds ZIP EOCD u16".into()))?;
    let cd_size_u32 = u32::try_from(cd_size)
        .map_err(|_| RestoreError::Overflow("CD size exceeds ZIP EOCD u32".into()))?;
    let cd_offset_u32 = u32::try_from(cd_offset)
        .map_err(|_| RestoreError::Overflow("CD offset exceeds ZIP EOCD u32".into()))?;

    let mut eocd = [0u8; 22];
    eocd[0..4].copy_from_slice(&EOCD_SIG.to_le_bytes());
    eocd[8..10].copy_from_slice(&count_u16.to_le_bytes());
    eocd[10..12].copy_from_slice(&count_u16.to_le_bytes());
    eocd[12..16].copy_from_slice(&cd_size_u32.to_le_bytes());
    eocd[16..20].copy_from_slice(&cd_offset_u32.to_le_bytes());
    file.write_all(&eocd)?;
    fs.fsync_file(&file)?;

    let final_len = file.metadata()?.len();
    drop(file);

    let mut writer = JournalWriter::open_append(&j_path)?;
    writer.append(&JournalRecord::Restored, fs)?;
    let _ = fs::remove_file(&j_path);
    let _ = fs::remove_file(&t_path);

    sink.on_state(StateEvent {
        state: EngineState::Restored,
        message: format!("Restored archive with {} remaining file(s).", remaining.len()),
    });

    Ok(RestoreSummary {
        remaining_entries: remaining.len() as u64,
        restored_archive_size: final_len,
    })
}

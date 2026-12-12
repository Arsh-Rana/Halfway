//! Append-only crash-safe journal (`<archive>.halfway`) + saved tail index (`<archive>.halfway.tail`).

use crate::crash::{maybe_crash, CrashPoint};
use crate::safety::validate_rel_path;
use crc32fast::Hasher;
use halfway_formats::ExtractUnit;
use halfway_platform::Fs;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

const MAGIC: &[u8; 8] = b"HWJRNL01";
const VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum JournalError {
    #[error("Journal I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Invalid or unsupported journal format: {0}")]
    InvalidFormat(String),
    #[error("Journal safety violation: {0}")]
    Safety(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalMode {
    InPlace,
    KeepArchive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JournalCollision {
    Refuse,
    Replace,
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JournalRecord {
    Header {
        archive_path: String,
        output_dir: String,
        initial_archive_size: u64,
        initial_index_offset: u64,
        mode: JournalMode,
        collision: JournalCollision,
    },
    UnitDone {
        unit_id: u64,
        rel_path: String,
        archive_new_len: u64,
        extracted_bytes: u64,
    },
    Completed,
    Restored,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TailIndex {
    pub format: String,
    pub units: Vec<ExtractUnit>,
}

#[derive(Debug)]
pub struct JournalState {
    pub archive_path: PathBuf,
    pub output_dir: PathBuf,
    pub initial_archive_size: u64,
    pub initial_index_offset: u64,
    pub mode: JournalMode,
    pub collision: JournalCollision,
    pub done_unit_ids: HashSet<u64>,
    pub last_truncated_len: u64,
    pub extracted_bytes: u64,
    pub completed: bool,
    pub restored: bool,
}

pub fn journal_paths(archive_path: &Path) -> (PathBuf, PathBuf) {
    let mut j = archive_path.as_os_str().to_os_string();
    j.push(".halfway");
    let mut t = archive_path.as_os_str().to_os_string();
    t.push(".halfway.tail");
    (PathBuf::from(j), PathBuf::from(t))
}

pub fn write_tail_index(tail_path: &Path, tail: &TailIndex, fs: &dyn Fs) -> Result<(), JournalError> {
    let tmp = tail_path.with_extension("tail.tmp");
    let data = serde_json::to_vec(tail)
        .map_err(|e| JournalError::InvalidFormat(e.to_string()))?;
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp)?;
        f.write_all(&data)?;
        fs.fsync_file(&f)?;
    }
    fs.atomic_rename(&tmp, tail_path)?;
    Ok(())
}

pub fn read_tail_index(tail_path: &Path) -> Result<TailIndex, JournalError> {
    let data = fs::read(tail_path)?;
    serde_json::from_slice(&data).map_err(|e| JournalError::InvalidFormat(e.to_string()))
}

pub struct JournalWriter {
    file: File,
}

impl JournalWriter {
    pub fn create(
        path: &Path,
        header: JournalRecord,
        fs: &dyn Fs,
    ) -> Result<Self, JournalError> {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(path)?;
        f.write_all(MAGIC)?;
        f.write_all(&VERSION.to_le_bytes())?;
        let mut writer = Self { file: f };
        writer.append(&header, fs)?;
        Ok(writer)
    }

    pub fn open_append(path: &Path) -> Result<Self, JournalError> {
        let mut f = OpenOptions::new().read(true).write(true).open(path)?;
        f.seek(SeekFrom::End(0))?;
        Ok(Self { file: f })
    }

    pub fn append(&mut self, record: &JournalRecord, fs: &dyn Fs) -> Result<(), JournalError> {
        let payload = serde_json::to_vec(record)
            .map_err(|e| JournalError::InvalidFormat(e.to_string()))?;
        let len = u32::try_from(payload.len())
            .map_err(|_| JournalError::InvalidFormat("Journal record too large".into()))?;
        let mut hasher = Hasher::new();
        hasher.update(&payload);
        let crc = hasher.finalize();

        self.file.write_all(&len.to_le_bytes())?;
        // Allow crash injection mid-journal after writing length prefix
        if matches!(record, JournalRecord::UnitDone { .. }) {
            maybe_crash(CrashPoint::MidJournal);
        }
        self.file.write_all(&crc.to_le_bytes())?;
        self.file.write_all(&payload)?;
        fs.fsync_file(&self.file)?;
        Ok(())
    }
}

pub fn load_journal(
    journal_path: &Path,
    expected_archive: &Path,
) -> Result<JournalState, JournalError> {
    let mut f = File::open(journal_path)?;
    let file_len = f.metadata()?.len();
    if file_len < 12 {
        return Err(JournalError::InvalidFormat("Journal truncated before header".into()));
    }
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(JournalError::InvalidFormat("Bad journal magic bytes".into()));
    }
    let mut ver_buf = [0u8; 4];
    f.read_exact(&mut ver_buf)?;
    let ver = u32::from_le_bytes(ver_buf);
    if ver != VERSION {
        return Err(JournalError::InvalidFormat(format!(
            "Unsupported journal version {ver} (expected {VERSION})"
        )));
    }

    let mut header_seen = false;
    let mut state: Option<JournalState> = None;

    loop {
        let pos = f.stream_position()?;
        if pos >= file_len {
            break;
        }
        let mut hdr = [0u8; 8];
        if f.read_exact(&mut hdr).is_err() {
            // Partial trailing record from crash mid-journal: truncate cleanly and stop
            break;
        }
        let rec_len = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let expected_crc = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        if pos + 8 + rec_len as u64 > file_len {
            // Partial trailing record
            break;
        }
        let mut payload = vec![0u8; rec_len];
        if f.read_exact(&mut payload).is_err() {
            break;
        }
        let mut hasher = Hasher::new();
        hasher.update(&payload);
        if hasher.finalize() != expected_crc {
            // Corrupt trailing record
            break;
        }

        let rec: JournalRecord = serde_json::from_slice(&payload)
            .map_err(|e| JournalError::InvalidFormat(e.to_string()))?;

        match rec {
            JournalRecord::Header {
                archive_path,
                output_dir,
                initial_archive_size,
                initial_index_offset,
                mode,
                collision,
            } => {
                if header_seen {
                    return Err(JournalError::InvalidFormat("Duplicate journal header".into()));
                }
                let rec_arch = PathBuf::from(&archive_path);
                if !same_path(&rec_arch, expected_archive) {
                    return Err(JournalError::Safety(format!(
                        "Journal belongs to '{archive_path}', not '{}'",
                        expected_archive.display()
                    )));
                }
                header_seen = true;
                state = Some(JournalState {
                    archive_path: rec_arch,
                    output_dir: PathBuf::from(output_dir),
                    initial_archive_size,
                    initial_index_offset,
                    mode,
                    collision,
                    done_unit_ids: HashSet::new(),
                    last_truncated_len: initial_index_offset,
                    extracted_bytes: 0,
                    completed: false,
                    restored: false,
                });
            }
            JournalRecord::UnitDone {
                unit_id,
                rel_path,
                archive_new_len,
                extracted_bytes,
            } => {
                let st = state.as_mut().ok_or_else(|| {
                    JournalError::InvalidFormat("UnitDone before Header".into())
                })?;
                validate_rel_path(&rel_path)
                    .map_err(|e| JournalError::Safety(e.to_string()))?;
                st.done_unit_ids.insert(unit_id);
                st.last_truncated_len = st.last_truncated_len.min(archive_new_len);
                st.extracted_bytes = st.extracted_bytes.saturating_add(extracted_bytes);
            }
            JournalRecord::Completed => {
                if let Some(st) = state.as_mut() {
                    st.completed = true;
                }
            }
            JournalRecord::Restored => {
                if let Some(st) = state.as_mut() {
                    st.restored = true;
                }
            }
        }
    }

    state.ok_or_else(|| JournalError::InvalidFormat("Journal missing Header record".into()))
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a.file_name().is_some() && a.file_name() == b.file_name(),
    }
}

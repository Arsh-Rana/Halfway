//! Crash-safe ordered extraction executor (reverse-truncate & keep-archive modes).

use crate::crash::{maybe_crash, CrashPoint};
use crate::events::{
    CancelToken, EngineState, ErrorEvent, ProgressEvent, ProgressSink, StateEvent,
};
use crate::journal::{
    journal_paths, load_journal, read_tail_index, write_tail_index, JournalCollision,
    JournalError, JournalMode, JournalRecord, JournalWriter, TailIndex,
};
use crate::planner::{build_plan, CollisionPolicy, ExtractMode, PlanRequest, PlannerError};
use crate::safety::{ensure_no_symlink_escape, validate_rel_path, SafetyError};
use halfway_formats::{open_format, ExtractUnit, FormatError, ReadFormat};
use halfway_platform::Fs;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("Planner error: {0}")]
    Planner(#[from] PlannerError),
    #[error("Format error: {0}")]
    Format(#[from] FormatError),
    #[error("Journal error: {0}")]
    Journal(#[from] JournalError),
    #[error("Safety error: {0}")]
    Safety(#[from] SafetyError),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("Plan does not fit: {0}")]
    DoesNotFit(String),
    #[error("Destination file already exists: '{0}'")]
    Collision(String),
    #[error("Refused to truncate archive in keep-archive mode")]
    TruncateForbiddenInKeepMode,
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub archive_path: PathBuf,
    pub output_dir: PathBuf,
    pub mode: ExtractMode,
    pub collision: CollisionPolicy,
    pub verify_first: bool,
    pub keep_free_margin_bytes: Option<u64>,
    pub password: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSummary {
    pub units_extracted: u64,
    pub units_skipped: u64,
    pub bytes_extracted: u64,
    pub bytes_freed: u64,
    pub paused: bool,
    pub completed: bool,
}

fn to_journal_mode(m: ExtractMode) -> JournalMode {
    match m {
        ExtractMode::InPlace => JournalMode::InPlace,
        ExtractMode::KeepArchive => JournalMode::KeepArchive,
    }
}

fn from_journal_mode(m: JournalMode) -> ExtractMode {
    match m {
        JournalMode::InPlace => ExtractMode::InPlace,
        JournalMode::KeepArchive => ExtractMode::KeepArchive,
    }
}

fn to_journal_collision(c: CollisionPolicy) -> JournalCollision {
    match c {
        CollisionPolicy::Refuse => JournalCollision::Refuse,
        CollisionPolicy::Replace => JournalCollision::Replace,
        CollisionPolicy::Skip => JournalCollision::Skip,
        CollisionPolicy::KeepBoth => JournalCollision::KeepBoth,
    }
}

fn from_journal_collision(c: JournalCollision) -> CollisionPolicy {
    match c {
        JournalCollision::Refuse => CollisionPolicy::Refuse,
        JournalCollision::Replace => CollisionPolicy::Replace,
        JournalCollision::Skip => CollisionPolicy::Skip,
        JournalCollision::KeepBoth => CollisionPolicy::KeepBoth,
    }
}

pub fn execute_run(
    fs: &dyn Fs,
    req: &RunRequest,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<RunSummary, ExecutorError> {
    sink.on_state(StateEvent {
        state: EngineState::Planning,
        message: "Planning extraction...".into(),
    });

    let fmt = open_format(&req.archive_path)?;
    let plan = build_plan(
        fmt.as_ref(),
        fs,
        &PlanRequest {
            archive_path: req.archive_path.clone(),
            output_dir: req.output_dir.clone(),
            mode: req.mode,
            keep_free_margin_bytes: req.keep_free_margin_bytes,
        },
    )?;

    if !plan.fits {
        let msg = plan
            .reason
            .clone()
            .unwrap_or_else(|| "Not enough free space.".into());
        sink.on_error(ErrorEvent {
            message: msg.clone(),
        });
        return Err(ExecutorError::DoesNotFit(msg));
    }

    fs::create_dir_all(&req.output_dir)?;

    if req.verify_first {
        sink.on_state(StateEvent {
            state: EngineState::Verifying,
            message: "Verifying archive before extraction...".into(),
        });
        let mut vf = File::open(&req.archive_path)?;
        for u in fmt.units() {
            if cancel.is_cancelled() {
                sink.on_state(StateEvent {
                    state: EngineState::Paused,
                    message: "Paused during verification.".into(),
                });
                return Ok(RunSummary {
                    units_extracted: 0,
                    units_skipped: 0,
                    bytes_extracted: 0,
                    bytes_freed: 0,
                    paused: true,
                    completed: false,
                });
            }
            if !u.entry.is_dir && !u.entry.is_symlink {
                fmt.decode_unit(&mut vf, u, req.password.as_deref(), &mut |_chunk| Ok(()))?;
            }
        }
    }

    let (j_path, t_path) = journal_paths(&req.archive_path);
    let tail = TailIndex {
        format: fmt.format_name().to_string(),
        units: fmt.units().to_vec(),
    };
    write_tail_index(&t_path, &tail, fs)?;

    let mut writer = JournalWriter::create(
        &j_path,
        JournalRecord::Header {
            archive_path: req.archive_path.to_string_lossy().to_string(),
            output_dir: req.output_dir.to_string_lossy().to_string(),
            initial_archive_size: fmt.archive_size(),
            initial_index_offset: fmt.index_offset(),
            mode: to_journal_mode(plan.mode),
            collision: to_journal_collision(req.collision),
        },
        fs,
    )?;

    run_loop(
        fs,
        fmt.as_ref(),
        &req.archive_path,
        &req.output_dir,
        plan.mode,
        req.collision,
        req.password.as_deref(),
        &HashSet::new(),
        fmt.archive_size(),
        0,
        &mut writer,
        &j_path,
        &t_path,
        false,
        sink,
        cancel,
    )
}

pub fn execute_resume(
    fs: &dyn Fs,
    archive_path: &Path,
    password: Option<&[u8]>,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<RunSummary, ExecutorError> {
    let (j_path, t_path) = journal_paths(archive_path);
    let state = load_journal(&j_path, archive_path)?;
    if state.completed {
        return Ok(RunSummary {
            units_extracted: state.done_unit_ids.len() as u64,
            units_skipped: 0,
            bytes_extracted: state.extracted_bytes,
            bytes_freed: 0,
            paused: false,
            completed: true,
        });
    }

    let tail = read_tail_index(&t_path)?;
    let mode = from_journal_mode(state.mode);
    let collision = from_journal_collision(state.collision);

    // Ensure archive is truncated cleanly to last_truncated_len if a crash occurred between journal and truncate
    if mode == ExtractMode::InPlace && archive_path.exists() {
        let cur_len = fs::metadata(archive_path)?.len();
        if cur_len > state.last_truncated_len {
            let mut af = OpenOptions::new().read(true).write(true).open(archive_path)?;
            truncate_archive_guarded(fs, &mut af, state.last_truncated_len, mode)?;
            fs.fsync_file(&af)?;
        }
    }

    let fmt = SavedZipReader {
        format: tail.format,
        archive_size: state.initial_archive_size,
        index_offset: state.initial_index_offset,
        units: tail.units,
    };

    let mut writer = JournalWriter::open_append(&j_path)?;
    run_loop(
        fs,
        &fmt,
        archive_path,
        &state.output_dir,
        mode,
        collision,
        password,
        &state.done_unit_ids,
        state.last_truncated_len,
        state.extracted_bytes,
        &mut writer,
        &j_path,
        &t_path,
        true,
        sink,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_loop(
    fs: &dyn Fs,
    fmt: &dyn ReadFormat,
    archive_path: &Path,
    output_dir: &Path,
    mode: ExtractMode,
    collision: CollisionPolicy,
    password: Option<&[u8]>,
    already_done: &HashSet<u64>,
    initial_archive_remaining: u64,
    initial_extracted_bytes: u64,
    writer: &mut JournalWriter,
    j_path: &Path,
    t_path: &Path,
    is_resuming: bool,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<RunSummary, ExecutorError> {
    sink.on_state(StateEvent {
        state: EngineState::Running,
        message: "Extracting...".into(),
    });

    let units = fmt.units();
    let total_units = units.len() as u64;
    let total_uncompressed: u64 = units.iter().map(|u| u.entry.uncompressed_size).sum();

    let mut archive_file = if mode == ExtractMode::InPlace {
        OpenOptions::new().read(true).write(true).open(archive_path)?
    } else {
        File::open(archive_path)?
    };

    let mut units_done = already_done.len() as u64;
    let mut units_skipped: u64 = 0;
    let mut extracted_bytes = initial_extracted_bytes;
    let mut archive_remaining = initial_archive_remaining;
    let mut bytes_freed: u64 = 0;
    let mut crossed_halfway = false;
    let mut deferred_symlinks: Vec<&ExtractUnit> = Vec::new();
    let replaced_dir = output_dir.join(".halfway-replaced");
    let mut resume_boundary_pending = is_resuming;

    for unit in units.iter().rev() {
        if cancel.is_cancelled() {
            sink.on_state(StateEvent {
                state: EngineState::Paused,
                message: "Paused safely. Resume or restore anytime.".into(),
            });
            return Ok(RunSummary {
                units_extracted: units_done,
                units_skipped,
                bytes_extracted: extracted_bytes,
                bytes_freed,
                paused: true,
                completed: false,
            });
        }

        if already_done.contains(&unit.unit_id) {
            continue;
        }

        let rel = validate_rel_path(&unit.entry.path)?;
        ensure_no_symlink_escape(output_dir, &rel)?;

        if unit.entry.is_symlink {
            deferred_symlinks.push(unit);
            continue;
        }

        let dest = output_dir.join(&rel);
        if unit.entry.is_dir {
            fs::create_dir_all(&dest)?;
            units_done += 1;
            writer.append(
                &JournalRecord::UnitDone {
                    unit_id: unit.unit_id,
                    rel_path: unit.entry.path.clone(),
                    archive_new_len: unit.start_offset,
                    extracted_bytes: 0,
                },
                fs,
            )?;
            if mode == ExtractMode::InPlace {
                let prev = archive_remaining;
                truncate_archive_guarded(fs, &mut archive_file, unit.start_offset, mode)?;
                fs.fsync_file(&archive_file)?;
                archive_remaining = unit.start_offset;
                bytes_freed = bytes_freed.saturating_add(prev.saturating_sub(archive_remaining));
            }
            continue;
        }

        // Handle collisions (if resuming right after atomic_rename before UnitDone, allow replacing the boundary unit)
        let effective_collision = if resume_boundary_pending {
            resume_boundary_pending = false;
            if collision == CollisionPolicy::Refuse && dest.exists() {
                CollisionPolicy::Replace
            } else {
                collision
            }
        } else {
            collision
        };
        let final_dest = match resolve_collision(&dest, effective_collision, &replaced_dir, output_dir, fs)? {
            CollisionAction::WriteTo(p) => p,
            CollisionAction::Skip => {
                units_skipped += 1;
                units_done += 1;
                writer.append(
                    &JournalRecord::UnitDone {
                        unit_id: unit.unit_id,
                        rel_path: unit.entry.path.clone(),
                        archive_new_len: unit.start_offset,
                        extracted_bytes: 0,
                    },
                    fs,
                )?;
                if mode == ExtractMode::InPlace {
                    let prev = archive_remaining;
                    truncate_archive_guarded(fs, &mut archive_file, unit.start_offset, mode)?;
                    fs.fsync_file(&archive_file)?;
                    archive_remaining = unit.start_offset;
                    bytes_freed = bytes_freed.saturating_add(prev.saturating_sub(archive_remaining));
                }
                continue;
            }
        };

        if let Some(parent) = final_dest.parent() {
            fs::create_dir_all(parent)?;
        }

        maybe_crash(CrashPoint::BeforeWrite);

        let tmp_path = output_dir.join(format!(".halfway-tmp-{}", unit.unit_id));
        let mut tmp_file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&tmp_path)?;

        let decode_res = fmt.decode_unit(&mut archive_file, unit, password, &mut |chunk| {
            tmp_file.write_all(chunk)
        });
        if let Err(e) = decode_res {
            drop(tmp_file);
            let _ = fs::remove_file(&tmp_path);
            return Err(ExecutorError::Format(e));
        }

        maybe_crash(CrashPoint::AfterWrite);
        fs.fsync_file(&tmp_file)?;
        drop(tmp_file);
        maybe_crash(CrashPoint::AfterFsync);

        fs.atomic_rename(&tmp_path, &final_dest)?;
        if let Some(parent) = final_dest.parent() {
            fs.fsync_dir(parent)?;
        }
        maybe_crash(CrashPoint::AfterRename);

        writer.append(
            &JournalRecord::UnitDone {
                unit_id: unit.unit_id,
                rel_path: unit.entry.path.clone(),
                archive_new_len: unit.start_offset,
                extracted_bytes: unit.entry.uncompressed_size,
            },
            fs,
        )?;

        maybe_crash(CrashPoint::BeforeTruncate);
        if mode == ExtractMode::InPlace {
            let prev = archive_remaining;
            truncate_archive_guarded(fs, &mut archive_file, unit.start_offset, mode)?;
            fs.fsync_file(&archive_file)?;
            archive_remaining = unit.start_offset;
            bytes_freed = bytes_freed.saturating_add(prev.saturating_sub(archive_remaining));
        }
        maybe_crash(CrashPoint::AfterTruncate);

        units_done += 1;
        extracted_bytes = extracted_bytes.saturating_add(unit.entry.uncompressed_size);
        let now_halfway = !crossed_halfway && extracted_bytes >= archive_remaining;
        if now_halfway {
            crossed_halfway = true;
        }

        sink.on_progress(ProgressEvent {
            units_done,
            units_total: total_units,
            archive_remaining_bytes: archive_remaining,
            extracted_bytes,
            total_uncompressed_bytes: total_uncompressed,
            current_path: unit.entry.path.clone(),
            crossed_halfway: now_halfway,
        });
    }

    // Create deferred symlinks last (only after all regular files are extracted)
    for sym_unit in deferred_symlinks {
        let rel = validate_rel_path(&sym_unit.entry.path)?;
        ensure_no_symlink_escape(output_dir, &rel)?;
        let mut target_bytes = Vec::new();
        fmt.decode_unit(&mut archive_file, sym_unit, password, &mut |c| {
            target_bytes.extend_from_slice(c);
            Ok(())
        })?;
        let target_str = String::from_utf8_lossy(&target_bytes).to_string();
        let link_path = output_dir.join(&rel);
        if let Some(p) = link_path.parent() {
            fs::create_dir_all(p)?;
        }
        create_symlink(&target_str, &link_path)?;
        units_done += 1;
        writer.append(
            &JournalRecord::UnitDone {
                unit_id: sym_unit.unit_id,
                rel_path: sym_unit.entry.path.clone(),
                archive_new_len: sym_unit.start_offset,
                extracted_bytes: 0,
            },
            fs,
        )?;
        if mode == ExtractMode::InPlace {
            let prev = archive_remaining;
            truncate_archive_guarded(fs, &mut archive_file, sym_unit.start_offset, mode)?;
            fs.fsync_file(&archive_file)?;
            archive_remaining = sym_unit.start_offset;
            bytes_freed = bytes_freed.saturating_add(prev.saturating_sub(archive_remaining));
        }
    }

    drop(archive_file);

    if mode == ExtractMode::InPlace && archive_path.exists() {
        fs.remove_file(archive_path)?;
    }
    if replaced_dir.exists() {
        let _ = fs::remove_dir_all(&replaced_dir);
    }

    writer.append(&JournalRecord::Completed, fs)?;
    let _ = fs::remove_file(j_path);
    let _ = fs::remove_file(t_path);

    sink.on_state(StateEvent {
        state: EngineState::Completed,
        message: "Done".into(),
    });

    Ok(RunSummary {
        units_extracted: units_done,
        units_skipped,
        bytes_extracted: extracted_bytes,
        bytes_freed,
        paused: false,
        completed: true,
    })
}

fn truncate_archive_guarded(
    fs: &dyn Fs,
    file: &mut File,
    new_len: u64,
    mode: ExtractMode,
) -> Result<(), ExecutorError> {
    if mode != ExtractMode::InPlace {
        return Err(ExecutorError::TruncateForbiddenInKeepMode);
    }
    fs.truncate(file, new_len)?;
    Ok(())
}

enum CollisionAction {
    WriteTo(PathBuf),
    Skip,
}

fn resolve_collision(
    dest: &Path,
    policy: CollisionPolicy,
    replaced_dir: &Path,
    output_dir: &Path,
    fs: &dyn Fs,
) -> Result<CollisionAction, ExecutorError> {
    if !dest.exists() {
        return Ok(CollisionAction::WriteTo(dest.to_path_buf()));
    }
    match policy {
        CollisionPolicy::Refuse => Err(ExecutorError::Collision(
            dest.to_string_lossy().to_string(),
        )),
        CollisionPolicy::Skip => Ok(CollisionAction::Skip),
        CollisionPolicy::Replace => {
            let rel = dest.strip_prefix(output_dir).unwrap_or(dest);
            let backup = replaced_dir.join(rel);
            if let Some(p) = backup.parent() {
                fs::create_dir_all(p)?;
            }
            fs.atomic_rename(dest, &backup)?;
            Ok(CollisionAction::WriteTo(dest.to_path_buf()))
        }
        CollisionPolicy::KeepBoth => {
            let stem = dest
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            let ext = dest.extension().and_then(|e| e.to_str());
            let parent = dest.parent().unwrap_or(output_dir);
            let mut n = 1u64;
            loop {
                let candidate_name = match ext {
                    Some(e) => format!("{stem} ({n}).{e}"),
                    None => format!("{stem} ({n})"),
                };
                let cand = parent.join(candidate_name);
                if !cand.exists() {
                    return Ok(CollisionAction::WriteTo(cand));
                }
                n += 1;
            }
        }
    }
}

#[cfg(unix)]
fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn create_symlink(target: &str, link: &Path) -> io::Result<()> {
    // On Windows without Developer Mode, symlink creation may return ERROR_PRIVILEGE_NOT_HELD;
    // try file symlink, and if privilege is missing, write a small text note? No, fail or succeed cleanly.
    std::os::windows::fs::symlink_file(target, link)
}

/// Lightweight ReadFormat backed by saved TailIndex for `resume()`.
struct SavedZipReader {
    format: String,
    archive_size: u64,
    index_offset: u64,
    units: Vec<ExtractUnit>,
}

impl ReadFormat for SavedZipReader {
    fn format_name(&self) -> &'static str {
        if self.format == "zip" {
            "zip"
        } else {
            "unknown"
        }
    }
    fn archive_size(&self) -> u64 {
        self.archive_size
    }
    fn free_granularity(&self) -> halfway_formats::FreeGranularity {
        halfway_formats::FreeGranularity::ReverseTruncate
    }
    fn entry_count(&self) -> u64 {
        self.units.len() as u64
    }
    fn index_offset(&self) -> u64 {
        self.index_offset
    }
    fn units(&self) -> &[ExtractUnit] {
        &self.units
    }
    fn decode_unit(
        &self,
        file: &mut File,
        unit: &ExtractUnit,
        password: Option<&[u8]>,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<halfway_formats::DecodeCheck, FormatError> {
        halfway_formats::zip::decode_zip_unit(file, unit, password, sink)
    }
}

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

use engine::{
    advise_operation_mode, compress_zip, describe_recovery_state, detect_format, dry_run_extract,
    enforce_probe_for_mode, extract_zip_with_options, finalize_partial_compress,
    finalize_partial_extract, parse_central_directory, preview_archive_nested, resume_compress_zip,
    resume_extract_zip, ArchiveFormat, CompressSummary, DeletePolicy, DryRunReport, ExtractOptions,
    ExtractSummary, FormatCapabilities, OperationMode, PreviewNode, ProgressEvent, RecoveryReport,
    RecoveryState, SafetyPolicy, StorageAdvice,
};
use storage::{
    probe_space_saver_support, DirOutput, FileJournal, FileSourceManager, FileStorage, Journal,
    JournalEntryMeta, JournalRecord, SpaceSaverProbeResult,
};

pub struct CancelState(pub Arc<AtomicBool>);

#[cfg(target_os = "android")]
mod android_saf;

mod commands {
    use super::*;

    #[derive(serde::Serialize)]
    pub struct ArchiveOverview {
        pub format: ArchiveFormat,
        pub capabilities: FormatCapabilities,
        pub entries: Vec<JournalEntryMeta>,
        pub nested_preview: Vec<PreviewNode>,
        pub dry_run: Option<DryRunReport>,
        pub space_saver_probe: Option<SpaceSaverProbeResult>,
    }

    #[derive(serde::Serialize)]
    pub struct DroppedItemInfo {
        pub path: String,
        pub name: String,
        pub kind: String,
        pub detected_type: String,
        pub size: u64,
        pub accepted: bool,
        pub rejection_reason: Option<String>,
    }

    #[derive(serde::Serialize)]
    pub struct CompressDryRunInfo {
        pub file_count: usize,
        pub total_source_bytes: u64,
        pub peak_bytes_space_saver: u64,
        pub peak_bytes_normal: u64,
        pub summary: String,
    }

    #[derive(serde::Serialize)]
    pub struct DropInspectionResult {
        pub items: Vec<DroppedItemInfo>,
        pub suggested_direction: String,
        pub overview: Option<ArchiveOverview>,
        pub compress_dry_run: Option<CompressDryRunInfo>,
        pub space_saver_probe: Option<SpaceSaverProbeResult>,
    }

    fn walk_dir_stats(dir: &std::path::Path) -> (usize, u64) {
        let mut files = 0usize;
        let mut bytes = 0u64;
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            for entry in read_dir.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let (f, b) = walk_dir_stats(&p);
                    files += f;
                    bytes = bytes.saturating_add(b);
                } else if p.is_file() {
                    files += 1;
                    bytes = bytes.saturating_add(entry.metadata().map(|m| m.len()).unwrap_or(0));
                }
            }
        }
        (files, bytes)
    }

    fn has_archive_extension(path: &std::path::Path) -> bool {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        matches!(
            ext.as_str(),
            "zip"
                | "zipx"
                | "fold"
                | "7z"
                | "rar"
                | "rev"
                | "gz"
                | "tgz"
                | "zst"
                | "tzst"
                | "cab"
                | "lzh"
                | "arj"
                | "arc"
                | "zoo"
                | "pak"
                | "sit"
                | "sitx"
                | "ace"
                | "pea"
                | "dar"
                | "wim"
                | "uha"
        )
    }

    #[tauri::command]
    pub fn inspect_dropped_paths(paths: Vec<String>) -> Result<DropInspectionResult, String> {
        let mut items = Vec::with_capacity(paths.len());
        let mut first_archive_path: Option<String> = None;
        let mut compress_files = 0usize;
        let mut compress_bytes = 0u64;
        let mut probe_candidate_dir: Option<PathBuf> = None;

        for raw_path in paths {
            let p = PathBuf::from(&raw_path);
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| raw_path.clone());

            if !p.exists() {
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "file".into(),
                    detected_type: "Missing".into(),
                    size: 0,
                    accepted: false,
                    rejection_reason: Some("Path does not exist".into()),
                });
                continue;
            }

            if p.is_dir() {
                let (fcount, total_size) = walk_dir_stats(&p);
                let accepted = fcount > 0;
                if accepted && probe_candidate_dir.is_none() {
                    probe_candidate_dir = Some(p.clone());
                }
                if accepted {
                    compress_files += fcount;
                    compress_bytes = compress_bytes.saturating_add(total_size);
                }
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "directory".into(),
                    detected_type: "Directory".into(),
                    size: total_size,
                    accepted,
                    rejection_reason: if accepted {
                        None
                    } else {
                        Some("Folder is empty".into())
                    },
                });
                continue;
            }

            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "file".into(),
                    detected_type: "Empty".into(),
                    size: 0,
                    accepted: false,
                    rejection_reason: Some("File is empty (0 bytes)".into()),
                });
                continue;
            }

            let storage = match FileStorage::open(&p) {
                Ok(s) => s,
                Err(e) => {
                    items.push(DroppedItemInfo {
                        path: raw_path,
                        name,
                        kind: "file".into(),
                        detected_type: "Unreadable".into(),
                        size,
                        accepted: false,
                        rejection_reason: Some(format!("Cannot open file: {}", e)),
                    });
                    continue;
                }
            };

            let fmt = detect_format(&storage).unwrap_or(ArchiveFormat::Unknown);
            if fmt != ArchiveFormat::Unknown {
                let caps = fmt.capabilities();
                let mut accepted = caps.can_extract;
                let mut rejection_reason = if caps.can_extract {
                    None
                } else {
                    Some(caps.notes.clone())
                };

                if accepted && fmt == ArchiveFormat::Zip {
                    if let Err(e) = parse_central_directory(&storage) {
                        accepted = false;
                        rejection_reason = Some(format!("Invalid ZIP central directory: {}", e));
                    }
                }

                if accepted && first_archive_path.is_none() {
                    first_archive_path = Some(raw_path.clone());
                }

                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "archive".into(),
                    detected_type: format!("{:?}", fmt),
                    size,
                    accepted,
                    rejection_reason,
                });
            } else if has_archive_extension(&p) {
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "archive".into(),
                    detected_type: "Unknown".into(),
                    size,
                    accepted: false,
                    rejection_reason: Some("Unrecognized magic bytes (not a valid archive)".into()),
                });
            } else {
                compress_files += 1;
                compress_bytes = compress_bytes.saturating_add(size);
                if probe_candidate_dir.is_none() {
                    probe_candidate_dir = p.parent().map(|d| d.to_path_buf());
                }
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "file".into(),
                    detected_type: "Raw file".into(),
                    size,
                    accepted: true,
                    rejection_reason: None,
                });
            }
        }

        if let Some(archive_path) = first_archive_path {
            let overview = inspect_archive(archive_path).ok();
            let probe = overview.as_ref().and_then(|o| o.space_saver_probe.clone());
            return Ok(DropInspectionResult {
                items,
                suggested_direction: "extract".into(),
                overview,
                compress_dry_run: None,
                space_saver_probe: probe,
            });
        }

        let compress_dry_run = if compress_files > 0 {
            let peak_normal = compress_bytes.saturating_mul(2);
            let peak_ss = compress_bytes;
            Some(CompressDryRunInfo {
                file_count: compress_files,
                total_source_bytes: compress_bytes,
                peak_bytes_space_saver: peak_ss,
                peak_bytes_normal: peak_normal,
                summary: format!(
                    "{} files ({}), Space-saver peak {} vs {} normal.",
                    compress_files,
                    engine::format_human_bytes(compress_bytes),
                    engine::format_human_bytes(peak_ss),
                    engine::format_human_bytes(peak_normal)
                ),
            })
        } else {
            None
        };

        let space_saver_probe = probe_candidate_dir
            .filter(|d| d.is_dir())
            .and_then(|d| probe_space_saver_support(&d).ok());

        Ok(DropInspectionResult {
            items,
            suggested_direction: if compress_files > 0 {
                "compress".into()
            } else {
                "extract".into()
            },
            overview: None,
            compress_dry_run,
            space_saver_probe,
        })
    }

    #[tauri::command]
    pub fn probe_space_saver(target_path: String) -> Result<SpaceSaverProbeResult, String> {
        let p = PathBuf::from(&target_path);
        let probe_dir = if p.is_dir() {
            p.as_path()
        } else {
            p.parent().unwrap_or(p.as_path())
        };
        probe_space_saver_support(probe_dir).map_err(|e| e.to_string())
    }

    #[tauri::command]
    pub fn inspect_archive(archive_path: String) -> Result<ArchiveOverview, String> {
        let p = PathBuf::from(&archive_path);
        let storage = FileStorage::open(&p).map_err(|e| e.to_string())?;
        let format = detect_format(&storage).map_err(|e| e.to_string())?;
        let capabilities = format.capabilities();
        let nested_preview = preview_archive_nested(&storage, 3).unwrap_or_default();

        let (entries, dry_run) = if format == ArchiveFormat::Zip {
            let ents = parse_central_directory(&storage).map_err(|e| e.to_string())?;
            let dr = dry_run_extract(&storage, &SafetyPolicy::default()).ok();
            (ents, dr)
        } else {
            (Vec::new(), None)
        };

        let space_saver_probe = p
            .parent()
            .filter(|d| d.is_dir())
            .and_then(|dir| probe_space_saver_support(dir).ok());

        Ok(ArchiveOverview {
            format,
            capabilities,
            entries,
            nested_preview,
            dry_run,
            space_saver_probe,
        })
    }

    #[derive(serde::Serialize)]
    pub struct StartupRecoveryInfo {
        pub archive_path: String,
        pub archive_name: String,
        pub target_dir: String,
        pub journal_path: String,
        pub direction: String,
        pub completed_count: usize,
        pub remaining_count: usize,
        pub bytes_freed: u64,
        pub last_record_epoch_ms: Option<u64>,
        pub last_record_seq: Option<u64>,
        pub report: RecoveryReport,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct ActiveJobPointer {
        archive_path: String,
        target_dir: String,
        direction: String,
    }

    fn active_job_pointer_path(app: &AppHandle) -> Option<PathBuf> {
        app.path()
            .app_local_data_dir()
            .ok()
            .map(|d| d.join("active-job.json"))
    }

    fn save_active_job(app: &AppHandle, archive_path: &str, target_dir: &str, direction: &str) {
        if let Some(path) = active_job_pointer_path(app) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let ptr = ActiveJobPointer {
                archive_path: archive_path.to_string(),
                target_dir: target_dir.to_string(),
                direction: direction.to_string(),
            };
            if let Ok(json) = serde_json::to_vec(&ptr) {
                let _ = std::fs::write(path, json);
            }
        }
    }

    fn clear_active_job(app: &AppHandle) {
        if let Some(path) = active_job_pointer_path(app) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn build_startup_recovery(
        archive_path: &str,
        target_dir: &str,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        let p = PathBuf::from(archive_path);
        let journal_path = p.with_extension("fold-journal");
        if !journal_path.exists() {
            return Ok(None);
        }

        let journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let report = describe_recovery_state(&journal).map_err(|e| e.to_string())?;
        let (direction, completed_count, total) = match &report.state {
            RecoveryState::InProgress {
                direction,
                completed,
                total,
            } => (direction.clone(), *completed, *total),
            _ => return Ok(None),
        };

        let mut original_archive_len = 0u64;
        if let Ok(records) = journal.read_records() {
            for r in records {
                if let JournalRecord::ExtractHeader {
                    original_archive_len: orig,
                    ..
                } = r
                {
                    original_archive_len = orig;
                    break;
                }
            }
        }

        let bytes_freed = if direction == "extract" {
            let cur_len = std::fs::metadata(&p)
                .map(|m| m.len())
                .unwrap_or(original_archive_len);
            original_archive_len.saturating_sub(cur_len)
        } else {
            report.bytes_preserved
        };

        let last_record_epoch_ms = std::fs::metadata(&journal_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);

        let archive_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| archive_path.to_string());

        Ok(Some(StartupRecoveryInfo {
            archive_path: archive_path.to_string(),
            archive_name,
            target_dir: target_dir.to_string(),
            journal_path: journal_path.to_string_lossy().to_string(),
            direction,
            completed_count,
            remaining_count: total.saturating_sub(completed_count),
            bytes_freed,
            last_record_epoch_ms,
            last_record_seq: journal.last_synced_record(),
            report,
        }))
    }

    #[tauri::command]
    pub fn check_startup_recovery(app: AppHandle) -> Result<Option<StartupRecoveryInfo>, String> {
        let Some(ptr_path) = active_job_pointer_path(&app) else {
            return Ok(None);
        };
        if !ptr_path.exists() {
            return Ok(None);
        }
        let data = match std::fs::read(&ptr_path) {
            Ok(d) => d,
            Err(_) => return Ok(None),
        };
        let ptr: ActiveJobPointer = match serde_json::from_slice(&data) {
            Ok(p) => p,
            Err(_) => {
                clear_active_job(&app);
                return Ok(None);
            }
        };
        let res = build_startup_recovery(&ptr.archive_path, &ptr.target_dir)?;
        if res.is_none() {
            clear_active_job(&app);
        }
        Ok(res)
    }

    #[tauri::command]
    pub fn get_recovery_info(
        archive_path: String,
        target_dir: String,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        build_startup_recovery(&archive_path, &target_dir)
    }

    #[tauri::command]
    pub fn stop_and_keep_done(app: AppHandle, archive_path: String) -> Result<usize, String> {
        let p = PathBuf::from(&archive_path);
        let journal_path = p.with_extension("fold-journal");
        if !journal_path.exists() {
            clear_active_job(&app);
            return Ok(0);
        }

        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let report = describe_recovery_state(&journal).map_err(|e| e.to_string())?;
        let mut storage = FileStorage::open(&p).map_err(|e| e.to_string())?;

        let kept = if report.direction == "compress" {
            finalize_partial_compress(&mut storage, &mut journal).map_err(|e| e.to_string())?
        } else {
            finalize_partial_extract(&mut storage, &mut journal).map_err(|e| e.to_string())?
        };

        clear_active_job(&app);
        Ok(kept)
    }

    #[tauri::command]
    pub fn check_recovery(archive_path: String) -> Result<RecoveryReport, String> {
        let journal_path = PathBuf::from(&archive_path).with_extension("fold-journal");
        if !journal_path.exists() {
            return Ok(RecoveryReport {
                state: RecoveryState::Fresh,
                direction: String::new(),
                completed_items: Vec::new(),
                remaining_items: Vec::new(),
                bytes_preserved: 0,
                plain_language_summary: "No interrupted job found.".into(),
            });
        }
        let journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        describe_recovery_state(&journal).map_err(|e| e.to_string())
    }

    #[tauri::command]
    pub fn advise_mode(
        free_bytes: u64,
        archive_or_source_bytes: u64,
        estimated_output_bytes: u64,
    ) -> StorageAdvice {
        advise_operation_mode(free_bytes, archive_or_source_bytes, estimated_output_bytes)
    }

    #[tauri::command]
    pub fn cancel_current_job(cancel_state: State<CancelState>) {
        cancel_state
            .0
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[tauri::command]
    pub fn run_extract(
        app: AppHandle,
        cancel_state: State<CancelState>,
        archive_path: String,
        dest_dir: String,
        mode: OperationMode,
        selected_indices: Option<Vec<usize>>,
        enable_dedup: bool,
    ) -> Result<ExtractSummary, String> {
        cancel_state
            .0
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let p = PathBuf::from(&archive_path);
        let effective_mode = if mode == OperationMode::SpaceSaver {
            let probe_dir = p
                .parent()
                .unwrap_or_else(|| std::path::Path::new(&dest_dir));
            let probe = probe_space_saver_support(probe_dir).map_err(|e| e.to_string())?;
            enforce_probe_for_mode(mode, &probe).0
        } else {
            mode
        };
        let journal_path = p.with_extension("fold-journal");

        let mut storage = FileStorage::open(&p).map_err(|e| e.to_string())?;
        let mut output = DirOutput::with_motw_source(PathBuf::from(&dest_dir), &p);
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let sel_set: Option<HashSet<usize>> = selected_indices.map(|v| v.into_iter().collect());

        let mut emit_progress = |ev: ProgressEvent| {
            let _ = app.emit("fold://progress", ev);
        };

        let opts = ExtractOptions {
            mode: effective_mode,
            policy: SafetyPolicy::default(),
            enable_dedup,
            emit_stage_events: true,
            ..Default::default()
        };

        save_active_job(&app, &archive_path, &dest_dir, "extract");
        let summary = extract_zip_with_options(
            &mut storage,
            &mut output,
            &mut journal,
            &opts,
            sel_set.as_ref(),
            Some(&cancel_state.0),
            Some(&mut emit_progress),
        )
        .map_err(|e| e.to_string())?;
        if !summary.cancelled {
            clear_active_job(&app);
        }
        Ok(summary)
    }

    #[tauri::command]
    pub fn run_compress(
        app: AppHandle,
        cancel_state: State<CancelState>,
        source_dir: String,
        archive_path: String,
        mode: OperationMode,
        use_recycle_bin: bool,
        compression_level: u32,
    ) -> Result<CompressSummary, String> {
        cancel_state
            .0
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let p = PathBuf::from(&archive_path);
        let effective_mode = if mode == OperationMode::SpaceSaver {
            let probe = probe_space_saver_support(std::path::Path::new(&source_dir))
                .map_err(|e| e.to_string())?;
            enforce_probe_for_mode(mode, &probe).0
        } else {
            mode
        };
        let journal_path = p.with_extension("fold-journal");

        let mut storage = FileStorage::create(&p).map_err(|e| e.to_string())?;
        let mut sources = FileSourceManager::new(PathBuf::from(&source_dir));
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let del = if use_recycle_bin {
            DeletePolicy::RecycleBin
        } else {
            DeletePolicy::PermanentDelete
        };

        let mut emit_progress = |ev: ProgressEvent| {
            let _ = app.emit("fold://progress", ev);
        };

        save_active_job(&app, &archive_path, &source_dir, "compress");
        let summary = compress_zip(
            &mut storage,
            &mut sources,
            &mut journal,
            effective_mode,
            del,
            compression_level,
            Some(&cancel_state.0),
            Some(&mut emit_progress),
        )
        .map_err(|e| e.to_string())?;
        if !summary.cancelled {
            clear_active_job(&app);
        }
        Ok(summary)
    }

    #[tauri::command]
    pub fn run_resume_extract(
        app: AppHandle,
        cancel_state: State<CancelState>,
        archive_path: String,
        dest_dir: String,
    ) -> Result<ExtractSummary, String> {
        cancel_state
            .0
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let p = PathBuf::from(&archive_path);
        let journal_path = p.with_extension("fold-journal");

        let mut storage = FileStorage::open(&p).map_err(|e| e.to_string())?;
        let mut output = DirOutput::with_motw_source(PathBuf::from(&dest_dir), &p);
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;

        let mut emit_progress = |ev: ProgressEvent| {
            let _ = app.emit("fold://progress", ev);
        };

        save_active_job(&app, &archive_path, &dest_dir, "extract");
        let summary = resume_extract_zip(
            &mut storage,
            &mut output,
            &mut journal,
            OperationMode::SpaceSaver,
            &SafetyPolicy::default(),
            false,
            Some(&cancel_state.0),
            Some(&mut emit_progress),
        )
        .map_err(|e| e.to_string())?;
        if !summary.cancelled {
            clear_active_job(&app);
        }
        Ok(summary)
    }

    #[tauri::command]
    pub fn run_resume_compress(
        app: AppHandle,
        cancel_state: State<CancelState>,
        source_dir: String,
        archive_path: String,
    ) -> Result<CompressSummary, String> {
        cancel_state
            .0
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let p = PathBuf::from(&archive_path);
        let journal_path = p.with_extension("fold-journal");

        let mut storage = FileStorage::open(&p).map_err(|e| e.to_string())?;
        let mut sources = FileSourceManager::new(PathBuf::from(&source_dir));
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;

        let mut emit_progress = |ev: ProgressEvent| {
            let _ = app.emit("fold://progress", ev);
        };

        save_active_job(&app, &archive_path, &source_dir, "compress");
        let summary = resume_compress_zip(
            &mut storage,
            &mut sources,
            &mut journal,
            OperationMode::SpaceSaver,
            DeletePolicy::PermanentDelete,
            6,
            Some(&cancel_state.0),
            Some(&mut emit_progress),
        )
        .map_err(|e| e.to_string())?;
        if !summary.cancelled {
            clear_active_job(&app);
        }
        Ok(summary)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(CancelState(Arc::new(AtomicBool::new(false))))
        .invoke_handler(tauri::generate_handler![
            commands::inspect_archive,
            commands::inspect_dropped_paths,
            commands::probe_space_saver,
            commands::check_recovery,
            commands::check_startup_recovery,
            commands::get_recovery_info,
            commands::stop_and_keep_done,
            commands::advise_mode,
            commands::cancel_current_job,
            commands::run_extract,
            commands::run_compress,
            commands::run_resume_extract,
            commands::run_resume_compress,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Fold Tauri application");
}

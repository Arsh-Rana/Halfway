use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

use engine::{
    advise_operation_mode, compress_zip, describe_recovery_state, detect_format, dry_run_extract,
    enforce_probe_for_mode, extract_zip_with_options, parse_central_directory,
    preview_archive_nested, resume_compress_zip, resume_extract_zip, ArchiveFormat,
    CompressSummary, DeletePolicy, DryRunReport, ExtractOptions, ExtractSummary,
    FormatCapabilities, OperationMode, PreviewNode, ProgressEvent, RecoveryReport, RecoveryState,
    SafetyPolicy, StorageAdvice,
};
use storage::{
    probe_space_saver_support, DirOutput, FileJournal, FileSourceManager, FileStorage,
    JournalEntryMeta, SpaceSaverProbeResult,
};

pub struct CancelState(pub Arc<AtomicBool>);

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

    extract_zip_with_options(
        &mut storage,
        &mut output,
        &mut journal,
        &opts,
        sel_set.as_ref(),
        Some(&cancel_state.0),
        Some(&mut emit_progress),
    )
    .map_err(|e| e.to_string())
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

    compress_zip(
        &mut storage,
        &mut sources,
        &mut journal,
        effective_mode,
        del,
        compression_level,
        Some(&cancel_state.0),
        Some(&mut emit_progress),
    )
    .map_err(|e| e.to_string())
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

    resume_extract_zip(
        &mut storage,
        &mut output,
        &mut journal,
        OperationMode::SpaceSaver,
        &SafetyPolicy::default(),
        false,
        Some(&cancel_state.0),
        Some(&mut emit_progress),
    )
    .map_err(|e| e.to_string())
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

    resume_compress_zip(
        &mut storage,
        &mut sources,
        &mut journal,
        OperationMode::SpaceSaver,
        DeletePolicy::PermanentDelete,
        6,
        Some(&cancel_state.0),
        Some(&mut emit_progress),
    )
    .map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(CancelState(Arc::new(AtomicBool::new(false))))
        .invoke_handler(tauri::generate_handler![
            inspect_archive,
            inspect_dropped_paths,
            probe_space_saver,
            check_recovery,
            advise_mode,
            cancel_current_job,
            run_extract,
            run_compress,
            run_resume_extract,
            run_resume_compress,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Fold Tauri application");
}

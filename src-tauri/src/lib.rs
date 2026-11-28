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

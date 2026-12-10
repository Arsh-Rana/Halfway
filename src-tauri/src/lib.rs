use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter, Manager, State};

use engine::{
    advise_operation_mode, check_zip_bomb, compress_zip, describe_recovery_state, dry_run_extract,
    enforce_probe_for_mode, extract_fold, extract_tar_gz, extract_zip_with_options,
    finalize_partial_compress, finalize_partial_extract, parse_central_directory,
    parse_fold_footer, preview_archive_nested, resume_compress_zip, resume_extract_zip,
    validate_entry_path_or_dir, ArchiveFormat, CompressSummary, DeletePolicy, DryRunReport,
    EngineError, ExtractOptions, ExtractSummary, FormatCapabilities, OperationMode, PreviewNode,
    ProgressEvent, RecoveryReport, RecoveryState, SafetyPolicy, StorageAdvice,
};
use storage::{
    check_fat32_4gb_limit, is_permission_or_media_lost, probe_space_saver_support, DirOutput,
    FileJournal, FileSourceManager, FileStorage, Journal, JournalEntryMeta, JournalRecord, Output,
    SpaceSaverProbeResult, Storage,
};

#[cfg(target_os = "android")]
mod android_saf;
mod profiles;
mod updater;

use profiles::{
    JobRecord, JobRegistry, ProfileCatalog, ProfileSettings, ProfileStore, RecentItem,
    DEFAULT_PROFILE_ID,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StopKind {
    None,
    Paused(Option<String>),
    Cancelled,
}

pub struct JobControl {
    pub stop_flag: Arc<AtomicBool>,
    pub(crate) stop_kind: Mutex<StopKind>,
    pub is_running: AtomicBool,
    pub job_mutex: Mutex<()>,
}

impl JobControl {
    fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            stop_kind: Mutex::new(StopKind::None),
            is_running: AtomicBool::new(false),
            job_mutex: Mutex::new(()),
        }
    }

    pub(crate) fn reset_for_start(&self) {
        if let Ok(mut kind) = self.stop_kind.lock() {
            *kind = StopKind::None;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        self.is_running.store(true, Ordering::SeqCst);
    }

    pub(crate) fn request_pause(&self, reason: Option<String>) {
        if let Ok(mut kind) = self.stop_kind.lock() {
            if !matches!(*kind, StopKind::Cancelled) {
                *kind = StopKind::Paused(reason);
            }
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        #[cfg(target_os = "android")]
        android_saf::set_wake_lock_active(false);
    }

    pub(crate) fn request_cancel(&self) {
        if let Ok(mut kind) = self.stop_kind.lock() {
            *kind = StopKind::Cancelled;
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        #[cfg(target_os = "android")]
        android_saf::set_wake_lock_active(false);
    }

    #[cfg(target_os = "android")]
    pub(crate) fn is_pause_requested(&self) -> bool {
        self.stop_kind
            .lock()
            .map(|k| matches!(*k, StopKind::Paused(_)))
            .unwrap_or(false)
    }

    pub(crate) fn current_stop_kind(&self) -> StopKind {
        self.stop_kind
            .lock()
            .map(|k| k.clone())
            .unwrap_or(StopKind::None)
    }
}

pub struct CancelState(pub Arc<JobControl>);

static GLOBAL_JOB_CONTROL: OnceLock<Arc<JobControl>> = OnceLock::new();
static GLOBAL_APP_HANDLE: OnceLock<Mutex<Option<AppHandle>>> = OnceLock::new();

pub(crate) fn global_job_control() -> &'static Arc<JobControl> {
    GLOBAL_JOB_CONTROL.get_or_init(|| Arc::new(JobControl::new()))
}

fn app_handle_slot() -> &'static Mutex<Option<AppHandle>> {
    GLOBAL_APP_HANDLE.get_or_init(|| Mutex::new(None))
}

fn current_app_handle() -> Option<AppHandle> {
    app_handle_slot().lock().ok().and_then(|g| g.clone())
}

#[cfg(test)]
static TEST_PROGRESS_EVENTS: OnceLock<Mutex<Vec<ProgressEvent>>> = OnceLock::new();

#[cfg(test)]
fn take_test_progress_events() -> Vec<ProgressEvent> {
    let slot = TEST_PROGRESS_EVENTS.get_or_init(|| Mutex::new(Vec::new()));
    let mut g = slot.lock().unwrap();
    std::mem::take(&mut *g)
}

fn emit_progress_global(ev: &ProgressEvent) {
    #[cfg(test)]
    if let Ok(mut g) = TEST_PROGRESS_EVENTS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
    {
        g.push(ev.clone());
    }
    if let Some(app) = current_app_handle() {
        let _ = app.emit("fold://progress", ev);
    }
    #[cfg(target_os = "android")]
    android_saf::notify_progress(ev.done, ev.total, ev.bytes_freed);
}

#[derive(serde::Serialize, Clone)]
struct JobStateEvent<'a> {
    state: &'a str,
    reason: Option<&'a str>,
}

fn emit_job_state_global(state: &str, reason: Option<&str>) {
    if let Some(app) = current_app_handle() {
        let _ = app.emit("fold://job-state", JobStateEvent { state, reason });
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct IncomingIntent {
    pub uri: String,
    pub display_name: String,
}

static PENDING_INTENT: OnceLock<Mutex<Option<IncomingIntent>>> = OnceLock::new();

fn pending_intent_slot() -> &'static Mutex<Option<IncomingIntent>> {
    PENDING_INTENT.get_or_init(|| Mutex::new(None))
}

#[cfg(target_os = "android")]
pub(crate) fn set_pending_intent(uri: String, display_name: String) {
    let payload = IncomingIntent { uri, display_name };
    if let Ok(mut slot) = pending_intent_slot().lock() {
        *slot = Some(payload.clone());
    }
    if let Some(app) = current_app_handle() {
        let _ = app.emit("fold://incoming-intent", payload);
    }
}

#[cfg(target_os = "android")]
pub(crate) fn inspect_incoming_uri_json(uri: &str) -> String {
    match commands::inspect_archive_with_meta(uri) {
        Ok((overview, spooled_copy, used_direct_fd)) => serde_json::json!({
            "format": overview.format,
            "capabilities": overview.capabilities,
            "entries_count": overview.entries.len(),
            "dry_run": overview.dry_run,
            "used_direct_fd": used_direct_fd,
            "spooled_copy": spooled_copy,
        })
        .to_string(),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct ActiveJobPointer {
    archive_path: String,
    target_dir: String,
    #[serde(default)]
    journal_path: Option<String>,
    direction: String,
    #[serde(default)]
    mode: OperationMode,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    pause_reason: Option<String>,
}

#[cfg(target_os = "android")]
fn fnv1a_64_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn resolve_profiles_root(app: Option<&AppHandle>) -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(files_dir) = android_saf::app_files_dir() {
        return files_dir.join("profiles");
    }

    app.and_then(|a| a.path().app_local_data_dir().ok())
        .map(|d| d.join("profiles"))
        .unwrap_or_else(|| std::env::temp_dir().join("halfway-profiles"))
}

fn resolve_active_job_pointer_path_for(
    app: Option<&AppHandle>,
    profile_id: Option<&str>,
) -> Option<PathBuf> {
    if let Some(pid) = profile_id {
        if let Some(app_ref) = app {
            if let Some(store) = app_ref.try_state::<ProfileStore>() {
                return Some(store.profile_active_job_path(pid));
            }
        }
        return Some(
            resolve_profiles_root(app)
                .join(profiles::sanitize_profile_id(pid))
                .join("active-job.json"),
        );
    }
    resolve_active_job_pointer_path(app)
}

fn resolve_active_job_pointer_path(app: Option<&AppHandle>) -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    if let Some(files_dir) = android_saf::app_files_dir() {
        return Some(files_dir.join("active-job.json"));
    }

    app.and_then(|a| a.path().app_local_data_dir().ok())
        .map(|d| d.join("active-job.json"))
}

fn resolve_journal_path(archive_path: &str) -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(files_dir) = android_saf::app_files_dir() {
        let jdir = files_dir.join("journals");
        let _ = std::fs::create_dir_all(&jdir);
        let raw_name = archive_path.rsplit(['/', '\\']).next().unwrap_or("archive");
        let safe_stem: String = raw_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        return jdir.join(format!(
            "{}-{}.fold-journal",
            safe_stem,
            fnv1a_64_hex(archive_path)
        ));
    }

    let raw = PathBuf::from(archive_path);
    let abs = if raw.is_relative() {
        std::env::current_dir()
            .map(|cwd| cwd.join(&raw))
            .unwrap_or(raw)
    } else {
        raw
    };
    let mut os = abs.into_os_string();
    os.push(".fold-journal");
    PathBuf::from(os)
}

fn save_active_job_pointer_for(
    app: Option<&AppHandle>,
    profile_id: Option<&str>,
    ptr: &ActiveJobPointer,
) {
    if let Some(path) = resolve_active_job_pointer_path_for(app, profile_id) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_vec(ptr) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            } else {
                let _ = std::fs::write(&path, &json);
            }
        }
    }
}

fn load_active_job_pointer_for(
    app: Option<&AppHandle>,
    profile_id: Option<&str>,
) -> Option<ActiveJobPointer> {
    let path = resolve_active_job_pointer_path_for(app, profile_id)?;
    let data = std::fs::read(&path).ok()?;
    serde_json::from_slice(&data).ok()
}

fn clear_active_job_for(app: Option<&AppHandle>, profile_id: Option<&str>) {
    if let Some(path) = resolve_active_job_pointer_path_for(app, profile_id) {
        let _ = std::fs::remove_file(path);
    }
}

fn save_active_job_pointer(app: Option<&AppHandle>, ptr: &ActiveJobPointer) {
    save_active_job_pointer_for(app, None, ptr);
}

fn clear_active_job(app: Option<&AppHandle>) {
    clear_active_job_for(app, None);
}

fn display_archive_name(archive_path: &str) -> String {
    let decoded = archive_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(archive_path);
    if decoded.is_empty() {
        "Archive".to_string()
    } else {
        decoded.to_string()
    }
}

fn is_engine_media_or_perm_error(err: &EngineError) -> bool {
    match err {
        EngineError::Storage(s_err) => is_permission_or_media_lost(s_err),
        EngineError::Io(io_err) => is_permission_or_media_lost(&storage::StorageError::Io(
            std::io::Error::new(io_err.kind(), io_err.to_string()),
        )),
        _ => false,
    }
}

#[cfg(target_os = "android")]
pub(crate) fn pause_job_internal(reason: Option<String>) {
    global_job_control().request_pause(reason);
}

#[cfg(target_os = "android")]
pub(crate) fn cancel_job_internal() {
    global_job_control().request_cancel();
}

#[cfg(target_os = "android")]
pub(crate) fn read_startup_recovery_json() -> String {
    let app = current_app_handle();
    let pid = app
        .as_ref()
        .and_then(|a| a.try_state::<ProfileStore>())
        .and_then(|s| s.get_catalog().ok())
        .map(|c| c.active_profile_id);
    match commands::check_startup_recovery_for(
        app.as_ref(),
        pid.as_deref().or(Some(DEFAULT_PROFILE_ID)),
    ) {
        Ok(Some(info)) => serde_json::to_string(&info)
            .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
        Ok(None) => "null".to_string(),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

#[cfg(target_os = "android")]
pub(crate) fn run_extract_blocking_jni(
    archive_path: String,
    dest_dir: String,
    mode_str: &str,
) -> String {
    let mode = match mode_str {
        "SpaceSaver" => OperationMode::SpaceSaver,
        "MoveOnFinish" => OperationMode::MoveOnFinish,
        _ => OperationMode::Safe,
    };
    let app = current_app_handle();
    match commands::run_extract_common(
        app.as_ref(),
        global_job_control().clone(),
        archive_path,
        dest_dir,
        mode,
        None,
        false,
        None,
        false,
    ) {
        Ok(summary) => serde_json::to_string(&summary)
            .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
        Err(e) => serde_json::json!({ "error": e }).to_string(),
    }
}

#[cfg(target_os = "android")]
pub(crate) fn resume_active_job_blocking() -> String {
    let app = current_app_handle();
    let pid = app
        .as_ref()
        .and_then(|a| a.try_state::<ProfileStore>())
        .and_then(|s| s.get_catalog().ok())
        .map(|c| c.active_profile_id);
    let Some(ptr) =
        load_active_job_pointer_for(app.as_ref(), pid.as_deref().or(Some(DEFAULT_PROFILE_ID)))
            .or_else(|| load_active_job_pointer_for(app.as_ref(), None))
    else {
        #[cfg(target_os = "android")]
        android_saf::notify_finished(false);
        return serde_json::json!({ "error": "No interrupted job to resume" }).to_string();
    };

    if ptr.direction == "compress" {
        match commands::resume_compress_blocking(
            app.as_ref(),
            global_job_control().clone(),
            ptr.target_dir,
            ptr.archive_path,
            ptr.mode,
            ptr.journal_path.map(PathBuf::from),
        ) {
            Ok(summary) => serde_json::to_string(&summary)
                .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
            Err(e) => serde_json::json!({ "error": e }).to_string(),
        }
    } else {
        match commands::resume_extract_blocking(
            app.as_ref(),
            global_job_control().clone(),
            ptr.archive_path,
            ptr.target_dir,
            ptr.mode,
            ptr.journal_path.map(PathBuf::from),
        ) {
            Ok(summary) => serde_json::to_string(&summary)
                .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }).to_string()),
            Err(e) => serde_json::json!({ "error": e }).to_string(),
        }
    }
}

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
            let is_content_uri = raw_path.starts_with("content://");
            let p = PathBuf::from(&raw_path);
            let name = if is_content_uri {
                raw_path
                    .rsplit(['/', ':'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("archive")
                    .replace("%2F", "/")
                    .rsplit('/')
                    .next()
                    .unwrap_or("archive")
                    .to_string()
            } else {
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| raw_path.clone())
            };

            if is_content_uri && raw_path.contains("/tree/") && !raw_path.contains("/document/") {
                compress_files += 1;
                items.push(DroppedItemInfo {
                    path: raw_path,
                    name,
                    kind: "directory".into(),
                    detected_type: "Folder".into(),
                    size: 0,
                    accepted: true,
                    rejection_reason: None,
                });
                continue;
            }

            if !is_content_uri && !p.exists() {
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

            if !is_content_uri && p.is_dir() {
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

            let storage: Box<dyn Storage> = match open_inspect_storage(&raw_path) {
                Ok((s, _)) => s,
                Err(e) => {
                    items.push(DroppedItemInfo {
                        path: raw_path,
                        name,
                        kind: "file".into(),
                        detected_type: "Unreadable".into(),
                        size: 0,
                        accepted: false,
                        rejection_reason: Some(format!("Cannot open file: {}", e)),
                    });
                    continue;
                }
            };

            let size = if is_content_uri {
                storage.len().unwrap_or(0)
            } else {
                std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0)
            };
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

            let fmt = engine::detect_format(storage.as_ref()).unwrap_or(ArchiveFormat::Unknown);
            if fmt != ArchiveFormat::Unknown {
                let caps = fmt.capabilities();
                let mut accepted = caps.can_extract;
                let mut rejection_reason = if caps.can_extract {
                    None
                } else {
                    Some(caps.notes.clone())
                };

                if accepted && fmt == ArchiveFormat::Zip {
                    if let Err(e) = parse_central_directory(storage.as_ref()) {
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
        #[cfg(target_os = "android")]
        if target_path.starts_with("content://") {
            return android_saf::probe_saf_tree_uri(&target_path).map_err(|e| e.to_string());
        }

        let p = PathBuf::from(&target_path);
        if p.as_os_str().is_empty() {
            return Err("Target path cannot be empty.".into());
        }
        let probe_dir = if p.is_dir() {
            p
        } else {
            match p.parent().filter(|d| !d.as_os_str().is_empty()) {
                Some(parent) => parent.to_path_buf(),
                None => std::env::current_dir().map_err(|e| e.to_string())?,
            }
        };
        probe_space_saver_support(&probe_dir).map_err(|e| e.to_string())
    }

    fn open_inspect_storage(archive_path: &str) -> Result<(Box<dyn Storage>, bool), String> {
        #[cfg(target_os = "android")]
        if archive_path.starts_with("content://") {
            return android_saf::open_content_storage(archive_path, false)
                .map_err(|e| e.to_string());
        }

        let s = FileStorage::open_read_only(std::path::Path::new(archive_path))
            .map_err(|e| e.to_string())?;
        Ok((Box::new(s), false))
    }

    pub(crate) fn inspect_archive_with_meta(
        archive_path: &str,
    ) -> Result<(ArchiveOverview, bool, bool), String> {
        let used_direct_fd = archive_path.starts_with("content://");
        let (storage, spooled_copy) = open_inspect_storage(archive_path)?;
        let format = engine::detect_format(storage.as_ref()).map_err(|e| e.to_string())?;
        if format == ArchiveFormat::Unknown {
            return Err(
                "Unsupported or unknown archive format: magic bytes did not match .zip, .fold, or .tar.gz."
                    .into(),
            );
        }

        let capabilities = format.capabilities();
        if capabilities.requires_sandboxed_worker {
            return Err(format!(
                "{:?} requires IsolatedParserService (android:isolatedProcess), which is not bundled in this build.",
                format
            ));
        }
        if !capabilities.can_extract {
            return Err(capabilities.notes.clone());
        }

        let policy = SafetyPolicy::default();
        let nested_preview = preview_archive_nested(storage.as_ref(), 3).unwrap_or_default();
        let archive_len = storage.len().map_err(|e| e.to_string())?;

        let (entries, dry_run) = match format {
            ArchiveFormat::Zip => {
                let ents = parse_central_directory(storage.as_ref()).map_err(|e| e.to_string())?;
                let mut total_uncompressed = 0u64;
                for (idx, e) in ents.iter().enumerate() {
                    validate_entry_path_or_dir(&e.name).map_err(|err| err.to_string())?;
                    total_uncompressed = total_uncompressed.saturating_add(e.uncompressed_size);
                    check_zip_bomb(
                        &policy,
                        idx + 1,
                        total_uncompressed,
                        e.compressed_size,
                        e.uncompressed_size,
                    )
                    .map_err(|err| err.to_string())?;
                }
                let dr = dry_run_extract(storage.as_ref(), &policy).ok();
                (ents, dr)
            }
            ArchiveFormat::Fold => {
                let footer = parse_fold_footer(storage.as_ref()).map_err(|e| e.to_string())?;
                let mut total_uncompressed = 0u64;
                let mut ents = Vec::with_capacity(footer.entries.len());
                for (idx, e) in footer.entries.iter().enumerate() {
                    validate_entry_path_or_dir(&e.name).map_err(|err| err.to_string())?;
                    total_uncompressed = total_uncompressed.saturating_add(e.plain_size);
                    check_zip_bomb(
                        &policy,
                        idx + 1,
                        total_uncompressed,
                        e.payload_len,
                        e.plain_size,
                    )
                    .map_err(|err| err.to_string())?;
                    ents.push(JournalEntryMeta {
                        index: e.index,
                        name: e.name.clone(),
                        header_offset: e.block_offset,
                        data_offset: e.payload_offset,
                        compressed_size: e.payload_len,
                        uncompressed_size: e.plain_size,
                        crc32: e.plain_crc32,
                        sha256: None,
                        compression_method: 93, // Zstd in .fold
                    });
                }
                let dr = DryRunReport {
                    file_count: ents.len(),
                    archive_bytes: archive_len,
                    total_uncompressed,
                    total_compressed: archive_len,
                    unsafe_paths: Vec::new(),
                    space_needed_safe: archive_len.saturating_add(total_uncompressed),
                    space_needed_space_saver: total_uncompressed.max(archive_len),
                    needs_extra_free_bytes: total_uncompressed.saturating_sub(archive_len),
                    peak_bytes_space_saver: archive_len.max(total_uncompressed),
                    peak_bytes_normal: archive_len.saturating_add(total_uncompressed),
                    saves_bytes_vs_normal: archive_len.min(total_uncompressed),
                    preflight_summary: format!(
                        "{} file(s), {} uncompressed inside .fold container.",
                        ents.len(),
                        engine::format_human_bytes(total_uncompressed)
                    ),
                };
                (ents, Some(dr))
            }
            ArchiveFormat::TarGz => {
                let nodes =
                    preview_archive_nested(storage.as_ref(), 1).map_err(|e| e.to_string())?;
                let mut total_uncompressed = 0u64;
                let mut ents = Vec::with_capacity(nodes.len());
                for (idx, node) in nodes.iter().enumerate() {
                    validate_entry_path_or_dir(&node.name).map_err(|err| err.to_string())?;
                    total_uncompressed = total_uncompressed.saturating_add(node.uncompressed_size);
                    check_zip_bomb(
                        &policy,
                        idx + 1,
                        total_uncompressed,
                        archive_len.max(1),
                        node.uncompressed_size,
                    )
                    .map_err(|err| err.to_string())?;
                    ents.push(JournalEntryMeta {
                        index: idx,
                        name: node.name.clone(),
                        header_offset: 0,
                        data_offset: 0,
                        compressed_size: archive_len,
                        uncompressed_size: node.uncompressed_size,
                        crc32: 0,
                        sha256: None,
                        compression_method: 8,
                    });
                }
                let dr = DryRunReport {
                    file_count: ents.len(),
                    archive_bytes: archive_len,
                    total_uncompressed,
                    total_compressed: archive_len,
                    unsafe_paths: Vec::new(),
                    space_needed_safe: archive_len.saturating_add(total_uncompressed),
                    space_needed_space_saver: total_uncompressed.max(archive_len),
                    needs_extra_free_bytes: total_uncompressed.saturating_sub(archive_len),
                    peak_bytes_space_saver: archive_len.max(total_uncompressed),
                    peak_bytes_normal: archive_len.saturating_add(total_uncompressed),
                    saves_bytes_vs_normal: archive_len.min(total_uncompressed),
                    preflight_summary: format!(
                        "{} file(s), {} uncompressed inside tar.gz stream.",
                        ents.len(),
                        engine::format_human_bytes(total_uncompressed)
                    ),
                };
                (ents, Some(dr))
            }
            _ => (Vec::new(), None),
        };

        let p = PathBuf::from(archive_path);
        let space_saver_probe = if !used_direct_fd {
            p.parent()
                .filter(|d| d.is_dir())
                .and_then(|dir| probe_space_saver_support(dir).ok())
        } else {
            None
        };

        Ok((
            ArchiveOverview {
                format,
                capabilities,
                entries,
                nested_preview,
                dry_run,
                space_saver_probe,
            },
            spooled_copy,
            used_direct_fd && !spooled_copy,
        ))
    }

    #[tauri::command]
    pub fn take_pending_intent() -> Option<IncomingIntent> {
        pending_intent_slot().lock().ok().and_then(|mut g| g.take())
    }

    #[derive(Debug, serde::Serialize)]
    pub struct DetectedFormatInfo {
        pub format: ArchiveFormat,
        pub capabilities: FormatCapabilities,
    }

    #[tauri::command]
    pub fn detect_format(archive_path: String) -> Result<DetectedFormatInfo, String> {
        let (storage, _) = open_inspect_storage(&archive_path)?;
        let format = engine::detect_format(storage.as_ref()).map_err(|e| e.to_string())?;
        Ok(DetectedFormatInfo {
            format,
            capabilities: format.capabilities(),
        })
    }

    #[tauri::command]
    pub fn dry_run(archive_path: String) -> Result<DryRunReport, String> {
        inspect_archive_with_meta(&archive_path)?
            .0
            .dry_run
            .ok_or_else(|| {
                "Dry-run preflight is not available for this archive format.".to_string()
            })
    }

    #[tauri::command]
    pub fn inspect_archive(archive_path: String) -> Result<ArchiveOverview, String> {
        inspect_archive_with_meta(&archive_path).map(|(overview, _, _)| overview)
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
        pub pause_reason: Option<String>,
        pub report: RecoveryReport,
    }

    fn build_startup_recovery(
        archive_path: &str,
        target_dir: &str,
        explicit_journal_path: Option<&str>,
        pause_reason: Option<String>,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        let p = PathBuf::from(archive_path);
        let journal_path = explicit_journal_path
            .map(PathBuf::from)
            .unwrap_or_else(|| resolve_journal_path(archive_path));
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
        let mut lowest_truncated_to = u64::MAX;
        if let Ok(records) = journal.read_records() {
            for r in records {
                match r {
                    JournalRecord::ExtractHeader {
                        original_archive_len: orig,
                        ..
                    } => {
                        original_archive_len = orig;
                    }
                    JournalRecord::ExtractDone { truncated_to, .. } => {
                        lowest_truncated_to = lowest_truncated_to.min(truncated_to);
                    }
                    _ => {}
                }
            }
        }

        let bytes_freed = if direction == "extract" {
            let cur_len = if let Ok(meta) = std::fs::metadata(&p) {
                meta.len()
            } else if lowest_truncated_to < u64::MAX {
                lowest_truncated_to
            } else {
                original_archive_len
            };
            original_archive_len.saturating_sub(cur_len)
        } else {
            report.bytes_preserved
        };

        let last_record_epoch_ms = std::fs::metadata(&journal_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);

        let archive_name = display_archive_name(archive_path);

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
            pause_reason,
            report,
        }))
    }

    pub(crate) fn check_startup_recovery_for(
        app: Option<&AppHandle>,
        profile_id: Option<&str>,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        let Some(ptr) = load_active_job_pointer_for(app, profile_id) else {
            return Ok(None);
        };
        let res = build_startup_recovery(
            &ptr.archive_path,
            &ptr.target_dir,
            ptr.journal_path.as_deref(),
            ptr.pause_reason,
        )?;
        if res.is_none() {
            clear_active_job_for(app, profile_id);
        }
        Ok(res)
    }

    #[tauri::command]
    pub fn check_startup_recovery(
        app: AppHandle,
        profile_id: Option<String>,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        check_startup_recovery_for(Some(&app), profile_id.as_deref())
    }

    #[tauri::command]
    pub fn get_recovery_info(
        archive_path: String,
        target_dir: String,
    ) -> Result<Option<StartupRecoveryInfo>, String> {
        build_startup_recovery(&archive_path, &target_dir, None, None)
    }

    #[tauri::command]
    pub fn stop_and_keep_done(
        app: AppHandle,
        archive_path: String,
        profile_id: Option<String>,
    ) -> Result<usize, String> {
        let pid = profile_id.as_deref();
        let ptr = load_active_job_pointer_for(Some(&app), pid);
        let journal_path = ptr
            .as_ref()
            .and_then(|p| p.journal_path.as_ref().map(PathBuf::from))
            .unwrap_or_else(|| resolve_journal_path(&archive_path));

        if !journal_path.exists() {
            clear_active_job_for(Some(&app), pid);
            #[cfg(target_os = "android")]
            android_saf::notify_finished(true);
            return Ok(0);
        }

        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let report = describe_recovery_state(&journal).map_err(|e| e.to_string())?;

        #[cfg(target_os = "android")]
        global_job_control().reset_for_start();
        let mut storage_box = open_extract_storage(&archive_path, true, global_job_control())?;
        let kept = if report.direction == "compress" {
            finalize_partial_compress(storage_box.as_mut(), &mut journal)
                .map_err(|e| e.to_string())?
        } else {
            finalize_partial_extract(storage_box.as_mut(), &mut journal)
                .map_err(|e| e.to_string())?
        };

        clear_active_job_for(Some(&app), pid);
        #[cfg(target_os = "android")]
        android_saf::notify_finished(true);
        Ok(kept)
    }

    #[tauri::command]
    pub fn check_recovery(archive_path: String) -> Result<RecoveryReport, String> {
        let journal_path = resolve_journal_path(&archive_path);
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
    pub fn pause_current_job(cancel_state: State<CancelState>, registry: State<'_, JobRegistry>) {
        cancel_state.0.request_pause(Some("Paused by you".into()));
        registry.pause_all("Paused by you");
    }

    #[tauri::command]
    pub fn cancel_current_job(cancel_state: State<CancelState>, registry: State<'_, JobRegistry>) {
        cancel_state.0.request_cancel();
        registry.cancel_all();
    }

    fn open_extract_storage(
        archive_path: &str,
        writable: bool,
        job_ctrl: &Arc<JobControl>,
    ) -> Result<Box<dyn Storage>, String> {
        #[cfg(target_os = "android")]
        {
            if archive_path.starts_with("content://") {
                let (s, _) = android_saf::open_content_storage(archive_path, writable)
                    .map_err(|e| e.to_string())?;
                return Ok(s);
            }
            let s = if writable {
                FileStorage::open(std::path::Path::new(archive_path))
            } else {
                FileStorage::open_read_only(std::path::Path::new(archive_path))
            }
            .map_err(|e| e.to_string())?;
            return Ok(Box::new(android_saf::GuardedStorage::new(
                s,
                job_ctrl.clone(),
            )));
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = job_ctrl;
            let s = if writable {
                FileStorage::open(std::path::Path::new(archive_path))
            } else {
                FileStorage::open_read_only(std::path::Path::new(archive_path))
            }
            .map_err(|e| e.to_string())?;
            Ok(Box::new(s))
        }
    }

    fn open_extract_output(
        dest_dir: &str,
        archive_path: &str,
        job_ctrl: &Arc<JobControl>,
    ) -> Result<Box<dyn Output>, String> {
        #[cfg(target_os = "android")]
        {
            if dest_dir.starts_with("content://") {
                let o =
                    android_saf::open_saf_output_from_uri(dest_dir).map_err(|e| e.to_string())?;
                return Ok(Box::new(android_saf::GuardedOutput::new(
                    o,
                    job_ctrl.clone(),
                )));
            }
            let _ = archive_path;
            let o = DirOutput::new(PathBuf::from(dest_dir));
            return Ok(Box::new(android_saf::GuardedOutput::new(
                o,
                job_ctrl.clone(),
            )));
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = job_ctrl;
            let o = DirOutput::with_motw_source(
                PathBuf::from(dest_dir),
                std::path::Path::new(archive_path),
            );
            Ok(Box::new(o))
        }
    }

    fn determine_effective_extract_mode(
        mode: OperationMode,
        archive_path: &str,
        dest_dir: &str,
    ) -> Result<OperationMode, String> {
        if mode != OperationMode::SpaceSaver {
            return Ok(mode);
        }
        #[cfg(target_os = "android")]
        if dest_dir.starts_with("content://") {
            let probe = android_saf::probe_saf_tree_uri(dest_dir).map_err(|e| e.to_string())?;
            return Ok(enforce_probe_for_mode(mode, &probe).0);
        }

        let p = PathBuf::from(archive_path);
        let probe_dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
            .map(|d| d.to_path_buf())
            .or_else(|| {
                let d = PathBuf::from(dest_dir);
                (!d.as_os_str().is_empty()).then_some(d)
            })
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let probe = probe_space_saver_support(&probe_dir).map_err(|e| e.to_string())?;
        Ok(enforce_probe_for_mode(mode, &probe).0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_extract_common(
        app: Option<&AppHandle>,
        job_ctrl: Arc<JobControl>,
        archive_path: String,
        dest_dir: String,
        requested_mode: OperationMode,
        selected_indices: Option<Vec<usize>>,
        enable_dedup: bool,
        explicit_journal: Option<PathBuf>,
        is_resume: bool,
    ) -> Result<ExtractSummary, String> {
        if archive_path.trim().is_empty() {
            return Err("Archive path cannot be empty.".into());
        }
        if dest_dir.trim().is_empty() {
            return Err("Destination directory cannot be empty.".into());
        }

        let _guard = job_ctrl
            .job_mutex
            .lock()
            .map_err(|_| "Job lock poisoned".to_string())?;
        job_ctrl.reset_for_start();

        #[cfg(target_os = "android")]
        let _wake_guard = android_saf::WriteWakeScopeGuard::new();

        #[cfg(target_os = "android")]
        android_saf::notify_job_started(&display_archive_name(&archive_path));

        emit_job_state_global("running", None);

        let effective_mode =
            determine_effective_extract_mode(requested_mode, &archive_path, &dest_dir)?;
        let journal_path = explicit_journal.unwrap_or_else(|| resolve_journal_path(&archive_path));

        let mut ptr = ActiveJobPointer {
            archive_path: archive_path.clone(),
            target_dir: dest_dir.clone(),
            journal_path: Some(journal_path.to_string_lossy().to_string()),
            direction: "extract".into(),
            mode: effective_mode,
            paused: false,
            pause_reason: None,
        };
        save_active_job_pointer(app, &ptr);

        let writable_source = effective_mode != OperationMode::Safe;
        let mut storage = match open_extract_storage(&archive_path, writable_source, &job_ctrl) {
            Ok(s) => s,
            Err(err) => {
                ptr.paused = true;
                ptr.pause_reason = Some(err.clone());
                save_active_job_pointer(app, &ptr);
                job_ctrl.is_running.store(false, Ordering::SeqCst);
                #[cfg(target_os = "android")]
                android_saf::notify_paused(&err, 0, 0, 0);
                emit_job_state_global("paused", Some(&err));
                return Err(err);
            }
        };

        let mut output = match open_extract_output(&dest_dir, &archive_path, &job_ctrl) {
            Ok(o) => o,
            Err(err) => {
                ptr.paused = true;
                ptr.pause_reason = Some(err.clone());
                save_active_job_pointer(app, &ptr);
                job_ctrl.is_running.store(false, Ordering::SeqCst);
                #[cfg(target_os = "android")]
                android_saf::notify_paused(&err, 0, 0, 0);
                emit_job_state_global("paused", Some(&err));
                return Err(err);
            }
        };

        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let sel_set: Option<HashSet<usize>> = selected_indices.map(|v| v.into_iter().collect());

        let last_metrics = Arc::new(Mutex::new((0usize, 0usize, 0u64)));
        let metrics_ref = last_metrics.clone();
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_millis(50);
        let mut emit_progress = |ev: ProgressEvent| {
            if let Ok(mut m) = metrics_ref.lock() {
                *m = (ev.done, ev.total, ev.bytes_freed);
            }
            let force = ev.done == 0 || ev.done >= ev.total || ev.failure_reason.is_some();
            if force || last_emit.elapsed() >= std::time::Duration::from_millis(40) {
                last_emit = std::time::Instant::now();
                emit_progress_global(&ev);
            }
        };

        let detected_fmt = engine::detect_format(storage.as_ref()).map_err(|e| e.to_string())?;
        let run_res = if is_resume {
            resume_extract_zip(
                storage.as_mut(),
                output.as_mut(),
                &mut journal,
                effective_mode,
                &SafetyPolicy::default(),
                enable_dedup,
                Some(&job_ctrl.stop_flag),
                Some(&mut emit_progress),
            )
        } else {
            match detected_fmt {
                ArchiveFormat::Zip => {
                    let mut opts = ExtractOptions::fast(effective_mode);
                    opts.enable_dedup = enable_dedup;
                    extract_zip_with_options(
                        storage.as_mut(),
                        output.as_mut(),
                        &mut journal,
                        &opts,
                        sel_set.as_ref(),
                        Some(&job_ctrl.stop_flag),
                        Some(&mut emit_progress),
                    )
                }
                ArchiveFormat::Fold => extract_fold(
                    storage.as_mut(),
                    output.as_mut(),
                    &mut journal,
                    effective_mode,
                    &SafetyPolicy::default(),
                    None,
                    Some(&job_ctrl.stop_flag),
                    Some(&mut emit_progress),
                ),
                ArchiveFormat::TarGz => extract_tar_gz(
                    storage.as_mut(),
                    output.as_mut(),
                    effective_mode,
                    &SafetyPolicy::default(),
                )
                .map(|(summary, _)| summary),
                other => Err(EngineError::InvalidArchive(format!(
                    "Unsupported or unknown archive format ({:?}): magic bytes must match .zip, .fold, or .tar.gz.",
                    other
                ))),
            }
        };

        job_ctrl.is_running.store(false, Ordering::SeqCst);
        let (done, total, bytes_freed) = last_metrics.lock().map(|m| *m).unwrap_or((0, 0, 0));

        match run_res {
            Ok(summary) => {
                if !summary.cancelled {
                    if effective_mode != OperationMode::Safe {
                        emit_progress_global(&ProgressEvent {
                            done: summary.total_entries,
                            total: summary.total_entries,
                            bytes_freed: summary.bytes_freed,
                            bytes_left: 0,
                            bytes_processed: summary.bytes_extracted,
                            peak_extra_bytes: 0,
                            current_file: String::new(),
                            entry_index: None,
                            file_status: None,
                            failure_reason: None,
                            journal_seq: None,
                        });
                    }
                    clear_active_job(app);
                    #[cfg(target_os = "android")]
                    android_saf::notify_finished(false);
                    emit_job_state_global("finished", None);
                } else {
                    match job_ctrl.current_stop_kind() {
                        StopKind::Paused(reason_opt) => {
                            let reason = reason_opt.unwrap_or_else(|| "Paused".into());
                            ptr.paused = true;
                            ptr.pause_reason = Some(reason.clone());
                            save_active_job_pointer(app, &ptr);
                            #[cfg(target_os = "android")]
                            android_saf::notify_paused(&reason, done, total, bytes_freed);
                            emit_job_state_global("paused", Some(&reason));
                        }
                        StopKind::Cancelled | StopKind::None => {
                            clear_active_job(app);
                            #[cfg(target_os = "android")]
                            android_saf::notify_finished(true);
                            emit_job_state_global("cancelled", None);
                        }
                    }
                }
                Ok(summary)
            }
            Err(err) => {
                let is_media_pause = matches!(job_ctrl.current_stop_kind(), StopKind::Paused(_))
                    || is_engine_media_or_perm_error(&err);
                if is_media_pause {
                    let reason = match job_ctrl.current_stop_kind() {
                        StopKind::Paused(Some(r)) => r,
                        _ => format!("Paused safely: {}", err),
                    };
                    ptr.paused = true;
                    ptr.pause_reason = Some(reason.clone());
                    save_active_job_pointer(app, &ptr);
                    #[cfg(target_os = "android")]
                    android_saf::notify_paused(&reason, done, total, bytes_freed);
                    emit_job_state_global("paused", Some(&reason));
                    Ok(ExtractSummary {
                        extracted_count: done,
                        total_entries: total,
                        bytes_extracted: 0,
                        bytes_freed,
                        cancelled: true,
                        duplicates_linked: 0,
                    })
                } else {
                    #[cfg(target_os = "android")]
                    android_saf::notify_finished(true);
                    emit_job_state_global("cancelled", Some(&err.to_string()));
                    Err(err.to_string())
                }
            }
        }
    }

    pub(crate) fn resume_extract_blocking(
        app: Option<&AppHandle>,
        job_ctrl: Arc<JobControl>,
        archive_path: String,
        dest_dir: String,
        mode: OperationMode,
        explicit_journal: Option<PathBuf>,
    ) -> Result<ExtractSummary, String> {
        run_extract_common(
            app,
            job_ctrl,
            archive_path,
            dest_dir,
            mode,
            None,
            false,
            explicit_journal,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_compress_common(
        app: Option<&AppHandle>,
        job_ctrl: Arc<JobControl>,
        source_dir: String,
        archive_path: String,
        requested_mode: OperationMode,
        use_recycle_bin: bool,
        compression_level: u32,
        explicit_journal: Option<PathBuf>,
        is_resume: bool,
    ) -> Result<CompressSummary, String> {
        if source_dir.trim().is_empty() {
            return Err("Source path cannot be empty.".into());
        }
        if archive_path.trim().is_empty() {
            return Err("Output archive path cannot be empty.".into());
        }
        let source_path = std::path::Path::new(&source_dir);
        if !source_path.exists() {
            return Err(format!("Source path does not exist: {}", source_dir));
        }

        let _guard = job_ctrl
            .job_mutex
            .lock()
            .map_err(|_| "Job lock poisoned".to_string())?;
        job_ctrl.reset_for_start();

        #[cfg(target_os = "android")]
        let _wake_guard = android_saf::WriteWakeScopeGuard::new();

        #[cfg(target_os = "android")]
        android_saf::notify_job_started(&display_archive_name(&archive_path));

        emit_job_state_global("running", None);

        let effective_mode = if requested_mode == OperationMode::SpaceSaver {
            let probe_dir = if source_path.is_dir() {
                source_path.to_path_buf()
            } else {
                source_path
                    .parent()
                    .filter(|d| !d.as_os_str().is_empty())
                    .map(|d| d.to_path_buf())
                    .unwrap_or_else(|| {
                        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
                    })
            };
            let probe = probe_space_saver_support(&probe_dir).map_err(|e| e.to_string())?;
            enforce_probe_for_mode(requested_mode, &probe).0
        } else {
            requested_mode
        };

        let p = PathBuf::from(&archive_path);
        let journal_path = explicit_journal.unwrap_or_else(|| resolve_journal_path(&archive_path));

        let mut ptr = ActiveJobPointer {
            archive_path: archive_path.clone(),
            target_dir: source_dir.clone(),
            journal_path: Some(journal_path.to_string_lossy().to_string()),
            direction: "compress".into(),
            mode: effective_mode,
            paused: false,
            pause_reason: None,
        };
        save_active_job_pointer(app, &ptr);

        let mut storage = if is_resume {
            FileStorage::open(&p).map_err(|e| e.to_string())?
        } else {
            FileStorage::create(&p).map_err(|e| e.to_string())?
        };
        let mut sources = FileSourceManager::new(PathBuf::from(&source_dir));
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;
        let del = if use_recycle_bin {
            DeletePolicy::RecycleBin
        } else {
            DeletePolicy::PermanentDelete
        };

        let last_metrics = Arc::new(Mutex::new((0usize, 0usize, 0u64)));
        let metrics_ref = last_metrics.clone();
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_millis(50);
        let mut emit_progress = |ev: ProgressEvent| {
            if let Ok(mut m) = metrics_ref.lock() {
                *m = (ev.done, ev.total, ev.bytes_freed);
            }
            let force = ev.done == 0 || ev.done >= ev.total || ev.failure_reason.is_some();
            if force || last_emit.elapsed() >= std::time::Duration::from_millis(40) {
                last_emit = std::time::Instant::now();
                emit_progress_global(&ev);
            }
        };

        let run_res = if is_resume {
            resume_compress_zip(
                &mut storage,
                &mut sources,
                &mut journal,
                effective_mode,
                del,
                compression_level,
                Some(&job_ctrl.stop_flag),
                Some(&mut emit_progress),
            )
        } else {
            compress_zip(
                &mut storage,
                &mut sources,
                &mut journal,
                effective_mode,
                del,
                compression_level,
                Some(&job_ctrl.stop_flag),
                Some(&mut emit_progress),
            )
        };

        job_ctrl.is_running.store(false, Ordering::SeqCst);
        let (done, total, bytes_freed) = last_metrics.lock().map(|m| *m).unwrap_or((0, 0, 0));

        match run_res {
            Ok(summary) => {
                if !summary.cancelled {
                    clear_active_job(app);
                    #[cfg(target_os = "android")]
                    android_saf::notify_finished(false);
                    emit_job_state_global("finished", None);
                } else if let StopKind::Paused(reason_opt) = job_ctrl.current_stop_kind() {
                    let reason = reason_opt.unwrap_or_else(|| "Paused".into());
                    ptr.paused = true;
                    ptr.pause_reason = Some(reason.clone());
                    save_active_job_pointer(app, &ptr);
                    #[cfg(target_os = "android")]
                    android_saf::notify_paused(&reason, done, total, bytes_freed);
                    emit_job_state_global("paused", Some(&reason));
                } else {
                    clear_active_job(app);
                    #[cfg(target_os = "android")]
                    android_saf::notify_finished(true);
                    emit_job_state_global("cancelled", None);
                }
                Ok(summary)
            }
            Err(err) => {
                let is_media_pause = matches!(job_ctrl.current_stop_kind(), StopKind::Paused(_))
                    || is_engine_media_or_perm_error(&err);
                if is_media_pause {
                    let reason = match job_ctrl.current_stop_kind() {
                        StopKind::Paused(Some(r)) => r,
                        _ => format!("Paused safely: {}", err),
                    };
                    ptr.paused = true;
                    ptr.pause_reason = Some(reason.clone());
                    save_active_job_pointer(app, &ptr);
                    #[cfg(target_os = "android")]
                    android_saf::notify_paused(&reason, done, total, bytes_freed);
                    emit_job_state_global("paused", Some(&reason));
                    Ok(CompressSummary {
                        packed_count: done,
                        total_sources: total,
                        archive_bytes: 0,
                        bytes_freed,
                        cancelled: true,
                    })
                } else {
                    #[cfg(target_os = "android")]
                    android_saf::notify_finished(true);
                    emit_job_state_global("cancelled", Some(&err.to_string()));
                    Err(err.to_string())
                }
            }
        }
    }

    pub(crate) fn resume_compress_blocking(
        app: Option<&AppHandle>,
        job_ctrl: Arc<JobControl>,
        source_dir: String,
        archive_path: String,
        mode: OperationMode,
        explicit_journal: Option<PathBuf>,
    ) -> Result<CompressSummary, String> {
        run_compress_common(
            app,
            job_ctrl,
            source_dir,
            archive_path,
            mode,
            false,
            6,
            explicit_journal,
            true,
        )
    }

    #[tauri::command]
    #[allow(clippy::too_many_arguments)]
    pub async fn run_extract(
        app: AppHandle,
        registry: State<'_, JobRegistry>,
        profiles: State<'_, ProfileStore>,
        archive_path: String,
        dest_dir: String,
        mode: OperationMode,
        selected_indices: Option<Vec<usize>>,
        enable_dedup: bool,
        profile_id: Option<String>,
    ) -> Result<ExtractSummary, String> {
        let pid =
            profiles.ensure_profile_exists(profile_id.as_deref().unwrap_or(DEFAULT_PROFILE_ID))?;
        let (job_id, ctrl) = registry.acquire_job(&pid, "extract", &archive_path, &dest_dir)?;
        let journal_path = profiles
            .profile_journals_dir(&pid)
            .join(format!("{}.fold-journal", job_id));
        let ptr = ActiveJobPointer {
            archive_path: archive_path.clone(),
            target_dir: dest_dir.clone(),
            journal_path: Some(journal_path.to_string_lossy().to_string()),
            direction: "extract".into(),
            mode,
            paused: false,
            pause_reason: None,
        };
        save_active_job_pointer_for(Some(&app), Some(&pid), &ptr);

        let app_for_join = app.clone();
        let res = tauri::async_runtime::spawn_blocking(move || {
            run_extract_common(
                Some(&app),
                ctrl,
                archive_path,
                dest_dir,
                mode,
                selected_indices,
                enable_dedup,
                Some(journal_path),
                false,
            )
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        match &res {
            Ok(s) if !s.cancelled => {
                clear_active_job_for(Some(&app_for_join), Some(&pid));
                registry.finish_job(&job_id, "done", None);
            }
            Ok(_) => {
                registry.finish_job(&job_id, "paused", None);
            }
            Err(e) => {
                registry.finish_job(&job_id, "failed", Some(e.clone()));
            }
        }
        res
    }

    #[tauri::command]
    #[allow(clippy::too_many_arguments)]
    pub async fn run_compress(
        app: AppHandle,
        registry: State<'_, JobRegistry>,
        profiles: State<'_, ProfileStore>,
        source_dir: String,
        archive_path: String,
        mode: OperationMode,
        use_recycle_bin: bool,
        compression_level: u32,
        profile_id: Option<String>,
    ) -> Result<CompressSummary, String> {
        let pid =
            profiles.ensure_profile_exists(profile_id.as_deref().unwrap_or(DEFAULT_PROFILE_ID))?;
        let (job_id, ctrl) = registry.acquire_job(&pid, "compress", &source_dir, &archive_path)?;
        let journal_path = profiles
            .profile_journals_dir(&pid)
            .join(format!("{}.fold-journal", job_id));
        let ptr = ActiveJobPointer {
            archive_path: archive_path.clone(),
            target_dir: source_dir.clone(),
            journal_path: Some(journal_path.to_string_lossy().to_string()),
            direction: "compress".into(),
            mode,
            paused: false,
            pause_reason: None,
        };
        save_active_job_pointer_for(Some(&app), Some(&pid), &ptr);

        let app_for_join = app.clone();
        let res = tauri::async_runtime::spawn_blocking(move || {
            run_compress_common(
                Some(&app),
                ctrl,
                source_dir,
                archive_path,
                mode,
                use_recycle_bin,
                compression_level,
                Some(journal_path),
                false,
            )
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        match &res {
            Ok(s) if !s.cancelled => {
                clear_active_job_for(Some(&app_for_join), Some(&pid));
                registry.finish_job(&job_id, "done", None);
            }
            Ok(_) => {
                registry.finish_job(&job_id, "paused", None);
            }
            Err(e) => {
                registry.finish_job(&job_id, "failed", Some(e.clone()));
            }
        }
        res
    }

    #[tauri::command]
    pub async fn run_resume_extract(
        app: AppHandle,
        registry: State<'_, JobRegistry>,
        profiles: State<'_, ProfileStore>,
        archive_path: String,
        dest_dir: String,
        profile_id: Option<String>,
    ) -> Result<ExtractSummary, String> {
        let pid =
            profiles.ensure_profile_exists(profile_id.as_deref().unwrap_or(DEFAULT_PROFILE_ID))?;
        let (job_id, ctrl) = registry.acquire_job(&pid, "extract", &archive_path, &dest_dir)?;
        let ptr = load_active_job_pointer_for(Some(&app), Some(&pid));
        let mode = ptr
            .as_ref()
            .map(|p| p.mode)
            .unwrap_or(OperationMode::SpaceSaver);
        let explicit_journal = ptr.and_then(|p| p.journal_path).map(PathBuf::from);
        let app_for_join = app.clone();
        let res = tauri::async_runtime::spawn_blocking(move || {
            resume_extract_blocking(
                Some(&app),
                ctrl,
                archive_path,
                dest_dir,
                mode,
                explicit_journal,
            )
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        match &res {
            Ok(s) if !s.cancelled => {
                clear_active_job_for(Some(&app_for_join), Some(&pid));
                registry.finish_job(&job_id, "done", None);
            }
            Ok(_) => registry.finish_job(&job_id, "paused", None),
            Err(e) => registry.finish_job(&job_id, "failed", Some(e.clone())),
        }
        res
    }

    #[tauri::command]
    pub async fn run_resume_compress(
        app: AppHandle,
        registry: State<'_, JobRegistry>,
        profiles: State<'_, ProfileStore>,
        source_dir: String,
        archive_path: String,
        profile_id: Option<String>,
    ) -> Result<CompressSummary, String> {
        let pid =
            profiles.ensure_profile_exists(profile_id.as_deref().unwrap_or(DEFAULT_PROFILE_ID))?;
        let (job_id, ctrl) = registry.acquire_job(&pid, "compress", &source_dir, &archive_path)?;
        let ptr = load_active_job_pointer_for(Some(&app), Some(&pid));
        let mode = ptr
            .as_ref()
            .map(|p| p.mode)
            .unwrap_or(OperationMode::SpaceSaver);
        let explicit_journal = ptr.and_then(|p| p.journal_path).map(PathBuf::from);
        let app_for_join = app.clone();
        let res = tauri::async_runtime::spawn_blocking(move || {
            resume_compress_blocking(
                Some(&app),
                ctrl,
                source_dir,
                archive_path,
                mode,
                explicit_journal,
            )
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);

        match &res {
            Ok(s) if !s.cancelled => {
                clear_active_job_for(Some(&app_for_join), Some(&pid));
                registry.finish_job(&job_id, "done", None);
            }
            Ok(_) => registry.finish_job(&job_id, "paused", None),
            Err(e) => registry.finish_job(&job_id, "failed", Some(e.clone())),
        }
        res
    }

    #[tauri::command]
    pub async fn pick_extract_folder() -> Result<Option<String>, String> {
        #[cfg(target_os = "android")]
        {
            return tauri::async_runtime::spawn_blocking(android_saf::pick_tree_uri)
                .await
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(None)
        }
    }

    #[tauri::command]
    pub async fn pick_extract_file() -> Result<Option<String>, String> {
        #[cfg(target_os = "android")]
        {
            return tauri::async_runtime::spawn_blocking(android_saf::pick_document_uri)
                .await
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(None)
        }
    }

    #[tauri::command]
    pub fn open_output_folder(path: String) -> Result<(), String> {
        let trimmed = path.trim();
        if trimmed.is_empty() || trimmed.starts_with("content://") {
            return Ok(());
        }
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer")
                .arg(trimmed)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(trimmed)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
        {
            std::process::Command::new("xdg-open")
                .arg(trimmed)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[tauri::command]
    pub fn check_output_fs_limit(target_path: String, estimated_bytes: u64) -> Option<String> {
        let p = PathBuf::from(&target_path);
        let dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(&p);
        check_fat32_4gb_limit(dir, estimated_bytes)
    }

    #[derive(serde::Serialize)]
    pub struct PagedEntries {
        pub total: u64,
        pub offset: u64,
        pub items: Vec<JournalEntryMeta>,
    }

    #[tauri::command]
    pub fn list_archive_entries(
        archive_path: String,
        offset: u64,
        limit: u64,
    ) -> Result<PagedEntries, String> {
        let overview = inspect_archive(archive_path)?;
        let total = overview.entries.len() as u64;
        let start = (offset as usize).min(overview.entries.len());
        let end = start
            .saturating_add(limit as usize)
            .min(overview.entries.len());
        Ok(PagedEntries {
            total,
            offset,
            items: overview.entries[start..end].to_vec(),
        })
    }

    #[tauri::command]
    pub fn get_profiles_catalog(
        profiles: State<'_, ProfileStore>,
    ) -> Result<ProfileCatalog, String> {
        profiles.get_catalog()
    }

    #[tauri::command]
    pub fn set_active_profile(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
    ) -> Result<ProfileCatalog, String> {
        profiles.set_active_profile(&profile_id)
    }

    #[tauri::command]
    pub fn create_profile(
        profiles: State<'_, ProfileStore>,
        name: String,
        color: String,
    ) -> Result<ProfileCatalog, String> {
        profiles.create_profile(&name, &color)
    }

    #[tauri::command]
    pub fn rename_profile(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
        new_name: String,
    ) -> Result<ProfileCatalog, String> {
        profiles.rename_profile(&profile_id, &new_name)
    }

    #[tauri::command]
    pub fn delete_profile(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
    ) -> Result<ProfileCatalog, String> {
        profiles.delete_profile(&profile_id)
    }

    #[tauri::command]
    pub fn update_profile_settings(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
        settings: ProfileSettings,
    ) -> Result<ProfileCatalog, String> {
        profiles.update_settings(&profile_id, settings)
    }

    #[tauri::command]
    pub fn record_profile_recent(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
        item: RecentItem,
    ) -> Result<ProfileCatalog, String> {
        profiles.record_recent(&profile_id, item)
    }

    #[tauri::command]
    pub fn list_profile_jobs(
        registry: State<'_, JobRegistry>,
        profile_id: String,
    ) -> Vec<JobRecord> {
        registry.list_for_profile(&profile_id)
    }

    #[tauri::command]
    pub fn pause_profile_job(
        registry: State<'_, JobRegistry>,
        profile_id: String,
        job_id: String,
    ) -> Result<(), String> {
        let ctrl = registry.authorize_job(&profile_id, &job_id)?;
        ctrl.request_pause(Some("Paused by you".to_string()));
        Ok(())
    }

    #[tauri::command]
    pub fn cancel_profile_job(
        registry: State<'_, JobRegistry>,
        profile_id: String,
        job_id: String,
    ) -> Result<(), String> {
        let ctrl = registry.authorize_job(&profile_id, &job_id)?;
        ctrl.request_cancel();
        Ok(())
    }

    #[tauri::command]
    pub fn cleanup_profile_temp(
        profiles: State<'_, ProfileStore>,
        profile_id: String,
    ) -> Result<u64, String> {
        profiles.cleanup_profile_temp(&profile_id)
    }

    #[tauri::command]
    pub async fn check_for_update() -> Result<crate::updater::UpdateCheckResult, String> {
        tauri::async_runtime::spawn_blocking(crate::updater::check_for_update_blocking)
            .await
            .map_err(|e| e.to_string())?
    }

    #[tauri::command]
    pub async fn install_update(asset_url: String, asset_name: String) -> Result<String, String> {
        tauri::async_runtime::spawn_blocking(move || {
            crate::updater::install_update_blocking(asset_url, asset_name)
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let ctrl = global_job_control().clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if let Ok(mut slot) = app_handle_slot().lock() {
                *slot = Some(app.handle().clone());
            }
            let root = resolve_profiles_root(Some(app.handle()));
            let store = ProfileStore::new(root);
            let _ = store.get_catalog();
            app.manage(store);
            Ok(())
        })
        .manage(CancelState(ctrl))
        .manage(JobRegistry::new())
        .invoke_handler(tauri::generate_handler![
            commands::detect_format,
            commands::dry_run,
            commands::inspect_archive,
            commands::inspect_dropped_paths,
            commands::take_pending_intent,
            commands::probe_space_saver,
            commands::check_recovery,
            commands::check_startup_recovery,
            commands::get_recovery_info,
            commands::stop_and_keep_done,
            commands::advise_mode,
            commands::pause_current_job,
            commands::cancel_current_job,
            commands::run_extract,
            commands::run_compress,
            commands::run_resume_extract,
            commands::run_resume_compress,
            commands::check_for_update,
            commands::install_update,
            commands::pick_extract_folder,
            commands::pick_extract_file,
            commands::open_output_folder,
            commands::check_output_fs_limit,
            commands::list_archive_entries,
            commands::get_profiles_catalog,
            commands::set_active_profile,
            commands::create_profile,
            commands::rename_profile,
            commands::delete_profile,
            commands::update_profile_settings,
            commands::record_profile_recent,
            commands::list_profile_jobs,
            commands::pause_profile_job,
            commands::cancel_profile_job,
            commands::cleanup_profile_temp,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Fold Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    static PROGRESS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn e2e_command_layer_compress_detect_dry_run_probe_and_extract() {
        let _guard = PROGRESS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("fold-cmd-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        let out_dir = root.join("out");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&out_dir).unwrap();

        let a_bytes = b"Alpha deterministic payload repeated ".repeat(120);
        let b_bytes = b"Beta deterministic payload repeated ".repeat(80);
        std::fs::write(src_dir.join("alpha.txt"), &a_bytes).unwrap();
        std::fs::write(src_dir.join("beta.bin"), &b_bytes).unwrap();

        let archive_path = root.join("bundle.zip");
        let ctrl = Arc::new(JobControl::new());

        let _ = take_test_progress_events();
        let comp_summary = commands::run_compress_common(
            None,
            ctrl.clone(),
            src_dir.to_string_lossy().into_owned(),
            archive_path.to_string_lossy().into_owned(),
            OperationMode::Safe,
            false,
            6,
            None,
            false,
        )
        .expect("compress command succeeds");
        assert!(!comp_summary.cancelled);
        assert_eq!(comp_summary.packed_count, 2);

        let comp_events = take_test_progress_events();
        assert!(!comp_events.is_empty(), "compress emitted progress events");
        let last_comp = comp_events.last().unwrap();
        assert_eq!(last_comp.done, 2);
        assert_eq!(last_comp.total, 2);
        assert_eq!(last_comp.bytes_freed, 0);
        assert_eq!(last_comp.bytes_left, (a_bytes.len() + b_bytes.len()) as u64);

        let detected =
            commands::detect_format(archive_path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(detected.format, ArchiveFormat::Zip);
        assert!(detected.capabilities.can_extract);

        let report = commands::dry_run(archive_path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(report.file_count, 2);
        assert_eq!(
            report.total_uncompressed,
            (a_bytes.len() + b_bytes.len()) as u64
        );

        let probe = commands::probe_space_saver(out_dir.to_string_lossy().into_owned()).unwrap();
        let unsupported_probe = SpaceSaverProbeResult {
            supported: false,
            free_before: 8192,
            free_after_write: 4096,
            free_after_truncate: 4096,
            bytes_reclaimed: 0,
            reason: "Provider does not reclaim space on truncate".into(),
        };
        let (downgraded, reason) =
            enforce_probe_for_mode(OperationMode::SpaceSaver, &unsupported_probe);
        assert_eq!(downgraded, OperationMode::Safe);
        assert!(reason.unwrap().contains("reclaim space"));

        let ext_summary = commands::run_extract_common(
            None,
            ctrl.clone(),
            archive_path.to_string_lossy().into_owned(),
            out_dir.to_string_lossy().into_owned(),
            if probe.supported {
                OperationMode::SpaceSaver
            } else {
                OperationMode::Safe
            },
            None,
            false,
            None,
            false,
        )
        .expect("extract command succeeds");
        assert!(!ext_summary.cancelled);
        assert_eq!(ext_summary.extracted_count, 2);

        let ext_events = take_test_progress_events();
        assert!(!ext_events.is_empty(), "extract emitted progress events");
        let last_ext = ext_events.last().unwrap();
        assert_eq!(last_ext.done, 2);
        assert_eq!(last_ext.total, 2);
        if probe.supported {
            assert_eq!(last_ext.bytes_left, 0);
            assert_eq!(ext_summary.bytes_freed, last_ext.bytes_freed);
        }

        assert_eq!(std::fs::read(out_dir.join("alpha.txt")).unwrap(), a_bytes);
        assert_eq!(std::fs::read(out_dir.join("beta.bin")).unwrap(), b_bytes);

        let rec = commands::check_recovery(archive_path.to_string_lossy().into_owned()).unwrap();
        assert!(matches!(
            rec.state,
            RecoveryState::Fresh | RecoveryState::Finished
        ));

        ctrl.request_cancel();
        assert_eq!(ctrl.current_stop_kind(), StopKind::Cancelled);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_and_relative_paths_are_handled_safely() {
        let ctrl = Arc::new(JobControl::new());

        let ext_empty_arch = commands::run_extract_common(
            None,
            ctrl.clone(),
            "".into(),
            "out".into(),
            OperationMode::Safe,
            None,
            false,
            None,
            false,
        )
        .unwrap_err();
        assert!(ext_empty_arch.contains("Archive path"));

        let ext_empty_dest = commands::run_extract_common(
            None,
            ctrl.clone(),
            "archive.zip".into(),
            "   ".into(),
            OperationMode::Safe,
            None,
            false,
            None,
            false,
        )
        .unwrap_err();
        assert!(ext_empty_dest.contains("Destination directory"));

        let comp_empty_src = commands::run_compress_common(
            None,
            ctrl.clone(),
            "".into(),
            "out.zip".into(),
            OperationMode::Safe,
            false,
            6,
            None,
            false,
        )
        .unwrap_err();
        assert!(comp_empty_src.contains("Source path"));

        let comp_empty_arch = commands::run_compress_common(
            None,
            ctrl.clone(),
            ".".into(),
            "".into(),
            OperationMode::Safe,
            false,
            6,
            None,
            false,
        )
        .unwrap_err();
        assert!(comp_empty_arch.contains("Output archive path"));

        assert!(commands::probe_space_saver("".into()).is_err());

        let jpath = resolve_journal_path("relative-only.zip");
        assert!(jpath.is_absolute());
        assert!(jpath
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with(".zip.fold-journal"));
    }

    #[test]
    fn single_file_compress_and_extract_roundtrip() {
        let _guard = PROGRESS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("fold-single-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let src_file = root.join("note.txt");
        let payload = b"Single file compression roundtrip";
        std::fs::write(&src_file, payload).unwrap();

        let archive_path = root.join("nested").join("single.zip");
        let out_dir = root.join("extracted");
        let ctrl = Arc::new(JobControl::new());

        let comp = commands::run_compress_common(
            None,
            ctrl.clone(),
            src_file.to_string_lossy().into_owned(),
            archive_path.to_string_lossy().into_owned(),
            OperationMode::Safe,
            false,
            6,
            None,
            false,
        )
        .expect("single-file compress succeeds");
        assert_eq!(comp.packed_count, 1);

        let ext = commands::run_extract_common(
            None,
            ctrl,
            archive_path.to_string_lossy().into_owned(),
            out_dir.to_string_lossy().into_owned(),
            OperationMode::Safe,
            None,
            false,
            None,
            false,
        )
        .expect("extract succeeds");
        assert_eq!(ext.extracted_count, 1);
        assert_eq!(std::fs::read(out_dir.join("note.txt")).unwrap(), payload);

        let res = commands::inspect_dropped_paths(vec![
            "content://com.android.externalstorage.documents/tree/primary%3ADownload".into(),
        ])
        .unwrap();
        assert_eq!(res.items.len(), 1);
        assert!(res.items[0].accepted);
        assert_eq!(res.items[0].kind, "directory");

        let _ = std::fs::remove_dir_all(&root);
    }
}

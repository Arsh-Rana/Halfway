//! Halfway Tauri 2 shell: commands + events only, no business logic.

#[cfg(target_os = "android")]
mod android;

use halfway_core::{
    CancelToken, CollisionPolicy, Engine, ErrorEvent, ExtractMode, Plan, PlanRequest,
    ProgressEvent, ProgressSink, RestoreSummary, RunRequest, RunSummary, StateEvent, WarningEvent,
};
use halfway_platform::{Fs, LocalFs};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

struct AppState {
    fs: Arc<LocalFs>,
    engine: Engine,
    active_cancel: Mutex<Option<CancelToken>>,
}

struct TauriSink {
    app: AppHandle,
}

impl ProgressSink for TauriSink {
    fn on_progress(&self, event: ProgressEvent) {
        let _ = self.app.emit("progress", event);
    }

    fn on_state(&self, event: StateEvent) {
        let _ = self.app.emit("state", event);
    }

    fn on_warning(&self, event: WarningEvent) {
        let _ = self.app.emit("warning", event);
    }

    fn on_error(&self, event: ErrorEvent) {
        let _ = self.app.emit("error", event);
    }
}

#[derive(Debug, Serialize)]
pub struct CapabilitiesResponse {
    pub platform: String,
    pub truncate_ok: bool,
    pub free_space_ok: bool,
    pub punch_hole_supported: bool,
    pub available_bytes: u64,
    pub details: String,
    pub version: String,
}

#[tauri::command]
fn capabilities(state: State<'_, AppState>) -> CapabilitiesResponse {
    let probe_dir = std::env::temp_dir();
    let res = state.fs.self_test(&probe_dir);
    CapabilitiesResponse {
        platform: std::env::consts::OS.to_string(),
        truncate_ok: res.truncate_ok,
        free_space_ok: res.free_space_ok,
        punch_hole_supported: res.punch_hole_supported,
        available_bytes: res.available_bytes,
        details: res.details,
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

#[tauri::command]
fn plan(
    state: State<'_, AppState>,
    archive_path: String,
    output_dir: String,
    keep_archive: bool,
    keep_free_margin_bytes: Option<u64>,
) -> Result<Plan, String> {
    state
        .engine
        .plan(&PlanRequest {
            archive_path: PathBuf::from(archive_path),
            output_dir: PathBuf::from(output_dir),
            mode: if keep_archive {
                ExtractMode::KeepArchive
            } else {
                ExtractMode::InPlace
            },
            keep_free_margin_bytes,
        })
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start(
    app: AppHandle,
    state: State<'_, AppState>,
    archive_path: String,
    output_dir: String,
    keep_archive: bool,
    collision: CollisionPolicy,
    verify_first: bool,
    keep_free_margin_bytes: Option<u64>,
) -> Result<RunSummary, String> {
    let cancel = CancelToken::new();
    if let Ok(mut guard) = state.active_cancel.lock() {
        *guard = Some(cancel.clone());
    }
    let fs = state.fs.clone();
    let req = RunRequest {
        archive_path: PathBuf::from(archive_path),
        output_dir: PathBuf::from(output_dir),
        mode: if keep_archive {
            ExtractMode::KeepArchive
        } else {
            ExtractMode::InPlace
        },
        collision,
        verify_first,
        keep_free_margin_bytes,
        password: None,
    };

    let res = tauri::async_runtime::spawn_blocking(move || {
        let engine = Engine::new(fs);
        let sink = TauriSink { app };
        engine.run(&req, &sink, &cancel)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string());

    if let Ok(mut guard) = state.active_cancel.lock() {
        *guard = None;
    }
    res
}

#[tauri::command]
fn pause(state: State<'_, AppState>) {
    if let Ok(guard) = state.active_cancel.lock() {
        if let Some(tok) = guard.as_ref() {
            tok.cancel();
        }
    }
}

#[tauri::command]
fn cancel(state: State<'_, AppState>) {
    pause(state);
}

#[tauri::command]
async fn resume(
    app: AppHandle,
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<RunSummary, String> {
    let cancel = CancelToken::new();
    if let Ok(mut guard) = state.active_cancel.lock() {
        *guard = Some(cancel.clone());
    }
    let fs = state.fs.clone();
    let p = PathBuf::from(archive_path);
    let res = tauri::async_runtime::spawn_blocking(move || {
        let engine = Engine::new(fs);
        let sink = TauriSink { app };
        engine.resume(&p, None, &sink, &cancel)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string());

    if let Ok(mut guard) = state.active_cancel.lock() {
        *guard = None;
    }
    res
}

#[tauri::command]
async fn restore(
    app: AppHandle,
    state: State<'_, AppState>,
    archive_path: String,
) -> Result<RestoreSummary, String> {
    let fs = state.fs.clone();
    let p = PathBuf::from(archive_path);
    tauri::async_runtime::spawn_blocking(move || {
        let engine = Engine::new(fs);
        let sink = TauriSink { app };
        engine.restore(&p, &sink)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_output_folder(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".into());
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
async fn pick_extract_file() -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(android::pick_document_uri)
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        Ok(None)
    }
}

#[tauri::command]
async fn pick_extract_folder() -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        return tauri::async_runtime::spawn_blocking(android::pick_tree_uri)
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "android"))]
    {
        Ok(None)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let fs = Arc::new(LocalFs::new());
    let engine = Engine::new(fs.clone());
    let state = AppState {
        fs,
        engine,
        active_cancel: Mutex::new(None),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            capabilities,
            plan,
            start,
            pause,
            cancel,
            resume,
            restore,
            open_output_folder,
            pick_extract_file,
            pick_extract_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

use crate::{
    cancel_job_internal, inspect_incoming_uri_json, pause_job_internal, read_startup_recovery_json,
    resume_active_job_blocking, run_extract_blocking_jni, set_pending_intent, JobControl,
};
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use std::fs::File;
use std::io::Write;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use storage::{
    is_permission_or_media_lost, DirOutput, FileJournal, FileStorage, Output, SafFdStorage,
    SafOutput, SafTreeBridge, Storage, StorageError,
};

struct AndroidRuntimeState {
    jvm: JavaVM,
    app_context: GlobalRef,
    service_class: GlobalRef,
    saf_helper_class: GlobalRef,
    updater_class: GlobalRef,
    activity_class: GlobalRef,
    files_dir: PathBuf,
    cache_dir: PathBuf,
}

static ANDROID_RUNTIME: OnceLock<AndroidRuntimeState> = OnceLock::new();
static WAKE_LOCK_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn app_files_dir() -> Option<PathBuf> {
    ANDROID_RUNTIME.get().map(|rt| rt.files_dir.clone())
}

#[allow(dead_code)]
pub(crate) fn app_cache_dir() -> Option<PathBuf> {
    ANDROID_RUNTIME.get().map(|rt| rt.cache_dir.clone())
}

fn format_jni_exception(env: &mut JNIEnv<'_>, fallback: &str) -> String {
    if env.exception_check().unwrap_or(false) {
        if let Ok(exc) = env.exception_occurred() {
            let _ = env.exception_clear();
            if let Ok(val) = env.call_method(&exc, "toString", "()Ljava/lang/String;", &[]) {
                if let Ok(obj) = val.l() {
                    let jstr = JString::from(obj);
                    let msg_opt = env.get_string(&jstr).ok().map(String::from);
                    if let Some(msg) = msg_opt {
                        return format!("{}: {}", fallback, msg);
                    }
                }
            }
        } else {
            let _ = env.exception_clear();
        }
    }
    fallback.to_string()
}

fn with_service_class<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut JNIEnv<'_>, &JClass<'_>) -> Result<R, String>,
{
    let rt = ANDROID_RUNTIME.get()?;
    let mut env = rt.jvm.attach_current_thread().ok()?;
    // SAFETY: `service_class` is a GlobalRef to `java.lang.Class` resolved during init.
    let cls = unsafe { JClass::from_raw(rt.service_class.as_obj().as_raw()) };
    match f(&mut env, &cls) {
        Ok(v) => Some(v),
        Err(_) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            None
        }
    }
}

pub(crate) fn notify_job_started(archive_name: &str) {
    let _ = with_service_class(|env, cls| {
        let j_name = env.new_string(archive_name).map_err(|e| e.to_string())?;
        env.call_static_method(
            cls,
            "jniOnJobStarted",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&j_name)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

pub(crate) fn set_wake_lock_active(active: bool) {
    let prev = WAKE_LOCK_ACTIVE.swap(active, Ordering::SeqCst);
    if prev == active {
        return;
    }
    let _ = with_service_class(|env, cls| {
        env.call_static_method(
            cls,
            "jniSetWakeLockActive",
            "(Z)V",
            &[JValue::Bool(if active { JNI_TRUE } else { JNI_FALSE })],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

pub(crate) fn notify_progress(done: usize, total: usize, bytes_freed: u64) {
    let _ = with_service_class(|env, cls| {
        env.call_static_method(
            cls,
            "jniOnProgress",
            "(IIJ)V",
            &[
                JValue::Int(done as jint),
                JValue::Int(total as jint),
                JValue::Long(bytes_freed as jlong),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

pub(crate) fn notify_paused(reason: &str, done: usize, total: usize, bytes_freed: u64) {
    set_wake_lock_active(false);
    let _ = with_service_class(|env, cls| {
        let j_reason = env.new_string(reason).map_err(|e| e.to_string())?;
        env.call_static_method(
            cls,
            "jniOnJobPaused",
            "(Ljava/lang/String;IIJ)V",
            &[
                JValue::Object(&j_reason),
                JValue::Int(done as jint),
                JValue::Int(total as jint),
                JValue::Long(bytes_freed as jlong),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

pub(crate) fn notify_finished(cancelled: bool) {
    set_wake_lock_active(false);
    let _ = with_service_class(|env, cls| {
        env.call_static_method(
            cls,
            "jniOnJobFinished",
            "(Z)V",
            &[JValue::Bool(if cancelled { JNI_TRUE } else { JNI_FALSE })],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    });
}

pub(crate) fn fetch_releases_json(api_url: &str) -> Result<String, String> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| "Android runtime is not initialized.".to_string())?;
    let mut env = rt
        .jvm
        .attach_current_thread()
        .map_err(|e| format!("JNI attach failed: {}", e))?;
    let cls = unsafe { JClass::from_raw(rt.updater_class.as_obj().as_raw()) };
    let j_url = env.new_string(api_url).map_err(|e| e.to_string())?;
    let res = env
        .call_static_method(
            cls,
            "fetchReleasesJson",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&j_url)],
        )
        .map_err(|e| format_jni_exception(&mut env, &format!("Update fetch failed: {}", e)))?;
    let obj = res.l().map_err(|e| e.to_string())?;
    let jstr = JString::from(obj);
    env.get_string(&jstr)
        .map(String::from)
        .map_err(|e| e.to_string())
}

pub(crate) fn download_and_install_apk(asset_url: &str, file_name: &str) -> Result<String, String> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| "Android runtime is not initialized.".to_string())?;
    let mut env = rt
        .jvm
        .attach_current_thread()
        .map_err(|e| format!("JNI attach failed: {}", e))?;
    let cls = unsafe { JClass::from_raw(rt.updater_class.as_obj().as_raw()) };
    let j_url = env.new_string(asset_url).map_err(|e| e.to_string())?;
    let j_name = env.new_string(file_name).map_err(|e| e.to_string())?;
    let res = env
        .call_static_method(
            cls,
            "downloadAndInstallApk",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[
                JValue::Object(rt.app_context.as_obj()),
                JValue::Object(&j_url),
                JValue::Object(&j_name),
            ],
        )
        .map_err(|e| format_jni_exception(&mut env, &format!("APK update failed: {}", e)))?;
    let obj = res.l().map_err(|e| e.to_string())?;
    let jstr = JString::from(obj);
    env.get_string(&jstr)
        .map(String::from)
        .map_err(|e| e.to_string())
}

/// RAII guard guaranteeing the partial wake lock is released on finish, pause, error, or panic.
pub(crate) struct WriteWakeScopeGuard;

impl WriteWakeScopeGuard {
    pub fn new() -> Self {
        Self
    }
}

impl Drop for WriteWakeScopeGuard {
    fn drop(&mut self) {
        set_wake_lock_active(false);
    }
}

pub(crate) fn open_saf_storage_from_uri(
    uri: &str,
    mode: &str,
) -> Result<SafFdStorage, StorageError> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| StorageError::Other("Android runtime not initialized".into()))?;
    let mut env = rt
        .jvm
        .attach_current_thread()
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let cls = unsafe { JClass::from_raw(rt.saf_helper_class.as_obj().as_raw()) };
    let j_uri = env
        .new_string(uri)
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let j_mode = env
        .new_string(mode)
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let val = env.call_static_method(
        &cls,
        "openArchiveFdFromUri",
        "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)I",
        &[
            JValue::Object(rt.app_context.as_obj()),
            JValue::Object(&j_uri),
            JValue::Object(&j_mode),
        ],
    );
    match val {
        Ok(v) => {
            let fd = v.i().map_err(|e| StorageError::Other(e.to_string()))?;
            if fd < 0 {
                return Err(StorageError::Other(format!(
                    "SAF openArchiveFdFromUri returned invalid fd for {}",
                    uri
                )));
            }
            Ok(unsafe { SafFdStorage::from_raw_fd(fd as RawFd) })
        }
        Err(e) => {
            let msg =
                format_jni_exception(&mut env, &format!("openArchiveFdFromUri failed: {}", e));
            Err(StorageError::Other(msg))
        }
    }
}

/// Opens a `content://` URI using its detached fd directly (`SafFdStorage`) with zero copying.
/// Only spools to app-private `filesDir/tmp` if the provider returned a non-seekable pipe/stream,
/// strictly capped at `SafetyPolicy::default().max_total_size` to block hostile stream bombs.
pub(crate) fn open_content_storage(
    uri: &str,
    writable: bool,
) -> Result<(Box<dyn Storage>, bool), StorageError> {
    let storage = match open_saf_storage_from_uri(uri, if writable { "rw" } else { "r" }) {
        Ok(s) => s,
        Err(_) if writable => open_saf_storage_from_uri(uri, "r")?,
        Err(e) => return Err(e),
    };

    if storage.is_seekable() {
        return Ok((Box::new(storage), false));
    }

    // Fallback for non-seekable pipe/socket content:// streams (e.g. direct download streams)
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| StorageError::Other("Android runtime not initialized".into()))?;
    let tmp_dir = rt.files_dir.join("tmp");
    std::fs::create_dir_all(&tmp_dir)?;
    let spool_path = tmp_dir.join(format!("intent-{:016x}.spool", std::process::id()));
    let max_bytes = engine::SafetyPolicy::default().max_total_size;
    {
        let mut spool = File::create(&spool_path)?;
        let mut total = 0u64;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = storage.read_at(&mut buf, total)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max_bytes {
                let _ = std::fs::remove_file(&spool_path);
                return Err(StorageError::ZipBomb(format!(
                    "Streamed content exceeds safety limit ({} bytes)",
                    max_bytes
                )));
            }
            spool.write_all(&buf[..n])?;
        }
        spool.sync_all()?;
    }
    Ok((Box::new(FileStorage::open(&spool_path)?), true))
}

pub(crate) fn open_saf_output_from_uri(
    tree_uri: &str,
) -> Result<SafOutput<JniSafBridge>, StorageError> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| StorageError::Other("Android runtime not initialized".into()))?;
    let mut env = rt
        .jvm
        .attach_current_thread()
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let cls = unsafe { JClass::from_raw(rt.saf_helper_class.as_obj().as_raw()) };
    let j_uri = env
        .new_string(tree_uri)
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let val = env.call_static_method(
        &cls,
        "createFromUri",
        "(Landroid/content/Context;Ljava/lang/String;)Lapp/fold/archiver/SafTreeHelper;",
        &[
            JValue::Object(rt.app_context.as_obj()),
            JValue::Object(&j_uri),
        ],
    );
    match val {
        Ok(v) => {
            let helper = v.l().map_err(|e| StorageError::Other(e.to_string()))?;
            let bridge = JniSafBridge::new(&env, &helper)?;
            Ok(SafOutput::new(bridge, rt.files_dir.join("tmp")))
        }
        Err(e) => {
            let msg = format_jni_exception(
                &mut env,
                &format!("SafTreeHelper.createFromUri failed: {}", e),
            );
            Err(StorageError::Other(msg))
        }
    }
}

pub(crate) fn probe_saf_tree_uri(
    tree_uri: &str,
) -> Result<storage::SpaceSaverProbeResult, StorageError> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| StorageError::Other("Android runtime not initialized".into()))?;
    let mut env = rt
        .jvm
        .attach_current_thread()
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let cls = unsafe { JClass::from_raw(rt.saf_helper_class.as_obj().as_raw()) };
    let j_uri = env
        .new_string(tree_uri)
        .map_err(|e| StorageError::Other(e.to_string()))?;
    let val = env
        .call_static_method(
            &cls,
            "createFromUri",
            "(Landroid/content/Context;Ljava/lang/String;)Lapp/fold/archiver/SafTreeHelper;",
            &[
                JValue::Object(rt.app_context.as_obj()),
                JValue::Object(&j_uri),
            ],
        )
        .map_err(|e| StorageError::Other(format_jni_exception(&mut env, &e.to_string())))?;
    let helper = val.l().map_err(|e| StorageError::Other(e.to_string()))?;
    let mut bridge = JniSafBridge::new(&env, &helper)?;
    Ok(
        match bridge.create_or_open_document(".fold-space-probe.tmp", "application/octet-stream") {
            Ok(probe_file) => {
                let mut probe_st = SafFdStorage::from_file(probe_file);
                let p_res = probe_st.probe_space_saver(64 * 1024);
                drop(probe_st);
                let _ = bridge.delete_document(".fold-space-probe.tmp");
                p_res
            }
            Err(e) => storage::SpaceSaverProbeResult {
                supported: false,
                free_before: 0,
                free_after_write: 0,
                free_after_truncate: 0,
                bytes_reclaimed: 0,
                reason: format!("Cannot open probe file on destination: {}", e),
            },
        },
    )
}

/// Wraps any `Storage` on Android to:
/// 1) hold the WakeLock only during active write/truncate/sync calls,
/// 2) block `truncate` blindly if media removal/pause was already signaled,
/// 3) auto-pause safely if permission revocation or SD removal occurs mid-job.
pub(crate) struct GuardedStorage<S: Storage> {
    inner: S,
    job_ctrl: Arc<JobControl>,
}

impl<S: Storage> GuardedStorage<S> {
    pub fn new(inner: S, job_ctrl: Arc<JobControl>) -> Self {
        Self { inner, job_ctrl }
    }

    fn handle_err(&self, err: StorageError) -> StorageError {
        if is_permission_or_media_lost(&err) {
            self.job_ctrl.request_pause(Some(format!(
                "Storage permission revoked or SD card removed ({})",
                err
            )));
        }
        err
    }

    fn ensure_not_aborted_for_write(&self) -> Result<(), StorageError> {
        if self.job_ctrl.is_pause_requested() {
            return Err(StorageError::Other(
                "MEDIA_LOST: Paused safely before truncating or mutating archive".into(),
            ));
        }
        set_wake_lock_active(true);
        Ok(())
    }
}

impl<S: Storage> Storage for GuardedStorage<S> {
    fn len(&self) -> Result<u64, StorageError> {
        self.inner.len().map_err(|e| self.handle_err(e))
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> Result<usize, StorageError> {
        self.inner
            .read_at(buf, offset)
            .map_err(|e| self.handle_err(e))
    }

    fn write_at(&mut self, buf: &[u8], offset: u64) -> Result<usize, StorageError> {
        self.ensure_not_aborted_for_write()?;
        self.inner
            .write_at(buf, offset)
            .map_err(|e| self.handle_err(e))
    }

    fn truncate(&mut self, len: u64) -> Result<(), StorageError> {
        self.ensure_not_aborted_for_write()?;
        self.inner.truncate(len).map_err(|e| self.handle_err(e))
    }

    fn sync(&mut self) -> Result<(), StorageError> {
        self.ensure_not_aborted_for_write()?;
        self.inner.sync().map_err(|e| self.handle_err(e))
    }

    fn punch_hole(&mut self, offset: u64, len: u64) -> Result<(), StorageError> {
        self.ensure_not_aborted_for_write()?;
        self.inner
            .punch_hole(offset, len)
            .map_err(|e| self.handle_err(e))
    }
}

/// Wraps any `Output` on Android with active-write WakeLock acquisition and safe pause on media/permission loss.
pub(crate) struct GuardedOutput<O: Output> {
    inner: O,
    job_ctrl: Arc<JobControl>,
}

impl<O: Output> GuardedOutput<O> {
    pub fn new(inner: O, job_ctrl: Arc<JobControl>) -> Self {
        Self { inner, job_ctrl }
    }

    fn handle_err(&self, err: StorageError) -> StorageError {
        if is_permission_or_media_lost(&err) {
            self.job_ctrl.request_pause(Some(format!(
                "Destination unavailable or permission revoked ({})",
                err
            )));
        }
        err
    }
}

impl<O: Output> Output for GuardedOutput<O> {
    fn write_file_atomic(
        &mut self,
        rel_path: &Path,
        data: &[u8],
        expected_crc: u32,
        expected_sha256: Option<&[u8; 32]>,
    ) -> Result<(), StorageError> {
        if self.job_ctrl.is_pause_requested() {
            return Err(StorageError::Other(
                "MEDIA_LOST: Paused safely before writing next entry".into(),
            ));
        }
        set_wake_lock_active(true);
        self.inner
            .write_file_atomic(rel_path, data, expected_crc, expected_sha256)
            .map_err(|e| self.handle_err(e))
    }

    fn file_exists(&self, rel_path: &Path) -> bool {
        self.inner.file_exists(rel_path)
    }

    fn delete_file(&mut self, rel_path: &Path) -> Result<(), StorageError> {
        self.inner
            .delete_file(rel_path)
            .map_err(|e| self.handle_err(e))
    }

    fn hard_link(&mut self, src: &Path, dst: &Path) -> Result<(), StorageError> {
        set_wake_lock_active(true);
        self.inner
            .hard_link(src, dst)
            .map_err(|e| self.handle_err(e))
    }

    fn read_file(&self, rel_path: &Path) -> Result<Vec<u8>, StorageError> {
        self.inner
            .read_file(rel_path)
            .map_err(|e| self.handle_err(e))
    }

    fn list_files(&self) -> Vec<String> {
        self.inner.list_files()
    }
}

pub struct JniSafBridge {
    jvm: JavaVM,
    helper: GlobalRef,
}

impl JniSafBridge {
    pub fn new(env: &JNIEnv, helper: &JObject) -> Result<Self, StorageError> {
        let jvm = env
            .get_java_vm()
            .map_err(|e| StorageError::Other(format!("get_java_vm failed: {}", e)))?;
        let global = env
            .new_global_ref(helper)
            .map_err(|e| StorageError::Other(format!("new_global_ref failed: {}", e)))?;
        Ok(Self {
            jvm,
            helper: global,
        })
    }

    fn with_env<F, R>(&self, f: F) -> Result<R, StorageError>
    where
        F: FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> Result<R, StorageError>,
    {
        let mut env = self
            .jvm
            .attach_current_thread()
            .map_err(|e| StorageError::Other(format!("attach_current_thread failed: {}", e)))?;
        let obj = self.helper.as_obj();
        let res = f(&mut env, obj);
        if let Err(err) = res {
            let detail = format_jni_exception(&mut env, &err.to_string());
            return Err(StorageError::Other(detail));
        }
        res
    }
}

impl SafTreeBridge for JniSafBridge {
    fn create_or_open_document(
        &mut self,
        rel_path: &str,
        mime_type: &str,
    ) -> Result<File, StorageError> {
        let fd: RawFd = self.with_env(|env, obj| {
            let j_rel = env
                .new_string(rel_path)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let j_mime = env
                .new_string(mime_type)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let val = env
                .call_method(
                    obj,
                    "createOrOpenDocument",
                    "(Ljava/lang/String;Ljava/lang/String;)I",
                    &[JValue::Object(&j_rel), JValue::Object(&j_mime)],
                )
                .map_err(|e| StorageError::Other(format!("createOrOpenDocument JNI: {}", e)))?;
            val.i().map_err(|e| StorageError::Other(e.to_string()))
        })?;

        if fd < 0 {
            return Err(StorageError::Other(format!(
                "SAF createOrOpenDocument returned invalid fd for {}",
                rel_path
            )));
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn open_document_read(&self, rel_path: &str) -> Result<File, StorageError> {
        let fd: RawFd = self.with_env(|env, obj| {
            let j_rel = env
                .new_string(rel_path)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let val = env
                .call_method(
                    obj,
                    "openDocumentRead",
                    "(Ljava/lang/String;)I",
                    &[JValue::Object(&j_rel)],
                )
                .map_err(|e| StorageError::Other(format!("openDocumentRead JNI: {}", e)))?;
            val.i().map_err(|e| StorageError::Other(e.to_string()))
        })?;

        if fd < 0 {
            return Err(StorageError::Other(format!(
                "SAF openDocumentRead returned invalid fd for {}",
                rel_path
            )));
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn document_exists(&self, rel_path: &str) -> bool {
        self.with_env(|env, obj| {
            let j_rel = env
                .new_string(rel_path)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let val = env
                .call_method(
                    obj,
                    "documentExists",
                    "(Ljava/lang/String;)Z",
                    &[JValue::Object(&j_rel)],
                )
                .map_err(|e| StorageError::Other(e.to_string()))?;
            val.z().map_err(|e| StorageError::Other(e.to_string()))
        })
        .unwrap_or(false)
    }

    fn delete_document(&mut self, rel_path: &str) -> Result<(), StorageError> {
        let ok = self.with_env(|env, obj| {
            let j_rel = env
                .new_string(rel_path)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let val = env
                .call_method(
                    obj,
                    "deleteDocument",
                    "(Ljava/lang/String;)Z",
                    &[JValue::Object(&j_rel)],
                )
                .map_err(|e| StorageError::Other(format!("deleteDocument JNI: {}", e)))?;
            val.z().map_err(|e| StorageError::Other(e.to_string()))
        })?;

        if !ok {
            return Err(StorageError::Other(format!(
                "SAF deleteDocument failed for {}",
                rel_path
            )));
        }
        Ok(())
    }

    fn rename_document(
        &mut self,
        src_rel_path: &str,
        dst_filename: &str,
    ) -> Result<(), StorageError> {
        let ok = self.with_env(|env, obj| {
            let j_src = env
                .new_string(src_rel_path)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let j_dst = env
                .new_string(dst_filename)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let val = env
                .call_method(
                    obj,
                    "renameDocument",
                    "(Ljava/lang/String;Ljava/lang/String;)Z",
                    &[JValue::Object(&j_src), JValue::Object(&j_dst)],
                )
                .map_err(|e| StorageError::Other(format!("renameDocument JNI: {}", e)))?;
            val.z().map_err(|e| StorageError::Other(e.to_string()))
        })?;

        if !ok {
            return Err(StorageError::Unsupported(
                "SAF provider rejected DocumentsContract.renameDocument".into(),
            ));
        }
        Ok(())
    }

    fn list_documents(&self) -> Vec<String> {
        self.with_env(|env, obj| {
            let val = env
                .call_method(obj, "listDocuments", "()[Ljava/lang/String;", &[])
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let arr_obj = val.l().map_err(|e| StorageError::Other(e.to_string()))?;
            let arr = JObjectArray::from(arr_obj);
            let len = env
                .get_array_length(&arr)
                .map_err(|e| StorageError::Other(e.to_string()))?;
            let mut out = Vec::with_capacity(len as usize);
            for i in 0..len {
                let elem = env
                    .get_object_array_element(&arr, i)
                    .map_err(|e| StorageError::Other(e.to_string()))?;
                let jstr = JString::from(elem);
                let s: String = env
                    .get_string(&jstr)
                    .map_err(|e| StorageError::Other(e.to_string()))?
                    .into();
                out.push(s);
            }
            Ok(out)
        })
        .unwrap_or_default()
    }
}

fn jstring_out(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(|js| js.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeInitAndroidRuntime(
    mut env: JNIEnv,
    _class: JClass,
    app_context: JObject,
    files_dir: JString,
    cache_dir: JString,
) {
    if ANDROID_RUNTIME.get().is_some() {
        return;
    }
    let Ok(jvm) = env.get_java_vm() else { return };
    let Ok(ctx_ref) = env.new_global_ref(&app_context) else {
        return;
    };
    let Ok(svc_cls) = env.find_class("app/fold/archiver/FoldForegroundService") else {
        return;
    };
    let Ok(svc_ref) = env.new_global_ref(svc_cls) else {
        return;
    };
    let Ok(saf_cls) = env.find_class("app/fold/archiver/SafTreeHelper") else {
        return;
    };
    let Ok(saf_ref) = env.new_global_ref(saf_cls) else {
        return;
    };
    let Ok(upd_cls) = env.find_class("app/fold/archiver/FoldUpdater") else {
        return;
    };
    let Ok(upd_ref) = env.new_global_ref(upd_cls) else {
        return;
    };
    let Ok(act_cls) = env.find_class("app/fold/archiver/MainActivity") else {
        return;
    };
    let Ok(act_ref) = env.new_global_ref(act_cls) else {
        return;
    };
    let Ok(fd_jstr) = env.get_string(&files_dir) else {
        return;
    };
    let Ok(cd_jstr) = env.get_string(&cache_dir) else {
        return;
    };
    let f_dir = PathBuf::from(String::from(fd_jstr));
    let c_dir = PathBuf::from(String::from(cd_jstr));

    let _ = ANDROID_RUNTIME.set(AndroidRuntimeState {
        jvm,
        app_context: ctx_ref,
        service_class: svc_ref,
        saf_helper_class: saf_ref,
        updater_class: upd_ref,
        activity_class: act_ref,
        files_dir: f_dir,
        cache_dir: c_dir,
    });
}

fn call_activity_picker(method_name: &str) -> Result<Option<String>, String> {
    let rt = ANDROID_RUNTIME
        .get()
        .ok_or_else(|| "Android runtime not initialized".to_string())?;
    let mut env = rt.jvm.attach_current_thread().map_err(|e| e.to_string())?;
    let cls = unsafe { JClass::from_raw(rt.activity_class.as_obj().as_raw()) };
    let val = env
        .call_static_method(&cls, method_name, "()Ljava/lang/String;", &[])
        .map_err(|e| format_jni_exception(&mut env, &format!("{} failed: {}", method_name, e)))?;
    let obj = val.l().map_err(|e| e.to_string())?;
    if obj.is_null() {
        return Ok(None);
    }
    let jstr = JString::from(obj);
    let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
    Ok(if s.is_empty() { None } else { Some(s) })
}

pub(crate) fn pick_tree_uri() -> Result<Option<String>, String> {
    call_activity_picker("pickTreeUriBlocking")
}

pub(crate) fn pick_document_uri() -> Result<Option<String>, String> {
    call_activity_picker("pickDocumentUriBlocking")
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativePauseJob(
    mut env: JNIEnv,
    _class: JClass,
    reason: JString,
) {
    let reason_str = env
        .get_string(&reason)
        .ok()
        .map(String::from)
        .filter(|s| !s.is_empty());
    pause_job_internal(reason_str);
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeCancelJob(
    _env: JNIEnv,
    _class: JClass,
) {
    cancel_job_internal();
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeRunExtractJob(
    mut env: JNIEnv,
    _class: JClass,
    archive_path: JString,
    dest_dir: JString,
    mode_str: JString,
) -> jstring {
    let Ok(arch) = env.get_string(&archive_path).map(String::from) else {
        return jstring_out(&mut env, "{\"error\":\"invalid archive_path\"}");
    };
    let Ok(dst) = env.get_string(&dest_dir).map(String::from) else {
        return jstring_out(&mut env, "{\"error\":\"invalid dest_dir\"}");
    };
    let mode = env
        .get_string(&mode_str)
        .ok()
        .map(String::from)
        .unwrap_or_else(|| "Safe".into());
    let json = run_extract_blocking_jni(arch, dst, &mode);
    jstring_out(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeResumeActiveJob(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = resume_active_job_blocking();
    jstring_out(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeReadStartupRecovery(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let json = read_startup_recovery_json();
    jstring_out(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeNotifyIncomingIntent(
    mut env: JNIEnv,
    _class: JClass,
    uri: JString,
    display_name: JString,
) {
    let Ok(uri_s) = env.get_string(&uri).map(String::from) else {
        return;
    };
    let name_s = env
        .get_string(&display_name)
        .ok()
        .map(String::from)
        .unwrap_or_else(|| uri_s.clone());
    set_pending_intent(uri_s, name_s);
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeInspectIncomingUri(
    mut env: JNIEnv,
    _class: JClass,
    uri: JString,
) -> jstring {
    let Ok(uri_s) = env.get_string(&uri).map(String::from) else {
        return jstring_out(&mut env, "{\"error\":\"invalid uri\"}");
    };
    let json = inspect_incoming_uri_json(&uri_s);
    jstring_out(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeFdTruncateAndVerify(
    env: JNIEnv,
    _class: JClass,
    fd: jint,
    payload: JByteArray,
    truncate_len: jlong,
) -> jboolean {
    let Ok(bytes) = env.convert_byte_array(&payload) else {
        return JNI_FALSE;
    };
    let mut storage = unsafe { SafFdStorage::from_raw_fd(fd as RawFd) };
    if storage.write_at(&bytes, 0).is_err() {
        return JNI_FALSE;
    }
    if storage.sync().is_err() {
        return JNI_FALSE;
    }
    if storage.len().ok() != Some(bytes.len() as u64) {
        return JNI_FALSE;
    }
    if storage.truncate(truncate_len as u64).is_err() {
        return JNI_FALSE;
    }
    if storage.sync().is_err() {
        return JNI_FALSE;
    }
    if storage.len().ok() != Some(truncate_len as u64) {
        return JNI_FALSE;
    }
    let mut read_back = vec![0u8; truncate_len as usize];
    if storage.read_at(&mut read_back, 0).ok() != Some(truncate_len as usize) {
        return JNI_FALSE;
    }
    if read_back == bytes[..truncate_len as usize] {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeProbeFd(
    mut env: JNIEnv,
    _class: JClass,
    fd: jint,
    probe_bytes: jlong,
) -> jstring {
    let mut storage = unsafe { SafFdStorage::from_raw_fd(fd as RawFd) };
    let res = storage.probe_space_saver(probe_bytes.max(1) as usize);
    let json = serde_json::to_string(&res).unwrap_or_else(|e| format!("{{\"error\":\"{}\"}}", e));
    jstring_out(&mut env, &json)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeTestSafExtract(
    mut env: JNIEnv,
    _class: JClass,
    archive_fd: jint,
    tree_helper: JObject,
    files_dir: JString,
    archive_name: JString,
    mode_str: JString,
) -> jstring {
    let result = (|| -> Result<String, String> {
        let files_dir_s: String = env
            .get_string(&files_dir)
            .map_err(|e| e.to_string())?
            .into();
        let archive_name_s: String = env
            .get_string(&archive_name)
            .map_err(|e| e.to_string())?
            .into();
        let mode_s: String = env.get_string(&mode_str).map_err(|e| e.to_string())?.into();

        let requested_mode = match mode_s.as_str() {
            "SpaceSaver" => engine::OperationMode::SpaceSaver,
            "MoveOnFinish" => engine::OperationMode::MoveOnFinish,
            _ => engine::OperationMode::Safe,
        };

        let app_files = PathBuf::from(&files_dir_s);
        let journal_dir = app_files.join("journals");
        let tmp_dir = app_files.join("tmp");
        std::fs::create_dir_all(&journal_dir).map_err(|e| e.to_string())?;
        let journal_path = journal_dir.join(format!("{}.fold-journal", archive_name_s));

        let mut storage = unsafe { SafFdStorage::from_raw_fd(archive_fd as RawFd) };
        let bridge = JniSafBridge::new(&env, &tree_helper).map_err(|e| e.to_string())?;
        let mut output = SafOutput::new(bridge, tmp_dir);
        let mut journal = FileJournal::open_or_create(&journal_path).map_err(|e| e.to_string())?;

        // Probe actual destination SAF tree via a temp document before allowing SpaceSaver
        let mut probe_bridge = JniSafBridge::new(&env, &tree_helper).map_err(|e| e.to_string())?;
        let probe = match probe_bridge
            .create_or_open_document(".fold-space-probe.tmp", "application/octet-stream")
        {
            Ok(probe_file) => {
                let mut probe_st = SafFdStorage::from_file(probe_file);
                let p_res = probe_st.probe_space_saver(64 * 1024);
                drop(probe_st);
                let _ = probe_bridge.delete_document(".fold-space-probe.tmp");
                p_res
            }
            Err(e) => storage::SpaceSaverProbeResult {
                supported: false,
                free_before: 0,
                free_after_write: 0,
                free_after_truncate: 0,
                bytes_reclaimed: 0,
                reason: format!("Cannot open probe file on destination: {}", e),
            },
        };
        let (effective_mode, fallback_note) =
            engine::enforce_probe_for_mode(requested_mode, &probe);

        let summary = engine::extract_zip(
            &mut storage,
            &mut output,
            &mut journal,
            effective_mode,
            &engine::SafetyPolicy::default(),
            None,
            false,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;

        let payload = serde_json::json!({
            "extracted_count": summary.extracted_count,
            "bytes_freed": summary.bytes_freed,
            "used_rename_fallback": output.used_rename_fallback(),
            "rename_fallback_reason": output.fallback_reason(),
            "probe_supported": probe.supported,
            "probe_reason": probe.reason,
            "effective_mode": format!("{:?}", effective_mode),
            "mode_fallback_note": fallback_note,
            "journal_path": journal_path.to_string_lossy(),
        });
        Ok(payload.to_string())
    })();

    let out = result.unwrap_or_else(|e| serde_json::json!({ "error": e }).to_string());
    jstring_out(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeJournalWriteCheckpoint(
    mut env: JNIEnv,
    _class: JClass,
    journal_path: JString,
) -> jint {
    let Ok(jp) = env.get_string(&journal_path) else {
        return -1;
    };
    let path = PathBuf::from(String::from(jp));
    let Ok(mut journal) = FileJournal::open_or_create(&path) else {
        return -2;
    };
    if journal.clear().is_err() {
        return -3;
    }

    let entries = vec![
        storage::JournalEntryMeta {
            index: 0,
            name: "keep.txt".into(),
            header_offset: 0,
            data_offset: 38,
            compressed_size: 4,
            uncompressed_size: 4,
            crc32: 0x3610_A686,
            sha256: None,
            compression_method: 0,
        },
        storage::JournalEntryMeta {
            index: 1,
            name: "pending.txt".into(),
            header_offset: 42,
            data_offset: 83,
            compressed_size: 7,
            uncompressed_size: 7,
            crc32: 0xDEAD_BEEF,
            sha256: None,
            compression_method: 0,
        },
    ];

    use storage::Journal;
    if journal
        .append(&storage::JournalRecord::ExtractHeader {
            original_archive_len: 120,
            entries,
        })
        .is_err()
    {
        return -4;
    }
    if journal
        .append(&storage::JournalRecord::BeginExtract)
        .is_err()
    {
        return -5;
    }
    if journal
        .append(&storage::JournalRecord::ExtractDone {
            entry_index: 0,
            name: "keep.txt".into(),
            offset: 0,
            truncated_to: 42,
        })
        .is_err()
    {
        return -6;
    }
    1
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeJournalInspectInProgress(
    mut env: JNIEnv,
    _class: JClass,
    journal_path: JString,
) -> jstring {
    let res = (|| -> Result<String, String> {
        let jp: String = env
            .get_string(&journal_path)
            .map_err(|e| e.to_string())?
            .into();
        let journal =
            FileJournal::open_or_create(&PathBuf::from(&jp)).map_err(|e| e.to_string())?;
        let report = engine::describe_recovery_state(&journal).map_err(|e| e.to_string())?;
        serde_json::to_string(&report).map_err(|e| e.to_string())
    })();
    let out = res.unwrap_or_else(|e| serde_json::json!({ "error": e }).to_string());
    jstring_out(&mut env, &out)
}

#[allow(dead_code)]
fn _use_dir_output(_: DirOutput) {}

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use std::fs::File;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::PathBuf;
use storage::{
    DirOutput, FileJournal, SafFdStorage, SafOutput, SafTreeBridge, Storage, StorageError,
};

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
            let mut detail = err.to_string();
            if env.exception_check().unwrap_or(false) {
                if let Ok(exc) = env.exception_occurred() {
                    let _ = env.exception_clear();
                    if let Ok(val) = env.call_method(&exc, "toString", "()Ljava/lang/String;", &[])
                    {
                        if let Ok(obj) = val.l() {
                            let jstr = JString::from(obj);
                            let msg_opt = env.get_string(&jstr).ok().map(String::from);
                            if let Some(msg) = msg_opt {
                                detail = format!("{}: {}", detail, msg);
                            }
                        }
                    }
                } else {
                    let _ = env.exception_clear();
                }
            }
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

// Keep unused import lint quiet when DirOutput isn't directly constructed here
#[allow(dead_code)]
fn _use_dir_output(_: DirOutput) {}

//! Android JNI bridge for Halfway SAF pickers (`MainActivity`).

use jni::objects::{GlobalRef, JClass, JObject, JString};
use jni::sys::jobject;
use jni::{JNIEnv, JavaVM};
use std::sync::OnceLock;

static ANDROID_VM: OnceLock<JavaVM> = OnceLock::new();
static ACTIVITY_CLASS: OnceLock<GlobalRef> = OnceLock::new();

pub fn init_from_context(env: &mut JNIEnv, ctx: &JObject) {
    if let Ok(vm) = env.get_java_vm() {
        let _ = ANDROID_VM.set(vm);
    }
    if let Ok(cls) = env.find_class("app/fold/archiver/MainActivity") {
        if let Ok(g) = env.new_global_ref(cls) {
            let _ = ACTIVITY_CLASS.set(g);
        }
    }
    let _ = ctx;
}

pub fn pick_tree_uri() -> Result<Option<String>, String> {
    call_activity_string("pickTreeUriBlocking", "()Ljava/lang/String;")
}

pub fn pick_document_uri() -> Result<Option<String>, String> {
    call_activity_string("pickDocumentUriBlocking", "()Ljava/lang/String;")
}

fn call_activity_string(method: &str, sig: &str) -> Result<Option<String>, String> {
    let vm = ANDROID_VM
        .get()
        .ok_or_else(|| "Android JVM not initialized".to_string())?;
    let cls_ref = ACTIVITY_CLASS
        .get()
        .ok_or_else(|| "MainActivity class not initialized".to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let cls: &JClass = cls_ref.as_obj().into();
    let res = env
        .call_static_method(cls, method, sig, &[])
        .map_err(|e| e.to_string())?;
    let obj = res.l().map_err(|e| e.to_string())?;
    if obj.is_null() {
        return Ok(None);
    }
    let jstr: JString = obj.into();
    let s: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
    Ok(Some(s))
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeInitAndroidRuntime(
    mut env: JNIEnv,
    _class: JClass,
    app_context: JObject,
    _files_dir: JString,
    _cache_dir: JString,
) {
    init_from_context(&mut env, &app_context);
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeNotifyIncomingIntent(
    _env: JNIEnv,
    _class: JClass,
    _uri: JString,
    _display_name: JString,
) {
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativePauseJob(
    _env: JNIEnv,
    _class: JClass,
    _reason: JString,
) {
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeCancelJob(
    _env: JNIEnv,
    _class: JClass,
) {
}

#[no_mangle]
pub extern "system" fn Java_app_fold_archiver_FoldJni_nativeReadStartupRecovery(
    env: JNIEnv,
    _class: JClass,
) -> jobject {
    env.new_string("")
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

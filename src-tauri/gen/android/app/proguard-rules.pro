# Keep Fold Kotlin/Java classes invoked via JNI (`src-tauri/src/android_saf.rs`)
-keep class app.fold.archiver.** { *; }

# Keep Tauri / Wry bridge and WebView JS interfaces
-keep class app.tauri.** { *; }
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}

# Preserve stack trace line numbers for crash diagnostics
-keepattributes SourceFile,LineNumberTable
-renamesourcefileattribute SourceFile

package app.fold.archiver

import android.content.Context

object FoldJni {
    init {
        System.loadLibrary("fold_tauri_lib")
    }

    external fun nativeInitAndroidRuntime(appContext: Context, filesDir: String, cacheDir: String)
    external fun nativePauseJob(reason: String)
    external fun nativeCancelJob()
    external fun nativeRunExtractJob(archivePath: String, destDir: String, modeStr: String): String
    external fun nativeResumeActiveJob(): String
    external fun nativeReadStartupRecovery(): String
    external fun nativeNotifyIncomingIntent(uri: String, displayName: String)
    external fun nativeInspectIncomingUri(uri: String): String

    external fun nativeFdTruncateAndVerify(fd: Int, payload: ByteArray, truncateLen: Long): Boolean
    external fun nativeProbeFd(fd: Int, probeBytes: Long): String
    external fun nativeTestSafExtract(
        archiveFd: Int,
        treeHelper: SafTreeHelper,
        filesDir: String,
        archiveName: String,
        modeStr: String,
    ): String
    external fun nativeJournalWriteCheckpoint(journalPath: String): Int
    external fun nativeJournalInspectInProgress(journalPath: String): String
}

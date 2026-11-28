package app.fold.archiver

object FoldJni {
    init {
        System.loadLibrary("fold_tauri_lib")
    }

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

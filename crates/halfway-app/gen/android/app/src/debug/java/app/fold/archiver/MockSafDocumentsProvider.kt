package app.fold.archiver

import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract.Document
import android.provider.DocumentsContract.Root
import android.provider.DocumentsProvider
import java.io.File
import java.io.FileNotFoundException

/**
 * Test-only DocumentsProvider exposing two roots inside instrumentation cache:
 * - root "rename_ok": full DocumentsContract.renameDocument support
 * - root "no_rename": throws UnsupportedOperationException on renameDocument (simulates cloud/SD)
 */
class MockSafDocumentsProvider : DocumentsProvider() {
    companion object {
        const val AUTHORITY = "app.fold.archiver.mock_saf"
        const val ROOT_RENAME_OK = "rename_ok"
        const val ROOT_NO_RENAME = "no_rename"

        @Volatile
        var revokeAccessAfterCreates: Int = -1

        @Volatile
        var revokeAccess: Boolean = false

        @Volatile
        var createCount: Int = 0

        fun resetSimulation() {
            revokeAccessAfterCreates = -1
            revokeAccess = false
            createCount = 0
        }

        private val DEFAULT_ROOT_PROJECTION = arrayOf(
            Root.COLUMN_ROOT_ID,
            Root.COLUMN_FLAGS,
            Root.COLUMN_TITLE,
            Root.COLUMN_DOCUMENT_ID,
        )
        private val DEFAULT_DOCUMENT_PROJECTION = arrayOf(
            Document.COLUMN_DOCUMENT_ID,
            Document.COLUMN_MIME_TYPE,
            Document.COLUMN_DISPLAY_NAME,
            Document.COLUMN_FLAGS,
            Document.COLUMN_SIZE,
        )

        fun rootBaseDir(context: Context, rootId: String): File =
            File(context.cacheDir, "mock_saf/$rootId")
    }

    private fun baseDir(): File {
        val ctx = context ?: throw IllegalStateException("Provider missing context")
        return File(ctx.cacheDir, "mock_saf").apply { mkdirs() }
    }

    private fun docIdToFile(documentId: String): File {
        val clean = documentId.trimStart('/')
        return File(baseDir(), clean)
    }

    private fun fileToDocId(file: File): String {
        val base = baseDir().canonicalPath
        val target = file.canonicalPath
        return target.removePrefix(base).trimStart(File.separatorChar).replace(File.separatorChar, '/')
    }

    override fun onCreate(): Boolean = true

    override fun isChildDocument(parentDocumentId: String, documentId: String): Boolean {
        val parent = parentDocumentId.trim('/')
        val child = documentId.trim('/')
        return child == parent || child.startsWith("$parent/")
    }

    override fun queryRoots(projection: Array<out String>?): Cursor {
        val cursor = MatrixCursor(projection ?: DEFAULT_ROOT_PROJECTION)
        for (rootId in listOf(ROOT_RENAME_OK, ROOT_NO_RENAME)) {
            File(baseDir(), rootId).mkdirs()
            cursor.newRow().apply {
                add(Root.COLUMN_ROOT_ID, rootId)
                add(
                    Root.COLUMN_FLAGS,
                    Root.FLAG_SUPPORTS_CREATE or Root.FLAG_LOCAL_ONLY
                )
                add(Root.COLUMN_TITLE, rootId)
                add(Root.COLUMN_DOCUMENT_ID, rootId)
            }
        }
        return cursor
    }

    override fun queryDocument(documentId: String, projection: Array<out String>?): Cursor {
        val file = docIdToFile(documentId)
        if (!file.exists()) throw FileNotFoundException(documentId)
        val cursor = MatrixCursor(projection ?: DEFAULT_DOCUMENT_PROJECTION)
        includeFile(cursor, documentId, file)
        return cursor
    }

    override fun queryChildDocuments(
        parentDocumentId: String,
        projection: Array<out String>?,
        sortOrder: String?,
    ): Cursor {
        val parent = docIdToFile(parentDocumentId)
        val cursor = MatrixCursor(projection ?: DEFAULT_DOCUMENT_PROJECTION)
        parent.listFiles()?.forEach { child ->
            includeFile(cursor, fileToDocId(child), child)
        }
        return cursor
    }

    private fun includeFile(cursor: MatrixCursor, docId: String, file: File) {
        val isDir = file.isDirectory
        val mime = if (isDir) Document.MIME_TYPE_DIR else "application/octet-stream"
        var flags = Document.FLAG_SUPPORTS_DELETE or Document.FLAG_SUPPORTS_WRITE
        if (isDir) {
            flags = flags or Document.FLAG_DIR_SUPPORTS_CREATE
        }
        if (!docId.startsWith(ROOT_NO_RENAME)) {
            flags = flags or Document.FLAG_SUPPORTS_RENAME
        }
        cursor.newRow().apply {
            add(Document.COLUMN_DOCUMENT_ID, docId)
            add(Document.COLUMN_MIME_TYPE, mime)
            add(Document.COLUMN_DISPLAY_NAME, file.name)
            add(Document.COLUMN_FLAGS, flags)
            add(Document.COLUMN_SIZE, if (isDir) 0L else file.length())
        }
    }

    override fun createDocument(parentDocumentId: String, mimeType: String, displayName: String): String {
        if (revokeAccess) {
            throw SecurityException("Simulated SAF storage permission revoked")
        }
        val limit = revokeAccessAfterCreates
        if (limit >= 0 && mimeType != Document.MIME_TYPE_DIR && displayName != ".fold-space-probe.tmp") {
            val idx = createCount++
            if (idx >= limit) {
                revokeAccess = true
                throw SecurityException("Simulated SAF storage permission revoked mid-job")
            }
        }
        val parent = docIdToFile(parentDocumentId)
        val child = File(parent, displayName)
        if (mimeType == Document.MIME_TYPE_DIR) {
            child.mkdirs()
        } else {
            parent.mkdirs()
            child.createNewFile()
        }
        return fileToDocId(child)
    }

    override fun deleteDocument(documentId: String) {
        val target = docIdToFile(documentId)
        if (target.isDirectory) {
            target.deleteRecursively()
        } else {
            target.delete()
        }
    }

    override fun renameDocument(documentId: String, displayName: String): String {
        if (documentId.startsWith(ROOT_NO_RENAME)) {
            throw UnsupportedOperationException("Simulated SAF provider does not support renameDocument")
        }
        val src = docIdToFile(documentId)
        val dst = File(src.parentFile, displayName)
        if (!src.renameTo(dst)) {
            throw IllegalStateException("Failed rename $src -> $dst")
        }
        return fileToDocId(dst)
    }

    override fun openDocument(
        documentId: String,
        mode: String,
        signal: CancellationSignal?,
    ): ParcelFileDescriptor {
        val file = docIdToFile(documentId)
        if (!file.exists()) throw FileNotFoundException(documentId)
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.parseMode(mode))
    }
}

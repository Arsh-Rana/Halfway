package app.fold.archiver

import android.content.Context
import android.net.Uri
import android.provider.DocumentsContract
import java.io.File

/**
 * Android Storage Access Framework (SAF) bridge backed strictly by ContentResolver +
 * DocumentsContract and ParcelFileDescriptor.detachFd(). Never requests MANAGE_EXTERNAL_STORAGE.
 */
class SafTreeHelper(
    private val context: Context,
    private val treeUri: Uri,
) {
    private val resolver = context.contentResolver

    companion object {
        fun openArchiveFd(context: Context, uri: Uri, mode: String = "rw"): Int {
            val pfd = context.contentResolver.openFileDescriptor(uri, mode) ?: return -1
            return pfd.detachFd()
        }

        @JvmStatic
        fun openArchiveFdFromUri(context: Context, uriStr: String, mode: String): Int {
            return openArchiveFd(context, Uri.parse(uriStr), mode)
        }

        @JvmStatic
        fun createFromUri(context: Context, uriStr: String): SafTreeHelper {
            return SafTreeHelper(context, Uri.parse(uriStr))
        }

        fun privateJournalDir(context: Context): File = File(context.filesDir, "journals")
        fun privateTempDir(context: Context): File = File(context.filesDir, "tmp")
    }

    private fun rootDocId(): String = DocumentsContract.getTreeDocumentId(treeUri)

    private fun findChild(parentDocId: String, displayName: String): Pair<String, String>? {
        val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
        val projection = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
        )
        resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
            while (cursor.moveToNext()) {
                val id = cursor.getString(0)
                val name = cursor.getString(1)
                val mime = cursor.getString(2) ?: ""
                if (name == displayName) {
                    return id to mime
                }
            }
        }
        return null
    }

    private fun ensureParentDir(segments: List<String>, createMissing: Boolean): String? {
        var curId = rootDocId()
        for (dirName in segments) {
            val existing = findChild(curId, dirName)
            curId = if (existing != null && existing.second == DocumentsContract.Document.MIME_TYPE_DIR) {
                existing.first
            } else if (createMissing) {
                val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, curId)
                val createdUri = DocumentsContract.createDocument(
                    resolver,
                    parentUri,
                    DocumentsContract.Document.MIME_TYPE_DIR,
                    dirName,
                ) ?: return null
                DocumentsContract.getDocumentId(createdUri)
            } else {
                return null
            }
        }
        return curId
    }

    private fun resolveDocumentUri(relPath: String): Uri? {
        val parts = relPath.trim('/').split('/').filter { it.isNotEmpty() }
        if (parts.isEmpty()) return null
        val parentId = ensureParentDir(parts.dropLast(1), createMissing = false) ?: return null
        val child = findChild(parentId, parts.last()) ?: return null
        return DocumentsContract.buildDocumentUriUsingTree(treeUri, child.first)
    }

    fun createOrOpenDocument(relPath: String, mimeType: String): Int {
        val parts = relPath.trim('/').split('/').filter { it.isNotEmpty() }
        if (parts.isEmpty()) return -1
        val parentId = ensureParentDir(parts.dropLast(1), createMissing = true) ?: return -1
        val existing = findChild(parentId, parts.last())
        val docUri = if (existing != null) {
            DocumentsContract.buildDocumentUriUsingTree(treeUri, existing.first)
        } else {
            val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, parentId)
            DocumentsContract.createDocument(resolver, parentUri, mimeType, parts.last()) ?: return -1
        }
        val pfd = resolver.openFileDescriptor(docUri, "rw") ?: return -1
        return pfd.detachFd()
    }

    fun openDocumentRead(relPath: String): Int {
        val docUri = resolveDocumentUri(relPath) ?: return -1
        val pfd = resolver.openFileDescriptor(docUri, "r") ?: return -1
        return pfd.detachFd()
    }

    fun documentExists(relPath: String): Boolean = resolveDocumentUri(relPath) != null

    fun deleteDocument(relPath: String): Boolean {
        val docUri = resolveDocumentUri(relPath) ?: return false
        return try {
            DocumentsContract.deleteDocument(resolver, docUri)
        } catch (_: Exception) {
            false
        }
    }

    fun renameDocument(srcRelPath: String, dstFilename: String): Boolean {
        val docUri = resolveDocumentUri(srcRelPath) ?: return false
        return try {
            DocumentsContract.renameDocument(resolver, docUri, dstFilename) != null
        } catch (_: Exception) {
            false
        }
    }

    fun listDocuments(): Array<String> {
        val out = mutableListOf<String>()
        fun walk(docId: String, prefix: String) {
            val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, docId)
            val projection = arrayOf(
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
            )
            resolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
                while (cursor.moveToNext()) {
                    val id = cursor.getString(0)
                    val name = cursor.getString(1)
                    val mime = cursor.getString(2) ?: ""
                    val rel = if (prefix.isEmpty()) name else "$prefix/$name"
                    if (mime == DocumentsContract.Document.MIME_TYPE_DIR) {
                        walk(id, rel)
                    } else {
                        out.add(rel)
                    }
                }
            }
        }
        walk(rootDocId(), "")
        return out.toTypedArray()
    }
}

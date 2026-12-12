package app.fold.archiver

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import java.lang.ref.WeakReference
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MainActivity : TauriActivity() {
    override val handleBackNavigation: Boolean = true

    private var pendingPickerLatch: CountDownLatch? = null
    @Volatile
    private var pendingPickerResult: String? = null

    private val openTreeLauncher =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
            if (uri != null) {
                try {
                    contentResolver.takePersistableUriPermission(
                        uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                    )
                } catch (_: SecurityException) {
                }
                pendingPickerResult = uri.toString()
            } else {
                pendingPickerResult = null
            }
            pendingPickerLatch?.countDown()
        }

    private val openDocumentLauncher =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                try {
                    contentResolver.takePersistableUriPermission(
                        uri,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                    )
                } catch (_: SecurityException) {
                }
                pendingPickerResult = uri.toString()
            } else {
                pendingPickerResult = null
            }
            pendingPickerLatch?.countDown()
        }

    companion object {
        @Volatile
        private var instanceRef: WeakReference<MainActivity>? = null

        @JvmStatic
        fun pickTreeUriBlocking(): String? {
            val act = instanceRef?.get() ?: return null
            val latch = CountDownLatch(1)
            act.pendingPickerResult = null
            act.pendingPickerLatch = latch
            act.runOnUiThread { act.openTreeLauncher.launch(null) }
            latch.await(180, TimeUnit.SECONDS)
            return act.pendingPickerResult
        }

        @JvmStatic
        fun pickDocumentUriBlocking(): String? {
            val act = instanceRef?.get() ?: return null
            val latch = CountDownLatch(1)
            act.pendingPickerResult = null
            act.pendingPickerLatch = latch
            act.runOnUiThread { act.openDocumentLauncher.launch(arrayOf("*/*")) }
            latch.await(180, TimeUnit.SECONDS)
            return act.pendingPickerResult
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        instanceRef = WeakReference(this)
        cleanupPreviousVersionData()
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        FoldForegroundService.attachAppContext(this)
        FoldForegroundService.ensureNotificationPermission(this)
        handleArchiveIntent(intent)
    }

    /**
     * One-time-per-version cleanup of leftover caches, update APKs, temp spools,
     * and stale journals from previous app versions.
     */
    private fun cleanupPreviousVersionData() {
        val prefs = getSharedPreferences("halfway_prefs", Context.MODE_PRIVATE)
        val currentVersion = "${BuildConfig.VERSION_NAME}-${BuildConfig.VERSION_CODE}"
        if (prefs.getString("last_cleaned_version", null) == currentVersion) {
            return
        }

        val dirsToClear = mutableListOf(
            cacheDir,
            File(filesDir, "tmp"),
            File(filesDir, "updates"),
            File(filesDir, "fold-updates"),
        )
        externalCacheDir?.let { dirsToClear.add(it) }
        if (!FoldForegroundService.isForegroundActive) {
            dirsToClear.add(File(filesDir, "journals"))
        }

        for (dir in dirsToClear) {
            if (dir.exists()) {
                dir.listFiles()?.forEach { child -> child.deleteRecursively() }
            }
        }
        filesDir.listFiles()?.forEach { file ->
            if (file.isFile && (file.name.endsWith(".apk") || file.name.endsWith(".tmp"))) {
                file.delete()
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            deleteSharedPreferences("fold_prefs")
        }

        prefs.edit().putString("last_cleaned_version", currentVersion).apply()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleArchiveIntent(intent)
    }

    private fun extractUriFromIntent(incoming: Intent?): Uri? {
        if (incoming == null) return null
        return when (incoming.action) {
            Intent.ACTION_VIEW -> incoming.data
            Intent.ACTION_SEND -> {
                val streamUri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    incoming.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    incoming.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri
                }
                streamUri ?: incoming.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
            }
            else -> null
        }
    }

    private fun queryDisplayName(uri: Uri): String {
        if (uri.scheme == "content") {
            try {
                contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                    if (c.moveToFirst()) {
                        val name = c.getString(0)
                        if (!name.isNullOrBlank()) return name
                    }
                }
            } catch (_: Exception) {
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/') ?: uri.toString()
    }

    private fun handleArchiveIntent(incoming: Intent?) {
        val uri = extractUriFromIntent(incoming) ?: return
        if (uri.scheme == "content" && incoming != null) {
            val modeFlags = incoming.flags and (
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            )
            if (modeFlags != 0) {
                try {
                    contentResolver.takePersistableUriPermission(uri, modeFlags)
                } catch (_: SecurityException) {
                    // Transient VIEW/SEND grants from browsers still work while activity/service runs.
                }
            }
        }
        FoldJni.nativeNotifyIncomingIntent(uri.toString(), queryDisplayName(uri))
    }
}

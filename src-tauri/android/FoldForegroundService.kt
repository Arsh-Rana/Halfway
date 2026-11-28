package app.fold.archiver

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor

/**
 * Android Foreground Service and SAF (Storage Access Framework) File Descriptor Bridge
 * Keeps long-running Space-saver extract/compress jobs alive when the app moves to background.
 */
class FoldForegroundService : Service() {
    companion object {
        const val CHANNEL_ID = "fold_archive_channel"
        const val NOTIF_ID = 1001
        const val EXTRA_TITLE = "title"
        const val EXTRA_PROGRESS = "progress"
    }

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Fold Archive Operations",
                NotificationManager.IMPORTANCE_LOW
            )
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(channel)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val title = intent?.getStringExtra(EXTRA_TITLE) ?: "Fold is processing archive..."
        val progressText = intent?.getStringExtra(EXTRA_PROGRESS) ?: "Space-saver engine active"

        val notification = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
                .setContentTitle(title)
                .setContentText(progressText)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setOngoing(true)
                .build()
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
                .setContentTitle(title)
                .setContentText(progressText)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .build()
        }

        startForeground(NOTIF_ID, notification)
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    /**
     * Opens a SAF URI in read-write mode so Rust Storage can ftruncate/fallocate
     * using the raw file descriptor (`dup()`ed before passing across JNI).
     * Note: On Android SAF providers that do not support `rwt`/`rw` truncation or
     * `fallocate(PUNCH_HOLE)`, Fold automatically disables Space-saver and falls back to Safe mode.
     */
    fun openSafDescriptor(uri: Uri): ParcelFileDescriptor? {
        return contentResolver.openFileDescriptor(uri, "rw")
    }
}

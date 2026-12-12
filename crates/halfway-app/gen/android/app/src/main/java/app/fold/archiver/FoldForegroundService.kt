package app.fold.archiver

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Android `dataSync` Foreground Service managing persistent notifications, Android 13+ notification
 * permissions, partial WakeLock scoped strictly to active writes, and media-removal pause hooks.
 */
class FoldForegroundService : Service() {
    companion object {
        const val CHANNEL_ID = "fold_archive_channel"
        const val NOTIF_ID = 1001
        const val REQ_POST_NOTIFICATIONS = 1002

        const val ACTION_ENSURE_FOREGROUND = "app.fold.archiver.action.ENSURE_FOREGROUND"
        const val ACTION_START_SAVED_JOB = "app.fold.archiver.action.START_SAVED_JOB"
        const val ACTION_PAUSE = "app.fold.archiver.action.PAUSE"
        const val ACTION_RESUME = "app.fold.archiver.action.RESUME"
        const val ACTION_CANCEL = "app.fold.archiver.action.CANCEL"

        const val EXTRA_ARCHIVE_NAME = "archive_name"

        private val workerExecutor = Executors.newSingleThreadExecutor()

        @Volatile
        var appContext: Context? = null
            private set

        @Volatile
        private var wakeLock: PowerManager.WakeLock? = null
        private val wakeLockMonitor = Any()

        @Volatile
        var isWakeLockHeld: Boolean = false
            private set

        val wakeLockAcquireCount = AtomicInteger(0)
        val wakeLockReleaseCount = AtomicInteger(0)

        @Volatile
        var isForegroundActive: Boolean = false
            private set

        @Volatile
        var currentState: String = "idle"
            private set

        @Volatile
        var currentArchiveName: String = "Archive"
            private set

        @Volatile
        var lastDone: Int = 0
            private set

        @Volatile
        var lastTotal: Int = 0
            private set

        @Volatile
        var lastBytesFreed: Long = 0L
            private set

        @Volatile
        var lastPauseReason: String? = null
            private set

        @Volatile
        var lastNotificationTitle: String = ""
            private set

        @Volatile
        var lastNotificationText: String = ""
            private set

        @Volatile
        private var lastNotifyAtMs: Long = 0L

        private val runningInService = AtomicBoolean(false)

        fun attachAppContext(context: Context) {
            val app = context.applicationContext
            appContext = app
            ensureChannel(app)
            FoldJni.nativeInitAndroidRuntime(
                app,
                app.filesDir.absolutePath,
                app.cacheDir.absolutePath,
            )
        }

        fun hasNotificationPermission(context: Context): Boolean {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
                return true
            }
            return ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS,
            ) == PackageManager.PERMISSION_GRANTED
        }

        fun ensureNotificationPermission(activity: Activity): Boolean {
            if (hasNotificationPermission(activity)) {
                return true
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                ActivityCompat.requestPermissions(
                    activity,
                    arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                    REQ_POST_NOTIFICATIONS,
                )
            }
            return false
        }

        fun ensureChannel(context: Context) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val manager = context.getSystemService(NotificationManager::class.java) ?: return
                val existing = manager.getNotificationChannel(CHANNEL_ID)
                if (existing == null) {
                    val channel = NotificationChannel(
                        CHANNEL_ID,
                        "Halfway Archive Operations",
                        NotificationManager.IMPORTANCE_LOW,
                    ).apply {
                        setShowBadge(false)
                        description = "Progress and pause/cancel controls for active Halfway archive jobs"
                    }
                    manager.createNotificationChannel(channel)
                }
            }
        }

        fun startForJob(context: Context, archiveName: String) {
            val app = context.applicationContext
            appContext = app
            currentArchiveName = archiveName
            currentState = "running"
            lastPauseReason = null
            lastDone = 0
            lastTotal = 0
            lastBytesFreed = 0L

            val intent = Intent(app, FoldForegroundService::class.java).apply {
                action = ACTION_ENSURE_FOREGROUND
                putExtra(EXTRA_ARCHIVE_NAME, archiveName)
            }
            ContextCompat.startForegroundService(app, intent)
        }

        fun startOrResumeHeadless(context: Context, action: String) {
            val app = context.applicationContext
            appContext = app
            val intent = Intent(app, FoldForegroundService::class.java).apply {
                this.action = action
            }
            ContextCompat.startForegroundService(app, intent)
        }

        @JvmStatic
        fun jniOnJobStarted(archiveName: String) {
            val ctx = appContext ?: return
            startForJob(ctx, archiveName)
        }

        @JvmStatic
        fun jniSetWakeLockActive(active: Boolean) {
            if (active) {
                val ctx = appContext ?: return
                acquireWriteWakeLock(ctx)
            } else {
                releaseWriteWakeLock()
            }
        }

        @JvmStatic
        fun jniOnProgress(done: Int, total: Int, bytesFreed: Long) {
            lastDone = done
            lastTotal = total
            lastBytesFreed = bytesFreed
            if (currentState != "paused") {
                currentState = "running"
            }
            val now = android.os.SystemClock.elapsedRealtime()
            val force = (total > 0 && done >= total) || now - lastNotifyAtMs >= 250L
            if (!force) return
            lastNotifyAtMs = now
            val ctx = appContext ?: return
            updatePostedNotification(ctx)
        }

        @JvmStatic
        fun jniOnJobPaused(reason: String, done: Int, total: Int, bytesFreed: Long) {
            releaseWriteWakeLock()
            currentState = "paused"
            lastPauseReason = reason.ifEmpty { "Paused" }
            lastDone = done
            lastTotal = total
            lastBytesFreed = bytesFreed
            val ctx = appContext ?: return
            updatePostedNotification(ctx)
        }

        @JvmStatic
        fun jniOnJobFinished(cancelled: Boolean) {
            releaseWriteWakeLock()
            currentState = if (cancelled) "cancelled" else "finished"
            runningInService.set(false)
            val ctx = appContext ?: return
            val stopIntent = Intent(ctx, FoldForegroundService::class.java).apply {
                action = ACTION_STOP_SERVICE_SILENT
            }
            try {
                ctx.startService(stopIntent)
            } catch (_: Exception) {
                val manager = ctx.getSystemService(NotificationManager::class.java)
                manager?.cancel(NOTIF_ID)
                isForegroundActive = false
            }
        }

        private const val ACTION_STOP_SERVICE_SILENT = "app.fold.archiver.action.STOP_SILENT"

        fun acquireWriteWakeLock(context: Context) {
            synchronized(wakeLockMonitor) {
                val lock = wakeLock ?: run {
                    val pm = context.applicationContext.getSystemService(PowerManager::class.java)
                        ?: return
                    pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Fold::ActiveWrite").apply {
                        setReferenceCounted(false)
                        wakeLock = this
                    }
                }
                if (!lock.isHeld) {
                    // 10-minute battery safety timeout while active writes run
                    lock.acquire(10 * 60 * 1000L)
                    wakeLockAcquireCount.incrementAndGet()
                }
                isWakeLockHeld = lock.isHeld
            }
        }

        fun releaseWriteWakeLock() {
            synchronized(wakeLockMonitor) {
                val lock = wakeLock
                if (lock != null && lock.isHeld) {
                    try {
                        lock.release()
                    } catch (_: RuntimeException) {
                    }
                    wakeLockReleaseCount.incrementAndGet()
                }
                isWakeLockHeld = false
            }
        }

        private fun formatHumanBytes(bytes: Long): String {
            if (bytes <= 0L) return "0 B"
            val kb = 1024.0
            val mb = kb * 1024.0
            val gb = mb * 1024.0
            val b = bytes.toDouble()
            return when {
                b >= gb -> String.format("%.2f GB", b / gb)
                b >= mb -> String.format("%.2f MB", b / mb)
                b >= kb -> String.format("%.1f KB", b / kb)
                else -> "$bytes B"
            }
        }

        private fun actionPendingIntent(context: Context, action: String, reqCode: Int): PendingIntent {
            val intent = Intent(context, FoldForegroundService::class.java).apply {
                this.action = action
            }
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                PendingIntent.getForegroundService(context, reqCode, intent, flags)
            } else {
                PendingIntent.getService(context, reqCode, intent, flags)
            }
        }

        fun buildNotification(context: Context): Notification {
            ensureChannel(context)
            val paused = currentState == "paused"
            val title = if (paused) {
                "Halfway paused · $currentArchiveName"
            } else {
                "Halfway · $currentArchiveName"
            }
            val progressLine = if (lastTotal > 0) {
                "$lastDone/$lastTotal files · ${formatHumanBytes(lastBytesFreed)} freed"
            } else {
                "Preparing archive job..."
            }
            val text = if (paused && !lastPauseReason.isNullOrBlank()) {
                "${lastPauseReason} ($progressLine)"
            } else {
                progressLine
            }

            lastNotificationTitle = title
            lastNotificationText = text

            val launchIntent = context.packageManager.getLaunchIntentForPackage(context.packageName)
                ?: Intent(context, MainActivity::class.java)
            val contentPi = PendingIntent.getActivity(
                context,
                0,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )

            val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                Notification.Builder(context, CHANNEL_ID)
            } else {
                @Suppress("DEPRECATION")
                Notification.Builder(context)
            }

            builder
                .setContentTitle(title)
                .setContentText(text)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentIntent(contentPi)
                .setOnlyAlertOnce(true)
                .setOngoing(true)
                .setProgress(lastTotal.coerceAtLeast(0), lastDone.coerceAtLeast(0), lastTotal <= 0)

            if (paused) {
                val resumeAction = Notification.Action.Builder(
                    android.R.drawable.ic_media_play,
                    "Resume",
                    actionPendingIntent(context, ACTION_RESUME, 101),
                ).build()
                builder.addAction(resumeAction)
            } else {
                val pauseAction = Notification.Action.Builder(
                    android.R.drawable.ic_media_pause,
                    "Pause",
                    actionPendingIntent(context, ACTION_PAUSE, 102),
                ).build()
                builder.addAction(pauseAction)
            }

            val cancelAction = Notification.Action.Builder(
                android.R.drawable.ic_menu_close_clear_cancel,
                "Cancel",
                actionPendingIntent(context, ACTION_CANCEL, 103),
            ).build()
            builder.addAction(cancelAction)

            return builder.build()
        }

        private fun updatePostedNotification(context: Context) {
            val notif = buildNotification(context)
            val manager = context.getSystemService(NotificationManager::class.java) ?: return
            manager.notify(NOTIF_ID, notif)
        }
    }

    private val mediaReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            val action = intent?.action ?: return
            if (action == Intent.ACTION_MEDIA_REMOVED ||
                action == Intent.ACTION_MEDIA_EJECT ||
                action == Intent.ACTION_MEDIA_UNMOUNTED ||
                action == Intent.ACTION_MEDIA_BAD_REMOVAL
            ) {
                releaseWriteWakeLock()
                if (currentState == "running") {
                    currentState = "paused"
                    lastPauseReason = "SD card removed — paused safely"
                    FoldJni.nativePauseJob("SD card removed — paused safely")
                    updatePostedNotification(this@FoldForegroundService)
                }
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        attachAppContext(this)
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_MEDIA_REMOVED)
            addAction(Intent.ACTION_MEDIA_EJECT)
            addAction(Intent.ACTION_MEDIA_UNMOUNTED)
            addAction(Intent.ACTION_MEDIA_BAD_REMOVAL)
            addDataScheme("file")
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            registerReceiver(mediaReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            registerReceiver(mediaReceiver, filter)
        }
    }

    private fun enterDataSyncForeground() {
        val notif = buildNotification(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIF_ID, notif)
        }
        isForegroundActive = true
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Always satisfy startForeground contract first on Android O+
        enterDataSyncForeground()

        val action = intent?.action
        when (action) {
            ACTION_ENSURE_FOREGROUND -> {
                intent.getStringExtra(EXTRA_ARCHIVE_NAME)?.let { name ->
                    if (name.isNotBlank()) currentArchiveName = name
                }
                updatePostedNotification(this)
            }
            ACTION_PAUSE -> {
                releaseWriteWakeLock()
                currentState = "paused"
                lastPauseReason = "Paused by user"
                FoldJni.nativePauseJob("Paused by user")
                updatePostedNotification(this)
            }
            ACTION_RESUME, ACTION_START_SAVED_JOB -> {
                currentState = "running"
                lastPauseReason = null
                updatePostedNotification(this)
                if (runningInService.compareAndSet(false, true)) {
                    workerExecutor.execute {
                        try {
                            FoldJni.nativeResumeActiveJob()
                        } finally {
                            runningInService.set(false)
                            releaseWriteWakeLock()
                        }
                    }
                }
            }
            ACTION_CANCEL -> {
                releaseWriteWakeLock()
                currentState = "cancelled"
                FoldJni.nativeCancelJob()
                runningInService.set(false)
                stopForeground(STOP_FOREGROUND_REMOVE)
                isForegroundActive = false
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_STOP_SERVICE_SILENT -> {
                releaseWriteWakeLock()
                runningInService.set(false)
                stopForeground(STOP_FOREGROUND_REMOVE)
                isForegroundActive = false
                stopSelf()
                return START_NOT_STICKY
            }
            null -> {
                // OS restarted service after LMK kill: keep journal intact and surface paused Resume notification
                releaseWriteWakeLock()
                currentState = "paused"
                lastPauseReason = "Job interrupted by system; tap Resume"
                updatePostedNotification(this)
            }
        }
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Stop background work and release wake locks immediately when the user closes the app.
        releaseWriteWakeLock()
        currentState = "paused"
        lastPauseReason = "Stopped when app closed"
        FoldJni.nativePauseJob("Stopped when app closed")
        runningInService.set(false)
        stopForeground(STOP_FOREGROUND_REMOVE)
        isForegroundActive = false
        stopSelf()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        releaseWriteWakeLock()
        isForegroundActive = false
        try {
            unregisterReceiver(mediaReceiver)
        } catch (_: Exception) {
        }
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null
}

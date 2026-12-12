package app.fold.archiver

import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.ParcelFileDescriptor
import android.os.Process
import android.provider.DocumentsContract
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.zip.CRC32

@RunWith(AndroidJUnit4::class)
class FoldStorageInstrumentedTest {
    private lateinit var context: Context

    @Before
    fun setUp() {
        context = InstrumentationRegistry.getInstrumentation().targetContext
        MockSafDocumentsProvider.resetSimulation()
        File(context.cacheDir, "mock_saf").deleteRecursively()
        File(context.filesDir, "active-job.json").delete()
        SafTreeHelper.privateJournalDir(context).deleteRecursively()
        SafTreeHelper.privateTempDir(context).deleteRecursively()
        FoldForegroundService.attachAppContext(context)
        FoldForegroundService.releaseWriteWakeLock()
    }

    private fun buildMinimalStoredZip(entries: List<Pair<String, ByteArray>>): ByteArray {
        val out = ByteArrayOutputStream()
        val cd = ByteArrayOutputStream()
        var offset = 0
        for ((name, data) in entries) {
            val nameBytes = name.toByteArray(Charsets.UTF_8)
            val crc = CRC32().apply { update(data) }.value
            fun le16(v: Int): ByteArray = byteArrayOf((v and 0xFF).toByte(), ((v shr 8) and 0xFF).toByte())
            fun le32(v: Long): ByteArray = byteArrayOf(
                (v and 0xFF).toByte(),
                ((v shr 8) and 0xFF).toByte(),
                ((v shr 16) and 0xFF).toByte(),
                ((v shr 24) and 0xFF).toByte(),
            )
            // Local file header (30 + name len)
            out.write(byteArrayOf(0x50, 0x4B, 0x03, 0x04))
            out.write(le16(20))
            out.write(le16(0x0800)) // UTF-8
            out.write(le16(0)) // stored
            out.write(le16(0))
            out.write(le16(0))
            out.write(le32(crc))
            out.write(le32(data.size.toLong()))
            out.write(le32(data.size.toLong()))
            out.write(le16(nameBytes.size))
            out.write(le16(0))
            out.write(nameBytes)
            out.write(data)

            // Central directory entry
            cd.write(byteArrayOf(0x50, 0x4B, 0x01, 0x02))
            cd.write(le16(20))
            cd.write(le16(20))
            cd.write(le16(0x0800))
            cd.write(le16(0))
            cd.write(le16(0))
            cd.write(le16(0))
            cd.write(le32(crc))
            cd.write(le32(data.size.toLong()))
            cd.write(le32(data.size.toLong()))
            cd.write(le16(nameBytes.size))
            cd.write(le16(0))
            cd.write(le16(0))
            cd.write(le16(0))
            cd.write(le16(0))
            cd.write(le32(0))
            cd.write(le32(offset.toLong()))
            cd.write(nameBytes)

            offset += 30 + nameBytes.size + data.size
        }
        val cdBytes = cd.toByteArray()
        val cdOffset = offset
        out.write(cdBytes)
        // EOCD
        out.write(byteArrayOf(0x50, 0x4B, 0x05, 0x06))
        out.write(byteArrayOf(0, 0, 0, 0))
        val count = entries.size
        out.write(byteArrayOf((count and 0xFF).toByte(), (count shr 8).toByte()))
        out.write(byteArrayOf((count and 0xFF).toByte(), (count shr 8).toByte()))
        out.write(byteArrayOf(
            (cdBytes.size and 0xFF).toByte(),
            ((cdBytes.size shr 8) and 0xFF).toByte(),
            ((cdBytes.size shr 16) and 0xFF).toByte(),
            ((cdBytes.size shr 24) and 0xFF).toByte(),
        ))
        out.write(byteArrayOf(
            (cdOffset and 0xFF).toByte(),
            ((cdOffset shr 8) and 0xFF).toByte(),
            ((cdOffset shr 16) and 0xFF).toByte(),
            ((cdOffset shr 24) and 0xFF).toByte(),
        ))
        out.write(byteArrayOf(0, 0))
        return out.toByteArray()
    }

    @Test
    fun testTruncateOnDetachedSafFd() {
        val targetFile = File(context.cacheDir, "fd-truncate-test.bin").apply {
            parentFile?.mkdirs()
            writeBytes(ByteArray(0))
        }
        val pfd = ParcelFileDescriptor.open(targetFile, ParcelFileDescriptor.MODE_READ_WRITE)
        val fd = pfd.detachFd()
        val payload = "Fold SAF fd truncate verification payload!".toByteArray()

        val ok = FoldJni.nativeFdTruncateAndVerify(fd, payload, 12L)
        assertTrue("nativeFdTruncateAndVerify must succeed via ftruncate + fsync", ok)
        assertEquals(12L, targetFile.length())
        assertEquals("Fold SAF fd ", targetFile.readText())
    }

    @Test
    fun testProbeOnRealStorageAndNonTruncatablePipe() {
        // 1. Real writable file on Android storage (ftruncate + fstatvfs)
        val probeFile = File(context.filesDir, "probe-real.tmp").apply { writeBytes(ByteArray(0)) }
        val realFd = ParcelFileDescriptor.open(probeFile, ParcelFileDescriptor.MODE_READ_WRITE).detachFd()
        val realJson = JSONObject(FoldJni.nativeProbeFd(realFd, 4L * 1024L * 1024L))
        // Note: on emulator /data tiny 4MiB reclaim vs OS noise may vary, but free_before > 0
        assertTrue(realJson.getLong("free_before") > 0L)
        probeFile.delete()

        // 2. Non-truncatable pipe fd simulating cloud/virtual SAF provider -> must fall back cleanly
        val pipe = ParcelFileDescriptor.createPipe()
        pipe[0].close()
        val pipeWriteFd = pipe[1].detachFd()
        val pipeJson = JSONObject(FoldJni.nativeProbeFd(pipeWriteFd, 64L * 1024L))
        assertFalse("Non-truncatable pipe must disable Space-saver", pipeJson.getBoolean("supported"))
        assertTrue(
            "Fallback reason must be non-empty",
            pipeJson.getString("reason").isNotEmpty()
        )
    }

    @Test
    fun testSafOutputPartRenameAndFallbackAndPrivateJournal() {
        val zipBytes = buildMinimalStoredZip(
            listOf(
                "sub/hello.txt" to "hello from fold saf!".toByteArray(),
                "readme.txt" to "second entry verified".toByteArray(),
            )
        )

        // --- Case A: SAF provider supports renameDocument ---
        val zipA = File(context.cacheDir, "test_rename.zip").apply { writeBytes(zipBytes) }
        val archiveFdA = ParcelFileDescriptor.open(zipA, ParcelFileDescriptor.MODE_READ_WRITE).detachFd()
        val treeA = DocumentsContract.buildTreeDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            MockSafDocumentsProvider.ROOT_RENAME_OK,
        )
        val helperA = SafTreeHelper(context, treeA)
        val resA = JSONObject(
            FoldJni.nativeTestSafExtract(
                archiveFdA,
                helperA,
                context.filesDir.absolutePath,
                "test_rename.zip",
                "SpaceSaver",
            )
        )
        assertFalse("Unexpected error: $resA", resA.has("error"))
        assertEquals(2, resA.getInt("extracted_count"))
        assertFalse(resA.getBoolean("used_rename_fallback"))
        val rootDirA = MockSafDocumentsProvider.rootBaseDir(context, MockSafDocumentsProvider.ROOT_RENAME_OK)
        assertEquals("hello from fold saf!", File(rootDirA, "sub/hello.txt").readText())
        assertEquals("second entry verified", File(rootDirA, "readme.txt").readText())
        assertFalse("Journal must live in filesDir, never SAF tree", File(rootDirA, "test_rename.fold-journal").exists())
        assertTrue(File(resA.getString("journal_path")).exists())

        // --- Case B: SAF provider rejects renameDocument (cloud/SD fallback) ---
        val zipB = File(context.cacheDir, "test_fallback.zip").apply { writeBytes(zipBytes) }
        val archiveFdB = ParcelFileDescriptor.open(zipB, ParcelFileDescriptor.MODE_READ_WRITE).detachFd()
        val treeB = DocumentsContract.buildTreeDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            MockSafDocumentsProvider.ROOT_NO_RENAME,
        )
        val helperB = SafTreeHelper(context, treeB)
        val resB = JSONObject(
            FoldJni.nativeTestSafExtract(
                archiveFdB,
                helperB,
                context.filesDir.absolutePath,
                "test_fallback.zip",
                "Safe",
            )
        )
        assertFalse("Unexpected error: $resB", resB.has("error"))
        assertEquals(2, resB.getInt("extracted_count"))
        assertTrue("Must record rename fallback usage", resB.getBoolean("used_rename_fallback"))
        assertTrue(resB.optString("rename_fallback_reason").isNotEmpty())
        val rootDirB = MockSafDocumentsProvider.rootBaseDir(context, MockSafDocumentsProvider.ROOT_NO_RENAME)
        assertEquals("hello from fold saf!", File(rootDirB, "sub/hello.txt").readText())
        assertFalse("No orphan .part file after fallback", File(rootDirB, "sub/hello.txt.part").exists())
    }

    @Test
    fun testJournalSurvivesRealProcessKill() {
        val journalFile = File(SafTreeHelper.privateJournalDir(context), "kill-test.fold-journal")
        journalFile.parentFile?.mkdirs()

        val boundLatch = CountDownLatch(1)
        val checkpointLatch = CountDownLatch(1)
        val deathLatch = CountDownLatch(1)
        var workerPid = -1
        var writeStatus = -1
        var serviceBinder: IBinder? = null

        val conn = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                serviceBinder = service
                service?.linkToDeath({ deathLatch.countDown() }, 0)
                boundLatch.countDown()
            }

            override fun onServiceDisconnected(name: ComponentName?) {}
        }

        val intent = Intent(context, JournalKillTestService::class.java)
        assertTrue(context.bindService(intent, conn, Context.BIND_AUTO_CREATE))
        assertTrue("Timed out binding :killtest service", boundLatch.await(10, TimeUnit.SECONDS))

        val replyMessenger = Messenger(object : Handler(Looper.getMainLooper()) {
            override fun handleMessage(msg: Message) {
                workerPid = msg.data.getInt(JournalKillTestService.EXTRA_PID)
                writeStatus = msg.data.getInt(JournalKillTestService.EXTRA_STATUS)
                checkpointLatch.countDown()
            }
        })

        val sendMsg = Message.obtain(null, JournalKillTestService.MSG_WRITE_CHECKPOINT).apply {
            replyTo = replyMessenger
            data = Bundle().apply {
                putString(JournalKillTestService.EXTRA_JOURNAL_PATH, journalFile.absolutePath)
            }
        }
        Messenger(serviceBinder).send(sendMsg)
        assertTrue("Timed out waiting for journal checkpoint", checkpointLatch.await(10, TimeUnit.SECONDS))
        assertEquals(1, writeStatus)
        assertTrue("Worker PID must differ from test PID", workerPid > 0 && workerPid != Process.myPid())

        // Kill the worker OS process with SIGKILL and wait for Binder death notification
        Process.killProcess(workerPid)
        assertTrue("Worker process did not die after SIGKILL", deathLatch.await(10, TimeUnit.SECONDS))
        try {
            context.unbindService(conn)
        } catch (_: Exception) {
        }

        // Inspect journal from the surviving process
        val reportJson = JSONObject(FoldJni.nativeJournalInspectInProgress(journalFile.absolutePath))
        assertFalse("Unexpected error: $reportJson", reportJson.has("error"))
        assertEquals("extract", reportJson.getString("direction"))
        val completed = reportJson.getJSONArray("completed_items")
        val remaining = reportJson.getJSONArray("remaining_items")
        assertEquals(1, completed.length())
        assertEquals("keep.txt", completed.getString(0))
        assertEquals(1, remaining.length())
        assertEquals("pending.txt", remaining.getString(0))
    }

    @Test
    fun testForegroundServiceDataSyncNotificationAndPauseCancel() {
        FoldForegroundService.startForJob(context, "bundle.zip")
        val deadline = System.currentTimeMillis() + 5000L
        while (!FoldForegroundService.isForegroundActive && System.currentTimeMillis() < deadline) {
            Thread.sleep(25)
        }
        assertTrue("Foreground service must start", FoldForegroundService.isForegroundActive)

        // Advance progress past throttle window and inspect active Notification
        Thread.sleep(300)
        FoldForegroundService.jniOnProgress(3, 10, 4096L)
        assertTrue(FoldForegroundService.lastNotificationTitle.contains("bundle.zip"))
        assertTrue(FoldForegroundService.lastNotificationText.contains("3/10 files"))
        assertTrue(FoldForegroundService.lastNotificationText.contains("4.0 KB freed"))

        val notif = FoldForegroundService.buildNotification(context)
        val actionTitles = notif.actions.map { it.title.toString() }
        assertTrue("Expected Pause action in $actionTitles", actionTitles.contains("Pause"))
        assertTrue("Expected Cancel action in $actionTitles", actionTitles.contains("Cancel"))

        // Pause via service intent -> notification switches to Resume + Cancel and releases wake lock
        val pauseIntent = Intent(context, FoldForegroundService::class.java).apply {
            action = FoldForegroundService.ACTION_PAUSE
        }
        context.startService(pauseIntent)
        val pauseDeadline = System.currentTimeMillis() + 5000L
        while (FoldForegroundService.currentState != "paused" && System.currentTimeMillis() < pauseDeadline) {
            Thread.sleep(25)
        }
        assertEquals("paused", FoldForegroundService.currentState)
        assertFalse("WakeLock must be released on pause", FoldForegroundService.isWakeLockHeld)
        val pausedNotif = FoldForegroundService.buildNotification(context)
        val pausedActions = pausedNotif.actions.map { it.title.toString() }
        assertTrue("Expected Resume action in $pausedActions", pausedActions.contains("Resume"))
        assertTrue("Expected Cancel action in $pausedActions", pausedActions.contains("Cancel"))

        // Cancel via service intent -> removes foreground service & notification
        val cancelIntent = Intent(context, FoldForegroundService::class.java).apply {
            action = FoldForegroundService.ACTION_CANCEL
        }
        context.startService(cancelIntent)
        val cancelDeadline = System.currentTimeMillis() + 5000L
        while (FoldForegroundService.isForegroundActive && System.currentTimeMillis() < cancelDeadline) {
            Thread.sleep(25)
        }
        assertFalse("Foreground service must stop on cancel", FoldForegroundService.isForegroundActive)
        assertFalse("WakeLock must be released on cancel", FoldForegroundService.isWakeLockHeld)
    }

    @Test
    fun testWakeLockHeldOnlyDuringActiveWritesAndReleasedOnFinish() {
        assertFalse("WakeLock must not be held while idle", FoldForegroundService.isWakeLockHeld)
        val acquiresBefore = FoldForegroundService.wakeLockAcquireCount.get()
        val releasesBefore = FoldForegroundService.wakeLockReleaseCount.get()

        val zipBytes = buildMinimalStoredZip(
            listOf(
                "a.txt" to "alpha-payload".toByteArray(),
                "b.txt" to "beta-payload".toByteArray(),
            )
        )
        val zipFile = File(context.cacheDir, "wakelock_test.zip").apply { writeBytes(zipBytes) }
        val outDir = File(context.cacheDir, "wakelock_out").apply {
            deleteRecursively()
            mkdirs()
        }

        val res = JSONObject(
            FoldJni.nativeRunExtractJob(zipFile.absolutePath, outDir.absolutePath, "SpaceSaver")
        )
        assertFalse("Unexpected error: $res", res.has("error"))
        assertEquals(2, res.getInt("extracted_count"))
        assertTrue(
            "WakeLock must be acquired while actively writing",
            FoldForegroundService.wakeLockAcquireCount.get() > acquiresBefore
        )
        assertTrue(
            "WakeLock must be released when finished",
            FoldForegroundService.wakeLockReleaseCount.get() > releasesBefore
        )
        assertFalse("WakeLock must not remain held after finish", FoldForegroundService.isWakeLockHeld)
    }

    @Test
    fun testPermissionRevokedMidJobPausesSafelyAndResumesWithoutDataLoss() {
        val zipBytes = buildMinimalStoredZip(
            listOf(
                "one.txt" to "first verified payload".toByteArray(),
                "two.txt" to "second payload surviving revoke".toByteArray(),
                "three.txt" to "third payload surviving revoke".toByteArray(),
            )
        )
        val zipFile = File(context.cacheDir, "revoke_saf.zip").apply { writeBytes(zipBytes) }
        val origLen = zipFile.length()
        val treeUri = DocumentsContract.buildTreeDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            MockSafDocumentsProvider.ROOT_RENAME_OK,
        )

        // Revoke SAF permission after 1st output document is created
        MockSafDocumentsProvider.revokeAccessAfterCreates = 1

        val firstRes = JSONObject(
            FoldJni.nativeRunExtractJob(zipFile.absolutePath, treeUri.toString(), "SpaceSaver")
        )
        assertTrue("Expected safe pause instead of crash", firstRes.optBoolean("cancelled"))
        assertFalse("WakeLock must be released on safe pause", FoldForegroundService.isWakeLockHeld)

        // Verified entry 0 may already be committed/truncated, but un-extracted entries remain intact
        // (127 bytes == one.txt [59B] + two.txt [68B]); un-extracted entries are NEVER truncated blindly.
        assertTrue(
            "Archive must still retain unextracted entries (len=${zipFile.length()}, orig=$origLen)",
            zipFile.length() >= 127L && zipFile.length() <= origLen
        )

        // Recovery check reads app-private journal + active-job.json with RecoveryReport text
        val recStr = FoldJni.nativeReadStartupRecovery()
        assertTrue("Startup recovery JSON must exist: $recStr", recStr != "null")
        val recJson = JSONObject(recStr)
        assertEquals(1, recJson.getInt("completed_count"))
        assertEquals(2, recJson.getInt("remaining_count"))
        assertTrue(recJson.getJSONObject("report").getString("plain_language_summary").isNotEmpty())
        assertTrue(recJson.optString("pause_reason").isNotEmpty())

        // Restore permission and resume cleanly via FoldJni.nativeResumeActiveJob
        MockSafDocumentsProvider.resetSimulation()
        val resumeRes = JSONObject(FoldJni.nativeResumeActiveJob())
        assertFalse("Unexpected resume error: $resumeRes", resumeRes.has("error"))
        assertFalse(resumeRes.optBoolean("cancelled"))

        val rootDir = MockSafDocumentsProvider.rootBaseDir(context, MockSafDocumentsProvider.ROOT_RENAME_OK)
        assertEquals("first verified payload", File(rootDir, "one.txt").readText())
        assertEquals("second payload surviving revoke", File(rootDir, "two.txt").readText())
        assertEquals("third payload surviving revoke", File(rootDir, "three.txt").readText())
        assertEquals("null", FoldJni.nativeReadStartupRecovery())
    }

    private fun buildMinimalTarGz(entryName: String, payload: ByteArray): ByteArray {
        val tarOut = ByteArrayOutputStream()
        val header = ByteArray(512)
        val nameBytes = entryName.toByteArray(Charsets.UTF_8)
        System.arraycopy(nameBytes, 0, header, 0, nameBytes.size)
        // mode, uid, gid
        System.arraycopy("0000644\u0000".toByteArray(), 0, header, 100, 8)
        System.arraycopy("0000000\u0000".toByteArray(), 0, header, 108, 8)
        System.arraycopy("0000000\u0000".toByteArray(), 0, header, 116, 8)
        // size in octal (11 digits + NUL)
        val sizeOct = String.format("%011o\u0000", payload.size).toByteArray()
        System.arraycopy(sizeOct, 0, header, 124, 12)
        // mtime
        System.arraycopy("00000000000\u0000".toByteArray(), 0, header, 136, 12)
        // checksum placeholder spaces
        for (i in 148 until 156) header[i] = ' '.code.toByte()
        header[156] = '0'.code.toByte() // regular file
        val cksum = header.sumOf { it.toInt() and 0xFF }
        val cksumBytes = String.format("%06o\u0000 ", cksum).toByteArray()
        System.arraycopy(cksumBytes, 0, header, 148, 8)
        tarOut.write(header)
        tarOut.write(payload)
        val pad = (512 - (payload.size % 512)) % 512
        if (pad > 0) tarOut.write(ByteArray(pad))
        tarOut.write(ByteArray(1024)) // EOF blocks

        val gzOut = ByteArrayOutputStream()
        java.util.zip.GZIPOutputStream(gzOut).use { it.write(tarOut.toByteArray()) }
        return gzOut.toByteArray()
    }

    @Test
    fun testIncomingContentUriMagicBytesIgnoreExtensionAndDirectFd() {
        val rootDir = MockSafDocumentsProvider.rootBaseDir(context, MockSafDocumentsProvider.ROOT_RENAME_OK)
        rootDir.mkdirs()

        // 1. Real ZIP disguised with .jpg extension -> must detect "Zip" via magic bytes and use direct fd
        val zipBytes = buildMinimalStoredZip(listOf("hello.txt" to "magic byte zip!".toByteArray()))
        File(rootDir, "spoofed.jpg").writeBytes(zipBytes)
        val zipDocUri = DocumentsContract.buildDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            "${MockSafDocumentsProvider.ROOT_RENAME_OK}/spoofed.jpg",
        )
        val zipRes = JSONObject(FoldJni.nativeInspectIncomingUri(zipDocUri.toString()))
        assertFalse("Unexpected zip inspect error: $zipRes", zipRes.has("error"))
        assertEquals("Zip", zipRes.getString("format"))
        assertTrue("Expected direct fd without copy", zipRes.getBoolean("used_direct_fd"))
        assertFalse("Must not copy seekable content:// fd", zipRes.getBoolean("spooled_copy"))
        assertEquals(1, zipRes.getInt("entries_count"))

        // 2. Real .tar.gz disguised with .dat extension -> must detect "TarGz" via magic bytes directly on fd
        val tarGzBytes = buildMinimalTarGz("note.txt", "magic byte targz!".toByteArray())
        File(rootDir, "payload.dat").writeBytes(tarGzBytes)
        val tarDocUri = DocumentsContract.buildDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            "${MockSafDocumentsProvider.ROOT_RENAME_OK}/payload.dat",
        )
        val tarRes = JSONObject(FoldJni.nativeInspectIncomingUri(tarDocUri.toString()))
        assertFalse("Unexpected tar.gz inspect error: $tarRes", tarRes.has("error"))
        assertEquals("TarGz", tarRes.getString("format"))
        assertTrue(tarRes.getBoolean("used_direct_fd"))
        assertFalse(tarRes.getBoolean("spooled_copy"))
        assertEquals(1, tarRes.getInt("entries_count"))
    }

    @Test
    fun testRejectUnknownAndHostileArchivesViaContentUriAndIsolatedService() {
        val rootDir = MockSafDocumentsProvider.rootBaseDir(context, MockSafDocumentsProvider.ROOT_RENAME_OK)
        rootDir.mkdirs()

        // 1. Unknown binary (PNG header) named .zip -> must reject clearly, never trust extension
        val fakeZipBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4)
        File(rootDir, "not_actually_a_zip.zip").writeBytes(fakeZipBytes)
        val fakeUri = DocumentsContract.buildDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            "${MockSafDocumentsProvider.ROOT_RENAME_OK}/not_actually_a_zip.zip",
        )
        val fakeRes = JSONObject(FoldJni.nativeInspectIncomingUri(fakeUri.toString()))
        assertTrue("Unknown format must be rejected: $fakeRes", fakeRes.has("error"))
        assertTrue(fakeRes.getString("error").contains("Unsupported or unknown"))

        // 2. Hostile zip-slip path traversal (`../../evil.txt`) inside valid ZIP -> rejected
        val hostileZip = buildMinimalStoredZip(listOf("../../evil.txt" to "pwn".toByteArray()))
        File(rootDir, "hostile_traversal.zip").writeBytes(hostileZip)
        val hostileUri = DocumentsContract.buildDocumentUri(
            MockSafDocumentsProvider.AUTHORITY,
            "${MockSafDocumentsProvider.ROOT_RENAME_OK}/hostile_traversal.zip",
        )
        val hostileRes = JSONObject(FoldJni.nativeInspectIncomingUri(hostileUri.toString()))
        assertTrue("Zip-slip archive must be rejected: $hostileRes", hostileRes.has("error"))

        // 3. IsolatedParserService must be registered with android:isolatedProcess="true"
        val svcInfo = context.packageManager.getServiceInfo(
            ComponentName(context, IsolatedParserService::class.java),
            PackageManager.GET_META_DATA,
        )
        assertTrue(
            "IsolatedParserService must declare FLAG_ISOLATED_PROCESS",
            (svcInfo.flags and ServiceInfo.FLAG_ISOLATED_PROCESS) != 0
        )
    }
}

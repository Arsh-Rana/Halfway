package app.fold.archiver

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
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
        File(context.cacheDir, "mock_saf").deleteRecursively()
        SafTreeHelper.privateJournalDir(context).deleteRecursively()
        SafTreeHelper.privateTempDir(context).deleteRecursively()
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
}

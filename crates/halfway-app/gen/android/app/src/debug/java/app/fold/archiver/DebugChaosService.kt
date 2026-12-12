package app.fold.archiver

import android.app.Service
import android.content.Intent
import android.os.IBinder
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors
import java.util.zip.CRC32

/**
 * Debug-only service for testing real `adb shell am force-stop` and `adb shell am kill`
 * interruptions against an active FoldForegroundService + Rust SpaceSaver extraction job.
 * Not included in release APKs.
 */
class DebugChaosService : Service() {
    companion object {
        const val ACTION_START = "app.fold.archiver.debug.CHAOS_START"
        const val ACTION_RESUME = "app.fold.archiver.debug.CHAOS_RESUME"
        const val ACTION_VERIFY = "app.fold.archiver.debug.CHAOS_VERIFY"
        const val EXTRA_FILE_COUNT = "file_count"
        const val EXTRA_PAYLOAD_BYTES = "payload_bytes"
    }

    private val executor = Executors.newSingleThreadExecutor()

    private fun chaosDir(): File = File(filesDir, "chaos").apply { mkdirs() }

    private fun buildChaosZip(file: File, count: Int, payloadBytes: Int) {
        val out = ByteArrayOutputStream()
        val cd = ByteArrayOutputStream()
        var offset = 0
        fun le16(v: Int): ByteArray = byteArrayOf((v and 0xFF).toByte(), ((v shr 8) and 0xFF).toByte())
        fun le32(v: Long): ByteArray = byteArrayOf(
            (v and 0xFF).toByte(),
            ((v shr 8) and 0xFF).toByte(),
            ((v shr 16) and 0xFF).toByte(),
            ((v shr 24) and 0xFF).toByte(),
        )
        for (i in 0 until count) {
            val name = "item_%03d.bin".format(i)
            val data = ByteArray(payloadBytes) { idx -> ((i * 31 + idx * 17) and 0xFF).toByte() }
            val nameBytes = name.toByteArray(Charsets.UTF_8)
            val crc = CRC32().apply { update(data) }.value

            out.write(byteArrayOf(0x50, 0x4B, 0x03, 0x04))
            out.write(le16(20))
            out.write(le16(0x0800))
            out.write(le16(0))
            out.write(le16(0))
            out.write(le16(0))
            out.write(le32(crc))
            out.write(le32(data.size.toLong()))
            out.write(le32(data.size.toLong()))
            out.write(le16(nameBytes.size))
            out.write(le16(0))
            out.write(nameBytes)
            out.write(data)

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
        out.write(cdBytes)
        out.write(byteArrayOf(0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0))
        out.write(le16(count))
        out.write(le16(count))
        out.write(le32(cdBytes.size.toLong()))
        out.write(le32(offset.toLong()))
        out.write(byteArrayOf(0, 0))
        file.writeBytes(out.toByteArray())
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        FoldForegroundService.attachAppContext(this)
        val action = intent?.action ?: return START_NOT_STICKY
        val count = intent.getIntExtra(EXTRA_FILE_COUNT, 120)
        val payloadBytes = intent.getIntExtra(EXTRA_PAYLOAD_BYTES, 32 * 1024)

        when (action) {
            ACTION_START -> {
                val base = chaosDir()
                val zipFile = File(base, "chaos.zip")
                val outDir = File(base, "out").apply {
                    deleteRecursively()
                    mkdirs()
                }
                File(filesDir, "active-job.json").delete()
                File(filesDir, "journals").deleteRecursively()
                File(base, "status.txt").writeText("RUNNING")
                buildChaosZip(zipFile, count, payloadBytes)

                FoldForegroundService.startForJob(this, zipFile.name)
                executor.execute {
                    val res = FoldJni.nativeRunExtractJob(
                        zipFile.absolutePath,
                        outDir.absolutePath,
                        "SpaceSaver",
                    )
                    File(base, "last_result.json").writeText(res)
                    File(base, "status.txt").writeText("DONE")
                    stopSelf(startId)
                }
            }
            ACTION_RESUME -> {
                val base = chaosDir()
                val recJson = FoldJni.nativeReadStartupRecovery()
                File(base, "recovery.json").writeText(recJson)
                File(base, "status.txt").writeText("RESUMING")
                FoldForegroundService.startOrResumeHeadless(this, FoldForegroundService.ACTION_RESUME)
                executor.execute {
                    // Wait briefly for FoldForegroundService worker thread to complete resume
                    val deadline = System.currentTimeMillis() + 30_000L
                    while (System.currentTimeMillis() < deadline) {
                        if (!File(filesDir, "active-job.json").exists() &&
                            FoldForegroundService.currentState != "running"
                        ) {
                            break
                        }
                        Thread.sleep(100)
                    }
                    File(base, "status.txt").writeText("RESUMED_DONE")
                    stopSelf(startId)
                }
            }
            ACTION_VERIFY -> {
                val base = chaosDir()
                val outDir = File(base, "out")
                var okCount = 0
                val errors = mutableListOf<String>()
                for (i in 0 until count) {
                    val f = File(outDir, "item_%03d.bin".format(i))
                    if (!f.isFile || f.length() != payloadBytes.toLong()) {
                        errors.add("missing_or_size:${f.name}")
                        continue
                    }
                    val bytes = f.readBytes()
                    var match = true
                    for (idx in bytes.indices) {
                        if (bytes[idx] != ((i * 31 + idx * 17) and 0xFF).toByte()) {
                            match = false
                            break
                        }
                    }
                    if (!match) {
                        errors.add("corrupt:${f.name}")
                    } else {
                        okCount++
                    }
                }
                val recoveryAfter = FoldJni.nativeReadStartupRecovery()
                val msg = if (okCount == count && errors.isEmpty() && recoveryAfter == "null") {
                    "PASS:$okCount/$count"
                } else {
                    "FAIL:ok=$okCount/$count;errors=${errors.take(3)};rec=$recoveryAfter"
                }
                File(base, "verify.txt").writeText(msg)
                stopSelf(startId)
            }
        }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null
}

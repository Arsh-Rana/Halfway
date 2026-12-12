package app.fold.archiver

import android.app.Service
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.Process

/**
 * Runs in `:killtest` process so instrumented tests can checkpoint a Rust journal,
 * inspect the child PID, send SIGKILL (Process.killProcess), and verify journal survival.
 */
class JournalKillTestService : Service() {
    companion object {
        const val MSG_WRITE_CHECKPOINT = 1
        const val EXTRA_JOURNAL_PATH = "journal_path"
        const val EXTRA_PID = "pid"
        const val EXTRA_STATUS = "status"
    }

    private val incomingHandler = object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            if (msg.what == MSG_WRITE_CHECKPOINT) {
                val journalPath = msg.data.getString(EXTRA_JOURNAL_PATH) ?: ""
                val status = FoldJni.nativeJournalWriteCheckpoint(journalPath)
                val reply = Message.obtain(null, MSG_WRITE_CHECKPOINT).apply {
                    data = Bundle().apply {
                        putInt(EXTRA_PID, Process.myPid())
                        putInt(EXTRA_STATUS, status)
                    }
                }
                msg.replyTo?.send(reply)
            }
        }
    }

    private val messenger = Messenger(incomingHandler)

    override fun onBind(intent: Intent?): IBinder = messenger.binder
}

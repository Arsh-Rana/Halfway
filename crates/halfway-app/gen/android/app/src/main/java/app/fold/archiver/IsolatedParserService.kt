package app.fold.archiver

import android.app.Service
import android.content.Intent
import android.os.IBinder

/**
 * Isolated sandbox service (`android:isolatedProcess="true"` in AndroidManifest.xml).
 *
 * Future C/C++ format parsers (e.g. 7z, rar, cab, wim) will execute exclusively inside this
 * zero-privilege process over Binder/ParcelFileDescriptor boundaries so native parser bugs
 * cannot access app files, SAF grants, or network sockets. External C/C++ parsers are not
 * bundled in this step.
 */
class IsolatedParserService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null
}

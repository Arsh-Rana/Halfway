package app.fold.archiver

import android.os.Bundle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
    override val handleBackNavigation: Boolean = true

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        FoldForegroundService.attachAppContext(this)
        FoldForegroundService.ensureNotificationPermission(this)
    }
}

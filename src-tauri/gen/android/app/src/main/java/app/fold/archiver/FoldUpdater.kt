package app.fold.archiver

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL

object FoldUpdater {
    private const val CONNECT_TIMEOUT_MS = 15_000
    private const val READ_TIMEOUT_MS = 20_000
    private const val MAX_JSON_BYTES = 2 * 1024 * 1024

    private fun isTrustedHttpsUrl(rawUrl: String): Boolean {
        val parsed = runCatching { URL(rawUrl) }.getOrNull() ?: return false
        if (!parsed.protocol.equals("https", ignoreCase = true)) return false
        val host = parsed.host.lowercase()
        if (host == "github.com") {
            return parsed.path.startsWith("/Arsh-Rana/Halfway/")
        }
        if (host == "api.github.com") {
            return parsed.path.startsWith("/repos/Arsh-Rana/Halfway/") ||
                parsed.path.startsWith("/repositories/")
        }
        return host == "objects.githubusercontent.com" ||
            host == "release-assets.githubusercontent.com"
    }

    private fun openFollowedConnection(initialUrl: String, acceptHeader: String?): HttpURLConnection {
        var currentUrl = initialUrl
        for (hop in 0 until 6) {
            if (!isTrustedHttpsUrl(currentUrl)) {
                throw SecurityException("Refused untrusted HTTPS host: $currentUrl")
            }
            val conn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = CONNECT_TIMEOUT_MS
                readTimeout = READ_TIMEOUT_MS
                setRequestProperty("User-Agent", "Halfway-Android/${BuildConfig.VERSION_NAME}")
                if (acceptHeader != null) {
                    setRequestProperty("Accept", acceptHeader)
                }
            }
            val code = conn.responseCode
            if (code in listOf(301, 302, 303, 307, 308)) {
                val loc = conn.getHeaderField("Location")
                conn.disconnect()
                if (loc.isNullOrBlank()) {
                    throw IllegalStateException("Redirect missing Location header (HTTP $code)")
                }
                currentUrl = URL(URL(currentUrl), loc).toString()
                continue
            }
            if (code !in 200..299) {
                val msg = conn.responseMessage ?: "HTTP error"
                conn.disconnect()
                throw IllegalStateException("HTTP $code: $msg")
            }
            return conn
        }
        throw IllegalStateException("Too many redirects while contacting GitHub")
    }

    @JvmStatic
    fun fetchReleasesJson(apiUrl: String): String {
        val conn = openFollowedConnection(apiUrl, "application/vnd.github+json")
        return try {
            conn.inputStream.use { input ->
                val buf = ByteArray(8192)
                val out = java.io.ByteArrayOutputStream()
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    if (out.size() + n > MAX_JSON_BYTES) {
                        throw IllegalStateException("GitHub releases response exceeded 2 MiB cap")
                    }
                    out.write(buf, 0, n)
                }
                out.toString(Charsets.UTF_8.name())
            }
        } finally {
            conn.disconnect()
        }
    }

    @JvmStatic
    fun downloadAndInstallApk(context: Context, assetUrl: String, fileName: String): String {
        val safeName = File(fileName).name
        if (!safeName.endsWith(".apk", ignoreCase = true) || safeName != fileName) {
            throw IllegalArgumentException("Invalid APK filename: $fileName")
        }

        val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
        val partFile = File(updatesDir, "$safeName.part")
        val apkFile = File(updatesDir, safeName)
        if (partFile.exists()) partFile.delete()

        val conn = openFollowedConnection(assetUrl, null)
        try {
            conn.inputStream.use { input ->
                FileOutputStream(partFile).use { fos ->
                    val buf = ByteArray(32 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        fos.write(buf, 0, n)
                    }
                    fos.fd.sync()
                }
            }
        } catch (t: Throwable) {
            partFile.delete()
            throw t
        } finally {
            conn.disconnect()
        }

        if (!partFile.exists() || partFile.length() == 0L) {
            partFile.delete()
            throw IllegalStateException("Downloaded APK file was empty")
        }
        if (apkFile.exists()) apkFile.delete()
        if (!partFile.renameTo(apkFile)) {
            partFile.delete()
            throw IllegalStateException("Failed to finalize downloaded APK")
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) {
            val permIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}"),
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(permIntent)
            return "NEEDS_PERMISSION: Allow 'Install unknown apps' for Halfway in Android Settings, then tap Install update again."
        }

        val apkUri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            apkFile,
        )
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(apkUri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(installIntent)
        return "Downloaded $safeName and opened Android package installer."
    }
}

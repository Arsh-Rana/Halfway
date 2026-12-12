package app.fold.archiver

import android.content.Context
import android.content.Intent
import android.net.Uri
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
        if (!isTrustedHttpsUrl(assetUrl)) {
            throw SecurityException("Refused untrusted update URL: $assetUrl")
        }
        val browserIntent = Intent(Intent.ACTION_VIEW, Uri.parse(assetUrl)).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(browserIntent)
        return "Opened $fileName download in your browser."
    }
}

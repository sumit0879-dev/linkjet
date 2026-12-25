package com.linkjet.app.update

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import com.linkjet.app.BuildConfig
import org.json.JSONObject
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL

data class ReleaseUpdate(
    val version: String,
    val tagName: String,
    val changelog: String,
    val apkUrl: String
)

object AppUpdater {

    private const val LATEST_API =
        "https://api.github.com/repos/sumit0879-dev/linkjet/releases/latest"

    fun checkLatestRelease(): ReleaseUpdate? {
        val conn = (URL(LATEST_API).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("User-Agent", "LinkJet-Android-Updater")
            connectTimeout = 8000
            readTimeout = 8000
        }
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                throw IllegalStateException("GitHub API returned HTTP $code")
            }
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(body)
            val tagName = json.getString("tag_name")
            val latestVer = tagName.trim().trimStart('v', 'V')
            if (!isNewer(latestVer, BuildConfig.VERSION_NAME)) {
                return null
            }
            val changelog = json.optString("body", "")
                .ifBlank { "Bug fixes and performance improvements." }
            val assets = json.getJSONArray("assets")
            var apkUrl: String? = null
            for (i in 0 until assets.length()) {
                val asset = assets.getJSONObject(i)
                if (asset.getString("name").equals("LinkJet-Android-release.apk", ignoreCase = true)) {
                    apkUrl = asset.getString("browser_download_url")
                    break
                }
            }
            val url = apkUrl ?: throw IllegalStateException("APK asset missing in $tagName")
            return ReleaseUpdate(latestVer, tagName, changelog, url)
        } finally {
            conn.disconnect()
        }
    }

    fun fetchReleaseChangelog(tag: String): String? {
        val url = "https://api.github.com/repos/sumit0879-dev/linkjet/releases/tags/$tag"
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("User-Agent", "LinkJet-Android-Updater")
            connectTimeout = 8000
            readTimeout = 8000
        }
        return try {
            if (conn.responseCode !in 200..299) return null
            val body = conn.inputStream.bufferedReader().use { it.readText() }
            val json = JSONObject(body)
            json.optString("body", "").takeIf { it.isNotBlank() }
        } finally {
            conn.disconnect()
        }
    }

    fun downloadAndPromptInstall(
        context: Context,
        apkUrl: String,
        onProgress: (Float) -> Unit
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) {
            val settingsIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")
            ).apply {
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(settingsIntent)
            throw IllegalStateException("Enable 'Install unknown apps' for LinkJet, then tap Download again.")
        }

        val updatesDir = File(context.cacheDir, "updates").apply { mkdirs() }
        updatesDir.listFiles()?.forEach { old -> old.delete() }
        val tmpFile = File(updatesDir, "linkjet-update.apk.tmp")
        val outFile = File(updatesDir, "linkjet-update.apk")

        val conn = (URL(apkUrl).openConnection() as HttpURLConnection).apply {
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "LinkJet-Android-Updater")
            connectTimeout = 10000
            readTimeout = 30000
        }
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                throw IllegalStateException("APK download failed with HTTP $code")
            }
            val total = conn.contentLengthLong
            var downloaded = 0L
            conn.inputStream.use { input ->
                FileOutputStream(tmpFile).use { output ->
                    val buf = ByteArray(65_536)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        output.write(buf, 0, n)
                        downloaded += n
                        if (total > 0L) {
                            onProgress((downloaded.toFloat() / total.toFloat()).coerceIn(0f, 1f))
                        } else {
                            onProgress(-1f)
                        }
                    }
                    output.flush()
                }
            }
        } catch (t: Throwable) {
            tmpFile.delete()
            throw t
        } finally {
            conn.disconnect()
        }

        // Verify 4-byte APK ZIP magic header ("PK\x03\x04") and package archive identity.
        val header = ByteArray(4)
        FileInputStream(tmpFile).use { it.read(header) }
        if (tmpFile.length() < 512 * 1024 ||
            header[0] != 'P'.code.toByte() ||
            header[1] != 'K'.code.toByte() ||
            header[2] != 0x03.toByte() ||
            header[3] != 0x04.toByte()
        ) {
            tmpFile.delete()
            throw IllegalStateException("Downloaded APK appears corrupted.")
        }

        if (!tmpFile.renameTo(outFile)) {
            tmpFile.copyTo(outFile, overwrite = true)
            tmpFile.delete()
        }

        val archivePkg = context.packageManager.getPackageArchiveInfo(outFile.absolutePath, 0)?.packageName
        if (archivePkg != null && archivePkg != context.packageName) {
            outFile.delete()
            throw IllegalStateException("Downloaded APK package ($archivePkg) does not match LinkJet.")
        }

        val apkUri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            outFile
        )
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(apkUri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(installIntent)
    }

    private fun parseSemver(raw: String): Triple<Long, Long, Long> {
        val parts = raw.trim().trimStart('v', 'V').split('.')
        val maj = parts.getOrNull(0)?.toLongOrNull() ?: 0L
        val min = parts.getOrNull(1)?.toLongOrNull() ?: 0L
        val pat = parts.getOrNull(2)?.substringBefore('-')?.toLongOrNull() ?: 0L
        return Triple(maj, min, pat)
    }

    private fun isNewer(latest: String, current: String): Boolean {
        val (a1, a2, a3) = parseSemver(latest)
        val (b1, b2, b3) = parseSemver(current)
        if (a1 != b1) return a1 > b1
        if (a2 != b2) return a2 > b2
        return a3 > b3
    }
}

package com.linkjet.app.storage

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.documentfile.provider.DocumentFile
import uniffi.linkjet_core.FfiSendFdItem
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream

class AndroidStorageBridge(private val context: Context) {

    private val prefs = context.getSharedPreferences("linkjet_prefs", Context.MODE_PRIVATE)

    fun getSaveTreeUri(): Uri? {
        val raw = prefs.getString(KEY_SAVE_TREE_URI, null) ?: return null
        return Uri.parse(raw)
    }

    fun setSaveTreeUri(uri: Uri) {
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        context.contentResolver.takePersistableUriPermission(uri, flags)
        prefs.edit().putString(KEY_SAVE_TREE_URI, uri.toString()).apply()
    }

    fun getSaveFolderLabel(): String? {
        val uri = getSaveTreeUri() ?: return null
        return DocumentFile.fromTreeUri(context, uri)?.name ?: uri.lastPathSegment
    }

    fun isDestinationConfigured(): Boolean {
        val uri = getSaveTreeUri() ?: return false
        val hasPerm = context.contentResolver.persistedUriPermissions.any {
            it.uri == uri && it.isWritePermission
        }
        if (!hasPerm) return false
        return DocumentFile.fromTreeUri(context, uri)?.canWrite() == true
    }

    fun commitStagedFile(stagedPath: String, relPath: String, useSubfolder: Boolean): String? {
        val stagedFile = File(stagedPath)
        if (!stagedFile.exists()) return null

        val treeUri = getSaveTreeUri() ?: return null
        var currentDir = DocumentFile.fromTreeUri(context, treeUri) ?: return null

        if (useSubfolder) {
            currentDir = currentDir.findFile("LinkJet")?.takeIf { it.isDirectory }
                ?: currentDir.createDirectory("LinkJet")
                ?: return null
        }

        val parts = relPath.replace('\\', '/').split('/').filter { it.isNotEmpty() }
        if (parts.isEmpty()) return null

        for (i in 0 until parts.size - 1) {
            val seg = parts[i]
            currentDir = currentDir.findFile(seg)?.takeIf { it.isDirectory }
                ?: currentDir.createDirectory(seg)
                ?: return null
        }

        val desiredName = parts.last()
        val uniqueName = resolveUniqueDocName(currentDir, desiredName)
        val ext = desiredName.substringAfterLast('.', "").lowercase()
        val mime = if (ext.isNotEmpty()) {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
        } else {
            "application/octet-stream"
        }

        val targetDoc = currentDir.createFile(mime, uniqueName) ?: return null

        try {
            FileInputStream(stagedFile).use { input ->
                context.contentResolver.openOutputStream(targetDoc.uri)?.use { output ->
                    val buf = ByteArray(262_144)
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        output.write(buf, 0, read)
                    }
                    output.flush()
                } ?: return null
            }
            stagedFile.delete()
        } catch (_: Throwable) {
            targetDoc.delete()
            return null
        }

        val folderLabel = getSaveFolderLabel() ?: "Selected Folder"
        val prefix = if (useSubfolder) "$folderLabel/LinkJet" else folderLabel
        val relDir = parts.dropLast(1).joinToString("/")
        return if (relDir.isEmpty()) "$prefix/$uniqueName" else "$prefix/$relDir/$uniqueName"
    }

    private fun resolveUniqueDocName(dir: DocumentFile, name: String): String {
        if (dir.findFile(name) == null) return name
        val dotIdx = name.lastIndexOf('.')
        val stem = if (dotIdx > 0) name.substring(0, dotIdx) else name
        val ext = if (dotIdx > 0) name.substring(dotIdx) else ""
        for (i in 1..9999) {
            val candidate = "$stem ($i)$ext"
            if (dir.findFile(candidate) == null) return candidate
        }
        return name
    }

    fun openOutgoingFdItems(uris: List<Uri>): List<FfiSendFdItem> {
        val result = mutableListOf<FfiSendFdItem>()
        for (uri in uris) {
            val (name, queriedSize) = queryNameAndSize(uri)
            val safeName = sanitizeFilename(name)
            val pfd = context.contentResolver.openFileDescriptor(uri, "r")
            if (pfd != null) {
                val statSize = pfd.statSize
                if (statSize >= 0 || (queriedSize != null && queriedSize >= 0)) {
                    val finalSize = if (statSize >= 0) statSize else queriedSize!!
                    val rawFd = pfd.detachFd()
                    result.add(
                        FfiSendFdItem(
                            rawFd = rawFd,
                            relPath = safeName,
                            size = finalSize.toULong()
                        )
                    )
                    continue
                }
                pfd.close()
            }

            // Fallback for virtual streams without seekable FD size: spool into temp cache FD
            val tmp = File(context.cacheDir, "send_${System.nanoTime()}_$safeName")
            context.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(tmp).use { output ->
                    input.copyTo(output, 262_144)
                }
            }
            val tmpPfd = ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_READ_ONLY)
            val rawFd = tmpPfd.detachFd()
            val len = tmp.length()
            tmp.delete()
            result.add(FfiSendFdItem(rawFd = rawFd, relPath = safeName, size = len.toULong()))
        }
        return result
    }

    private fun queryNameAndSize(uri: Uri): Pair<String, Long?> {
        var name: String? = null
        var size: Long? = null
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (nameIdx >= 0) name = cursor.getString(nameIdx)
                val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) size = cursor.getLong(sizeIdx)
            }
        }
        return (name ?: uri.lastPathSegment ?: "file.bin") to size
    }

    private fun sanitizeFilename(raw: String): String {
        return raw.replace('/', '_').replace('\\', '_').ifBlank { "file.bin" }
    }

    companion object {
        private const val KEY_SAVE_TREE_URI = "save_tree_uri"
    }
}

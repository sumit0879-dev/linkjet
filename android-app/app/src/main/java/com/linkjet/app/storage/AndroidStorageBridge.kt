package com.linkjet.app.storage

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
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
        val mappedMime = if (ext.isNotEmpty()) {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
        } else {
            null
        }
        // Use "*/*" for unknown extensions so Android's ExternalStorageProvider does not append ".bin".
        val mime = mappedMime ?: "*/*"

        val targetDoc = currentDir.createFile(mime, uniqueName) ?: return null

        try {
            val outStream = context.contentResolver.openOutputStream(targetDoc.uri)
            if (outStream == null) {
                targetDoc.delete()
                return null
            }
            outStream.use { output ->
                FileInputStream(stagedFile).use { input ->
                    val buf = ByteArray(262_144)
                    while (true) {
                        val read = input.read(buf)
                        if (read <= 0) break
                        output.write(buf, 0, read)
                    }
                    output.flush()
                }
            }
            stagedFile.delete()
        } catch (_: Throwable) {
            targetDoc.delete()
            return null
        }

        val committedName = targetDoc.name ?: uniqueName
        val folderLabel = getSaveFolderLabel() ?: "Selected Folder"
        val prefix = if (useSubfolder) "$folderLabel/LinkJet" else folderLabel
        val relDir = parts.dropLast(1).joinToString("/")
        return if (relDir.isEmpty()) "$prefix/$committedName" else "$prefix/$relDir/$committedName"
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

    private fun openSeekableFd(uri: Uri, safeName: String): Pair<ParcelFileDescriptor, Long> {
        if (DocumentsContract.isDocumentUri(context, uri)) {
            runCatching {
                context.contentResolver.query(
                    uri,
                    arrayOf(DocumentsContract.Document.COLUMN_FLAGS),
                    null,
                    null,
                    null
                )?.use { c ->
                    if (c.moveToFirst()) {
                        val idx = c.getColumnIndex(DocumentsContract.Document.COLUMN_FLAGS)
                        if (idx >= 0) {
                            val flags = c.getInt(idx)
                            if ((flags and DocumentsContract.Document.FLAG_VIRTUAL_DOCUMENT) != 0) {
                                throw IllegalStateException("Virtual cloud file '$safeName' must be downloaded first.")
                            }
                        }
                    }
                }
            }.onFailure { if (it is IllegalStateException) throw it }
        }

        val pfd = context.contentResolver.openFileDescriptor(uri, "r")
        if (pfd != null) {
            val statSize = pfd.statSize
            if (statSize >= 0) {
                return pfd to statSize
            }
            // Non-seekable stream (e.g. cloud pipe): close and spool to seekable cache FD so Rust pread() succeeds.
            pfd.close()
        }

        val tmp = File(context.cacheDir, "send_${System.nanoTime()}_$safeName")
        try {
            context.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(tmp).use { output ->
                    input.copyTo(output, 262_144)
                }
            } ?: throw IllegalStateException("Unable to read URI $uri")
            val tmpPfd = ParcelFileDescriptor.open(tmp, ParcelFileDescriptor.MODE_READ_ONLY)
            val len = tmp.length()
            tmp.delete()
            return tmpPfd to len
        } catch (t: Throwable) {
            tmp.delete()
            throw t
        }
    }

    fun openOutgoingFdItems(uris: List<Uri>): List<FfiSendFdItem> {
        val opened = mutableListOf<Triple<ParcelFileDescriptor, String, Long>>()
        val usedNames = HashSet<String>()
        try {
            for (uri in uris) {
                val (name, _) = queryNameAndSize(uri)
                var safeName = sanitizeFilename(name)
                if (!usedNames.add(safeName)) {
                    val dot = safeName.lastIndexOf('.')
                    val stem = if (dot > 0) safeName.substring(0, dot) else safeName
                    val ext = if (dot > 0) safeName.substring(dot) else ""
                    var idx = 1
                    while (!usedNames.add("$stem ($idx)$ext")) idx++
                    safeName = "$stem ($idx)$ext"
                }
                val (pfd, finalSize) = openSeekableFd(uri, safeName)
                opened.add(Triple(pfd, safeName, finalSize))
            }

            return opened.map { (pfd, relName, len) ->
                FfiSendFdItem(
                    rawFd = pfd.detachFd(),
                    relPath = relName,
                    size = len.toULong()
                )
            }
        } catch (t: Throwable) {
            for ((pfd, _, _) in opened) {
                try {
                    pfd.close()
                } catch (_: Throwable) {
                }
            }
            throw t
        }
    }

    fun openOutgoingFolderTree(treeUri: Uri): List<FfiSendFdItem> {
        val rootDoc = DocumentFile.fromTreeUri(context, treeUri)
            ?: throw IllegalStateException("Cannot access selected folder")
        val rootName = sanitizeSegment(rootDoc.name ?: "Folder")
        val opened = mutableListOf<Triple<ParcelFileDescriptor, String, Long>>()
        val usedRelPaths = HashSet<String>()
        try {
            collectDocFiles(rootDoc, rootName, opened, usedRelPaths)
            return opened.map { (pfd, relPath, size) ->
                FfiSendFdItem(
                    rawFd = pfd.detachFd(),
                    relPath = relPath,
                    size = size.toULong()
                )
            }
        } catch (t: Throwable) {
            for ((pfd, _, _) in opened) {
                try {
                    pfd.close()
                } catch (_: Throwable) {
                }
            }
            throw t
        }
    }

    private fun collectDocFiles(
        dir: DocumentFile,
        relPrefix: String,
        out: MutableList<Triple<ParcelFileDescriptor, String, Long>>,
        usedRelPaths: HashSet<String>
    ) {
        for (child in dir.listFiles()) {
            val seg = sanitizeSegment(child.name ?: continue)
            if (child.isDirectory) {
                collectDocFiles(child, "$relPrefix/$seg", out, usedRelPaths)
            } else if (child.isFile) {
                var uniqueSeg = seg
                var candidateRel = "$relPrefix/$uniqueSeg"
                if (!usedRelPaths.add(candidateRel.lowercase())) {
                    val dot = seg.lastIndexOf('.')
                    val stem = if (dot > 0) seg.substring(0, dot) else seg
                    val ext = if (dot > 0) seg.substring(dot) else ""
                    var idx = 1
                    while (!usedRelPaths.add("$relPrefix/$stem ($idx)$ext".lowercase())) idx++
                    uniqueSeg = "$stem ($idx)$ext"
                    candidateRel = "$relPrefix/$uniqueSeg"
                }
                val (pfd, len) = openSeekableFd(child.uri, uniqueSeg)
                out.add(Triple(pfd, candidateRel, len.coerceAtLeast(0L)))
            }
        }
    }

    private fun sanitizeSegment(raw: String): String = sanitizeFilename(raw)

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
        val cleaned = raw.replace(Regex("""[\\/:*?"<>|\u0000-\u001F]"""), "_").trim()
        val trimmed = cleaned.trimEnd('.', ' ')
        val base = trimmed.substringBefore('.').trimEnd(' ', '.').uppercase()
        val reserved = setOf(
            "CON", "PRN", "AUX", "NUL",
            "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
            "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
        )
        return when {
            trimmed.isBlank() || trimmed == "." || trimmed == ".." -> "file.bin"
            base in reserved -> "_$trimmed"
            else -> trimmed
        }
    }

    companion object {
        private const val KEY_SAVE_TREE_URI = "save_tree_uri"
    }
}

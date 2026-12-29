package si.goat.mobile.features.richcontent

import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import java.io.File
import java.util.UUID
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.designsystem.components.CLIPBOARD_WHOLE_FILE
import si.goat.mobile.designsystem.components.copyText

/**
 * Share, copy and save for rich content, the Android form of RN `Share.share`, `Clipboard.setStringAsync`
 * and `Sharing.shareAsync(file)` (ArtifactsBrowser.tsx:110-120, MessageAttachments.tsx:94-104). A shared
 * file is written to its own folder under one cache folder served by the app FileProvider. Android returns
 * from the share sheet before the receiving app has read the file, so a share stays readable for
 * [SHARE_KEEP_MS] and only older shares, or those beyond the newest [SHARE_KEEP_COUNT], are removed.
 */
object RichContentSharing {
    private const val FOLDER = "rich-content-shares"

    /** How long a shared file stays readable for the app it went to. */
    const val SHARE_KEEP_MS: Long = 60 * 60 * 1000L

    /** Shares kept at most, newest first, whatever their age. */
    const val SHARE_KEEP_COUNT: Int = 8

    fun authority(context: Context): String = context.packageName + ".richcontent.files"

    /** RN `Share.share({ message })`. False when no app can take the text. */
    fun shareText(context: Context, text: String): Boolean = launch(
        context,
        Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, text)
        },
    )

    /** RN `Clipboard.setStringAsync`, also for the text of a whole file. The caller says when it fails. */
    fun copyText(context: Context, text: String, label: String = "GOAT"): Boolean =
        context.copyText(label, text, maxBytes = CLIPBOARD_WHOLE_FILE, notify = false)

    /** RN `Sharing.shareAsync(file.uri)`: writes [bytes] under [fileName] and opens the share sheet. */
    fun shareBytes(context: Context, fileName: String, mimeType: String, bytes: ByteArray): Boolean = runCatching {
        launchShare(context, writeShareFile(context, fileName, bytes), mimeType)
    }.getOrDefault(false)

    /**
     * [shareBytes] with the file written on [io], off the main thread, and the share sheet opened from the
     * caller's dispatcher (the main thread in a composable's scope).
     */
    suspend fun shareBytesInBackground(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
        io: CoroutineDispatcher = Dispatchers.IO,
    ): Boolean {
        val file = runCatching { withContext(io) { writeShareFile(context, fileName, bytes) } }.getOrNull() ?: return false
        return runCatching { launchShare(context, file, mimeType) }.getOrDefault(false)
    }

    private fun writeShareFile(context: Context, fileName: String, bytes: ByteArray): File {
        val folder = File(context.cacheDir, FOLDER)
        staleShareFolders(folder.listFiles()?.toList().orEmpty(), System.currentTimeMillis()).forEach { it.deleteRecursively() }
        val dir = File(folder, UUID.randomUUID().toString()).apply { mkdirs() }
        return File(dir, safeFileName(fileName)).apply { writeBytes(bytes) }
    }

    private fun launchShare(context: Context, file: File, mimeType: String): Boolean {
        val uri = FileProvider.getUriForFile(context, authority(context), file)
        return launch(
            context,
            Intent(Intent.ACTION_SEND).apply {
                type = mimeType.ifBlank { "application/octet-stream" }
                putExtra(Intent.EXTRA_STREAM, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            },
        )
    }

    /**
     * The earlier share folders to remove before a new share at [nowMs]: those older than [SHARE_KEEP_MS],
     * and all but the newest [SHARE_KEEP_COUNT] - 1, so with the new one at most [SHARE_KEEP_COUNT] remain.
     */
    fun staleShareFolders(folders: List<File>, nowMs: Long): List<File> =
        folders.sortedByDescending { it.lastModified() }.filterIndexed { index, folder ->
            index >= SHARE_KEEP_COUNT - 1 || nowMs - folder.lastModified() > SHARE_KEEP_MS
        }

    /** Keeps letters, digits, spaces, dot, underscore and dash, at most 100 characters. The disk takes 255 bytes, and Hangul has 3 or more each. */
    fun safeFileName(name: String): String {
        val dot = name.lastIndexOf('.')
        val (stem, extension) = if (dot > 0) name.substring(0, dot) to name.substring(dot) else name to ""
        val cleaned = stem.replace(Regex("[^\\p{L}\\p{M}\\p{N}._ -]+"), "_").take(100).takeBytes(200).ifEmpty { "file" }
        return cleaned + extension.replace(Regex("[^\\p{L}\\p{N}.]+"), "").takeBytes(40)
    }

    private fun String.takeBytes(limit: Int): String {
        var bytes = 0
        var end = 0
        while (end < length) {
            val point = codePointAt(end)
            bytes += String(Character.toChars(point)).toByteArray().size
            if (bytes > limit) break
            end += Character.charCount(point)
        }
        return substring(0, end)
    }

    private fun launch(context: Context, intent: Intent): Boolean = runCatching {
        val chooser = Intent.createChooser(intent, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(chooser)
        true
    }.getOrDefault(false)
}

/**
 * Serves the files [RichContentSharing] hands to other apps. Android keeps one provider per class name, so a second plain
 * [FileProvider] in the manifest replaced the first and the receiving app could not read the file.
 */
class RichContentFileProvider : FileProvider()

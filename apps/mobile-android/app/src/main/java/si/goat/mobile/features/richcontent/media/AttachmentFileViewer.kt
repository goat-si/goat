package si.goat.mobile.features.richcontent.media

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.features.richcontent.RichContentSharing
import java.io.File
import java.util.UUID

/** Background dispatchers used by attachment screens; overridable in unit tests for determinism. */
internal data class AttachmentDispatchers(
    val io: CoroutineDispatcher = Dispatchers.IO,
    val default: CoroutineDispatcher = Dispatchers.Default,
)

internal val LocalAttachmentDispatchers = staticCompositionLocalOf { AttachmentDispatchers() }

/** Result of handing an attachment off to an external Android viewer via `Intent.ACTION_VIEW`. */
sealed interface ExternalViewerOpenResult {
    /** An external viewer activity was started with a `FileProvider` read grant. */
    data object Opened : ExternalViewerOpenResult

    /** No installed app can handle `ACTION_VIEW` for this file's MIME type. */
    data class NoHandler(val message: String) : ExternalViewerOpenResult

    /** Preparing the cache file or starting the viewer failed with another error. */
    data class Failed(val message: String) : ExternalViewerOpenResult
}

/**
 * External file viewer (`Intent.ACTION_VIEW`) helper for lane A12 attachments, mirroring RN
 * `lib/attachmentDownload.ts:174-249` and `GoatNativeControlsModule.kt:79-105`.
 *
 * Writes files into the same `rich-content-shares` cache directory served by the A12
 * [FileProvider] (`res/xml/rich_content_paths.xml`, authority `${packageName}.richcontent.files`),
 * applies the same retention pruning ([RichContentSharing.staleShareFolders]), and probes
 * [android.content.pm.PackageManager] before surfacing `"Open in file viewer"` so no dead control
 * is ever shown when no app can handle the type.
 */
object AttachmentFileViewer {
    private const val SHARE_CACHE_FOLDER = "rich-content-shares"
    private const val FALLBACK_MIME = "application/octet-stream"

    const val NO_APP_MESSAGE: String =
        "No app on this device can show this format. Save or share it to open it elsewhere."
    const val GENERIC_OPEN_ERROR_MESSAGE: String =
        "The file could not be opened. Check the connection and try again."

    /** Normalizes a MIME type for `Intent.setDataAndType`, falling back to `application/octet-stream`. */
    fun resolvedMimeType(mimeType: String?): String =
        normalizeMimeType(mimeType).ifEmpty { FALLBACK_MIME }

    /** Builds the `ACTION_VIEW` intent with `FLAG_GRANT_READ_URI_PERMISSION`. */
    fun buildViewIntent(
        uri: Uri,
        mimeType: String?,
        addNewTaskFlag: Boolean,
    ): Intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, resolvedMimeType(mimeType))
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (addNewTaskFlag) {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
    }

    /**
     * True when at least one installed activity can handle `Intent.ACTION_VIEW` for a
     * `content://` URI with [mimeType]. Used to hide `"Open in file viewer"` when no handler exists.
     */
    fun canOpenInFileViewer(context: Context, mimeType: String?): Boolean {
        val probeUri = Uri.parse(
            "content://${RichContentSharing.authority(context)}/$SHARE_CACHE_FOLDER/probe",
        )
        val probeIntent = buildViewIntent(
            uri = probeUri,
            mimeType = mimeType,
            addNewTaskFlag = false,
        )
        return runCatching {
            probeIntent.resolveActivity(context.packageManager) != null
        }.getOrDefault(false)
    }

    /**
     * Writes [bytes] into a fresh UUID subfolder under `cacheDir/rich-content-shares/` after
     * pruning stale entries with [RichContentSharing.staleShareFolders].
     */
    fun writeShareCacheFile(
        context: Context,
        fileName: String,
        bytes: ByteArray,
        nowMs: Long = System.currentTimeMillis(),
    ): File {
        val folder = File(context.cacheDir, SHARE_CACHE_FOLDER)
        RichContentSharing.staleShareFolders(folder.listFiles()?.toList().orEmpty(), nowMs)
            .forEach { it.deleteRecursively() }
        val dir = File(folder, UUID.randomUUID().toString()).apply { mkdirs() }
        val file = File(dir, RichContentSharing.safeFileName(fileName.ifBlank { "attachment" }))
        file.writeBytes(bytes)
        return file
    }

    /**
     * Writes [bytes] into the share cache and returns a `FileProvider` content [Uri] ready for
     * `Intent.ACTION_VIEW`. Call on an I/O dispatcher.
     */
    fun prepareContentUri(
        context: Context,
        fileName: String,
        bytes: ByteArray,
        nowMs: Long = System.currentTimeMillis(),
    ): Uri {
        val file = writeShareCacheFile(context, fileName, bytes, nowMs)
        return FileProvider.getUriForFile(context, RichContentSharing.authority(context), file)
    }

    /** Launches `ACTION_VIEW` for an already-prepared [contentUri] on the calling thread. */
    fun launchContentUri(
        context: Context,
        contentUri: Uri,
        mimeType: String?,
    ): ExternalViewerOpenResult {
        val intent = buildViewIntent(
            uri = contentUri,
            mimeType = mimeType,
            addNewTaskFlag = context !is Activity,
        )
        val hasHandler = runCatching {
            intent.resolveActivity(context.packageManager) != null
        }.getOrDefault(false)
        if (!hasHandler) {
            return ExternalViewerOpenResult.NoHandler(NO_APP_MESSAGE)
        }
        return try {
            context.startActivity(intent)
            ExternalViewerOpenResult.Opened
        } catch (error: ActivityNotFoundException) {
            ExternalViewerOpenResult.NoHandler(nativeViewerErrorMessage(error))
        } catch (error: Exception) {
            val message = nativeViewerErrorMessage(error)
            if (message == NO_APP_MESSAGE) {
                ExternalViewerOpenResult.NoHandler(message)
            } else {
                ExternalViewerOpenResult.Failed(message)
            }
        }
    }

    /** Writes [bytes] into the share cache and launches `ACTION_VIEW` with a `FileProvider` read grant. */
    fun openBytesInFileViewer(
        context: Context,
        fileName: String,
        mimeType: String?,
        bytes: ByteArray,
        nowMs: Long = System.currentTimeMillis(),
    ): ExternalViewerOpenResult {
        if (!canOpenInFileViewer(context, mimeType)) {
            return ExternalViewerOpenResult.NoHandler(NO_APP_MESSAGE)
        }
        val uri = try {
            prepareContentUri(context, fileName, bytes, nowMs)
        } catch (error: Exception) {
            return ExternalViewerOpenResult.Failed(nativeViewerErrorMessage(error))
        }
        return launchContentUri(context, uri, mimeType)
    }

    /** Exact RN copy (`lib/attachmentDownload.ts:174-179`). */
    fun nativeViewerErrorMessage(cause: Throwable?): String {
        if (cause is ActivityNotFoundException) return NO_APP_MESSAGE
        val text = cause?.message.orEmpty()
        return if (NO_HANDLER_PATTERN.containsMatchIn(text)) {
            NO_APP_MESSAGE
        } else {
            GENERIC_OPEN_ERROR_MESSAGE
        }
    }

    private val NO_HANDLER_PATTERN = Regex("ActivityNotFound|cannot be previewed", RegexOption.IGNORE_CASE)
}

/**
 * True when [AttachmentFileScreen] cannot preview the file inline and should automatically hand
 * off to an external Android viewer (`ACTION_VIEW`), mirroring RN `AttachmentDocumentBody.tsx:19-24`
 * (`video`, `unsupported`, plus non-ZIP `archive` and `sqlite` which have no in-app body).
 */
internal fun shouldAutoOpenExternalViewer(
    kind: AttachmentPreviewKind,
    name: String,
    mimeType: String?,
): Boolean = when (kind) {
    AttachmentPreviewKind.VIDEO,
    AttachmentPreviewKind.UNSUPPORTED,
    AttachmentPreviewKind.SQLITE,
    -> true
    AttachmentPreviewKind.ARCHIVE -> !isZipFile(name, mimeType)
    AttachmentPreviewKind.IMAGE,
    AttachmentPreviewKind.AUDIO,
    AttachmentPreviewKind.PDF,
    AttachmentPreviewKind.HTML,
    AttachmentPreviewKind.MARKDOWN,
    AttachmentPreviewKind.TEXT,
    -> false
}

/** Exact RN subtitle (`AttachmentFileScreen.tsx:246`). */
internal fun buildAttachmentSubtitle(isDraft: Boolean, sizeBytes: Long): String {
    val prefix = if (isDraft) "Draft attachment" else "Attachment"
    return if (sizeBytes > 0L) "$prefix · ${formatAttachmentSize(sizeBytes)}" else prefix
}

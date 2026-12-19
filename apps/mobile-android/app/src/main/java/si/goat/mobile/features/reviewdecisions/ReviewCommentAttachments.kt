package si.goat.mobile.features.reviewdecisions

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.webkit.MimeTypeMap
import java.io.File
import java.net.URI
import java.util.UUID
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.floor
import kotlin.math.sqrt
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import si.goat.mobile.ui.features.thread.DEFAULT_MAX_IMAGE_DIMENSION_PX
import si.goat.mobile.ui.features.thread.ImageScalingHelper

/**
 * Attachment limits and validation policy for inline review comment images.
 *
 * RN truth:
 * - packages/contracts/src/chatAttachment.ts:14-30 (`PROVIDER_SEND_TURN_MAX_ATTACHMENTS`,
 *   `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`, `PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES`)
 * - apps/mobile/src/lib/composerImages.ts:1038-1234,1389-1492 (`pickLibraryMedia`,
 *   `convertPastedImagesToAttachmentsNow`)
 * - apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:116-130,174-220
 * - apps/mobile/src/state/thread-draft-review.ts:34-43 (`appendReviewCommentToDraft`)
 */
const val REVIEW_COMMENT_MAX_ATTACHMENTS = 100
const val REVIEW_COMMENT_MAX_IMAGE_BYTES = 10L * 1024L * 1024L
const val REVIEW_COMMENT_PASTE_ALERT_TITLE = "Could not paste image"
const val REVIEW_COMMENT_ATTACHMENT_DIR = "review-comment-attachments"

val REVIEW_COMMENT_SUPPORTED_IMAGE_MIME_TYPES: Set<String> = setOf(
    "image/gif",
    "image/jpeg",
    "image/png",
    "image/webp",
)

/**
 * Non-wire raster image MIME types that Android can decode and re-encode to `image/jpeg`
 * (matching RN `renderComposerPhoto` / `renderPhoto` in composerImages.ts:574-582,1167,1418-1421).
 * Non-raster or unsupported types such as `image/svg+xml` are rejected without decoding.
 */
val REVIEW_COMMENT_CONVERTIBLE_IMAGE_MIME_TYPES: Set<String> = setOf(
    "image/avif",
    "image/bmp",
    "image/heic",
    "image/heif",
    "image/jpg",
    "image/tiff",
    "image/x-adobe-dng",
    "image/x-ms-bmp",
)

data class ReviewCommentImageAttachment(
    val id: String = UUID.randomUUID().toString(),
    val name: String,
    val mimeType: String,
    val sizeBytes: Long,
    val fileUri: String,
    val previewUri: String = fileUri,
)

data class ReviewCommentAttachmentValidation(
    val accepted: List<ReviewCommentImageAttachment>,
    val rejected: List<ReviewCommentImageAttachment>,
    val error: String?,
)

data class ReviewCommentAttachmentCommit(
    val attachments: List<ReviewCommentImageAttachment>,
    val rejected: List<ReviewCommentImageAttachment>,
    val overflowError: String?,
)

/**
 * Result of staging a picked or pasted image into an app-owned cache file.
 * RN truth: apps/mobile/src/lib/composerImages.ts:288-370,574-582,1138-1221,1414-1476.
 */
sealed interface ReviewCommentStagingResult {
    data class Staged(
        val fileUri: String,
        val mimeType: String,
        val sizeBytes: Long,
        val displayName: String,
    ) : ReviewCommentStagingResult

    data class TooLarge(val sizeBytes: Long) : ReviewCommentStagingResult
    data object Failed : ReviewCommentStagingResult
}

/**
 * Releases sheet-owned image files when removed, rejected, or dismissed without submitting.
 * RN truth: apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:44-48,105-128,336-342.
 */
fun interface ReviewCommentAttachmentReleaser {
    fun release(attachments: List<ReviewCommentImageAttachment>)
}

/**
 * Production [ReviewCommentAttachmentReleaser] that deletes only app-owned local files under
 * the application's cache or files directories, never touching user-owned originals or external
 * `content://` URIs.
 *
 * RN truth:
 * - apps/mobile/src/features/review/ReviewCommentComposerSheet.tsx:44-48,105-128,336-342
 * - apps/mobile/src/lib/composerAttachmentFiles.ts:35-63,103-125
 */
class AppOwnedReviewAttachmentReleaser(
    private val ownedRootsProvider: () -> List<File>,
) : ReviewCommentAttachmentReleaser {
    constructor(ownedRoots: List<File>) : this({ ownedRoots })

    constructor(context: Context) : this(
        listOfNotNull(
            context.applicationContext.cacheDir,
            context.applicationContext.filesDir,
        ),
    ) {
        registerAppDirectories(context)
    }

    override fun release(attachments: List<ReviewCommentImageAttachment>) {
        if (attachments.isEmpty()) return
        val canonicalRoots = canonicalOwnedRoots()
        if (canonicalRoots.isEmpty()) return
        val uris = LinkedHashSet<String>()
        for (attachment in attachments) {
            if (attachment.fileUri.isNotBlank()) uris += attachment.fileUri
            if (attachment.previewUri.isNotBlank()) uris += attachment.previewUri
        }
        for (uriString in uris) {
            deleteOwnedFile(uriString, canonicalRoots)
        }
    }

    private fun canonicalOwnedRoots(): List<String> =
        ownedRootsProvider().mapNotNull { dir ->
            runCatching { dir.canonicalFile.path.trimEnd(File.separatorChar) + File.separator }
                .getOrNull()
        }.distinct()

    private fun deleteOwnedFile(uriString: String, canonicalRoots: List<String>) {
        val candidate = parseLocalFileUri(uriString) ?: return
        val canonicalFile = runCatching { candidate.canonicalFile }.getOrNull() ?: return
        val canonicalPath = canonicalFile.path
        val insideOwnedRoot = canonicalRoots.any { rootPrefix -> canonicalPath.startsWith(rootPrefix) }
        if (!insideOwnedRoot) return
        if (!canonicalFile.isFile) return
        runCatching { canonicalFile.delete() }
    }

    companion object {
        private val registeredDirs = CopyOnWriteArraySet<File>()

        /** Records the app's cache and files directories for production cleanup. */
        fun registerAppDirectories(context: Context) {
            val appContext = context.applicationContext ?: context
            appContext.cacheDir?.let(registeredDirs::add)
            appContext.filesDir?.let(registeredDirs::add)
        }

        internal fun resetRegisteredDirectoriesForTest() {
            registeredDirs.clear()
        }

        /**
         * Production releaser targeting the app's registered cache/files directories.
         * Destinations construct and pass `AppOwnedReviewAttachmentReleaser(context)` directly.
         */
        fun forRegisteredAppDirectories(): ReviewCommentAttachmentReleaser =
            AppOwnedReviewAttachmentReleaser { registeredDirs.toList() }

        /**
         * Parses only `file://` URIs without host, query, fragment, NUL, backslash, or `..` segments.
         * RN: apps/mobile/src/lib/composerAttachmentFiles.ts:35-49.
         */
        internal fun parseLocalFileUri(uriString: String): File? {
            val parsed = runCatching { URI(uriString) }.getOrNull() ?: return null
            if (!parsed.scheme.equals("file", ignoreCase = true)) return null
            if (!parsed.authority.isNullOrEmpty() || parsed.rawQuery != null || parsed.rawFragment != null) {
                return null
            }
            val path = parsed.path ?: return null
            if (path.isEmpty() || '\u0000' in path || '\\' in path) return null
            if (path.split('/').any { it == ".." }) return null
            return File(path)
        }
    }
}

/**
 * Copies or converts picked/pasted image streams into an app-owned cache directory so the sheet
 * owns its temporary files and [AppOwnedReviewAttachmentReleaser] can delete them without touching
 * user originals. Ownership and cancellation cleanup stay inside staging until handoff so
 * cancellation between copy completion and return never leaks a file.
 *
 * RN truth: apps/mobile/src/lib/composerImages.ts:288-370,574-582,1138-1221,1414-1476,
 * apps/mobile/src/lib/composerImageFit.ts:39-51,102-140, composerAttachmentFiles.ts.
 */
object ReviewCommentAttachmentStorage {
    private const val JPEG_QUALITY = 85
    private const val MAX_BYTE_LIMIT_SHRINKS = 3

    private sealed interface WriteOutcome {
        data class Written(val sizeBytes: Long) : WriteOutcome
        data class TooLarge(val sizeBytes: Long) : WriteOutcome
        data object Failed : WriteOutcome
    }

    suspend fun stageUriToCache(
        context: Context,
        sourceUri: Uri,
        attachmentId: String,
        displayName: String,
        maxBytes: Long = REVIEW_COMMENT_MAX_IMAGE_BYTES,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        onStagedUri: ((String) -> Unit)? = null,
    ): String? = when (
        val result = stageUriToCacheDetailed(
            context = context,
            sourceUri = sourceUri,
            attachmentId = attachmentId,
            displayName = displayName,
            mimeType = "image/jpeg",
            maxBytes = maxBytes,
            dispatcher = dispatcher,
            onStagedUri = onStagedUri,
        )
    ) {
        is ReviewCommentStagingResult.Staged -> result.fileUri
        is ReviewCommentStagingResult.TooLarge, ReviewCommentStagingResult.Failed -> null
    }

    suspend fun stageUriToCacheDetailed(
        context: Context,
        sourceUri: Uri,
        attachmentId: String,
        displayName: String,
        mimeType: String,
        maxBytes: Long = REVIEW_COMMENT_MAX_IMAGE_BYTES,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        onStagedUri: ((String) -> Unit)? = null,
    ): ReviewCommentStagingResult = stageToOwnedCacheFile(
        context = context,
        attachmentId = attachmentId,
        displayName = displayName,
        mimeType = mimeType,
        dispatcher = dispatcher,
        onStagedUri = onStagedUri,
    ) { appContext, dest ->
        val input = appContext.contentResolver.openInputStream(sourceUri) ?: return@stageToOwnedCacheFile WriteOutcome.Failed
        var total = 0L
        input.use { stream ->
            dest.outputStream().use { out ->
                val buffer = ByteArray(16 * 1024)
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val read = stream.read(buffer)
                    if (read <= 0) break
                    total += read.toLong()
                    if (total > maxBytes) {
                        return@stageToOwnedCacheFile WriteOutcome.TooLarge(total)
                    }
                    out.write(buffer, 0, read)
                }
            }
        }
        if (total <= 0L) WriteOutcome.Failed else WriteOutcome.Written(total)
    }

    /**
     * Decodes, EXIF-orients, scales, and encodes an unsupported image MIME or oversized photo to a
     * bounded JPEG directly inside an app-owned cache file.
     * RN truth: apps/mobile/src/lib/composerImages.ts:574-582,1167,1418-1446 and
     * apps/mobile/src/lib/composerImageFit.ts:39-51,102-140.
     */
    suspend fun stageConvertedJpegToCache(
        context: Context,
        sourceUri: Uri,
        attachmentId: String,
        displayName: String,
        maxBytes: Long = REVIEW_COMMENT_MAX_IMAGE_BYTES,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        onStagedUri: ((String) -> Unit)? = null,
    ): ReviewCommentStagingResult = stageToOwnedCacheFile(
        context = context,
        attachmentId = attachmentId,
        displayName = displayName,
        mimeType = "image/jpeg",
        dispatcher = dispatcher,
        onStagedUri = onStagedUri,
    ) { appContext, dest ->
        val scaled = ImageScalingHelper.decodeAndScaleFromUri(
            context = appContext,
            uri = sourceUri,
            maxDimensionPx = DEFAULT_MAX_IMAGE_DIMENSION_PX,
            dispatcher = dispatcher,
        ) ?: return@stageToOwnedCacheFile WriteOutcome.Failed
        var current = scaled.bitmap
        try {
            for (shrink in 0..MAX_BYTE_LIMIT_SHRINKS) {
                currentCoroutineContext().ensureActive()
                val ok = dest.outputStream().use { out ->
                    current.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, out)
                }
                if (!ok) return@stageToOwnedCacheFile WriteOutcome.Failed
                val writtenBytes = dest.length()
                if (writtenBytes <= 0L) return@stageToOwnedCacheFile WriteOutcome.Failed
                if (writtenBytes <= maxBytes) return@stageToOwnedCacheFile WriteOutcome.Written(writtenBytes)
                if (shrink == MAX_BYTE_LIMIT_SHRINKS) {
                    return@stageToOwnedCacheFile WriteOutcome.TooLarge(writtenBytes)
                }
                val scale = sqrt(maxBytes.toDouble() / writtenBytes.toDouble()) * 0.9
                val nextW = floor(current.width * scale).toInt().coerceAtLeast(1)
                val nextH = floor(current.height * scale).toInt().coerceAtLeast(1)
                if (nextW >= current.width && nextH >= current.height) {
                    return@stageToOwnedCacheFile WriteOutcome.TooLarge(writtenBytes)
                }
                val resized = Bitmap.createScaledBitmap(current, nextW, nextH, true)
                if (resized !== current) current.recycle()
                current = resized
            }
            WriteOutcome.Failed
        } finally {
            if (!current.isRecycled) current.recycle()
        }
    }

    private suspend fun stageToOwnedCacheFile(
        context: Context,
        attachmentId: String,
        displayName: String,
        mimeType: String,
        dispatcher: CoroutineDispatcher,
        onStagedUri: ((String) -> Unit)?,
        writer: suspend (Context, File) -> WriteOutcome,
    ): ReviewCommentStagingResult {
        val createdFile = AtomicReference<File?>(null)
        var handedOff = false
        try {
            val outcome = withContext(dispatcher) {
                ensureActive()
                val appContext = context.applicationContext ?: context
                AppOwnedReviewAttachmentReleaser.registerAppDirectories(appContext)
                val appCache = appContext.cacheDir ?: return@withContext WriteOutcome.Failed
                val dir = File(appCache, REVIEW_COMMENT_ATTACHMENT_DIR)
                if (!dir.exists() && !dir.mkdirs()) return@withContext WriteOutcome.Failed
                val safeName = displayName
                    .replace(Regex("[^A-Za-z0-9._-]"), "_")
                    .takeLast(64)
                    .ifBlank { "image.jpg" }
                val safeId = attachmentId.replace(Regex("[^A-Za-z0-9._-]"), "_").take(48)
                val dest = File(dir, "${UUID.randomUUID()}-$safeId-$safeName")
                createdFile.set(dest)
                try {
                    val written = writer(appContext, dest)
                    ensureActive()
                    if (written !is WriteOutcome.Written) {
                        createdFile.getAndSet(null)?.delete()
                    }
                    written
                } catch (cancelled: CancellationException) {
                    createdFile.getAndSet(null)?.delete()
                    throw cancelled
                } catch (_: Throwable) {
                    createdFile.getAndSet(null)?.delete()
                    WriteOutcome.Failed
                }
            }
            val writtenOutcome = when (outcome) {
                is WriteOutcome.Written -> outcome
                is WriteOutcome.TooLarge -> {
                    createdFile.getAndSet(null)?.delete()
                    return ReviewCommentStagingResult.TooLarge(outcome.sizeBytes)
                }
                WriteOutcome.Failed -> {
                    createdFile.getAndSet(null)?.delete()
                    return ReviewCommentStagingResult.Failed
                }
            }
            val dest = createdFile.get() ?: return ReviewCommentStagingResult.Failed
            if (!currentCoroutineContext().isActive) {
                createdFile.getAndSet(null)?.delete()
                throw CancellationException("Review attachment staging cancelled before handoff")
            }
            val stagedUri = Uri.fromFile(dest).toString()
            onStagedUri?.invoke(stagedUri)
            handedOff = true
            return ReviewCommentStagingResult.Staged(
                fileUri = stagedUri,
                mimeType = mimeType,
                sizeBytes = writtenOutcome.sizeBytes,
                displayName = displayName,
            )
        } catch (cancelled: CancellationException) {
            if (!handedOff) {
                createdFile.getAndSet(null)?.delete()
            }
            throw cancelled
        }
    }
}

object ReviewCommentAttachmentPolicy {
    fun isSupportedImageMimeType(mimeType: String): Boolean =
        mimeType.trim().lowercase() in REVIEW_COMMENT_SUPPORTED_IMAGE_MIME_TYPES

    fun isConvertibleImageMimeType(mimeType: String): Boolean {
        val normalized = mimeType.trim().lowercase()
        return normalized in REVIEW_COMMENT_SUPPORTED_IMAGE_MIME_TYPES ||
            normalized in REVIEW_COMMENT_CONVERTIBLE_IMAGE_MIME_TYPES
    }

    fun isImageMimeType(mimeType: String): Boolean =
        mimeType.trim().lowercase().startsWith("image/")

    /** RN truth: apps/mobile/src/lib/composerImages.ts:574-582 (`renderComposerPhoto`). */
    fun convertedJpegName(name: String): String {
        val trimmed = name.trim().ifEmpty { "image" }
        return if (Regex("\\.jpe?g$", RegexOption.IGNORE_CASE).containsMatchIn(trimmed)) {
            trimmed
        } else {
            "${trimmed.replace(Regex("\\.[^.]+$"), "")}.jpg"
        }
    }

    /** RN truth: apps/mobile/src/lib/composerImages.ts:1457 (`convertPastedImagesToAttachmentsNow`). */
    fun pastedImageName(mimeType: String): String {
        val subtype = mimeType.trim().lowercase().substringAfter('/', "png").ifBlank { "png" }
        return "pasted-image.$subtype"
    }

    /** Infers MIME type from filename or URI extension when ContentResolver returns null. */
    fun mimeTypeFromNameOrUri(uri: Uri, displayName: String? = null): String? {
        val candidates = listOfNotNull(displayName, uri.lastPathSegment)
        for (raw in candidates) {
            val ext = raw.substringAfterLast('.', "").trim().lowercase()
            if (ext.isEmpty() || ext == raw.trim().lowercase()) continue
            val mapped = when (ext) {
                "png" -> "image/png"
                "jpg", "jpeg" -> "image/jpeg"
                "gif" -> "image/gif"
                "webp" -> "image/webp"
                "heic" -> "image/heic"
                "heif" -> "image/heif"
                "bmp" -> "image/bmp"
                "tif", "tiff" -> "image/tiff"
                "svg" -> "image/svg+xml"
                "pdf" -> "application/pdf"
                "mp4", "m4v" -> "video/mp4"
                "mov" -> "video/quicktime"
                else -> runCatching { MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) }
                    .getOrNull()
                    ?.trim()
                    ?.lowercase()
            }
            if (!mapped.isNullOrBlank()) return mapped
        }
        return null
    }

    /**
     * Validates images chosen from the system photo picker.
     * RN: apps/mobile/src/lib/composerImages.ts:1038-1234.
     */
    fun validatePickedImages(
        candidates: List<ReviewCommentImageAttachment>,
        existingCount: Int,
    ): ReviewCommentAttachmentValidation {
        val remainingSlots = REVIEW_COMMENT_MAX_ATTACHMENTS - existingCount
        if (remainingSlots <= 0) {
            return ReviewCommentAttachmentValidation(
                accepted = emptyList(),
                rejected = candidates,
                error = "You can attach up to $REVIEW_COMMENT_MAX_ATTACHMENTS attachments per message.",
            )
        }
        val accepted = mutableListOf<ReviewCommentImageAttachment>()
        val rejected = mutableListOf<ReviewCommentImageAttachment>()
        var error: String? = null
        for (candidate in candidates) {
            if (accepted.size >= remainingSlots) {
                rejected += candidate
                error = "You can attach up to $REVIEW_COMMENT_MAX_ATTACHMENTS attachments per message."
                continue
            }
            val mime = candidate.mimeType.trim().lowercase()
            val name = candidate.name.trim().ifEmpty { "image" }
            when {
                mime.startsWith("video/") -> {
                    rejected += candidate
                    error = "Video attachments are unavailable here."
                }
                !isSupportedImageMimeType(mime) -> {
                    rejected += candidate
                    error = "Unsupported file type for '$name'."
                }
                candidate.sizeBytes > REVIEW_COMMENT_MAX_IMAGE_BYTES -> {
                    rejected += candidate
                    error = "'$name' exceeds the 10 MB attachment limit."
                }
                candidate.sizeBytes <= 0L || candidate.fileUri.isBlank() -> {
                    rejected += candidate
                    error = "Failed to read '$name'."
                }
                else -> accepted += candidate.copy(name = name, mimeType = mime)
            }
        }
        return ReviewCommentAttachmentValidation(accepted = accepted, rejected = rejected, error = error)
    }

    /**
     * Validates images pasted into the comment input via rich-content paste.
     * RN: apps/mobile/src/lib/composerImages.ts:1389-1492,
     * ReviewCommentComposerSheet.tsx:174-191.
     */
    fun validatePastedImages(
        candidates: List<ReviewCommentImageAttachment>,
        existingCount: Int,
    ): ReviewCommentAttachmentValidation {
        val remainingSlots = (REVIEW_COMMENT_MAX_ATTACHMENTS - existingCount).coerceAtLeast(0)
        val accepted = mutableListOf<ReviewCommentImageAttachment>()
        val rejected = mutableListOf<ReviewCommentImageAttachment>()
        var error: String? = null
        candidates.forEachIndexed { index, candidate ->
            if (index >= remainingSlots) {
                rejected += candidate
                return@forEachIndexed
            }
            val mime = candidate.mimeType.trim().lowercase()
            when {
                !isSupportedImageMimeType(mime) -> {
                    rejected += candidate
                    error = "Could not read a pasted image."
                }
                candidate.sizeBytes > REVIEW_COMMENT_MAX_IMAGE_BYTES -> {
                    rejected += candidate
                    error = "A pasted image exceeds the 10 MB attachment limit."
                }
                candidate.sizeBytes <= 0L || candidate.fileUri.isBlank() -> {
                    rejected += candidate
                    error = "Could not read a pasted image."
                }
                else -> accepted += candidate.copy(mimeType = mime)
            }
        }
        return ReviewCommentAttachmentValidation(accepted = accepted, rejected = rejected, error = error)
    }

    /**
     * Appends comment attachments into the thread composer insertion, enforcing the combined
     * message cap. RN: apps/mobile/src/state/thread-draft-review.ts:34-43.
     */
    fun appendToComposer(
        existing: List<ReviewCommentImageAttachment>,
        incoming: List<ReviewCommentImageAttachment>,
    ): ReviewCommentAttachmentCommit {
        if (incoming.isEmpty()) {
            return ReviewCommentAttachmentCommit(existing, emptyList(), overflowError = null)
        }
        val remaining = (REVIEW_COMMENT_MAX_ATTACHMENTS - existing.size).coerceAtLeast(0)
        val accepted = incoming.take(remaining)
        val rejected = incoming.drop(remaining)
        val overflowError = if (rejected.isNotEmpty()) {
            val count = rejected.size
            val verb = if (count == 1) " was" else "s were"
            "$count comment attachment$verb not added. Messages can contain at most $REVIEW_COMMENT_MAX_ATTACHMENTS attachments."
        } else {
            null
        }
        return ReviewCommentAttachmentCommit(
            attachments = existing + accepted,
            rejected = rejected,
            overflowError = overflowError,
        )
    }
}

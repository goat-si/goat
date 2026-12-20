package si.goat.mobile.features.threads.detail

import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.PhotoLibrary
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.ByteArrayOutputStream
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID
import kotlin.math.max
import kotlin.math.roundToInt

/** Default bounded photo attachment strip limits (mirrors iOS Wave 8E photo attachment sheet). */
const val DEFAULT_MAX_PHOTO_ATTACHMENTS: Int = 8
const val DEFAULT_MAX_PHOTO_FILE_BYTES: Long = 15L * 1024L * 1024L
const val DEFAULT_MAX_PHOTO_TOTAL_BYTES: Long = 40L * 1024L * 1024L
const val DEFAULT_MAX_IMAGE_DIMENSION_PX: Int = 2048
const val DEFAULT_THUMBNAIL_MAX_DIMENSION_PX: Int = 320

/** Allowed image MIME types accepted by [PhotoAttachmentDraftState]. */
val ALLOWED_PHOTO_MIME_TYPES: Set<String> = setOf(
    "image/jpeg",
    "image/jpg",
    "image/png",
    "image/webp",
    "image/heic",
    "image/heif",
    "image/gif",
)

/** Reason a candidate photo attachment was rejected by [PhotoAttachmentDraftState]. */
enum class AttachmentRejectionReason(val label: String) {
    INVALID_EMPTY_SIZE("Image file is empty or unreadable."),
    FILE_TOO_LARGE("Image exceeds the per-file size limit."),
    TOTAL_SIZE_EXCEEDED("Adding this image would exceed the total attachment size limit."),
    CAPACITY_REACHED("Maximum number of attachments reached."),
    DUPLICATE("This image is already attached."),
    UNSUPPORTED_MIME("Only standard image formats (JPEG, PNG, WebP, HEIC, GIF) are supported."),
}

/** One rejected candidate item with its safe display name and reason. */
data class AttachmentRejection(
    val displayName: String,
    val reason: AttachmentRejectionReason,
)

/** A validated draft photo attachment ready for the composer strip and lightbox preview. */
data class DraftPhotoAttachment(
    val id: String,
    val displayName: String,
    val uriString: String,
    val mimeType: String = "image/jpeg",
    val sizeBytes: Long,
    val widthPx: Int = 0,
    val heightPx: Int = 0,
    val thumbnail: ImageBitmap? = null,
    val contentHash: String? = null,
) {
    val sizeLabel: String
        get() = formatAttachmentByteSize(sizeBytes)

    fun toComposerAttachment(): ComposerAttachment = ComposerAttachment(
        id = id,
        name = displayName,
        kind = AttachmentKind.IMAGE,
        sizeLabel = sizeLabel,
    )
}

/** Result of attempting to add one or more [DraftPhotoAttachment]s to [PhotoAttachmentDraftState]. */
data class AttachmentAddResult(
    val nextState: PhotoAttachmentDraftState,
    val added: List<DraftPhotoAttachment>,
    val rejections: List<AttachmentRejection>,
)

/**
 * Pure, bounded draft photo attachment strip state.
 *
 * Enforces item cap ([maxCount]), per-file byte limit ([maxFileBytes]), total byte budget
 * ([maxTotalBytes]), image MIME allowlist, and duplicate suppression (by ID, normalized URI, or
 * content hash).
 */
data class PhotoAttachmentDraftState(
    val items: List<DraftPhotoAttachment> = emptyList(),
    val maxCount: Int = DEFAULT_MAX_PHOTO_ATTACHMENTS,
    val maxFileBytes: Long = DEFAULT_MAX_PHOTO_FILE_BYTES,
    val maxTotalBytes: Long = DEFAULT_MAX_PHOTO_TOTAL_BYTES,
) {
    val totalBytes: Long
        get() = items.sumOf { it.sizeBytes.coerceAtLeast(0L) }

    val remainingSlots: Int
        get() = (maxCount - items.size).coerceAtLeast(0)

    val isAtCapacity: Boolean
        get() = items.size >= maxCount

    fun add(candidate: DraftPhotoAttachment): AttachmentAddResult = addAll(listOf(candidate))

    fun addAll(candidates: List<DraftPhotoAttachment>): AttachmentAddResult {
        val mutable = items.toMutableList()
        val added = mutableListOf<DraftPhotoAttachment>()
        val rejections = mutableListOf<AttachmentRejection>()
        var runningBytes = totalBytes

        for (candidate in candidates) {
            val safeName = candidate.displayName.trim().ifEmpty { "photo.jpg" }
            val normalizedMime = candidate.mimeType.trim().lowercase(Locale.US)
            val normalizedUri = candidate.uriString.trim()
            val normalizedHash = candidate.contentHash?.trim()?.takeIf { it.isNotEmpty() }

            val rejection = when {
                mutable.size >= maxCount -> AttachmentRejectionReason.CAPACITY_REACHED
                candidate.sizeBytes <= 0L -> AttachmentRejectionReason.INVALID_EMPTY_SIZE
                normalizedMime.isNotEmpty() && normalizedMime !in ALLOWED_PHOTO_MIME_TYPES ->
                    AttachmentRejectionReason.UNSUPPORTED_MIME
                candidate.sizeBytes > maxFileBytes -> AttachmentRejectionReason.FILE_TOO_LARGE
                runningBytes + candidate.sizeBytes > maxTotalBytes -> AttachmentRejectionReason.TOTAL_SIZE_EXCEEDED
                isDuplicate(mutable, candidate.id, normalizedUri, normalizedHash) ->
                    AttachmentRejectionReason.DUPLICATE
                else -> null
            }

            if (rejection != null) {
                rejections += AttachmentRejection(displayName = safeName, reason = rejection)
            } else {
                val normalized = candidate.copy(
                    displayName = safeName,
                    uriString = normalizedUri,
                    mimeType = normalizedMime.ifEmpty { "image/jpeg" },
                    contentHash = normalizedHash,
                )
                mutable += normalized
                added += normalized
                runningBytes += normalized.sizeBytes
            }
        }

        return AttachmentAddResult(
            nextState = copy(items = mutable.toList()),
            added = added.toList(),
            rejections = rejections.toList(),
        )
    }

    fun remove(id: String): PhotoAttachmentDraftState =
        copy(items = items.filterNot { it.id == id })

    fun clear(): PhotoAttachmentDraftState = copy(items = emptyList())

    private fun isDuplicate(
        existing: List<DraftPhotoAttachment>,
        id: String,
        normalizedUri: String,
        normalizedHash: String?,
    ): Boolean = existing.any { item ->
        item.id == id ||
            (normalizedUri.isNotEmpty() && item.uriString == normalizedUri) ||
            (normalizedHash != null && item.contentHash != null && item.contentHash == normalizedHash)
    }
}

/**
 * Safe launch mode for Android Photo Picker.
 *
 * `ActivityResultContracts.PickMultipleVisualMedia(maxItems)` requires `maxItems >= 2`; when only
 * 1 slot remains we must launch single `PickVisualMedia` instead.
 */
sealed interface PhotoPickerLaunchMode {
    data object Disabled : PhotoPickerLaunchMode
    data object Single : PhotoPickerLaunchMode
    data class Multiple(val maxItems: Int) : PhotoPickerLaunchMode
}

fun resolvePhotoPickerLaunchMode(remainingSlots: Int): PhotoPickerLaunchMode = when {
    remainingSlots <= 0 -> PhotoPickerLaunchMode.Disabled
    remainingSlots == 1 -> PhotoPickerLaunchMode.Single
    else -> PhotoPickerLaunchMode.Multiple(maxItems = remainingSlots)
}

/** Formats byte counts into stable US-locale labels (`512 B`, `184 KB`, `2.5 MB`). */
fun formatAttachmentByteSize(bytes: Long): String {
    val safe = bytes.coerceAtLeast(0L)
    return when {
        safe < 1024L -> "$safe B"
        safe < 1024L * 1024L -> "${safe / 1024L} KB"
        else -> {
            val mb = safe.toDouble() / (1024.0 * 1024.0)
            String.format(Locale.US, "%.1f MB", mb)
        }
    }
}

/** Output of off-main-thread bitmap decode & scale in [ImageScalingHelper]. */
data class ScaledPhotoResult(
    val bitmap: Bitmap,
    val widthPx: Int,
    val heightPx: Int,
    val estimatedBytes: Long,
    val contentHash: String,
)

/**
 * Owned MediaStore output URI lifecycle helper for full-resolution `ActivityResultContracts.TakePicture()`.
 *
 * On Android 10+ (API 29+), inserting a pending row into `MediaStore.Images.Media` requires zero
 * storage permissions and zero `AndroidManifest.xml` FileProvider declarations, producing a genuine
 * readable `content://` URI. Cancelled captures delete the pending row cleanly.
 */
internal object CameraCaptureUriStore {
    fun createPendingCaptureUri(context: Context): Uri? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        val filename = "goat-capture-${UUID.randomUUID()}.jpg"
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, filename)
            put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg")
            put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/GOAT2")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        return runCatching {
            val collection = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            context.contentResolver.insert(collection, values)
        }.getOrNull()
    }

    fun finalizePendingCaptureUri(context: Context, uri: Uri): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return true
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.IS_PENDING, 0)
        }
        return runCatching { context.contentResolver.update(uri, values, null, null) > 0 }
            .getOrDefault(false)
    }

    fun deletePendingCaptureUri(context: Context, uri: Uri) {
        runCatching { context.contentResolver.delete(uri, null, null) }
    }
}

/**
 * Off-main-thread image decoding, EXIF orientation correction, source measurement, and
 * aspect-preserving downscaling helper.
 *
 * All heavy bitmap/stream I/O runs on [Dispatchers.IO] (injectable for tests); pure geometry
 * helpers [computeSampleSize] and [computeScaledDimensions] run on plain JVM tests.
 */
object ImageScalingHelper {

    fun computeSampleSize(
        srcWidth: Int,
        srcHeight: Int,
        maxDimensionPx: Int = DEFAULT_MAX_IMAGE_DIMENSION_PX,
    ): Int {
        if (srcWidth <= 0 || srcHeight <= 0 || maxDimensionPx <= 0) return 1
        var sampleSize = 1
        while ((srcWidth / sampleSize) > maxDimensionPx || (srcHeight / sampleSize) > maxDimensionPx) {
            sampleSize *= 2
        }
        return sampleSize
    }

    fun computeScaledDimensions(
        srcWidth: Int,
        srcHeight: Int,
        maxDimensionPx: Int = DEFAULT_MAX_IMAGE_DIMENSION_PX,
    ): Pair<Int, Int> {
        if (srcWidth <= 0 || srcHeight <= 0 || maxDimensionPx <= 0) return 0 to 0
        val longest = max(srcWidth, srcHeight)
        if (longest <= maxDimensionPx) return srcWidth to srcHeight
        val ratio = maxDimensionPx.toDouble() / longest.toDouble()
        val targetW = (srcWidth * ratio).roundToInt().coerceAtLeast(1)
        val targetH = (srcHeight * ratio).roundToInt().coerceAtLeast(1)
        return targetW to targetH
    }

    suspend fun scaleBitmapOffMainThread(
        bitmap: Bitmap,
        maxDimensionPx: Int = DEFAULT_MAX_IMAGE_DIMENSION_PX,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): ScaledPhotoResult = withContext(dispatcher) {
        val (targetW, targetH) = computeScaledDimensions(bitmap.width, bitmap.height, maxDimensionPx)
        val finalBitmap = if (targetW > 0 && targetH > 0 && (targetW != bitmap.width || targetH != bitmap.height)) {
            Bitmap.createScaledBitmap(bitmap, targetW, targetH, true)
        } else {
            bitmap
        }
        val encoded = compressJpegBytes(finalBitmap)
        ScaledPhotoResult(
            bitmap = finalBitmap,
            widthPx = finalBitmap.width,
            heightPx = finalBitmap.height,
            estimatedBytes = encoded.size.toLong(),
            contentHash = sha256Hex(encoded),
        )
    }

    /**
     * Two-pass off-main-thread decode + EXIF rotation + aspect-preserving scale from [uri].
     *
     * Note: `BitmapFactory.decodeStream` with `inJustDecodeBounds = true` returns `null` on success,
     * so we guard the stream itself and check `bounds.outWidth` / `bounds.outHeight`.
     */
    suspend fun decodeAndScaleFromUri(
        context: Context,
        uri: Uri,
        maxDimensionPx: Int = DEFAULT_MAX_IMAGE_DIMENSION_PX,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): ScaledPhotoResult? = withContext(dispatcher) {
        runCatching {
            val resolver = context.contentResolver
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            val boundsStream = resolver.openInputStream(uri) ?: return@withContext null
            boundsStream.use { BitmapFactory.decodeStream(it, null, bounds) }
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@withContext null

            val orientation = resolver.openInputStream(uri)?.use { exifStream ->
                runCatching {
                    ExifInterface(exifStream).getAttributeInt(
                        ExifInterface.TAG_ORIENTATION,
                        ExifInterface.ORIENTATION_NORMAL,
                    )
                }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
            } ?: ExifInterface.ORIENTATION_NORMAL

            val sampleSize = computeSampleSize(bounds.outWidth, bounds.outHeight, maxDimensionPx)
            val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
            val decodeStream = resolver.openInputStream(uri) ?: return@withContext null
            val decoded = decodeStream.use { BitmapFactory.decodeStream(it, null, decodeOpts) }
                ?: return@withContext null

            val oriented = applyExifOrientation(decoded, orientation)
            val (targetW, targetH) = computeScaledDimensions(oriented.width, oriented.height, maxDimensionPx)
            val scaled = if (targetW > 0 && targetH > 0 && (targetW != oriented.width || targetH != oriented.height)) {
                Bitmap.createScaledBitmap(oriented, targetW, targetH, true).also {
                    if (it !== oriented) oriented.recycle()
                }
            } else {
                oriented
            }
            val encoded = compressJpegBytes(scaled)
            ScaledPhotoResult(
                bitmap = scaled,
                widthPx = scaled.width,
                heightPx = scaled.height,
                estimatedBytes = encoded.size.toLong(),
                contentHash = sha256Hex(encoded),
            )
        }.getOrNull()
    }

    /**
     * Builds a [DraftPhotoAttachment] from a real readable [uri] on [dispatcher]:
     * - Checks MIME allowlist and measures true retained source bytes BEFORE decoding pixels so
     *   oversized or unsupported files never waste memory decoding thumbnails.
     * - Streams SHA-256 of the source bytes for accurate duplicate detection.
     * - Decodes a compact EXIF-oriented thumbnail ([thumbnailMaxDimensionPx], default 320px) for
     *   valid within-limit images.
     */
    suspend fun buildDraftAttachmentFromUri(
        context: Context,
        uri: Uri,
        maxFileBytes: Long = DEFAULT_MAX_PHOTO_FILE_BYTES,
        thumbnailMaxDimensionPx: Int = DEFAULT_THUMBNAIL_MAX_DIMENSION_PX,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): DraftPhotoAttachment? = withContext(dispatcher) {
        val resolver = context.contentResolver
        var displayName = "photo.jpg"
        var queriedSize = -1L

        runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (nameIdx >= 0) {
                            cursor.getString(nameIdx)?.takeIf { it.isNotBlank() }?.let { displayName = it }
                        }
                        val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                            queriedSize = cursor.getLong(sizeIdx)
                        }
                    }
                }
        }

        val mimeType = runCatching { resolver.getType(uri) }.getOrNull().orEmpty().ifBlank { "image/jpeg" }
        val normalizedMime = mimeType.trim().lowercase(Locale.US)
        if (normalizedMime !in ALLOWED_PHOTO_MIME_TYPES) {
            // Return lightweight metadata without decoding so PhotoAttachmentDraftState reports UNSUPPORTED_MIME.
            return@withContext DraftPhotoAttachment(
                id = "photo-${UUID.randomUUID()}",
                displayName = displayName,
                uriString = uri.toString(),
                mimeType = normalizedMime,
                sizeBytes = queriedSize.coerceAtLeast(1L),
            )
        }

        // Fast-reject oversized files before hashing or decoding pixels when queried size already exceeds limit.
        if (queriedSize > maxFileBytes) {
            return@withContext DraftPhotoAttachment(
                id = "photo-${UUID.randomUUID()}",
                displayName = displayName,
                uriString = uri.toString(),
                mimeType = normalizedMime,
                sizeBytes = queriedSize,
            )
        }

        // Stream-measure true source bytes and compute SHA-256 content hash of the retained source URI.
        val sourceMetrics = measureAndHashUriStream(context, uri, maxByteLimit = maxFileBytes)
            ?: return@withContext null
        val trueByteSize = if (sourceMetrics.byteCount > 0L) sourceMetrics.byteCount else queriedSize
        if (sourceMetrics.exceededLimit || trueByteSize > maxFileBytes) {
            return@withContext DraftPhotoAttachment(
                id = "photo-${UUID.randomUUID()}",
                displayName = displayName,
                uriString = uri.toString(),
                mimeType = normalizedMime,
                sizeBytes = trueByteSize.coerceAtLeast(maxFileBytes + 1L),
            )
        }

        // Read original image bounds without decoding pixels so widthPx/heightPx reflect the source image.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        val boundsStream = runCatching { resolver.openInputStream(uri) }.getOrNull() ?: return@withContext null
        boundsStream.use { BitmapFactory.decodeStream(it, null, bounds) }
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@withContext null

        val orientation = runCatching {
            resolver.openInputStream(uri)?.use { exifStream ->
                ExifInterface(exifStream).getAttributeInt(
                    ExifInterface.TAG_ORIENTATION,
                    ExifInterface.ORIENTATION_NORMAL,
                )
            }
        }.getOrNull() ?: ExifInterface.ORIENTATION_NORMAL

        val swappedAxes = orientation == ExifInterface.ORIENTATION_ROTATE_90 ||
            orientation == ExifInterface.ORIENTATION_ROTATE_270 ||
            orientation == ExifInterface.ORIENTATION_TRANSPOSE ||
            orientation == ExifInterface.ORIENTATION_TRANSVERSE
        val effectiveWidth = if (swappedAxes) bounds.outHeight else bounds.outWidth
        val effectiveHeight = if (swappedAxes) bounds.outWidth else bounds.outHeight

        // Compact EXIF-oriented thumbnail only (320px max) to avoid retaining 2048px bitmaps in RAM.
        val thumbResult = decodeAndScaleFromUri(
            context = context,
            uri = uri,
            maxDimensionPx = thumbnailMaxDimensionPx,
            dispatcher = dispatcher,
        )

        DraftPhotoAttachment(
            id = "photo-${UUID.randomUUID()}",
            displayName = displayName,
            uriString = uri.toString(),
            mimeType = normalizedMime,
            sizeBytes = trueByteSize,
            widthPx = effectiveWidth,
            heightPx = effectiveHeight,
            thumbnail = thumbResult?.bitmap?.asImageBitmap(),
            contentHash = sourceMetrics.sha256Hex,
        )
    }

    private data class UriStreamMetrics(
        val byteCount: Long,
        val sha256Hex: String?,
        val exceededLimit: Boolean,
    )

    private fun measureAndHashUriStream(
        context: Context,
        uri: Uri,
        maxByteLimit: Long,
    ): UriStreamMetrics? = runCatching {
        val stream = context.contentResolver.openInputStream(uri) ?: return@runCatching null
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(16 * 1024)
        var total = 0L
        var exceeded = false
        stream.use { input ->
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                total += read.toLong()
                if (maxByteLimit > 0L && total > maxByteLimit) {
                    exceeded = true
                    break
                }
                digest.update(buffer, 0, read)
            }
        }
        UriStreamMetrics(
            byteCount = total,
            sha256Hex = if (exceeded) null else bytesToHex(digest.digest()),
            exceededLimit = exceeded,
        )
    }.getOrNull()

    private fun applyExifOrientation(bitmap: Bitmap, orientation: Int): Bitmap {
        val matrix = Matrix()
        when (orientation) {
            ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
            ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
            ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
            ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
            ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
            ExifInterface.ORIENTATION_TRANSPOSE -> {
                matrix.postRotate(90f)
                matrix.postScale(-1f, 1f)
            }
            ExifInterface.ORIENTATION_TRANSVERSE -> {
                matrix.postRotate(270f)
                matrix.postScale(-1f, 1f)
            }
            else -> return bitmap
        }
        return runCatching {
            val transformed = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
            if (transformed !== bitmap) bitmap.recycle()
            transformed
        }.getOrDefault(bitmap)
    }

    private fun compressJpegBytes(bitmap: Bitmap): ByteArray {
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
        return out.toByteArray()
    }

    private fun sha256Hex(bytes: ByteArray): String =
        bytesToHex(MessageDigest.getInstance("SHA-256").digest(bytes))

    private fun bytesToHex(bytes: ByteArray): String {
        val hex = "0123456789abcdef"
        val chars = CharArray(bytes.size * 2)
        bytes.forEachIndexed { idx, b ->
            val v = b.toInt() and 0xFF
            chars[idx * 2] = hex[v ushr 4]
            chars[idx * 2 + 1] = hex[v and 0x0F]
        }
        return String(chars)
    }
}

/**
 * Formats a concise, user-facing summary for one or more [AttachmentRejection]s.
 */
internal fun formatAttachmentRejectionSummary(rejections: List<AttachmentRejection>): String? {
    if (rejections.isEmpty()) return null
    val first = rejections.first()
    return if (rejections.size == 1) {
        "${first.displayName}: ${first.reason.label}"
    } else {
        "${rejections.size} photos skipped (${first.reason.label})"
    }
}

/** Pure delivery decision after validating picked/captured candidates against [PhotoAttachmentDraftState]. */
internal data class PickerDeliveryDecision(
    val added: List<DraftPhotoAttachment>,
    val rejections: List<AttachmentRejection>,
    val shouldDismiss: Boolean,
    val inlineFeedback: String?,
)

internal fun resolvePickerDeliveryDecision(
    result: AttachmentAddResult,
    hasExternalRejectionSink: Boolean,
): PickerDeliveryDecision {
    val summary = formatAttachmentRejectionSummary(result.rejections)
    return when {
        result.added.isEmpty() -> PickerDeliveryDecision(
            added = emptyList(),
            rejections = result.rejections,
            shouldDismiss = false,
            inlineFeedback = summary ?: "Selected image could not be attached.",
        )

        result.rejections.isNotEmpty() && !hasExternalRejectionSink -> PickerDeliveryDecision(
            added = result.added,
            rejections = result.rejections,
            shouldDismiss = false,
            inlineFeedback = summary,
        )

        else -> PickerDeliveryDecision(
            added = result.added,
            rejections = result.rejections,
            shouldDismiss = true,
            inlineFeedback = null,
        )
    }
}

/**
 * Native Android Photo Picker (`PickVisualMedia` / `PickMultipleVisualMedia`) + full-resolution
 * Camera Capture (`TakePicture` with saved owned `content://` URI) bottom sheet (`ModalBottomSheet`)
 * adhering to Recessed Precision (`DESIGN.md §1.3, §10.2`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PhotoAttachmentPickerSheet(
    draftState: PhotoAttachmentDraftState,
    onAttachmentsPicked: (List<DraftPhotoAttachment>) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onAttachmentsRejected: ((List<AttachmentRejection>) -> Unit)? = null,
    onRequestCameraCapture: (() -> Unit)? = null,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var localError by remember { mutableStateOf<String?>(null) }
    var isProcessing by remember { mutableStateOf(false) }
    // Persisted via rememberSaveable so Activity recreation while the Camera app is open
    // never loses the pending capture URI or skips MediaStore cleanup.
    var pendingCameraUriString by rememberSaveable { mutableStateOf<String?>(null) }

    fun deliverValidatedCandidates(candidates: List<DraftPhotoAttachment>): AttachmentAddResult? {
        if (candidates.isEmpty()) {
            localError = "Unable to decode the selected image."
            return null
        }
        val result = draftState.addAll(candidates)
        val decision = resolvePickerDeliveryDecision(
            result = result,
            hasExternalRejectionSink = onAttachmentsRejected != null,
        )
        if (decision.rejections.isNotEmpty()) {
            onAttachmentsRejected?.invoke(decision.rejections)
        }
        if (decision.added.isNotEmpty()) {
            onAttachmentsPicked(decision.added)
        }
        localError = decision.inlineFeedback
        if (decision.shouldDismiss) {
            onDismiss()
        }
        return result
    }

    fun ingestUris(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            isProcessing = true
            localError = null
            try {
                val candidates = uris.map { uri ->
                    ImageScalingHelper.buildDraftAttachmentFromUri(
                        context = context,
                        uri = uri,
                        maxFileBytes = draftState.maxFileBytes,
                    ) ?: DraftPhotoAttachment(
                        id = "unreadable-${UUID.randomUUID()}",
                        displayName = "photo.jpg",
                        uriString = uri.toString(),
                        mimeType = "image/jpeg",
                        sizeBytes = 0L,
                    )
                }
                deliverValidatedCandidates(candidates)
            } finally {
                isProcessing = false
            }
        }
    }

    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = si.goat.mobile.features.threads.attach.DynamicPickVisualMediaContract,
    ) { uris ->
        if (uris.isNotEmpty()) ingestUris(uris)
    }

    val takePictureLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.TakePicture(),
    ) { captured ->
        val savedUriString = pendingCameraUriString ?: return@rememberLauncherForActivityResult
        val outputUri = runCatching { Uri.parse(savedUriString) }.getOrNull()
        if (outputUri == null) {
            pendingCameraUriString = null
            return@rememberLauncherForActivityResult
        }
        if (!captured) {
            pendingCameraUriString = null
            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
            return@rememberLauncherForActivityResult
        }
        scope.launch {
            isProcessing = true
            localError = null
            var published = false
            try {
                // Measure and validate the pending capture BEFORE publishing IS_PENDING = 0 into MediaStore.
                val attachment = ImageScalingHelper.buildDraftAttachmentFromUri(
                    context = context,
                    uri = outputUri,
                    maxFileBytes = draftState.maxFileBytes,
                )
                if (attachment == null) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                    }
                    localError = "Unable to read the captured photo."
                } else {
                    val validation = draftState.add(attachment)
                    if (validation.added.isEmpty()) {
                        withContext(NonCancellable + Dispatchers.IO) {
                            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                        }
                        deliverValidatedCandidates(listOf(attachment))
                    } else {
                        val finalized = withContext(NonCancellable + Dispatchers.IO) {
                            CameraCaptureUriStore.finalizePendingCaptureUri(context, outputUri)
                        }
                        if (!finalized) {
                            withContext(NonCancellable + Dispatchers.IO) {
                                CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                            }
                            localError = "Unable to save the captured photo."
                        } else {
                            published = true
                            deliverValidatedCandidates(listOf(attachment))
                        }
                    }
                }
            } finally {
                if (!published) {
                    withContext(NonCancellable + Dispatchers.IO) {
                        CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                    }
                }
                isProcessing = false
                pendingCameraUriString = null
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
        modifier = modifier,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "Add photo",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                // PHIL-02: silent at 0 attached; show tabular capacity counter once attachments exist.
                if (draftState.items.isNotEmpty()) {
                    Text(
                        text = "${draftState.items.size} / ${draftState.maxCount}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                }
            }

            if (localError != null) {
                GoatFeedbackBanner(
                    message = localError!!,
                    isDanger = true,
                    onDismiss = { localError = null },
                )
            }

            val launchMode = resolvePhotoPickerLaunchMode(draftState.remainingSlots)
            val canAttachMore = launchMode != PhotoPickerLaunchMode.Disabled && !isProcessing

            PhotoPickerActionRow(
                icon = Icons.Outlined.PhotoLibrary,
                title = "Photo library",
                subtitle = when (launchMode) {
                    PhotoPickerLaunchMode.Disabled -> "Attachment limit reached (${draftState.maxCount} max)"
                    PhotoPickerLaunchMode.Single -> "Choose 1 remaining photo"
                    is PhotoPickerLaunchMode.Multiple -> "Choose up to ${launchMode.maxItems} photos"
                },
                enabled = canAttachMore,
                onClick = {
                    val request = PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                    runCatching {
                        when (launchMode) {
                            PhotoPickerLaunchMode.Disabled -> Unit
                            PhotoPickerLaunchMode.Single -> photoPickerLauncher.launch(
                                si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput(
                                    request = request,
                                    maxItems = 1,
                                ),
                            )
                            is PhotoPickerLaunchMode.Multiple -> photoPickerLauncher.launch(
                                si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput(
                                    request = request,
                                    maxItems = launchMode.maxItems,
                                ),
                            )
                        }
                    }.onFailure {
                        localError = "Photo library picker is unavailable on this device."
                    }
                },
            )

            PhotoPickerActionRow(
                icon = Icons.Outlined.PhotoCamera,
                title = "Take photo",
                subtitle = if (canAttachMore) {
                    "Capture a full-resolution photo with the camera"
                } else {
                    "Remove an attachment before capturing another photo"
                },
                enabled = canAttachMore,
                onClick = {
                    if (onRequestCameraCapture != null) {
                        onRequestCameraCapture()
                    } else {
                        val outputUri = createCameraOutputUri(context)
                        if (outputUri == null) {
                            localError = "Camera capture output is unavailable on this device."
                            return@PhotoPickerActionRow
                        }
                        pendingCameraUriString = outputUri.toString()
                        runCatching {
                            takePictureLauncher.launch(outputUri)
                        }.onFailure {
                            pendingCameraUriString = null
                            CameraCaptureUriStore.deletePendingCaptureUri(context, outputUri)
                            localError = "No camera app is available on this device."
                        }
                    }
                },
            )
        }
    }
}

@Composable
private fun PhotoPickerActionRow(
    icon: ImageVector,
    title: String,
    subtitle: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = if (enabled) colors.foreground else colors.foregroundTertiary,
                modifier = Modifier.size(22.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (enabled) colors.foreground else colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/**
 * Bounded horizontal draft photo attachment strip with `>= 48dp` preview and remove targets,
 * size/capacity feedback, and lightbox preview hook.
 */
@Composable
fun PhotoAttachmentDraftStrip(
    state: PhotoAttachmentDraftState,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
    onPreview: ((DraftPhotoAttachment, Int) -> Unit)? = null,
    rejectionMessage: String? = null,
    onDismissRejection: (() -> Unit)? = null,
) {
    if (state.items.isEmpty() && rejectionMessage == null) return

    val colors = GoatTheme.colors
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (rejectionMessage != null) {
            GoatFeedbackBanner(
                message = rejectionMessage,
                isWarning = true,
                onDismiss = onDismissRejection,
            )
        }

        if (state.items.isNotEmpty()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "${state.items.size} / ${state.maxCount} photos",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = formatAttachmentByteSize(state.totalBytes),
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }

            LazyRow(
                contentPadding = PaddingValues(horizontal = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                items(
                    items = state.items,
                    key = { it.id },
                ) { item ->
                    val index = state.items.indexOf(item)
                    DraftPhotoTile(
                        item = item,
                        onPreview = onPreview?.let { callback -> { callback(item, index) } },
                        onRemove = { onRemove(item.id) },
                    )
                }
            }
        }
    }
}

@Composable
private fun DraftPhotoTile(
    item: DraftPhotoAttachment,
    onPreview: (() -> Unit)?,
    onRemove: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tileShape = RoundedCornerShape(14.dp)

    Surface(
        shape = tileShape,
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.height(88.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(start = 6.dp, top = 6.dp, bottom = 6.dp, end = 2.dp),
        ) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(72.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(colors.screen)
                    .then(
                        if (onPreview != null) {
                            Modifier
                                .clickable(role = Role.Button, onClick = onPreview)
                                .semantics {
                                    contentDescription = "Preview ${item.displayName}, ${item.sizeLabel}"
                                }
                        } else {
                            Modifier
                        },
                    ),
            ) {
                if (item.thumbnail != null) {
                    Image(
                        bitmap = item.thumbnail,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                } else {
                    Icon(
                        imageVector = Icons.Outlined.Image,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }

            Column(
                modifier = Modifier
                    .padding(start = 8.dp)
                    .heightIn(min = GoatTokens.MinTouchTarget),
                verticalArrangement = Arrangement.Center,
            ) {
                Text(
                    text = item.displayName,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Spacer(modifier = Modifier.height(2.dp))
                Text(
                    text = item.sizeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }

            IconButton(
                onClick = onRemove,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .size(24.dp)
                        .background(colors.card, CircleShape),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Remove ${item.displayName}",
                        tint = colors.foreground,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
        }
    }
}

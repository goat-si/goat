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
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID
import kotlin.math.max
import kotlin.math.roundToInt
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment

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

    fun remove(id: String): PhotoAttachmentDraftState = copy(items = items.filterNot { it.id == id })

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
        else -> String.format(Locale.US, "%.1f MB", safe.toDouble() / (1024.0 * 1024.0))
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
        val values = ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }
        return runCatching { context.contentResolver.update(uri, values, null, null) > 0 }.getOrDefault(false)
    }

    fun deletePendingCaptureUri(context: Context, uri: Uri) {
        runCatching { context.contentResolver.delete(uri, null, null) }
    }
}

/**
 * Off-main-thread image decoding, EXIF orientation correction, source measurement, and
 * aspect-preserving downscaling helper.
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
        return (srcWidth * ratio).roundToInt().coerceAtLeast(1) to (srcHeight * ratio).roundToInt().coerceAtLeast(1)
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

            val orientation = readExifOrientation(context, uri)
            val sampleSize = computeSampleSize(bounds.outWidth, bounds.outHeight, maxDimensionPx)
            val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sampleSize }
            val decodeStream = resolver.openInputStream(uri) ?: return@withContext null
            val decoded = decodeStream.use { BitmapFactory.decodeStream(it, null, decodeOpts) } ?: return@withContext null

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
                        if (nameIdx >= 0) cursor.getString(nameIdx)?.takeIf { it.isNotBlank() }?.let { displayName = it }
                        val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) queriedSize = cursor.getLong(sizeIdx)
                    }
                }
        }

        val normalizedMime = runCatching { resolver.getType(uri) }.getOrNull().orEmpty().ifBlank { "image/jpeg" }
            .trim().lowercase(Locale.US)
        if (normalizedMime !in ALLOWED_PHOTO_MIME_TYPES) {
            return@withContext DraftPhotoAttachment(
                id = "photo-${UUID.randomUUID()}",
                displayName = displayName,
                uriString = uri.toString(),
                mimeType = normalizedMime,
                sizeBytes = queriedSize.coerceAtLeast(1L),
            )
        }
        if (queriedSize > maxFileBytes) {
            return@withContext DraftPhotoAttachment(
                id = "photo-${UUID.randomUUID()}",
                displayName = displayName,
                uriString = uri.toString(),
                mimeType = normalizedMime,
                sizeBytes = queriedSize,
            )
        }

        val sourceMetrics = measureAndHashUriStream(context, uri, maxByteLimit = maxFileBytes) ?: return@withContext null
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

        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        val boundsStream = runCatching { resolver.openInputStream(uri) }.getOrNull() ?: return@withContext null
        boundsStream.use { BitmapFactory.decodeStream(it, null, bounds) }
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@withContext null

        val orientation = readExifOrientation(context, uri)
        val swappedAxes = orientation == ExifInterface.ORIENTATION_ROTATE_90 ||
            orientation == ExifInterface.ORIENTATION_ROTATE_270 ||
            orientation == ExifInterface.ORIENTATION_TRANSPOSE ||
            orientation == ExifInterface.ORIENTATION_TRANSVERSE
        val effectiveWidth = if (swappedAxes) bounds.outHeight else bounds.outWidth
        val effectiveHeight = if (swappedAxes) bounds.outWidth else bounds.outHeight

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

    private fun readExifOrientation(context: Context, uri: Uri): Int = runCatching {
        context.contentResolver.openInputStream(uri)?.use { exifStream ->
            ExifInterface(exifStream).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
        }
    }.getOrNull() ?: ExifInterface.ORIENTATION_NORMAL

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

/** Formats a concise, user-facing summary for one or more [AttachmentRejection]s. */
internal fun formatAttachmentRejectionSummary(rejections: List<AttachmentRejection>, tr: (String) -> String = { it }): String? {
    if (rejections.isEmpty()) return null
    val first = rejections.first()
    return if (rejections.size == 1) {
        "${first.displayName}: ${tr(first.reason.label)}"
    } else {
        tr("${rejections.size} photos skipped (${first.reason.label})")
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

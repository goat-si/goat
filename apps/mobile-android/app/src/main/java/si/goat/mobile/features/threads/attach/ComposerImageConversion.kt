package si.goat.mobile.features.threads.attach

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.Build
import androidx.annotation.RequiresApi
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.InputStream
import java.nio.ByteBuffer
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt
import kotlin.math.sqrt
import si.goat.mobile.features.threads.detail.DurableAttachmentCopies

/**
 * Turns a photo the providers cannot take into one they can: an upright JPEG of at most [COMPOSER_MAX_IMAGE_BYTES]
 * (RN renderPhoto, apps/mobile/src/lib/composerImageFit.ts).
 */
internal object ComposerImageConversion {
    /** IMAGE_ATTACHMENT_MAX_EDGE (packages/goat2-client/src/shared/imageAttachmentSize.ts). */
    const val MAX_EDGE = 2000
    private const val JPEG_QUALITY = 85
    private const val MAX_SHRINKS = 3

    private val HEIC_TYPES = setOf("image/heic", "image/heif", "image/heic-sequence", "image/heif-sequence")

    /** Phones save photos as HEIC; no provider reads it. */
    fun isHeic(name: String, mimeType: String?): Boolean {
        val type = mimeType?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (type in HEIC_TYPES) return true
        val untyped = type.isEmpty() || '*' in type || type == "application/octet-stream"
        return untyped && name.substringAfterLast('.', "").lowercase(Locale.ROOT) in setOf("heic", "heif")
    }

    /** A JPEG would keep only the first picture of an animation (RN fitComposerImage leaves both types alone too). */
    fun canBeAnimated(name: String, mimeType: String?): Boolean {
        val type = mimeType?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (type.startsWith("image/") && '*' !in type) return type == "image/gif" || type == "image/webp"
        return name.substringAfterLast('.', "").lowercase(Locale.ROOT) in setOf("gif", "webp")
    }

    fun jpegName(name: String): String = when (name.substringAfterLast('.', "").lowercase(Locale.ROOT)) {
        "jpg", "jpeg" -> name
        else -> name.substringBeforeLast('.').ifBlank { "photo" } + ".jpg"
    }

    /** Null when this phone cannot decode the photo; the caller then keeps the original. */
    fun toJpeg(context: Context, uri: Uri): ByteArray? = encode(
        modern = { decodeUpright(ImageDecoder.createSource(context.contentResolver, uri)) },
        open = { context.contentResolver.openInputStream(uri) },
    )

    fun toJpeg(bytes: ByteArray): ByteArray? = encode(
        modern = { decodeUpright(ImageDecoder.createSource(ByteBuffer.wrap(bytes))) },
        open = { ByteArrayInputStream(bytes) },
    )

    fun toJpeg(file: File): ByteArray? = encode(
        modern = { decodeUpright(ImageDecoder.createSource(file)) },
        open = { FileInputStream(file) },
    )

    /** [candidate] as a JPEG file of this app when it is HEIC, or, with [resize], when it is over the image limit. */
    fun fit(context: Context, uri: Uri, candidate: CandidateAttachmentInput, resize: Boolean): CandidateAttachmentInput {
        if (candidate.unreadable || candidate.isVideo || !candidate.isImage) return candidate
        val tooLarge = resize && candidate.sizeBytes > COMPOSER_MAX_IMAGE_BYTES && !canBeAnimated(candidate.name, candidate.mimeType)
        if (!tooLarge && !isHeic(candidate.name, candidate.mimeType)) return candidate
        val jpeg = toJpeg(context, uri) ?: return candidate
        val file = DurableAttachmentCopies.saveConverted(context, jpeg) ?: return candidate
        return candidate.copy(
            name = jpegName(candidate.name),
            uriString = Uri.fromFile(file).toString(),
            mimeType = "image/jpeg",
            sizeBytes = jpeg.size.toLong(),
        )
    }

    // Catching Throwable covers a picture that needs more memory than the app has.
    private fun encode(modern: () -> Bitmap?, open: () -> InputStream?): ByteArray? {
        var bitmap = (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) runCatching(modern).getOrNull() else null)
            ?: runCatching { decodeLegacy(open) }.getOrNull()
            ?: return null
        return runCatching {
            repeat(MAX_SHRINKS + 1) {
                val bytes = compress(bitmap)
                if (bytes.isNotEmpty() && bytes.size <= COMPOSER_MAX_IMAGE_BYTES) return@runCatching bytes
                // The encoded size follows the pixel count, so each edge shrinks by the square root, with some headroom.
                bitmap = scaled(bitmap, sqrt(COMPOSER_MAX_IMAGE_BYTES.toDouble() / bytes.size.coerceAtLeast(1)) * 0.9)
            }
            null
        }.getOrNull()
    }

    /** ImageDecoder reads HEIC and turns the picture upright by itself. */
    @RequiresApi(Build.VERSION_CODES.P)
    private fun decodeUpright(source: ImageDecoder.Source): Bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        val ratio = MAX_EDGE.toDouble() / max(info.size.width, info.size.height)
        if (ratio < 1.0) decoder.setTargetSize(edge(info.size.width, ratio), edge(info.size.height, ratio))
    }

    private fun decodeLegacy(open: () -> InputStream?): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        open()?.use { BitmapFactory.decodeStream(it, null, bounds) }
        val longest = max(bounds.outWidth, bounds.outHeight)
        if (longest <= 0) return null
        val options = BitmapFactory.Options().apply {
            inSampleSize = 1
            while (longest / (inSampleSize * 2) >= MAX_EDGE) inSampleSize *= 2
        }
        val decoded = open()?.use { BitmapFactory.decodeStream(it, null, options) } ?: return null
        val matrix = Matrix()
        val ratio = MAX_EDGE.toDouble() / max(decoded.width, decoded.height)
        if (ratio < 1.0) matrix.postScale(ratio.toFloat(), ratio.toFloat())
        val orientation = runCatching {
            open()?.use { ExifInterface(it).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL) }
        }.getOrNull()
        when (orientation) {
            ExifInterface.ORIENTATION_ROTATE_90, ExifInterface.ORIENTATION_TRANSPOSE -> matrix.postRotate(90f)
            ExifInterface.ORIENTATION_ROTATE_180, ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postRotate(180f)
            ExifInterface.ORIENTATION_ROTATE_270, ExifInterface.ORIENTATION_TRANSVERSE -> matrix.postRotate(270f)
        }
        when (orientation) {
            ExifInterface.ORIENTATION_FLIP_HORIZONTAL, ExifInterface.ORIENTATION_FLIP_VERTICAL,
            ExifInterface.ORIENTATION_TRANSPOSE, ExifInterface.ORIENTATION_TRANSVERSE,
            -> matrix.postScale(-1f, 1f)
        }
        return if (matrix.isIdentity) decoded else Bitmap.createBitmap(decoded, 0, 0, decoded.width, decoded.height, matrix, true)
    }

    private fun scaled(bitmap: Bitmap, ratio: Double): Bitmap =
        Bitmap.createScaledBitmap(bitmap, edge(bitmap.width, ratio), edge(bitmap.height, ratio), true)

    private fun edge(size: Int, ratio: Double): Int = (size * ratio).roundToInt().coerceAtLeast(1)

    private fun compress(bitmap: Bitmap): ByteArray {
        // JPEG has no transparency and would show it black.
        val opaque = if (!bitmap.hasAlpha()) bitmap else Bitmap.createBitmap(bitmap.width, bitmap.height, Bitmap.Config.ARGB_8888).also {
            Canvas(it).run {
                drawColor(Color.WHITE)
                drawBitmap(bitmap, 0f, 0f, null)
            }
        }
        return ByteArrayOutputStream().also { check(opaque.compress(Bitmap.CompressFormat.JPEG, JPEG_QUALITY, it)) }.toByteArray()
    }
}

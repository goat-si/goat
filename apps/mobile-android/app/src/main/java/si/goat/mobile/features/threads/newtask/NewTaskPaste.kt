package si.goat.mobile.features.threads.newtask

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.util.UUID
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.CandidateAttachmentInput
import si.goat.mobile.features.threads.attach.ComposerImageConversion
import si.goat.mobile.features.threads.attach.formatComposerAttachmentSize

private val PASTEABLE_IMAGE_TYPES = setOf(
    "image/png", "image/jpeg", "image/gif", "image/webp", "image/heic", "image/heif",
    "image/svg+xml", "image/bmp", "image/x-ms-bmp", "image/tiff", "image/avif",
)

/**
 * Pasted images as draft attachments; a type the host cannot take is left out. A photo over 10 MB is made smaller, as a
 * picked one is, and only one that cannot be (an animation, a drawing) is left out. Reads and decodes the files, so not for
 * the main thread.
 */
internal fun pastedImageAttachments(context: Context, uris: List<Uri>): List<ComposerAttachment> = uris.mapNotNull { uri ->
    val type = runCatching { context.contentResolver.getType(uri) }.getOrNull()?.lowercase()?.replace("image/jpg", "image/jpeg")
    if (type !in PASTEABLE_IMAGE_TYPES) return@mapNotNull null
    var name: String? = null
    var size = 0L
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { row ->
            if (row.moveToFirst()) {
                name = row.getString(0)
                size = if (row.isNull(1)) 0L else row.getLong(1)
            }
        }
    }
    val candidate = CandidateAttachmentInput(
        id = "paste-${UUID.randomUUID()}",
        name = name?.takeIf { it.isNotBlank() } ?: "pasted-image.${type!!.substringAfter('/')}",
        uriString = uri.toString(),
        mimeType = type,
        sizeBytes = if (size > 0L) size else measuredSize(context, uri),
        isImage = true,
    )
    val fitted = ComposerImageConversion.fit(context, uri, candidate, resize = true)
    if (fitted.sizeBytes > COMPOSER_MAX_IMAGE_BYTES) return@mapNotNull null
    ComposerAttachment(
        id = fitted.id,
        name = fitted.name,
        kind = AttachmentKind.IMAGE,
        sizeLabel = if (fitted.sizeBytes > 0L) formatComposerAttachmentSize(fitted.sizeBytes) else "",
        uriString = fitted.uriString,
        mimeType = fitted.mimeType,
        sizeBytes = fitted.sizeBytes,
    )
}

/** The size of a file whose app does not tell it, read up to just over the limit; 0 when it cannot be read here. */
private fun measuredSize(context: Context, uri: Uri): Long = runCatching {
    context.contentResolver.openInputStream(uri)?.use { input ->
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (total <= COMPOSER_MAX_IMAGE_BYTES) {
            val read = input.read(buffer)
            if (read < 0) break
            total += read
        }
        total
    }
}.getOrNull() ?: 0L

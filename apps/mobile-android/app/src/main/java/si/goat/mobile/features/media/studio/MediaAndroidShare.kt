package si.goat.mobile.features.media.studio

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.features.richcontent.RichContentSharing

/** Matches RN `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES` (`packages/contracts/src/chatAttachment.ts:15`). */
internal const val MEDIA_MAX_IMAGE_BYTES: Int = 10 * 1024 * 1024
private const val PICKED_IMAGE_CHUNK_BYTES: Int = 64 * 1024
private val SUPPORTED_PICKED_IMAGE_MIMES = setOf("image/gif", "image/jpeg", "image/png", "image/webp")

internal sealed interface PickedImageReadResult {
    data class Success(
        val bytes: ByteArray,
        val mimeType: String,
        val displayName: String,
    ) : PickedImageReadResult {
        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is Success) return false
            return mimeType == other.mimeType && displayName == other.displayName && bytes.contentEquals(other.bytes)
        }

        override fun hashCode(): Int {
            var result = bytes.contentHashCode()
            result = 31 * result + mimeType.hashCode()
            result = 31 * result + displayName.hashCode()
            return result
        }
    }

    data class TooLarge(val displayName: String, val message: MediaText) : PickedImageReadResult
    data class UnsupportedType(val displayName: String, val message: MediaText) : PickedImageReadResult
    data class Unreadable(val displayName: String, val message: MediaText) : PickedImageReadResult
}

/**
 * Android system share sheet helper porting `mobileMediaShare.ts` using the app's existing
 * `FileProvider` cache (`RichContentSharing`) so sharing works on API 24-35+ without polluting
 * the user's Photos gallery via MediaStore.
 */
internal suspend fun prepareShareMediaFileUri(
    context: Context,
    hostCalls: MediaHostCalls,
    environmentId: String,
    item: MediaLibraryItem,
): Result<Pair<Uri, String>> = withContext(Dispatchers.IO) {
    val url = item.url?.takeIf { it.isNotBlank() }
        ?: return@withContext Result.failure(IllegalStateException(context.getString(R.string.a8_media_unavailable)))
    val payload = when (val fetched = hostCalls.fetchMediaBytes(environmentId, url)) {
        is CoreValueResult.Success -> fetched.value
        is CoreValueResult.Failure -> return@withContext Result.failure(IllegalStateException(fetched.message))
    }
    val mimeType = item.mimeType.substringBefore(';').trim()
        .ifEmpty { payload.mimeType.ifEmpty { if (item.kind == MediaKind.VIDEO) "video/mp4" else "image/png" } }
    val shareUri = saveMediaBytesToShareCache(
        context = context,
        bytes = payload.bytes,
        fileName = sanitizeShareFileName(item.fileName),
    ) ?: return@withContext Result.failure(IllegalStateException(context.getString(R.string.a8_media_err_share_prepare)))
    Result.success(shareUri to mimeType)
}

suspend fun shareMediaItem(
    context: Context,
    hostCalls: MediaHostCalls,
    environmentId: String,
    item: MediaLibraryItem,
): Result<Unit> = withContext(Dispatchers.IO) {
    val (shareUri, mimeType) = prepareShareMediaFileUri(context, hostCalls, environmentId, item)
        .getOrElse { return@withContext Result.failure(it) }

    withContext(Dispatchers.Main) {
        val shareIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, shareUri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val chooser = Intent.createChooser(shareIntent, item.fileName).apply {
            if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { context.startActivity(chooser) }
    }
}

private fun saveMediaBytesToShareCache(
    context: Context,
    bytes: ByteArray,
    fileName: String,
): Uri? = runCatching {
    val folder = File(context.cacheDir, "rich-content-shares")
    RichContentSharing.staleShareFolders(folder.listFiles()?.toList().orEmpty(), System.currentTimeMillis())
        .forEach { it.deleteRecursively() }
    val dir = File(folder, UUID.randomUUID().toString()).apply { mkdirs() }
    val file = File(dir, RichContentSharing.safeFileName(fileName)).apply { writeBytes(bytes) }
    FileProvider.getUriForFile(context, RichContentSharing.authority(context), file)
}.getOrNull()

/**
 * Streams a picked image with a hard byte cap ([MEDIA_MAX_IMAGE_BYTES] = 10 MiB), stopping as soon
 * as the stream exceeds the cap and returning RN's exact error copy (`composerImages.ts`).
 */
internal fun readBoundedImageStream(
    input: InputStream,
    mimeType: String,
    displayName: String = "image",
    maxBytes: Int = MEDIA_MAX_IMAGE_BYTES,
): PickedImageReadResult {
    val name = displayName.trim().ifEmpty { "image" }
    val normalizedMime = normalizePickedImageMime(mimeType)
    if (normalizedMime !in SUPPORTED_PICKED_IMAGE_MIMES) {
        return PickedImageReadResult.UnsupportedType(
            displayName = name,
            message = MediaText.Res(R.string.a8_media_pick_unsupported_type, name),
        )
    }
    if (maxBytes <= 0) {
        return PickedImageReadResult.TooLarge(
            displayName = name,
            message = MediaText.Res(R.string.a8_media_pick_too_large, name),
        )
    }
    return try {
        val out = ByteArrayOutputStream(minOf(PICKED_IMAGE_CHUNK_BYTES, maxBytes))
        val buffer = ByteArray(PICKED_IMAGE_CHUNK_BYTES)
        var totalRead = 0
        while (true) {
            val remaining = maxBytes - totalRead
            val toRead = minOf(buffer.size, remaining + 1)
            val read = input.read(buffer, 0, toRead)
            if (read <= 0) break
            if (totalRead + read > maxBytes) {
                return PickedImageReadResult.TooLarge(
                    displayName = name,
                    message = MediaText.Res(R.string.a8_media_pick_too_large, name),
                )
            }
            out.write(buffer, 0, read)
            totalRead += read
        }
        if (totalRead <= 0) {
            PickedImageReadResult.Unreadable(
                displayName = name,
                message = MediaText.Res(R.string.a8_media_pick_unreadable, name),
            )
        } else {
            PickedImageReadResult.Success(
                bytes = out.toByteArray(),
                mimeType = normalizedMime,
                displayName = name,
            )
        }
    } catch (_: Throwable) {
        PickedImageReadResult.Unreadable(
            displayName = name,
            message = MediaText.Res(R.string.a8_media_pick_unreadable, name),
        )
    }
}

internal suspend fun readPickedImageFromUri(
    context: Context,
    uri: Uri,
    maxBytes: Int = MEDIA_MAX_IMAGE_BYTES,
): PickedImageReadResult = withContext(Dispatchers.IO) {
    val resolver = context.contentResolver
    var displayName = uri.lastPathSegment?.substringAfterLast('/')?.trim().orEmpty().ifEmpty { "image" }
    var reportedSize: Long? = null
    runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        val queried = cursor.getString(nameIdx)?.trim().orEmpty()
                        if (queried.isNotEmpty()) displayName = queried
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        reportedSize = cursor.getLong(sizeIdx)
                    }
                }
            }
    }

    val mime = normalizePickedImageMime(
        runCatching { resolver.getType(uri) }.getOrNull() ?: inferImageMimeFromName(displayName),
    )
    if (mime !in SUPPORTED_PICKED_IMAGE_MIMES) {
        return@withContext PickedImageReadResult.UnsupportedType(
            displayName = displayName,
            message = MediaText.Res(R.string.a8_media_pick_unsupported_type, displayName),
        )
    }
    if (reportedSize != null && reportedSize!! > maxBytes.toLong()) {
        return@withContext PickedImageReadResult.TooLarge(
            displayName = displayName,
            message = MediaText.Res(R.string.a8_media_pick_too_large, displayName),
        )
    }
    val stream = runCatching { resolver.openInputStream(uri) }.getOrNull()
        ?: return@withContext PickedImageReadResult.Unreadable(
            displayName = displayName,
            message = MediaText.Res(R.string.a8_media_pick_unreadable, displayName),
        )
    stream.use { input ->
        readBoundedImageStream(
            input = input,
            mimeType = mime,
            displayName = displayName,
            maxBytes = maxBytes,
        )
    }
}

private fun normalizePickedImageMime(raw: String): String {
    val base = raw.substringBefore(';').trim().lowercase(Locale.US)
    return if (base == "image/jpg") "image/jpeg" else base
}

private fun inferImageMimeFromName(name: String): String = when (name.substringAfterLast('.', "").lowercase(Locale.US)) {
    "jpg", "jpeg" -> "image/jpeg"
    "png" -> "image/png"
    "webp" -> "image/webp"
    "gif" -> "image/gif"
    else -> "application/octet-stream"
}

private fun sanitizeShareFileName(name: String): String {
    val base = name.substringAfterLast('/').substringAfterLast('\\').trim()
    val clean = base.map { ch -> if (ch.code < 32 || ch.code in 127..159) '_' else ch }.joinToString("")
    return clean.ifBlank { "media" }
}

package si.goat.mobile.features.media

import android.app.Activity
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.MediaHostCalls
import si.goat.mobile.core.MediaKind
import si.goat.mobile.core.MediaLibraryItem

/**
 * Android system share sheet & MediaStore helper porting `mobileMediaShare.ts` and
 * `lib/attachmentDownload.ts` without any new dependency or manifest FileProvider changes.
 */
suspend fun shareMediaItem(
    context: Context,
    hostCalls: MediaHostCalls,
    environmentId: String,
    item: MediaLibraryItem,
): Result<Unit> = withContext(Dispatchers.IO) {
    val url = item.url?.takeIf { it.isNotBlank() }
        ?: return@withContext Result.failure(IllegalStateException("Media unavailable"))
    val payload = when (val fetched = hostCalls.fetchMediaBytes(environmentId, url)) {
        is CoreValueResult.Success -> fetched.value
        is CoreValueResult.Failure -> return@withContext Result.failure(IllegalStateException(fetched.message))
    }
    val mimeType = item.mimeType.substringBefore(';').trim()
        .ifEmpty { payload.mimeType.ifEmpty { if (item.kind == MediaKind.VIDEO) "video/mp4" else "image/png" } }
    val savedUri = saveMediaBytesToMediaStore(
        context = context,
        bytes = payload.bytes,
        fileName = sanitizeShareFileName(item.fileName),
        mimeType = mimeType,
        kind = item.kind,
    ) ?: return@withContext Result.failure(IllegalStateException("Unable to prepare media for sharing"))

    withContext(Dispatchers.Main) {
        val shareIntent = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, savedUri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val chooser = Intent.createChooser(shareIntent, item.fileName).apply {
            if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        runCatching { context.startActivity(chooser) }
    }
}

private fun saveMediaBytesToMediaStore(
    context: Context,
    bytes: ByteArray,
    fileName: String,
    mimeType: String,
    kind: MediaKind,
): Uri? {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
    val collection = if (kind == MediaKind.VIDEO) {
        MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    } else {
        MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    }
    val relativeDir = if (kind == MediaKind.VIDEO) {
        "${Environment.DIRECTORY_MOVIES}/GOAT"
    } else {
        "${Environment.DIRECTORY_PICTURES}/GOAT"
    }
    val values = ContentValues().apply {
        put(MediaStore.MediaColumns.DISPLAY_NAME, fileName)
        put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
        put(MediaStore.MediaColumns.RELATIVE_PATH, relativeDir)
        put(MediaStore.MediaColumns.IS_PENDING, 1)
    }
    val resolver = context.contentResolver
    val uri = runCatching { resolver.insert(collection, values) }.getOrNull() ?: return null
    return try {
        resolver.openOutputStream(uri)?.use { out ->
            out.write(bytes)
            out.flush()
        } ?: run {
            resolver.delete(uri, null, null)
            return null
        }
        val publish = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
        resolver.update(uri, publish, null, null)
        uri
    } catch (_: Throwable) {
        runCatching { resolver.delete(uri, null, null) }
        null
    }
}

internal suspend fun readPickedImageFromUri(
    context: Context,
    uri: Uri,
): Pair<ByteArray, String>? = withContext(Dispatchers.IO) {
    runCatching {
        val resolver = context.contentResolver
        val mime = resolver.getType(uri)?.substringBefore(';')?.trim()?.lowercase() ?: "image/png"
        val bytes = resolver.openInputStream(uri)?.use { it.readBytes() } ?: return@runCatching null
        bytes to mime
    }.getOrNull()
}

private fun sanitizeShareFileName(name: String): String {
    val base = name.substringAfterLast('/').substringAfterLast('\\').trim()
    val clean = base.map { ch -> if (ch.code < 32 || ch.code in 127..159) '_' else ch }.joinToString("")
    return clean.ifBlank { "media" }
}

package si.goat.mobile.features.threads.attach

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.provider.Settings
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.util.UUID
import kotlin.math.max

/**
 * Queries the platform Photo Picker multi-selection ceiling without throwing on older API levels
 * or headless Robolectric environments.
 */
internal fun platformPickImagesMaxLimit(): Int {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return COMPOSER_MAX_ATTACHMENTS
    return runCatching {
        MediaStore.getPickImagesMaxLimit().coerceIn(2, COMPOSER_MAX_ATTACHMENTS)
    }.getOrDefault(COMPOSER_MAX_ATTACHMENTS)
}

/** True when `AndroidManifest.xml` declares `android.permission.CAMERA`. */
internal fun isCameraPermissionDeclaredInManifest(context: Context): Boolean = runCatching {
    val pkgInfo = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        context.packageManager.getPackageInfo(
            context.packageName,
            PackageManager.PackageInfoFlags.of(PackageManager.GET_PERMISSIONS.toLong()),
        )
    } else {
        @Suppress("DEPRECATION")
        context.packageManager.getPackageInfo(context.packageName, PackageManager.GET_PERMISSIONS)
    }
    pkgInfo.requestedPermissions?.contains(Manifest.permission.CAMERA) == true
}.getOrDefault(false)

internal fun isCameraPermissionGranted(context: Context): Boolean =
    ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

internal fun hasDeviceCamera(context: Context): Boolean = runCatching {
    context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)
}.getOrDefault(true)

internal tailrec fun Context.findActivityOrNull(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivityOrNull()
    else -> null
}

internal fun openAppSettings(context: Context) {
    val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS).apply {
        data = Uri.fromParts("package", context.packageName, null)
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    runCatching { context.startActivity(intent) }
}

private data class QueriedUriMeta(
    val displayName: String?,
    val queriedSize: Long?,
    val mimeType: String?,
)

private fun queryUriMeta(context: Context, uri: Uri): QueriedUriMeta {
    val resolver = context.contentResolver
    var displayName: String? = null
    var queriedSize: Long? = null
    runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0) {
                        displayName = cursor.getString(nameIdx)?.trim()?.takeIf { it.isNotEmpty() }
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        queriedSize = cursor.getLong(sizeIdx).takeIf { it >= 0L }
                    }
                }
            }
    }
    val mimeType = runCatching { resolver.getType(uri) }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() }
    return QueriedUriMeta(displayName = displayName, queriedSize = queriedSize, mimeType = mimeType)
}

/**
 * Measures true stream bytes up to `maxAllowedBytes + 1` so oversized content streams stop early
 * without buffering unbounded payloads into RAM. Returns `null` if the URI cannot be opened.
 */
private fun measureUriBytesBounded(context: Context, uri: Uri, maxAllowedBytes: Long): Long? = runCatching {
    val stream = context.contentResolver.openInputStream(uri) ?: return@runCatching null
    val buffer = ByteArray(16 * 1024)
    var total = 0L
    stream.use { input ->
        while (true) {
            val read = input.read(buffer)
            if (read <= 0) break
            total += read.toLong()
            if (maxAllowedBytes > 0L && total > maxAllowedBytes) {
                break
            }
        }
    }
    total
}.getOrNull()

internal suspend fun readMediaCandidateFromUri(
    context: Context,
    uri: Uri,
    maxVideoBytes: Long?,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): CandidateAttachmentInput = withContext(dispatcher) {
    val meta = queryUriMeta(context, uri)
    val fallbackName = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() } ?: "image"
    val name = meta.displayName ?: fallbackName
    val isVideo = isVideoMimeOrExtension(name, meta.mimeType)
    val isImage = !isVideo && isImageMimeOrExtension(name, meta.mimeType)
    val limit = if (isVideo) {
        maxVideoBytes?.let(::clampFileAttachmentUploadBytes) ?: COMPOSER_MAX_FILE_BYTES
    } else {
        COMPOSER_MAX_IMAGE_BYTES
    }
    val measured = if (meta.queriedSize != null && meta.queriedSize > limit) {
        meta.queriedSize
    } else {
        measureUriBytesBounded(context, uri, limit)
    }
    val candidate = CandidateAttachmentInput(
        id = "att-media-${UUID.randomUUID()}",
        name = name,
        uriString = uri.toString(),
        mimeType = meta.mimeType,
        sizeBytes = measured ?: 0L,
        isVideo = isVideo,
        isImage = isImage,
        unreadable = measured == null,
    )
    ComposerImageConversion.fit(context, uri, candidate, resize = true)
}

internal suspend fun readFileCandidateFromUri(
    context: Context,
    uri: Uri,
    maxFileBytes: Long,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): CandidateAttachmentInput = withContext(dispatcher) {
    val meta = queryUriMeta(context, uri)
    val fallbackName = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() } ?: "file"
    val name = meta.displayName ?: fallbackName
    val clamped = clampFileAttachmentUploadBytes(maxFileBytes)
    val effectiveLimit = if (isImageMimeOrExtension(name, meta.mimeType)) {
        max(clamped, COMPOSER_MAX_IMAGE_BYTES)
    } else {
        clamped
    }
    val measured = if (meta.queriedSize != null && meta.queriedSize > effectiveLimit) {
        meta.queriedSize
    } else {
        measureUriBytesBounded(context, uri, effectiveLimit)
    }
    val candidate = CandidateAttachmentInput(
        id = "att-file-${UUID.randomUUID()}",
        name = name,
        uriString = uri.toString(),
        mimeType = meta.mimeType,
        sizeBytes = measured ?: 0L,
        isImage = isImageMimeOrExtension(name, meta.mimeType),
        isVideo = isVideoMimeOrExtension(name, meta.mimeType),
        unreadable = measured == null,
    )
    // A large JPEG chosen as a file stays whole and goes as a file (RN pickComposerFilesNow).
    ComposerImageConversion.fit(context, uri, candidate, resize = false)
}

internal suspend fun readCapturedPhotoCandidateFromUri(
    context: Context,
    uri: Uri,
    dispatcher: CoroutineDispatcher = Dispatchers.IO,
): CandidateAttachmentInput = withContext(dispatcher) {
    val meta = queryUriMeta(context, uri)
    val name = meta.displayName ?: "photo.jpg"
    val measured = measureUriBytesBounded(context, uri, COMPOSER_MAX_IMAGE_BYTES)
    val candidate = CandidateAttachmentInput(
        id = "att-cam-${UUID.randomUUID()}",
        name = name,
        uriString = uri.toString(),
        mimeType = meta.mimeType ?: "image/jpeg",
        sizeBytes = measured ?: 0L,
        isImage = true,
        unreadable = measured == null,
    )
    ComposerImageConversion.fit(context, uri, candidate, resize = true)
}

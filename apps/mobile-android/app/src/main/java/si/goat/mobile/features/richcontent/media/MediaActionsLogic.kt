package si.goat.mobile.features.richcontent.media

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.Resources
import android.net.Uri
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentSharing
import java.io.File
import java.net.URI
import java.net.URLDecoder
import java.util.Locale
import java.util.UUID

/**
 * Pure media reference, action menu specification, and Android FileProvider/clipboard/ACTION_VIEW
 * helpers for [RichMarkdownImage] and [MediaImageGalleryDialog].
 *
 * Parity references:
 * - RN `apps/mobile/src/state/mediaActions.ts:27-30, 168-230`
 * - RN `apps/mobile/src/components/MediaActionsMenu.tsx:11-53`
 * - RN `packages/goat2-client/runtime/mediaReference.ts:33-71`
 * - RN `packages/goat2-client/src/shared/mediaActions.ts:4-15`
 */

/** Authored media location shown in the menu header and copy actions (`mediaReference.ts`). */
sealed interface MediaReference {
    data class File(
        val path: String,
        val relativePath: String? = null,
    ) : MediaReference

    data class Url(
        val url: String,
    ) : MediaReference
}

/** RN `MediaActionId` (`packages/goat2-client/src/shared/mediaActions.ts:8-14`). */
enum class MediaActionId {
    COPY_FULL_PATH,
    COPY_RELATIVE_PATH,
    COPY_URL,
    OPEN_FILE,
    COPY_IMAGE,
    SAVE,
}

/** One menu item in [MediaActionsDropdown]. */
data class MediaActionSpec(
    val id: MediaActionId,
    val title: String,
    val enabled: Boolean = true,
)

/** Inputs governing which media menu actions are available and enabled. */
data class MediaActionAvailability(
    val reference: MediaReference?,
    val mimeType: String,
    val canOpenInFileViewer: Boolean,
    val canShare: Boolean,
    val canCopyImage: Boolean = canShare,
    val isCopyingImage: Boolean = false,
    val isSharing: Boolean = false,
    val isOpeningFileViewer: Boolean = false,
)

/** Error displayed in an alert dialog when a media action fails. */
data class MediaActionError(
    val title: String,
    val message: String,
)

private val WINDOWS_DRIVE_PATH_REGEX = Regex("""^[a-zA-Z]:([/\\]|$)""")
private val WINDOWS_PREFIX_REGEX = Regex("""^(?:[a-z]:/|//[^/]+/[^/]+(?:/|$))""", RegexOption.IGNORE_CASE)
private val NON_FILE_SCHEME_REGEX = Regex("""^[a-zA-Z][a-zA-Z0-9+.-]*:""")
private val FILE_LINE_SUFFIX_REGEX = Regex("""(?::\d+(?::\d+)?|#L\d+(?:C\d+)?)$""", RegexOption.IGNORE_CASE)

/** RN `isWindowsAbsolutePath` (`packages/goat2-client/src/shared/path.ts:19-21`). */
fun isWindowsAbsolutePath(value: String): Boolean =
    value.startsWith("\\\\") || WINDOWS_DRIVE_PATH_REGEX.containsMatchIn(value)

/** RN `formatFilePathForClipboard` (`packages/goat2-client/src/shared/mediaActions.ts:4-6`). */
fun formatFilePathForClipboard(path: String, hostPath: String = path): String =
    if (isWindowsAbsolutePath(hostPath)) path.replace("/", "\\") else path

/** RN `isCopyableRasterImage` (`apps/mobile/src/state/mediaActions.ts:27-30`). */
fun isCopyableRasterImage(mimeType: String): Boolean {
    val normalized = normalizeMimeType(mimeType)
    return normalized.startsWith("image/") && !normalized.contains("svg")
}

private data class AbsolutePathParts(
    val root: String,
    val segments: List<String>,
    val windows: Boolean,
)

private fun absolutePathParts(path: String): AbsolutePathParts? {
    val windows = isWindowsAbsolutePath(path) || path.startsWith("//")
    val normalized = if (windows) path.replace("\\", "/") else path
    val prefix = (
        if (windows) {
            WINDOWS_PREFIX_REGEX.find(normalized)?.value
        } else if (normalized.startsWith("/")) {
            "/"
        } else {
            null
        }
        ) ?: return null

    val segments = mutableListOf<String>()
    for (segment in normalized.substring(prefix.length).split('/')) {
        if (segment.isEmpty() || segment == ".") continue
        if (segment == "..") {
            if (segments.isNotEmpty()) segments.removeAt(segments.lastIndex)
        } else {
            segments += segment
        }
    }
    val root = prefix.removeSuffix("/")
    return AbsolutePathParts(
        root = if (windows) root.lowercase(Locale.US) else root,
        segments = segments,
        windows = windows,
    )
}

/** RN `mediaFileReference` (`packages/goat2-client/runtime/mediaReference.ts:33-57`). */
fun mediaFileReference(path: String, workspaceRoot: String? = null): MediaReference.File {
    val target = absolutePathParts(path)
    val workspace = workspaceRoot?.takeIf { it.isNotBlank() }?.let(::absolutePathParts)
    if (
        target == null ||
        workspace == null ||
        target.windows != workspace.windows ||
        target.root != workspace.root ||
        target.segments.size <= workspace.segments.size
    ) {
        return MediaReference.File(path = path)
    }
    val matchesPrefix = workspace.segments.indices.all { index ->
        if (workspace.windows) {
            workspace.segments[index].equals(target.segments[index], ignoreCase = true)
        } else {
            workspace.segments[index] == target.segments[index]
        }
    }
    if (!matchesPrefix) return MediaReference.File(path = path)
    return MediaReference.File(
        path = path,
        relativePath = target.segments.drop(workspace.segments.size).joinToString("/"),
    )
}

/** RN `mediaUrlReference` (`packages/goat2-client/runtime/mediaReference.ts:61-71`). */
fun mediaUrlReference(url: String): MediaReference.Url? {
    val trimmed = url.trim()
    if (!trimmed.startsWith("http://", ignoreCase = true) &&
        !trimmed.startsWith("https://", ignoreCase = true) &&
        !trimmed.startsWith("//")
    ) {
        return null
    }
    val candidate = if (trimmed.startsWith("//")) "https:$trimmed" else trimmed
    val parsed = runCatching { URI(candidate) }.getOrNull() ?: return null
    val scheme = parsed.scheme?.lowercase(Locale.US) ?: return null
    if (scheme != "http" && scheme != "https") return null
    if (parsed.host.isNullOrBlank()) return null
    return MediaReference.Url(trimmed)
}

/**
 * Resolves an authored Markdown image source (`![alt](source)`) into a [MediaReference.Url],
 * [MediaReference.File], or `null` (for `data:` URIs or blank/non-file schemes).
 */
fun resolveMediaReference(source: String, workspaceRoot: String? = null): MediaReference? {
    val trimmed = source.trim().let { raw ->
        if (raw.startsWith("<") && raw.endsWith(">") && raw.length >= 2) {
            raw.substring(1, raw.length - 1).trim()
        } else {
            raw
        }
    }
    if (trimmed.isEmpty()) return null
    if (trimmed.startsWith("data:", ignoreCase = true)) return null

    mediaUrlReference(trimmed)?.let { return it }

    if (trimmed.startsWith("file://", ignoreCase = true)) {
        val rawPath = runCatching { URI(trimmed).path }.getOrNull()
            ?.takeIf { it.isNotBlank() }
            ?: runCatching { URLDecoder.decode(trimmed.substring("file://".length), "UTF-8") }.getOrNull()
            ?: return null
        val normalizedPath = if (rawPath.length >= 3 && rawPath[0] == '/' && rawPath[2] == ':' && rawPath[1].isLetter()) {
            rawPath.substring(1)
        } else {
            rawPath
        }
        return mediaFileReference(normalizedPath, workspaceRoot)
    }

    // Reject unknown URI schemes (javascript:, content:, mailto:, etc.) while allowing Windows drive paths.
    if (!isWindowsAbsolutePath(trimmed) && NON_FILE_SCHEME_REGEX.containsMatchIn(trimmed)) {
        return null
    }

    val stripped = trimmed
        .substringBefore('?')
        .let { FILE_LINE_SUFFIX_REGEX.replace(it, "") }
        .substringBefore('#')
        .trim()
    if (stripped.isEmpty()) return null
    return mediaFileReference(stripped, workspaceRoot)
}

/** RN `useMediaActions().title` (`state/mediaActions.ts:229`). */
fun mediaActionsTitle(reference: MediaReference?): String? = when (reference) {
    is MediaReference.File -> reference.path.takeIf { it.isNotBlank() }
    is MediaReference.Url -> reference.url.takeIf { it.isNotBlank() }
    null -> null
}

/**
 * Builds the ordered list of RN `MediaActionsMenu` items (`state/mediaActions.ts:168-228`).
 * Items whose action is impossible are omitted so the menu never exposes a dead control.
 */
fun buildMediaActions(
    availability: MediaActionAvailability,
    resources: Resources,
): List<MediaActionSpec> {
    val actions = mutableListOf<MediaActionSpec>()
    val busy = availability.isCopyingImage || availability.isSharing || availability.isOpeningFileViewer

    when (val ref = availability.reference) {
        is MediaReference.File -> {
            if (ref.path.isNotBlank()) {
                actions += MediaActionSpec(
                    id = MediaActionId.COPY_FULL_PATH,
                    title = resources.getString(R.string.media_action_copy_full_path),
                    enabled = true,
                )
            }
            if (!ref.relativePath.isNullOrBlank()) {
                actions += MediaActionSpec(
                    id = MediaActionId.COPY_RELATIVE_PATH,
                    title = resources.getString(R.string.media_action_copy_relative_path),
                    enabled = true,
                )
            }
        }
        is MediaReference.Url -> {
            if (ref.url.isNotBlank()) {
                actions += MediaActionSpec(
                    id = MediaActionId.COPY_URL,
                    title = resources.getString(R.string.media_action_copy_url),
                    enabled = true,
                )
            }
        }
        null -> Unit
    }

    if (availability.canOpenInFileViewer) {
        actions += MediaActionSpec(
            id = MediaActionId.OPEN_FILE,
            title = resources.getString(
                if (availability.isOpeningFileViewer) {
                    R.string.media_action_opening_file_viewer
                } else {
                    R.string.files_open_in_viewer
                },
            ),
            enabled = !busy,
        )
    }

    if (availability.canCopyImage && isCopyableRasterImage(availability.mimeType)) {
        actions += MediaActionSpec(
            id = MediaActionId.COPY_IMAGE,
            title = resources.getString(
                if (availability.isCopyingImage) {
                    R.string.media_action_copying_image
                } else {
                    R.string.media_action_copy_image
                },
            ),
            enabled = !busy,
        )
    }

    if (availability.canShare) {
        actions += MediaActionSpec(
            id = MediaActionId.SAVE,
            title = resources.getString(
                if (availability.isSharing) {
                    R.string.files_opening_share_sheet
                } else {
                    R.string.files_save_or_share
                },
            ),
            enabled = !busy,
        )
    }

    return actions
}

/**
 * Sanitizes [fileName] via [RichContentSharing.safeFileName] and appends an extension derived from
 * [mimeType] when none is present, so [FileProvider.getType] resolves the real image MIME type
 * for clipboard URIs and `ACTION_VIEW` intents.
 */
internal fun ensureMediaFileName(fileName: String, mimeType: String): String {
    val safe = RichContentSharing.safeFileName(fileName.ifBlank { "image" })
    val dot = safe.lastIndexOf('.')
    if (dot > 0 && dot < safe.lastIndex) return safe
    val ext = when (normalizeMimeType(mimeType)) {
        "image/png" -> ".png"
        "image/jpeg", "image/jpg" -> ".jpg"
        "image/webp" -> ".webp"
        "image/gif" -> ".gif"
        "image/bmp" -> ".bmp"
        "image/heic" -> ".heic"
        "image/heif" -> ".heif"
        "image/avif" -> ".avif"
        "image/svg+xml" -> ".svg"
        else -> ""
    }
    return safe + ext
}

/**
 * Writes media bytes into the A12 FileProvider cache folder (`rich-content-shares/`) and dispatches
 * Android clipboard image copy, external `ACTION_VIEW` file viewer launch, and share-sheet actions.
 *
 * Keeps [RichContentSharing] untouched while matching its exact cache directory, retention policy,
 * filename sanitization, and FileProvider authority (`${applicationId}.richcontent.files`).
 */
internal object MediaFileActions {
    internal const val SHARE_CACHE_FOLDER: String = "rich-content-shares"

    internal suspend fun writeContentUri(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
        io: CoroutineDispatcher = Dispatchers.IO,
    ): Uri? {
        if (bytes.isEmpty()) return null
        val file = runCatching {
            withContext(io) {
                val folder = File(context.cacheDir, SHARE_CACHE_FOLDER)
                RichContentSharing.staleShareFolders(
                    folder.listFiles()?.toList().orEmpty(),
                    System.currentTimeMillis(),
                ).forEach { it.deleteRecursively() }
                val dir = File(folder, UUID.randomUUID().toString()).apply { mkdirs() }
                File(dir, ensureMediaFileName(fileName, mimeType)).apply { writeBytes(bytes) }
            }
        }.getOrNull() ?: return null
        return runCatching {
            FileProvider.getUriForFile(context, RichContentSharing.authority(context), file)
        }.getOrNull()
    }

    /** Copies a raster image to Android [ClipboardManager] via a FileProvider `content://` URI. */
    suspend fun copyImageToClipboard(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
        io: CoroutineDispatcher = Dispatchers.IO,
    ): Boolean {
        if (!isCopyableRasterImage(mimeType) || bytes.isEmpty()) return false
        val uri = writeContentUri(context, fileName, mimeType, bytes, io) ?: return false
        return runCatching {
            val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return false
            val clip = ClipData.newUri(
                context.contentResolver,
                ensureMediaFileName(fileName, mimeType),
                uri,
            )
            clipboard.setPrimaryClip(clip)
            true
        }.getOrDefault(false)
    }

    /** Opens media bytes in an external Android viewer via `Intent.ACTION_VIEW` with read permission. */
    suspend fun openInFileViewer(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
        io: CoroutineDispatcher = Dispatchers.IO,
    ): Boolean {
        if (bytes.isEmpty()) return false
        val uri = writeContentUri(context, fileName, mimeType, bytes, io) ?: return false
        val resolvedMime = normalizeMimeType(mimeType).ifBlank { "application/octet-stream" }
        val viewIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, resolvedMime)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return runCatching {
            context.startActivity(viewIntent)
            true
        }.getOrDefault(false)
    }

    /** Shares media bytes through the Android share sheet with disk I/O off the main thread. */
    suspend fun shareMediaBytes(
        context: Context,
        fileName: String,
        mimeType: String,
        bytes: ByteArray,
        io: CoroutineDispatcher = Dispatchers.IO,
    ): Boolean {
        if (bytes.isEmpty()) return false
        return RichContentSharing.shareBytesInBackground(
            context = context,
            fileName = ensureMediaFileName(fileName, mimeType),
            mimeType = mimeType,
            bytes = bytes,
            io = io,
        )
    }
}

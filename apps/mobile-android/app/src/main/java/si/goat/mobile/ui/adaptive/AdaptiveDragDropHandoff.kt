package si.goat.mobile.ui.adaptive

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.Locale
import si.goat.mobile.features.composerattach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.composerattach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.composerattach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.composerattach.COMPOSER_MAX_TOTAL_IMAGE_BYTES
import si.goat.mobile.features.composerattach.isImageMimeOrExtension
import si.goat.mobile.features.composerattach.isVideoMimeOrExtension

/**
 * Safety & budget bounds for cross-pane and multi-window drag-and-drop into the active
 * adaptive detail pane composer (PAR-15). Byte & count caps mirror `ComposerAttachLogic`.
 */
data class AdaptiveDragDropLimits(
    val maxItemsPerDrop: Int = DEFAULT_MAX_ITEMS_PER_DROP,
    val maxTotalAttachments: Int = COMPOSER_MAX_ATTACHMENTS,
    val maxImageBytes: Long = COMPOSER_MAX_IMAGE_BYTES,
    val maxFileBytes: Long = COMPOSER_MAX_FILE_BYTES,
    val maxTotalImageBytes: Long = COMPOSER_MAX_TOTAL_IMAGE_BYTES,
    val maxTextChars: Int = DEFAULT_MAX_TEXT_CHARS,
) {
    init {
        require(maxItemsPerDrop > 0) { "maxItemsPerDrop must be positive" }
        require(maxTotalAttachments > 0) { "maxTotalAttachments must be positive" }
        require(maxImageBytes > 0L) { "maxImageBytes must be positive" }
        require(maxFileBytes > 0L) { "maxFileBytes must be positive" }
        require(maxTotalImageBytes > 0L) { "maxTotalImageBytes must be positive" }
        require(maxTextChars > 0) { "maxTextChars must be positive" }
    }

    companion object {
        const val DEFAULT_MAX_ITEMS_PER_DROP: Int = 20
        const val DEFAULT_MAX_TEXT_CHARS: Int = 64 * 1024
    }
}

/** Raw candidate item extracted from an Android drag-and-drop clip before validation. */
sealed interface AdaptiveDropCandidate {
    data class UriItem(
        val uriString: String,
        val displayName: String? = null,
        val mimeType: String? = null,
        val sizeBytes: Long? = null,
    ) : AdaptiveDropCandidate

    data class TextItem(
        val text: String,
        val mimeType: String = "text/plain",
    ) : AdaptiveDropCandidate
}

/** Sanitized, safety-verified payload ready for composer handoff. */
sealed interface AdaptiveDropPayload {
    data class Attachment(
        val uriString: String,
        val displayName: String,
        val mimeType: String,
        val sizeBytes: Long?,
        val isImage: Boolean,
        val isVideo: Boolean,
    ) : AdaptiveDropPayload

    data class TextSnippet(
        val text: String,
        val mimeType: String,
    ) : AdaptiveDropPayload
}

enum class AdaptiveDropRejectionReason {
    EMPTY_PAYLOAD,
    UNSUPPORTED_URI_SCHEME,
    DISALLOWED_MIME_TYPE,
    DISALLOWED_FILE_EXTENSION,
    INVALID_SIZE,
    EXCEEDS_IMAGE_SIZE_LIMIT,
    EXCEEDS_FILE_SIZE_LIMIT,
    EXCEEDS_TOTAL_IMAGE_BUDGET,
    EXCEEDS_DROP_ITEM_LIMIT,
    EXCEEDS_TOTAL_ATTACHMENT_LIMIT,
    TEXT_TOO_LARGE,
}

data class AdaptiveRejectedDropItem(
    val label: String,
    val reason: AdaptiveDropRejectionReason,
)

data class AdaptiveDropResult(
    val accepted: List<AdaptiveDropPayload>,
    val rejected: List<AdaptiveRejectedDropItem>,
) {
    val hasAccepted: Boolean get() = accepted.isNotEmpty()
    val hasRejected: Boolean get() = rejected.isNotEmpty()
}

/**
 * Pure-logic payload extractor and safety guard for foldable/tablet split-pane drag-and-drop.
 * Enforces:
 * - `content://` URI scheme with non-empty authority (blocks `file://`, `javascript:`, `data:`, etc.)
 * - MIME type allowlist/denylist with parameter stripping (`; charset=...`)
 * - Executable/installer file extension blocklist (even when MIME is `application/octet-stream` or spoofed)
 * - Per-file, per-image, cumulative image budget, per-drop count, and composer total attachment caps
 * - Path-traversal and control-character stripping on display names
 */
object AdaptiveDragDropGuard {
    private const val MAX_DISPLAY_NAME_LENGTH = 160
    private const val FALLBACK_DISPLAY_NAME = "attachment"

    private val BLOCKED_MIME_TYPES: Set<String> = setOf(
        "application/vnd.android.package-archive",
        "application/x-msdownload",
        "application/x-msdos-program",
        "application/x-dosexec",
        "application/x-executable",
        "application/x-sharedlib",
        "application/x-sh",
        "application/x-shellscript",
        "application/x-bat",
        "application/x-csh",
        "application/java-archive",
        "application/x-apple-diskimage",
        "text/x-sh",
        "text/x-shellscript",
        "text/javascript",
        "application/javascript",
        "application/x-javascript",
    )

    private val ALLOWED_EXACT_APPLICATION_MIMES: Set<String> = setOf(
        "application/pdf",
        "application/json",
        "application/xml",
        "application/xhtml+xml",
        "application/zip",
        "application/gzip",
        "application/x-gzip",
        "application/x-tar",
        "application/rtf",
        "application/octet-stream",
        "application/yaml",
        "application/x-yaml",
        "application/toml",
        "application/sql",
        "application/msword",
        "application/vnd.ms-excel",
        "application/vnd.ms-powerpoint",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    )

    private val BLOCKED_EXTENSIONS: Set<String> = setOf(
        "apk",
        "aab",
        "dex",
        "odex",
        "so",
        "elf",
        "exe",
        "dll",
        "msi",
        "bat",
        "cmd",
        "com",
        "scr",
        "pif",
        "sh",
        "bash",
        "zsh",
        "ksh",
        "csh",
        "ps1",
        "vbs",
        "jar",
        "dmg",
        "pkg",
        "appimage",
    )

    private val CONTENT_URI_REGEX = Regex("^content://[^/\\s\\u0000-\\u001F]+(?:/[^\\s\\u0000-\\u001F]*)?$", RegexOption.IGNORE_CASE)

    /** Normalizes a MIME string by stripping optional `; param=...` suffixes and lowercasing. */
    fun normalizeMimeType(rawMime: String?): String? {
        val base = rawMime
            ?.substringBefore(';')
            ?.trim()
            ?.lowercase(Locale.ROOT)
            ?.takeIf { it.isNotEmpty() }
            ?: return null
        val slash = base.indexOf('/')
        if (slash <= 0 || slash >= base.lastIndex) return null
        return base
    }

    /** Returns true only for well-formed `content://` URIs with a non-empty authority and no control chars. */
    fun isAllowedContentUri(uriString: String): Boolean {
        val trimmed = uriString.trim()
        if (trimmed.isEmpty()) return false
        return CONTENT_URI_REGEX.matches(trimmed)
    }

    /** Returns true when the normalized MIME type is allowed for drop handoff. */
    fun isAllowedMimeType(rawMime: String?): Boolean {
        val mime = normalizeMimeType(rawMime) ?: return false
        if (mime in BLOCKED_MIME_TYPES) return false
        if (mime.startsWith("image/")) return true
        if (mime.startsWith("video/")) return true
        if (mime.startsWith("audio/")) return true
        if (mime.startsWith("text/")) return true
        if (mime in ALLOWED_EXACT_APPLICATION_MIMES) return true
        if (mime.startsWith("application/") && (mime.endsWith("+json") || mime.endsWith("+xml"))) return true
        return false
    }

    /** Returns true when the filename's final extension is on the executable/installer denylist. */
    fun hasBlockedExtension(fileName: String?): Boolean {
        val sanitized = fileName?.trim().orEmpty()
        val dot = sanitized.lastIndexOf('.')
        if (dot <= 0 || dot >= sanitized.lastIndex) return false
        val ext = sanitized.substring(dot + 1).lowercase(Locale.ROOT)
        return ext in BLOCKED_EXTENSIONS
    }

    /**
     * Fast pre-check for `ClipDescription` MIME types on drag start (`onStarted`).
     * Accepts image/video/audio/text/allowed-application types and general wildcards,
     * rejecting empty lists and lists containing only blocked types.
     */
    fun canAcceptMimeDescriptions(mimeTypes: Collection<String>): Boolean {
        if (mimeTypes.isEmpty()) return false
        return mimeTypes.any { raw ->
            val mime = normalizeMimeType(raw) ?: return@any false
            mime == "*/*" || isAllowedMimeType(mime)
        }
    }

    /** Strips control characters, path separators, and traversal segments from an untrusted display name. */
    fun sanitizeDisplayName(rawName: String?, fallbackUri: String = ""): String {
        val source = rawName?.takeIf { it.isNotBlank() }
            ?: fallbackUri.substringBefore('?').substringBefore('#').substringAfterLast('/', "")
        val cleaned = buildString(source.length) {
            for (ch in source) {
                if (ch.code < 0x20 || ch.code == 0x7F) continue
                append(ch)
            }
        }
            .replace('\\', '/')
            .substringAfterLast('/')
            .trim()
            .trimStart('.')
            .replace("..", "_")
            .trim()
            .take(MAX_DISPLAY_NAME_LENGTH)
        return cleaned.ifEmpty { FALLBACK_DISPLAY_NAME }
    }

    /**
     * Validates a batch of drag-and-drop candidates against URI, MIME, extension, size, and budget rules.
     * Valid items are returned in `accepted`; invalid items are recorded in `rejected` with exact reasons.
     */
    fun validateCandidates(
        candidates: List<AdaptiveDropCandidate>,
        existingAttachmentCount: Int = 0,
        existingImageBytes: Long = 0L,
        limits: AdaptiveDragDropLimits = AdaptiveDragDropLimits(),
    ): AdaptiveDropResult {
        if (candidates.isEmpty()) {
            return AdaptiveDropResult(
                accepted = emptyList(),
                rejected = listOf(AdaptiveRejectedDropItem(FALLBACK_DISPLAY_NAME, AdaptiveDropRejectionReason.EMPTY_PAYLOAD)),
            )
        }

        val accepted = mutableListOf<AdaptiveDropPayload>()
        val rejected = mutableListOf<AdaptiveRejectedDropItem>()
        var acceptedAttachmentCount = existingAttachmentCount.coerceAtLeast(0)
        var cumulativeImageBytes = existingImageBytes.coerceAtLeast(0L)
        var acceptedInDrop = 0

        for (candidate in candidates) {
            if (acceptedInDrop >= limits.maxItemsPerDrop) {
                val label = when (candidate) {
                    is AdaptiveDropCandidate.UriItem -> sanitizeDisplayName(candidate.displayName, candidate.uriString)
                    is AdaptiveDropCandidate.TextItem -> "text"
                }
                rejected += AdaptiveRejectedDropItem(label, AdaptiveDropRejectionReason.EXCEEDS_DROP_ITEM_LIMIT)
                continue
            }

            when (candidate) {
                is AdaptiveDropCandidate.TextItem -> {
                    val mime = normalizeMimeType(candidate.mimeType) ?: "text/plain"
                    if (!isAllowedMimeType(mime)) {
                        rejected += AdaptiveRejectedDropItem("text", AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE)
                        continue
                    }
                    if (candidate.text.isBlank()) {
                        rejected += AdaptiveRejectedDropItem("text", AdaptiveDropRejectionReason.EMPTY_PAYLOAD)
                        continue
                    }
                    if (candidate.text.length > limits.maxTextChars) {
                        rejected += AdaptiveRejectedDropItem("text", AdaptiveDropRejectionReason.TEXT_TOO_LARGE)
                        continue
                    }
                    accepted += AdaptiveDropPayload.TextSnippet(text = candidate.text, mimeType = mime)
                    acceptedInDrop += 1
                }

                is AdaptiveDropCandidate.UriItem -> {
                    val safeName = sanitizeDisplayName(candidate.displayName, candidate.uriString)
                    val trimmedUri = candidate.uriString.trim()
                    if (!isAllowedContentUri(trimmedUri)) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.UNSUPPORTED_URI_SCHEME)
                        continue
                    }
                    if (hasBlockedExtension(safeName)) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.DISALLOWED_FILE_EXTENSION)
                        continue
                    }
                    val normalizedMime = normalizeMimeType(candidate.mimeType) ?: inferFallbackMime(safeName)
                    if (!isAllowedMimeType(normalizedMime)) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE)
                        continue
                    }
                    val size = candidate.sizeBytes
                    if (size != null && size < 0L) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.INVALID_SIZE)
                        continue
                    }
                    val isVideo = isVideoMimeOrExtension(safeName, normalizedMime)
                    val isImage = !isVideo && isImageMimeOrExtension(safeName, normalizedMime)
                    if (size != null) {
                        if (isImage && size > limits.maxImageBytes) {
                            rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_IMAGE_SIZE_LIMIT)
                            continue
                        }
                        if (!isImage && size > limits.maxFileBytes) {
                            rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_FILE_SIZE_LIMIT)
                            continue
                        }
                        if (isImage && (cumulativeImageBytes > limits.maxTotalImageBytes || size > limits.maxTotalImageBytes - cumulativeImageBytes)) {
                            rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_TOTAL_IMAGE_BUDGET)
                            continue
                        }
                    }
                    if (acceptedAttachmentCount >= limits.maxTotalAttachments) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_TOTAL_ATTACHMENT_LIMIT)
                        continue
                    }
                    accepted += AdaptiveDropPayload.Attachment(
                        uriString = trimmedUri,
                        displayName = safeName,
                        mimeType = normalizedMime,
                        sizeBytes = size,
                        isImage = isImage,
                        isVideo = isVideo,
                    )
                    acceptedAttachmentCount += 1
                    acceptedInDrop += 1
                    if (isImage && size != null) {
                        cumulativeImageBytes += size
                    }
                }
            }
        }

        return AdaptiveDropResult(accepted = accepted, rejected = rejected)
    }

    private fun inferFallbackMime(fileName: String): String {
        val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
        return when (ext) {
            "jpg", "jpeg" -> "image/jpeg"
            "png" -> "image/png"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "heic" -> "image/heic"
            "heif" -> "image/heif"
            "bmp" -> "image/bmp"
            "mp4", "m4v" -> "video/mp4"
            "mov" -> "video/quicktime"
            "webm" -> "video/webm"
            "pdf" -> "application/pdf"
            "json" -> "application/json"
            "txt", "log", "md", "markdown", "csv" -> "text/plain"
            else -> "application/octet-stream"
        }
    }
}

/**
 * Stateful cross-pane drag-and-drop handoff channel attached to [AdaptiveWorkspaceController].
 * The split detail pane publishes validated drop batches here; the active composer observes
 * [pendingDrop] and calls [consumeDrop] once ingested.
 */
class AdaptiveDragDropHandoffChannel {
    var isDragHovering by mutableStateOf(false)
        private set

    var pendingDrop by mutableStateOf<AdaptiveDropResult?>(null)
        private set

    fun onDragHoverChanged(hovering: Boolean) {
        isDragHovering = hovering
    }

    fun submitDrop(result: AdaptiveDropResult): Boolean {
        isDragHovering = false
        if (!result.hasAccepted && !result.hasRejected) return false
        pendingDrop = result
        return result.hasAccepted
    }

    fun consumeDrop(): AdaptiveDropResult? {
        val current = pendingDrop ?: return null
        pendingDrop = null
        return current
    }

    fun clear() {
        isDragHovering = false
        pendingDrop = null
    }
}

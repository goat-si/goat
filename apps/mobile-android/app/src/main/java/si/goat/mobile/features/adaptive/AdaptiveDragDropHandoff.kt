package si.goat.mobile.features.adaptive

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.ByteArrayOutputStream
import java.util.Locale
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_TOTAL_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.isImageMimeOrExtension
import si.goat.mobile.features.threads.attach.isVideoMimeOrExtension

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
 * - Lowercase `content://` URI scheme with non-empty authority and no control/DEL chars
 * - Concrete MIME type allowlist/denylist with parameter stripping (`; charset=...`)
 * - Executable/installer file extension blocklist across raw display name, sanitized name, and percent-decoded URI segment
 * - Per-file, per-image, cumulative image budget, per-drop count, and composer total attachment caps
 * - Path-traversal and control-character stripping on display names (preserving extension on truncation)
 */
object AdaptiveDragDropGuard {
    private const val MAX_DISPLAY_NAME_LENGTH = 160
    private const val MAX_PRESERVED_EXT_LENGTH = 16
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

    private val ALLOWED_WILDCARD_TYPES: Set<String> = setOf(
        "*",
        "image",
        "video",
        "audio",
        "text",
        "application",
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

    private val CONTENT_URI_REGEX =
        Regex("^content://[^/?#@\\s\\u0000-\\u001F\\u007F]+(?:/[^\\s\\u0000-\\u001F\\u007F]*)?$")

    private val CONCRETE_MIME_REGEX =
        Regex("^[a-z0-9!#$&^_.+-]+/[a-z0-9!#$&^_.+-]+$")

    private val WILDCARD_MIME_REGEX =
        Regex("^(\\*|[a-z0-9!#$&^_.+-]+)/\\*$")

    /** Normalizes a concrete MIME string by stripping optional `; param=...` suffixes and lowercasing. */
    fun normalizeMimeType(rawMime: String?): String? {
        val base = stripMimeParams(rawMime) ?: return null
        return base.takeIf { CONCRETE_MIME_REGEX.matches(it) }
    }

    /** Returns true when the raw MIME value is a valid wildcard descriptor (such as `image/…` or general wildcard). */
    fun isWildcardMimeType(rawMime: String?): Boolean {
        val base = stripMimeParams(rawMime) ?: return false
        return WILDCARD_MIME_REGEX.matches(base)
    }

    /** Returns true only for well-formed lowercase `content://` URIs with a non-empty authority and no control/DEL chars. */
    fun isAllowedContentUri(uriString: String): Boolean {
        val trimmed = uriString.trim()
        if (trimmed.isEmpty()) return false
        return CONTENT_URI_REGEX.matches(trimmed)
    }

    /** Returns true when the normalized concrete (non-wildcard) MIME type is allowed for drop handoff. */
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

    /**
     * Returns true when the filename's final extension is on the executable/installer denylist.
     * Strips control characters and trailing dots/whitespace so names like `evil.apk.` or `.apk` cannot bypass.
     */
    fun hasBlockedExtension(fileName: String?): Boolean {
        val raw = fileName ?: return false
        val cleaned = stripControlChars(raw)
            .replace('\\', '/')
            .substringAfterLast('/')
            .trimEnd('.', ' ', '\t')
        val dot = cleaned.lastIndexOf('.')
        if (dot < 0 || dot >= cleaned.lastIndex) return false
        val ext = cleaned.substring(dot + 1).lowercase(Locale.ROOT)
        return ext in BLOCKED_EXTENSIONS
    }

    /**
     * Fast pre-check for `ClipDescription` MIME types on drag start (`onStarted`).
     * Accepts image/video/audio/text/application wildcards and concrete allowed types,
     * rejecting empty lists and lists containing only blocked types.
     */
    fun canAcceptMimeDescriptions(mimeTypes: Collection<String>): Boolean {
        if (mimeTypes.isEmpty()) return false
        return mimeTypes.any { raw ->
            val base = stripMimeParams(raw) ?: return@any false
            if (WILDCARD_MIME_REGEX.matches(base)) {
                val topType = base.substringBefore('/')
                topType in ALLOWED_WILDCARD_TYPES
            } else {
                isAllowedMimeType(base)
            }
        }
    }

    /**
     * Strips control characters, path separators, and traversal segments from an untrusted display name.
     * Preserves the file extension when truncating names longer than [MAX_DISPLAY_NAME_LENGTH].
     */
    fun sanitizeDisplayName(rawName: String?, fallbackUri: String = ""): String {
        val source = rawName?.takeIf { it.isNotBlank() }
            ?: percentDecode(fallbackUri.substringBefore('?').substringBefore('#').substringAfterLast('/', ""))
        val cleaned = stripControlChars(source)
            .replace('\\', '/')
            .substringAfterLast('/')
            .trim()
            .trimStart('.')
            .replace("..", "_")
            .trim()
        val truncated = truncatePreservingExtension(cleaned, MAX_DISPLAY_NAME_LENGTH)
        return truncated.ifEmpty { FALLBACK_DISPLAY_NAME }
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
                    val mime = if (candidate.mimeType.isBlank()) {
                        "text/plain"
                    } else {
                        normalizeMimeType(candidate.mimeType)
                    }
                    if (mime == null || !isAllowedMimeType(mime)) {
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
                    val decodedUriLeaf = percentDecode(
                        trimmedUri.substringBefore('?').substringBefore('#').substringAfterLast('/', ""),
                    )
                    if (
                        hasBlockedExtension(candidate.displayName) ||
                        hasBlockedExtension(safeName) ||
                        hasBlockedExtension(decodedUriLeaf)
                    ) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.DISALLOWED_FILE_EXTENSION)
                        continue
                    }
                    val rawMime = candidate.mimeType
                    val concreteMime = when {
                        rawMime.isNullOrBlank() || isWildcardMimeType(rawMime) -> inferFallbackMime(safeName)
                        else -> normalizeMimeType(rawMime)
                    }
                    if (concreteMime == null || !isAllowedMimeType(concreteMime)) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE)
                        continue
                    }
                    val size = candidate.sizeBytes
                    if (size != null && size < 0L) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.INVALID_SIZE)
                        continue
                    }
                    val isVideo = isVideoMimeOrExtension(safeName, concreteMime)
                    val isImage = !isVideo && isImageMimeOrExtension(safeName, concreteMime)
                    if (isImage && cumulativeImageBytes > limits.maxTotalImageBytes) {
                        rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_TOTAL_IMAGE_BUDGET)
                        continue
                    }
                    if (size != null) {
                        if (isImage && size > limits.maxImageBytes) {
                            rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_IMAGE_SIZE_LIMIT)
                            continue
                        }
                        if (!isImage && size > limits.maxFileBytes) {
                            rejected += AdaptiveRejectedDropItem(safeName, AdaptiveDropRejectionReason.EXCEEDS_FILE_SIZE_LIMIT)
                            continue
                        }
                        if (isImage && size > limits.maxTotalImageBytes - cumulativeImageBytes) {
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
                        mimeType = concreteMime,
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

    private fun stripMimeParams(rawMime: String?): String? =
        rawMime?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.isNotEmpty() }

    private fun stripControlChars(input: String): String = buildString(input.length) {
        for (ch in input) {
            if (ch.code < 0x20 || ch.code == 0x7F) continue
            append(ch)
        }
    }

    private fun truncatePreservingExtension(name: String, maxLength: Int): String {
        if (name.length <= maxLength) return name
        val dot = name.lastIndexOf('.')
        if (dot > 0 && dot < name.lastIndex) {
            val extWithDot = name.substring(dot)
            if (extWithDot.length in 2..(MAX_PRESERVED_EXT_LENGTH + 1) && extWithDot.length < maxLength) {
                val stemLen = maxLength - extWithDot.length
                return name.substring(0, stemLen) + extWithDot
            }
        }
        return name.take(maxLength)
    }

    private fun percentDecode(input: String): String {
        if ('%' !in input) return input
        val out = ByteArrayOutputStream(input.length)
        var i = 0
        while (i < input.length) {
            val ch = input[i]
            if (ch == '%' && i + 2 < input.length) {
                val hi = Character.digit(input[i + 1], 16)
                val lo = Character.digit(input[i + 2], 16)
                if (hi >= 0 && lo >= 0) {
                    out.write((hi shl 4) or lo)
                    i += 3
                    continue
                }
            }
            val bytes = ch.toString().toByteArray(Charsets.UTF_8)
            out.write(bytes)
            i += 1
        }
        return out.toString(Charsets.UTF_8.name())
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
 * Ownership wrapper returned by [AdaptiveDragDropHandoffChannel.consumeDropWithRelease] so the
 * composer can read dropped `content://` URIs and deterministically release Android's temporary
 * drag-and-drop URI permission grant once ingestion finishes.
 */
class AdaptiveConsumedDrop(
    val result: AdaptiveDropResult,
    private val onRelease: (() -> Unit)? = null,
) {
    private var released = false

    fun release() {
        if (released) return
        released = true
        runCatching { onRelease?.invoke() }
    }
}

/**
 * Stateful cross-pane drag-and-drop handoff channel attached to [AdaptiveWorkspaceController].
 * The split detail pane publishes validated drop batches here; the active composer observes
 * [pendingDrop] and calls [consumeDropWithRelease] (or [consumeDrop]) once ingested.
 * Manages temporary Android URI permission grant lifecycles so grants are never leaked.
 */
class AdaptiveDragDropHandoffChannel {
    var isDragHovering by mutableStateOf(false)
        private set

    var pendingDrop by mutableStateOf<AdaptiveDropResult?>(null)
        private set

    private var pendingRelease: (() -> Unit)? = null

    fun onDragHoverChanged(hovering: Boolean) {
        isDragHovering = hovering
    }

    fun submitDrop(
        result: AdaptiveDropResult,
        onRelease: (() -> Unit)? = null,
    ): Boolean {
        isDragHovering = false
        releasePendingPermissions()
        if (!result.hasAccepted && !result.hasRejected) {
            runCatching { onRelease?.invoke() }
            return false
        }
        val hasAcceptedAttachments = result.accepted.any { it is AdaptiveDropPayload.Attachment }
        if (hasAcceptedAttachments) {
            pendingRelease = onRelease
        } else {
            runCatching { onRelease?.invoke() }
        }
        pendingDrop = result
        return result.hasAccepted
    }

    /**
     * Consumes the pending drop and transfers URI permission release ownership to the caller.
     * The caller MUST invoke [AdaptiveConsumedDrop.release] after copying/ingesting URI bytes.
     */
    fun consumeDropWithRelease(): AdaptiveConsumedDrop? {
        val current = pendingDrop ?: return null
        val release = pendingRelease
        pendingDrop = null
        pendingRelease = null
        return AdaptiveConsumedDrop(result = current, onRelease = release)
    }

    /** Consumes the pending drop and immediately releases any held temporary URI permissions. */
    fun consumeDrop(): AdaptiveDropResult? {
        val consumed = consumeDropWithRelease() ?: return null
        consumed.release()
        return consumed.result
    }

    fun clear() {
        isDragHovering = false
        pendingDrop = null
        releasePendingPermissions()
    }

    private fun releasePendingPermissions() {
        val release = pendingRelease
        pendingRelease = null
        runCatching { release?.invoke() }
    }
}

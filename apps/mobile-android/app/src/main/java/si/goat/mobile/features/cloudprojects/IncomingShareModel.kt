package si.goat.mobile.features.cloudprojects

import java.security.MessageDigest
import java.util.Locale

/** apps/mobile/src/features/sharing/incoming-share-model.ts:32-35. */
data class IncomingShareDestination(
    val environmentId: String,
    val projectId: String,
)

data class IncomingShareAttachment(
    val uri: String,
    val name: String,
    val mimeType: String?,
    val sizeBytes: Long,
)

data class IncomingShareDraft(
    val id: String,
    val createdAtMs: Long,
    val text: String,
    val attachments: List<IncomingShareAttachment>,
    val warnings: List<String>,
    val destination: IncomingShareDestination? = null,
)

/** One stream entry extracted from Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` extras. */
data class SharedStreamItem(
    val uri: String,
    val name: String? = null,
    val mimeType: String? = null,
    val sizeBytes: Long = 0L,
)

/** Pure representation of Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` intent extras. */
data class ActionSendExtras(
    val action: String?,
    val mimeType: String? = null,
    val subject: String? = null,
    val text: String? = null,
    val streams: List<SharedStreamItem> = emptyList(),
)

/**
 * Incoming share inbox, pure `ACTION_SEND` parsing, and reserve/release rules.
 *
 * RN truth:
 * - `apps/mobile/src/features/sharing/incoming-share-model.ts:59-121,195-318,465-467`
 * - `apps/mobile/src/features/sharing/incoming-share-inbox.ts:32-48,133-187`
 * - `apps/mobile/src/features/threads/NewTaskDraftScreen.tsx:516-525`
 */
object IncomingShareModel {
    const val ACTION_SEND = "android.intent.action.SEND"
    const val ACTION_SEND_MULTIPLE = "android.intent.action.SEND_MULTIPLE"
    const val MAX_ATTACHMENTS = 10

    /** NewTaskDraftScreen.tsx:519-522. */
    const val UNAVAILABLE_TITLE = "Shared content unavailable"
    const val UNAVAILABLE_MESSAGE =
        "The shared content is no longer in the inbox. You can continue editing this task draft."

    /** incoming-share-inbox.ts:141,148,178. */
    const val RESERVE_MISSING_ERROR = "The shared content is no longer available."
    const val RESERVE_CONFLICT_ERROR = "The shared content is already reserved for another project draft."
    const val RELEASE_MISMATCH_ERROR = "The shared content reservation changed before it could be released."

    private val sharedCopy = Regex("^shared-[0-9a-f-]{36}/[^/]+$", RegexOption.IGNORE_CASE)
    private val safeExt = Regex("[^a-zA-Z0-9.+-]")

    fun isAcceptedFileUri(uri: String): Boolean = filePath(uri) != null

    fun canDeleteSharedFile(uri: String, cacheUri: String): Boolean {
        val path = canonicalAndroidPath(filePath(uri)) ?: return false
        val cache = canonicalAndroidPath(filePath(cacheUri))?.trimEnd('/')?.plus("/") ?: return false
        if (!path.startsWith(cache)) return false
        return sharedCopy.matches(path.substring(cache.length))
    }

    fun sortAndDedupe(shares: List<IncomingShareDraft>): List<IncomingShareDraft> {
        val seen = HashSet<String>()
        return shares.sortedByDescending { it.createdAtMs }.filter { seen.add(it.id) }
    }

    /** incoming-share-model.ts:465-467. */
    fun hasContent(draft: IncomingShareDraft): Boolean =
        draft.text.isNotBlank() || draft.attachments.isNotEmpty()

    /**
     * Parses Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` extras into an [IncomingShareDraft].
     * Returns `null` when [extras.action] is not a send intent or carries no text, streams, or warnings.
     *
     * RN truth: incoming-share-model.ts:195-318, incomingShareRuntime.ts:40-50.
     */
    fun parseActionSendExtras(
        extras: ActionSendExtras,
        createdAtMs: Long,
        id: String? = null,
        maxAttachments: Int = MAX_ATTACHMENTS,
    ): IncomingShareDraft? {
        if (extras.action != ACTION_SEND && extras.action != ACTION_SEND_MULTIPLE) return null
        val textParts = LinkedHashSet<String>()
        extras.subject?.trim()?.takeIf { it.isNotEmpty() }?.let(textParts::add)
        extras.text?.trim()?.takeIf { it.isNotEmpty() }?.let(textParts::add)
        val combinedText = textParts.joinToString("\n\n")

        val attachments = mutableListOf<IncomingShareAttachment>()
        val warnings = mutableListOf<String>()
        var warnedLimit = false
        val defaultMime = extras.mimeType?.trim()?.takeIf { it.isNotEmpty() }

        extras.streams.forEachIndexed { index, item ->
            val uri = item.uri.trim()
            val resolvedMime = (item.mimeType?.trim()?.takeIf { it.isNotEmpty() }
                ?: defaultMime
                ?: "application/octet-stream").lowercase(Locale.ROOT)
            if (attachments.size >= maxAttachments) {
                if (!warnedLimit) {
                    val noun = if (resolvedMime.startsWith("image/")) "images" else "files"
                    warnings += "Only the first $maxAttachments shared $noun were attached."
                    warnedLimit = true
                }
                return@forEachIndexed
            }
            if (uri.isEmpty()) {
                warnings += "One shared file could not be read."
                return@forEachIndexed
            }
            val name = item.name?.trim()?.takeIf { it.isNotEmpty() }
                ?: fallbackAttachmentName(uri, index, resolvedMime)
            attachments += IncomingShareAttachment(
                uri = uri,
                name = name,
                mimeType = resolvedMime,
                sizeBytes = item.sizeBytes.coerceAtLeast(0L),
            )
        }

        if (combinedText.isEmpty() && attachments.isEmpty() && warnings.isEmpty()) return null
        val resolvedId = id?.takeIf { it.isNotBlank() } ?: stableShareId(extras)
        return IncomingShareDraft(
            id = resolvedId,
            createdAtMs = createdAtMs,
            text = combinedText,
            attachments = attachments,
            warnings = warnings,
        )
    }

    /**
     * Pure reserve state transition matching `IncomingShareInbox.reserve`
     * (`apps/mobile/src/features/sharing/incoming-share-inbox.ts:133-159`).
     */
    fun applyReserve(
        shares: List<IncomingShareDraft>,
        shareId: String,
        destination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> {
        val target = shares.firstOrNull { it.id == shareId }
            ?: return Result.failure(IllegalStateException(RESERVE_MISSING_ERROR))
        val existing = target.destination
        if (existing != null) {
            if (existing != destination) {
                return Result.failure(IllegalStateException(RESERVE_CONFLICT_ERROR))
            }
            return Result.success(sortAndDedupe(shares))
        }
        val updated = shares.map { draft ->
            if (draft.id == shareId) draft.copy(destination = destination) else draft
        }
        return Result.success(sortAndDedupe(updated))
    }

    /**
     * Pure release state transition matching `IncomingShareInbox.releaseReservation`
     * (`apps/mobile/src/features/sharing/incoming-share-inbox.ts:161-187`).
     */
    fun applyReleaseReservation(
        shares: List<IncomingShareDraft>,
        shareId: String,
        expectedDestination: IncomingShareDestination,
    ): Result<List<IncomingShareDraft>> {
        val target = shares.firstOrNull { it.id == shareId }
            ?: return Result.success(sortAndDedupe(shares))
        val existing = target.destination ?: return Result.success(sortAndDedupe(shares))
        if (existing != expectedDestination) {
            return Result.failure(IllegalStateException(RELEASE_MISMATCH_ERROR))
        }
        val updated = shares.map { draft ->
            if (draft.id == shareId) draft.copy(destination = null) else draft
        }
        return Result.success(sortAndDedupe(updated))
    }

    private fun stableShareId(extras: ActionSendExtras): String {
        val fingerprint = buildString {
            append(extras.action.orEmpty()).append('\u0000')
            append(extras.mimeType.orEmpty()).append('\u0000')
            append(extras.subject.orEmpty()).append('\u0000')
            append(extras.text.orEmpty()).append('\u0000')
            extras.streams.forEach { stream ->
                append(stream.uri).append('|').append(stream.mimeType.orEmpty()).append('\u0000')
            }
        }
        val digest = MessageDigest.getInstance("SHA-256").digest(fingerprint.toByteArray(Charsets.UTF_8))
        val hex = buildString(digest.size * 2) {
            for (b in digest) {
                val v = b.toInt() and 0xFF
                append("0123456789abcdef"[v ushr 4])
                append("0123456789abcdef"[v and 0x0F])
            }
        }
        return "share-$hex"
    }

    /** incoming-share-model.ts:251-263. */
    private fun fallbackAttachmentName(uri: String, index: Int, mimeType: String): String {
        val withoutQuery = uri.substringBefore('?').substringBefore('#')
        val lastSegment = withoutQuery.substringAfterLast('/', "").trim()
        if (lastSegment.isNotEmpty() && !lastSegment.contains(':')) {
            val decoded = runCatching { PercentEncoding.decode(lastSegment) }.getOrDefault(lastSegment)
            if (decoded.isNotBlank() && !decoded.contains('/')) return decoded
        }
        val parts = mimeType.split('/')
        val family = parts.firstOrNull()?.lowercase(Locale.ROOT)
        val kind = if (family == "image" || family == "audio" || family == "video") family else "file"
        val rawSub = parts.getOrNull(1)?.replace(safeExt, "").orEmpty()
        val ext = rawSub.ifEmpty { if (kind == "image") "png" else "bin" }
        return "shared-$kind-${index + 1}.$ext"
    }

    private fun filePath(uri: String): String? {
        val trimmed = uri.trim()
        if (!trimmed.startsWith("file://", ignoreCase = true)) return null
        val rest = trimmed.substring("file://".length)
        val slash = rest.indexOf('/')
        if (slash < 0) return null
        var rawPath = rest.substring(slash)
        val cut = rawPath.indexOfAny(charArrayOf('?', '#'))
        if (cut >= 0) rawPath = rawPath.substring(0, cut)
        val path = try {
            PercentEncoding.decode(rawPath)
        } catch (error: IllegalArgumentException) {
            return null
        }
        if (path.split('/').contains("..")) return null
        return if (path.startsWith("/private/var/")) path.removePrefix("/private") else path
    }

    private fun canonicalAndroidPath(path: String?): String? {
        if (path == null) return null
        return if (path.startsWith("/data/user/0/")) {
            "/data/data/" + path.removePrefix("/data/user/0/")
        } else {
            path
        }
    }
}

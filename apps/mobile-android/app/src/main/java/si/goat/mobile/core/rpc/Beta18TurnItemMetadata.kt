package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import java.util.Locale

internal data class ToolOutputLink(
    val uri: String,
    val name: String,
)

internal data class ToolOutputImageRef(
    val index: Int,
    val attachmentId: String? = null,
    val mimeType: String? = null,
    val label: String = "Image ${index + 1}",
)

internal data class TurnItemDetailMeta(
    val itemId: String,
    val itemType: String,
    val outputOmitted: Boolean = false,
    val hasSummarizedInput: Boolean = false,
    val outputImages: List<ToolOutputImageRef> = emptyList(),
    val outputLinks: List<ToolOutputLink> = emptyList(),
    val attachments: List<ComposerAttachment> = emptyList(),
    val screenCellReceipts: List<String> = emptyList(),
    val screenCellError: String? = null,
) {
    val needsLazyFetch: Boolean
        get() = outputOmitted || hasSummarizedInput

    val hasRichContent: Boolean
        get() = outputImages.isNotEmpty() || outputLinks.isNotEmpty() || attachments.isNotEmpty() ||
            screenCellReceipts.isNotEmpty() || !screenCellError.isNullOrBlank()
}

internal data class TurnThreadCreatedTarget(
    val itemId: String,
    val runId: String?,
    val targetThreadId: String,
    val targetRunId: String? = null,
    val targetProviderInstanceId: String? = null,
    val targetModel: String? = null,
    val targetMachineNodeId: String? = null,
    val targetMachineName: String? = null,
    val targetPeerNodeId: String? = null,
    val title: String? = null,
)

internal data class DeferredTurnRange(
    val runId: String,
    val fromSeq: Long,
    val toSeq: Long,
    val omittedItems: Int = 0,
    val durationMs: Long? = null,
)

internal data class ErrorRowMeta(
    val itemId: String,
    val title: String,
    val message: String?,
    val errorLog: String?,
    val timeLabel: String?,
    val usageLimit: Boolean,
)

/**
 * Bounded thread-safe metadata side-table populated by [LiveGoatCoreClientItemParser] and
 * [LiveGoatCoreClientFeedParser] for Beta .18 rich turn-item fields (`outputOmitted`, summarized
 * `input`, `thread_created` targets, turn checkpoints, `foldedTurns` seq ranges, `screen_cell`
 * attachments/receipts, and `error` row message/time metadata).
 */
internal object TurnItemRichMetadataStore {
    private const val MAX_ITEMS = 512
    private const val MAX_RUNS = 256

    private val lock = Any()
    private val _revisionFlow = MutableStateFlow(0L)
    val revisionFlow: StateFlow<Long> = _revisionFlow.asStateFlow()
    private val itemDetails = LinkedHashMap<String, TurnItemDetailMeta>()
    private val threadCreatedByItemId = LinkedHashMap<String, TurnThreadCreatedTarget>()
    private val threadCreatedByRunId = LinkedHashMap<String, List<TurnThreadCreatedTarget>>()
    private val checkpointByRunId = LinkedHashMap<String, ThreadFeedCheckpoint>()
    private val foldedRangeByRunId = LinkedHashMap<String, DeferredTurnRange>()
    private val errorMetaByItemId = LinkedHashMap<String, ErrorRowMeta>()

    private fun bumpRevision() {
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    private fun <K, V> putBounded(map: LinkedHashMap<K, V>, key: K, value: V, maxSize: Int) {
        map.remove(key)
        map[key] = value
        while (map.size > maxSize) {
            val eldest = map.keys.firstOrNull() ?: break
            map.remove(eldest)
        }
    }

    private fun normalizeItemId(rawId: String): String =
        rawId.removePrefix("error:").removePrefix("work-row:").removeSuffix(":tool").removeSuffix(":diff")

    fun recordItemDetail(meta: TurnItemDetailMeta) = synchronized(lock) {
        putBounded(itemDetails, meta.itemId, meta, MAX_ITEMS)
        bumpRevision()
    }

    fun itemDetail(rawId: String): TurnItemDetailMeta? = synchronized(lock) {
        itemDetails[rawId] ?: itemDetails[normalizeItemId(rawId)]
    }

    fun needsLazyFetch(rawId: String): Boolean = itemDetail(rawId)?.needsLazyFetch == true

    fun canExpand(rawId: String): Boolean {
        val meta = itemDetail(rawId) ?: return false
        return meta.needsLazyFetch || meta.hasRichContent
    }

    fun attachmentsForItem(rawId: String): List<ComposerAttachment> =
        itemDetail(rawId)?.attachments.orEmpty()

    fun linksForItem(rawId: String): List<ToolOutputLink> =
        itemDetail(rawId)?.outputLinks.orEmpty()

    fun recordThreadCreated(target: TurnThreadCreatedTarget) = synchronized(lock) {
        putBounded(threadCreatedByItemId, target.itemId, target, MAX_ITEMS)
        val rid = target.runId?.takeIf { it.isNotBlank() }
        if (rid != null) {
            val current = threadCreatedByRunId[rid].orEmpty()
            val deduped = current.filterNot {
                it.targetThreadId == target.targetThreadId && it.targetMachineNodeId == target.targetMachineNodeId
            } + target
            putBounded(threadCreatedByRunId, rid, deduped, MAX_RUNS)
        }
        bumpRevision()
    }

    fun threadCreatedForItem(rawId: String): TurnThreadCreatedTarget? = synchronized(lock) {
        threadCreatedByItemId[rawId] ?: threadCreatedByItemId[normalizeItemId(rawId)]
    }

    fun threadCreatedForRun(runId: String?): List<TurnThreadCreatedTarget> {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return emptyList()
        return synchronized(lock) { threadCreatedByRunId[clean].orEmpty() }
    }

    fun recordCheckpoint(checkpoint: ThreadFeedCheckpoint) = synchronized(lock) {
        if (checkpoint.runId.isBlank()) return@synchronized
        putBounded(checkpointByRunId, checkpoint.runId, checkpoint, MAX_RUNS)
        bumpRevision()
    }

    fun checkpointForRun(runId: String?): ThreadFeedCheckpoint? {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return synchronized(lock) { checkpointByRunId[clean] }
    }

    fun recordFoldedTurnRange(range: DeferredTurnRange) = synchronized(lock) {
        if (range.runId.isBlank() || range.toSeq < range.fromSeq || range.fromSeq <= 0L) return@synchronized
        putBounded(foldedRangeByRunId, range.runId, range, MAX_RUNS)
        bumpRevision()
    }

    fun foldedTurnRange(runId: String?): DeferredTurnRange? {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return synchronized(lock) { foldedRangeByRunId[clean] }
    }

    fun recordErrorMeta(meta: ErrorRowMeta) = synchronized(lock) {
        putBounded(errorMetaByItemId, meta.itemId, meta, MAX_ITEMS)
        bumpRevision()
    }

    fun errorMeta(rawId: String): ErrorRowMeta? = synchronized(lock) {
        errorMetaByItemId[rawId] ?: errorMetaByItemId[normalizeItemId(rawId)]
    }

    fun clearForTests() = synchronized(lock) {
        itemDetails.clear()
        threadCreatedByItemId.clear()
        threadCreatedByRunId.clear()
        checkpointByRunId.clear()
        foldedRangeByRunId.clear()
        errorMetaByItemId.clear()
        bumpRevision()
    }
}

/**
 * Assistant `NO_REPLY` / `[SILENT]` / leaked protocol suppression matching RN
 * `mobileInternalTurnNotice.ts:310-371` and `botNotifyDedup.ts`, delegating core placeholder
 * recognition through [MobileWireFfi.isNoReplySuppressed].
 */
internal object Beta18NoReplySuppression {
    private val PLAINTEXT_FENCE_INFOS = setOf("text", "txt", "plain", "plaintext", "markdown", "md")
    private val SILENT_EXACT_PREFIXES = listOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val NO_REPLY_PHRASE_PREFIXES = listOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val STREAM_HOLD_MAX_CHARS = 128
    private const val WRAP_CHARS = "()[]<>\"'*_.!…-—–。`~“”‘’"
    private const val TRAILING_PUNCT_CHARS = "()[]<>\"'*.!…-—–。`~“”‘’"
    private val STANDALONE_ROLE_RE = Regex("^(?:user|assistant|model|system)$", RegexOption.IGNORE_CASE)
    private val INTERNAL_TAIL_LINE_RE = Regex(
        "^(?:(?:user|assistant|model|system)$|<USER_REQUEST\\b|</USER_REQUEST>|<ADDITIONAL_METADATA\\b|</ADDITIONAL_METADATA>|<remote_reports\\b|</remote_reports>|\\[GOAT watchdog:|\\[GOAT work ledger:|\\[GOAT work queue\\]|\\[GOAT runtime note:|\\[GOAT: (?:the agent in GOAT thread|this message came through GOAT's tools))",
        RegexOption.IGNORE_CASE,
    )
    private val STREAM_INTERNAL_TAIL_PREFIXES = listOf(
        "user", "assistant", "model", "system",
        "<user_request>", "</user_request>",
        "<additional_metadata>", "</additional_metadata>",
        "<remote_reports>", "</remote_reports>",
        "[goat watchdog:", "[goat work ledger:", "[goat work queue]",
        "[goat runtime note:", "[goat: the agent in goat thread",
        "[goat: this message came through goat's tools",
    )
    private val FENCE_START_RE = Regex("^(`{3,}|~{3,})([^\\r\\n]*)")
    private val PROTOCOL_TAG_RE = Regex("<(?:USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\\b", RegexOption.IGNORE_CASE)

    fun isSuppressedSettledAssistant(text: String): Boolean {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        if (MobileWireFfi.isNoReplySuppressed(trimmed)) return true
        val fencedEnd = fencedNoReplyEndIndex(trimmed)
        if (fencedEnd != null) {
            val tail = trimmed.substring(fencedEnd)
            if (tail.isBlank() || isInternalTail(tail, streaming = false)) return true
        }
        val (firstLine, rest) = splitFirstLine(trimmed)
        if (MobileWireFfi.isNoReplySuppressed(firstLine) &&
            (rest.isBlank() || isInternalTail(rest, streaming = false))
        ) {
            return true
        }
        if (PROTOCOL_TAG_RE.containsMatchIn(trimmed) &&
            ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed).isBlank()
        ) {
            return true
        }
        return false
    }

    fun isSuppressedStreamingAssistant(text: String): Boolean {
        val trimmed = text.trimStart()
        if (trimmed.isEmpty()) return false
        if (isStreamingNonPlaintextCodeFence(trimmed)) return false
        if (isSuppressedSettledAssistant(trimmed)) return true
        val fencedEnd = fencedNoReplyEndIndex(trimmed)
        if (fencedEnd != null) {
            val tail = trimmed.substring(fencedEnd)
            if (tail.isBlank() || isInternalTail(tail, streaming = true)) return true
        }
        val (firstLine, rest) = splitFirstLine(trimmed)
        if (rest.isNotEmpty()) {
            if (MobileWireFfi.isNoReplySuppressed(firstLine) && isInternalTail(rest, streaming = true)) {
                return true
            }
            if (couldBeFencedNoReplyPrefix(trimmed)) return true
            return false
        }
        if (trimmed.length > STREAM_HOLD_MAX_CHARS) return false
        return couldBeSilentOrPhrasePrefix(trimmed) || couldBeFencedNoReplyPrefix(trimmed)
    }

    private fun isStreamingNonPlaintextCodeFence(trimmedStart: String): Boolean {
        val match = FENCE_START_RE.find(trimmedStart) ?: return false
        val info = match.groupValues[2].trim().lowercase(Locale.US)
        if (info.isEmpty()) return false
        return PLAINTEXT_FENCE_INFOS.none { it.startsWith(info) }
    }

    private fun fencedNoReplyEndIndex(trimmed: String): Int? {
        val match = FENCE_START_RE.find(trimmed) ?: return null
        val fence = match.groupValues[1]
        val info = match.groupValues[2].trim().lowercase(Locale.US)
        if (info.isNotEmpty() && info !in PLAINTEXT_FENCE_INFOS) return null
        val nl = trimmed.indexOf('\n', match.range.last + 1)
        if (nl < 0) return null
        val afterOpen = trimmed.substring(nl + 1)
        val closeIdx = afterOpen.indexOf("\n$fence")
        if (closeIdx < 0) return null
        val inner = afterOpen.substring(0, closeIdx).trim()
        if (!MobileWireFfi.isNoReplySuppressed(inner)) return null
        var end = nl + 1 + closeIdx + 1 + fence.length
        while (end < trimmed.length && (trimmed[end] == ' ' || trimmed[end] == '\t')) end++
        if (end < trimmed.length && trimmed[end] == '\r') end++
        if (end < trimmed.length && trimmed[end] == '\n') end++
        return end
    }

    private fun couldBeFencedNoReplyPrefix(trimmed: String): Boolean {
        if (!trimmed.startsWith("`") && !trimmed.startsWith("~")) return false
        val ch = trimmed[0]
        var openLen = 0
        while (openLen < trimmed.length && trimmed[openLen] == ch) openLen++
        if (openLen == 1 && ch == '`') {
            val rest = trimmed.substring(1)
            val close = rest.indexOf('`')
            return if (close >= 0) {
                rest.substring(close + 1).isBlank() && MobileWireFfi.isNoReplySuppressed(rest.substring(0, close))
            } else {
                !rest.contains('\n') && couldBeSilentOrPhrasePrefix(rest)
            }
        }
        if (openLen < 3) return openLen == trimmed.length
        val nl = trimmed.indexOf('\n', openLen)
        if (nl < 0) {
            val info = trimmed.substring(openLen).trim().lowercase(Locale.US)
            return info.isEmpty() || PLAINTEXT_FENCE_INFOS.any { it.startsWith(info) }
        }
        val body = trimmed.substring(nl + 1).trimStart()
        if (body.isEmpty()) return true
        val innerNl = body.indexOf('\n')
        if (innerNl < 0) return couldBeSilentOrPhrasePrefix(body)
        val innerFirst = body.substring(0, innerNl)
        if (!MobileWireFfi.isNoReplySuppressed(innerFirst)) return false
        val after = body.substring(innerNl + 1).trim()
        return after.isEmpty() || after.all { it == ch }
    }

    private fun couldBeSilentOrPhrasePrefix(text: String): Boolean {
        val lower = text.trimStart().lowercase(Locale.US)
        if (lower.isEmpty()) return true
        if ("[silent]".startsWith(lower)) return true
        if (lower.startsWith("[silent]") && (lower.length == 8 || lower[8].isWhitespace())) return true
        val stripped = lower.trimStart { it.isWhitespace() || it in WRAP_CHARS }
        if (stripped.isEmpty()) return true
        if (SILENT_EXACT_PREFIXES.any { it.startsWith(stripped) }) return true
        val trailingWrapIdx = stripped.indexOfFirst { it in TRAILING_PUNCT_CHARS }
        if (trailingWrapIdx >= 0) {
            val body = stripped.substring(0, trailingWrapIdx).trim()
            val tail = stripped.substring(trailingWrapIdx)
            if (tail.any { !it.isWhitespace() && it !in WRAP_CHARS }) return false
            return body in SILENT_EXACT_PREFIXES || body in NO_REPLY_PHRASE_PREFIXES
        }
        val core = stripped.trimEnd()
        if (core.isEmpty()) return true
        val normalized = if (stripped.length > core.length) "$core " else core
        if (SILENT_EXACT_PREFIXES.any { (it.startsWith(core) && stripped.length == core.length) || it == core }) return true
        if (NO_REPLY_PHRASE_PREFIXES.any { it.startsWith(normalized) || it == core }) return true
        return false
    }

    private fun isInternalTail(rawTail: String, streaming: Boolean): Boolean {
        val sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawTail).trim()
        if (sanitized.isEmpty()) return true
        val lines = sanitized.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList()
        if (lines.isEmpty()) return true
        if (lines.all { STANDALONE_ROLE_RE.matches(it) }) return true
        val first = lines[0]
        if (INTERNAL_TAIL_LINE_RE.containsMatchIn(first)) {
            if (lines.size == 1 || !STANDALONE_ROLE_RE.matches(first)) return true
            val second = lines[1]
            if (INTERNAL_TAIL_LINE_RE.containsMatchIn(second)) return true
            if (streaming && lines.size == 2) {
                val lowerSecond = second.lowercase(Locale.US)
                if (STREAM_INTERNAL_TAIL_PREFIXES.any { it.startsWith(lowerSecond) }) return true
            }
            return false
        }
        if (streaming && lines.size == 1) {
            val lowerFirst = first.lowercase(Locale.US)
            if (STREAM_INTERNAL_TAIL_PREFIXES.any { it.startsWith(lowerFirst) }) return true
        }
        return false
    }

    private fun splitFirstLine(trimmed: String): Pair<String, String> {
        val nl = trimmed.indexOf('\n')
        return if (nl < 0) trimmed to "" else trimmed.substring(0, nl).trimEnd('\r') to trimmed.substring(nl + 1)
    }
}

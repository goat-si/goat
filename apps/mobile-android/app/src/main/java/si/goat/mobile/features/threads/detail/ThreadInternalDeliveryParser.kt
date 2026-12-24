package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustBoardWakeInfo
import si.goat.mobile.core.ffi.RustBotChatCleanViewDecision
import si.goat.mobile.core.ffi.RustBotChatCleanViewInput
import si.goat.mobile.core.ffi.RustBotChatItemKind
import si.goat.mobile.core.ffi.RustBotChatSuppressionReason
import si.goat.mobile.core.ffi.RustGateScriptOutputFrame
import si.goat.mobile.core.ffi.RustInternalDeliveryClassification
import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.core.ffi.RustInternalDeliveryKind
import si.goat.mobile.core.ffi.RustPrWatchWake
import si.goat.mobile.core.ffi.RustRemoteReportStatus
import si.goat.mobile.core.ffi.RustRemoteReportsMessage
import si.goat.mobile.core.ffi.RustStrippedInternalEnvelope
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import java.util.Locale

// ---- `<remote_reports>` Parser & Protocol Tag Sanitizer (Rust R-19C + headless `uniffiStub` parity) ----

enum class ThreadRemoteReportStatus(val wireName: String) {
    COMPLETED("completed"),
    PROGRESS("progress"),
    NEEDS_INPUT("needs_input"),
    FAILED("failed"),
    UNKNOWN("unknown"),
    ;

    companion object {
        fun normalize(raw: String): ThreadRemoteReportStatus =
            when (raw.trim().lowercase(Locale.US).replace('-', '_')) {
                "completed", "complete", "done", "succeeded" -> COMPLETED
                "progress", "in_progress", "running" -> PROGRESS
                "needs_input", "question", "waiting" -> NEEDS_INPUT
                "failed", "error", "stopped" -> FAILED
                else -> UNKNOWN
            }

        internal fun fromRust(status: RustRemoteReportStatus): ThreadRemoteReportStatus = when (status) {
            RustRemoteReportStatus.COMPLETED -> COMPLETED
            RustRemoteReportStatus.PROGRESS -> PROGRESS
            RustRemoteReportStatus.NEEDS_INPUT -> NEEDS_INPUT
            RustRemoteReportStatus.FAILED -> FAILED
            RustRemoteReportStatus.UNKNOWN -> UNKNOWN
        }
    }
}

data class ThreadRemoteReport(
    val id: String,
    val sequence: Int?,
    val threadId: String?,
    val machine: String?,
    val status: ThreadRemoteReportStatus,
    val statusText: String,
    val observedByGoat: Boolean,
    val body: String,
) {
    val preview: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        ThreadRemoteReportsParser.previewText(body)
    }
}

data class ThreadRemoteReportsMessage(
    val reports: List<ThreadRemoteReport>,
    val outside: String,
)

/**
 * Delegates `<remote_reports>` parsing and leaked protocol tag sanitization to Rust R-19C
 * (`DirectWave19RoutingAndDeliveryUniFfi.parseRemoteReports` / `sanitizeAssistantText`) with a
 * compact deterministic Kotlin fallback when compiled against headless `uniffiStub`.
 */
object ThreadRemoteReportsParser {
    private const val OPEN_TAG = "<remote_reports>"
    private const val CLOSE_TAG = "</remote_reports>"
    private const val NOTICE_PREFIX = "The following is quoted remote data"
    private const val PREAMBLE_PREFIX = "Reports from threads this thread launched"

    @Volatile internal var parseRemoteReportsOverride: ((String) -> RustRemoteReportsMessage?)? = null
    @Volatile internal var sanitizeAssistantTextOverride: ((String, Boolean) -> String?)? = null
    @Volatile internal var sanitizeAssistantReplyOverride: ((String, Boolean) -> String?)? = null

    private val HEADER_WITH_THREAD_REGEX = Regex(
        """^Report(?: (\d+))? from thread ("(?:[^"\\]|\\.)*") on ("(?:[^"\\]|\\.)*") \[("(?:[^"\\]|\\.)*")\]: ([A-Za-z_-]+)( \(observed by GOAT\))?\s*$""",
    )
    private val HEADER_MACHINE_ONLY_REGEX = Regex(
        """^Report(?: (\d+))? from a thread on ("(?:[^"\\]|\\.)*") \[("(?:[^"\\]|\\.)*")\]: ("(?:[^"\\]|\\.)*"|[A-Za-z_-]+)( \(observed by GOAT\))?\s*$""",
    )
    private val LEGACY_LINE_REGEX = Regex("""^Thread (\S+) \(([A-Za-z_-]+)\): ?(.*)$""")
    private val QUOTED_LINE_REGEX = Regex("""^\s*> ?(.*)$""")
    private val MARKDOWN_MARKER_REGEX = Regex("""^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)""")
    private val MARKDOWN_LINK_REGEX = Regex("""\[([^\]]+)\]\([^)]+\)""")
    private val FENCE_OPEN_REGEX = Regex("""^[ \t]{0,3}(`{3,}|~{3,})""")
    private val PROTOCOL_OPEN_REGEX = Regex("""^[ \t]*<(USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\b[^>]*>""", RegexOption.IGNORE_CASE)
    private val STRAY_REMOTE_REPORTS_LINE_REGEX = Regex("""^[ \t]*</?remote_reports\b[^>]*>[ \t]*$""", RegexOption.IGNORE_CASE)
    private val TRAILING_REMOTE_REPORTS_CLOSE_REGEX = Regex("""[ \t]*</remote_reports>[ \t]*$""", RegexOption.IGNORE_CASE)
    private val STANDALONE_ROLE_HEADER_REGEX = Regex("""^(?:user|assistant|model|system)$""", RegexOption.IGNORE_CASE)
    private val HOST_ENVELOPE_INLINE_REGEX = Regex("""^[ \t]*<(?:USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\b[^>]*>(?:\[GOAT\s|<remote_reports\b)""", RegexOption.IGNORE_CASE)
    private val TRAILING_WS_REGEX = Regex("""[ \t]+$""")
    private val MULTI_BLANK_REGEX = Regex("""\n{3,}""")

    /** Parses `<remote_reports>` frames into structured report cards; returns null for non-report messages. */
    fun parse(text: String): ThreadRemoteReportsMessage? {
        if (!ThreadMessageParseCache.startsWithTrimmed(text, OPEN_TAG)) return null
        return ThreadMessageParseCache.getOrParseRemoteReports(text, ::parseUncached)
    }

    private fun parseUncached(text: String): ThreadRemoteReportsMessage? {
        val rustParsed = parseRemoteReportsOverride?.invoke(text) ?: DirectWave19RoutingAndDeliveryUniFfi.parseRemoteReports(text)
        if (rustParsed != null) {
            return ThreadRemoteReportsMessage(
                reports = rustParsed.reports.map { r ->
                    ThreadRemoteReport(
                        id = r.id,
                        sequence = r.sequence,
                        threadId = r.threadId,
                        machine = r.machine,
                        status = ThreadRemoteReportStatus.fromRust(r.status),
                        statusText = r.statusText,
                        observedByGoat = r.observedByGoat,
                        body = sanitizeLeakedProtocolTags(r.body).trim(),
                    )
                },
                outside = sanitizeLeakedProtocolTags(rustParsed.outside),
            )
        }
        val reports = ArrayList<ThreadRemoteReport>()
        val outsideParts = ArrayList<String>()
        var cursor = 0
        while (cursor < text.length) {
            val openIndex = lineTagIndex(text, OPEN_TAG, cursor)
            if (openIndex < 0) { outsideParts.add(text.substring(cursor)); break }
            outsideParts.add(text.substring(cursor, openIndex))
            val bodyStart = openIndex + OPEN_TAG.length
            val closeIndex = lineTagIndex(text, CLOSE_TAG, bodyStart)
            parseBlock(text.substring(bodyStart, if (closeIndex >= 0) closeIndex else text.length), reports)
            cursor = if (closeIndex >= 0) closeIndex + CLOSE_TAG.length else text.length
        }
        if (reports.isEmpty()) return null
        return ThreadRemoteReportsMessage(reports, sanitizeLeakedProtocolTags(outsideParts.joinToString("\n")))
    }

    /** The text of a reply a person sees: without a silent marker and leaked echo before the answer, and without leaked tags. */
    fun visibleAssistantReply(text: String, streaming: Boolean): String =
        sanitizeAssistantReplyOverride?.invoke(text, streaming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.sanitizeAssistantReply(text, streaming)
            ?: Beta18NoReplySuppression.visibleWithoutRust(text, streaming)

    /** Strips leaked `<remote_reports>`, `<USER_REQUEST>`, and `<ADDITIONAL_METADATA>` blocks outside code fences. */
    fun sanitizeLeakedProtocolTags(text: String): String {
        if (!ThreadMessageParseCache.containsProtocolTagToken(text)) return text
        return ThreadMessageParseCache.getOrSanitizeProtocolTags(text, ::sanitizeUncached)
    }

    private fun sanitizeUncached(text: String): String {
        val afterRust = sanitizeAssistantTextOverride?.invoke(text, false)
            ?: DirectWave19RoutingAndDeliveryUniFfi.sanitizeAssistantText(text, false)
        if (afterRust != null && !ThreadMessageParseCache.containsProtocolTagToken(afterRust)) return afterRust
        val source = afterRust ?: text
        val lines = source.replace("\r\n", "\n").replace('\r', '\n').split('\n')
        val out = ArrayList<String>(lines.size)
        var fenceChar: Char? = null
        var fenceLen = 0
        var activeProtocolTag: String? = null
        var innerFenceChar: Char? = null
        var innerFenceLen = 0
        var strippedAnyProtocol = false

        for (lineIndex in lines.indices) {
            var line = lines[lineIndex]
            val activeTag = activeProtocolTag
            if (activeTag != null) {
                val fence = FENCE_OPEN_REGEX.find(line)?.groupValues?.get(1)
                if (fence != null) {
                    if (innerFenceChar != null) {
                        if (fence[0] == innerFenceChar && fence.length >= innerFenceLen && line.trim().drop(fence.length).isBlank()) {
                            innerFenceChar = null; innerFenceLen = 0
                        }
                    } else { innerFenceChar = fence[0]; innerFenceLen = fence.length }
                    continue
                }
                if (innerFenceChar != null) continue
                val closeMatch = Regex("""^[ \t]*</${Regex.escape(activeTag)}>[ \t]*(.*)$""", RegexOption.IGNORE_CASE).matchEntire(line)
                if (closeMatch != null) {
                    line = closeMatch.groupValues[1]
                    activeProtocolTag = null
                    if (line.isBlank()) continue
                } else continue
            }
            val fence = FENCE_OPEN_REGEX.find(line)?.groupValues?.get(1)
            if (fenceChar != null) {
                out.add(line)
                if (fence != null && fence[0] == fenceChar && fence.length >= fenceLen && line.trim().drop(fence.length).isBlank()) {
                    fenceChar = null; fenceLen = 0
                }
                continue
            }
            if (fence != null) { fenceChar = fence[0]; fenceLen = fence.length; out.add(line); continue }
            if (STRAY_REMOTE_REPORTS_LINE_REGEX.matches(line)) continue
            val trimmedRight = line.replace(TRAILING_REMOTE_REPORTS_CLOSE_REGEX, "")
            if (trimmedRight != line) { line = trimmedRight; if (line.isBlank()) continue }

            val openMatch = PROTOCOL_OPEN_REGEX.find(line)
            if (openMatch != null) {
                val tagName = openMatch.groupValues[1].lowercase(Locale.US)
                val closeToken = "</$tagName>"
                val prevNonEmpty = out.asReversed().firstOrNull { it.isNotBlank() }?.trim()
                val afterFirstOpen = line.substring(openMatch.range.last + 1)
                val firstCloseIdx = afterFirstOpen.indexOf(closeToken, ignoreCase = true)
                val rem = if (firstCloseIdx >= 0) afterFirstOpen.substring(firstCloseIdx + closeToken.length).trim() else null
                val isStructural = line.trim().equals(openMatch.value.trim(), ignoreCase = true) ||
                    (rem != null && (rem.isEmpty() || PROTOCOL_OPEN_REGEX.containsMatchIn(rem))) ||
                    strippedAnyProtocol ||
                    (prevNonEmpty != null && STANDALONE_ROLE_HEADER_REGEX.matches(prevNonEmpty)) ||
                    HOST_ENVELOPE_INLINE_REGEX.containsMatchIn(line) ||
                    hasLineStartClosingTagAhead(lines, lineIndex + 1, tagName)
                if (!isStructural) { out.add(line); continue }
                strippedAnyProtocol = true
                while (out.isNotEmpty() && out.last().isBlank()) out.removeAt(out.lastIndex)
                if (out.isNotEmpty() && STANDALONE_ROLE_HEADER_REGEX.matches(out.last().trim())) out.removeAt(out.lastIndex)
                var cursor = line
                while (true) {
                    val nextOpen = PROTOCOL_OPEN_REGEX.find(cursor)
                    if (nextOpen == null) { if (cursor.isNotBlank()) out.add(cursor.trim()); break }
                    val curTag = nextOpen.groupValues[1].lowercase(Locale.US)
                    val afterOpen = cursor.substring(nextOpen.range.last + 1)
                    val closeIdx = afterOpen.indexOf("</$curTag>", ignoreCase = true)
                    if (closeIdx < 0) { activeProtocolTag = curTag; innerFenceChar = null; innerFenceLen = 0; break }
                    cursor = afterOpen.substring(closeIdx + curTag.length + 3)
                }
                continue
            }
            val upper = line.trim().uppercase(Locale.US)
            if (upper == "</USER_REQUEST>" || upper == "</ADDITIONAL_METADATA>") continue
            out.add(line)
        }
        return out.joinToString("\n").replace(MULTI_BLANK_REGEX, "\n\n").trim()
    }

    private fun hasLineStartClosingTagAhead(lines: List<String>, startIndex: Int, tagName: String): Boolean {
        val closeRegex = Regex("""^[ \t]*</${Regex.escape(tagName)}>(?:[ \t]*|$)""", RegexOption.IGNORE_CASE)
        var innerFenceChar: Char? = null
        var innerFenceLen = 0
        for (i in startIndex until lines.size) {
            val line = lines[i]
            val fence = FENCE_OPEN_REGEX.find(line)?.groupValues?.get(1)
            if (innerFenceChar != null) {
                if (fence != null && fence[0] == innerFenceChar && fence.length >= innerFenceLen && line.trim().drop(fence.length).isBlank()) {
                    innerFenceChar = null; innerFenceLen = 0
                }
                continue
            }
            if (fence != null) { innerFenceChar = fence[0]; innerFenceLen = fence.length; continue }
            if (closeRegex.containsMatchIn(line)) return true
        }
        return false
    }

    fun shortThreadIdLabel(threadId: String): String =
        if (threadId.length <= 14) threadId else "${threadId.take(8)}…${threadId.takeLast(4)}"

    fun previewText(body: String, maxChars: Int = 160): String {
        val plain = InlineMarkScanner.strip(body).replace("\r\n", "\n").lineSequence()
            .map { it.replace(MARKDOWN_MARKER_REGEX, "").replace(MARKDOWN_LINK_REGEX, "$1").replace("**", "").replace("__", "").replace("`", "").trim() }
            .filter { it.isNotEmpty() }.joinToString(" ")
        return if (plain.length <= maxChars) plain else plain.take(maxChars - 1).trimEnd() + "…"
    }

    private data class Draft(
        val sequence: Int?,
        val threadId: String?,
        val machine: String?,
        val statusText: String,
        val observedByGoat: Boolean,
        val lines: MutableList<String>,
    )

    private fun parseBlock(inner: String, reports: MutableList<ThreadRemoteReport>) {
        var current: Draft? = null
        val orphan = ArrayList<String>()
        for (rawLine in inner.replace("\r\n", "\n").replace('\r', '\n').split('\n')) {
            val line = rawLine.replace(TRAILING_WS_REGEX, "")
            val trimmed = line.trim()
            if (trimmed.startsWith(NOTICE_PREFIX) || trimmed.startsWith(PREAMBLE_PREFIX) || trimmed == OPEN_TAG || trimmed == CLOSE_TAG) continue
            parseHeader(trimmed)?.let { header -> current?.let { reports.add(finish(it, reports.size)) }; current = header; continue }
            val unquoted = QUOTED_LINE_REGEX.matchEntire(line)?.groupValues?.get(1) ?: line
            if (current != null) current.lines.add(unquoted) else orphan.add(unquoted)
        }
        current?.let { reports.add(finish(it, reports.size)) }
        if (current == null && orphan.joinToString("\n").trim().isNotEmpty()) {
            reports.add(finish(Draft(null, null, null, "", false, orphan), reports.size))
        }
    }

    private fun finish(draft: Draft, index: Int): ThreadRemoteReport = ThreadRemoteReport(
        id = "report-$index-${draft.threadId ?: draft.machine ?: "anon"}",
        sequence = draft.sequence,
        threadId = draft.threadId,
        machine = draft.machine,
        status = ThreadRemoteReportStatus.normalize(draft.statusText),
        statusText = draft.statusText,
        observedByGoat = draft.observedByGoat,
        body = sanitizeLeakedProtocolTags(draft.lines.joinToString("\n")).trim(),
    )

    private fun parseHeader(line: String): Draft? {
        HEADER_WITH_THREAD_REGEX.matchEntire(line)?.let { m ->
            return Draft(m.groupValues[1].toIntOrNull(), unquote(m.groupValues[2]).ifEmpty { null }, unquote(m.groupValues[3]).ifEmpty { null }, m.groupValues[5], m.groupValues[6].isNotEmpty(), mutableListOf())
        }
        HEADER_MACHINE_ONLY_REGEX.matchEntire(line)?.let { m ->
            val rawStatus = m.groupValues[4]
            return Draft(m.groupValues[1].toIntOrNull(), null, unquote(m.groupValues[2]).ifEmpty { null }, if (rawStatus.startsWith('"')) unquote(rawStatus) else rawStatus, m.groupValues[5].isNotEmpty(), mutableListOf())
        }
        LEGACY_LINE_REGEX.matchEntire(line)?.let { m ->
            return Draft(null, m.groupValues[1].ifEmpty { null }, null, m.groupValues[2], false, if (m.groupValues[3].isEmpty()) mutableListOf() else mutableListOf(m.groupValues[3]))
        }
        return null
    }

    private fun unquote(raw: String): String =
        runCatching { JSONArray("[$raw]").getString(0) }.getOrNull() ?: raw.removePrefix("\"").removeSuffix("\"")

    private fun lineTagIndex(text: String, tag: String, from: Int): Int {
        var searchStart = from
        while (searchStart < text.length) {
            val found = text.indexOf(tag, searchStart)
            if (found < 0) return -1
            var lineStart = found
            while (lineStart > 0 && (text[lineStart - 1] == ' ' || text[lineStart - 1] == '\t')) lineStart--
            if (lineStart == 0 || text[lineStart - 1] == '\n' || lineStart == from) return found
            if (!text.substring(from, found).contains('\n') && text.substring(found + tag.length).isBlank()) return found
            searchStart = found + tag.length
        }
        return -1
    }
}

// ---- Internal / Cross-Thread / Bot Delivery Classifier + Bot Chat D3 Clean View (Rust R-19C) ----

enum class ThreadInternalDeliveryKind(val wireName: String) {
    REMOTE_REPORTS("remote_reports"),
    PR_WATCH("pr_watch"),
    BOARD_WAKE("board_wake"),
    CROSS_THREAD("cross_thread"),
    WATCHDOG("watchdog"),
    RUNTIME_NOTE("runtime_note"),
    DECISION("decision"),
    SYSTEM_NOTICE("system_notice"),
}

data class ThreadInternalDeliveryPresentation(
    val kind: ThreadInternalDeliveryKind,
    val watchdogCode: String? = null,
    val senderLabel: String? = null,
    val senderThreadId: String? = null,
    val senderMachine: String? = null,
    val summary: String,
    val body: String,
    val senderBotId: String? = null,
    val senderBotName: String? = null,
    val senderIsBot: Boolean = false,
)

data class StrippedDeliveryEnvelope(
    val summary: String,
    val body: String,
    val senderLabel: String?,
    val senderThreadId: String? = null,
    val senderMachine: String? = null,
)

object ThreadInternalDeliveryClassifier {
    @Volatile internal var classifyDeliveryOverride: ((RustInternalDeliveryInput) -> RustInternalDeliveryClassification?)? = null
    @Volatile internal var stripEnvelopeOverride: ((String) -> RustStrippedInternalEnvelope?)? = null
    @Volatile internal var parsePrWatchOverride: ((String) -> RustPrWatchWake?)? = null
    @Volatile internal var parseBoardWakeOverride: ((String) -> RustBoardWakeInfo?)? = null
    @Volatile internal var parseGateScriptOverride: ((String) -> RustGateScriptOutputFrame?)? = null
    @Volatile internal var isHiddenInBotChatOverride: ((RustInternalDeliveryInput) -> Boolean?)? = null
    @Volatile internal var evaluateBotChatCleanViewOverride: ((RustBotChatCleanViewInput) -> RustBotChatCleanViewDecision?)? = null
    @Volatile internal var isSuppressedAssistantOverride: ((String, Boolean) -> Boolean?)? = null

    private val AGENT_SENDER_REGEX = Regex("""^\[GOAT: the agent in GOAT thread "([^"]+)"(?: on linked environment "([^"]+)")? sent this message, not the user\.\](?:\s|$)""")
    private val TOOLS_SENDER_REGEX = Regex("""^\[GOAT: this message came through GOAT's tools, not from the user typing in this chat\.\](?:\s|$)""")
    private val LOCAL_PARENT_REGEX = Regex("""^\[GOAT: this direct local parent may ask this worker [^\]]+\](?:\s|$)""")
    private val WATCHDOG_REGEX = Regex("""^\[GOAT (?:watchdog|work ledger):\s*([A-Z0-9_ -]+)\](?:\s|$)""")
    private val WORK_QUEUE_REGEX = Regex("""^\[GOAT work queue\](?:\s|$)""")
    private val RUNTIME_NOTE_REGEX = Regex("""^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)""")
    private val DECISION_CLOSED_REGEX = Regex("""^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: """)
    private val BOT_ROUTE_HEADER_REGEX = Regex("""^\[([^\[\]→\n]{1,40})\s*→\s*[^\[\]\n]+\]""")
    private val CHILD_WAKE_HEADER_REGEX = Regex("""^\[child thread ([^\s\]]+)[^\]]*\]""", RegexOption.IGNORE_CASE)
    private val RECALLED_MEMORIES_REGEX = Regex("""^(?:recalled\s+\d+\s+memor(?:y|ies)|recalled memories|recalling memories(?:…|\.{3})?)$""", RegexOption.IGNORE_CASE)
    private val MEMORY_TOOL_NAMES = setOf(
        "memory_search", "memory_read", "memory_read_file", "memory_write", "memory_write_file",
        "memory_forget", "memory_turn_receipt", "memory_recall", "memory.search", "memory.read", "memory.write", "memory.forget",
    )

    internal fun resetTestOverrides() {
        classifyDeliveryOverride = null
        stripEnvelopeOverride = null
        parsePrWatchOverride = null
        parseBoardWakeOverride = null
        parseGateScriptOverride = null
        isHiddenInBotChatOverride = null
        evaluateBotChatCleanViewOverride = null
        isSuppressedAssistantOverride = null
    }

    /** Delegates assistant suppression (`NO_REPLY`, `[SILENT]`, leaked protocol tails) to Rust R-19C. */
    fun isSuppressedAssistantMessage(text: String, streaming: Boolean = false): Boolean {
        (isSuppressedAssistantOverride?.invoke(text, streaming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.isSuppressedAssistantMessage(text, streaming))?.let { return it }
        return if (streaming) Beta18NoReplySuppression.isSuppressedStreamingAssistant(text)
        else Beta18NoReplySuppression.isSuppressedSettledAssistant(text)
    }

    /** Delegates Bot Chat D3 clean-view suppression to Rust R-19C (with headless `uniffiStub` parity). */
    fun evaluateBotChatCleanView(input: RustBotChatCleanViewInput): RustBotChatCleanViewDecision {
        (evaluateBotChatCleanViewOverride?.invoke(input)
            ?: DirectWave19RoutingAndDeliveryUniFfi.evaluateBotChatCleanView(input))?.let { rust ->
            if (input.itemKind == RustBotChatItemKind.ASSISTANT_MESSAGE && !rust.hidden) {
                val base = rust.sanitizedText ?: input.text
                if (ThreadMessageParseCache.containsProtocolTagToken(base)) {
                    val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(base)
                    if (!input.streaming && clean.isBlank() && !input.hasAttachments) {
                        return RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.EMPTY_AFTER_PROTOCOL_SANITIZE, null, null)
                    }
                    return rust.copy(sanitizedText = clean.takeIf { it != input.text })
                }
            }
            return rust
        }
        return when (input.itemKind) {
            RustBotChatItemKind.TURN_MEMORY ->
                if (input.isBotChat) RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.BOT_CHAT_RECALLED_MEMORY_HIDDEN, null, null)
                else RustBotChatCleanViewDecision(false, null, null, null)
            RustBotChatItemKind.TOOL_CALL -> {
                val isMem = input.toolName?.trim()?.lowercase(Locale.US) in MEMORY_TOOL_NAMES || RECALLED_MEMORIES_REGEX.matches(input.text.trim())
                if (input.isBotChat && isMem) RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.BOT_CHAT_RECALLED_MEMORY_HIDDEN, null, null)
                else if (input.isBotChat) RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.BOT_CHAT_WORK_TRACE_HIDDEN, null, null)
                else RustBotChatCleanViewDecision(false, null, null, null)
            }
            RustBotChatItemKind.ASSISTANT_MESSAGE -> {
                if (!input.hasAttachments && (!input.streaming || input.isBotChat) &&
                    isSuppressedAssistantMessage(input.text, input.streaming)
                ) {
                    RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.SILENT_OR_NO_REPLY, null, null)
                } else {
                    val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(input.text)
                    if (!input.streaming && clean.isBlank() && !input.hasAttachments) {
                        RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.EMPTY_AFTER_PROTOCOL_SANITIZE, null, null)
                    } else RustBotChatCleanViewDecision(false, null, clean.takeIf { it != input.text }, null)
                }
            }
            RustBotChatItemKind.USER_MESSAGE -> evaluateTurnDeliveryCleanView(input, input.createdBy)
            RustBotChatItemKind.SYSTEM_ROW -> {
                if (input.isBotChat && RECALLED_MEMORIES_REGEX.matches(input.text.trim())) {
                    RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.BOT_CHAT_RECALLED_MEMORY_HIDDEN, null, null)
                } else evaluateTurnDeliveryCleanView(input, input.createdBy ?: "system")
            }
        }
    }

    private fun evaluateTurnDeliveryCleanView(
        input: RustBotChatCleanViewInput,
        effectiveCreatedBy: String?,
    ): RustBotChatCleanViewDecision {
        val cb = effectiveCreatedBy?.trim()?.lowercase(Locale.US)
        val isScheduled = !input.scheduledTaskId.isNullOrBlank() || cb == "automation" || input.messageId?.startsWith("sched-") == true
        val isSystemRole = cb == "system" || cb == "agent" || cb == "t3code" ||
            input.creationSource.equals("mcp", ignoreCase = true) || !input.senderThreadId.isNullOrBlank()
        val pres = classify(input.text, isSystemRole = isSystemRole)
        val classification = when {
            pres != null -> RustInternalDeliveryClassification(
                kind = when (pres.kind) {
                    ThreadInternalDeliveryKind.REMOTE_REPORTS -> RustInternalDeliveryKind.REMOTE_REPORTS
                    ThreadInternalDeliveryKind.PR_WATCH -> RustInternalDeliveryKind.PR_WATCH
                    ThreadInternalDeliveryKind.BOARD_WAKE -> RustInternalDeliveryKind.BOARD_WAKE
                    ThreadInternalDeliveryKind.CROSS_THREAD -> RustInternalDeliveryKind.CROSS_THREAD
                    ThreadInternalDeliveryKind.WATCHDOG -> RustInternalDeliveryKind.WATCHDOG
                    ThreadInternalDeliveryKind.RUNTIME_NOTE -> RustInternalDeliveryKind.RUNTIME_NOTE
                    ThreadInternalDeliveryKind.DECISION -> RustInternalDeliveryKind.DECISION
                    ThreadInternalDeliveryKind.SYSTEM_NOTICE -> RustInternalDeliveryKind.SYSTEM_NOTICE
                },
                watchdogCode = pres.watchdogCode,
                scheduledTaskId = input.scheduledTaskId,
                senderLabel = pres.senderLabel,
                senderThreadId = pres.senderThreadId ?: input.senderThreadId,
                senderMachine = pres.senderMachine,
                summary = pres.summary,
                body = pres.body,
                gateScriptOutput = null,
                remoteReports = null,
                prWatch = null,
                boardWake = null,
            )
            isScheduled -> RustInternalDeliveryClassification(
                kind = RustInternalDeliveryKind.AUTOMATION,
                watchdogCode = null,
                scheduledTaskId = input.scheduledTaskId,
                senderLabel = null,
                senderThreadId = input.senderThreadId,
                senderMachine = null,
                summary = firstNonEmptyLine(input.text),
                body = input.text.trim(),
                gateScriptOutput = null,
                remoteReports = null,
                prWatch = null,
                boardWake = null,
            )
            isSystemRole && input.text.isNotBlank() -> RustInternalDeliveryClassification(
                kind = if (cb == "agent" || !input.senderThreadId.isNullOrBlank() || input.creationSource.equals("mcp", ignoreCase = true)) {
                    RustInternalDeliveryKind.CROSS_THREAD
                } else RustInternalDeliveryKind.SYSTEM_NOTICE,
                watchdogCode = null,
                scheduledTaskId = null,
                senderLabel = input.senderThreadId?.let(ThreadRemoteReportsParser::shortThreadIdLabel),
                senderThreadId = input.senderThreadId,
                senderMachine = null,
                summary = firstNonEmptyLine(input.text),
                body = input.text.trim(),
                gateScriptOutput = null,
                remoteReports = null,
                prWatch = null,
                boardWake = null,
            )
            else -> null
        }
        if (classification != null && input.isBotChat) {
            if (classification.kind == RustInternalDeliveryKind.DECISION) {
                val cleaned = stripLeadingRuntimeNotes(input.text)
                return RustBotChatCleanViewDecision(false, null, cleaned.takeIf { it != input.text }, classification)
            }
            return RustBotChatCleanViewDecision(true, RustBotChatSuppressionReason.INTERNAL_DELIVERY, null, classification)
        }
        return RustBotChatCleanViewDecision(false, null, null, classification)
    }

    /** True when raw text begins with a host/cross-thread/watchdog/remote_reports envelope prefix. */
    fun hasHostEnvelopePrefix(text: String): Boolean {
        if (!ThreadMessageParseCache.hasHostEnvelopeSignal(text)) return false
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        if (trimmed.startsWith("<remote_reports>")) return true
        if ((parsePrWatchOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parsePrWatchWake(trimmed)) != null) return true
        if ((parseBoardWakeOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parseBoardWake(trimmed)) != null) return true
        if ((parseGateScriptOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parseGateScriptOutput(trimmed)) != null) return true
        if (ThreadPrWatchParser.parse(trimmed) != null || ThreadBoardWakeParser.isBoardWake(trimmed)) return true
        val afterRuntime = stripLeadingRuntimeNotes(trimmed)
        return AGENT_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            TOOLS_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            LOCAL_PARENT_REGEX.containsMatchIn(afterRuntime) ||
            WATCHDOG_REGEX.containsMatchIn(afterRuntime) ||
            WORK_QUEUE_REGEX.containsMatchIn(afterRuntime) ||
            CHILD_WAKE_HEADER_REGEX.containsMatchIn(afterRuntime) ||
            RUNTIME_NOTE_REGEX.containsMatchIn(trimmed) ||
            ThreadGateScriptMatcher.matches(afterRuntime)
    }

    fun classify(item: ThreadFeedItem): ThreadInternalDeliveryPresentation? {
        if (item.kind != ThreadMessageKind.SYSTEM) return null
        classify(rawText = item.body, isSystemRole = true)?.let { byText ->
            return byText.copy(
                senderLabel = byText.senderLabel?.takeIf(String::isNotBlank) ?: item.deliverySenderLabel,
                senderThreadId = byText.senderThreadId?.takeIf(String::isNotBlank) ?: item.deliverySenderThreadId,
            )
        }
        val isGenericSystemItem = item.isInternalDelivery || item.authorLabel.trim().equals("System", ignoreCase = true)
        if (!isGenericSystemItem) return null
        val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body).ifBlank { item.body.trim() }
        if (clean.isEmpty()) return null
        val kind = if (!item.deliverySenderLabel.isNullOrBlank() || !item.deliverySenderThreadId.isNullOrBlank()) {
            ThreadInternalDeliveryKind.CROSS_THREAD
        } else ThreadInternalDeliveryKind.SYSTEM_NOTICE
        return ThreadInternalDeliveryPresentation(kind, null, item.deliverySenderLabel, item.deliverySenderThreadId, null, firstNonEmptyLine(clean), clean)
    }

    fun classify(rawText: String, isSystemRole: Boolean): ThreadInternalDeliveryPresentation? {
        if (!ThreadMessageParseCache.hasDeliverySignal(rawText, isSystemRole)) return null
        return ThreadMessageParseCache.getOrClassifyDelivery(rawText, isSystemRole, ::classifyUncached)
    }

    private fun classifyUncached(rawText: String, isSystemRole: Boolean): ThreadInternalDeliveryPresentation? {
        val trimmed = rawText.trim()
        if (trimmed.isEmpty()) return null
        if (isSystemRole) {
            (parsePrWatchOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parsePrWatchWake(trimmed))?.let { wake ->
                val stripped = stripEnvelope(trimmed)
                return ThreadInternalDeliveryPresentation(
                    kind = ThreadInternalDeliveryKind.PR_WATCH,
                    summary = wake.items.firstOrNull()?.let { "PR #${it.number}" } ?: stripped.summary,
                    body = stripped.body,
                )
            }
            (parseBoardWakeOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parseBoardWake(trimmed))?.let { bw ->
                return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.BOARD_WAKE, null, bw.boardId, null, null, bw.summary, bw.body)
            }
        }
        val afterRuntime = stripLeadingRuntimeNotes(trimmed)
        val hasExplicitCrossThreadPrefix = AGENT_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            TOOLS_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            LOCAL_PARENT_REGEX.containsMatchIn(afterRuntime) ||
            CHILD_WAKE_HEADER_REGEX.containsMatchIn(afterRuntime) ||
            trimmed.contains("<goat_skill")
        val rustInput = RustInternalDeliveryInput(text = trimmed)
        (classifyDeliveryOverride?.invoke(rustInput) ?: DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(rustInput))?.let { rust ->
            if (rust.kind == RustInternalDeliveryKind.AUTOMATION && rust.gateScriptOutput != null) {
                if (hasExplicitCrossThreadPrefix) {
                    val strippedCross = stripEnvelope(trimmed)
                    val childRawId = CHILD_WAKE_HEADER_REGEX.find(afterRuntime)?.groupValues?.get(1)?.takeIf(String::isNotBlank)
                    return ThreadInternalDeliveryPresentation(
                        kind = ThreadInternalDeliveryKind.CROSS_THREAD,
                        senderLabel = strippedCross.senderLabel ?: childRawId?.let(ThreadRemoteReportsParser::shortThreadIdLabel),
                        senderThreadId = strippedCross.senderThreadId ?: childRawId,
                        senderMachine = strippedCross.senderMachine,
                        summary = strippedCross.summary,
                        body = strippedCross.body,
                    )
                }
                ThreadGateScriptMatcher.parse(afterRuntime)?.let { gate ->
                    val strippedGate = stripEnvelope(trimmed)
                    return ThreadInternalDeliveryPresentation(
                        kind = ThreadInternalDeliveryKind.SYSTEM_NOTICE,
                        senderLabel = gate.taskTitle ?: strippedGate.senderLabel,
                        summary = gate.summary,
                        body = gate.body,
                    )
                }
            }
            return mapRustClassification(rust)
        }
        if (trimmed.startsWith("<remote_reports>")) {
            val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed)
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.REMOTE_REPORTS, summary = firstNonEmptyLine(clean), body = clean)
        }
        val stripped = stripEnvelope(trimmed)
        if (DECISION_CLOSED_REGEX.containsMatchIn(afterRuntime) || afterRuntime.startsWith("Decision answered:")) {
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.DECISION, senderLabel = stripped.senderLabel, summary = stripped.summary, body = stripped.body)
        }
        WATCHDOG_REGEX.find(afterRuntime)?.let { m ->
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.WATCHDOG, m.groupValues[1].trim(), stripped.senderLabel, summary = stripped.summary, body = stripped.body)
        }
        if (WORK_QUEUE_REGEX.containsMatchIn(afterRuntime)) {
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.WATCHDOG, "WORK_QUEUE", stripped.senderLabel, summary = stripped.summary, body = stripped.body)
        }
        if (isSystemRole) {
            ThreadPrWatchParser.parse(trimmed)?.let { wake ->
                return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.PR_WATCH, summary = wake.items.firstOrNull()?.let { "PR #${it.number}" } ?: stripped.summary, body = stripped.body)
            }
            ThreadBoardWakeParser.parse(trimmed)?.let { bw ->
                return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.BOARD_WAKE, senderLabel = bw.boardId, summary = bw.summary, body = bw.body)
            }
        }
        if (AGENT_SENDER_REGEX.containsMatchIn(afterRuntime) || TOOLS_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            LOCAL_PARENT_REGEX.containsMatchIn(afterRuntime) || CHILD_WAKE_HEADER_REGEX.containsMatchIn(afterRuntime) ||
            trimmed.contains("<goat_skill")
        ) {
            val childRawId = CHILD_WAKE_HEADER_REGEX.find(afterRuntime)?.groupValues?.get(1)?.takeIf(String::isNotBlank)
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.CROSS_THREAD,
                senderLabel = stripped.senderLabel ?: childRawId?.let(ThreadRemoteReportsParser::shortThreadIdLabel),
                senderThreadId = stripped.senderThreadId ?: childRawId,
                senderMachine = stripped.senderMachine,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        ThreadGateScriptMatcher.parse(afterRuntime)?.let { gate ->
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.SYSTEM_NOTICE, senderLabel = gate.taskTitle ?: stripped.senderLabel, summary = gate.summary, body = gate.body)
        }
        if (RUNTIME_NOTE_REGEX.containsMatchIn(trimmed)) {
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.RUNTIME_NOTE, senderLabel = stripped.senderLabel, summary = stripped.summary, body = stripped.body)
        }
        if (!isSystemRole) return null
        return extractBotRouteSender(stripped.body)?.let { botSender ->
            ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.CROSS_THREAD, senderLabel = botSender, summary = stripped.summary, body = stripped.body)
        }
    }

    /** Delegates `isHiddenInBotChat` to Rust R-19C (hides internal turns in Bot Chat except person-facing decisions). */
    fun isHiddenInBotChat(rawText: String, isSystemRole: Boolean): Boolean {
        if (!ThreadMessageParseCache.hasDeliverySignal(rawText, isSystemRole)) return false
        val trimmed = rawText.trim()
        val systemWake = isSystemRole && (
            (parsePrWatchOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parsePrWatchWake(trimmed)) != null ||
                (parseBoardWakeOverride?.invoke(trimmed) ?: DirectWave19RoutingAndDeliveryUniFfi.parseBoardWake(trimmed)) != null
            )
        val rustInput = RustInternalDeliveryInput(text = rawText, createdBy = if (systemWake) "system" else null)
        val rustHidden = isHiddenInBotChatOverride?.invoke(rustInput) ?: DirectWave19RoutingAndDeliveryUniFfi.isHiddenInBotChat(rustInput)
        if (rustHidden == true) return true
        if (rustHidden == false && isSystemRole) {
            if (ThreadPrWatchParser.parse(trimmed) != null || ThreadBoardWakeParser.isBoardWake(trimmed)) return true
            return extractBotRouteSender(stripEnvelope(trimmed).body) != null
        }
        if (rustHidden != null) return false
        if (ThreadRemoteReportsParser.parse(rawText) != null) return true
        val classified = classify(rawText, isSystemRole) ?: return false
        return classified.kind != ThreadInternalDeliveryKind.DECISION
    }

    fun stripEnvelope(text: String): StrippedDeliveryEnvelope {
        val rustStripped = stripEnvelopeOverride?.invoke(text) ?: DirectWave19RoutingAndDeliveryUniFfi.stripInternalEnvelope(text)
        var remaining = rustStripped?.body?.trim() ?: text.trim()
        var runtimeNoteInner: String? = null
        var senderLabel: String? = rustStripped?.senderLabel
        var senderThreadId: String? = rustStripped?.senderThreadId
        var senderMachine: String? = rustStripped?.senderMachine
        for (guard in 0 until 6) {
            if (rustStripped == null) {
                AGENT_SENDER_REGEX.find(remaining)?.let { m ->
                    val env = m.groupValues[2].trim(); val thr = m.groupValues[1].trim()
                    if (senderThreadId == null && thr.isNotEmpty()) senderThreadId = thr
                    if (senderMachine == null && env.isNotEmpty()) senderMachine = env
                    if (senderLabel == null) senderLabel = env.ifEmpty { thr.takeIf(String::isNotEmpty)?.let(ThreadRemoteReportsParser::shortThreadIdLabel) }
                    remaining = remaining.substring(m.range.last + 1).trim(); continue
                }
                val simple = TOOLS_SENDER_REGEX.find(remaining) ?: LOCAL_PARENT_REGEX.find(remaining)
                    ?: WATCHDOG_REGEX.find(remaining) ?: WORK_QUEUE_REGEX.find(remaining)
                if (simple != null) { remaining = remaining.substring(simple.range.last + 1).trim(); continue }
                RUNTIME_NOTE_REGEX.find(remaining)?.let { m ->
                    runtimeNoteInner = m.groupValues[1].trim(); remaining = remaining.substring(m.range.last + 1).trim(); continue
                }
            }
            if (remaining.startsWith("[0-token gate woke]", ignoreCase = true) && (remaining.length == 19 || remaining[19].isWhitespace())) {
                remaining = remaining.substring(19).trim(); continue
            }
            if (remaining.startsWith("[Triggered by schedule task:", ignoreCase = true)) {
                val closeIdx = remaining.indexOf(']', 28)
                val nlIdx = remaining.indexOf('\n', 28)
                if (closeIdx > 28 && (nlIdx < 0 || closeIdx < nlIdx)) {
                    val after = remaining.substring(closeIdx + 1)
                    if (after.isEmpty() || after[0].isWhitespace()) {
                        if (senderLabel == null) remaining.substring(28, closeIdx).trim().takeIf(String::isNotEmpty)?.let { senderLabel = it }
                        remaining = after.trim(); continue
                    }
                }
            }
            break
        }
        val rawBody = remaining.ifEmpty { runtimeNoteInner ?: rustStripped?.body ?: text.trim() }
        val effectiveBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawBody).ifEmpty { rawBody }
        extractBotRouteSender(effectiveBody)?.let { senderLabel = it }
        return StrippedDeliveryEnvelope(firstNonEmptyLine(effectiveBody), effectiveBody, senderLabel, senderThreadId, senderMachine)
    }

    internal fun mapRustClassification(rust: RustInternalDeliveryClassification): ThreadInternalDeliveryPresentation =
        ThreadInternalDeliveryPresentation(
            kind = when (rust.kind) {
                RustInternalDeliveryKind.REMOTE_REPORTS -> ThreadInternalDeliveryKind.REMOTE_REPORTS
                RustInternalDeliveryKind.PR_WATCH -> ThreadInternalDeliveryKind.PR_WATCH
                RustInternalDeliveryKind.BOARD_WAKE -> ThreadInternalDeliveryKind.BOARD_WAKE
                RustInternalDeliveryKind.CROSS_THREAD -> ThreadInternalDeliveryKind.CROSS_THREAD
                RustInternalDeliveryKind.WATCHDOG -> ThreadInternalDeliveryKind.WATCHDOG
                RustInternalDeliveryKind.RUNTIME_NOTE -> ThreadInternalDeliveryKind.RUNTIME_NOTE
                RustInternalDeliveryKind.DECISION -> ThreadInternalDeliveryKind.DECISION
                RustInternalDeliveryKind.SYSTEM_NOTICE, RustInternalDeliveryKind.AUTOMATION -> ThreadInternalDeliveryKind.SYSTEM_NOTICE
            },
            watchdogCode = rust.watchdogCode,
            senderLabel = rust.senderLabel,
            senderThreadId = rust.senderThreadId,
            senderMachine = rust.senderMachine,
            summary = rust.summary,
            body = rust.body,
            senderBotId = rust.senderBotId,
            senderBotName = rust.senderBotName,
            senderIsBot = rust.senderIsBot,
        )

    private fun extractBotRouteSender(text: String): String? =
        BOT_ROUTE_HEADER_REGEX.find(firstNonEmptyLine(text))?.groupValues?.get(1)?.trim()?.takeIf(String::isNotEmpty)

    private fun stripLeadingRuntimeNotes(text: String): String {
        var rest = text
        for (guard in 0 until 6) rest = RUNTIME_NOTE_REGEX.find(rest)?.let { rest.substring(it.range.last + 1).trim() } ?: break
        return rest
    }

    private fun firstNonEmptyLine(text: String): String =
        text.replace("\r\n", "\n").lineSequence().map(String::trim).firstOrNull(String::isNotEmpty).orEmpty()
}

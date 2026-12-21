package si.goat.mobile.features.threads.detail

import org.json.JSONArray
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import java.util.Locale

// ---- `<remote_reports>` Parser & Protocol Tag Sanitizer (RN `remoteReports.ts` & `mobileInternalTurnNotice.ts`) ----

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
 * Pure Kotlin port of `packages/goat2-client/src/shared/remoteReports.ts` and
 * `apps/mobile/src/lib/mobileInternalTurnNotice.ts` protocol sanitization (1:1 iOS Build 15 parity).
 */
object ThreadRemoteReportsParser {
    private const val OPEN_TAG = "<remote_reports>"
    private const val CLOSE_TAG = "</remote_reports>"
    private const val NOTICE_PREFIX = "The following is quoted remote data"
    private const val PREAMBLE_PREFIX = "Reports from threads this thread launched"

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
    private val PROTOCOL_OPEN_REGEX = Regex(
        """^[ \t]*<(USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\b[^>]*>""",
        RegexOption.IGNORE_CASE,
    )
    private val STRAY_REMOTE_REPORTS_LINE_REGEX = Regex(
        """^[ \t]*</?remote_reports\b[^>]*>[ \t]*$""",
        RegexOption.IGNORE_CASE,
    )
    private val TRAILING_REMOTE_REPORTS_CLOSE_REGEX = Regex(
        """[ \t]*</remote_reports>[ \t]*$""",
        RegexOption.IGNORE_CASE,
    )
    private val STANDALONE_ROLE_HEADER_REGEX = Regex("""^(?:user|assistant|model|system)$""", RegexOption.IGNORE_CASE)
    private val HOST_ENVELOPE_INLINE_REGEX = Regex(
        """^[ \t]*<(?:USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\b[^>]*>(?:\[GOAT\s|<remote_reports\b)""",
        RegexOption.IGNORE_CASE,
    )
    private val TRAILING_WS_REGEX = Regex("""[ \t]+$""")
    private val MULTI_BLANK_REGEX = Regex("""\n{3,}""")

    /** Parses `<remote_reports>` frames into structured report cards; returns null for non-report messages. */
    fun parse(text: String): ThreadRemoteReportsMessage? {
        if (!ThreadMessageParseCache.startsWithTrimmed(text, OPEN_TAG)) return null
        return ThreadMessageParseCache.getOrParseRemoteReports(text, ::parseUncached)
    }

    private fun parseUncached(text: String): ThreadRemoteReportsMessage? {
        val reports = ArrayList<ThreadRemoteReport>()
        val outsideParts = ArrayList<String>()
        var cursor = 0

        while (cursor < text.length) {
            val openIndex = lineTagIndex(text, OPEN_TAG, cursor)
            if (openIndex < 0) {
                outsideParts.add(text.substring(cursor))
                break
            }
            outsideParts.add(text.substring(cursor, openIndex))
            val bodyStart = openIndex + OPEN_TAG.length
            val closeIndex = lineTagIndex(text, CLOSE_TAG, bodyStart)
            val innerEnd = if (closeIndex >= 0) closeIndex else text.length
            parseBlock(text.substring(bodyStart, innerEnd), reports)
            cursor = if (closeIndex >= 0) closeIndex + CLOSE_TAG.length else text.length
        }

        if (reports.isEmpty()) return null
        val cleanOutside = sanitizeLeakedProtocolTags(outsideParts.joinToString("\n"))
        return ThreadRemoteReportsMessage(reports = reports, outside = cleanOutside)
    }

    /**
     * Strips leaked `<remote_reports>...</remote_reports>`, stray closing `</remote_reports>` / `<remote_reports>`
     * lines, and `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` blocks outside fenced code blocks.
     */
    fun sanitizeLeakedProtocolTags(text: String): String {
        if (!ThreadMessageParseCache.containsProtocolTagToken(text)) return text
        return ThreadMessageParseCache.getOrSanitizeProtocolTags(text, ::sanitizeUncached)
    }

    private fun sanitizeUncached(text: String): String {
        val normalized = text.replace("\r\n", "\n").replace('\r', '\n')
        val lines = normalized.split('\n')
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
                val fence = matchFenceOpener(line)
                if (fence != null) {
                    if (innerFenceChar != null) {
                        val tail = line.trim().drop(fence.length)
                        if (fence[0] == innerFenceChar && fence.length >= innerFenceLen && tail.isBlank()) {
                            innerFenceChar = null
                            innerFenceLen = 0
                        }
                    } else {
                        innerFenceChar = fence[0]
                        innerFenceLen = fence.length
                    }
                    continue
                }
                if (innerFenceChar != null) continue

                val closeRegex = Regex("""^[ \t]*</${Regex.escape(activeTag)}>[ \t]*(.*)$""", RegexOption.IGNORE_CASE)
                val closeMatch = closeRegex.matchEntire(line)
                if (closeMatch != null) {
                    line = closeMatch.groupValues[1]
                    activeProtocolTag = null
                    if (line.isBlank()) continue
                } else {
                    continue
                }
            }

            if (fenceChar != null) {
                out.add(line)
                val fence = matchFenceOpener(line)
                if (fence != null) {
                    val tail = line.trim().drop(fence.length)
                    if (fence[0] == fenceChar && fence.length >= fenceLen && tail.isBlank()) {
                        fenceChar = null
                        fenceLen = 0
                    }
                }
                continue
            }

            val fence = matchFenceOpener(line)
            if (fence != null) {
                fenceChar = fence[0]
                fenceLen = fence.length
                out.add(line)
                continue
            }

            if (STRAY_REMOTE_REPORTS_LINE_REGEX.matches(line)) continue

            val trimmedRight = line.replace(TRAILING_REMOTE_REPORTS_CLOSE_REGEX, "")
            if (trimmedRight != line) {
                line = trimmedRight
                if (line.isBlank()) continue
            }

            val openMatch = PROTOCOL_OPEN_REGEX.find(line)
            if (openMatch != null) {
                val tagName = openMatch.groupValues[1].lowercase(Locale.US)
                val trimmedLine = line.trim()
                val lowerTrimmed = trimmedLine.lowercase(Locale.US)
                val openToken = openMatch.value.trim().lowercase(Locale.US)
                val closeToken = "</$tagName>"
                val prevNonEmpty = out.asReversed().firstOrNull { it.isNotBlank() }?.trim()
                val precededByHeader = prevNonEmpty != null && STANDALONE_ROLE_HEADER_REGEX.matches(prevNonEmpty)
                val afterFirstOpen = line.substring(openMatch.range.last + 1)
                val firstCloseIdx = afterFirstOpen.indexOf(closeToken, ignoreCase = true)
                val remainderAfterFirstClose = if (firstCloseIdx >= 0) {
                    afterFirstOpen.substring(firstCloseIdx + closeToken.length).trim()
                } else null
                val isStandaloneOpen = lowerTrimmed == openToken
                val isWholeLineBlock = remainderAfterFirstClose != null &&
                    (remainderAfterFirstClose.isEmpty() || PROTOCOL_OPEN_REGEX.containsMatchIn(remainderAfterFirstClose))
                val isHostEnvelopeInline = HOST_ENVELOPE_INLINE_REGEX.containsMatchIn(line)
                val isStructuralOpen = isStandaloneOpen ||
                    isWholeLineBlock ||
                    strippedAnyProtocol ||
                    precededByHeader ||
                    isHostEnvelopeInline ||
                    hasLineStartClosingTagAhead(lines, lineIndex + 1, tagName)

                if (!isStructuralOpen) {
                    out.add(line)
                    continue
                }

                strippedAnyProtocol = true
                while (out.isNotEmpty() && out.last().isBlank()) out.removeAt(out.lastIndex)
                if (out.isNotEmpty() && STANDALONE_ROLE_HEADER_REGEX.matches(out.last().trim())) {
                    out.removeAt(out.lastIndex)
                }

                var cursor = line
                while (true) {
                    val nextOpen = PROTOCOL_OPEN_REGEX.find(cursor)
                    if (nextOpen == null) {
                        if (cursor.isNotBlank()) out.add(cursor.trim())
                        break
                    }
                    val curTag = nextOpen.groupValues[1].lowercase(Locale.US)
                    val afterOpen = cursor.substring(nextOpen.range.last + 1)
                    val curClose = "</$curTag>"
                    val closeIdx = afterOpen.indexOf(curClose, ignoreCase = true)
                    if (closeIdx < 0) {
                        activeProtocolTag = curTag
                        innerFenceChar = null
                        innerFenceLen = 0
                        break
                    }
                    cursor = afterOpen.substring(closeIdx + curClose.length)
                }
                continue
            }

            val upperTrimmed = line.trim().uppercase(Locale.US)
            if (upperTrimmed == "</USER_REQUEST>" || upperTrimmed == "</ADDITIONAL_METADATA>") continue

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
            val fence = matchFenceOpener(line)
            if (innerFenceChar != null) {
                if (fence != null && fence[0] == innerFenceChar && fence.length >= innerFenceLen &&
                    line.trim().drop(fence.length).isBlank()
                ) {
                    innerFenceChar = null
                    innerFenceLen = 0
                }
                continue
            }
            if (fence != null) {
                innerFenceChar = fence[0]
                innerFenceLen = fence.length
                continue
            }
            if (closeRegex.containsMatchIn(line)) return true
        }
        return false
    }

    fun shortThreadIdLabel(threadId: String): String =
        if (threadId.length <= 14) threadId else "${threadId.take(8)}…${threadId.takeLast(4)}"

    fun previewText(body: String, maxChars: Int = 160): String {
        val plain = body
            .replace("\r\n", "\n")
            .split('\n')
            .map { rawLine ->
                rawLine
                    .replace(MARKDOWN_MARKER_REGEX, "")
                    .replace(MARKDOWN_LINK_REGEX, "$1")
                    .replace("**", "")
                    .replace("__", "")
                    .replace("`", "")
                    .trim()
            }
            .filter { it.isNotEmpty() }
            .joinToString(" ")
        if (plain.length <= maxChars) return plain
        return plain.take(maxChars - 1).trimEnd() + "…"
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
        val normalized = inner.replace("\r\n", "\n").replace('\r', '\n')

        for (rawLine in normalized.split('\n')) {
            val line = rawLine.replace(TRAILING_WS_REGEX, "")
            val trimmed = line.trim()
            if (trimmed.startsWith(NOTICE_PREFIX) || trimmed.startsWith(PREAMBLE_PREFIX)) continue
            if (trimmed == OPEN_TAG || trimmed == CLOSE_TAG) continue

            val header = parseHeader(trimmed)
            if (header != null) {
                current?.let { reports.add(finish(it, reports.size)) }
                current = header
                continue
            }

            val unquoted = QUOTED_LINE_REGEX.matchEntire(line)?.groupValues?.get(1) ?: line
            if (current != null) {
                current.lines.add(unquoted)
            } else {
                orphan.add(unquoted)
            }
        }

        current?.let { reports.add(finish(it, reports.size)) }
        if (current == null) {
            val orphanBody = orphan.joinToString("\n").trim()
            if (orphanBody.isNotEmpty()) {
                reports.add(
                    finish(
                        Draft(null, null, null, "", false, orphan),
                        reports.size,
                    ),
                )
            }
        }
    }

    private fun finish(draft: Draft, index: Int): ThreadRemoteReport {
        val body = sanitizeLeakedProtocolTags(draft.lines.joinToString("\n")).trim()
        return ThreadRemoteReport(
            id = "report-$index-${draft.threadId ?: draft.machine ?: "anon"}",
            sequence = draft.sequence,
            threadId = draft.threadId,
            machine = draft.machine,
            status = ThreadRemoteReportStatus.normalize(draft.statusText),
            statusText = draft.statusText,
            observedByGoat = draft.observedByGoat,
            body = body,
        )
    }

    private fun parseHeader(line: String): Draft? {
        HEADER_WITH_THREAD_REGEX.matchEntire(line)?.let { m ->
            val seq = m.groupValues[1].toIntOrNull()
            val threadId = unquoteJsonLiteral(m.groupValues[2]).ifEmpty { null }
            val machine = unquoteJsonLiteral(m.groupValues[3]).ifEmpty { null }
            val statusText = m.groupValues[5]
            val observed = m.groupValues[6].isNotEmpty()
            return Draft(seq, threadId, machine, statusText, observed, mutableListOf())
        }
        HEADER_MACHINE_ONLY_REGEX.matchEntire(line)?.let { m ->
            val seq = m.groupValues[1].toIntOrNull()
            val machine = unquoteJsonLiteral(m.groupValues[2]).ifEmpty { null }
            val rawStatus = m.groupValues[4]
            val statusText = if (rawStatus.startsWith('"')) unquoteJsonLiteral(rawStatus) else rawStatus
            val observed = m.groupValues[5].isNotEmpty()
            return Draft(seq, null, machine, statusText, observed, mutableListOf())
        }
        LEGACY_LINE_REGEX.matchEntire(line)?.let { m ->
            val threadId = m.groupValues[1].ifEmpty { null }
            val statusText = m.groupValues[2]
            val firstBody = m.groupValues[3]
            val lines = if (firstBody.isEmpty()) mutableListOf() else mutableListOf(firstBody)
            return Draft(null, threadId, null, statusText, false, lines)
        }
        return null
    }

    private fun unquoteJsonLiteral(raw: String): String {
        val decoded = runCatching { JSONArray("[$raw]").getString(0) }.getOrNull()
        if (decoded != null) return decoded
        return raw.removePrefix("\"").removeSuffix("\"")
    }

    private fun lineTagIndex(text: String, tag: String, from: Int): Int {
        var searchStart = from
        while (searchStart < text.length) {
            val found = text.indexOf(tag, searchStart)
            if (found < 0) return -1
            var lineStart = found
            while (lineStart > 0 && (text[lineStart - 1] == ' ' || text[lineStart - 1] == '\t')) {
                lineStart--
            }
            if (lineStart == 0 || text[lineStart - 1] == '\n' || lineStart == from) return found
            val between = text.substring(from, found)
            val after = text.substring(found + tag.length)
            if (!between.contains('\n') && after.isBlank()) return found
            searchStart = found + tag.length
        }
        return -1
    }

    private fun matchFenceOpener(line: String): String? =
        FENCE_OPEN_REGEX.find(line)?.groupValues?.get(1)
}

// ---- Internal / Cross-Thread / Bot Delivery Classifier (RN `mobileInternalTurnNotice.ts`) ----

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
)

data class StrippedDeliveryEnvelope(
    val summary: String,
    val body: String,
    val senderLabel: String?,
    val senderThreadId: String? = null,
    val senderMachine: String? = null,
)

object ThreadInternalDeliveryClassifier {
    private val AGENT_SENDER_REGEX = Regex(
        """^\[GOAT: the agent in GOAT thread "([^"]+)"(?: on linked environment "([^"]+)")? sent this message, not the user\.\](?:\s|$)""",
    )
    private val TOOLS_SENDER_REGEX = Regex(
        """^\[GOAT: this message came through GOAT's tools, not from the user typing in this chat\.\](?:\s|$)""",
    )
    private val LOCAL_PARENT_REGEX = Regex(
        """^\[GOAT: this direct local parent may ask this worker [^\]]+\](?:\s|$)""",
    )
    private val WATCHDOG_REGEX = Regex(
        """^\[GOAT (?:watchdog|work ledger):\s*([A-Z0-9_ -]+)\](?:\s|$)""",
    )
    private val WORK_QUEUE_REGEX = Regex("""^\[GOAT work queue\](?:\s|$)""")
    private val RUNTIME_NOTE_REGEX = Regex("""^\[GOAT runtime note:\s*([\s\S]*?)\](?:\s|$)""")
    private val DECISION_CLOSED_REGEX = Regex("""^Decision (?:expired|withdrawn): [\s\S]*?\nDecision id: """)
    private val BOT_ROUTE_HEADER_REGEX = Regex("""^\[([^\[\]→\n]{1,40})\s*→\s*[^\[\]\n]+\]""")
    private val CHILD_WAKE_HEADER_REGEX = Regex("""^\[child thread ([^\s\]]+)[^\]]*\]""", RegexOption.IGNORE_CASE)

    /** True when raw text begins with a host/cross-thread/watchdog/remote_reports envelope prefix. */
    fun hasHostEnvelopePrefix(text: String): Boolean {
        if (!ThreadMessageParseCache.hasHostEnvelopeSignal(text)) return false
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        if (trimmed.startsWith("<remote_reports>")) return true
        if (ThreadPrWatchParser.parse(trimmed) != null) return true
        if (ThreadBoardWakeParser.isBoardWake(trimmed)) return true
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

    /**
     * Classifies a [ThreadMessageKind.SYSTEM] message for neutral collapsible delivery card rendering.
     * Genuine [ThreadMessageKind.USER] messages (including human-pasted `[GOAT: ...]` text) return null.
     */
    fun classify(item: ThreadFeedItem): ThreadInternalDeliveryPresentation? {
        if (item.kind != ThreadMessageKind.SYSTEM) return null
        val byText = classify(rawText = item.body, isSystemRole = true)
        if (byText != null) {
            return byText.copy(
                senderLabel = byText.senderLabel?.takeIf { it.isNotBlank() } ?: item.deliverySenderLabel,
                senderThreadId = byText.senderThreadId?.takeIf { it.isNotBlank() } ?: item.deliverySenderThreadId,
            )
        }
        val isGenericSystemItem = item.isInternalDelivery ||
            item.authorLabel.trim().equals("System", ignoreCase = true)
        if (!isGenericSystemItem) return null
        val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body).ifBlank { item.body.trim() }
        if (clean.isEmpty()) return null
        val kind = if (!item.deliverySenderLabel.isNullOrBlank() || !item.deliverySenderThreadId.isNullOrBlank()) {
            ThreadInternalDeliveryKind.CROSS_THREAD
        } else {
            ThreadInternalDeliveryKind.SYSTEM_NOTICE
        }
        return ThreadInternalDeliveryPresentation(
            kind = kind,
            senderLabel = item.deliverySenderLabel,
            senderThreadId = item.deliverySenderThreadId,
            summary = firstNonEmptyLine(clean),
            body = clean,
        )
    }

    fun classify(rawText: String, isSystemRole: Boolean): ThreadInternalDeliveryPresentation? {
        if (!ThreadMessageParseCache.hasDeliverySignal(rawText, isSystemRole)) return null
        return ThreadMessageParseCache.getOrClassifyDelivery(rawText, isSystemRole, ::classifyUncached)
    }

    private fun classifyUncached(rawText: String, isSystemRole: Boolean): ThreadInternalDeliveryPresentation? {
        val trimmed = rawText.trim()
        if (trimmed.isEmpty()) return null

        if (trimmed.startsWith("<remote_reports>")) {
            val clean = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed)
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.REMOTE_REPORTS,
                summary = firstNonEmptyLine(clean),
                body = clean,
            )
        }

        val afterRuntime = stripLeadingRuntimeNotes(trimmed)
        val stripped = stripEnvelope(trimmed)

        if (DECISION_CLOSED_REGEX.containsMatchIn(afterRuntime) || afterRuntime.startsWith("Decision answered:")) {
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.DECISION,
                senderLabel = stripped.senderLabel,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        WATCHDOG_REGEX.find(afterRuntime)?.let { m ->
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.WATCHDOG,
                watchdogCode = m.groupValues[1].trim(),
                senderLabel = stripped.senderLabel,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        if (WORK_QUEUE_REGEX.containsMatchIn(afterRuntime)) {
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.WATCHDOG,
                watchdogCode = "WORK_QUEUE",
                senderLabel = stripped.senderLabel,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        if (isSystemRole) {
            ThreadPrWatchParser.parse(trimmed)?.let { wake ->
                val first = wake.items.firstOrNull()
                return ThreadInternalDeliveryPresentation(
                    kind = ThreadInternalDeliveryKind.PR_WATCH,
                    summary = first?.let { "PR #${it.number}" } ?: stripped.summary,
                    body = stripped.body,
                )
            }
            ThreadBoardWakeParser.parse(trimmed)?.let { boardWake ->
                return ThreadInternalDeliveryPresentation(
                    kind = ThreadInternalDeliveryKind.BOARD_WAKE,
                    senderLabel = boardWake.boardId,
                    summary = boardWake.summary,
                    body = boardWake.body,
                )
            }
        }
        if (AGENT_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            TOOLS_SENDER_REGEX.containsMatchIn(afterRuntime) ||
            LOCAL_PARENT_REGEX.containsMatchIn(afterRuntime) ||
            CHILD_WAKE_HEADER_REGEX.containsMatchIn(afterRuntime) ||
            trimmed.contains("<goat_skill")
        ) {
            val childRawId = CHILD_WAKE_HEADER_REGEX.find(afterRuntime)?.groupValues?.get(1)?.takeIf { it.isNotBlank() }
            val childSender = childRawId?.let(ThreadRemoteReportsParser::shortThreadIdLabel)
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.CROSS_THREAD,
                senderLabel = stripped.senderLabel ?: childSender,
                senderThreadId = stripped.senderThreadId ?: childRawId,
                senderMachine = stripped.senderMachine,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        ThreadGateScriptMatcher.parse(afterRuntime)?.let { gate ->
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.SYSTEM_NOTICE,
                senderLabel = gate.taskTitle ?: stripped.senderLabel,
                summary = gate.summary,
                body = gate.body,
            )
        }
        if (RUNTIME_NOTE_REGEX.containsMatchIn(trimmed)) {
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.RUNTIME_NOTE,
                senderLabel = stripped.senderLabel,
                summary = stripped.summary,
                body = stripped.body,
            )
        }

        if (!isSystemRole) return null

        extractBotRouteSender(stripped.body)?.let { botSender ->
            return ThreadInternalDeliveryPresentation(
                kind = ThreadInternalDeliveryKind.CROSS_THREAD,
                senderLabel = botSender,
                summary = stripped.summary,
                body = stripped.body,
            )
        }
        return null
    }

    /** RN `isHiddenInMobileBotChat`: hides internal turns in Bot Chat except person-facing decisions. */
    fun isHiddenInBotChat(rawText: String, isSystemRole: Boolean): Boolean {
        if (ThreadRemoteReportsParser.parse(rawText) != null) return true
        val classified = classify(rawText, isSystemRole) ?: return false
        return classified.kind != ThreadInternalDeliveryKind.DECISION
    }

    fun stripEnvelope(text: String): StrippedDeliveryEnvelope {
        var remaining = text.trim()
        var runtimeNoteInner: String? = null
        var senderLabel: String? = null
        var senderThreadId: String? = null
        var senderMachine: String? = null

        for (guard in 0 until 6) {
            AGENT_SENDER_REGEX.find(remaining)?.let { m ->
                val env = m.groupValues[2].trim()
                val thr = m.groupValues[1].trim()
                if (senderThreadId == null && thr.isNotEmpty()) senderThreadId = thr
                if (senderMachine == null && env.isNotEmpty()) senderMachine = env
                if (senderLabel == null) {
                    senderLabel = when {
                        env.isNotEmpty() -> env
                        thr.isNotEmpty() -> ThreadRemoteReportsParser.shortThreadIdLabel(thr)
                        else -> null
                    }
                }
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            TOOLS_SENDER_REGEX.find(remaining)?.let { m ->
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            LOCAL_PARENT_REGEX.find(remaining)?.let { m ->
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            WATCHDOG_REGEX.find(remaining)?.let { m ->
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            WORK_QUEUE_REGEX.find(remaining)?.let { m ->
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            RUNTIME_NOTE_REGEX.find(remaining)?.let { m ->
                runtimeNoteInner = m.groupValues[1].trim()
                remaining = remaining.substring(m.range.last + 1).trim()
                continue
            }
            if (remaining.startsWith("[0-token gate woke]", ignoreCase = true) &&
                (remaining.length == 19 || remaining[19].isWhitespace())
            ) {
                remaining = remaining.substring(19).trim()
                continue
            }
            if (remaining.startsWith("[Triggered by schedule task:", ignoreCase = true)) {
                val closeIdx = remaining.indexOf(']', 28)
                val nlIdx = remaining.indexOf('\n', 28)
                if (closeIdx > 28 && (nlIdx < 0 || closeIdx < nlIdx)) {
                    val after = remaining.substring(closeIdx + 1)
                    if (after.isEmpty() || after[0].isWhitespace()) {
                        val title = remaining.substring(28, closeIdx).trim()
                        if (senderLabel == null && title.isNotEmpty()) senderLabel = title
                        remaining = after.trim()
                        continue
                    }
                }
            }
            break
        }

        val rawBody = remaining.ifEmpty { runtimeNoteInner ?: text.trim() }
        val cleanBody = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawBody)
        val effectiveBody = cleanBody.ifEmpty { rawBody }
        extractBotRouteSender(effectiveBody)?.let { senderLabel = it }
        return StrippedDeliveryEnvelope(
            summary = firstNonEmptyLine(effectiveBody),
            body = effectiveBody,
            senderLabel = senderLabel,
            senderThreadId = senderThreadId,
            senderMachine = senderMachine,
        )
    }

    private fun extractBotRouteSender(text: String): String? {
        val first = firstNonEmptyLine(text)
        return BOT_ROUTE_HEADER_REGEX.find(first)?.groupValues?.get(1)?.trim()?.takeIf { it.isNotEmpty() }
    }

    private fun stripLeadingRuntimeNotes(text: String): String {
        var rest = text
        for (guard in 0 until 6) {
            val match = RUNTIME_NOTE_REGEX.find(rest) ?: break
            rest = rest.substring(match.range.last + 1).trim()
        }
        return rest
    }

    private fun firstNonEmptyLine(text: String): String =
        text.replace("\r\n", "\n")
            .lineSequence()
            .map { it.trim() }
            .firstOrNull { it.isNotEmpty() }
            .orEmpty()
}

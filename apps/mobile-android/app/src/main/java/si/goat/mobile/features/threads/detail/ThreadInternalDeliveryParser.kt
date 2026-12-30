package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustBotChatCleanViewDecision
import si.goat.mobile.core.ffi.RustBotChatCleanViewInput
import si.goat.mobile.core.ffi.RustInternalDeliveryClassification
import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.core.ffi.RustInternalDeliveryKind
import si.goat.mobile.core.ffi.RustRemoteReportStatus
import si.goat.mobile.core.ffi.RustRemoteReportsMessage
import si.goat.mobile.core.ffi.RustStrippedInternalEnvelope
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

// ---- `<remote_reports>` reports and leaked protocol tags ----

enum class ThreadRemoteReportStatus(val wireName: String) {
    COMPLETED("completed"),
    PROGRESS("progress"),
    NEEDS_INPUT("needs_input"),
    FAILED("failed"),
    UNKNOWN("unknown"),
    ;

    companion object {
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
 * Reports and visible text come from the Rust core (`crates/goat2-client-core/src/internal_delivery`). In a build without the
 * library nothing is a report and every text stays as it is.
 */
object ThreadRemoteReportsParser {
    private const val OPEN_TAG = "<remote_reports>"

    @Volatile internal var parseRemoteReportsOverride: ((String) -> RustRemoteReportsMessage?)? = null
    @Volatile internal var sanitizeAssistantReplyOverride: ((String, Boolean) -> String?)? = null

    private val MARKDOWN_MARKER_REGEX = Regex("""^\s{0,3}(?:#{1,6}\s+|[-*+]\s+|\d+[.)]\s+|>\s?)""")
    private val MARKDOWN_LINK_REGEX = Regex("""\[([^\]]+)\]\([^)]+\)""")

    /** Parses `<remote_reports>` frames into structured report cards; returns null for non-report messages. */
    fun parse(text: String): ThreadRemoteReportsMessage? {
        if (!ThreadMessageParseCache.startsWithTrimmed(text, OPEN_TAG)) return null
        return ThreadMessageParseCache.getOrParseRemoteReports(text, ::parseUncached)
    }

    private fun parseUncached(text: String): ThreadRemoteReportsMessage? {
        val parsed = parseRemoteReportsOverride?.invoke(text) ?: DirectWave19RoutingAndDeliveryUniFfi.parseRemoteReports(text) ?: return null
        return ThreadRemoteReportsMessage(
            reports = parsed.reports.map { r ->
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
            outside = sanitizeLeakedProtocolTags(parsed.outside),
        )
    }

    /** The text of a reply a person sees: without a silent marker and leaked echo before the answer, and without leaked tags. */
    fun visibleAssistantReply(text: String, streaming: Boolean): String =
        sanitizeAssistantReplyOverride?.invoke(text, streaming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.sanitizeAssistantReply(text, streaming)
            ?: text

    /** Strips leaked `<remote_reports>`, `<USER_REQUEST>`, and `<ADDITIONAL_METADATA>` blocks outside code fences. */
    fun sanitizeLeakedProtocolTags(text: String): String {
        if (!ThreadMessageParseCache.containsProtocolTagToken(text)) return text
        return ThreadMessageParseCache.getOrSanitizeProtocolTags(text) { visibleAssistantReply(it, streaming = false) }
    }

    fun shortThreadIdLabel(threadId: String): String =
        if (threadId.length <= 14) threadId else "${threadId.take(8)}…${threadId.takeLast(4)}"

    fun previewText(body: String, maxChars: Int = 160): String {
        val plain = InlineMarkScanner.strip(body).replace("\r\n", "\n").lineSequence()
            .map { it.replace(MARKDOWN_MARKER_REGEX, "").replace(MARKDOWN_LINK_REGEX, "$1").replace("**", "").replace("__", "").replace("`", "").trim() }
            .filter { it.isNotEmpty() }.joinToString(" ")
        return if (plain.length <= maxChars) plain else plain.take(maxChars - 1).trimEnd() + "…"
    }
}

// ---- Deliveries from other threads, bots and the host, and what a bot chat shows ----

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

/** What the Rust core says about a delivery, in the shape the rows draw. Without the library only the item says what it is, and nothing is hidden. */
object ThreadInternalDeliveryClassifier {
    @Volatile internal var classifyDeliveryOverride: ((RustInternalDeliveryInput) -> RustInternalDeliveryClassification?)? = null
    @Volatile internal var stripEnvelopeOverride: ((String) -> RustStrippedInternalEnvelope?)? = null
    @Volatile internal var evaluateBotChatCleanViewOverride: ((RustBotChatCleanViewInput) -> RustBotChatCleanViewDecision?)? = null
    @Volatile internal var isSuppressedAssistantOverride: ((String, Boolean) -> Boolean?)? = null

    internal fun resetTestOverrides() {
        classifyDeliveryOverride = null
        stripEnvelopeOverride = null
        evaluateBotChatCleanViewOverride = null
        isSuppressedAssistantOverride = null
    }

    fun isSuppressedAssistantMessage(text: String, streaming: Boolean = false): Boolean =
        isSuppressedAssistantOverride?.invoke(text, streaming)
            ?: DirectWave19RoutingAndDeliveryUniFfi.isSuppressedAssistantMessage(text, streaming)
            ?: false

    fun evaluateBotChatCleanView(input: RustBotChatCleanViewInput): RustBotChatCleanViewDecision =
        evaluateBotChatCleanViewOverride?.invoke(input)
            ?: DirectWave19RoutingAndDeliveryUniFfi.evaluateBotChatCleanView(input)
            ?: RustBotChatCleanViewDecision(false, null, null, null)

    internal fun classifyWithRust(input: RustInternalDeliveryInput): RustInternalDeliveryClassification? =
        classifyDeliveryOverride?.invoke(input) ?: DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(input)

    /** True when the host wrote the start of [text]. A loaded skill is no envelope. */
    fun hasHostEnvelopePrefix(text: String): Boolean {
        if (!ThreadMessageParseCache.hasHostEnvelopeSignal(text)) return false
        val trimmed = text.trim()
        val kind = classifyWithRust(RustInternalDeliveryInput(text = trimmed))?.kind
        if (kind != null) return kind != RustInternalDeliveryKind.CROSS_THREAD || !trimmed.startsWith("<goat_skill")
        return DirectWave19RoutingAndDeliveryUniFfi.parsePrWatchWake(trimmed) != null ||
            DirectWave19RoutingAndDeliveryUniFfi.parseBoardWake(trimmed) != null ||
            ThreadGateScriptMatcher.matches(trimmed)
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
        val text = rawText.trim()
        val rust = classifyWithRust(RustInternalDeliveryInput(text = text, createdBy = if (isSystemRole) "system" else null))
        if (rust != null && rust.kind != RustInternalDeliveryKind.SYSTEM_NOTICE && rust.kind != RustInternalDeliveryKind.AUTOMATION) {
            return mapRustClassification(rust)
        }
        // Rust has no reading of the lines a woken routine starts with.
        ThreadGateScriptMatcher.parse(text)?.let { gate ->
            return ThreadInternalDeliveryPresentation(ThreadInternalDeliveryKind.SYSTEM_NOTICE, senderLabel = gate.taskTitle, summary = gate.summary, body = gate.body)
        }
        // Any other system text is only a delivery when it names a bot. The item itself says what the rest is.
        return rust?.takeIf { it.senderLabel != null }?.let { mapRustClassification(it).copy(kind = ThreadInternalDeliveryKind.CROSS_THREAD) }
    }

    fun stripEnvelope(text: String): StrippedDeliveryEnvelope {
        val rust = stripEnvelopeOverride?.invoke(text) ?: DirectWave19RoutingAndDeliveryUniFfi.stripInternalEnvelope(text)
            ?: return StrippedDeliveryEnvelope(firstNonEmptyLine(text), text.trim(), senderLabel = null)
        val message = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rust.body).ifEmpty { rust.body }
        val gate = ThreadGateScriptMatcher.parse(message)
        val body = gate?.body ?: message
        return StrippedDeliveryEnvelope(firstNonEmptyLine(body), body, rust.senderLabel ?: gate?.taskTitle, rust.senderThreadId, rust.senderMachine)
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

    private fun firstNonEmptyLine(text: String): String =
        text.replace("\r\n", "\n").lineSequence().map(String::trim).firstOrNull(String::isNotEmpty).orEmpty()
}

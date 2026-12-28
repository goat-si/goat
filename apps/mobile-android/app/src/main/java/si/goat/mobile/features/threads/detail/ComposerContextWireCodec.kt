package si.goat.mobile.features.threads.detail

import java.util.UUID
import si.goat.mobile.features.threads.composer.ComposerInlineTokens
import java.net.URLDecoder
import java.net.URLEncoder
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import org.json.JSONArray
import org.json.JSONObject

/** Origin machine for a remote `@thread` context record (`crates/goat2-contracts/src/context.rs:88-96`). */
data class ComposerMachineRef(
    val nodeId: String,
    val name: String,
)

/**
 * Canonical Rust `ComposerContextRecord` wire union (`crates/goat2-contracts/src/context.rs:19-111`):
 * `tab`, `app`, `window`, `thread`, `bot` (max 32 per input).
 */
sealed interface ComposerContextWireRecord {
    val mentionId: String

    data class Tab(
        override val mentionId: String,
        val tabId: String,
        val title: String? = null,
        val url: String? = null,
        val environmentId: String? = null,
        val browserInstanceId: String? = null,
    ) : ComposerContextWireRecord

    data class App(
        override val mentionId: String,
        val appBundleId: String,
        val name: String? = null,
    ) : ComposerContextWireRecord

    data class Window(
        override val mentionId: String,
        val appBundleId: String,
        val windowId: String,
        val appName: String? = null,
        val windowTitle: String? = null,
    ) : ComposerContextWireRecord

    data class Thread(
        override val mentionId: String,
        val threadId: String,
        val title: String? = null,
        val machine: ComposerMachineRef? = null,
        /** The bot whose own chat this thread is, when it was picked as a bot. */
        val botId: String? = null,
        val botName: String? = null,
    ) : ComposerContextWireRecord

    data class Bot(
        override val mentionId: String,
        val botId: String,
        val name: String? = null,
    ) : ComposerContextWireRecord
}

/**
 * Coroutine-scoped carrier propagating tracked [ComposerContextWireRecord] items across
 * `GoatCoreClient.sendMessageWithOptions` and `ThreadExtendedActionsClient.createSideChat`
 * without reflection or breaking unowned client interfaces.
 */
class ComposerContextWireContext(
    val records: List<ComposerContextWireRecord>,
) : AbstractCoroutineContextElement(Key) {
    companion object Key : CoroutineContext.Key<ComposerContextWireContext>
}

data class PreparedComposerWirePayload(
    val text: String,
    val contextRecords: List<ComposerContextWireRecord>,
)

/**
 * Canonical composer context serialization for `send_input` and `create_side_chat`:
 * - Expands capability chips (`[@Browser](capability:browser)`, `[@Computer](capability:computer-use)`,
 *   `[@Phone](capability:phone)`, plus bare `@browser`/`@computer`/`@phone`) outside fenced and inline
 *   code into canonical inline markers + `<goat_context version="1">` XML envelope
 *   (matching Desktop `composerCapabilityContext.ts:226-263` and `composerContextReferences.ts:302-328`,
 *   with fixed phone capability URI `capability:phone` / `id="capability_phone"`).
 * - Collects referenced `ComposerContextWireRecord`s (`app`, `thread`, `tab`, `window`, `bot`),
 *   enforcing `crates/goat2-contracts/src/context.rs` validation bounds and omitting null fields.
 */
object ComposerContextWireCodec {
    const val MAX_COMPOSER_CONTEXT_RECORDS: Int = 32
    const val MAX_CONTEXT_ID_CHARS: Int = 128
    const val MAX_CONTEXT_LABEL_CHARS: Int = 200
    const val MAX_CONTEXT_FIELD_CHARS: Int = 2048

    private const val CONTEXT_ENVELOPE_OPEN = "<goat_context version=\"1\">"
    private const val CONTEXT_ENVELOPE_CLOSE = "</goat_context>"

    private const val WEB_PAGE_ROUTING =
        "Web pages, even in a browser the user names such as Chrome, go through GOAT's browser: " +
            "screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. " +
            "screen.app() is for native apps and a browser's own dialogs, never for page content."

    private val CAPABILITY_CHIP_REGEX = Regex(
        """(?<!!)(?:\[@Browser\]\(capability:browser\)|\[@Computer\]\(capability:computer-use\)|\[@Phone\]\(capability:phone\))""",
    )
    private val APP_LINK_REGEX = Regex("""(?<!!)\[@([^\]\n]+)\]\(app:([^)\s]+)\)""")
    private val TAB_LINK_REGEX = Regex("""(?<!!)\[([^\]\n]+)\]\(goat-context://v1/tab/([A-Za-z0-9_-]{1,128})\)""")
    private val THREAD_LINK_REGEX = Regex("""(?<!!)\[(?:Thread|Bot):\s*([^\]\n]+)\]\(thread:([^)\s]+)\)""")
    private val FENCE_OPENER_REGEX = Regex("""^[ \t>]*(`{3,}|~{3,})(.*)$""")
    private val FENCE_CLOSER_REGEX = Regex("""^[ \t>]*(`{3,}|~{3,})[ \t]*$""")
    private val VALID_MENTION_ID_REGEX = Regex("""^[A-Za-z0-9_-]{1,128}$""")
    private val VALID_MACHINE_NODE_ID_REGEX = Regex("""^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$""")

    fun formatAppMention(name: String, appBundleId: String): String {
        val label = escapeReadableLabel(name.ifBlank { appBundleId })
        val encoded = encodeUriSegment(appBundleId.trim())
        return "[@$label](app:$encoded) "
    }

    /** A window as the web writes it: `[@App · Title](app:bundle:window)`. */
    fun formatWindowMention(appName: String, appBundleId: String, windowId: String, title: String): String {
        val label = escapeReadableLabel("$appName · $title".replace('`', '\''))
        return "[@$label](app:${encodeUriSegment(appBundleId.trim())}:${encodeUriSegment(windowId.trim())}) "
    }

    /** A tab while the message is written. [prepareForWire] puts its address in, because a draft shows only the names of mentions. */
    fun formatTabMention(title: String, mentionId: String): String =
        "[${escapeReadableLabel(title.replace('`', '\'').take(MAX_CONTEXT_LABEL_CHARS))}](goat-context://v1/tab/$mentionId) "

    private fun writeTabLinks(text: String, records: List<ComposerContextWireRecord>): String {
        if ("](goat-context://v1/tab/" !in text) return text
        val tabs = records.filterIsInstance<ComposerContextWireRecord.Tab>().associateBy { it.mentionId }
        return replaceOutsideCode(text) { segment ->
            TAB_LINK_REGEX.replace(segment) { match ->
                val url = tabs[match.groupValues[2]]?.url?.trim()?.replace(" ", "%20")?.replace("(", "%28")?.replace(")", "%29")
                // Without its record a tab is only a name.
                if (url.isNullOrEmpty()) unescapeReadableLabel(match.groupValues[1]) else "[${match.groupValues[1]}]($url)"
            }
        }
    }

    fun formatThreadMention(
        title: String,
        rawThreadId: String,
        remoteHostNodeId: String? = null,
    ): String {
        // A backtick would make the link look like code, and the reference would be lost. Every reader takes 200 characters.
        val label = escapeReadableLabel(title.ifBlank { rawThreadId }.replace('`', '\'').trim().take(MAX_CONTEXT_LABEL_CHARS))
        val safeId = encodeUriSegment(rawThreadId.trim())
        val host = remoteHostNodeId?.trim()?.takeIf { it.isNotEmpty() }
        return if (host != null) {
            "[Thread: $label](thread:${encodeUriSegment(host)}:$safeId) "
        } else {
            "[Thread: $label](thread:$safeId) "
        }
    }

    /** A reference to a bot's own chat. A reader that does not know bots still finds the thread in it. */
    fun formatBotMention(name: String, rawThreadId: String): String =
        formatThreadMention(name, rawThreadId).replaceFirst("[Thread: ", "[Bot: ")

    fun prepareForWire(
        text: String,
        trackedRecords: List<ComposerContextWireRecord> = emptyList(),
    ): PreparedComposerWirePayload {
        val contextRecords = collectReferencedContextRecords(text, trackedRecords)
        val expandedText = expandCapabilityMentionsForSend(writeTabLinks(text, contextRecords))
        return PreparedComposerWirePayload(text = expandedText, contextRecords = contextRecords)
    }

    fun expandCapabilityMentionsForSend(text: String): String {
        if (text.isEmpty() || !text.contains("](capability:")) return text

        val caps = LinkedHashSet<String>()
        val replaced = replaceOutsideCode(text) { segment ->
            CAPABILITY_CHIP_REGEX.replace(segment) { match ->
                when (match.value) {
                    "[@Browser](capability:browser)" -> {
                        caps.add("browser")
                        "[Capability: Browser; ref=capability_browser]"
                    }
                    "[@Computer](capability:computer-use)" -> {
                        caps.add("computer-use")
                        "[Capability: Computer; ref=capability_computer-use]"
                    }
                    "[@Phone](capability:phone)" -> {
                        caps.add("phone")
                        "[Capability: Phone; ref=capability_phone]"
                    }
                    else -> match.value
                }
            }
        }

        if (caps.isEmpty()) return text
        val entries = caps.map { capabilityContextEntry(it) }.joinToString("\n")
        return "$replaced\n\n$CONTEXT_ENVELOPE_OPEN\n$entries\n$CONTEXT_ENVELOPE_CLOSE"
    }

    fun collectReferencedContextRecords(
        text: String,
        trackedRecords: List<ComposerContextWireRecord> = emptyList(),
    ): List<ComposerContextWireRecord> {
        val trackedAppsByBundle = LinkedHashMap<String, ComposerContextWireRecord.App>()
        val trackedWindowsByTarget = LinkedHashMap<Pair<String, String>, ComposerContextWireRecord.Window>()
        val trackedThreadsByKey = LinkedHashMap<Pair<String?, String>, ComposerContextWireRecord.Thread>()
        val passthroughRecords = ArrayList<ComposerContextWireRecord>()

        for (record in trackedRecords) {
            when (record) {
                is ComposerContextWireRecord.App -> trackedAppsByBundle.putIfAbsent(record.appBundleId, record)
                is ComposerContextWireRecord.Thread -> {
                    val key = record.machine?.nodeId to record.threadId
                    trackedThreadsByKey.putIfAbsent(key, record)
                }
                is ComposerContextWireRecord.Window -> trackedWindowsByTarget.putIfAbsent(record.appBundleId to record.windowId, record)
                is ComposerContextWireRecord.Tab,
                is ComposerContextWireRecord.Bot,
                -> passthroughRecords.add(record)
            }
        }

        val ordered = ArrayList<ComposerContextWireRecord>()
        val usedIds = HashSet<String>()
        val seenKeys = HashSet<String>()

        fun addIfValid(record: ComposerContextWireRecord, dedupeKey: String) {
            if (ordered.size >= MAX_COMPOSER_CONTEXT_RECORDS) return
            if (!seenKeys.add(dedupeKey)) return
            val sanitized = sanitizeRecord(record, usedIds, ordered.size) ?: return
            ordered.add(sanitized)
        }

        // A link quoted as code is an example. One whose own title holds a code span still refers to its thread.
        val code = ComposerInlineTokens.codeRanges(text)
        fun isExample(match: MatchResult) = code.any { (from, to) -> from <= match.range.first && match.range.last < to }
        run {
            for (match in APP_LINK_REGEX.findAll(text).filterNot(::isExample)) {
                val label = unescapeReadableLabel(match.groupValues[1])
                val target = match.groupValues[2]
                val bundleId = decodeUriSegment(target.substringBefore(':')).trim()
                if (bundleId.isEmpty()) continue
                val windowId = decodeUriSegment(target.substringAfter(':', "")).trim()
                if (windowId.isNotEmpty()) {
                    val window = trackedWindowsByTarget[bundleId to windowId] ?: ComposerContextWireRecord.Window(
                        mentionId = safeMentionId("window", "$bundleId:$windowId", usedIds, ordered.size),
                        appBundleId = bundleId,
                        windowId = windowId,
                        appName = label.substringBefore(" · ").trim().ifEmpty { null },
                        windowTitle = label.substringAfter(" · ", "").trim().ifEmpty { null },
                    )
                    addIfValid(window, "win:$bundleId:$windowId")
                    continue
                }
                val existing = trackedAppsByBundle[bundleId]
                val record = existing ?: ComposerContextWireRecord.App(
                    mentionId = safeMentionId("app", bundleId, usedIds, ordered.size),
                    appBundleId = bundleId,
                    name = label.takeIf { it.isNotBlank() },
                )
                addIfValid(record, "app:$bundleId")
            }
            for (match in THREAD_LINK_REGEX.findAll(text).filterNot(::isExample)) {
                val label = unescapeReadableLabel(match.groupValues[1])
                val rawTarget = match.groupValues[2]
                val colon = rawTarget.indexOf(':')
                val (hostNodeId, threadId) = if (colon > 0) {
                    decodeUriSegment(rawTarget.substring(0, colon)).trim().takeIf { it.isNotEmpty() } to
                        decodeUriSegment(rawTarget.substring(colon + 1)).trim()
                } else {
                    null to decodeUriSegment(rawTarget).trim()
                }
                if (threadId.isEmpty()) continue
                val existing = if (hostNodeId != null) {
                    trackedThreadsByKey[hostNodeId to threadId]
                } else {
                    trackedThreadsByKey[null to threadId]
                }
                val machine = if (hostNodeId != null) {
                    existing?.machine ?: ComposerMachineRef(hostNodeId, hostNodeId)
                } else {
                    null
                }
                val record = existing?.copy(machine = machine) ?: ComposerContextWireRecord.Thread(
                    mentionId = safeMentionId("thr", threadId, usedIds, ordered.size),
                    threadId = threadId,
                    title = label.takeIf { it.isNotBlank() },
                    machine = machine,
                )
                addIfValid(record, "thread:${machine?.nodeId.orEmpty()}:$threadId")
            }
        }

        val linkedTabs = TAB_LINK_REGEX.findAll(text).filterNot(::isExample).mapTo(HashSet()) { it.groupValues[2] }
        val nonCodeSegments = if (passthroughRecords.isEmpty()) emptyList() else collectOutsideCodeSegments(text)
        for (extra in passthroughRecords) {
            val key = when (extra) {
                is ComposerContextWireRecord.Tab -> "tab:${extra.tabId}"
                is ComposerContextWireRecord.Window -> "win:${extra.appBundleId}:${extra.windowId}"
                is ComposerContextWireRecord.Bot -> "bot:${extra.botId}"
                else -> extra.mentionId
            }
            val isMentioned = if (extra is ComposerContextWireRecord.Tab) extra.mentionId in linkedTabs else nonCodeSegments.any { it.contains(extra.mentionId) }
            if (isMentioned) {
                addIfValid(extra, key)
            }
        }
        return ordered
    }

    fun toJsonArray(records: List<ComposerContextWireRecord>): JSONArray {
        val arr = JSONArray()
        for (record in records.take(MAX_COMPOSER_CONTEXT_RECORDS)) {
            arr.put(toJsonObject(record))
        }
        return arr
    }

    fun toJsonObject(record: ComposerContextWireRecord): JSONObject = when (record) {
        is ComposerContextWireRecord.Tab -> JSONObject()
            .put("kind", "tab")
            .put("mentionId", record.mentionId)
            .put("tabId", record.tabId)
            .apply {
                record.title?.takeIf { it.isNotEmpty() }?.let { put("title", it) }
                record.url?.takeIf { it.isNotBlank() }?.let { put("url", it) }
                record.environmentId?.takeIf { it.isNotBlank() }?.let { put("environmentId", it) }
                record.browserInstanceId?.takeIf { it.isNotBlank() }?.let { put("browserInstanceId", it) }
            }
        is ComposerContextWireRecord.App -> JSONObject()
            .put("kind", "app")
            .put("mentionId", record.mentionId)
            .put("appBundleId", record.appBundleId)
            .apply {
                record.name?.takeIf { it.isNotBlank() }?.let { put("name", it) }
            }
        is ComposerContextWireRecord.Window -> JSONObject()
            .put("kind", "window")
            .put("mentionId", record.mentionId)
            .put("appBundleId", record.appBundleId)
            .put("windowId", record.windowId)
            .apply {
                record.appName?.takeIf { it.isNotBlank() }?.let { put("appName", it) }
                record.windowTitle?.takeIf { it.isNotBlank() }?.let { put("windowTitle", it) }
            }
        is ComposerContextWireRecord.Thread -> JSONObject()
            .put("kind", "thread")
            .put("mentionId", record.mentionId)
            .put("threadId", record.threadId)
            .apply {
                record.title?.takeIf { it.isNotBlank() }?.let { put("title", it) }
                record.machine?.let { m ->
                    put("machine", JSONObject().put("nodeId", m.nodeId).put("name", m.name))
                }
                record.botId?.takeIf { it.isNotBlank() }?.let { put("botId", it) }
                record.botName?.takeIf { it.isNotBlank() }?.let { put("botName", it) }
            }
        is ComposerContextWireRecord.Bot -> JSONObject()
            .put("kind", "bot")
            .put("mentionId", record.mentionId)
            .put("botId", record.botId)
            .apply {
                record.name?.takeIf { it.isNotBlank() }?.let { put("name", it) }
            }
    }

    private fun capabilityContextEntry(capability: String): String = when (capability) {
        "phone" ->
            "<context kind=\"capability\" id=\"capability_phone\">\n" +
                "capability: phone\n" +
                "Use GOAT's Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) " +
                "to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.\n" +
                "</context>"
        "browser" ->
            "<context kind=\"capability\" id=\"capability_browser\">\n" +
                "capability: browser\n" +
                "The user asked you to use GOAT's built-in browser for this turn: open, read and operate web pages " +
                "in it so the user can watch the page in the preview.\n" +
                "$WEB_PAGE_ROUTING\n" +
                "If the preview tools are not in your tool list, tell the user the built-in browser is unavailable " +
                "for this turn instead of using another browser.\n" +
                "</context>"
        else ->
            "<context kind=\"capability\" id=\"capability_computer-use\">\n" +
                "capability: computer-use\n" +
                "The user asked you to use computer use for this turn: see and operate apps on this computer " +
                "with the computer use tools, following the computer use guidance in your instructions.\n" +
                "$WEB_PAGE_ROUTING\n" +
                "If those tools are not in your tool list, do not work around it with scripts or other input tools. " +
                "Tell the user computer use is unavailable for this turn and that they can set it up in Settings > Computer.\n" +
                "</context>"
    }

    private fun sanitizeRecord(
        record: ComposerContextWireRecord,
        usedIds: MutableSet<String>,
        index: Int,
    ): ComposerContextWireRecord? {
        val mentionId = ensureUniqueMentionId(record.mentionId, usedIds, index)
        return when (record) {
            is ComposerContextWireRecord.App -> {
                val bundle = cleanField(record.appBundleId) ?: return null
                ComposerContextWireRecord.App(mentionId, bundle, cleanLabel(record.name))
            }
            is ComposerContextWireRecord.Thread -> {
                val tid = cleanField(record.threadId) ?: return null
                val machine = if (record.machine != null) {
                    val nid = cleanField(record.machine.nodeId)
                        ?.takeIf { VALID_MACHINE_NODE_ID_REGEX.matches(it) }
                        ?: return null
                    val mName = cleanLabel(record.machine.name)?.takeIf { it.isNotBlank() } ?: return null
                    ComposerMachineRef(nid, mName)
                } else {
                    null
                }
                ComposerContextWireRecord.Thread(mentionId, tid, cleanLabel(record.title), machine, cleanField(record.botId), cleanLabel(record.botName))
            }
            is ComposerContextWireRecord.Tab -> {
                val tabId = cleanField(record.tabId) ?: return null
                ComposerContextWireRecord.Tab(
                    mentionId = mentionId,
                    tabId = tabId,
                    title = cleanLabel(record.title),
                    url = cleanField(record.url),
                    environmentId = cleanField(record.environmentId),
                    browserInstanceId = cleanField(record.browserInstanceId),
                )
            }
            is ComposerContextWireRecord.Window -> {
                val bundle = cleanField(record.appBundleId) ?: return null
                val winId = cleanField(record.windowId) ?: return null
                ComposerContextWireRecord.Window(
                    mentionId = mentionId,
                    appBundleId = bundle,
                    windowId = winId,
                    appName = cleanLabel(record.appName),
                    windowTitle = cleanLabel(record.windowTitle),
                )
            }
            is ComposerContextWireRecord.Bot -> {
                val botId = cleanField(record.botId) ?: return null
                ComposerContextWireRecord.Bot(mentionId, botId, cleanLabel(record.name))
            }
        }
    }

    private fun ensureUniqueMentionId(raw: String, usedIds: MutableSet<String>, index: Int): String {
        val candidate = if (VALID_MENTION_ID_REGEX.matches(raw)) raw else safeMentionId("ctx", raw, usedIds, index)
        if (usedIds.add(candidate)) return candidate
        var suffix = 2
        while (true) {
            val next = "${candidate.take(MAX_CONTEXT_ID_CHARS - 6)}_$suffix"
            if (usedIds.add(next)) return next
            suffix += 1
        }
    }

    /** Ids that differ only in characters a mention cannot hold stay apart. */
    internal fun tabMentionId(tabId: String): String = safeMentionId("tab", tabId) + "_" + UUID.nameUUIDFromBytes(tabId.toByteArray()).toString().replace("-", "")

    internal fun safeMentionId(prefix: String, seed: String, usedIds: Set<String> = emptySet(), index: Int = 0): String {
        val cleaned = buildString {
            append(prefix)
            append('_')
            for (ch in seed) {
                if (ch.isLetterOrDigit() && ch.code < 128) append(ch)
                else if (ch == '_' || ch == '-') append(ch)
                else append('_')
                if (length >= 64) break
            }
        }.trimEnd('_').ifEmpty { "${prefix}_$index" }
        var candidate = cleaned.take(MAX_CONTEXT_ID_CHARS)
        if (candidate !in usedIds) return candidate
        var n = 2
        while ("${candidate.take(MAX_CONTEXT_ID_CHARS - 6)}_$n" in usedIds) n += 1
        return "${candidate.take(MAX_CONTEXT_ID_CHARS - 6)}_$n"
    }

    private fun cleanField(raw: String?): String? {
        val trimmed = raw?.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        return trimmed.take(MAX_CONTEXT_FIELD_CHARS)
    }

    private fun cleanLabel(raw: String?): String? {
        val cleaned = raw?.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }?.trim() ?: return null
        return cleaned.takeIf { it.isNotEmpty() }?.take(MAX_CONTEXT_LABEL_CHARS)
    }

    private fun escapeReadableLabel(label: String): String =
        label.replace(Regex("\\s+"), " ").trim()
            .replace("\\", "\\\\")
            .replace("[", "&#91;")
            .replace("]", "&#93;")

    private fun unescapeReadableLabel(label: String): String =
        label.replace("&#91;", "[").replace("&#93;", "]").replace("\\\\", "\\")

    private fun encodeUriSegment(value: String): String =
        URLEncoder.encode(value, Charsets.UTF_8.name()).replace("+", "%20")

    private fun decodeUriSegment(value: String): String =
        runCatching { URLDecoder.decode(value, Charsets.UTF_8.name()) }.getOrDefault(value)

    private fun collectOutsideCodeSegments(text: String): List<String> {
        val out = ArrayList<String>()
        replaceOutsideCode(text) { seg ->
            out.add(seg)
            seg
        }
        return out
    }

    internal fun replaceOutsideCode(text: String, transform: (String) -> String): String {
        val fences = findClosedFencedRanges(text)
        if (fences.isEmpty()) return replaceOutsideInlineCode(text, transform)
        val out = StringBuilder(text.length)
        var cursor = 0
        for (range in fences) {
            if (range.first > cursor) {
                out.append(replaceOutsideInlineCode(text.substring(cursor, range.first), transform))
            }
            out.append(text.substring(range.first, range.last))
            cursor = range.last
        }
        if (cursor < text.length) {
            out.append(replaceOutsideInlineCode(text.substring(cursor), transform))
        }
        return out.toString()
    }

    private fun findClosedFencedRanges(text: String): List<IntRange> {
        if (!text.contains("```") && !text.contains("~~~")) return emptyList()
        data class LineSpan(val start: Int, val end: Int, val content: String)
        val lines = ArrayList<LineSpan>()
        var start = 0
        for (i in text.indices) {
            if (text[i] == '\n') {
                val contentEnd = if (i > start && text[i - 1] == '\r') i - 1 else i
                lines.add(LineSpan(start, i + 1, text.substring(start, contentEnd)))
                start = i + 1
            }
        }
        if (start <= text.length) {
            val contentEnd = if (text.length > start && text[text.length - 1] == '\r') text.length - 1 else text.length
            lines.add(LineSpan(start, text.length, text.substring(start, contentEnd)))
        }
        val ranges = ArrayList<IntRange>()
        var i = 0
        while (i < lines.size) {
            val open = FENCE_OPENER_REGEX.matchEntire(lines[i].content)
            if (open != null) {
                val fence = open.groupValues[1]
                val info = open.groupValues[2]
                if (fence[0] != '`' || !info.contains('`')) {
                    var closeIdx = -1
                    for (j in i + 1 until lines.size) {
                        val close = FENCE_CLOSER_REGEX.matchEntire(lines[j].content)?.groupValues?.get(1)
                        if (close != null && close[0] == fence[0] && close.length >= fence.length) {
                            closeIdx = j
                            break
                        }
                    }
                    if (closeIdx != -1) {
                        ranges.add(lines[i].start..lines[closeIdx].end)
                        i = closeIdx + 1
                        continue
                    }
                }
            }
            i += 1
        }
        return ranges
    }

    private fun replaceOutsideInlineCode(chunk: String, transform: (String) -> String): String {
        if (!chunk.contains('`')) return transform(chunk)
        val out = StringBuilder(chunk.length)
        var segStart = 0
        var pos = 0
        while (pos < chunk.length) {
            if (chunk[pos] != '`') {
                pos += 1
                continue
            }
            var tickEnd = pos + 1
            while (tickEnd < chunk.length && chunk[tickEnd] == '`') tickEnd += 1
            val tickLen = tickEnd - pos
            var search = tickEnd
            var closeStart = -1
            while (search < chunk.length) {
                if (chunk[search] == '\n' && search + 1 < chunk.length &&
                    (chunk[search + 1] == '\n' || (chunk[search + 1] == '\r' && search + 2 < chunk.length && chunk[search + 2] == '\n'))
                ) {
                    break
                }
                if (chunk[search] == '`') {
                    var runEnd = search + 1
                    while (runEnd < chunk.length && chunk[runEnd] == '`') runEnd += 1
                    if (runEnd - search == tickLen) {
                        closeStart = search
                        break
                    }
                    search = runEnd
                    continue
                }
                search += 1
            }
            if (closeStart != -1) {
                if (pos > segStart) out.append(transform(chunk.substring(segStart, pos)))
                out.append(chunk.substring(pos, closeStart + tickLen))
                pos = closeStart + tickLen
                segStart = pos
            } else {
                pos = tickEnd
            }
        }
        if (segStart < chunk.length) out.append(transform(chunk.substring(segStart)))
        return out.toString()
    }
}

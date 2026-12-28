package si.goat.mobile.core.auth

import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord

/**
 * Canonical Rust `ComposerContextRecord` wire representations matching
 * `crates/goat2-contracts/src/context.rs:19-111` (`tab|app|window|thread|bot`, max 32).
 */
sealed interface NewTaskContextWireRecord {
    val mentionId: String

    data class App(
        override val mentionId: String,
        val appBundleId: String,
        val name: String? = null,
    ) : NewTaskContextWireRecord

    data class Thread(
        override val mentionId: String,
        val threadId: String,
        val title: String? = null,
        val machineNodeId: String? = null,
        val machineName: String? = null,
        val botId: String? = null,
        val botName: String? = null,
    ) : NewTaskContextWireRecord

    data class Tab(
        override val mentionId: String,
        val tabId: String,
        val title: String? = null,
        val url: String? = null,
        val environmentId: String? = null,
        val browserInstanceId: String? = null,
    ) : NewTaskContextWireRecord

    data class Window(
        override val mentionId: String,
        val appBundleId: String,
        val windowId: String,
        val appName: String? = null,
        val windowTitle: String? = null,
    ) : NewTaskContextWireRecord

    data class Bot(
        override val mentionId: String,
        val botId: String,
        val name: String? = null,
    ) : NewTaskContextWireRecord
}

/**
 * Bounded, thread-safe handoff staging structured composer `contextRecords` between
 * `NewTaskDraftController` and `LiveNewTaskAndHistoryCalls` without altering shared model
 * signatures owned outside this lane.
 */
object NewTaskContextRecordsBridge {
    private const val MAX_STAGED_DRAFTS = 64
    private val staged = ConcurrentHashMap<String, List<NewTaskContextWireRecord>>()

    fun stage(requestKey: String, records: List<NewTaskContextWireRecord>) {
        val cleanKey = requestKey.trim()
        if (cleanKey.isEmpty()) return
        if (records.isEmpty()) {
            staged.remove(cleanKey)
            return
        }
        if (staged.size >= MAX_STAGED_DRAFTS && !staged.containsKey(cleanKey)) {
            staged.keys().asSequence().firstOrNull()?.let { staged.remove(it) }
        }
        staged[cleanKey] = records.take(NewTaskContextWireCodec.MAX_COMPOSER_CONTEXT_RECORDS)
    }

    fun take(requestKey: String): List<NewTaskContextWireRecord> {
        val cleanKey = requestKey.trim()
        if (cleanKey.isEmpty()) return emptyList()
        return staged.remove(cleanKey).orEmpty()
    }

    fun remove(requestKey: String) {
        val cleanKey = requestKey.trim()
        if (cleanKey.isNotEmpty()) staged.remove(cleanKey)
    }

    internal fun clearForTest() {
        staged.clear()
    }
}

/**
 * Canonical `<goat_context version="1">` capability serializer & `contextRecords` JSON encoder
 * matching Desktop `composerCapabilityContext.ts:226-263`, RN `turnCapabilities.ts`, and Rust
 * `crates/goat2-contracts/src/context.rs`.
 */
object NewTaskContextWireCodec {
    const val MAX_COMPOSER_CONTEXT_RECORDS = 32
    private const val MAX_CONTEXT_ID_CHARS = 128
    private const val MAX_CONTEXT_LABEL_CHARS = 200
    private const val MAX_CONTEXT_FIELD_CHARS = 2048

    private const val CONTEXT_ENVELOPE_OPEN = "<goat_context version=\"1\">"
    private const val CONTEXT_ENVELOPE_CLOSE = "</goat_context>"

    private val validMentionIdRegex = Regex("^[A-Za-z0-9_-]{1,$MAX_CONTEXT_ID_CHARS}$")
    // Exact match to Rust `crates/goat2-contracts/src/machine.rs:290-296` (`machine::valid_id`).
    private val validMachineIdRegex = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    private val fenceCloserRegex = Regex("^[ \\t>]*(`{3,}|~{3,})[ \\t]*$")
    private val fenceOpenerRegex = Regex("^[ \\t>]*(`{3,}|~{3,})(.*)$")

    private val capabilityTokenRegex = Regex(
        """(?<!!)(?:\[@Browser\]\(capability:browser\)|\[@Computer\]\(capability:computer-use\)|\[@Phone\]\(capability:phone\)|(?<![\p{L}\p{N}_-])@(browser|computer|phone)(?![\p{L}\p{N}_:-]))""",
        RegexOption.IGNORE_CASE,
    )

    private val threadLinkRegex = Regex(
        """(?<!!)\[([^\]\n]{0,200})\]\(goat-thread://v1/([A-Za-z0-9._:-]{1,256})\)""",
    )

    private data class CapabilitySpec(
        val id: String,
        val marker: String,
        val entry: String,
    )

    private val BROWSER_SPEC = CapabilitySpec(
        id = "capability_browser",
        marker = "[Capability: Browser; ref=capability_browser]",
        entry = "<context kind=\"capability\" id=\"capability_browser\">\ncapability: browser\nUse GOAT's Browser tools (screen.tab()/screen.openTab() in goat_screen_run) for this turn.\n</context>",
    )

    private val COMPUTER_SPEC = CapabilitySpec(
        id = "capability_computer-use",
        marker = "[Capability: Computer; ref=capability_computer-use]",
        entry = "<context kind=\"capability\" id=\"capability_computer-use\">\ncapability: computer-use\nUse GOAT's Computer Use tools (screen.app() in goat_screen_run) to see and operate apps on this computer for this turn.\n</context>",
    )

    private val PHONE_SPEC = CapabilitySpec(
        id = "capability_phone",
        marker = "[Capability: Phone; ref=capability_phone]",
        entry = "<context kind=\"capability\" id=\"capability_phone\">\ncapability: phone\nUse GOAT's Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.\n</context>",
    )

    /**
     * Expands capability markdown chips (`[@Browser](capability:browser)`,
     * `[@Computer](capability:computer-use)`, `[@Phone](capability:phone)`) and standalone
     * `@browser` / `@computer` / `@phone` mentions outside fenced & inline code blocks into
     * canonical inline markers + trailing `<goat_context version="1">` envelope.
     */
    fun expandCapabilityMentionsForSend(text: String): String {
        if (text.isBlank()) return text
        if (text.contains(CONTEXT_ENVELOPE_OPEN)) return text
        val matched = LinkedHashMap<String, CapabilitySpec>()
        val replaced = replaceOutsideCode(text) { segment ->
            capabilityTokenRegex.replace(segment) { match ->
                val raw = match.value
                val spec = when {
                    raw.equals("[@Browser](capability:browser)", ignoreCase = true) ||
                        match.groupValues.getOrNull(1).equals("browser", ignoreCase = true) -> BROWSER_SPEC
                    raw.equals("[@Computer](capability:computer-use)", ignoreCase = true) ||
                        match.groupValues.getOrNull(1).equals("computer", ignoreCase = true) -> COMPUTER_SPEC
                    raw.equals("[@Phone](capability:phone)", ignoreCase = true) ||
                        match.groupValues.getOrNull(1).equals("phone", ignoreCase = true) -> PHONE_SPEC
                    else -> return@replace raw
                }
                matched.putIfAbsent(spec.id, spec)
                spec.marker
            }
        }
        if (matched.isEmpty()) return text
        val entries = matched.values.joinToString("\n") { it.entry }
        return "$replaced\n\n$CONTEXT_ENVELOPE_OPEN\n$entries\n$CONTEXT_ENVELOPE_CLOSE"
    }

    /** Extracts canonical `kind: "thread"` context records from inline `goat-thread://v1/...` links outside code. */
    fun extractThreadContextRecordsFromText(text: String): List<NewTaskContextWireRecord.Thread> {
        if (!text.contains("goat-thread://v1/")) return emptyList()
        val found = ArrayList<NewTaskContextWireRecord.Thread>()
        val seenThreadIds = HashSet<String>()
        replaceOutsideCode(text) { segment ->
            threadLinkRegex.findAll(segment).forEach { match ->
                val label = match.groupValues[1].trim()
                val rawId = match.groupValues[2].trim()
                if (rawId.isNotEmpty() && seenThreadIds.add(rawId)) {
                    found += NewTaskContextWireRecord.Thread(
                        mentionId = sanitizeMentionId("thr_$rawId"),
                        threadId = rawId,
                        title = label.ifBlank { null },
                    )
                }
            }
            segment
        }
        return found
    }

    /** Validates a `MachineRef.nodeId` against Rust `crates/goat2-contracts/src/machine.rs:290-296`. */
    fun isValidMachineNodeId(nodeId: String?): Boolean {
        val clean = nodeId?.trim().orEmpty()
        return clean.isNotEmpty() && validMachineIdRegex.matches(clean)
    }

    /** Truncates [value] to at most [maxCodePoints] Unicode scalar values without splitting surrogate pairs. */
    fun truncateByCodePoints(value: String, maxCodePoints: Int): String {
        if (maxCodePoints <= 0 || value.isEmpty()) return ""
        val total = value.codePointCount(0, value.length)
        if (total <= maxCodePoints) return value
        val endIndex = value.offsetByCodePoints(0, maxCodePoints)
        return value.substring(0, endIndex)
    }

    /** Produces a valid `mentionId` matching Rust `^[A-Za-z0-9_-]{1,128}$`. */
    fun sanitizeMentionId(raw: String): String {
        val cleaned = raw.trim().replace(Regex("[^A-Za-z0-9_-]+"), "_").trim('_').take(MAX_CONTEXT_ID_CHARS)
        return cleaned.ifEmpty { "ctx_1" }
    }

    /**
     * Builds the final `start_thread` text and `contextRecords` in canonical order:
     * appends `PR: <ref>` (if applicable) BEFORE expanding `@browser`/`@computer`/`@phone` into
     * the trailing `<goat_context version="1">` envelope, then resolves & prunes staged records.
     */
    fun prepareStartThreadTextAndContext(
        requestKey: String,
        rawText: String,
        pullRequestReference: String?,
        appendPullRequestReference: Boolean,
    ): Pair<String, JSONArray> {
        val baseText = rawText.trim()
        val prRef = pullRequestReference?.trim()?.takeIf { it.isNotEmpty() }
        val withPr = if (appendPullRequestReference && prRef != null && !baseText.contains(prRef)) {
            if (baseText.isEmpty()) prRef else "$baseText\n\nPR: $prRef"
        } else {
            baseText
        }
        val effectiveText = expandCapabilityMentionsForSend(withPr)
        val contextRecords = resolveStartThreadContextRecords(requestKey, effectiveText)
        return effectiveText to contextRecords
    }

    /**
     * Consumes staged records for [requestKey], prunes any staged `App` or `Thread` record no
     * longer referenced in [text], merges inline `goat-thread://` mentions and the `thread:` and `app:` links a thread's
     * composer writes, which arrive here by pasting, and encodes to wire JSONArray.
     */
    fun resolveStartThreadContextRecords(requestKey: String, text: String): JSONArray {
        val staged = NewTaskContextRecordsBridge.take(requestKey)
        val inlineThreads = extractThreadContextRecordsFromText(text)
        val merged = ArrayList<NewTaskContextWireRecord>(staged.size + inlineThreads.size)
        val seenThreadIds = HashSet<String>()
        for (record in staged) {
            if (record is NewTaskContextWireRecord.Bot) continue // start_thread rejects Bot records.
            if (!isStagedRecordReferencedInText(record, text)) continue
            if (record is NewTaskContextWireRecord.Thread) seenThreadIds += record.threadId
            merged += record
        }
        for (threadRec in inlineThreads) {
            if (seenThreadIds.add(threadRec.threadId)) merged += threadRec
        }
        val seenApps = merged.mapNotNullTo(HashSet()) { (it as? NewTaskContextWireRecord.App)?.appBundleId }
        for (record in ComposerContextWireCodec.collectReferencedContextRecords(text)) {
            when (record) {
                is ComposerContextWireRecord.App ->
                    if (seenApps.add(record.appBundleId)) merged += NewTaskContextWireRecord.App(record.mentionId, record.appBundleId, record.name)
                is ComposerContextWireRecord.Thread -> if (seenThreadIds.add(record.threadId)) {
                    merged += NewTaskContextWireRecord.Thread(record.mentionId, record.threadId, record.title, record.machine?.nodeId, record.machine?.name, record.botId, record.botName)
                }
                is ComposerContextWireRecord.Window ->
                    merged += NewTaskContextWireRecord.Window(record.mentionId, record.appBundleId, record.windowId, record.appName, record.windowTitle)
                else -> Unit
            }
        }
        return encodeContextRecordsJson(merged)
    }

    private fun isStagedRecordReferencedInText(record: NewTaskContextWireRecord, text: String): Boolean = when (record) {
        is NewTaskContextWireRecord.App -> {
            val appName = record.name?.trim().orEmpty()
            (appName.isNotEmpty() && text.contains("@$appName", ignoreCase = true)) ||
                text.contains(record.appBundleId, ignoreCase = true)
        }
        is NewTaskContextWireRecord.Thread -> text.contains(record.threadId)
        is NewTaskContextWireRecord.Tab,
        is NewTaskContextWireRecord.Window,
        -> true
        is NewTaskContextWireRecord.Bot -> false
    }

    /** Encodes validated `ComposerContextRecord` entries capped at [MAX_COMPOSER_CONTEXT_RECORDS]. */
    fun encodeContextRecordsJson(records: List<NewTaskContextWireRecord>): JSONArray {
        val array = JSONArray()
        val seenIds = HashSet<String>()
        for (record in records) {
            if (array.length() >= MAX_COMPOSER_CONTEXT_RECORDS) break
            val mentionId = record.mentionId.trim()
            if (!validMentionIdRegex.matches(mentionId)) continue
            if (!seenIds.add(mentionId)) continue
            val obj = encodeSingleRecord(record, mentionId) ?: continue
            array.put(obj)
        }
        return array
    }

    /** Reads back the app and thread records a saved draft keeps; other kinds are never staged by the composer. */
    fun decodeContextRecordsJson(array: JSONArray?): List<NewTaskContextWireRecord> = buildList {
        for (i in 0 until (array?.length() ?: 0)) {
            val row = array?.optJSONObject(i) ?: continue
            fun field(key: String) = row.optString(key).takeIf { it.isNotBlank() && !row.isNull(key) }
            val mentionId = field("mentionId") ?: continue
            when (row.optString("kind")) {
                "app" -> field("appBundleId")?.let { add(NewTaskContextWireRecord.App(mentionId, it, field("name"))) }
                "thread" -> field("threadId")?.let {
                    val machine = row.optJSONObject("machine")
                    add(NewTaskContextWireRecord.Thread(mentionId, it, field("title"), machine?.optString("nodeId"), machine?.optString("name"), field("botId"), field("botName")))
                }
            }
        }
    }

    private fun encodeSingleRecord(record: NewTaskContextWireRecord, mentionId: String): JSONObject? = when (record) {
        is NewTaskContextWireRecord.App -> {
            val bundleId = cleanRequiredField(record.appBundleId) ?: return null
            JSONObject()
                .put("kind", "app")
                .put("mentionId", mentionId)
                .put("appBundleId", bundleId)
                .apply { cleanOptionalLabel(record.name)?.let { put("name", it) } }
        }
        is NewTaskContextWireRecord.Thread -> {
            val threadId = cleanRequiredField(record.threadId) ?: return null
            JSONObject()
                .put("kind", "thread")
                .put("mentionId", mentionId)
                .put("threadId", threadId)
                .apply {
                    cleanOptionalLabel(record.title)?.let { put("title", it) }
                    val nodeId = record.machineNodeId?.trim().orEmpty()
                    val mName = cleanOptionalLabel(record.machineName)
                    if (nodeId.isNotEmpty() && validMachineIdRegex.matches(nodeId) && !mName.isNullOrBlank()) {
                        put("machine", JSONObject().put("nodeId", nodeId).put("name", mName))
                    }
                    cleanRequiredField(record.botId.orEmpty())?.let { put("botId", it) }
                    cleanOptionalLabel(record.botName)?.let { put("botName", it) }
                }
        }
        is NewTaskContextWireRecord.Tab -> {
            val tabId = cleanRequiredField(record.tabId) ?: return null
            JSONObject()
                .put("kind", "tab")
                .put("mentionId", mentionId)
                .put("tabId", tabId)
                .apply {
                    cleanOptionalLabel(record.title)?.let { put("title", it) }
                    cleanOptionalField(record.url)?.let { put("url", it) }
                    cleanOptionalField(record.environmentId)?.let { put("environmentId", it) }
                    cleanOptionalField(record.browserInstanceId)?.let { put("browserInstanceId", it) }
                }
        }
        is NewTaskContextWireRecord.Window -> {
            val bundleId = cleanRequiredField(record.appBundleId) ?: return null
            val windowId = cleanRequiredField(record.windowId) ?: return null
            JSONObject()
                .put("kind", "window")
                .put("mentionId", mentionId)
                .put("appBundleId", bundleId)
                .put("windowId", windowId)
                .apply {
                    cleanOptionalLabel(record.appName)?.let { put("appName", it) }
                    cleanOptionalLabel(record.windowTitle)?.let { put("windowTitle", it) }
                }
        }
        is NewTaskContextWireRecord.Bot -> {
            val botId = cleanRequiredField(record.botId) ?: return null
            JSONObject()
                .put("kind", "bot")
                .put("mentionId", mentionId)
                .put("botId", botId)
                .apply { cleanOptionalLabel(record.name)?.let { put("name", it) } }
        }
    }

    private fun cleanRequiredField(raw: String): String? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || trimmed.codePointCount(0, trimmed.length) > MAX_CONTEXT_FIELD_CHARS) return null
        if (trimmed.any { it.isISOControl() }) return null
        return trimmed
    }

    private fun cleanOptionalField(raw: String?): String? {
        val trimmed = raw?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (trimmed.codePointCount(0, trimmed.length) > MAX_CONTEXT_FIELD_CHARS || trimmed.any { it.isISOControl() }) return null
        return trimmed
    }

    private fun cleanOptionalLabel(raw: String?): String? {
        val stripped = raw?.filterNot { it.isISOControl() }?.trim() ?: return null
        val truncated = truncateByCodePoints(stripped, MAX_CONTEXT_LABEL_CHARS)
        return truncated.takeIf { it.isNotEmpty() }
    }

    private fun replaceOutsideCode(text: String, transform: (String) -> String): String {
        val fences = findClosedFenceRanges(text)
        if (fences.isEmpty()) return replaceOutsideInlineCode(text, transform)
        val out = StringBuilder(text.length)
        var cursor = 0
        for (fence in fences) {
            if (fence.first > cursor) {
                out.append(replaceOutsideInlineCode(text.substring(cursor, fence.first), transform))
            }
            out.append(text.substring(fence.first, fence.last))
            cursor = fence.last
        }
        if (cursor < text.length) {
            out.append(replaceOutsideInlineCode(text.substring(cursor), transform))
        }
        return out.toString()
    }

    private fun findClosedFenceRanges(text: String): List<IntRange> {
        if (!text.contains("```") && !text.contains("~~~")) return emptyList()
        val lines = ArrayList<Triple<Int, Int, String>>()
        var start = 0
        for (i in text.indices) {
            if (text[i] == '\n') {
                val contentEnd = if (i > start && text[i - 1] == '\r') i - 1 else i
                lines += Triple(start, i + 1, text.substring(start, contentEnd))
                start = i + 1
            }
        }
        if (start <= text.length) {
            val contentEnd = if (text.length > start && text[text.length - 1] == '\r') text.length - 1 else text.length
            lines += Triple(start, text.length, text.substring(start, contentEnd))
        }
        val ranges = ArrayList<IntRange>()
        var i = 0
        while (i < lines.size) {
            val (lineStart, _, content) = lines[i]
            val openMatch = fenceOpenerRegex.matchEntire(content)
            if (openMatch != null) {
                val fence = openMatch.groupValues[1]
                val info = openMatch.groupValues[2]
                if (fence[0] != '`' || !info.contains('`')) {
                    var closeIdx = -1
                    for (j in i + 1 until lines.size) {
                        val closeMatch = fenceCloserRegex.matchEntire(lines[j].third)
                        val closer = closeMatch?.groupValues?.getOrNull(1)
                        if (closer != null && closer[0] == fence[0] && closer.length >= fence.length) {
                            closeIdx = j
                            break
                        }
                    }
                    if (closeIdx != -1) {
                        ranges += IntRange(lineStart, lines[closeIdx].second)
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
                if (chunk[search] == '\n' && search + 1 < chunk.length && chunk[search + 1] == '\n') break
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

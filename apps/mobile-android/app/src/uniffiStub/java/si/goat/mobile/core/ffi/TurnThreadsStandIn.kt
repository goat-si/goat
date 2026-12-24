package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/** goat2-client-core composer_subagent/turn_thread_cards.rs for a JVM without the Rust library. */
internal object TurnThreadsStandIn {
    /** isHere: the whole result says the thread runs on this machine. recordedTitle: the title the result gives it, also for a send. */
    class Called(val target: RustTurnThreadTarget, val isHere: Boolean, val recordedTitle: String?)

    private val TOOLS = mapOf(
        "thread_launch" to RustGoatThreadCallKind.LAUNCH, "create_threads" to RustGoatThreadCallKind.CREATE_MANY,
        "thread_create_many" to RustGoatThreadCallKind.CREATE_MANY, "ssh_thread_launch" to RustGoatThreadCallKind.SSH_LAUNCH,
        "delegate_task" to RustGoatThreadCallKind.TASK, "task_create" to RustGoatThreadCallKind.TASK,
        "thread_start" to RustGoatThreadCallKind.TASK, "thread_send" to RustGoatThreadCallKind.SEND,
    )
    private const val GOAT_CALL = "call"
    private val NAMES = TOOLS.keys + GOAT_CALL
    private val SERVER = Regex("^(?:mcp__|mcp_|mcp-)?(?:goat[_-]direct|goatdirect|goat|t3[_-]code|t3code|t3)(?:__| · |[_:/ -])")

    /** The redaction of the core knows many more shapes. This one answers the vectors of a send. */
    private val SECRET = Regex("(?i)\\b(password|token)=\\S+")

    private fun JSONObject.text(key: String) = (opt(key) as? String)?.trim()?.ifEmpty { null }
    private fun parse(json: String?): Any? = json?.let { runCatching { JSONTokener(it).nextValue() }.getOrNull() }
    private fun asObject(value: Any?): JSONObject? = value as? JSONObject ?: (value as? String)?.let(::parse) as? JSONObject
    private fun JSONArray.objects() = (0 until length()).mapNotNull(::optJSONObject)

    private fun toolOf(raw: String): String? {
        val written = raw.trim().lowercase().replace('.', '_').removePrefix("run ")
        var name = written
        while (name !in NAMES) {
            val server = SERVER.find(name) ?: break
            name = name.substring(server.range.last + 1)
        }
        if (name in NAMES) return name
        val server = written.removePrefix("mcp__")
        if (!server.startsWith("goat-") && !server.startsWith("t3-code-")) return null
        return NAMES.filter { server.endsWith("_$it") }.maxByOrNull { it.length }
    }

    private fun call(item: RustTurnThreadItemInput): Pair<RustGoatThreadCallKind, JSONObject>? {
        val input = asObject(parse(item.inputJson)) ?: JSONObject()
        val tool = toolOf(item.toolName ?: return null) ?: return null
        TOOLS[tool]?.let { return it to input }
        val named = listOf("path", "name", "tool").firstNotNullOfOrNull { input.text(it) }
            ?: input.text("resource")?.let { resource -> input.text("verb")?.let { "$resource.$it" } } ?: return null
        val kind = toolOf(named)?.let(TOOLS::get) ?: return null
        return kind to (asObject(listOf("args", "arguments", "input").firstNotNullOfOrNull { input.opt(it) }) ?: JSONObject())
    }

    private fun unwrap(value: Any?, depth: Int = 0): JSONObject? = when {
        depth > 4 -> null
        value is String -> unwrap(parse(value), depth + 1)
        value !is JSONObject -> null
        value.optJSONObject("structuredContent") != null -> unwrap(value.getJSONObject("structuredContent"), depth + 1)
        value.optString("status") == "ok" && value.has("value") -> unwrap(value.get("value"), depth + 1)
        value.optJSONArray("content") != null -> unwrap(value.getJSONArray("content").optJSONObject(0)?.opt("text"), depth + 1)
        else -> value
    }

    fun read(item: RustTurnThreadItemInput): List<Called> {
        val runId = item.runId?.trim().orEmpty()
        if (item.itemType == "thread_created") {
            val threadId = item.targetThreadId?.trim()?.ifEmpty { null } ?: return emptyList()
            val host = item.targetMachineName?.trim()?.ifEmpty { null }
            val nodeId = item.targetMachineNodeId?.trim()?.ifEmpty { null }
            val title = item.title?.trim()?.ifEmpty { null }
            val target = RustTurnThreadTarget(
                runId, threadId, title, RustTurnThreadCardVia.LAUNCH, null, item.launchedVia?.trim() == "delegate_task", host, nodeId,
                placed = host != null || nodeId != null, sourceItemId = null, modelLabel = item.targetModel, providerLabel = item.targetProviderInstanceId,
            )
            return listOf(Called(target, isHere = false, recordedTitle = title))
        }
        if (item.itemType != "dynamic_tool" || item.status != "completed") return emptyList()
        val (kind, args) = call(item) ?: return emptyList()
        val result = unwrap(parse(item.outputJson)) ?: return emptyList()
        val records = result.optJSONArray("threads")?.objects() ?: listOf(result)
        return records.mapNotNull { thread(item, runId, kind, args, result, it, records.size) }
    }

    private fun thread(
        item: RustTurnThreadItemInput, runId: String, kind: RustGoatThreadCallKind, args: JSONObject, result: JSONObject, record: JSONObject, count: Int,
    ): Called? {
        val isSend = kind == RustGoatThreadCallKind.SEND
        val started = record.optJSONObject("started")
        val nodeId = record.text("peerNodeId") ?: result.text("peerNodeId")
        val isTaskThread = kind == RustGoatThreadCallKind.TASK && nodeId == null && !args.has("continueFrom")
        val threadId = record.text("threadId") ?: record.optJSONObject("thread")?.text("threadId") ?: record.text("childThreadId")
            ?: started?.text("childThreadId") ?: (if (isTaskThread) record.text("taskId") else null) ?: return null
        val askedHost = args.text("host") ?: args.optJSONObject("target")?.text("host")
        val host = if (isSend || nodeId != null) record.text("host") ?: result.text("host") ?: askedHost else null
        val ownTitle = record.text("title") ?: started?.text("title")
        fun sent(row: String, own: String) = if (!isSend) null else record.text(row) ?: record.text(own) ?: result.text(own)
        val botKind = sent("threadKind", "targetKind")
        val isOther = botKind != null && botKind != "bot"
        val botId = if (isOther) null else sent("botId", "targetBotId")
        val preview = (record.text("messagePreview") ?: result.text("messagePreview"))?.let(::oneLine)
            ?: (args.text("text") ?: args.text("message"))?.let { oneLine(it.replace(SECRET, "$1=[REDACTED]")) }
        val isPlaced = !item.outputOmitted
        val target = RustTurnThreadTarget(
            runId, threadId, if (isSend) null else if (count > 1) ownTitle else args.text("title") ?: ownTitle,
            if (isSend) RustTurnThreadCardVia.SEND else RustTurnThreadCardVia.LAUNCH, kind, kind == RustGoatThreadCallKind.TASK, host, nodeId,
            placed = isPlaced, sourceItemId = item.itemId.takeUnless { isPlaced }, targetBotId = botId,
            targetBotName = if (isOther) null else sent("botName", "targetBotName"), targetIsBot = !isOther && (botKind != null || botId != null),
            messagePreview = if (isSend) preview else null,
        )
        return Called(target, isPlaced && host == null && nodeId == null && askedHost == null, ownTitle)
    }

    private fun oneLine(text: String): String? {
        val line = text.map { if (it.isWhitespace() || it.isISOControl()) ' ' else it }.joinToString("").split(' ').filter { it.isNotEmpty() }.joinToString(" ")
        if (line.codePointCount(0, line.length) <= 160) return line.ifEmpty { null }
        return line.substring(0, line.offsetByCodePoints(0, 159)).trimEnd(' ', '\u200d') + "…"
    }

    private val RustTurnThreadTarget.namesMachine get() = host != null || nodeId != null

    private fun isSame(a: RustTurnThreadTarget, b: RustTurnThreadTarget): Boolean {
        if (a.runId != b.runId || a.threadId != b.threadId) return false
        if (a.placed && b.placed) {
            val isSameMachine = a.nodeId == b.nodeId && (a.nodeId != null || a.host == b.host)
            return isSameMachine || (a.via == RustTurnThreadCardVia.LAUNCH && b.via == RustTurnThreadCardVia.LAUNCH && a.namesMachine != b.namesMachine)
        }
        if (!a.placed && !b.placed) return a.nodeId == null || b.nodeId == null || a.nodeId == b.nodeId
        val placed = if (a.placed) a else b
        return placed.via == RustTurnThreadCardVia.LAUNCH || !placed.namesMachine
    }

    private fun merge(a: RustTurnThreadTarget, b: RustTurnThreadTarget): RustTurnThreadTarget {
        val by = if (a.placed && b.placed && !a.namesMachine) b else if (a.placed) a else b.takeIf { it.placed }
        return a.copy(
            title = a.title ?: b.title, via = minOf(a.via, b.via), callKind = a.callKind ?: b.callKind, isSubagent = a.isSubagent || b.isSubagent,
            host = if (by != null) by.host else a.host ?: b.host, nodeId = if (by != null) by.nodeId else a.nodeId ?: b.nodeId,
            placed = by != null, sourceItemId = if (by != null) null else a.sourceItemId ?: b.sourceItemId,
            targetBotId = a.targetBotId ?: b.targetBotId, targetBotName = a.targetBotName ?: b.targetBotName, targetIsBot = a.targetIsBot || b.targetIsBot,
            messagePreview = b.messagePreview ?: a.messagePreview, modelLabel = a.modelLabel ?: b.modelLabel, providerLabel = a.providerLabel ?: b.providerLabel,
        )
    }

    fun collect(entries: List<RustCrossThreadFeedEntry>): List<RustTurnThreadTarget> {
        val targets = ArrayList<RustTurnThreadTarget>()
        for (next in entries.filterIsInstance<RustCrossThreadFeedEntry.Item>().flatMap { read(it.item) }.map { it.target }) {
            if (next.runId.isEmpty()) continue
            val at = targets.indexOfFirst { isSame(it, next) }
            if (at < 0) targets += next else targets[at] = merge(targets[at], next)
        }
        val titles = FeedThreadTitlesStandIn(entries)
        return targets.map { it.copy(title = it.title ?: titles.titleOfCard(it)) }.groupBy { it.runId }.values.flatten()
    }
}

/** goat2-client-core composer_subagent/feed_thread_titles.rs for a JVM without the Rust library. */
internal class FeedThreadTitlesStandIn(entries: List<RustCrossThreadFeedEntry>) : RustFeedThreadTitles {
    /** host and nodeId are null for a place nobody named. isHere: this machine. */
    private data class Place(val host: String?, val nodeId: String?, val isHere: Boolean = false) {
        val isKnown get() = isHere || host != null || nodeId != null

        /** Null when it cannot be told. */
        fun isSame(other: Place): Boolean? = when {
            !isKnown || !other.isKnown -> null
            isHere || other.isHere -> isHere && other.isHere
            nodeId != null && other.nodeId != null -> nodeId == other.nodeId
            host != null && other.host != null -> host == other.host
            else -> null
        }
    }

    private class Named(val place: Place, val title: String, val isSenderLabel: Boolean)

    private val names = HashMap<String, MutableList<Named>>()

    private companion object {
        val REPORT = Regex("^\\s*\\[child thread (\\S+) \"(.*)\" finished: [^\\]\\n]+]")
    }

    init {
        for (entry in entries) when (entry) {
            is RustCrossThreadFeedEntry.Item -> TurnThreadsStandIn.read(entry.item).forEach { called ->
                val place = if (called.isHere) Place(null, null, isHere = true) else place(called.target.host, called.target.nodeId)
                add(called.target.threadId, called.target.title ?: called.recordedTitle, place, false)
            }
            is RustCrossThreadFeedEntry.HostMessage -> REPORT.find(entry.text)?.let { add(it.groupValues[1], it.groupValues[2], place(null, null), false) }
            is RustCrossThreadFeedEntry.Name -> entry.name.let { add(it.threadId, it.title, place(it.host, it.nodeId), it.isSenderLabel) }
        }
    }

    private fun place(host: String?, nodeId: String?) = Place(host?.trim()?.lowercase()?.ifEmpty { null }, nodeId?.trim()?.ifEmpty { null })

    private fun raw(threadId: String): Pair<String, String?> {
        val id = threadId.trim().substringAfter("::").trim()
        return decodeRemoteMachineThreadId(id)?.let { it.threadId to it.nodeId } ?: (id to null)
    }

    private fun add(threadId: String, title: String?, place: Place, isSenderLabel: Boolean) {
        val (id, node) = raw(threadId)
        val shown = title?.trim().orEmpty()
        if (id.isEmpty() || shown.isEmpty() || shown == id || shown == ThreadRemoteReportsParser.shortThreadIdLabel(id)) return
        names.getOrPut(id) { ArrayList(1) } += Named(if (place.isKnown) place else place(null, node), shown, isSenderLabel)
    }

    override fun titleOf(threadId: String, host: String?, nodeId: String?): String? = titleAt(threadId, place(host, nodeId))

    fun titleOfCard(card: RustTurnThreadTarget): String? {
        val place = place(card.host, card.nodeId)
        return titleAt(card.threadId, if (!place.isKnown && card.placed) Place(null, null, isHere = true) else place)
    }

    private fun titleAt(threadId: String, place: Place): String? {
        val (id, node) = raw(threadId)
        val asked = if (place.isKnown) place else place(null, node)
        val all = names[id] ?: return null
        val isMixed = all.any { a -> a.place.isSame(asked) == false || all.any { a.place.isSame(it.place) == false } }
        val fitting = all.filter { !isMixed || it.place.isSame(asked) == true }
        return (fitting.lastOrNull { !it.isSenderLabel } ?: fitting.lastOrNull())?.title
    }
}

package si.goat.mobile.features.threads.detail

import java.util.TreeMap
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LoggedQuotes
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** The part of a log line that says how an input was delivered or which branch a run belongs to. */
internal data class ThreadLogFact(
    val seq: Long,
    val type: String,
    val runId: String? = null,
    val inputIds: List<String> = emptyList(),
    val mode: String = "",
    val deliveredAs: String = "",
    val outcome: String = "",
    val activeHeadRunId: String? = null,
    val rewoundBeforeRunId: String? = null,
    val hasBranchState: Boolean = false,
    val activeRunId: String? = null,
    val steerInputIds: List<String> = emptyList(),
    val hasModelOverride: Boolean = false,
    val atMs: Long? = null,
    /** A person wrote this input. Reports of other agents and automations are not theirs to edit. */
    val isPerson: Boolean = false,
    /** The host accepted this input to start a turn, whatever mode it was sent in. */
    val startsRun: Boolean = false,
) {
    val inputId: String? get() = inputIds.firstOrNull()
}

/** How one input reached the agent (RN `queueTracker.ts:151-215`, `threadProjection.ts:1804-1809`). */
internal data class ThreadInputDelivery(
    val runId: String? = null,
    val intent: ThreadFeedInputIntent = ThreadFeedInputIntent.NORMAL,
    /** The log says so outright. A checkpoint only lists a run's inputs, so it does not take a steer's intent away. */
    val isExplicit: Boolean = true,
)

internal object ThreadLogFacts {
    private val TYPES = setOf(
        "thread.created", "checkpoint", "branch.switched", "input.accepted", "input.changed", "input.steering",
        "input.delivered", "run.started", "run.finished", ECHO,
    )

    /** The only finished item kept as a fact is a user message: some engines repeat the prompt in place of its input. */
    const val ECHO = "item.completed"

    fun isFactType(type: String): Boolean = type in TYPES

    fun of(line: JSONObject): ThreadLogFact? = parse(line)?.copy(atMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line))

    private fun parse(line: JSONObject): ThreadLogFact? {
        val type = line.text("type").lowercase()
        if (type !in TYPES) return null
        val seq = line.optLong("seq", 0L)
        val runId = line.text("runId").ifEmpty { null }
        val inputIds = listOf(line.text("inputId").ifEmpty { line.text("id") }).filter(String::isNotEmpty)
        return when (type) {
            "thread.created" -> if (seq > 0L) ThreadLogFact(seq, type) else null
            ECHO -> {
                val item = line.optJSONObject("item")?.takeIf { seq > 0L && it.text("type").lowercase() == "user_message" } ?: return null
                val id = item.text("id")
                val messageId = item.text("messageId").ifEmpty { id }
                ThreadLogFact(
                    seq, type, runId, listOf(messageId, id).filter(String::isNotEmpty).distinct(),
                    mode = if (parseWireInputIntent(item.text("inputIntent")).isSteer) "steer" else "",
                    isPerson = LiveGoatCoreClientItemParser.isHumanUserMessageItem(item, messageId, id, emptyMap()),
                )
            }
            "checkpoint" -> {
                val fold = line.optJSONObject("fold") ?: return null
                val branch = fold.optJSONObject("branchState")
                ThreadLogFact(
                    seq = seq, type = type, activeRunId = fold.text("activeRunId").ifEmpty { null },
                    inputIds = fold.optJSONArray("activeRunInputIds").strings(),
                    steerInputIds = fold.optJSONArray("pendingSteers").inputIds() + fold.optJSONArray("steeredInputs").inputIds(),
                    activeHeadRunId = branch?.text("activeHeadRunId")?.ifEmpty { null },
                    hasBranchState = branch != null,
                )
            }
            "branch.switched" -> ThreadLogFact(
                seq = seq, type = type,
                activeHeadRunId = line.text("activeHeadRunId").ifEmpty { null },
                rewoundBeforeRunId = line.text("rewoundBeforeRunId").ifEmpty { null },
            )
            "run.started" -> ThreadLogFact(seq, type, runId, line.optJSONArray("inputIds").strings())
            else -> ThreadLogFact(
                seq = seq, type = type, runId = runId, inputIds = inputIds,
                mode = line.text("mode").lowercase(),
                deliveredAs = line.text("as").ifEmpty { line.text("deliveredAs") }.lowercase(),
                outcome = line.text("outcome").lowercase(),
                hasModelOverride = line.optJSONObject("modelOverride") != null,
                isPerson = type == "input.accepted" && LiveGoatCoreClientItemParser.isHumanInputAccepted(line),
                startsRun = line.optBoolean("startsRun", false),
            )
        }
    }

    /** Runs that answer one message on another model. They take no steer: that reply runs alone. */
    fun modelOverrideRuns(facts: Collection<ThreadLogFact>, deliveries: Map<String, ThreadInputDelivery>): Set<String> =
        facts.filter { it.hasModelOverride }.mapNotNullTo(HashSet()) { fact -> fact.inputId?.let(deliveries::get)?.runId }

    /**
     * Each input's run and intent. A steer sent into a running turn is a steer from the moment the host accepts it
     * (RN `threadProjection.ts:1530-1546`). One the agent declined waits in the queue and starts a turn of its own, and
     * one sent in steer mode that the host accepted to start a turn (`startsRun`) never was a steer.
     */
    fun deliveries(facts: Collection<ThreadLogFact>): Map<String, ThreadInputDelivery> {
        val result = HashMap<String, ThreadInputDelivery>()
        val queuedFirst = HashSet<String>()
        var activeRun: String? = null
        fun steer(id: String, runId: String?) {
            val intent = if (id in queuedFirst) ThreadFeedInputIntent.PROMOTED_QUEUED_TO_STEER else ThreadFeedInputIntent.STEER
            result[id] = ThreadInputDelivery(runId ?: result[id]?.runId, intent)
        }
        for (fact in facts) {
            val id = fact.inputId
            when (fact.type) {
                "checkpoint" -> {
                    activeRun = fact.activeRunId
                    if (activeRun != null) {
                        fact.inputIds.forEach { result.putIfAbsent(it, ThreadInputDelivery(activeRun, isExplicit = false)) }
                        fact.steerInputIds.forEach { steer(it, activeRun) }
                    }
                }
                "input.accepted" -> if (id != null) {
                    if (fact.mode != "steer") queuedFirst.add(id) else if (activeRun != null && !fact.startsRun) steer(id, activeRun)
                }
                "input.changed" -> if (id != null && fact.mode.isNotEmpty()) {
                    if (fact.mode != "steer") result[id] = ThreadInputDelivery() else if (activeRun != null) steer(id, activeRun)
                }
                "input.steering" -> if (id != null) steer(id, fact.runId)
                "input.delivered" -> if (id != null) when (fact.outcome) {
                    "accepted" -> if (fact.deliveredAs == "steer") steer(id, fact.runId) else result[id] = ThreadInputDelivery(fact.runId)
                    "declined" -> result[id] = ThreadInputDelivery()
                }
                "run.started" -> {
                    activeRun = fact.runId
                    fact.inputIds.forEach { result[it] = ThreadInputDelivery(fact.runId) }
                }
                "run.finished" -> if (fact.runId == null || fact.runId == activeRun) activeRun = null
            }
        }
        return result
    }

    private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    private fun JSONArray?.strings(): List<String> =
        if (this == null) emptyList() else (0 until length()).map { optString(it, "").trim() }.filter(String::isNotEmpty)
    private fun JSONArray?.inputIds(): List<String> =
        if (this == null) emptyList() else (0 until length()).mapNotNull { index ->
            optJSONObject(index)?.let { it.text("inputId").ifEmpty { it.text("id") } }?.takeIf(String::isNotEmpty)
        }
}

/** What the log says about messages and requests that can be on another part of it than they are themselves. */
internal data class ThreadKnownOutcomes(
    /** Answers, for a request whose question loads later than its answer. */
    val resolutions: List<JSONObject> = emptyList(),
    val deliveries: Map<String, ThreadInputDelivery> = emptyMap(),
    /** Messages that were cancelled, dropped or refused and never reached the agent. */
    val withdrawnInputIds: Set<String> = emptySet(),
    val readAtMsByInputId: Map<String, Long> = emptyMap(),
)

/**
 * Delivery and branch facts of the threads that are open, joined across history pages and live lines. An older page can
 * hold a message whose delivery line was read earlier, on the page after it. Keyed by the thread id without its machine:
 * a page names the thread and never the machine the phone reached it through.
 */
internal object ThreadLogFactsStore {
    private class Entry {
        val facts = TreeMap<Long, ThreadLogFact>()
        var deliveries: Map<String, ThreadInputDelivery> = emptyMap()
        var branches: ThreadBranchProjection = ThreadBranchProjection.LINEAR
        var branchMessages: ThreadBranchMessages = ThreadBranchMessages.EMPTY
        /** Turns with finished work on the loaded pages. */
        val runsWithItems = HashSet<String>()
        var modelOverrideRuns: Set<String> = emptySet()
        val resolutions = LinkedHashMap<String, JSONObject>()
        val withdrawn = HashSet<String>()
        val sentAsMessage = HashSet<String>()
        val readAt = HashMap<String, Long>()
        val itemStarts = ConcurrentHashMap<String, ThreadItemStart>()
        var steerPlaces: Map<String, ThreadSteerPlace> = emptyMap()
        /** The log line each turn started on. */
        var runStarts: Map<String, Long> = emptyMap()

        fun projectBranches(): Boolean {
            val tree = ThreadBranchTree.read(facts.values, runsWithItems)
            val nextBranches = tree.projection()
            val nextMessages = tree.messages(deliveries)
            if (nextBranches == branches && nextMessages == branchMessages) return false
            branches = nextBranches
            branchMessages = nextMessages
            return true
        }

        fun noteOutcome(line: JSONObject) {
            fun id(json: JSONObject?, key: String) = json?.takeUnless { it.isNull(key) }?.optString(key)?.trim().orEmpty()
            val inputId = id(line, "inputId").ifEmpty { id(line, "id") }
            val outcome = id(line, "outcome").lowercase()
            fun read(inputIds: List<String>) {
                val at = LiveGoatCoreClientFeedParser.extractTimestampMs(line)?.takeIf { it > 0L } ?: return
                inputIds.filter(String::isNotEmpty).forEach { readAt.merge(it, at, ::minOf) }
            }
            when (id(line, "type").lowercase()) {
                "request.opened" -> CodeCellApprovals.record(id(line, "requestId"), line)
                "request.resolved" -> id(line, "requestId").takeIf(String::isNotEmpty)?.let { resolutions[it] = line }
                "input.cancelled", "input.dropped" -> withdrawn.add(inputId)
                "input.changed" -> if (line.optBoolean("cancelled", false)) withdrawn.add(inputId)
                "input.delivered" -> if (outcome == "refused") withdrawn.add(inputId) else if (outcome == "accepted") read(listOf(inputId))
                "input.steer_read" -> read(listOf(inputId))
                "run.started" -> line.optJSONArray("inputIds")?.let { ids -> read((0 until ids.length()).map { ids.optString(it).trim() }) }
                "item.completed" -> line.optJSONObject("item")?.let { item ->
                    if (id(item, "type") == "user_message") sentAsMessage += listOf(id(item, "messageId"), id(item, "id"))
                    noteStart(id(item, "id"), id(item, "startedAt"), shownAfterSeq = null)
                }
            }
        }

        /** The first word on an item stays, only what it left open is filled in. */
        fun noteStart(itemId: String, startedAtText: String, shownAfterSeq: Long?) {
            if (itemId.isEmpty()) return
            val startedAt = LiveGoatCoreClientProjections.parseRfc3339Ms(startedAtText)
            val known = itemStarts[itemId]
            if (known == null && startedAt == null && shownAfterSeq == null) return
            itemStarts[itemId] = ThreadItemStart(known?.startedAtMs ?: startedAt, known?.shownAfterSeq ?: shownAfterSeq)
        }
    }

    private val entries = ConcurrentHashMap<String, Entry>()
    private val threadByRunId = ConcurrentHashMap<String, String>()
    private val _version = MutableStateFlow(0L)

    /** Moves when a thread's branches change; a branch switch alone changes no feed item. */
    val version: StateFlow<Long> = _version.asStateFlow()

    /** Adds the facts in [lines] and returns every known delivery of that thread. */
    fun record(rawThreadId: String?, lines: Iterable<JSONObject>): Map<String, ThreadInputDelivery> {
        lines.forEach(AcceptedRequestIds::record)
        lines.forEach(LoggedQuotes::record)
        val fresh = lines.mapNotNull(ThreadLogFacts::of)
        val key = rawThreadId?.trim()?.ifEmpty { null } ?: fresh.firstNotNullOfOrNull { fact -> fact.runId?.let(threadByRunId::get) }
        if (key != null) entries.computeIfAbsent(key) { Entry() }.let { entry -> synchronized(entry) { lines.forEach(entry::noteOutcome) } }
        if (key == null || fresh.any { it.seq <= 0L }) return ThreadLogFacts.deliveries(fresh)
        val entry = entries.computeIfAbsent(key) { Entry() }
        return synchronized(entry) {
            var changed = lines.count { line ->
                line.optString("type").equals(ThreadLogFacts.ECHO, ignoreCase = true) &&
                    line.optString("runId").trim().let { it.isNotEmpty() && entry.runsWithItems.add(it) }
            } > 0
            if (!changed && fresh.isEmpty()) return entry.deliveries
            for (fact in fresh) {
                if (entry.facts.put(fact.seq, fact) != fact) changed = true
                fact.runId?.let { threadByRunId[it] = key }
            }
            if (changed) {
                entry.deliveries = ThreadLogFacts.deliveries(entry.facts.values)
                entry.modelOverrideRuns = ThreadLogFacts.modelOverrideRuns(entry.facts.values, entry.deliveries)
                entry.steerPlaces = ThreadSteerOrder.places(entry.facts.values)
                entry.runStarts = entry.facts.values.filter { it.type == "run.started" && it.runId != null }.associate { it.runId.orEmpty() to it.seq }
                if (entry.projectBranches()) _version.update { it + 1 }
            }
            entry.deliveries
        }
    }

    fun deliveriesFor(rawThreadId: String): Map<String, ThreadInputDelivery> =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.deliveries } }.orEmpty()

    fun outcomesFor(rawThreadId: String?): ThreadKnownOutcomes = entries[rawThreadId.orEmpty()]?.let { entry ->
        synchronized(entry) {
            ThreadKnownOutcomes(entry.resolutions.values.toList(), entry.deliveries, entry.withdrawn - entry.sentAsMessage, entry.readAt.toMap())
        }
    } ?: ThreadKnownOutcomes()

    /**
     * An item of the running turn showed while the phone held the log up to [afterSeq]. Only its first time counts, so
     * streamed text, which asks once per piece, stops at the first look.
     */
    fun noteShown(rawThreadId: String, itemId: String, startedAt: String?, afterSeq: Long) {
        if (startedAt.isNullOrBlank() && entries[rawThreadId]?.itemStarts?.get(itemId)?.shownAfterSeq != null) return
        val entry = entries.computeIfAbsent(rawThreadId) { Entry() }
        synchronized(entry) { entry.noteStart(itemId, startedAt.orEmpty(), afterSeq) }
    }

    /** [items], newest first, with each steer where it was sent. */
    fun arrangeSteers(rawThreadId: String, items: List<ThreadFeedItem>, activeRunId: String?): List<ThreadFeedItem> {
        val entry = entries[rawThreadId] ?: return items
        return synchronized(entry) { ThreadSteerOrder.arrange(items, entry.steerPlaces, entry.itemStarts, entry.runStarts, activeRunId) }
    }

    fun modelOverrideRunsFor(rawThreadId: String): Set<String> =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.modelOverrideRuns } }.orEmpty()

    fun branchesFor(rawThreadId: String): ThreadBranchProjection =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.branches } } ?: ThreadBranchProjection.LINEAR

    fun branchMessagesFor(rawThreadId: String): ThreadBranchMessages =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.branchMessages } } ?: ThreadBranchMessages.EMPTY

    fun remove(rawThreadId: String) {
        ThreadItemIds.forget(rawThreadId)
        if (entries.remove(rawThreadId) == null) return
        threadByRunId.values.removeAll { it == rawThreadId }
    }

    fun clearAllForTests() {
        ThreadItemIds.clearAllForTests()
        entries.clear()
        threadByRunId.clear()
    }

    /** The thread a `read_page` answer belongs to: its own id, or the one its turn items carry. */
    fun threadIdOf(root: JSONObject, lines: JSONArray): String? {
        val direct = listOf(root, root.optJSONObject("page")).firstNotNullOfOrNull { it?.optString("threadId", "")?.trim()?.ifEmpty { null } }
        if (direct != null) return direct
        for (index in 0 until lines.length()) {
            val line = lines.optJSONObject(index) ?: continue
            val id = line.optJSONObject("item")?.optString("threadId", "") ?: line.optJSONObject("card")?.optString("id", "")
            if (!id.isNullOrBlank()) return id.trim()
        }
        return null
    }
}

/** Gives a user message the run and intent its delivery lines name. Anything else is returned as it is. */
internal fun ThreadFeedItem.withDelivery(deliveries: Map<String, ThreadInputDelivery>): ThreadFeedItem {
    if (kind != ThreadMessageKind.USER) return this
    val delivery = deliveries[id] ?: return this
    val nextIntent = if (delivery.isExplicit || delivery.intent.isSteer || !intent.isSteer) delivery.intent else intent
    // A steer that goes back to the queue leaves the turn it was meant for and gets its own once that starts.
    val nextRun = delivery.runId ?: runId.takeUnless { intent.isSteer && !nextIntent.isSteer }
    return if (nextRun == runId && nextIntent == intent) this else copy(runId = nextRun, intent = nextIntent)
}

internal fun parseWireInputIntent(raw: String): ThreadFeedInputIntent = when (raw.trim().lowercase()) {
    "steer" -> ThreadFeedInputIntent.STEER
    "promoted_queued_to_steer" -> ThreadFeedInputIntent.PROMOTED_QUEUED_TO_STEER
    else -> ThreadFeedInputIntent.NORMAL
}

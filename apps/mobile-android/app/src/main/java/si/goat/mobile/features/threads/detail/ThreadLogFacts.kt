package si.goat.mobile.features.threads.detail

import java.util.TreeMap
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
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
        "checkpoint", "branch.switched", "input.accepted", "input.changed", "input.steering",
        "input.delivered", "run.started", "run.finished",
    )

    fun isFactType(type: String): Boolean = type in TYPES

    fun of(line: JSONObject): ThreadLogFact? {
        val type = line.text("type").lowercase()
        if (type !in TYPES) return null
        val seq = line.optLong("seq", 0L)
        val runId = line.text("runId").ifEmpty { null }
        val inputIds = listOf(line.text("inputId").ifEmpty { line.text("id") }).filter(String::isNotEmpty)
        return when (type) {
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
            )
        }
    }

    /** Runs that answer one message on another model. They take no steer: that reply runs alone. */
    fun modelOverrideRuns(facts: Collection<ThreadLogFact>, deliveries: Map<String, ThreadInputDelivery>): Set<String> =
        facts.filter { it.hasModelOverride }.mapNotNullTo(HashSet()) { fact -> fact.inputId?.let(deliveries::get)?.runId }

    /**
     * Each input's run and intent. A steer sent into a running turn is a steer from the moment the host accepts it
     * (RN `threadProjection.ts:1530-1546`). One the agent declined waits in the queue and starts a turn of its own.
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
                    if (fact.mode != "steer") queuedFirst.add(id) else if (activeRun != null) steer(id, activeRun)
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
        var modelOverrideRuns: Set<String> = emptySet()
        val resolutions = LinkedHashMap<String, JSONObject>()
    }

    private val entries = ConcurrentHashMap<String, Entry>()
    private val threadByRunId = ConcurrentHashMap<String, String>()
    private val _version = MutableStateFlow(0L)

    /** Moves when a thread's branches change; a branch switch alone changes no feed item. */
    val version: StateFlow<Long> = _version.asStateFlow()

    /** Adds the facts in [lines] and returns every known delivery of that thread. */
    fun record(rawThreadId: String?, lines: Iterable<JSONObject>): Map<String, ThreadInputDelivery> {
        lines.forEach(AcceptedRequestIds::record)
        val fresh = lines.mapNotNull(ThreadLogFacts::of)
        val key = rawThreadId?.trim()?.ifEmpty { null } ?: fresh.firstNotNullOfOrNull { fact -> fact.runId?.let(threadByRunId::get) }
        val resolved = lines.filter { it.optString("type") == "request.resolved" && !it.optString("requestId").isNullOrBlank() }
        if (key != null && resolved.isNotEmpty()) entries.computeIfAbsent(key) { Entry() }.let { entry ->
            synchronized(entry) { resolved.forEach { entry.resolutions[it.optString("requestId").trim()] = it } }
        }
        if (key == null || fresh.any { it.seq <= 0L }) return ThreadLogFacts.deliveries(fresh)
        if (fresh.isEmpty()) return deliveriesFor(key)
        val entry = entries.computeIfAbsent(key) { Entry() }
        return synchronized(entry) {
            var changed = false
            for (fact in fresh) {
                if (entry.facts.put(fact.seq, fact) != fact) changed = true
                fact.runId?.let { threadByRunId[it] = key }
            }
            if (changed) {
                entry.deliveries = ThreadLogFacts.deliveries(entry.facts.values)
                entry.modelOverrideRuns = ThreadLogFacts.modelOverrideRuns(entry.facts.values, entry.deliveries)
                val branches = ThreadBranchProjection.project(entry.facts.values)
                if (branches != entry.branches) {
                    entry.branches = branches
                    _version.update { it + 1 }
                }
            }
            entry.deliveries
        }
    }

    fun deliveriesFor(rawThreadId: String): Map<String, ThreadInputDelivery> =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.deliveries } }.orEmpty()

    /** The answers seen so far, for a request whose question loads later than its answer. */
    fun resolutionsFor(rawThreadId: String): List<JSONObject> =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.resolutions.values.toList() } }.orEmpty()

    fun modelOverrideRunsFor(rawThreadId: String): Set<String> =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.modelOverrideRuns } }.orEmpty()

    fun branchesFor(rawThreadId: String): ThreadBranchProjection =
        entries[rawThreadId]?.let { entry -> synchronized(entry) { entry.branches } } ?: ThreadBranchProjection.LINEAR

    fun remove(rawThreadId: String) {
        if (entries.remove(rawThreadId) == null) return
        threadByRunId.values.removeAll { it == rawThreadId }
    }

    fun clearAllForTests() {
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

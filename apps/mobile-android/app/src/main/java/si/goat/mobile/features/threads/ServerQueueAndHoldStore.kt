package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadHeldInputPreview

/**
 * Projected `ThreadCard.startHold` (`crates/goat2-contracts/src/card.rs:546-563,724`):
 * a queued start waiting behind an active native turn (`unowned_turn` or `restart_survivor`).
 */
data class ThreadStartHold(
    val runId: String,
    val reason: String,
    val nativeTurnId: String? = null,
)

/** Per-thread host-acknowledged queue & hold projection (`S1-P0-9`). */
data class ThreadServerQueueState(
    val queuedInputs: List<OutboxMessageItem> = emptyList(),
    val heldInputs: List<ThreadHeldInputPreview> = emptyList(),
    val startHold: ThreadStartHold? = null,
    val queueRevision: Long? = null,
)

/**
 * Thread-safe store projecting host-authoritative server `queuedInputs`, `heldInputs`,
 * `queueRevision`, and `ThreadCard.startHold` (`unowned_turn` / `restart_survivor`) across
 * `card_changed`, `read_page`, and live `thread_event` lines (`S1-P0-9`).
 */
internal object ServerQueueAndHoldStore {
    private val states = ConcurrentHashMap<String, MutableStateFlow<ThreadServerQueueState>>()
    private val holdByRunId = ConcurrentHashMap<String, ThreadStartHold>()

    fun observe(scopedThreadId: String): StateFlow<ThreadServerQueueState> =
        states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }.asStateFlow()

    fun current(scopedThreadId: String): ThreadServerQueueState =
        states[scopedThreadId]?.value ?: ThreadServerQueueState()

    fun serverQueuedFor(scopedThreadId: String): List<OutboxMessageItem> =
        current(scopedThreadId).queuedInputs

    fun startHoldFor(scopedThreadId: String): ThreadStartHold? =
        current(scopedThreadId).startHold

    fun queueRevisionFor(scopedThreadId: String): Long? =
        current(scopedThreadId).queueRevision

    fun startHoldByRunId(runId: String): ThreadStartHold? =
        runId.trim().takeIf { it.isNotEmpty() }?.let(holdByRunId::get)

    fun parseStartHold(card: JSONObject?): ThreadStartHold? {
        val holdObj = card?.optJSONObject("startHold") ?: return null
        val runId = holdObj.optNonNull("runId").trim()
        val reason = holdObj.optNonNull("reason").trim().ifEmpty { "unowned_turn" }
        val nativeTurnId = holdObj.optNonNull("nativeTurnId").trim().ifEmpty { null }
        if (runId.isEmpty() && nativeTurnId == null) return null
        return ThreadStartHold(runId = runId, reason = reason, nativeTurnId = nativeTurnId)
    }

    /** Records `ThreadCard.startHold`, `queueRevision`, and optional card `queuedInputs`. */
    fun recordCard(scopedThreadId: String, card: JSONObject): ThreadServerQueueState {
        val parsedHold = parseStartHold(card)
        val hasQueueRev = card.has("queueRevision") && !card.isNull("queueRevision")
        val queueRev = if (hasQueueRev) card.optLong("queueRevision", -1L).takeIf { it >= 0L } else null
        val cardQueued = card.optJSONArray("queuedInputs")?.let { parseQueuedArray(it, scopedThreadId) }
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        var updated = ThreadServerQueueState()
        flow.update { prev ->
            prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != parsedHold?.runId }?.let(holdByRunId::remove)
            if (parsedHold != null && parsedHold.runId.isNotEmpty()) {
                holdByRunId[parsedHold.runId] = parsedHold
            }
            updated = prev.copy(
                startHold = parsedHold,
                queueRevision = queueRev ?: prev.queueRevision,
                queuedInputs = cardQueued ?: prev.queuedInputs,
            )
            updated
        }
        return updated
    }

    /** Replays `read_page` JSON to hydrate server `queuedInputs`, `heldInputs`, `startHold`, and `queueRevision`. */
    fun recordPage(scopedThreadId: String, rawJson: String?): ThreadServerQueueState {
        if (rawJson.isNullOrBlank()) return current(scopedThreadId)
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return current(scopedThreadId)
        val pageObj = root.optJSONObject("page")
        val lines = root.optJSONArray("lines") ?: pageObj?.optJSONArray("lines") ?: return current(scopedThreadId)
        val queued = ArrayList<OutboxMessageItem>()
        val held = ArrayList<ThreadHeldInputPreview>()
        var sawCheckpointOrQueueEvent = false
        var startHold: ThreadStartHold? = current(scopedThreadId).startHold
        var sawCardInPage = false
        var queueRev: Long? = current(scopedThreadId).queueRevision

        for (i in 0 until lines.length()) {
            val line = lines.optJSONObject(i) ?: continue
            val tag = line.optNonNull("type").trim().lowercase()
            when (tag) {
                "checkpoint" -> {
                    sawCheckpointOrQueueEvent = true
                    line.optJSONObject("card")?.let { card ->
                        sawCardInPage = true
                        startHold = parseStartHold(card)
                        if (card.has("queueRevision") && !card.isNull("queueRevision")) {
                            card.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { queueRev = it }
                        }
                    }
                    line.optJSONObject("fold")?.let { fold ->
                        queued.clear()
                        held.clear()
                        fold.optJSONArray("queuedInputs")?.let { queued.addAll(parseQueuedArray(it, scopedThreadId)) }
                        fold.optJSONArray("heldInputs")?.let { held.addAll(parseHeldInputsArray(it)) }
                        if (fold.has("queueRevision") && !fold.isNull("queueRevision")) {
                            fold.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { queueRev = it }
                        }
                    }
                }
                else -> {
                    if (applyLineToMutableQueue(scopedThreadId, line, queued, held) { nextRev -> queueRev = nextRev }) {
                        sawCheckpointOrQueueEvent = true
                    }
                    if (tag == "run.started" || tag == "run.finished") {
                        val rid = line.optNonNull("runId").trim()
                        if (rid.isNotEmpty() && startHold?.runId == rid) {
                            startHold = null
                        }
                    }
                }
            }
        }
        if (!sawCheckpointOrQueueEvent && !sawCardInPage) return current(scopedThreadId)
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        var result = ThreadServerQueueState()
        flow.update { prev ->
            prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != startHold?.runId }?.let(holdByRunId::remove)
            if (startHold != null && startHold.runId.isNotEmpty()) {
                holdByRunId[startHold.runId] = startHold
            }
            result = prev.copy(
                queuedInputs = if (sawCheckpointOrQueueEvent) queued.toList() else prev.queuedInputs,
                heldInputs = if (sawCheckpointOrQueueEvent) held.toList() else prev.heldInputs,
                startHold = if (sawCardInPage) startHold else prev.startHold,
                queueRevision = queueRev,
            )
            result
        }
        return result
    }

    /** Applies a single live `thread_event` log line to the server queue & hold state. Returns true if queue changed. */
    fun applyLiveLine(scopedThreadId: String, line: JSONObject): Boolean {
        val tag = line.optNonNull("type").trim().lowercase()
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        var changed = false
        flow.update { prev ->
            val queued = prev.queuedInputs.toMutableList()
            val held = prev.heldInputs.toMutableList()
            var nextHold = prev.startHold
            var nextRev = prev.queueRevision
            when (tag) {
                "checkpoint" -> {
                    line.optJSONObject("card")?.let { card ->
                        nextHold = parseStartHold(card)
                        if (card.has("queueRevision") && !card.isNull("queueRevision")) {
                            card.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { nextRev = it }
                        }
                    }
                    line.optJSONObject("fold")?.let { fold ->
                        queued.clear()
                        held.clear()
                        fold.optJSONArray("queuedInputs")?.let { queued.addAll(parseQueuedArray(it, scopedThreadId)) }
                        fold.optJSONArray("heldInputs")?.let { held.addAll(parseHeldInputsArray(it)) }
                        if (fold.has("queueRevision") && !fold.isNull("queueRevision")) {
                            fold.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { nextRev = it }
                        }
                    }
                    changed = true
                }
                else -> {
                    if (applyLineToMutableQueue(scopedThreadId, line, queued, held) { nextRev = it }) {
                        changed = true
                    }
                    if (tag == "run.started" || tag == "run.finished") {
                        val rid = line.optNonNull("runId").trim()
                        if (rid.isNotEmpty() && nextHold?.runId == rid) {
                            nextHold = null
                            changed = true
                        }
                    }
                }
            }
            if (!changed) {
                prev
            } else {
                prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != nextHold?.runId }?.let(holdByRunId::remove)
                if (nextHold != null && nextHold.runId.isNotEmpty()) {
                    holdByRunId[nextHold.runId] = nextHold
                }
                prev.copy(
                    queuedInputs = queued.toList(),
                    heldInputs = held.toList(),
                    startHold = nextHold,
                    queueRevision = nextRev,
                )
            }
        }
        return changed
    }

    /** Removes a cancelled server-queued input ONLY after the host confirmed `cancel_queued` (or `not_found`). */
    fun removeServerQueuedInput(scopedThreadId: String, inputId: String) {
        val clean = inputId.trim()
        if (clean.isEmpty()) return
        states[scopedThreadId]?.update { prev ->
            val filtered = prev.queuedInputs.filterNot { it.id == clean }
            if (filtered.size == prev.queuedInputs.size) prev else prev.copy(queuedInputs = filtered)
        }
    }

    /** Merges host-acknowledged server-queued items with local offline `outbox-*` items without duplicates. */
    fun mergeOutbox(
        serverQueued: List<OutboxMessageItem>,
        localOutbox: List<OutboxMessageItem>,
    ): List<OutboxMessageItem> {
        if (serverQueued.isEmpty()) return localOutbox
        if (localOutbox.isEmpty()) return serverQueued
        val byId = LinkedHashMap<String, OutboxMessageItem>(serverQueued.size + localOutbox.size)
        serverQueued.forEach { byId[it.id] = it }
        localOutbox.forEach { byId.putIfAbsent(it.id, it) }
        return byId.values.toList()
    }

    fun remove(scopedThreadId: String) {
        states.remove(scopedThreadId)?.value?.startHold?.runId?.let(holdByRunId::remove)
    }

    fun clearEnvironment(environmentId: String) {
        val prefix = "$environmentId::"
        states.keys.filter { it.startsWith(prefix) }.forEach(::remove)
    }

    fun clearAllForTests() {
        states.clear()
        holdByRunId.clear()
    }

    private fun applyLineToMutableQueue(
        scopedThreadId: String,
        line: JSONObject,
        queued: MutableList<OutboxMessageItem>,
        held: MutableList<ThreadHeldInputPreview>,
        onRevision: (Long) -> Unit,
    ): Boolean {
        if (line.has("queueRevision") && !line.isNull("queueRevision")) {
            line.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let(onRevision)
        }
        val tag = line.optNonNull("type").trim().lowercase()
        val inputId = line.optNonNull("inputId").trim().ifEmpty { line.optNonNull("id").trim() }
        return when (tag) {
            "input.accepted" -> {
                if (inputId.isEmpty() || !ThreadControlCoordinator.isServerQueuedInputId(inputId)) return false
                val item = OutboxMessageItem(
                    id = inputId,
                    threadId = scopedThreadId,
                    text = line.optNonNull("text"),
                    status = OutboxStatus.QUEUED,
                    intent = mapWireIntent(line.optNonNull("mode")),
                )
                val idx = queued.indexOfFirst { it.id == inputId }
                if (idx >= 0) queued[idx] = item else queued.add(item)
                true
            }
            "input.changed" -> {
                if (inputId.isEmpty()) return false
                if (line.optBoolean("cancelled", false)) {
                    queued.removeAll { it.id == inputId }
                } else {
                    val idx = queued.indexOfFirst { it.id == inputId }
                    if (idx >= 0) {
                        val existing = queued[idx]
                        val newText = line.optNonNull("text").takeIf { line.has("text") && !line.isNull("text") } ?: existing.text
                        val newMode = line.optNonNull("mode").takeIf { it.isNotEmpty() }
                        queued[idx] = existing.copy(
                            text = newText,
                            intent = newMode?.let(::mapWireIntent) ?: existing.intent,
                        )
                        true
                    } else {
                        false
                    }
                }
            }
            "input.cancelled", "input.dropped" -> inputId.isNotEmpty() && queued.removeAll { it.id == inputId }
            "input.delivered" -> {
                if (inputId.isEmpty()) return false
                val outcome = line.optNonNull("outcome").trim().lowercase()
                if (outcome == "accepted" || outcome == "refused") {
                    queued.removeAll { it.id == inputId }
                } else {
                    false
                }
            }
            "input.reordered", "queue.reordered" -> {
                val idsArr = line.optJSONArray("inputIds") ?: return false
                val order = (0 until idsArr.length()).mapNotNull { idsArr.optString(it, "").trim().takeIf(String::isNotEmpty) }
                if (order.isEmpty()) return false
                val byId = queued.associateBy { it.id }
                val reordered = ArrayList<OutboxMessageItem>(queued.size)
                order.forEach { id -> byId[id]?.let(reordered::add) }
                queued.filterNot { it.id in order }.forEach(reordered::add)
                queued.clear()
                queued.addAll(reordered)
                true
            }
            "run.started" -> {
                val idsArr = line.optJSONArray("inputIds") ?: return false
                val startedIds = (0 until idsArr.length()).mapNotNullTo(HashSet()) {
                    idsArr.optString(it, "").trim().takeIf(String::isNotEmpty)
                }
                startedIds.isNotEmpty() && queued.removeAll { it.id in startedIds }
            }
            else -> false
        }
    }

    private fun parseQueuedArray(arr: JSONArray, scopedThreadId: String): List<OutboxMessageItem> =
        buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optNonNull("inputId").trim().ifEmpty { obj.optNonNull("id").trim() }
                if (id.isEmpty() || !ThreadControlCoordinator.isServerQueuedInputId(id)) continue
                add(
                    OutboxMessageItem(
                        id = id,
                        threadId = scopedThreadId,
                        text = obj.optNonNull("text"),
                        status = OutboxStatus.QUEUED,
                        intent = mapWireIntent(obj.optNonNull("mode")),
                    ),
                )
            }
        }

    private fun parseHeldInputsArray(arr: JSONArray): List<ThreadHeldInputPreview> = buildList {
        for (i in 0 until arr.length()) {
            val hold = arr.optJSONObject(i) ?: continue
            val inputs = hold.optJSONArray("inputs") ?: continue
            for (j in 0 until inputs.length()) {
                val item = inputs.optJSONObject(j) ?: continue
                val id = item.optNonNull("inputId").trim().ifEmpty { item.optNonNull("id").trim() }
                if (id.isEmpty()) continue
                add(
                    ThreadHeldInputPreview(
                        inputId = id,
                        text = item.optNonNull("text"),
                        mode = item.optNonNull("mode").ifBlank { "followup" },
                    ),
                )
            }
        }
    }

    private fun mapWireIntent(rawMode: String): ThreadFeedInputIntent = when (rawMode.trim().lowercase()) {
        "steer" -> ThreadFeedInputIntent.STEER
        "interrupt" -> ThreadFeedInputIntent.STEER
        else -> ThreadFeedInputIntent.NORMAL
    }

    private fun JSONObject.optNonNull(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}

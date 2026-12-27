package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.LoggedQuotes
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.QuotedWords
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadHeldInputPreview
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser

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
    val startingInputIds: Set<String> = emptySet(),
)

/**
 * Thread-safe store projecting host-authoritative server `queuedInputs`, `heldInputs`,
 * `queueRevision`, `startingInputIds`, and `ThreadCard.startHold` (`unowned_turn` / `restart_survivor`)
 * across `card_changed`, `read_page`, `thread_caught_up` fold, and live `thread_event` lines (`S1-P0-9`).
 */
internal object ServerQueueAndHoldStore {
    private val states = ConcurrentHashMap<String, MutableStateFlow<ThreadServerQueueState>>()
    private val threadLocks = ConcurrentHashMap<String, Any>()
    private val holdByRunId = ConcurrentHashMap<String, ThreadStartHold>()
    private val startingItemsByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, OutboxMessageItem>>()
    private val pendingSteersByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, OutboxMessageItem>>()
    private val lastAppliedQueueSeqByThread = ConcurrentHashMap<String, Long>()

    private fun lockFor(scopedThreadId: String): Any = threadLocks.computeIfAbsent(scopedThreadId) { Any() }

    private val QUEUE_EVENT_TAGS = setOf(
        "checkpoint",
        "input.accepted",
        "input.changed",
        "input.cancelled",
        "input.dropped",
        "input.delivered",
        "input.steering",
        "input.reordered",
        "queue.reordered",
        "run.started",
        "run.finished",
    )

    fun isQueueLifecycleTag(typeTag: String): Boolean = typeTag.trim().lowercase() in QUEUE_EVENT_TAGS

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
    fun recordCard(scopedThreadId: String, card: JSONObject): ThreadServerQueueState = synchronized(lockFor(scopedThreadId)) {
        val parsedHold = parseStartHold(card)
        val hasQueueRev = card.has("queueRevision") && !card.isNull("queueRevision")
        val queueRev = if (hasQueueRev) card.optLong("queueRevision", -1L).takeIf { it >= 0L } else null
        val cardQueued = card.optJSONArray("queuedInputs")?.let { parseQueuedArray(it, scopedThreadId) }
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        val prev = flow.value
        prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != parsedHold?.runId }?.let(holdByRunId::remove)
        if (parsedHold != null && parsedHold.runId.isNotEmpty()) {
            holdByRunId[parsedHold.runId] = parsedHold
        }
        val updated = prev.copy(
            startHold = parsedHold,
            queueRevision = queueRev ?: prev.queueRevision,
            queuedInputs = cardQueued ?: prev.queuedInputs,
        )
        flow.value = updated
        updated
    }

    /** Hydrates server queue/hold/startingInputIds from a `thread_caught_up` or checkpoint `fold` object. */
    fun recordFold(scopedThreadId: String, fold: JSONObject?): ThreadServerQueueState = synchronized(lockFor(scopedThreadId)) {
        if (fold == null) return@synchronized current(scopedThreadId)
        val parsedStarting = parseIdSet(fold.optJSONArray("startingInputIds"))
        val allQueued = fold.optJSONArray("queuedInputs")?.let { parseQueuedArray(it, scopedThreadId) } ?: emptyList()
        val startingMap = startingItemsByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }
        startingMap.clear()
        val visibleQueued = ArrayList<OutboxMessageItem>(allQueued.size)
        for (item in allQueued) {
            if (item.id in parsedStarting) startingMap[item.id] = item else visibleQueued.add(item)
        }
        val steerMap = pendingSteersByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }
        steerMap.clear()
        fold.optJSONArray("pendingSteers")?.let { parseQueuedArray(it, scopedThreadId) }?.forEach { steerMap[it.id] = it }
        val held = fold.optJSONArray("heldInputs")?.let { parseHeldInputsArray(it) } ?: emptyList()
        val foldRev = if (fold.has("queueRevision") && !fold.isNull("queueRevision")) {
            fold.optLong("queueRevision", -1L).takeIf { it >= 0L }
        } else {
            null
        }
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        val updated = flow.value.copy(
            queuedInputs = visibleQueued,
            heldInputs = held,
            queueRevision = foldRev ?: flow.value.queueRevision,
            startingInputIds = parsedStarting,
        )
        flow.value = updated
        updated
    }

    /** Replays `read_page` JSON to hydrate server `queuedInputs`, `heldInputs`, `startHold`, and `queueRevision`. */
    fun recordPage(scopedThreadId: String, rawJson: String?): ThreadServerQueueState = synchronized(lockFor(scopedThreadId)) {
        if (rawJson.isNullOrBlank()) return@synchronized current(scopedThreadId)
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return@synchronized current(scopedThreadId)
        val pageObj = root.optJSONObject("page")
        val lines = root.optJSONArray("lines") ?: pageObj?.optJSONArray("lines") ?: return@synchronized current(scopedThreadId)
        val queued = ArrayList<OutboxMessageItem>()
        val held = ArrayList<ThreadHeldInputPreview>()
        val startingIds = HashSet<String>()
        val startingItems = LinkedHashMap<String, OutboxMessageItem>()
        val pendingSteers = LinkedHashMap<String, OutboxMessageItem>()
        var sawCheckpointOrQueueEvent = false
        var startHold: ThreadStartHold? = current(scopedThreadId).startHold
        var sawCardInPage = false
        var queueRev: Long? = current(scopedThreadId).queueRevision
        var maxSeq = 0L

        for (i in 0 until lines.length()) {
            val line = lines.optJSONObject(i) ?: continue
            val seq = line.optLong("seq", 0L)
            if (seq > maxSeq) maxSeq = seq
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
                        startingIds.clear()
                        startingItems.clear()
                        pendingSteers.clear()
                        startingIds.addAll(parseIdSet(fold.optJSONArray("startingInputIds")))
                        fold.optJSONArray("queuedInputs")?.let { parseQueuedArray(it, scopedThreadId) }?.forEach { item ->
                            if (item.id in startingIds) startingItems[item.id] = item else queued.add(item)
                        }
                        fold.optJSONArray("pendingSteers")?.let { parseQueuedArray(it, scopedThreadId) }?.forEach {
                            pendingSteers[it.id] = it
                        }
                        fold.optJSONArray("heldInputs")?.let { held.addAll(parseHeldInputsArray(it)) }
                        if (fold.has("queueRevision") && !fold.isNull("queueRevision")) {
                            fold.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { queueRev = it }
                        }
                    }
                }
                else -> {
                    if (applyLineToMutableQueue(scopedThreadId, line, queued, held, startingIds, startingItems, pendingSteers) { nextRev -> queueRev = nextRev }) {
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
        if (!sawCheckpointOrQueueEvent && !sawCardInPage) return@synchronized current(scopedThreadId)
        if (maxSeq > 0L) lastAppliedQueueSeqByThread.merge(scopedThreadId, maxSeq, ::maxOf)
        if (sawCheckpointOrQueueEvent) {
            startingItemsByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }.apply { clear(); putAll(startingItems) }
            pendingSteersByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }.apply { clear(); putAll(pendingSteers) }
        }
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        val prev = flow.value
        prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != startHold?.runId }?.let(holdByRunId::remove)
        if (startHold != null && startHold.runId.isNotEmpty()) {
            holdByRunId[startHold.runId] = startHold
        }
        val result = prev.copy(
            queuedInputs = if (sawCheckpointOrQueueEvent) queued.toList() else prev.queuedInputs,
            heldInputs = if (sawCheckpointOrQueueEvent) held.toList() else prev.heldInputs,
            startHold = if (sawCardInPage) startHold else prev.startHold,
            queueRevision = queueRev,
            startingInputIds = if (sawCheckpointOrQueueEvent) startingIds.toSet() else prev.startingInputIds,
        )
        flow.value = result
        result
    }

    /** Applies a single live `thread_event` log line to the server queue & hold state. Returns true if queue changed. */
    fun applyLiveLine(scopedThreadId: String, line: JSONObject): Boolean = synchronized(lockFor(scopedThreadId)) {
        val tag = line.optNonNull("type").trim().lowercase()
        if (!isQueueLifecycleTag(tag)) return@synchronized false
        val seq = line.optLong("seq", 0L)
        if (seq > 0L) {
            val prevSeq = lastAppliedQueueSeqByThread[scopedThreadId] ?: 0L
            if (seq <= prevSeq) return@synchronized false
            lastAppliedQueueSeqByThread[scopedThreadId] = seq
        }
        val flow = states.getOrPut(scopedThreadId) { MutableStateFlow(ThreadServerQueueState()) }
        val prev = flow.value
        val queued = prev.queuedInputs.toMutableList()
        val held = prev.heldInputs.toMutableList()
        val startingIds = prev.startingInputIds.toMutableSet()
        val startingItems = startingItemsByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }
        val pendingSteers = pendingSteersByThread.computeIfAbsent(scopedThreadId) { ConcurrentHashMap() }
        var nextHold = prev.startHold
        var nextRev = prev.queueRevision
        var changed = false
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
                    startingIds.clear()
                    startingItems.clear()
                    pendingSteers.clear()
                    startingIds.addAll(parseIdSet(fold.optJSONArray("startingInputIds")))
                    fold.optJSONArray("queuedInputs")?.let { parseQueuedArray(it, scopedThreadId) }?.forEach { item ->
                        if (item.id in startingIds) startingItems[item.id] = item else queued.add(item)
                    }
                    fold.optJSONArray("pendingSteers")?.let { parseQueuedArray(it, scopedThreadId) }?.forEach {
                        pendingSteers[it.id] = it
                    }
                    fold.optJSONArray("heldInputs")?.let { held.addAll(parseHeldInputsArray(it)) }
                    if (fold.has("queueRevision") && !fold.isNull("queueRevision")) {
                        fold.optLong("queueRevision", -1L).takeIf { it >= 0L }?.let { nextRev = it }
                    }
                }
                changed = true
            }
            else -> {
                if (applyLineToMutableQueue(scopedThreadId, line, queued, held, startingIds, startingItems, pendingSteers) { nextRev = it }) {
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
        if (changed) {
            prev.startHold?.runId?.takeIf { it.isNotEmpty() && it != nextHold?.runId }?.let(holdByRunId::remove)
            if (nextHold != null && nextHold.runId.isNotEmpty()) {
                holdByRunId[nextHold.runId] = nextHold
            }
            flow.value = prev.copy(
                queuedInputs = queued.toList(),
                heldInputs = held.toList(),
                startHold = nextHold,
                queueRevision = nextRev,
                startingInputIds = startingIds.toSet(),
            )
        }
        changed
    }

    /** Removes a cancelled server-queued input ONLY after the host confirmed `cancel_queued` (or `not_found`). */
    fun removeServerQueuedInput(scopedThreadId: String, inputId: String) = synchronized(lockFor(scopedThreadId)) {
        val clean = inputId.trim()
        if (clean.isEmpty()) return@synchronized
        val flow = states[scopedThreadId] ?: return@synchronized
        val prev = flow.value
        val filtered = prev.queuedInputs.filterNot { it.id == clean }
        val nextStarting = prev.startingInputIds - clean
        startingItemsByThread[scopedThreadId]?.remove(clean)
        pendingSteersByThread[scopedThreadId]?.remove(clean)
        if (filtered.size != prev.queuedInputs.size || nextStarting.size != prev.startingInputIds.size) {
            flow.value = prev.copy(queuedInputs = filtered, startingInputIds = nextStarting)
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

    fun remove(scopedThreadId: String) = synchronized(lockFor(scopedThreadId)) {
        states.remove(scopedThreadId)?.value?.startHold?.runId?.let(holdByRunId::remove)
        startingItemsByThread.remove(scopedThreadId)
        pendingSteersByThread.remove(scopedThreadId)
        lastAppliedQueueSeqByThread.remove(scopedThreadId)
        threadLocks.remove(scopedThreadId)
    }

    fun clearEnvironment(environmentId: String) {
        val prefix = "$environmentId::"
        states.keys.filter { it.startsWith(prefix) }.forEach(::remove)
        lastAppliedQueueSeqByThread.keys.removeAll { it.startsWith(prefix) }
    }

    fun clearAllForTests() {
        states.clear()
        holdByRunId.clear()
        startingItemsByThread.clear()
        pendingSteersByThread.clear()
        lastAppliedQueueSeqByThread.clear()
        threadLocks.clear()
    }

    private fun applyLineToMutableQueue(
        scopedThreadId: String,
        line: JSONObject,
        queued: MutableList<OutboxMessageItem>,
        held: MutableList<ThreadHeldInputPreview>,
        startingIds: MutableSet<String>,
        startingItems: MutableMap<String, OutboxMessageItem>,
        pendingSteers: MutableMap<String, OutboxMessageItem>,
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
                val item = queuedItem(line, inputId, scopedThreadId)
                if (line.optBoolean("startsRun", false)) {
                    startingIds.add(inputId)
                    startingItems[inputId] = item
                    queued.removeAll { it.id == inputId }
                    true
                } else {
                    startingIds.remove(inputId)
                    startingItems.remove(inputId)
                    val idx = queued.indexOfFirst { it.id == inputId }
                    if (idx >= 0) queued[idx] = item else queued.add(item)
                    true
                }
            }
            "input.changed" -> {
                if (inputId.isEmpty()) return false
                if (line.optBoolean("cancelled", false)) {
                    val removedStart = startingIds.remove(inputId)
                    startingItems.remove(inputId)
                    val removedSteer = pendingSteers.remove(inputId) != null
                    queued.removeAll { it.id == inputId } || removedStart || removedSteer
                } else {
                    var mutated = false
                    if (line.has("startsRun") && !line.isNull("startsRun") && !line.optBoolean("startsRun", true)) {
                        val wasStarting = startingIds.remove(inputId)
                        val promoted = startingItems.remove(inputId)
                        if (wasStarting && queued.none { it.id == inputId }) {
                            val item = promoted ?: OutboxMessageItem(
                                id = inputId,
                                threadId = scopedThreadId,
                                text = line.optNonNull("text"),
                                status = OutboxStatus.QUEUED,
                                intent = mapWireIntent(line.optNonNull("mode")),
                            )
                            queued.add(item)
                            mutated = true
                        }
                    }
                    val idx = queued.indexOfFirst { it.id == inputId }
                    if (idx >= 0) {
                        val existing = queued[idx]
                        // An edit changes the words. The computer keeps a quote that has a field of its own.
                        val words = if (!line.has("text") || line.isNull("text")) QuotedWords(existing.text, existing.quote) else {
                            QuotedReplies.read(line.optNonNull("text"), existing.attachments.isNotEmpty(), existing.quote?.takeUnless { it.isWrittenInText })
                        }
                        val newMode = line.optNonNull("mode").takeIf { it.isNotEmpty() }
                        val updatedItem = existing.copy(
                            text = words.body,
                            // A message changed into a command keeps its quote for the next change. Its row does not draw it.
                            quote = words.quote ?: existing.quote?.takeUnless { it.isWrittenInText },
                            intent = newMode?.let(::mapWireIntent) ?: existing.intent,
                        )
                        queued[idx] = updatedItem
                        mutated = true
                        // Rust `reorder_queued` writes `input.changed` with 0-based `position: u32`.
                        if (line.has("position") && !line.isNull("position")) {
                            val rawPos = line.optInt("position", -1)
                            if (rawPos >= 0) {
                                val targetPos = rawPos.coerceIn(0, queued.lastIndex)
                                if (targetPos != idx) {
                                    queued.removeAt(idx)
                                    queued.add(targetPos, updatedItem)
                                }
                                mutated = true
                            }
                        }
                    }
                    mutated
                }
            }
            "input.steering" -> {
                if (inputId.isEmpty()) return false
                startingIds.remove(inputId)
                val fromStarting = startingItems.remove(inputId)
                val qIdx = queued.indexOfFirst { it.id == inputId }
                val moved = if (qIdx >= 0) queued.removeAt(qIdx) else fromStarting
                if (moved != null) {
                    pendingSteers[inputId] = moved
                    true
                } else {
                    false
                }
            }
            "input.cancelled", "input.dropped" -> {
                if (inputId.isEmpty()) return false
                val removedStart = startingIds.remove(inputId)
                startingItems.remove(inputId)
                val removedSteer = pendingSteers.remove(inputId) != null
                queued.removeAll { it.id == inputId } || removedStart || removedSteer
            }
            "input.delivered" -> {
                if (inputId.isEmpty()) return false
                val outcome = line.optNonNull("outcome").trim().lowercase()
                val deliveredAs = line.optNonNull("as").trim().lowercase()
                when (outcome) {
                    "accepted", "refused", "unknown" -> {
                        val removedStart = startingIds.remove(inputId)
                        startingItems.remove(inputId)
                        val removedSteer = pendingSteers.remove(inputId) != null
                        queued.removeAll { it.id == inputId } || removedStart || removedSteer
                    }
                    "declined" -> {
                        if (deliveredAs == "steer") {
                            val pending = pendingSteers.remove(inputId)
                            if (pending != null && queued.none { it.id == inputId }) {
                                queued.add(0, pending)
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    }
                    else -> false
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
                if (startedIds.isEmpty()) return false
                val removedStart = startingIds.removeAll(startedIds)
                startedIds.forEach { startingItems.remove(it); pendingSteers.remove(it) }
                queued.removeAll { it.id in startedIds } || removedStart
            }
            "run.finished" -> {
                if (pendingSteers.isEmpty()) false else { pendingSteers.clear(); true }
            }
            else -> false
        }
    }

    private fun parseIdSet(arr: JSONArray?): Set<String> {
        if (arr == null || arr.length() == 0) return emptySet()
        return buildSet(arr.length()) {
            for (i in 0 until arr.length()) {
                arr.optString(i, "").trim().takeIf(String::isNotEmpty)?.let(::add)
            }
        }
    }

    private fun queuedItem(input: JSONObject, id: String, scopedThreadId: String): OutboxMessageItem {
        val byPerson = LiveGoatCoreClientItemParser.isHumanInputAccepted(input)
        val attachments = ThreadRequestWireParser.parseMessageAttachments(input)
        val text = input.optNonNull("text")
        val words = if (byPerson) QuotedReplies.read(text, attachments.isNotEmpty(), QuotedReplies.of(input)) else QuotedWords(text, null)
        // The log line of this message can be on a page that is not loaded.
        words.quote?.takeUnless { it.isWrittenInText }?.let { LoggedQuotes.note(id, it) }
        return OutboxMessageItem(
            id = id,
            threadId = scopedThreadId,
            text = words.body,
            quote = words.quote,
            hostMessageId = id,
            attachments = attachments,
            status = OutboxStatus.QUEUED,
            intent = mapWireIntent(input.optNonNull("mode")),
            isInternalDelivery = !byPerson,
            delivery = if (byPerson) null else queuedDelivery(input, id),
            hasModelOverride = input.optJSONObject("modelOverride") != null,
        )
    }

    /** The feed item a queued child report or board wake becomes once it is delivered. */
    private fun queuedDelivery(input: JSONObject, id: String): ThreadFeedItem? {
        val line = JSONObject(input.toString()).put("type", "input.accepted").put("inputId", id)
        val sender = input.optJSONObject("source") ?: input.optJSONObject("from")
        val childId = sender?.takeIf { it.optNonNull("kind") == "child" }?.optNonNull("threadId").orEmpty()
        if (childId.isNotEmpty() && line.optNonNull("senderThreadId").isEmpty()) line.put("senderThreadId", childId)
        return LiveGoatCoreClientFeedParser.parseLogLine(line, 0)?.copy(id = id)
    }

    private fun parseQueuedArray(arr: JSONArray, scopedThreadId: String): List<OutboxMessageItem> =
        buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optNonNull("inputId").trim().ifEmpty { obj.optNonNull("id").trim() }
                if (id.isEmpty() || !ThreadControlCoordinator.isServerQueuedInputId(id)) continue
                add(queuedItem(obj, id, scopedThreadId))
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

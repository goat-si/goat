package si.goat.mobile.features.threads.list

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.isSubagentExcludedFromThreadsList

/** Sort keys of pinned threads, the same on every client (`packages/goat2-client/src/shared/threadSort.ts:236-343`). */
internal object PinOrderKeys {
    private const val DIGITS = "abcdefghijklmnopqrstuvwxyz"

    /** Starts a tier that sorts before every plain key. */
    private const val LEADING_TIER = "0"

    private fun isValid(key: String): Boolean {
        val digits = key.removePrefix(LEADING_TIER)
        // A trailing lowest digit would leave no room for a key right before this one.
        return digits.isNotEmpty() && digits.all { it in DIGITS } && digits.last() != DIGITS.first()
    }

    private fun midpoint(a: String, b: String): String {
        if (b.isNotEmpty()) {
            var same = 0
            while (same < b.length && (a.getOrNull(same) ?: DIGITS.first()) == b[same]) same++
            if (same > 0) return b.take(same) + midpoint(a.drop(same), b.drop(same))
        }
        val digitA = if (a.isEmpty()) 0 else DIGITS.indexOf(a.first())
        val digitB = if (b.isEmpty()) DIGITS.length else DIGITS.indexOf(b.first())
        // Rounds half up, as Math.round does.
        if (digitB - digitA > 1) return DIGITS[(digitA + digitB + 1) / 2].toString()
        if (b.length > 1) return b.take(1)
        return DIGITS[digitA] + midpoint(a.drop(1), "")
    }

    /** A key strictly between two neighbours; null for a bound means the start or the end. Null when the keys are unusable. */
    fun between(before: String?, after: String?): String? {
        val a = before.orEmpty()
        val b = after.orEmpty()
        if (a.isNotEmpty() && !isValid(a) || b.isNotEmpty() && !isValid(b) || b.isNotEmpty() && a >= b) return null
        if (b.startsWith(LEADING_TIER)) return LEADING_TIER + midpoint(a.removePrefix(LEADING_TIER), b.removePrefix(LEADING_TIER))
        if (a.startsWith(LEADING_TIER)) return LEADING_TIER + midpoint(a.removePrefix(LEADING_TIER), "")
        return midpoint(a, b)
    }

    fun spread(count: Int): List<String> {
        val base = DIGITS.length
        var width = 2
        var space = base * base
        while (space <= (count + 1) * 2) {
            width++
            space *= base
        }
        val step = space.toDouble() / (count + 1)
        return (1..count).map { index ->
            var value = Math.round(step * index).toInt()
            if (value % base == 0) value++
            buildString {
                repeat(width) {
                    append(DIGITS[value % base])
                    value /= base
                }
            }.reversed()
        }
    }

    /**
     * The keys to write so that [movedId] sits where [orderedIds] has it. One key between the new neighbours is enough.
     * Neighbours without usable keys get fresh ones. [keysById] has every pinned thread, also those not shown, whose
     * keys are left alone.
     */
    fun plan(movedId: String, orderedIds: List<String>, keysById: Map<String, String?>): List<Pair<String, String>> {
        val index = orderedIds.indexOf(movedId)
        if (index < 0) return emptyList()
        val shown = orderedIds.toSet()
        val reserved = keysById.filterKeys { it !in shown }.values.filterNotNull().toSet()
        val before = orderedIds.getOrNull(index - 1)?.let(keysById::get)
        val after = orderedIds.getOrNull(index + 1)?.let(keysById::get)
        if ((index == 0 || before != null) && (index == orderedIds.lastIndex || after != null)) {
            var key = between(before, after)
            while (key != null && key in reserved) key = between(key, after)
            if (key != null) return listOf(movedId to key)
        }
        val keys = spread(orderedIds.size + reserved.size).filter { it !in reserved }
        return orderedIds.zip(keys).filter { (id, key) -> keysById[id] != key }
    }
}

/** The order of pinned threads in the list: by key, then the newest first. */
internal fun pinnedThreadOrder(metadataByThreadId: Map<String, ThreadListItemMetadata>): Comparator<ThreadSummary> =
    compareBy<ThreadSummary> { metadataByThreadId[it.id]?.pinOrderKey ?: "\uFFFF" }
        .thenByDescending { resolvePinnedCreatedTimestampMs(it, metadataByThreadId[it.id]) }
        .thenBy { it.id }
        .thenBy { it.environmentId }

/**
 * What Move up and Move down of a pinned row plan from: the pinned rows as the list shows them (every shown machine),
 * the key of every pinned thread, also those the list does not show, and the threads this phone may write a key for.
 */
internal data class PinnedRowMove(
    val shown: List<ThreadSummary>,
    val keysById: Map<String, String?>,
    val movableIds: Set<String>,
)

/** The pinned rows of the list's [entries], in their order, for a move from the row menu. */
internal fun pinnedRowMove(
    entries: List<ThreadListV2Entry>,
    allThreads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    access: ThreadHostAccessSnapshot,
): PinnedRowMove {
    val shown = entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().filter { it.isPinned && !it.isSnoozed }.map { it.thread }
    return PinnedRowMove(
        shown = shown,
        keysById = allThreads.filter { it.isPinned }.associate { it.id to metadataByThreadId[it.id]?.pinOrderKey },
        movableIds = shown.filter { thread ->
            val metadata = metadataByThreadId[thread.id]
            metadata?.pinReorderSupported != false &&
                metadata?.withHostAccess(access.accessFor(thread.environmentId))?.canOperate != false
        }.mapTo(HashSet()) { it.id },
    )
}

/**
 * The keys to write so that [movedId] trades places with its shown neighbour, as the Arrange sheet plans a drag; null
 * when [movedId] is not a shown pinned row, empty when it is already at that end.
 */
internal fun planPinnedRowMove(movedId: String, up: Boolean, move: PinnedRowMove): List<Pair<String, String>>? {
    val ids = move.shown.map { it.id }
    val from = ids.indexOf(movedId)
    if (from < 0) return null
    val to = if (up) from - 1 else from + 1
    if (to !in ids.indices) return emptyList()
    val order = ids.toMutableList().apply { add(to, removeAt(from)) }
    return PinOrderKeys.plan(movedId, order, move.keysById)
}

/** A live host moves a pinned thread with `reorder_pinned_thread`, because pinning a pinned thread changes nothing there. */
internal suspend fun writePinOrderKey(client: ThreadsListActionsClient, thread: ThreadSummary, orderKey: String): CoreActionResult {
    val rpc = client as? LiveViewHostRpc ?: return client.pinThread(thread.id, orderKey)
    val params = JSONObject().put("threadId", rawThreadIdOf(thread.id)).put("orderKey", orderKey)
    return rpc.sendThreadCommand(thread.environmentId.ifBlank { null }, "reorder_pinned_thread", params)
}

/** The rows of the Arrange threads sheet. */
internal data class ArrangeThreadsRows(
    val pinned: List<ThreadSummary> = emptyList(),
    val unpinned: List<ThreadSummary> = emptyList(),
    /** The keys of every pinned thread, also the ones the sheet does not list. */
    val pinOrderKeys: Map<String, String?> = emptyMap(),
    val movableIds: Set<String> = emptySet(),
)

/**
 * The pinned threads of every machine in list order, and the threads that can be pinned (iOS `ArrangeThreadsModel`).
 * Threads relayed from another machine stay out (RN `ThreadArrangementSheet.tsx:198`), and snoozed ones and settled
 * unpinned ones are placed by their shelf. A settled pinned thread stays in Pinned, as the list shows it.
 */
internal fun arrangeThreadsRows(
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
    access: ThreadHostAccessSnapshot,
    bots: List<BotSummary>,
    nowEpochMs: Long,
    showBotThreads: Boolean = false,
): ArrangeThreadsRows {
    val hidden = threadsHiddenUnderBots(threads, metadataByThreadId, bots, showBotThreads, nowEpochMs)
    val listed = threads.filter { thread ->
        val metadata = metadataByThreadId[thread.id]
        !thread.isArchived && thread.id !in hidden && metadata?.isRemoteMachine != true && metadata?.isSideChat != true &&
            (showBotThreads || metadata?.isBotSession != true) && !isSubagentExcludedFromThreadsList(metadata) &&
            !isThreadSnoozed(thread, metadata, nowEpochMs) && (thread.isPinned || !isThreadSettled(thread, metadata))
    }
    fun canOperate(thread: ThreadSummary) =
        metadataByThreadId[thread.id]?.withHostAccess(access.accessFor(thread.environmentId))?.canOperate != false
    val pinned = listed.filter { it.isPinned }.sortedWith(pinnedThreadOrder(metadataByThreadId))
    return ArrangeThreadsRows(
        pinned = pinned,
        unpinned = listed.filter { thread ->
            val metadata = metadataByThreadId[thread.id]
            !thread.isPinned && !hasDisplayParent(metadata) && metadata?.pinningSupported != false && canOperate(thread)
        },
        pinOrderKeys = threads.filter { it.isPinned }.associate { it.id to metadataByThreadId[it.id]?.pinOrderKey },
        movableIds = pinned.filter { metadataByThreadId[it.id]?.pinReorderSupported != false && canOperate(it) }.mapTo(HashSet()) { it.id },
    )
}

internal data class ArrangeThreadsUiState(
    /** The order the person made, drawn until the host reports one of its own. */
    val pendingOrder: List<String>? = null,
    /** Keys this sheet wrote that the host may not have reported yet, so a second drag plans from them. */
    val writtenKeys: Map<String, String> = emptyMap(),
    val isBusy: Boolean = false,
    /** What the host answered to a move it did not take; empty when it gave no reason. */
    val failure: String? = null,
    /** The move would need the key of a thread this phone may only read, so nothing was sent. */
    val needsReadOnlyThread: Boolean = false,
) {
    fun ordered(pinned: List<ThreadSummary>): List<ThreadSummary> {
        val order = pendingOrder?.takeIf { it.toSet() == pinned.mapTo(HashSet()) { thread -> thread.id } } ?: return pinned
        val byId = pinned.associateBy { it.id }
        return order.mapNotNull(byId::get)
    }
}

/** The moves of the Arrange threads sheet. */
internal class ArrangeThreadsModel(
    private val client: ThreadsListActionsClient,
    private val scope: CoroutineScope,
    /** Called before a change is sent, so what the host sends back shows at once. */
    private val onChange: () -> Unit = {},
) {
    private val _state = MutableStateFlow(ArrangeThreadsUiState())
    val state: StateFlow<ArrangeThreadsUiState> = _state.asStateFlow()

    fun move(rows: ArrangeThreadsRows, from: Int, to: Int) {
        val shown = _state.value.ordered(rows.pinned)
        val moved = shown.getOrNull(from) ?: return
        val target = to.coerceIn(shown.indices)
        if (target == from || _state.value.isBusy || moved.id !in rows.movableIds) return
        val order = shown.map { it.id }.toMutableList().apply { add(target, removeAt(from)) }
        val threadsById = shown.associateBy { it.id }
        val writes = PinOrderKeys.plan(moved.id, order, rows.pinOrderKeys + _state.value.writtenKeys.filterKeys(rows.pinOrderKeys::containsKey))
        // A key this phone may not write would leave the order half made.
        if (writes.any { (id, _) -> id !in rows.movableIds }) {
            _state.update { it.copy(needsReadOnlyThread = true) }
            return
        }
        _state.update { it.copy(pendingOrder = order, isBusy = true, failure = null) }
        run {
            for ((id, key) in writes) {
                val thread = threadsById[id] ?: continue
                val result = writePinOrderKey(client, thread, key)
                if (result != CoreActionResult.Accepted) return@run result
                _state.update { it.copy(writtenKeys = it.writtenKeys + (id to key)) }
            }
            CoreActionResult.Accepted
        }
    }

    fun setPinned(thread: ThreadSummary, isPinned: Boolean) {
        if (_state.value.isBusy) return
        _state.update { it.copy(isBusy = true, failure = null) }
        run {
            val result = if (isPinned) client.pinThread(thread.id) else client.unpinThread(thread.id)
            if (result == CoreActionResult.Accepted) _state.update { it.copy(pendingOrder = null, writtenKeys = emptyMap()) }
            result
        }
    }

    /** The host reported a new order. While a move is being sent it may be a half-written one. */
    fun hostOrderChanged() = _state.update { if (it.isBusy) it else it.copy(pendingOrder = null, writtenKeys = emptyMap()) }

    fun dismissFailure() = _state.update { it.copy(failure = null, needsReadOnlyThread = false) }

    private fun run(change: suspend () -> CoreActionResult) {
        onChange()
        scope.launch {
            var failure: String? = ""
            try {
                failure = when (val result = change()) {
                    CoreActionResult.Accepted -> null
                    is CoreActionResult.QueuedOffline -> null
                    is CoreActionResult.Unavailable -> result.reason
                    is CoreActionResult.Rejected -> result.message
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                failure = error.message.orEmpty()
            } finally {
                _state.update {
                    if (failure == null) it.copy(isBusy = false)
                    else it.copy(isBusy = false, failure = failure, pendingOrder = null, writtenKeys = emptyMap())
                }
            }
        }
    }
}

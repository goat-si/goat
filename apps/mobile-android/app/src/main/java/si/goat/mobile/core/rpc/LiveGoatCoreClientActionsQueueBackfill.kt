package si.goat.mobile.core.rpc

import java.util.UUID
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadQueueOperationsClient

/** One pending queued input returned by `list_queued` / `hold_queue` (`ThreadQueueSnapshot`). */
data class QueuedTurnInput(
    val inputId: String,
    val text: String,
    val mode: String? = null,
    val createdAt: String? = null,
)

/** Host-authoritative queue snapshot matching `goat2_contracts::ThreadQueueSnapshot`. */
data class ThreadQueueSnapshot(
    val threadId: String,
    val queueRevision: Long,
    val held: Boolean,
    val queuedInputs: List<QueuedTurnInput>,
)

/** Decoded result of `ClientFrame::HistoryBackfill` / `HostFrame::HistoryBackfill`. */
data class HistoryBackfillResult(
    val threadId: String,
    val items: List<ThreadFeedItem>,
    val rawLineCount: Int,
    val minSeq: Long?,
    val maxSeq: Long?,
    val hasMore: Boolean,
    val nextBeforeSeq: Long?,
)

/**
 * Phone-allowed thread reparenting, queue hold/list, and bounded history backfill RPCs
 * (`set_thread_parent`, `hold_queue`, `list_queued`, `history_backfill`).
 *
 * Extracted from [LiveGoatCoreClientActions] to keep every Kotlin file strictly under 800 lines.
 */
internal class LiveGoatCoreClientActionsQueueBackfill(
    private val runtime: LiveGoatCoreClientRuntime,
) : ThreadQueueOperationsClient {
    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun resolveTarget(threadId: String): Triple<HostScopedThreadId, String?, JSONObject?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId.ifBlank { null })
        return Triple(scoped, transportEnv ?: envId.ifBlank { null }, machineRef)
    }

    /**
     * Move a thread subtree on its owning machine (`set_thread_parent`).
     * Passing `parentThreadId = null` emits explicit JSON `null` (`required_nullable`) to move the
     * thread to top level.
     */
    override suspend fun setThreadParent(
        threadId: String,
        parentThreadId: String?,
    ): CoreActionResult {
        val (scoped, transportEnv, machineRef) = resolveTarget(threadId)
        val rawTid = scoped.threadId.trim()
        if (rawTid.isEmpty()) {
            return CoreActionResult.Rejected("Thread ID is required.")
        }
        val cleanParent = parentThreadId?.trim()?.takeIf { it.isNotEmpty() }?.let { raw ->
            runtime.resolveScopedThreadId(raw).threadId.trim().takeIf { it.isNotEmpty() }
        }
        if (cleanParent != null && cleanParent == rawTid) {
            return CoreActionResult.Rejected("A thread cannot be moved under itself.")
        }
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("parentThreadId", cleanParent ?: JSONObject.NULL)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_SET_THREAD_PARENT, params, freshCid())) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) {
                CoreActionResult.Unavailable(res.message)
            } else {
                CoreActionResult.Rejected(res.message, reason = res.errorCode)
            }
        }
    }

    /** Read the current ordered input queue, hold flag, and monotonic `queueRevision` (`list_queued`). */
    override suspend fun listQueued(threadId: String): CoreValueResult<ThreadQueueSnapshot> {
        val (scoped, transportEnv, machineRef) = resolveTarget(threadId)
        val rawTid = scoped.threadId.trim()
        if (rawTid.isEmpty()) {
            return CoreValueResult.Failure("Thread ID is required for list_queued.", isUnavailable = false)
        }
        val params = JSONObject().apply {
            put("threadId", rawTid)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_LIST_QUEUED, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseQueueSnapshot(res.value, rawTid))
        }
    }

    /**
     * Hold (`held = true`) or release (`held = false`) a thread's input queue (`hold_queue`) with
     * optional optimistic compare-and-swap (`expectedQueueRevision`).
     */
    override suspend fun holdQueue(
        threadId: String,
        held: Boolean,
        expectedQueueRevision: Long?,
    ): CoreValueResult<ThreadQueueSnapshot> {
        val (scoped, transportEnv, machineRef) = resolveTarget(threadId)
        val rawTid = scoped.threadId.trim()
        if (rawTid.isEmpty()) {
            return CoreValueResult.Failure("Thread ID is required for hold_queue.", isUnavailable = false)
        }
        if (expectedQueueRevision != null && expectedQueueRevision < 0L) {
            return CoreValueResult.Failure("expectedQueueRevision must be non-negative.", isUnavailable = false)
        }
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("held", held)
            expectedQueueRevision?.let { put("expectedQueueRevision", it) }
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_HOLD_QUEUE, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(parseQueueSnapshot(res.value, rawTid))
        }
    }

    /**
     * On-demand bounded backfill for a `replayGap` range `[fromSeq, beforeSeq)` (`history_backfill`).
     * `ClientFrame::HistoryBackfill` carries no `clientRequestId`. Decodes returned log lines, merges
     * them into [LiveGoatCoreClientRuntime.threadFlows] in newest-first order via
     * [LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst] (topologically sorted by `seq`), and
     * updates `oldestLoadedSeqByThread`.
     *
     * Note: live `RpcMultiplexer` correlation requires `"history_backfill" => Some("history_backfill")`
     * in `crates/goat2-client-core/src/rpc/codec.rs` (outside `AND-20-20C` ownership); standalone
     * `HostFrame::HistoryBackfill` frames can also be routed directly via [ingestHistoryBackfillFrame].
     */
    suspend fun backfillHistory(
        threadId: String,
        fromSeq: Long,
        beforeSeq: Long,
        limit: Int = DEFAULT_BACKFILL_LIMIT,
        maxBytes: Int? = null,
    ): CoreValueResult<HistoryBackfillResult> {
        if (fromSeq < 1L) {
            return CoreValueResult.Failure("fromSeq must be at least 1.", isUnavailable = false)
        }
        if (beforeSeq <= fromSeq) {
            return CoreValueResult.Failure("beforeSeq must be greater than fromSeq.", isUnavailable = false)
        }
        if (maxBytes != null && maxBytes <= 0) {
            return CoreValueResult.Failure("maxBytes must be positive.", isUnavailable = false)
        }
        val (scoped, transportEnv, machineRef) = resolveTarget(threadId)
        val rawTid = scoped.threadId.trim()
        if (rawTid.isEmpty()) {
            return CoreValueResult.Failure("Thread ID is required for history_backfill.", isUnavailable = false)
        }
        val clampedLimit = limit.coerceIn(1, MAX_BACKFILL_LIMIT)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            put("fromSeq", fromSeq)
            put("beforeSeq", beforeSeq)
            put("limit", clampedLimit)
            maxBytes?.let { put("maxBytes", it) }
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_HISTORY_BACKFILL, params, clientRequestId = null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val parsed = parseAndMergeBackfill(scoped, root)
                CoreValueResult.Success(parsed)
            }
        }
    }

    /**
     * Ingest a standalone `HostFrame::HistoryBackfill` JSON frame delivered asynchronously over the
     * WebSocket, merging its decoded items into the matching thread flow.
     */
    fun ingestHistoryBackfillFrame(environmentId: String, frameJson: JSONObject): HistoryBackfillResult? {
        val rawTid = frameJson.optString("threadId").trim()
        if (rawTid.isEmpty()) return null
        val machineNode = frameJson.optJSONObject("machine")?.optString("nodeId")?.trim()?.takeIf { it.isNotEmpty() }
        val canonicalEnv = if (machineNode != null) {
            LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
                machineNode,
                runtime.frames.localNodeIdToEnvironmentIdSnapshot(),
            ) ?: machineNode
        } else {
            environmentId
        }
        val scoped = if (canonicalEnv.isNotBlank()) HostScopedThreadId(canonicalEnv, rawTid) else runtime.resolveScopedThreadId(rawTid)
        return parseAndMergeBackfill(scoped, frameJson)
    }

    private fun parseAndMergeBackfill(scoped: HostScopedThreadId, root: JSONObject): HistoryBackfillResult {
        val payload = root.optJSONObject("historyBackfill") ?: root
        val linesArr = payload.optJSONArray("lines") ?: JSONArray()
        var minSeq: Long? = null
        var maxSeq: Long? = null
        for (i in 0 until linesArr.length()) {
            val seq = linesArr.optJSONObject(i)?.optLong("seq", -1L) ?: -1L
            if (seq > 0L) {
                minSeq = if (minSeq == null) seq else minOf(minSeq, seq)
                maxSeq = if (maxSeq == null) seq else maxOf(maxSeq, seq)
            }
        }
        val page = LiveGoatCoreClientProjections.parseThreadPage(payload.toString())
        val effectiveMin = minSeq ?: page.minSeq.takeIf { it > 0L }
        val effectiveMax = maxSeq ?: page.maxSeq.takeIf { it > 0L }
        if (effectiveMin != null && effectiveMin > 0L) {
            runtime.recordOldestLoadedSeq(scoped.compositeId, effectiveMin)
        }
        if (effectiveMax != null && effectiveMax > 0L) {
            runtime.latestSeqByThread.merge(scoped.compositeId, effectiveMax, ::maxOf)
        }
        if (page.items.isNotEmpty()) {
            val flow = runtime.threadFlows[scoped.compositeId]
            flow?.update { current ->
                if (current == null) return@update null
                val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                    existingNewestFirst = current.items,
                    incomingChronological = page.items.withoutAskedAnew(scoped.threadId).asReversed(),
                )
                current.copy(items = merged)
            }
        }
        val nextBefore = if (payload.has("nextBeforeSeq") && !payload.isNull("nextBeforeSeq")) {
            payload.optLong("nextBeforeSeq", -1L).takeIf { it > 0L }
        } else {
            null
        }
        return HistoryBackfillResult(
            threadId = payload.optString("threadId").ifBlank { scoped.threadId },
            items = page.items,
            rawLineCount = linesArr.length(),
            minSeq = effectiveMin,
            maxSeq = effectiveMax,
            hasMore = payload.optBoolean("hasMore", false),
            nextBeforeSeq = nextBefore,
        )
    }

    private fun parseQueueSnapshot(rawJson: String, fallbackThreadId: String): ThreadQueueSnapshot {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val payload = root.optJSONObject("queueState") ?: root
        val arr = payload.optJSONArray("queuedInputs") ?: JSONArray()
        val inputs = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optString("inputId").ifBlank { obj.optString("id") }.trim()
                if (id.isEmpty()) continue
                add(
                    QueuedTurnInput(
                        inputId = id,
                        text = obj.optString("text"),
                        mode = if (obj.isNull("mode")) null else obj.optString("mode").takeIf { it.isNotBlank() },
                        createdAt = if (obj.isNull("createdAt")) null else obj.optString("createdAt").takeIf { it.isNotBlank() },
                    ),
                )
            }
        }
        return ThreadQueueSnapshot(
            threadId = payload.optString("threadId").ifBlank { fallbackThreadId },
            queueRevision = payload.optLong("queueRevision", 0L).coerceAtLeast(0L),
            held = payload.optBoolean("held", false),
            queuedInputs = inputs,
        )
    }

    companion object {
        const val METHOD_SET_THREAD_PARENT = "set_thread_parent"
        const val METHOD_LIST_QUEUED = "list_queued"
        const val METHOD_HOLD_QUEUE = "hold_queue"
        const val METHOD_HISTORY_BACKFILL = "history_backfill"
        const val DEFAULT_BACKFILL_LIMIT = 200
        const val MAX_BACKFILL_LIMIT = 500
    }
}

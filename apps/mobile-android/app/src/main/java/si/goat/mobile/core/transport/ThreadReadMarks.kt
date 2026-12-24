package si.goat.mobile.core.transport

import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.launched.ThreadReadRequest
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * Reads single threads: those of one machine with one `mark_read_many` where its host takes that, otherwise with one
 * `mark_read` each (web: packages/goat2-client/src/readMarks.ts).
 */
internal class ThreadReadMarks(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    /** The newest sequence the computer sent for a thread, or zero. */
    private val sequenceOf: (threadId: String) -> Long,
) {
    /** A thread with the sequence it is read up to, noted at the tap. */
    private class Mark(val id: String, val scopedId: String, val threadId: String, val sequence: Long)
    private data class Route(val transportEnv: String?, val machineNodeId: String?)

    /** Machines that refused the batch: they get single marks while the app runs. */
    private val unbatched: MutableSet<Route> = ConcurrentHashMap.newKeySet()

    /** [threads] with the sequence on screen, or zero when it is not known. */
    fun note(threads: Map<String, Long>): List<ThreadReadRequest> {
        val requests = ArrayList<ThreadReadRequest>()
        val machines = HashMap<Route, JSONObject?>()
        val batches = LinkedHashMap<Route, MutableList<Mark>>()
        for ((id, shown) in threads) {
            val sequence = if (shown > 0L) shown else sequenceOf(id)
            // A guess would hide news that nobody saw, or do nothing.
            if (sequence <= 0L) {
                requests += ThreadReadRequest(listOf(id)) { CoreActionResult.Unavailable(LiveLaunchedThreads.NOT_LOADED) }
                continue
            }
            val scoped = runtime.resolveScopedThreadId(id)
            val (transport, machine) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
            val route = Route(transport, machine?.optString("nodeId"))
            val mark = Mark(id, scoped.compositeId, scoped.threadId, sequence)
            if (takesBatches(route)) {
                machines[route] = machine
                batches.getOrPut(route) { ArrayList() } += mark
            } else {
                requests += request(route, machine, listOf(mark))
            }
        }
        for ((route, marks) in batches) requests += marks.chunked(MARK_READ_MANY_MAX).map { request(route, machines[route], it) }
        return requests
    }

    private fun request(route: Route, machine: JSONObject?, marks: List<Mark>) = ThreadReadRequest(marks.map { it.id }) { visitedAt ->
        val answers = sendBatch(route, machine, marks) ?: marks.map { sendOne(route, machine, it) }
        val (read, failed) = marks.zip(answers).partition { (_, answer) -> answer == CoreActionResult.Accepted }
        // A thread with newer activity than the person saw stays unread.
        val seen = read.map { (mark, _) -> mark }.filter { sequenceOf(it.id) <= it.sequence }
        if (seen.isNotEmpty()) runtime.frames.markThreadsVisitedLocally(seen.map { it.scopedId }, visitedAt)
        val last = failed.lastOrNull()?.second
        when {
            last == null -> CoreActionResult.Accepted
            read.isEmpty() -> last
            else -> last.onlyFor(failed.mapTo(HashSet()) { (mark, _) -> mark.id })
        }
    }

    private suspend fun sendOne(route: Route, machine: JSONObject?, mark: Mark): CoreActionResult {
        val params = JSONObject().put("threadId", mark.threadId).put("seq", mark.sequence).apply { machine?.let { put("machine", it) } }
        return actions.rpcToAction(route.transportEnv, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    private fun takesBatches(route: Route): Boolean {
        val hostEnv = route.transportEnv ?: runtime.activeEnvironmentId ?: return false
        return route !in unbatched && ThreadHostAccessStore.snapshot.value.byEnvironment[hostEnv]?.markReadMany == true
    }

    /** One answer per mark, or null when the batch is not taken there and single marks must be sent. */
    private suspend fun sendBatch(route: Route, machine: JSONObject?, marks: List<Mark>): List<CoreActionResult>? {
        if (marks.size < 2 || !takesBatches(route)) return null
        val entries = JSONArray().apply { marks.forEach { put(JSONObject().put("threadId", it.threadId).put("seq", it.sequence)) } }
        val params = JSONObject().put("entries", entries).apply { machine?.let { put("machine", it) } }
        val answer = runtime.performRoutedRpc(route.transportEnv, LiveGoatCoreClient.METHOD_MARK_READ_MANY, params, UUID.randomUUID().toString())
        if (answer is CoreValueResult.Failure) {
            if (answer.errorCode in BATCH_REFUSED) {
                unbatched += route
                return null
            }
            val failure = if (answer.isUnavailable) CoreActionResult.Unavailable(answer.message) else CoreActionResult.Rejected(answer.message, answer.errorCode)
            return marks.map { failure }
        }
        val value = runCatching { JSONObject((answer as CoreValueResult.Success<String>).value) }.getOrNull()
        // An answer without the per-thread result says nothing about any thread: never taken as marked.
        val failed = value?.optJSONObject("markReadMany")?.optJSONArray("failed")
            ?: return marks.map { CoreActionResult.Rejected(NO_RESULT, "unknown_outcome") }
        val reasons = (0 until failed.length()).mapNotNull(failed::optJSONObject).associate { it.optString("threadId") to it.optString("reason") }
        return marks.map { mark -> reasons[mark.threadId]?.let { CoreActionResult.Rejected(NOT_MARKED, it) } ?: CoreActionResult.Accepted }
    }

    private companion object {
        /** `MARK_READ_MANY_MAX` in crates/goat2-contracts/src/limits.rs. */
        const val MARK_READ_MANY_MAX = 500
        const val NOT_MARKED = "Some threads could not be marked as read."
        const val NO_RESULT = "The computer did not say which threads it marked. Try again."
        /**
         * The host or the machine does not take the batch at all, and marked nothing. The native client hands over a
         * refusal's code without its reason, so an older machine's remote_outdated arrives as failed_precondition.
         */
        val BATCH_REFUSED = setOf("failed_precondition", "remote_outdated", "invalid_request", "bad_frame", "remote_unsupported")
    }
}

/** This failure when it holds for [threadIds] only. */
private fun CoreActionResult.onlyFor(threadIds: Set<String>): CoreActionResult = when (this) {
    is CoreActionResult.Rejected -> copy(failedThreadIds = threadIds)
    is CoreActionResult.Unavailable -> CoreActionResult.Rejected(reason, failedThreadIds = threadIds)
    else -> this
}

/** One answer for [reads]. When only some threads failed, it names them. */
internal fun joinReads(reads: List<Pair<ThreadReadRequest, CoreActionResult>>): CoreActionResult {
    val last = reads.lastOrNull { (_, result) -> result != CoreActionResult.Accepted }?.second ?: return CoreActionResult.Accepted
    val failed = reads.flatMapTo(HashSet()) { (request, result) -> request.failedIds(result) }
    if (failed.size < reads.sumOf { (request, _) -> request.threadIds.size }) return last.onlyFor(failed)
    return if (last is CoreActionResult.Rejected) last.copy(failedThreadIds = null) else last
}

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
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/**
 * Sends read marks: the threads of one machine in one `mark_read_many` where its host takes that, otherwise one
 * `mark_read` each (web: packages/goat2-client/src/readMarks.ts).
 */
internal class ThreadReadMarks(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) {
    private class Mark(val id: String, val scopedId: String, val threadId: String, val seq: Long)
    private data class Route(val transportEnv: String?, val machineNodeId: String?)

    /** Machines that refused the batch: they get single marks while the app runs. */
    private val unbatched: MutableSet<Route> = ConcurrentHashMap.newKeySet()

    suspend fun send(threadIds: List<String>, visitedAtEpochMs: Long): CoreActionResult {
        val machines = HashMap<Route, JSONObject?>()
        val byRoute = LinkedHashMap<Route, MutableList<Mark>>()
        for (id in threadIds.distinct()) {
            val scoped = runtime.resolveScopedThreadId(id)
            val (transportEnv, machine) = runtime.resolveTransportAndMachine(targetEnvironmentId = scoped.environmentId.ifBlank { null })
            val route = Route(transportEnv, machine?.optString("nodeId"))
            machines[route] = machine
            byRoute.getOrPut(route) { ArrayList() } += Mark(id, scoped.compositeId, scoped.threadId, runtime.latestSeqForThread(scoped.compositeId))
        }
        val failures = LinkedHashMap<String, CoreActionResult>()
        for ((route, marks) in byRoute) {
            for (chunk in marks.chunked(MARK_READ_MANY_MAX)) {
                val answers = sendBatch(route, machines[route], chunk) ?: chunk.map { sendOne(route, machines[route], it) }
                val (marked, refused) = chunk.zip(answers).partition { (_, answer) -> answer == CoreActionResult.Accepted }
                refused.forEach { (mark, answer) -> failures[mark.id] = answer }
                if (marked.isNotEmpty()) runtime.frames.markThreadsVisitedLocally(marked.map { (mark, _) -> mark.scopedId }, visitedAtEpochMs)
            }
        }
        val last = failures.values.lastOrNull() ?: return CoreActionResult.Accepted
        if (failures.size == threadIds.distinct().size) return last
        return when (last) {
            is CoreActionResult.Rejected -> last.copy(failedThreadIds = failures.keys.toSet())
            is CoreActionResult.Unavailable -> CoreActionResult.Rejected(last.reason, failedThreadIds = failures.keys.toSet())
            else -> last
        }
    }

    private suspend fun sendOne(route: Route, machine: JSONObject?, mark: Mark): CoreActionResult {
        val params = JSONObject().put("threadId", mark.threadId).put("seq", mark.seq).apply { machine?.let { put("machine", it) } }
        return actions.rpcToAction(route.transportEnv, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    /** One answer per mark, or null when the batch is not taken there and single marks must be sent. */
    private suspend fun sendBatch(route: Route, machine: JSONObject?, marks: List<Mark>): List<CoreActionResult>? {
        if (marks.size < 2 || route in unbatched) return null
        val hostEnv = route.transportEnv ?: runtime.activeEnvironmentId ?: return null
        if (ThreadHostAccessStore.snapshot.value.byEnvironment[hostEnv]?.markReadMany != true) return null
        val entries = JSONArray().apply { marks.forEach { put(JSONObject().put("threadId", it.threadId).put("seq", it.seq)) } }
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

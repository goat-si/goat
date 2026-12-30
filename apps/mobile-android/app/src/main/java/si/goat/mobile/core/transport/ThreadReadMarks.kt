package si.goat.mobile.core.transport

import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustReadCommand
import si.goat.mobile.core.ffi.RustReadMark
import si.goat.mobile.core.ffi.RustReadRoute
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.launched.ThreadReadRequest
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** Reads single threads. One whose computer is away stays on this phone and goes out when it is back ([WaitingReads]). */
internal class ThreadReadMarks(private val runtime: LiveGoatCoreClientRuntime) {
    private val reads get() = runtime.waitingReads
    private val visits = ConcurrentHashMap<String, Long>()

    /** The newest sequence the computer sent for a thread, or zero. */
    private fun sequenceOf(scopedId: String): Long = runtime.latestSeqByThread[scopedId] ?: 0L

    /** [threads] with the sequence on screen, or zero when it is not known. */
    fun note(threads: Map<String, Long>): List<ThreadReadRequest> {
        val requests = ArrayList<ThreadReadRequest>()
        val marks = ArrayList<RustReadMark>()
        val names = HashMap<String, String>()
        for ((id, shown) in threads) {
            val scoped = runtime.resolveScopedThreadId(id)
            val sequence = if (shown > 0L) shown else sequenceOf(scoped.compositeId)
            val (host, machine) = route(scoped.environmentId)
            // A guess would hide news that nobody saw, or do nothing.
            if (sequence <= 0L || host == null) {
                requests += ThreadReadRequest(listOf(id)) { CoreActionResult.Unavailable(LiveLaunchedThreads.NOT_LOADED) }
                continue
            }
            // It would show as read here and never reach the other devices.
            if (machine != null && !reads.canForward(host)) {
                requests += ThreadReadRequest(listOf(id)) { CoreActionResult.Rejected(OLD_HOST) }
                continue
            }
            val route = RustReadRoute(host, machine?.optString("nodeId")?.ifEmpty { null })
            marks += RustReadMark(scoped.compositeId, route, machine?.optString("name")?.ifEmpty { null }, scoped.threadId, sequence)
            names[scoped.compositeId] = id
        }
        return if (marks.isEmpty()) requests else requests + keep(marks, names)
    }

    /** One read whose computer the caller knows. */
    suspend fun mark(mark: RustReadMark, visitedAtEpochMs: Long): CoreActionResult =
        if (mark.route.nodeId != null && !reads.canForward(mark.route.hostId)) CoreActionResult.Rejected(OLD_HOST)
        else keep(listOf(mark), mapOf(mark.key to mark.key)).send(visitedAtEpochMs)

    /** [names] are the caller's names by scoped id. */
    private fun keep(marks: List<RustReadMark>, names: Map<String, String>): ThreadReadRequest {
        val left = reads.note(marks)
        // Said hello, and its status is still on the way or never comes.
        for (host in marks.mapTo(HashSet()) { it.route.hostId }) {
            val socket = runtime.attachedSockets[host]?.socketId ?: continue
            if (runtime.firstCards.hasHello(host)) reads.readyUnlessKnown(host, socket, ThreadHostAccessStore.snapshot.value.byEnvironment[host]?.markReadMany == true)
        }
        // Goes out also when the screen closes before it asks for the answer.
        val sent = runtime.scope.async { send() }
        return ThreadReadRequest(names.values.toList()) { visitedAt ->
            names.keys.forEach { if (it in reads.sequences) visits[it] = visitedAt }
            val refused = sent.await() + left.associateWith { CoreActionResult.Rejected(NOT_MARKED) }
            val mine = refused.filterKeys { it in names }
            val last = mine.values.lastOrNull()
            if (last == null) CoreActionResult.Accepted else last.copy(failedThreadIds = mine.keys.mapNotNullTo(HashSet()) { names[it] })
        }
    }

    /** The paired host that carries a read, also while it is away, and the linked machine behind it. */
    private fun route(environmentId: String): Pair<String?, JSONObject?> {
        val (transport, machine) = runtime.resolveTransportAndMachine(environmentId.ifBlank { null })
        val isDirect = transport == null || machine != null || runtime.attachedSockets.containsKey(transport) ||
            runtime.allHostsProvider().any { it.environmentId == transport }
        val hub = if (isDirect) null else runtime.frames.remoteCardHub(environmentId)
        if (hub == null) return (transport ?: runtime.activeEnvironmentId) to machine
        val nodeId = runtime.frames.remoteCardWireNodeId(environmentId) ?: environmentId
        return hub.first to JSONObject().put("nodeId", nodeId).put("name", hub.second)
    }

    /** For news from a host. */
    fun resume() {
        runtime.scope.launch { send() }
    }

    /** Sends what can go out now. Gives the threads that were refused for good. */
    private suspend fun send(): Map<String, CoreActionResult.Rejected> = coroutineScope {
        val answers = Channel<Map<String, CoreActionResult.Rejected>>(Channel.UNLIMITED)
        val refused = HashMap<String, CoreActionResult.Rejected>()
        var onTheWay = 0
        while (true) {
            for (command in reads.next()) {
                onTheWay++
                launch { answers.send(send(command)) }
            }
            if (onTheWay == 0) break
            refused += answers.receive()
            onTheWay--
        }
        refused
    }

    private suspend fun send(command: RustReadCommand): Map<String, CoreActionResult.Rejected> {
        val answer = runtime.performRoutedRpc(command.hostId, command.method, JSONObject(command.paramsJson), UUID.randomUUID().toString())
        val failure = answer as? CoreValueResult.Failure
        val code = failure?.let { if (it.isUnavailable) null else it.errorCode ?: UNNAMED_REFUSAL }
        val outcome = reads.finish(command, (answer as? CoreValueResult.Success<String>)?.value, code, runtime.frames::isMachineOnline) { read ->
            // A thread with newer activity than the person saw stays unread.
            read.filter { sequenceOf(it.key) <= it.seq }.groupBy { visits.remove(it.key) ?: runtime.clockMs() }
                .forEach { (visitedAt, seen) -> runtime.frames.markThreadsVisitedLocally(seen.map { it.key }, visitedAt) }
        }
        val refusal = CoreActionResult.Rejected(failure?.message ?: if (outcome.read.isEmpty()) NO_RESULT else NOT_MARKED, failure?.errorCode)
        return outcome.refused.associate { visits.remove(it.key); it.key to refusal }
    }

    private companion object {
        const val NOT_MARKED = "Some threads could not be marked as read."
        const val NO_RESULT = "The computer did not say which threads it marked. Try again."
        const val OLD_HOST = "Update the paired GOAT 2 host to perform this action on threads running on another machine."
        const val UNNAMED_REFUSAL = "rejected"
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

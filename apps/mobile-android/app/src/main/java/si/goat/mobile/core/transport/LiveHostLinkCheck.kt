package si.goat.mobile.core.transport

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * The check behind a pull to refresh: asks each connected machine for its status and, when no answer comes back,
 * closes the dead socket and dials a new one without waiting for the retry pause. Same rules and time limits as
 * React Native's packages/client-runtime/src/connection/checkNow.ts.
 */
internal class LiveHostLinkCheck(
    private val rt: LiveGoatCoreClientRuntime,
    private val forgetPaths: () -> Unit = {
        DirectCoreUtilityUniFfi.penForgetPaths()
        DirectCoreUtilityUniFfi.penRetireTunnels()
    },
) {
    private val questions = ConcurrentHashMap<String, CompletableDeferred<Unit>>()
    private val questionSeq = AtomicLong()
    private val runningLock = Any()
    private var running: Deferred<CoreActionResult>? = null

    /** Every text frame of a current socket: the host's answer carries the question's subscription id. */
    fun onInboundText(rawJson: String) {
        if (questions.isEmpty()) return
        for ((subId, answer) in questions) if (rawJson.contains("\"$subId\"")) answer.complete(Unit)
    }

    /**
     * Verifies or replaces the links of the machine on screen and of the hub, then subscribes to the lists again.
     * A second call while one runs joins it. Ends within [CHECK_BUDGET_MS]; automatic retries go on after that.
     */
    suspend fun forceReconnectAndRefresh(reason: String): CoreActionResult {
        val check = synchronized(runningLock) {
            running?.takeIf { !it.isCompleted }
                ?: rt.scope.async(start = CoroutineStart.LAZY) { checkAll(reason) }.also { running = it }
        }
        return check.await()
    }

    private suspend fun checkAll(reason: String): CoreActionResult {
        val (required, others) = targets()
        if (required.isEmpty()) return CoreActionResult.Unavailable("No paired host is connected.")
        // A second computer that is asleep must not hold up or fail the refresh of the one on screen.
        others.forEach { id -> rt.scope.launch { withTimeoutOrNull(CHECK_BUDGET_MS) { check(id, reason) } } }
        val results = coroutineScope {
            required.map { id -> async { id to (withTimeoutOrNull(CHECK_BUDGET_MS) { check(id, reason) } ?: false) } }.awaitAll()
        }
        val failed = results.firstOrNull { !it.second }?.first ?: return CoreActionResult.Accepted
        return CoreActionResult.Unavailable("Could not connect to ${rt.hostLookup(failed)?.label ?: failed}.")
    }

    private fun targets(): Pair<List<String>, List<String>> {
        val paired = rt.allHostsProvider()
        val dialable = paired.map { it.environmentId }.filter(::isDialable)
        fun known(id: String?) = id?.takeIf { it in dialable || rt.attachedSockets.containsKey(it) }
        val active = rt.activeEnvironmentId
        val viewed = known(active) ?: known(rt.resolveRouteTarget(active)?.transportEnvironmentId)
        val required = listOfNotNull(viewed, known(rt.reconnect.currentHomeHostId())).distinct()
            .ifEmpty { (rt.attachedSockets.keys + dialable).take(1) }
        val direct = if (paired.size <= LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS) dialable else emptyList()
        return required to (rt.attachedSockets.keys + direct).distinct() - required.toSet()
    }

    private fun isDialable(id: String): Boolean =
        rt.hostLookup(id)?.isEnabled == true && !rt.reconnect.isRevoked(id) && !rt.reconnect.isUserDisconnected(id)

    private suspend fun check(id: String, reason: String): Boolean {
        val attached = rt.attachedSockets[id]
        if (attached != null && (!isDialable(id) || answers(attached))) {
            LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(rt, attached, replaceSubscriptions = true)
            return true
        }
        if (attached != null) {
            GoatCoreLog.w("Link check got no answer env=$id socket=${attached.socketId} reason=$reason; redialing")
            runCatching(forgetPaths)
        }
        redial(id, attached)
        while (!rt.attachedSockets.containsKey(id)) {
            val retrying = rt.hasPendingSocket(id) || rt.reconnect.hasPendingTimer(id)
            if (!retrying || rt.reconnect.isRetryBlocked(id)) return false
            delay(POLL_MS)
        }
        return true
    }

    private suspend fun answers(attached: LiveGoatCoreClientRuntime.AttachedSocket): Boolean {
        val id = attached.environmentId
        val subId = "link-check-$id-${questionSeq.incrementAndGet()}"
        val answer = CompletableDeferred<Unit>()
        questions[subId] = answer
        try {
            val question = JSONObject().put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS).put("subId", subId)
            if (!rt.sendFireAndForgetFrame(id, question)) return false
            withTimeoutOrNull(ANSWER_TIMEOUT_MS) {
                while (!answer.isCompleted && rt.attachedSockets[id] == attached) withTimeoutOrNull(POLL_MS) { answer.await() }
            }
            return (answer.isCompleted && rt.attachedSockets[id] == attached).also { if (it) rt.unsubscribeOnHost(id, subId) }
        } finally {
            questions.remove(subId)
        }
    }

    /** Dials now unless a newer socket or a dial that just began is already there. */
    private fun redial(id: String, dead: LiveGoatCoreClientRuntime.AttachedSocket?) = synchronized(rt.dialLock(id)) {
        val current = rt.attachedSockets[id]
        if (current != null && current != dead) return@synchronized
        if (current != null) LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(rt, id, "link_check_timeout")
        val dialedAt = rt.pendingSocketOpenedAtMs[id]
        if (dialedAt != null && rt.hasPendingSocket(id) && rt.clockMs() - dialedAt < FRESH_DIAL_MS) return@synchronized
        rt.reconnect.redialNow(id)
    }

    companion object {
        const val CHECK_BUDGET_MS: Long = 10_000L
        const val ANSWER_TIMEOUT_MS: Long = 5_000L
        private const val FRESH_DIAL_MS: Long = 5_000L
        private const val POLL_MS: Long = 100L
    }
}

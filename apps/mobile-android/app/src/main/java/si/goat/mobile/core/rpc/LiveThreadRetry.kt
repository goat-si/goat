package si.goat.mobile.core.rpc

import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.LiveFastRecovery
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadSyncStore

/**
 * Brings an open thread up to date by itself while somebody looks at it. A load that failed is asked for again after 1, 2, 4 and
 * then every 8 seconds, [MAX_ATTEMPTS] times at most, and from the start again over a new connection or when the app comes back.
 * After that the Retry button is left. A thread that goes on from its last line
 * is checked too: when the computer does not say in time that the replay is over, its newest page is read.
 */
internal class LiveThreadRetry(private val rt: LiveGoatCoreClientRuntime) {
    private class Waiting(var attempts: Int = 0, var timer: Job? = null)

    private val lock = Any()
    private val waiting = HashMap<String, Waiting>()
    /** Threads that go on over a new connection, by the socket whose replay did not end yet. */
    private val replaying = HashMap<String, String>()

    fun failed(scoped: HostScopedThreadId, problem: ThreadLoadProblem) {
        val key = scoped.compositeId
        if (problem !in RETRIED || !rt.reconnect.isForeground()) return forget(key)
        synchronized(lock) {
            val entry = waiting.getOrPut(key) { Waiting() }
            entry.timer?.cancel()
            // A computer that refuses was reached. Asking on and on changes little about what it says.
            if (entry.attempts >= if (problem == ThreadLoadProblem.HOST_ERROR) MAX_HOST_ERRORS else MAX_ATTEMPTS) return
            val pauseMs = (BASE_PAUSE_MS shl entry.attempts.coerceAtMost(MAX_SHIFT)).coerceAtMost(MAX_PAUSE_MS)
            entry.attempts += 1
            entry.timer = rt.scope.launch {
                delay(pauseMs)
                loadAgain(key)
            }
        }
    }

    fun forget(scopedId: String) { synchronized(lock) { waiting.remove(scopedId)?.timer?.cancel() } }

    fun onFrame(type: String, rawJson: String) {
        if (type != "thread_caught_up" || synchronized(lock) { replaying.isEmpty() }) return
        val frame = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val subId = frame.optString("subId")
        val threadId = frame.optString("threadId")
        synchronized(lock) {
            replaying.keys.removeAll { rt.threadSubIdsByScopedId[it]?.second == subId || HostScopedThreadId.parse(it, "").threadId == threadId }
        }
    }

    fun onConnected(attached: LiveGoatCoreClientRuntime.AttachedSocket) {
        val threads = shown().filter { rt.resolveTransportAndMachine(machineOf(it)).first == attached.environmentId }
        if (threads.isEmpty()) return
        for (key in threads) {
            forget(key)
            if (!rt.outboxSync.needsPage(key)) synchronized(lock) { replaying[key] = attached.socketId }
        }
        rt.scope.launch {
            // What the connection itself asks for goes first. This takes care of whatever it left out.
            delay(SETTLE_MS)
            if (rt.attachedSockets[attached.environmentId] != attached) return@launch
            threads.forEach(::loadAgain)
            delay(LiveFastRecovery.SLOW_MS - SETTLE_MS)
            for (key in threads) {
                val isSilent = synchronized(lock) { replaying[key] == attached.socketId && replaying.remove(key) != null }
                if (!isSilent || rt.attachedSockets[attached.environmentId] != attached || !mayLoad(key)) continue
                rt.fastRecovery.probeIfSlow(attached.environmentId)
                val scoped = HostScopedThreadId.parse(key, "")
                ThreadSyncStore.launchTracked(rt.scope, key) { rt.outboxSync.openLoader.confirm(scoped) }
            }
        }
    }

    fun setForeground(active: Boolean) {
        val keys = synchronized(lock) {
            waiting.values.forEach { it.timer?.cancel() }
            waiting.clear()
            if (!active) replaying.clear()
        }.let { if (active) shown() else emptyList() }
        keys.forEach(::loadAgain)
    }

    private fun loadAgain(scopedId: String) {
        if (!mayLoad(scopedId) || !rt.outboxSync.needsPage(scopedId) || ThreadSyncStore.isSyncing(scopedId)) return
        rt.ensureThreadSubscribed(HostScopedThreadId.parse(scopedId, ""), loadInitialPage = true)
    }

    private fun mayLoad(scopedId: String): Boolean =
        rt.reconnect.isForeground() && isShown(scopedId) && rt.isConnected(machineOf(scopedId))

    private fun shown(): List<String> = rt.screenThreads.keys.filter(::isShown)

    /** A bot chat loads its own pages. See LiveGoatBotThreadPages. */
    private fun isShown(scopedId: String): Boolean {
        if (rt.screenThreads[scopedId] != true) return false
        val scoped = HostScopedThreadId.parse(scopedId, "")
        return (rt.threadFlows[scopedId]?.subscriptionCount?.value ?: 0) > 0 || rt.activeThreadIdsByEnv[scoped.environmentId] == scoped.threadId
    }

    private fun machineOf(scopedId: String): String = HostScopedThreadId.parse(scopedId, "").environmentId

    private companion object {
        const val BASE_PAUSE_MS = 1_000L
        const val MAX_PAUSE_MS = 8_000L
        const val MAX_SHIFT = 3
        const val MAX_ATTEMPTS = 20
        const val MAX_HOST_ERRORS = 4
        const val SETTLE_MS = 100L
        val RETRIED = setOf(ThreadLoadProblem.NO_ANSWER, ThreadLoadProblem.CONNECTION_LOST, ThreadLoadProblem.HOST_ERROR)
    }
}

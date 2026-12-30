package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.GoatCoreLog

/**
 * The connection for an answer that the person gives from a notification. A socket that stayed open in the background can be dead
 * without anybody knowing, so the computer first has to answer a question that changes nothing. If it does not, that one socket is
 * replaced once. The answer itself is sent once: nobody knows what became of one that got no reply.
 */
internal class LiveAnswerConnection(
    private val rt: LiveGoatCoreClientRuntime,
    private val dial: (String) -> Unit,
) {
    private val checks = ConcurrentHashMap<String, Mutex>()
    private val running = ConcurrentHashMap<String, Int>()

    /** Connects first, for [timeoutMs] at most. Then [answer] itself says what is wrong. */
    suspend fun <T> whileConnected(environmentId: String, timeoutMs: Long, answer: suspend () -> T): T {
        var isCounted = false
        fun count() {
            running.merge(environmentId, 1, Int::plus)
            isCounted = true
        }
        try {
            withTimeoutOrNull(timeoutMs) {
                checks.computeIfAbsent(environmentId) { Mutex() }.withLock {
                    connect(environmentId)
                    count() // Before the next check begins, which must not close the socket under this answer.
                }
            }
            if (!isCounted) count()
            return answer()
        } finally {
            if (isCounted) running.computeIfPresent(environmentId) { _, count -> (count - 1).takeIf { it > 0 } }
        }
    }

    private suspend fun connect(environmentId: String) {
        val open = rt.attachedSockets[environmentId]
        if (open != null) {
            if (rt.fastRecovery.answers(open) { CHECK_MS }) return
            // An upload would be lost with its socket, and so would another answer.
            if (running.containsKey(environmentId) || rt.fastRecovery.isSending(environmentId)) return
            giveUp(open)
        }
        if (!rt.isConnected(environmentId)) dial(environmentId)
        rt.fastRecovery.connections.first { rt.isConnected(environmentId) }
    }

    private fun giveUp(dead: LiveGoatCoreClientRuntime.AttachedSocket) {
        val id = dead.environmentId
        if (rt.attachedSockets[id] != dead) return
        rt.fastRecovery.forgetOldPaths()
        synchronized(rt.dialLock(id)) {
            if (rt.attachedSockets[id] != dead) return
            GoatCoreLog.w("Replacing a silent connection env=$id socket=${dead.socketId} before an answer")
            LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(rt, id, "answer_check_timeout", keepsSecond = true)
        }
    }

    internal companion object {
        /** The part of the time to connect that an open socket gets to prove itself. */
        const val CHECK_MS: Long = 3_000L
    }
}

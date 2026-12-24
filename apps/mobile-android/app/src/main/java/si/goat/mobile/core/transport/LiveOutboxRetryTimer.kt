package si.goat.mobile.core.transport

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import java.util.concurrent.ConcurrentHashMap

/**
 * Sends a deferred message again on the same connection once Rust's outbox says it is due. Without it a message that
 * failed for a moment waited for the next reconnect or the next message to that machine.
 */
internal class LiveOutboxRetryTimer(private val rt: LiveGoatCoreClientRuntime) {
    private val timers = ConcurrentHashMap<String, Job>()

    /** Called after every delivery round; replaces the machine's earlier timer. */
    fun arm(attached: LiveGoatCoreClientRuntime.AttachedSocket) {
        val id = attached.environmentId
        val deadline = runCatching { rt.bridge.nextOutboxRetryDeadlineMs(id) }.getOrNull()
        if (deadline == null) {
            timers.remove(id)?.cancel()
            return
        }
        val timer = rt.scope.launch(start = CoroutineStart.LAZY) {
            delay((deadline - rt.clockMs()).coerceAtLeast(MIN_WAIT_MS))
            timers.remove(id)
            if (rt.attachedSockets[id] == attached) rt.dispatchReadyOutbox(attached, null, null)
        }
        timers.put(id, timer)?.cancel()
        timer.start()
    }

    private companion object {
        const val MIN_WAIT_MS = 1_000L
    }
}

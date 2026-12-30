package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/**
 * Closes the connections of the computers whose alerts come by push once the app was in the background for [DELAY_MS]. An open
 * one is asked for an answer several times a minute, which keeps the radio awake.
 *
 * A computer without a confirmed push registration of this phone keeps its connection: its alerts have no other way. One that was
 * closed is opened again when its registration no longer holds, for example because Google gave the phone a new token.
 */
internal class BackgroundSocketClose(
    private val scope: CoroutineScope,
    /** The computers whose push relay took the token that this phone has now. */
    private val pushRegistered: Flow<Set<String>>,
    /** Changes with every connection that opens. One can also open in the background. */
    private val connections: Flow<Any>,
    private val openConnections: () -> List<String>,
    /** An older computer sends no phone alerts. The app makes them itself from what comes over the connection. */
    private val sendsPhoneAlerts: (String) -> Boolean,
    /** An upload that loses its connection is lost, and nobody learns what became of a request. */
    private val isBusy: (String) -> Boolean,
    private val close: (String) -> Unit,
    private val reopen: (String) -> Unit,
) {
    private var job: Job? = null
    private val closed: MutableSet<String> = ConcurrentHashMap.newKeySet()
    /** How many answers need the connection of a computer now. */
    private val held = ConcurrentHashMap<String, Int>()

    @Synchronized
    fun onBackground() {
        job?.cancel()
        job = scope.launch {
            combine(pushRegistered, connections) { registered, _ -> registered }.collectLatest(::settle)
        }
    }

    @Synchronized
    fun onForeground() {
        job?.cancel()
        job = null
        closed.clear()
    }

    /** The connection of [environmentId] stays open while [block] runs. */
    suspend fun <T> holding(environmentId: String, block: suspend () -> T): T {
        held.merge(environmentId, 1, Int::plus)
        try {
            return block()
        } finally {
            held.computeIfPresent(environmentId) { _, count -> if (count > 1) count - 1 else null }
        }
    }

    private suspend fun settle(registered: Set<String>) {
        var pauseMs = DELAY_MS
        while (true) {
            closed.removeAll(openConnections().toSet())
            val unreachable = closed.filterNot(registered::contains)
            unreachable.forEach(reopen)
            delay(pauseMs)
            val busy = openConnections().filter { it in registered && sendsPhoneAlerts(it) }.filterNot(::closeUnlessNeeded)
            if (unreachable.isEmpty() && busy.isEmpty()) return
            // The network can be away for long. A connection that opens starts this again.
            pauseMs = if (unreachable.isEmpty()) DELAY_MS else (pauseMs * 2).coerceAtMost(MAX_REOPEN_PAUSE_MS)
        }
    }

    private fun closeUnlessNeeded(environmentId: String): Boolean {
        var isClosed = false
        // An answer that begins now waits here, and then connects again.
        held.compute(environmentId) { _, count ->
            if (count == null && !isBusy(environmentId)) {
                closed += environmentId
                close(environmentId)
                isClosed = true
            }
            count
        }
        return isClosed
    }

    companion object {
        /** As long as iOS waits, and the Rust supervisor (DIRECT_SOCKET_BACKGROUND_CLOSE_MS). */
        const val DELAY_MS: Long = 30_000L
        private const val MAX_REOPEN_PAUSE_MS: Long = 15 * 60_000L
    }
}

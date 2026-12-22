package si.goat.mobile.features.devtools.terminal

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Keys typed while a terminal reconnects, in order. They reach the shell once it is back (iOS reconnectingInputs). */
internal class TerminalReconnectBuffer(private val limitBytes: Int = LIMIT_BYTES) {
    private val inputs = mutableMapOf<String, ArrayDeque<String>>()

    fun count(sessionId: String): Int = inputs[sessionId]?.size ?: 0

    fun counts(): Map<String, Int> = inputs.mapValues { it.value.size }

    /** False when the terminal's buffer is full; [input] is then not kept. */
    fun add(sessionId: String, input: String): Boolean {
        val held = inputs[sessionId]
        val size = held.orEmpty().sumOf { it.toByteArray().size }
        if (size + input.toByteArray().size > limitBytes) return false
        inputs.getOrPut(sessionId) { ArrayDeque() }.addLast(input)
        return true
    }

    /** Puts back what was on its way when the connection dropped, ahead of anything typed since. */
    fun putBack(sessionId: String, unsent: List<String>) {
        if (unsent.isNotEmpty()) inputs.getOrPut(sessionId) { ArrayDeque() }.addAll(0, unsent)
    }

    fun take(sessionId: String): List<String> = inputs.remove(sessionId).orEmpty()

    /** Reconnecting can give a terminal a new id. */
    fun move(from: String, to: String) {
        if (from != to) putBack(to, take(from))
    }

    fun clear() = inputs.clear()

    companion object {
        const val LIMIT_BYTES: Int = 64 * 1024
    }
}

/** Decides when held input goes out: when its terminal reports back, or a moment after a send found no connection. */
internal class TerminalHeldInputs(
    private val scope: () -> CoroutineScope,
    /** The terminal is being reattached; its own answer releases the input. */
    private val isReattaching: (sessionId: String) -> Boolean,
    private val send: (sessionId: String, inputs: List<String>) -> Unit,
) {
    private val buffer = TerminalReconnectBuffer()
    private var retryJob: Job? = null

    fun counts(): Map<String, Int> = buffer.counts()

    /** Keys typed now must wait, behind those already waiting. */
    fun mustHold(sessionId: String): Boolean = buffer.count(sessionId) > 0 || isReattaching(sessionId)

    fun hold(sessionId: String, input: String): Boolean = buffer.add(sessionId, input)

    /** The phone has no connection to the machine. It comes back on its own, so sending is tried again until it does. */
    fun connectionLost(sessionId: String, unsent: List<String>) {
        buffer.putBack(sessionId, unsent)
        retryJob?.cancel()
        retryJob = scope().launch {
            delay(RETRY_MS)
            buffer.counts().keys.filterNot(isReattaching).forEach(::release)
        }
    }

    fun release(sessionId: String) {
        val inputs = buffer.take(sessionId)
        if (inputs.isNotEmpty()) send(sessionId, inputs)
    }

    fun move(from: String, to: String) = buffer.move(from, to)

    fun drop(sessionId: String) {
        buffer.take(sessionId)
    }

    fun clear() {
        retryJob?.cancel()
        buffer.clear()
    }

    companion object {
        internal const val RETRY_MS = 1_000L
    }
}

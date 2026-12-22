package si.goat.mobile.features.devtools.terminal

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

/** Input that waits for its terminal, and the shell it was typed for. */
internal class TerminalHeldInputs {
    private val buffer = TerminalReconnectBuffer()
    private val shells = mutableMapOf<String, Long>()

    fun counts(): Map<String, Int> = buffer.counts()

    fun isHolding(sessionId: String): Boolean = buffer.count(sessionId) > 0

    fun hold(sessionId: String, input: String, shell: Long): Boolean {
        shells.getOrPut(sessionId) { shell }
        return buffer.add(sessionId, input)
    }

    /** Sending [unsent] found no connection; it goes ahead of anything typed since. */
    fun putBack(sessionId: String, unsent: List<String>, shell: Long) {
        shells.getOrPut(sessionId) { shell }
        buffer.putBack(sessionId, unsent)
    }

    /** What to send now that [sessionId] is back running [shell]. Null when it was typed for another shell, and is gone. */
    fun release(sessionId: String, shell: Long): List<String>? {
        val typedFor = shells.remove(sessionId)
        val inputs = buffer.take(sessionId)
        return inputs.takeIf { it.isEmpty() || typedFor == shell }
    }

    /** Reconnecting gave the terminal a new id, which starts counting its shells again. */
    fun move(from: String, to: String, shell: Long) {
        if (from == to) return
        shells.remove(from)?.let { shells[to] = shell }
        buffer.move(from, to)
    }

    fun drop(sessionId: String) {
        shells.remove(sessionId)
        buffer.take(sessionId)
    }

    fun clear() {
        shells.clear()
        buffer.clear()
    }
}

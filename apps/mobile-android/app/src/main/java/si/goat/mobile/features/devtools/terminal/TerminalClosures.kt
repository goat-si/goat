package si.goat.mobile.features.devtools.terminal

/**
 * The terminals this phone closed. Lists that were asked for before a close, and frames that were already on their way,
 * still name a closed terminal. They must not bring it back.
 */
internal class TerminalClosures {
    private val lock = Any()

    /** Counts the closes. A list notes it when it is asked for, so that it can be told from a later one. */
    private var clock = 0L
    private val closing = HashSet<TerminalKey>()
    private val closedAt = object : LinkedHashMap<TerminalKey, Long>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<TerminalKey, Long>) = size > MAX_KNOWN
    }

    fun now(): Long = synchronized(lock) { clock }

    /** False when a close of [key] is already under way. */
    fun begin(key: TerminalKey): Boolean = synchronized(lock) { closing.add(key) }

    fun confirm(key: TerminalKey) = synchronized(lock) {
        closing.remove(key)
        clock += 1L
        closedAt.remove(key)
        closedAt[key] = clock
    }

    /** The close did not happen: the terminal shows again as it is now. */
    fun cancel(key: TerminalKey) { synchronized(lock) { closing.remove(key) } }

    /** Closed, or being closed. */
    fun isHidden(key: TerminalKey): Boolean = synchronized(lock) { key in closing || key in closedAt }

    fun isClosed(key: TerminalKey): Boolean = synchronized(lock) { key in closedAt }

    /** Whether a list asked for at [askedAt] is too old to say that [key] is open. A newer one opens it again. */
    fun outdates(key: TerminalKey, askedAt: Long): Boolean = synchronized(lock) {
        val closed = closedAt[key] ?: return false
        if (askedAt < closed) return true
        closedAt.remove(key)
        false
    }

    /** This phone opened a terminal under this name. */
    fun reopened(key: TerminalKey) { synchronized(lock) { closedAt.remove(key) } }

    fun clearEnvironment(environmentId: String) = synchronized(lock) {
        closing.removeAll { it.environmentId == environmentId }
        closedAt.keys.removeAll { it.environmentId == environmentId }
        Unit
    }

    private companion object {
        const val MAX_KNOWN = 512
    }
}

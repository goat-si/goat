package si.goat.mobile.core.transport

/**
 * The way to the computer can be dead while updates still arrive, so they cannot keep a question open. Only the transfer under way at
 * the limit can: an upload, or one frame that arrived in part. The answer can be right behind it.
 */
internal class AnswerDeadline(private val askedAtMs: Long) {
    private var askedAgainAtMs = askedAtMs
    private var lastTransferAtMs: Long? = null
    private var held: Any? = null
    private var endedAtMs: Long? = null

    @Synchronized
    fun askedAgain(nowMs: Long) { askedAgainAtMs = nowMs }

    @Synchronized
    fun limitAtMs(patienceMs: Long): Long = maxOf(askedAtMs + LIMIT_MS, askedAgainAtMs + patienceMs)

    @Synchronized
    fun isOver(nowMs: Long, patienceMs: Long, transfer: Any?): Boolean {
        if (nowMs < limitAtMs(patienceMs)) {
            if (transfer != null) lastTransferAtMs = nowMs
            return false
        }
        if (nowMs >= askedAtMs + MAX_TRANSFER_MS) return true
        if (endedAtMs == null) {
            if (transfer != null && (held == null || held == transfer)) {
                held = transfer
                return false
            }
            endedAtMs = if (held != null) nowMs else lastTransferAtMs ?: return true
        }
        return nowMs - (endedAtMs ?: nowMs) >= patienceMs
    }

    companion object {
        /** On a link of 30 KB/s a page takes a minute, and the answer waits behind its frames. */
        const val LIMIT_MS: Long = 75_000L
        const val MAX_TRANSFER_MS: Long = 180_000L
    }
}

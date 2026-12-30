package si.goat.mobile.core.transport

/**
 * Until when the answer to a question may take, whatever else arrives. Silence ends a question earlier. Updates that have nothing to do
 * with it cannot keep it open for ever, because the way to the computer can be dead while the way back still works.
 *
 * Only a transfer that is under way when the time is over holds the end back: an upload, or the one frame that has arrived in part.
 * The answer can be right behind it, so it gets the patience of the link once more after that.
 */
internal class AnswerDeadline(private val askedAtMs: Long) {
    private var askedAgainAtMs = askedAtMs
    private var lastTransferAtMs: Long? = null
    private var held: Any? = null
    private var endedAtMs: Long? = null

    /** The same question over another network. The first one still counts, but the new way gets the time for one answer. */
    @Synchronized
    fun askedAgain(nowMs: Long) { askedAgainAtMs = nowMs }

    @Synchronized
    fun limitAtMs(patienceMs: Long): Long =
        maxOf(askedAtMs + LIMIT_MS, askedAgainAtMs + patienceMs)

    /** [transfer] names what is under way now ([LinkProgress.transfer]). */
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
        /** No transfer holds an unanswered question open for longer. */
        const val MAX_TRANSFER_MS: Long = 180_000L
    }
}

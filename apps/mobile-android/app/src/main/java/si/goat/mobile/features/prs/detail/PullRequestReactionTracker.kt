package si.goat.mobile.features.prs.detail

import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.prs.data.PullRequestReactionContent

/**
 * Per-content monotonic sequence & in-flight tracker for PR reactions (S1-P1-18).
 * Prevents concurrent reactions on different emojis from snapping each other back on activity
 * reload, and prevents stale earlier failures/responses on the same emoji from clobbering a
 * newer user toggle.
 */
internal class PullRequestReactionTracker {
    private val nextSeq = AtomicLong(0L)
    private val latestSeqByContent = mutableMapOf<PullRequestReactionContent, Long>()
    private val inFlightSeqByContent = mutableMapOf<PullRequestReactionContent, Long>()

    fun begin(content: PullRequestReactionContent): Long {
        val seq = nextSeq.incrementAndGet()
        latestSeqByContent[content] = seq
        inFlightSeqByContent[content] = seq
        return seq
    }

    /**
     * Marks `[content]`'s `[seq]` write finished. Returns `true` iff `[seq]` is still the latest
     * write issued for `[content]` (so this caller owns failure rollback or cache invalidation).
     */
    fun finish(content: PullRequestReactionContent, seq: Long): Boolean {
        if (inFlightSeqByContent[content] == seq) {
            inFlightSeqByContent.remove(content)
        }
        return latestSeqByContent[content] == seq
    }

    fun isLatest(content: PullRequestReactionContent, seq: Long): Boolean =
        latestSeqByContent[content] == seq

    /** Retains only optimistic entries whose writes are still in flight when activity reloads. */
    fun retainInFlight(
        pending: Map<PullRequestReactionContent, Boolean>,
    ): Map<PullRequestReactionContent, Boolean> =
        if (pending.isEmpty()) emptyMap() else pending.filterKeys { it in inFlightSeqByContent }
}

package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadMessageKind

/** What the person did with a plan. [SENDING] while the message is on its way. */
enum class ThreadPlanDecision { SENDING, APPROVED, REVISED, REJECTED }

/**
 * The one plan that still waits for an answer (iOS `ThreadProposedPlanDetector`): the newest one, once its run is over and
 * as long as the person wrote nothing after it. Every other plan was approved, revised or replaced.
 */
internal fun actionablePlanId(rows: List<ThreadFeedRow>): String? {
    if (rows.any { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking }) return null
    for (row in rows.asReversed()) {
        // An answer that still waits to be sent is an answer too.
        if (row is ThreadFeedRow.PendingMessage && !row.item.isInternalDelivery) return null
        val item = (row as? ThreadFeedRow.Message)?.message?.item ?: continue
        if (item.kind == ThreadMessageKind.USER) return null
        if (isProposedPlanFeedItem(item)) return item.id.takeUnless { item.isStreaming }
    }
    return null
}

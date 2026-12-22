package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/** What the attention strip shows at once (iOS `ThreadLiveAttentionStripView`). */
internal const val THREADS_ATTENTION_MAX_ROWS = 3

/** One row of the attention strip: the newest event of a thread. */
internal data class ThreadsAttentionRow(
    val environmentId: String,
    /** The phone's id of the thread when the list has it, else the host's own id. */
    val threadId: String,
    /** The machine to open the thread on. */
    val threadEnvironmentId: String,
    /** Null while the thread is not in the list. */
    val title: String?,
    val event: ChannelAttentionEventRecord,
)

/**
 * The newest event of each thread, newest first (iOS `ThreadAttentionProjection.visible`).
 *
 * Events the host replayed from before this phone listened are old news, except a question or approval its thread
 * still waits on. Once the list has the thread, the thread decides: an answered request and a result the person has
 * seen leave the strip.
 */
internal fun threadsAttentionRows(
    attentionByMachine: Map<String, LiveAttentionUiState>,
    threads: List<ThreadSummary>,
    metadataByThreadId: Map<String, ThreadListItemMetadata>,
): List<ThreadsAttentionRow> {
    if (attentionByMachine.values.all { it.visibleEvents.isEmpty() }) return emptyList()
    val threadByHostId = HashMap<Pair<String, String>, ThreadSummary>(threads.size)
    threads.forEach { threadByHostId[it.environmentId to rawThreadIdOf(it.id)] = it }
    return attentionByMachine.flatMap { (environmentId, attention) ->
        attention.visibleEvents
            .distinctBy { rawThreadIdOf(it.threadId) }
            .mapNotNull { event ->
                val thread = threadByHostId[environmentId to rawThreadIdOf(event.threadId)]
                val isReplayed = event.eventId in attention.replayedEventIds
                if (!isCurrent(event, isReplayed, thread, thread?.let { metadataByThreadId[it.id] })) return@mapNotNull null
                ThreadsAttentionRow(
                    environmentId = environmentId,
                    threadId = thread?.id ?: event.threadId,
                    threadEnvironmentId = thread?.environmentId ?: environmentId,
                    title = thread?.title?.takeIf { it.isNotBlank() },
                    event = event,
                )
            }
    }.sortedWith(
        compareByDescending<ThreadsAttentionRow> { LiveGoatCoreClientProjections.parseRfc3339Ms(it.event.occurredAt) ?: 0L }
            .thenByDescending { it.event.sequence },
    )
}

private fun isCurrent(
    event: ChannelAttentionEventRecord,
    isReplayed: Boolean,
    thread: ThreadSummary?,
    metadata: ThreadListItemMetadata?,
): Boolean {
    if (thread == null) return !isReplayed
    if (thread.isArchived) return false
    return when (event.kind) {
        ChannelAttentionKind.QUESTION, ChannelAttentionKind.APPROVAL, ChannelAttentionKind.SIGN_IN ->
            when (ThreadsLiveStatusReconciler.resolveLiveRawStatus(thread, metadata)) {
                ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> true
                else -> false
            }
        ChannelAttentionKind.FAILED, ChannelAttentionKind.FINISHED -> !isReplayed && isThreadUnread(thread, metadata)
        ChannelAttentionKind.UNKNOWN -> !isReplayed
    }
}

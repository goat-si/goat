package si.goat.mobile.features.bots.work

import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/** A thread as the work list needs it. */
internal data class BotWorkCard(
    /** The computer the thread is on, and its id there. */
    val environmentId: String,
    val threadId: String,
    val title: String,
    val machineName: String,
    val status: ThreadListStatus?,
    /** coding or general, as the host recorded it when the thread was made. */
    val kind: String?,
    val updatedAtMs: Long,
    /** Started by one of the bot's own chats. */
    val startedByBot: Boolean,
) {
    /** The ledger's word for the state of a thread that has no ledger row (goat2CardTaskStatus, botChannelMethods.ts). */
    val state: String
        get() = when (status) {
            ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> "waiting_user"
            ThreadListStatus.LIMITED -> "waiting_reset"
            ThreadListStatus.WORKING, ThreadListStatus.WAITING -> "working"
            ThreadListStatus.FAILED -> "failed"
            ThreadListStatus.READY, null -> "done"
        }
}

/**
 * The threads the work list is about: those a chat of the bot started on any computer (cardSelectors.ts workerThreads),
 * and those a ledger row names. Archived threads, side chats and the bot's own chats are no work.
 */
internal fun botWorkCards(
    threads: List<ThreadSummary>,
    metadata: Map<String, ThreadListItemMetadata>,
    botEnvironmentId: String,
    chats: Set<String>,
    named: Set<String>,
): List<BotWorkCard> = threads.mapNotNull { thread ->
    if (thread.isArchived) return@mapNotNull null
    val id = LiveGoatBotFullSupport.stripRawThreadId(thread.id)
    val environmentId = thread.environmentId.ifBlank { HostScopedThreadId.parse(thread.id).environmentId }
    if (id.isBlank() || (environmentId == botEnvironmentId && id in chats)) return@mapNotNull null
    val facts = metadata[thread.id]
    if (facts?.isBotSession == true || facts?.sideChatOfThreadId != null) return@mapNotNull null
    val parent = thread.parentThreadId?.let(LiveGoatBotFullSupport::stripRawThreadId)
    val startedByBot = parent != null && parent in chats && (thread.parentEnvironmentId ?: environmentId) == botEnvironmentId
    if (!startedByBot && id !in named) return@mapNotNull null
    BotWorkCard(environmentId, id, thread.title.trim(), thread.environmentName, thread.threadStatus, facts?.botWorkKind, thread.updatedEpochMs, startedByBot)
}

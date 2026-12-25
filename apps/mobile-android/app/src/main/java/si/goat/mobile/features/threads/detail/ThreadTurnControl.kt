package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardState
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.accountOf

internal const val COMPACTION_ITEM_TYPE = "compaction"

/** Whether a message can reach the running turn, and how its Stop is going (RN `use-thread-composer-state.ts:428-478`). */
internal object ThreadTurnControl {
    /**
     * A thread that queues follow-ups keeps doing so. Otherwise the person's saved setting decides, and a choice made in
     * the thread's status sheet replaces it while the thread stays open.
     */
    fun followUp(chosen: ComposerDispatchMode?, saved: ComposerDispatchMode, card: ThreadCardState): ComposerDispatchMode =
        chosen ?: if (card.queuesFollowUps) ComposerDispatchMode.QUEUE else saved

    /** A Stop sent from another device shows here too. The phase only moves forward. */
    fun stopPhase(local: ThreadRunStopPhase, card: ThreadCardState, activeRunId: String?): ThreadRunStopPhase {
        val stop = card.runStop?.takeIf { activeRunId == null || it.runId == activeRunId } ?: return local
        val remote = if (stop.unresponsive) ThreadRunStopPhase.UNRESPONSIVE else ThreadRunStopPhase.STOPPING
        return maxOf(local, remote)
    }

    /**
     * The host refuses a steer into a stopping run, a run on another model and a run that compacts its context. [hostCanPromote]
     * is its own word: false for an engine that cannot be steered and while a turn starts, null from a computer that does not say.
     */
    fun canSteer(
        isOffline: Boolean,
        stopPhase: ThreadRunStopPhase,
        activeRunId: String?,
        itemsNewestFirst: List<ThreadFeedItem>,
        modelOverrideRunIds: Set<String>,
        hostCanPromote: Boolean? = null,
    ): Boolean = hostCanPromote != false && !isOffline && stopPhase == ThreadRunStopPhase.NONE &&
        (activeRunId == null || activeRunId !in modelOverrideRunIds) && !isCompacting(itemsNewestFirst, activeRunId)

    fun isCompacting(itemsNewestFirst: List<ThreadFeedItem>, activeRunId: String?): Boolean {
        var settled = false
        for (item in itemsNewestFirst) {
            if (activeRunId != null && item.runId != null && item.runId != activeRunId) return false
            val call = item.toolCall
            if (call?.itemType == COMPACTION_ITEM_TYPE) {
                if (call.status == ToolCallStatus.RUNNING) return true
                settled = true
            }
            if (item.kind == ThreadMessageKind.USER) {
                val asks = item.attachments.isEmpty() && item.body.trim().equals("/compact", ignoreCase = true)
                if (asks) return !settled
                if (!item.intent.isSteer) return false
            }
        }
        return false
    }
}

/** Shows "Starting Claude" between the message that starts a turn and the turn itself. */
internal fun withStartingRow(rows: List<ThreadFeedRow>, snapshot: ThreadDetailSnapshot, threadId: String): List<ThreadFeedRow> {
    if (snapshot.isStreaming || rows.any { it is ThreadFeedRow.Thinking || it is ThreadFeedRow.Working }) return rows
    if (ServerQueueAndHoldStore.current(threadId).startingInputIds.isEmpty()) return rows
    val selection = snapshot.composerSelection
    val provider = snapshot.availableModels.accountOf(selection)?.provider
    val name = provider?.trim()?.replaceFirstChar { it.uppercase() }.orEmpty()
    return rows + ThreadFeedRow.Thinking("live-activity-row", if (name.isEmpty()) "Starting" else "Starting $name")
}

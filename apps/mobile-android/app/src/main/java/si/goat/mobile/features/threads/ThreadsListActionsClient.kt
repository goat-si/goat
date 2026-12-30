package si.goat.mobile.features.threads

import si.goat.mobile.core.auth.CoreActionResult

/**
 * Individual host RPC calls backing Threads List V2 row swipe and long-press actions.
 *
 * A control whose call is absent from [ThreadsListActionsClient.supportedActionCalls] (or when the
 * active [GoatCoreClient] does not implement [ThreadsListActionsClient], e.g. [UnboundGoatCoreClient])
 * is hidden rather than faked or routed to a no-op.
 */
enum class ThreadListActionCall {
    SETTLE,
    UNSETTLE,
    SNOOZE,
    UNSNOOZE,
    STOP,
    MARK_READ,
    MARK_UNREAD,
    RENAME,
    DELETE,
    ARCHIVE,
    PIN,
    MOVE,
    AUTO_SETTLE,
    TURN_INTO_PROJECT,
    REGENERATE_TITLE,
    FORK,
    DISCARD_DRAFT,
}

/** Direction for keyboard/menu reordering (RN `features/threads/threadOrder.ts`). */
enum class ThreadMoveDirection {
    UP,
    DOWN,
}

/**
 * Single action seam for Threads List V2 row mutations (PART B2) whose host RPCs are not yet
 * wired on the live client.
 *
 * Implemented by [PreviewGoatCoreClient] with visible in-memory state updates; intentionally NOT
 * implemented by [UnboundGoatCoreClient].
 *
 * RN call sites:
 * - [settleThread]: `threadEnvironment.settle` (`features/home/useThreadListActions.ts:161,427-440`)
 * - [unsettleThread]: `threadEnvironment.unsettle` (`features/home/useThreadListActions.ts:162,540-543`)
 * - [snoozeThread]: `threadEnvironment.snooze` (`features/home/useThreadListActions.ts:339,442-496`)
 * - [unsnoozeThread]: `threadEnvironment.unsnooze` (`features/home/useThreadListActions.ts:340,498-539`)
 * - [stopThread]: `threadEnvironment.interruptTurn` (`features/threads/thread-list-v2-items.tsx:561,581-586`)
 * - [markThreadRead]: `threadEnvironment.visit` (`features/threads/thread-list-v2-items.tsx:560,570-580`)
 * - [markThreadUnread]: `threadEnvironment.markUnread` (`features/home/useThreadListActions.ts:352,695-711`)
 * - [renameThread]: `threadEnvironment.updateMetadata` (`features/home/useThreadListActions.ts:346,712-742`)
 * - [deleteThread]: `threadEnvironment.delete` (`features/home/useThreadListActions.ts:160,295-313`)
 * - [archiveThread]: `threadEnvironment.archive` (`features/home/useThreadListActions.ts:158,358`)
 * - [pinThread]: `threadEnvironment.pin` (`features/home/useThreadListActions.ts:341,544-591`)
 * - [unpinThread]: `threadEnvironment.unpin` (`features/home/useThreadListActions.ts:342,592-626`)
 * - [moveThread]: `threadEnvironment.reorderPin` / `reorderActive` (`features/home/useThreadListActions.ts:745-890`)
 * - [setThreadAutoSettle]: `threadEnvironment.setAutoSettle` (`features/home/useThreadListActions.ts:343,627-651`)
 * - [turnThreadIntoProject]: `projectEnvironment.createFromThread` (`features/threads/turnThreadIntoProject.ts:38-43`)
 * - [regenerateThreadTitle]: `threadEnvironment.regenerateTitle` (`features/home/useThreadListActions.ts:349,652-694`)
 * - [forkThread]: `threadEnvironment.fork` (`features/threads/useForkThread.ts:130`)
 * - [discardPendingDraft]: `clearDeletedThreadDraft` / `removePendingNewTask` (`features/threads/thread-list-v2-items.tsx:160-163`)
 * - [readSoftDeleteReceipts]: `readHostSoftDeleteReceiptsCommand` (`features/home/useThreadListActions.ts:302-305,338`)
 */
interface ThreadsListActionsClient {
    val supportedActionCalls: Set<ThreadListActionCall>
        get() = ThreadListActionCall.entries.toSet()

    suspend fun settleThread(threadId: String): CoreActionResult

    suspend fun unsettleThread(threadId: String): CoreActionResult

    suspend fun snoozeThread(
        threadId: String,
        snoozedUntilEpochMs: Long,
        wakeLabel: String? = null,
    ): CoreActionResult

    suspend fun unsnoozeThread(threadId: String): CoreActionResult

    suspend fun stopThread(threadId: String): CoreActionResult

    suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult

    suspend fun markThreadUnread(threadId: String): CoreActionResult

    /** The person marked the thread unread on this phone, so a read that waits for its computer no longer goes out. */
    fun cancelWaitingRead(threadId: String) {}

    suspend fun renameThread(threadId: String, title: String): CoreActionResult

    suspend fun deleteThread(threadId: String): CoreActionResult

    suspend fun archiveThread(threadId: String): CoreActionResult

    suspend fun pinThread(threadId: String, restoreOrderKey: String? = null): CoreActionResult

    suspend fun unpinThread(threadId: String): CoreActionResult

    suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult

    suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult

    suspend fun turnThreadIntoProject(threadId: String): CoreActionResult

    suspend fun regenerateThreadTitle(threadId: String): CoreActionResult

    suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?>

    suspend fun discardPendingDraft(draftKey: String): CoreActionResult

    suspend fun readSoftDeleteReceipts(environmentId: String): Boolean?
}

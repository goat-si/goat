package si.goat.mobile.features.threads.list

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.features.threads.ThreadsListActionsClient

data class ThreadRenameDialogState(
    val threadId: String,
    val originalTitle: String,
    val errorMessage: String? = null,
)

data class ThreadDeleteDialogState(
    val threadId: String,
    val title: String,
    val message: String,
    /** The paired host that keeps this thread for 7 days after a delete, or null when nothing here can restore it. */
    val restoringEnvironmentId: String? = null,
)

data class ThreadCustomSnoozeDialogState(
    val threadId: String,
    val initialMode: CustomSnoozeMode = CustomSnoozeMode.DATE,
)

data class ThreadsActionAlertState(
    val title: String,
    val message: String,
)

data class ThreadsRowActionsUiState(
    val renameDialog: ThreadRenameDialogState? = null,
    val deleteDialog: ThreadDeleteDialogState? = null,
    val customSnoozeDialog: ThreadCustomSnoozeDialogState? = null,
    val alert: ThreadsActionAlertState? = null,
    val undoNotice: ThreadUndoNoticeState? = null,
    val revealedSwipeRowKey: String? = null,
    val openMenuRowKey: String? = null,
)

/**
 * Coordinates Threads List V2 row swipe/menu mutations, Rename/Delete/Custom Snooze dialogs,
 * and 5-second undo notices (`features/home/useThreadListActions.ts`, `thread-undo-notice.ts`).
 */
internal class ThreadsRowActionsController(
    private val actionsClient: ThreadsListActionsClient?,
    private val scope: CoroutineScope,
    private val clockEpochMs: () -> Long,
) {
    private val _state = MutableStateFlow(ThreadsRowActionsUiState())
    val state: StateFlow<ThreadsRowActionsUiState> = _state.asStateFlow()

    val availableActionCalls: Set<ThreadListActionCall>
        get() = actionsClient?.supportedActionCalls ?: emptySet()

    private var undoSequence: Long = 0L
    private var deletionSequence: Long = 0L
    private var undoTimerJob: Job? = null

    fun setRevealedSwipeRow(rowKey: String?) {
        _state.update { it.copy(revealedSwipeRowKey = rowKey) }
    }

    fun setOpenMenuRow(rowKey: String?) {
        _state.update { it.copy(openMenuRowKey = rowKey) }
    }

    fun dismissRename() = _state.update { it.copy(renameDialog = null) }

    fun dismissDelete() = _state.update { it.copy(deleteDialog = null) }

    fun dismissCustomSnooze() = _state.update { it.copy(customSnoozeDialog = null) }

    fun dismissAlert() = _state.update { it.copy(alert = null) }

    fun dismissUndo() {
        undoTimerJob?.cancel()
        undoTimerJob = null
        _state.update { it.copy(undoNotice = null) }
    }

    fun performAction(
        action: ThreadRowAction,
        entry: ThreadListV2Entry.ThreadRow,
        metadata: ThreadListItemMetadata?,
        onCopyText: (String) -> Unit = {},
        onNewThreadOnBranch: ((environmentId: String, branch: String) -> Unit)? = null,
        onOpenThread: ((threadId: String) -> Unit)? = null,
        pinnedMove: PinnedRowMove? = null,
    ) {
        val thread = entry.thread
        _state.update { it.copy(revealedSwipeRowKey = null, openMenuRowKey = null) }
        val refusal = refusalFor(action, metadata?.withHostAccess(hostAccessFor(thread.environmentId)))
        if (refusal != null) {
            _state.update { it.copy(alert = refusal) }
            return
        }

        when (action) {
            ThreadRowAction.CopyThread -> {
                onCopyText(formatCopyThreadReference(thread.id, thread.title))
                return
            }
            ThreadRowAction.CopyThreadId -> {
                onCopyText(thread.id)
                return
            }
            is ThreadRowAction.NewThreadOnBranch -> {
                onNewThreadOnBranch?.invoke(thread.environmentId, action.branch)
                return
            }
            ThreadRowAction.Rename -> {
                if (ThreadListActionCall.RENAME !in availableActionCalls) return
                _state.update {
                    it.copy(renameDialog = ThreadRenameDialogState(thread.id, thread.title))
                }
                return
            }
            ThreadRowAction.CustomSnooze -> {
                if (ThreadListActionCall.SNOOZE !in availableActionCalls) return
                _state.update {
                    it.copy(customSnoozeDialog = ThreadCustomSnoozeDialogState(thread.id))
                }
                return
            }
            ThreadRowAction.Delete -> {
                val client = actionsClient ?: return
                if (ThreadListActionCall.DELETE !in availableActionCalls) return
                scope.launch {
                    // A live host says in host_status whether it keeps deleted threads. Its list_delete_receipts
                    // answers either way, so a successful call is no proof that this delete can be undone.
                    val softDelete = if (client is LiveViewHostRpc) {
                        hostAccessFor(thread.environmentId)?.softDeleteReceipts
                    } else {
                        client.readSoftDeleteReceipts(thread.environmentId)
                    }
                    val message = formatThreadDeletionMessage(
                        title = thread.title,
                        isRemoteMachine = metadata?.isRemoteMachine == true,
                        remoteMachineName = metadata?.remoteMachineName,
                        softDeleteReceipts = softDelete,
                    )
                    val restoring = thread.environmentId.takeIf { softDelete == true && metadata?.isRemoteMachine != true }
                    _state.update {
                        it.copy(deleteDialog = ThreadDeleteDialogState(thread.id, thread.title, message, restoring))
                    }
                }
                return
            }
            ThreadRowAction.MarkUnread -> {
                ManualUnreadThreads.mark(thread.id, clockEpochMs())
                actionsClient?.cancelWaitingRead(thread.id)
                return
            }
            else -> Unit
        }

        val client = actionsClient ?: return
        scope.launch {
            when (action) {
                ThreadRowAction.Settle -> {
                    invalidateUndoFor(thread.id)
                    val steps = planThreadUndo(
                        kind = ThreadUndoActionKind.SETTLED,
                        wasPinned = thread.isPinned,
                        pinOrderKey = metadata?.pinOrderKey,
                        snoozedUntilEpochMs = metadata?.snoozedUntilEpochMs,
                    )
                    handleResult("Could not settle thread", client.settleThread(thread.id)) {
                        showUndo(thread.id, ThreadUndoActionKind.SETTLED, steps)
                    }
                }

                ThreadRowAction.Unsettle -> {
                    invalidateUndoFor(thread.id)
                    handleResult("Could not un-settle thread", client.unsettleThread(thread.id))
                }

                is ThreadRowAction.Snooze -> {
                    executeSnooze(thread.id, action.untilEpochMs, action.wakeLabel)
                }

                ThreadRowAction.Unsnooze -> {
                    invalidateUndoFor(thread.id)
                    handleResult("Could not wake thread", client.unsnoozeThread(thread.id))
                }

                ThreadRowAction.Archive -> {
                    invalidateUndoFor(thread.id)
                    handleResult("Could not archive thread", client.archiveThread(thread.id))
                }

                ThreadRowAction.Stop -> {
                    handleResult("Could not stop thread", client.stopThread(thread.id))
                }

                ThreadRowAction.MarkRead -> {
                    val nowMs = clockEpochMs()
                    val wokeMs = metadata?.wokeAtEpochMs
                    val visitedAt = if (wokeMs != null && wokeMs > nowMs) wokeMs else nowMs
                    handleResult("Could not mark thread read", client.markThreadRead(thread.id, visitedAt)) {
                        ManualUnreadThreads.clear(thread.id)
                    }
                }

                is ThreadRowAction.SetParent -> {
                    val rpc = client as? LiveViewHostRpc ?: return@launch
                    val access = ThreadHostAccessStore.snapshot.value
                    handleResult("Could not move thread", setThreadParentOnHost(rpc, thread, action.parentThreadId, access))
                }

                ThreadRowAction.Pin -> {
                    invalidateUndoFor(thread.id)
                    handleResult("Could not pin thread", client.pinThread(thread.id))
                }

                ThreadRowAction.Unpin -> {
                    invalidateUndoFor(thread.id)
                    val steps = planThreadUndo(
                        kind = ThreadUndoActionKind.UNPINNED,
                        wasPinned = true,
                        pinOrderKey = metadata?.pinOrderKey,
                        snoozedUntilEpochMs = metadata?.snoozedUntilEpochMs,
                    )
                    handleResult("Could not unpin thread", client.unpinThread(thread.id)) {
                        showUndo(thread.id, ThreadUndoActionKind.UNPINNED, steps)
                    }
                }

                ThreadRowAction.MoveUp, ThreadRowAction.MoveDown -> {
                    val up = action == ThreadRowAction.MoveUp
                    val move = pinnedMove?.takeIf { thread.isPinned }
                    val writes = move?.let { planPinnedRowMove(thread.id, up, it) }
                    if (move == null || writes == null) {
                        val direction = if (up) ThreadMoveDirection.UP else ThreadMoveDirection.DOWN
                        handleResult("Could not move thread", client.moveThread(thread.id, direction))
                    } else if (writes.any { (id, _) -> id !in move.movableIds }) {
                        // A key this phone may not write would leave the order half made, as in the Arrange sheet.
                        showAlert("Could not move thread", "Moving it would change a pinned thread you can only read.")
                    } else {
                        // The order the list shows, across machines: the keys go where the row's new neighbours are.
                        val threadsById = move.shown.associateBy { it.id }
                        var result: CoreActionResult = CoreActionResult.Accepted
                        for ((id, key) in writes) {
                            val target = threadsById[id] ?: continue
                            result = writePinOrderKey(client, target, key)
                            if (result != CoreActionResult.Accepted && result !is CoreActionResult.QueuedOffline) break
                        }
                        handleResult("Could not move thread", result)
                    }
                }

                is ThreadRowAction.SetAutoSettle -> {
                    handleResult(
                        "Could not update auto-settle",
                        client.setThreadAutoSettle(thread.id, action.enabled),
                    )
                }

                ThreadRowAction.TurnIntoProject -> {
                    handleResult("Could not turn thread into a project", client.turnThreadIntoProject(thread.id))
                }

                ThreadRowAction.RegenerateTitle -> {
                    handleResult("Could not regenerate title", client.regenerateThreadTitle(thread.id))
                }

                ThreadRowAction.ForkCurrent -> {
                    val (res, newId) = client.forkThread(thread.id, newWorktree = false)
                    handleResult("Could not fork thread", res) {
                        if (newId != null) onOpenThread?.invoke(newId)
                    }
                }

                ThreadRowAction.ForkNewWorktree -> {
                    val (res, newId) = client.forkThread(thread.id, newWorktree = true)
                    handleResult("Could not fork thread", res) {
                        if (newId != null) onOpenThread?.invoke(newId)
                    }
                }

                else -> Unit
            }
        }
    }

    private fun hostAccessFor(environmentId: String): ThreadHostAccess? =
        ThreadHostAccessStore.snapshot.value.accessFor(environmentId)

    /**
     * RN `checkThreadOperationPermission` and the `canSnooze` guard (`useThreadListActions.ts:126-140,455-464`).
     * A menu can stay open while the host's answer or the thread changes, so the action checks again.
     */
    private fun refusalFor(action: ThreadRowAction, metadata: ThreadListItemMetadata?): ThreadsActionAlertState? {
        if (metadata == null) return null
        val snoozes = action is ThreadRowAction.Snooze || action == ThreadRowAction.CustomSnooze
        val worksWithoutScope = when (action) {
            ThreadRowAction.CopyThread,
            ThreadRowAction.CopyThreadId,
            is ThreadRowAction.NewThreadOnBranch,
            -> true
            // Until the host answers, settle, snooze and their undo stay available, because they can queue.
            ThreadRowAction.Settle,
            ThreadRowAction.Unsettle,
            ThreadRowAction.Unsnooze,
            -> metadata.operateScopePending
            else -> snoozes && metadata.operateScopePending
        }
        if (!metadata.canOperate && !worksWithoutScope) {
            return ThreadsActionAlertState("Could not change thread", "This connection cannot change threads.")
        }
        if (snoozes && !metadata.canSnooze) {
            val waitsOnPerson = metadata.status == ThreadListStatus.APPROVAL || metadata.status == ThreadListStatus.REQUEST
            return ThreadsActionAlertState(
                "Could not snooze thread",
                if (waitsOnPerson) {
                    "This thread is waiting on you. Respond to the pending request before snoozing it."
                } else {
                    "This thread is still starting a turn. Try again once it's running."
                },
            )
        }
        return null
    }

    fun submitRename(draftTitle: String) {
        val target = _state.value.renameDialog ?: return
        when (val resolution = resolveThreadTitleRename(draftTitle, target.originalTitle)) {
            ThreadTitleRenameResolution.RejectEmpty -> {
                _state.update {
                    it.copy(renameDialog = target.copy(errorMessage = "Thread title cannot be empty."))
                }
            }
            ThreadTitleRenameResolution.Noop -> {
                _state.update { it.copy(renameDialog = null) }
            }
            is ThreadTitleRenameResolution.Rename -> {
                val client = actionsClient ?: return
                _state.update { it.copy(renameDialog = null) }
                scope.launch {
                    handleResult("Could not rename thread", client.renameThread(target.threadId, resolution.title))
                }
            }
        }
    }

    fun confirmDelete() {
        val target = _state.value.deleteDialog ?: return
        val client = actionsClient ?: return
        _state.update { it.copy(deleteDialog = null) }
        invalidateUndoFor(target.threadId)
        val deletion = ++deletionSequence
        scope.launch {
            val result = client.deleteThread(target.threadId)
            handleResult("Could not delete thread", result) { ManualUnreadThreads.clear(target.threadId) }
            val environmentId = target.restoringEnvironmentId
            if (result != CoreActionResult.Accepted || environmentId == null || client !is LiveViewHostRpc) return@launch
            val receiptId = findDeleteReceipt(client, environmentId, target.threadId) ?: return@launch
            // The person may have deleted another thread while this receipt was read. The notice belongs to the last one.
            if (deletion != deletionSequence) return@launch
            val restore = ThreadUndoStep.RestoreDeleted(environmentId, receiptId)
            showUndo(target.threadId, ThreadUndoActionKind.DELETED, planThreadUndo(ThreadUndoActionKind.DELETED, restoreDeleted = restore))
        }
    }

    fun submitCustomSnooze(wakeEpochMs: Long, wakeLabel: String?) {
        val target = _state.value.customSnoozeDialog ?: return
        _state.update { it.copy(customSnoozeDialog = null) }
        scope.launch {
            executeSnooze(target.threadId, wakeEpochMs, wakeLabel)
        }
    }

    fun discardPendingDraft(draftKey: String) {
        val client = actionsClient ?: return
        if (ThreadListActionCall.DISCARD_DRAFT !in availableActionCalls) return
        _state.update { it.copy(revealedSwipeRowKey = null, openMenuRowKey = null) }
        scope.launch {
            handleResult("Could not discard draft", client.discardPendingDraft(draftKey))
        }
    }

    fun undo() {
        val notice = _state.value.undoNotice ?: return
        val client = actionsClient ?: return
        dismissUndo()
        scope.launch {
            for (step in notice.steps) {
                if (step is ThreadUndoStep.Snooze && step.snoozedUntilEpochMs <= clockEpochMs()) {
                    continue
                }
                val result = when (step) {
                    ThreadUndoStep.Unsettle -> client.unsettleThread(notice.threadId)
                    ThreadUndoStep.Unsnooze -> client.unsnoozeThread(notice.threadId)
                    is ThreadUndoStep.Pin -> client.pinThread(notice.threadId, step.restoreOrderKey)
                    is ThreadUndoStep.Snooze -> client.snoozeThread(
                        threadId = notice.threadId,
                        snoozedUntilEpochMs = step.snoozedUntilEpochMs,
                        wakeLabel = formatSnoozeWakeShortLabel(step.snoozedUntilEpochMs, clockEpochMs()),
                    )
                    is ThreadUndoStep.RestoreDeleted -> (client as? LiveViewHostRpc)
                        ?.let { restoreDeletedThread(it, step.environmentId, step.receiptId) }
                        ?: CoreActionResult.Unavailable("Restore is unavailable on this connection.")
                }
                if (result !is CoreActionResult.Accepted) {
                    showAlert("Could not undo thread action", failureDetail(result, "Try again."))
                    return@launch
                }
            }
        }
    }

    private suspend fun executeSnooze(threadId: String, wakeEpochMs: Long, wakeLabel: String?) {
        val client = actionsClient ?: return
        if (wakeEpochMs <= clockEpochMs()) {
            showAlert("Could not snooze thread", "That snooze time has passed. Choose another time.")
            return
        }
        invalidateUndoFor(threadId)
        val steps = planThreadUndo(kind = ThreadUndoActionKind.SNOOZED)
        val label = wakeLabel ?: formatSnoozeWakeShortLabel(wakeEpochMs, clockEpochMs())
        handleResult("Could not snooze thread", client.snoozeThread(threadId, wakeEpochMs, label)) {
            showUndo(threadId, ThreadUndoActionKind.SNOOZED, steps)
        }
    }

    private fun showUndo(threadId: String, kind: ThreadUndoActionKind, steps: List<ThreadUndoStep>) {
        val calls = availableActionCalls
        if (steps.any { step ->
                when (step) {
                    ThreadUndoStep.Unsettle -> ThreadListActionCall.UNSETTLE
                    ThreadUndoStep.Unsnooze -> ThreadListActionCall.UNSNOOZE
                    is ThreadUndoStep.Pin -> ThreadListActionCall.PIN
                    is ThreadUndoStep.Snooze -> ThreadListActionCall.SNOOZE
                    is ThreadUndoStep.RestoreDeleted -> ThreadListActionCall.DELETE
                } !in calls
            }
        ) {
            dismissUndo()
            return
        }
        undoTimerJob?.cancel()
        val id = ++undoSequence
        val notice = ThreadUndoNoticeState(id = id, threadId = threadId, kind = kind, steps = steps)
        _state.update { it.copy(undoNotice = notice) }
        undoTimerJob = scope.launch {
            delay(THREAD_UNDO_NOTICE_DURATION_MS)
            _state.update { current ->
                if (current.undoNotice?.id == id) current.copy(undoNotice = null) else current
            }
        }
    }

    private fun invalidateUndoFor(threadId: String) {
        if (_state.value.undoNotice?.threadId == threadId) {
            dismissUndo()
        }
    }

    private fun handleResult(
        failureTitle: String,
        result: CoreActionResult,
        onAccepted: () -> Unit = {},
    ) {
        when (result) {
            CoreActionResult.Accepted -> onAccepted()
            is CoreActionResult.QueuedOffline -> onAccepted()
            is CoreActionResult.Unavailable -> showAlert(failureTitle, result.reason)
            is CoreActionResult.Rejected -> showAlert(failureTitle, result.message)
        }
    }

    private fun showAlert(title: String, message: String) {
        _state.update { it.copy(alert = ThreadsActionAlertState(title, message)) }
    }

    private fun failureDetail(result: CoreActionResult, fallback: String): String = when (result) {
        is CoreActionResult.Unavailable -> result.reason.ifBlank { fallback }
        is CoreActionResult.Rejected -> result.message.ifBlank { fallback }
        else -> fallback
    }
}

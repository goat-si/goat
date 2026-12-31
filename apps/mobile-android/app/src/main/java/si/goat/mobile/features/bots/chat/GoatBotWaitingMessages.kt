package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.quoteContext
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWire

/** Retry, Edit and Discard of the person's messages that failed or wait for their turn. */
internal class GoatBotWaitingMessages(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val writeMutex: Mutex,
    private val queueCalls: GoatBotQueueCalls?,
    private val discardedEntryIds: MutableSet<String>,
    private val state: () -> GoatBotFullUiState,
    private val update: ((GoatBotFullUiState) -> GoatBotFullUiState) -> Unit,
    private val applySnapshot: (GoatBotFullSnapshot) -> Unit,
    private val drafts: GoatBotDrafts,
    private val refresh: () -> Unit,
) {
    private fun message(entryId: String): GoatBotEntry.User? =
        state().snapshot?.entries?.firstOrNull { it.id == entryId } as? GoatBotEntry.User

    fun retry(entryId: String) {
        val now = state()
        if (now.isSending || now.snapshot?.isOnline != true) return
        val target = message(entryId) ?: return
        // A message still in the outbox is tried again under its own request id, so the host cannot take it twice. It may be a file alone.
        if (GoatBotQueueCalls.isOnThisPhone(entryId) && queueCalls != null) return onQueue(entryId, queueCalls.retry) { refresh() }
        val trimmed = target.text.trim()
        if (trimmed.isEmpty()) return
        update { it.copy(isSending = true, actionErrorMessage = null) }
        scope.launch(quoteContext(target.quote)) {
            try {
                writeMutex.withLock {
                    when (val result = service.sendMessage(trimmed)) {
                        is M4CResult.Failure -> update { it.copy(actionErrorMessage = result.error.message) }
                        is M4CResult.Success -> {
                            discardedEntryIds.add(entryId)
                            applySnapshot(result.value)
                        }
                    }
                }
            } finally {
                update { it.copy(isSending = false) }
            }
        }
    }

    /** Moves a failed or waiting message back into the composer. */
    fun edit(entryId: String) {
        val target = message(entryId)?.takeIf { it.canReturnToComposer } ?: return
        val now = state()
        if (now.preparingAttachments || now.composerText.isNotBlank() || now.attachments.isNotEmpty() || now.composerQuote != null) {
            update { it.copy(draftOccupiedAlertVisible = true) }
            return
        }
        if (target.isHeldByComputer && queueCalls != null) {
            // Its quote shows beside the text and stays with the message on the computer.
            update {
                it.withoutFind().copy(
                    composerText = ComposerContextDisplay.forDraft(target.text),
                    composerTarget = null,
                    editingQueuedId = target.id,
                    editingQueuedThreadId = now.snapshot?.activeThreadId,
                    editingQueuedQuote = target.quote,
                    actionErrorMessage = null,
                )
            }
            return
        }
        val draftKey = now.snapshot?.draftKey
        withdraw(target) {
            discardedEntryIds.add(entryId)
            // The words go back to their chat and with the bot they were written to, never to this chat's bot instead.
            drafts.giveBack(draftKey, ComposerContextDisplay.forDraft(target.text), target.routedTo, target.quote)
        }
    }

    fun cancelEdit() = update { if (it.editingQueuedId == null) it else it.copy(editingQueuedId = null, editingQueuedQuote = null, composerText = "") }

    /** Sends the composer's text as the new text of the held message. False when no message is being edited. */
    fun saveEdit(): Boolean {
        val now = state()
        val inputId = now.editingQueuedId ?: return false
        val snapshot = now.snapshot
        val calls = queueCalls
        val rawThreadId = snapshot?.activeThreadId
        // Once the computer started on the message, only the person can tell whether the text should follow as a second one.
        if (calls == null || rawThreadId == null || message(inputId)?.isHeldByComputer != true) {
            update { it.copy(editingQueuedId = null, editingQueuedQuote = null, actionErrorMessage = ALREADY_STARTED) }
            return true
        }
        val written = now.composerText
        val threadId = HostScopedThreadId.format(snapshot.environmentId, rawThreadId)
        update { it.copy(isSending = true, actionErrorMessage = null) }
        scope.launch {
            try {
                writeMutex.withLock {
                    val typed = ComposerContextWire.expandCapabilities(written.trim())
                    if (typed == null) {
                        update { it.copy(actionErrorMessage = ComposerContextWire.REFUSED) }
                        return@withLock
                    }
                    // A quote that was written above the words is part of the text the computer holds.
                    val text = QuotedReplies.written(now.editingQueuedQuote?.takeIf { it.isWrittenInText }, typed)
                    val failure = GoatBotQueueCalls.failure(calls.edit(threadId, inputId, text))
                    // The queue may have changed elsewhere, so the chat is read again.
                    if (failure != null) refresh()
                    update {
                        when {
                            failure != null -> it.copy(actionErrorMessage = failure)
                            it.editingQueuedId != inputId -> it
                            else -> it.copy(
                                editingQueuedId = null,
                                editingQueuedQuote = null,
                                composerText = if (it.composerText == written) "" else it.composerText,
                                sendGeneration = it.sendGeneration + 1,
                            )
                        }
                    }
                }
            } finally {
                update { it.copy(isSending = false) }
            }
        }
        return true
    }

    fun discard(entryId: String) = withdraw(message(entryId)) { if (discardedEntryIds.add(entryId)) update { it } }

    /** Takes a waiting message out of its queue before [then]. It stays on screen when that fails, because it will go out. */
    private fun withdraw(target: GoatBotEntry.User?, then: () -> Unit) {
        val waits = target != null && (target.delivery == GoatBotDelivery.QUEUED || GoatBotQueueCalls.isOnThisPhone(target.id))
        if (waits && queueCalls != null) onQueue(target!!.id, queueCalls.cancel, then) else then()
    }

    private fun onQueue(entryId: String, call: suspend (threadId: String, entryId: String) -> CoreActionResult, then: () -> Unit) {
        val snapshot = state().snapshot ?: return
        val threadId = HostScopedThreadId.format(snapshot.environmentId, snapshot.activeThreadId ?: return)
        scope.launch {
            val failure = GoatBotQueueCalls.failure(call(threadId, entryId))
            if (failure == null) then() else update { it.copy(actionErrorMessage = failure) }
        }
    }

    private companion object {
        const val ALREADY_STARTED = "This message is no longer waiting. Send again to post your text as a new message."
    }
}

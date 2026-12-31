package si.goat.mobile.features.bots.chat

internal val GoatBotFullSnapshot.isReachable: Boolean get() = isOnline && availability == GoatBotAvailability.READY

/**
 * Moves the conversation on while a load or a change is still on its way. The lists on screen wait for that result.
 * During a change so does whether the computer is online, because the reload after a reconnect starts with the update that
 * finds the chat offline. During a load that reload is already on its way.
 */
internal fun GoatBotFullUiState.withConversationOf(next: GoatBotFullSnapshot, isWriting: Boolean): GoatBotFullUiState {
    val shown = snapshot
    val reached = if (isWriting && shown != null) shown else next
    if (shown == null || shown.activeThreadId != next.activeThreadId) {
        // Whether a chat is empty is known once its page arrived, and then the load is over.
        if (next.entries.isEmpty()) return this
        return copy(loadState = GoatBotLoadState.Loaded(next.copy(isOnline = reached.isOnline, availability = reached.availability)))
    }
    val entries = when {
        // The computer starts the thread anew. What it sends next takes the place of what shows.
        next.entries.isEmpty() -> shown.entries
        isWriting -> next.entries.filterNot { entry -> entry is GoatBotEntry.User && isBeingSent(entry) && shown.entries.none { it.id == entry.id } }
        else -> next.entries
    }
    return copy(
        loadState = GoatBotLoadState.Loaded(
            shown.copy(
                isOnline = reached.isOnline, availability = reached.availability,
                entries = entries, activeRunId = next.activeRunId, activeWork = next.activeWork, workTasks = next.workTasks,
                face = next.face,
                attachmentsSupported = next.attachmentsSupported,
                attachmentRelayUnavailable = next.attachmentRelayUnavailable,
                hasMoreHistory = next.hasMoreHistory, historyFailed = next.historyFailed,
            ),
        ),
    )
}

/** The text of a message being sent is still in the message box. */
private fun GoatBotFullUiState.isBeingSent(entry: GoatBotEntry.User): Boolean =
    GoatBotQueueCalls.isOnThisPhone(entry.id) || (isSending && entry.text.isNotBlank() && entry.text.trim() == composerText.trim())

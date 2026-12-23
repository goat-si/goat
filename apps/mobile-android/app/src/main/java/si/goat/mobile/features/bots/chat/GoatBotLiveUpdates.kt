package si.goat.mobile.features.bots.chat

/**
 * Moves the conversation on while a load or a change is still on its way. Everything else on screen waits for that result,
 * also whether the computer is online: the reload after a reconnect starts with the update that finds the chat offline.
 */
internal fun GoatBotFullUiState.withConversationOf(next: GoatBotFullSnapshot, isWriting: Boolean): GoatBotFullUiState {
    val shown = snapshot
    if (shown == null || shown.activeThreadId != next.activeThreadId) {
        // Whether a chat is empty is known once its page arrived, and then the load is over.
        if (next.entries.isEmpty()) return this
        val opened = if (shown == null) next else next.copy(isOnline = shown.isOnline, availability = shown.availability)
        return copy(loadState = GoatBotLoadState.Loaded(opened))
    }
    // The text of a message being sent is still in the message box.
    val entries = if (!isWriting) next.entries else next.entries.filterNot { entry ->
        entry is GoatBotEntry.User && GoatBotQueueCalls.isOnThisPhone(entry.id) && shown.entries.none { it.id == entry.id }
    }
    return copy(
        loadState = GoatBotLoadState.Loaded(
            shown.copy(
                entries = entries, activeRunId = next.activeRunId, activeWork = next.activeWork, workTasks = next.workTasks,
                hasMoreHistory = next.hasMoreHistory, historyFailed = next.historyFailed,
            ),
        ),
    )
}

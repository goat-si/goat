package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.features.threads.detail.mergeLinkedPrompt
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatEntryKey

/** Shows the chat of the thread that opened this bot, and puts the text of its link into the message box. Once per tap. */
@Composable
internal fun GoatBotOpenRequestEffect(
    navigator: GoatNavigator,
    route: GoatRoute.GoatBot,
    viewModel: GoatBotFullViewModel,
    snapshot: GoatBotFullSnapshot?,
) {
    val request = navigator.state.botChatRequest ?: return
    // While pages change, the one below is still composed and can be the same bot.
    val entryKey = LocalGoatEntryKey.current
    if (entryKey != null && navigator.stack.lastOrNull()?.key != entryKey) return
    val target = request.target
    // GOAT's own chat can be open without its id. Then the chat itself says which bot it is.
    if ((route.botId ?: snapshot?.botId) != target.botId) return
    if ((route.rosterEnvironmentId ?: snapshot?.environmentId) != target.environmentId) return
    LaunchedEffect(viewModel, request) {
        if (navigator.state.botChatRequest != request) return@LaunchedEffect
        navigator.state.botChatRequest = null
        target.threadId?.let(viewModel::openChat)
        request.prompt?.let(viewModel::addLinkedPrompt)
    }
}

/** Adds the text of a link to the draft of the chat the link opens, once that chat is on screen. A chat that does not open leaves the text in the shown one. */
internal fun GoatBotFullViewModel.addLinkedPrompt(prompt: String) {
    fun GoatBotFullUiState.isSettled() = snapshot?.draftKey != null && !isSwitchingChat
    viewModelScope.launch {
        while (!uiState.value.isSettled()) uiState.first { it.isSettled() }
        updateComposer(mergeLinkedPrompt(uiState.value.composerText, prompt))
    }
}

private const val MAX_JUMP_PAGES = 60
private const val JUMP_LOAD_TIMEOUT_MS = 20_000L

/** How long the message stays the one to scroll to, so the list can lay it out first. */
private const val JUMP_HOLD_MS = 500L

/** The message a search hit wants shown in [threadId], once the chat has loaded far enough to hold it. */
@Composable
internal fun rememberGoatBotMessageJump(viewModel: GoatBotFullViewModel, threadId: String?): String? {
    val requests by ThreadPendingJumps.requests.collectAsStateWithLifecycle()
    val messageId = threadId?.let { requests[it] }
    var found by remember(threadId, messageId) { mutableStateOf<String?>(null) }
    LaunchedEffect(viewModel, threadId, messageId) {
        if (threadId == null || messageId == null) return@LaunchedEffect
        try {
            viewModel.loadUntilHeld(threadId, messageId)?.let {
                found = it
                delay(JUMP_HOLD_MS)
            }
        } finally {
            ThreadPendingJumps.finish(threadId, messageId)
        }
    }
    return found
}

/** Loads earlier pages until the chat holds the message, and gives the id of its entry. Null when it does not have it. */
private suspend fun GoatBotFullViewModel.loadUntilHeld(threadId: String, wantedId: String): String? {
    repeat(MAX_JUMP_PAGES) {
        val state = withTimeoutOrNull(JUMP_LOAD_TIMEOUT_MS) {
            uiState.first { it.snapshot?.activeThreadId == threadId && it.snapshot?.entries?.isNotEmpty() == true && !it.isSwitchingChat && !it.isLoadingOlderHistory }
        } ?: return null
        val entries = state.snapshot?.entries.orEmpty()
        val entryId = ThreadItemIds.rowOf(threadId, wantedId)
        if (entries.any { it.id == entryId }) return entryId
        if (state.snapshot?.hasMoreHistory != true) return null
        loadOlderHistory()
        val next = uiState.first { !it.isLoadingOlderHistory }
        // A page that did not come would be asked for again and again.
        if (next.snapshot?.entries?.size == entries.size) return null
    }
    return null
}

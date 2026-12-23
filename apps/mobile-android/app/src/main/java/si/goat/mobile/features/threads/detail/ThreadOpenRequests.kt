package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.newtask.PROMPT_LINK_MAX_PROMPT_LENGTH
import si.goat.mobile.features.threads.newtask.sanitizeLinkedPrompt
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.navigation.LocalGoatNavigator

/** Messages to show once their thread has them: a search hit can be older than the pages that are loaded. */
internal object ThreadPendingJumps {
    private val _requests = MutableStateFlow<Map<String, String>>(emptyMap())
    val requests: StateFlow<Map<String, String>> = _requests.asStateFlow()

    fun request(rawThreadId: String, messageId: String) = _requests.update { it + (rawThreadId to messageId) }
    fun finish(rawThreadId: String, messageId: String) = _requests.update { if (it[rawThreadId] == messageId) it - rawThreadId else it }
}

/** The prompt of a thread link as RN reads it: no hidden characters, and nothing at all when it is too long. */
internal fun threadLinkPrompt(raw: String?): String? =
    raw?.takeIf { it.length <= PROMPT_LINK_MAX_PROMPT_LENGTH }?.let { sanitizeLinkedPrompt(it).text }?.ifBlank { null }

/** The draft with a linked prompt in it. The person's own text stays, and the same prompt is never added twice. */
internal fun mergeLinkedPrompt(draft: String, prompt: String): String {
    val text = prompt.trim()
    return when {
        text.isEmpty() || text in draft -> draft
        draft.isBlank() -> text
        else -> draft.trimEnd() + "\n\n" + text
    }
}

/** Takes the prompt a link opened this thread with, once per opening. */
@Composable
internal fun ThreadLinkedPromptEffect(session: ThreadScreenSession) {
    val entryKey = LocalGoatEntryKey.current ?: return
    val route = LocalGoatNavigator.current.stack.firstOrNull { it.key == entryKey }?.route as? GoatRoute.Thread ?: return
    val prompt = route.prompt ?: return
    LaunchedEffect(session, route) {
        if (!session.takeLinkedPrompt(route)) return@LaunchedEffect
        session.viewModel.uiState.first { it.hasSnapshot }
        val draft = session.viewModel.uiState.value.draftText
        val merged = mergeLinkedPrompt(draft, prompt)
        if (merged != draft) session.viewModel.updateDraftText(merged)
    }
}

/** Loads earlier pages until the wanted message is there, opens the fold that hides it, and scrolls to it. */
@Composable
internal fun ThreadPendingJumpEffect(threadKey: String, controller: ThreadFeedController, listState: LazyListState) {
    val rawThreadId = HostScopedThreadId.parse(threadKey).threadId
    val requests by ThreadPendingJumps.requests.collectAsStateWithLifecycle()
    val messageId = requests[rawThreadId] ?: return
    LaunchedEffect(controller, messageId) {
        try {
            controller.findMessageRow(messageId)?.let { index -> listState.scrollToItem(index) }
        } finally {
            ThreadPendingJumps.finish(rawThreadId, messageId)
        }
    }
}

private const val MAX_JUMP_PAGES = 60
private const val JUMP_PAGE_TIMEOUT_MS = 65_000L // Longer than a page may take on a slow connection.

/** The message's place counted from the newest row, or null when the thread does not have it. */
internal suspend fun ThreadFeedController.findMessageRow(messageId: String): Int? {
    uiState.first { it.presentation !is ThreadContentPresentation.Loading }
    repeat(MAX_JUMP_PAGES) {
        val state = uiState.value
        val rows = state.rows
        val index = rows.asReversed().indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == messageId }
        if (index >= 0) return index
        val fold = rows.filterIsInstance<ThreadFeedRow.RunFold>().firstOrNull { !it.expanded && messageId in it.fold.hiddenEntryIds }
        if (fold != null) {
            toggleRunFold(fold.fold.runId)
            withTimeoutOrNull(JUMP_PAGE_TIMEOUT_MS) { uiState.first { it.rows != rows } }
            return@repeat
        }
        if (!state.hasMoreHistory) return null
        loadOlderHistory()
        if (!awaitOlderLoad(state.olderLoads)) return null
    }
    return null
}

/** One load can bring several pages. Each of them gets its own time. */
private suspend fun ThreadFeedController.awaitOlderLoad(loadsBefore: Int): Boolean {
    while (true) {
        val start = uiState.value.historyStart
        val next = withTimeoutOrNull(JUMP_PAGE_TIMEOUT_MS) { uiState.first { it.olderLoads != loadsBefore || it.historyStart != start } } ?: return false
        if (next.olderLoads != loadsBefore) return next.olderHistory != ThreadOlderHistory.FAILED
    }
}

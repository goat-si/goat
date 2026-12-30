package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadFeedItem

/** [entries] are newest first. */
internal data class ComputerUseHistoryState(
    val entries: List<ThreadFeedItem> = emptyList(),
    val hasMore: Boolean = true,
    val isLoading: Boolean = false,
    val hasFailed: Boolean = false,
)

/**
 * Every call that used a computer, a browser or a phone in one thread, also those of turns the feed has not loaded (iOS
 * `ThreadComputerUseHistory.swift`). It reads the log by itself and leaves the feed as it is.
 */
internal class ThreadComputerUseHistory(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val scope: CoroutineScope,
    shown: List<ThreadFeedItem>,
) {
    private val _state = MutableStateFlow(ComputerUseHistoryState(entries = shown.filter(::isComputerUse)))
    val state: StateFlow<ComputerUseHistoryState> = _state.asStateFlow()
    private var before = NEWEST

    /** Reads on until something new shows, the log ends, or [MAX_PAGES] pages held nothing. */
    fun loadEarlier() {
        val now = _state.value
        if (now.isLoading || !now.hasMore) return
        _state.update { it.copy(isLoading = true, hasFailed = false) }
        scope.launch {
            var isAnswered = false
            try {
                isAnswered = load()
            } finally {
                _state.update { it.copy(isLoading = false, hasFailed = !isAnswered) }
            }
        }
    }

    private suspend fun load(): Boolean {
        repeat(MAX_PAGES) {
            val params = JSONObject().put("before", before).put("limit", PAGE_LINES)
            val answer = try {
                callThreadHost(coreClient, threadKey, "read_page", params)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            }
            val page = LiveGoatCoreClientFeedParser.parseThreadPage((answer as? CoreValueResult.Success ?: return false).value.toString())
            val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
            // A page that leads no further would be read for ever.
            val goesOn = page.hasMore && oldest != null && oldest in 2 until before
            if (oldest != null) before = oldest
            var isNew = false
            _state.update { state ->
                val known = state.entries.mapTo(HashSet()) { it.id }
                val found = page.items.filter { isComputerUse(it) && it.id !in known }
                isNew = found.isNotEmpty()
                state.copy(entries = (state.entries + found).sortedByDescending { it.seq ?: Long.MAX_VALUE }, hasMore = goesOn)
            }
            if (isNew || !goesOn) return true
        }
        return true
    }

    private companion object {
        const val PAGE_LINES = 100
        const val MAX_PAGES = 10

        /** Number.MAX_SAFE_INTEGER, the largest line number the wire takes. */
        const val NEWEST = 9_007_199_254_740_991L
    }
}

private fun isComputerUse(item: ThreadFeedItem): Boolean = item.toolCall != null && when (resolveWorkLogGlyph(item)) {
    WorkLogMicroGlyphKind.COMPUTER, WorkLogMicroGlyphKind.BROWSER, WorkLogMicroGlyphKind.PHONE -> true
    else -> false
}

@Composable
internal fun ThreadComputerUseHistorySlot(coreClient: GoatCoreClient, threadKey: String, viewModel: ThreadViewModel, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val history = remember(coreClient, threadKey) { ThreadComputerUseHistory(coreClient, threadKey, scope, viewModel.uiState.value.items) }
    LaunchedEffect(history) { history.loadEarlier() }
    val state by history.state.collectAsStateWithLifecycle()
    ThreadComputerUseHistoryDialog(state, history::loadEarlier, onDismiss)
}

@Composable
internal fun ThreadComputerUseHistoryDialog(state: ComputerUseHistoryState, onLoadEarlier: () -> Unit, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss, containerColor = colors.card,
        title = { Text(stringResource(R.string.w11f_mount_computer_use_history), color = colors.foreground) },
        text = {
            LazyColumn(
                Modifier.fillMaxWidth().heightIn(max = 360.dp).testTag("computer_use_history"),
                verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(vertical = 4.dp),
            ) {
                items(state.entries, key = { "entry:${it.id}" }) { item ->
                    Text("${item.timestampLabel} · ${resolveWorkLogRowLabel(item, expanded = false)}", style = PendingNoteStyle, color = colors.foreground)
                }
                item(key = "end") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        when {
                            state.isLoading -> Text(stringResource(R.string.b26_history_loading), style = PendingNoteStyle, color = colors.foregroundMuted)
                            state.hasFailed -> {
                                Text(stringResource(R.string.b26_history_failed), style = PendingNoteStyle, color = colors.foregroundMuted)
                                GoatPillButton(stringResource(R.string.action_retry), onClick = onLoadEarlier)
                            }
                            state.hasMore -> GoatPillButton(stringResource(R.string.b26_history_earlier), onClick = onLoadEarlier)
                            state.entries.isEmpty() -> Text(stringResource(R.string.b26_history_empty), style = PendingNoteStyle, color = colors.foregroundMuted)
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close), color = colors.foreground) } },
    )
}

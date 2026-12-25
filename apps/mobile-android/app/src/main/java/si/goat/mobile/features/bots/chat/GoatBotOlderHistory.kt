package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.withFrameNanos

/**
 * Asks for older messages for as long as the start of the loaded ones is on screen and the chat has more. The end of a load counts by itself:
 * a page of tool calls leaves the rows and the place as they were, and a short one does not fill the screen.
 */
@Composable
internal fun GoatBotOlderHistoryEffect(list: LazyListState, transcript: GoatBotTranscriptState, onLoad: () -> Unit) {
    val isAtStart by remember(list) { derivedStateOf { list.isNearStart() } }
    val mayLoad = transcript.hasMoreHistory && !transcript.isLoadingOlderHistory && !transcript.olderHistoryFailed && transcript.hasAnyRows
    val load by rememberUpdatedState(onLoad)
    LaunchedEffect(list, isAtStart, mayLoad, transcript.settledRows.firstOrNull()?.key) {
        if (!isAtStart || !mayLoad) return@LaunchedEffect
        // Rows that came with this change are laid out by the next frame, and can have moved the start away.
        withFrameNanos { }
        if (list.isNearStart()) load()
    }
}

/** The list is laid out from its newest end, so forward is towards older rows. The row before the last asks already. */
private fun LazyListState.isNearStart(): Boolean {
    val info = layoutInfo
    if (info.totalItemsCount == 0) return false
    return !canScrollForward || (firstVisibleItemIndex > 0 && (info.visibleItemsInfo.lastOrNull()?.index ?: -1) >= info.totalItemsCount - 2)
}

package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import kotlin.math.abs
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.features.threads.detail.FeedPlace
import si.goat.mobile.features.threads.detail.FeedRowOnScreen
import si.goat.mobile.features.threads.detail.ROWS_COMPOSE_SEARCHES
import si.goat.mobile.features.threads.detail.feedPlaceAfter

/** Pixels from the newest end that still count as reading it. */
internal const val GOAT_BOT_END_SLOP_PX: Int = 24
private const val EMPTY_VIEWPORT_GRACE_MS = 64L
private const val STREAMING_KEY_PREFIX = "streaming-"

/**
 * Decides whether the bot chat follows new messages (iOS GoatBotChatScrollAnchor.swift). It follows only while the person
 * reads the newest end, and lets go as soon as they scroll away, even inside the newest reply. The list is reversed, so
 * index 0 is the newest row.
 */
@Stable
internal class GoatBotScrollAnchor(private val list: LazyListState) {
    private val atNewestEnd: Boolean
        get() = list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset <= GOAT_BOT_END_SLOP_PX

    /** Starts from where the list is, because a chat that is opened again gets its old place back. */
    var followsNewest by mutableStateOf(Snapshot.withoutReadObservation { atNewestEnd })
        private set

    private var keys: List<String> = emptyList()
    private var goesToNewest = 0

    /**
     * Takes the keys of the changed rows, newest first, after composition and before layout. A long gap that fills moves the rows that are read
     * further than Compose follows them, and it can fill right at the edge of the screen.
     */
    fun commit(next: List<String>) {
        val before = keys
        keys = next
        if (before.isEmpty() || next.isEmpty() || before == next || followsNewest || goesToNewest > 0) return
        val shown = list.layoutInfo.visibleItemsInfo.filter { it.offset + it.size > 0 }.map { FeedRowOnScreen(it.key, it.index, it.offset, it.size) }
        val edge = shown.firstOrNull() ?: return
        // The settled reply takes the place of the one that was written, see [takeOver].
        if ((edge.key as? String)?.startsWith(STREAMING_KEY_PREFIX) == true) return
        val target = feedPlaceAfter(before, next, FeedPlace(list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset), shown) ?: return
        val isFollowed = next[target.index] == edge.key && abs(target.index - edge.index) <= ROWS_COMPOSE_SEARCHES
        if (target != FeedPlace.End && !isFollowed) list.requestScrollToItem(target.index, target.offset)
    }

    suspend fun jumpToNewest() {
        followsNewest = true
        list.scrollToItem(0)
    }

    /** The button to the end. An animation can stop short of rows that came in on the way. */
    suspend fun goToNewest() {
        // A second tap ends the first animation while its own runs.
        goesToNewest += 1
        try {
            list.animateScrollToItem(0)
            if (!atNewestEnd) list.scrollToItem(0)
            followsNewest = true
        } finally {
            goesToNewest -= 1
        }
    }

    suspend fun jumpTo(index: Int) {
        list.scrollToItem(index)
        followsNewest = atNewestEnd
    }

    /** An inserted row moves the end away without a scroll, so only a scroll may let go. */
    suspend fun trackReader() = snapshotFlow { atNewestEnd to list.isScrollInProgress }.collect { (atEnd, scrolling) ->
        if (atEnd) followsNewest = true else if (scrolling) followsNewest = false
    }

    /**
     * Shows the settled reply where the streaming one was. The two can end differently, so the place is measured from the
     * start of the reply, where both have the same text.
     */
    suspend fun takeOver(index: Int, size: Int, offset: Int) {
        list.scrollToItem(index, offset)
        val settled = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == index }?.size ?: return
        if (settled != size) list.scrollToItem(index, offset + settled - size)
    }

    /** Text added below the reader's place in the growing reply would push that place up the screen. */
    suspend fun holdWhileGrowing(streamingKey: String) {
        var last: Int? = null
        snapshotFlow { list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == streamingKey }?.size }
            .distinctUntilChanged()
            .collect { size ->
                val grown = if (size != null) size - (last ?: size) else 0
                last = size
                if (grown > 0 && !followsNewest) list.dispatchRawDelta(grown.toFloat())
            }
    }

    /**
     * Opens a folded row that grows by [grownPx]. The list keeps the lower end of a row in place, so the place moves with it
     * in the same frame and the first line stays under the reader's eyes.
     */
    fun openKeepingTop(grownPx: Int, open: () -> Unit) {
        followsNewest = false
        list.requestScrollToItem(list.firstVisibleItemIndex, list.firstVisibleItemScrollOffset + grownPx)
        open()
    }

    /** A list that shows nothing while it has rows is put back on a row. */
    suspend fun recoverEmptyViewport() = snapshotFlow { showsNothing() }.distinctUntilChanged().collectLatest { empty ->
        if (!empty) return@collectLatest
        delay(EMPTY_VIEWPORT_GRACE_MS)
        if (!showsNothing()) return@collectLatest
        list.scrollToItem(list.firstVisibleItemIndex.coerceIn(0, list.layoutInfo.totalItemsCount - 1))
        delay(EMPTY_VIEWPORT_GRACE_MS)
        if (showsNothing()) jumpToNewest()
    }

    private fun showsNothing(): Boolean {
        val info = list.layoutInfo
        return info.totalItemsCount > 0 && info.viewportSize.height > 0 && info.visibleItemsInfo.isEmpty()
    }
}

/** Keeps the list in place through the transcript's changes. [replyIndex] is the list index of the newest settled reply. */
@Composable
internal fun GoatBotScrollAnchorEffects(
    anchor: GoatBotScrollAnchor,
    list: LazyListState,
    /** The keys of the list, newest first. */
    keys: List<String>,
    tailKey: String?,
    streamingKey: String?,
    replyIndex: Int,
    jumpHeld: Boolean,
) {
    SideEffect { anchor.commit(keys) }
    LaunchedEffect(anchor) { anchor.trackReader() }
    LaunchedEffect(anchor) { anchor.recoverEmptyViewport() }
    LaunchedEffect(anchor, streamingKey) { streamingKey?.let { anchor.holdWhileGrowing(it) } }
    var previousTail by remember { mutableStateOf<String?>(null) }
    var previousStreaming by remember { mutableStateOf<String?>(null) }
    // Read while composing the change, when the list still has the layout the person saw before it.
    val streamed = remember(tailKey) {
        Snapshot.withoutReadObservation { list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == previousStreaming } }
    }
    LaunchedEffect(tailKey) {
        val before = previousTail
        previousTail = tailKey
        previousStreaming = streamingKey
        if (before == null || before == tailKey || jumpHeld) return@LaunchedEffect
        when {
            anchor.followsNewest -> anchor.jumpToNewest()
            // The finished reply has another key than the streaming one, so the list cannot match them itself.
            streamingKey == null && streamed != null && replyIndex >= 0 -> anchor.takeOver(replyIndex, streamed.size, -streamed.offset)
        }
    }
}

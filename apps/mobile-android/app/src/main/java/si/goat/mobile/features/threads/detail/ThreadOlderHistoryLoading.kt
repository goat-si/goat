package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.InheritedHistory
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.ThreadDetailSnapshot

/** Where the loaded part of a thread begins. It changes with every earlier page, also with one that has nothing to show. */
internal fun historyStart(thread: ThreadDetailSnapshot?, inherited: InheritedHistory?): String =
    "${thread?.oldestSeq}|${thread?.items?.lastOrNull()?.id}|${inherited?.items?.size}|${inherited?.nextCursor}"

/**
 * Loads earlier pages of one open thread until the list shows a row more at its old end. Most lines of a long turn end up inside a
 * closed fold, and a page of those changes nothing a person could scroll to.
 */
internal class ThreadOlderHistoryLoading(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val thread: StateFlow<ThreadDetailSnapshot?>,
    private val extras: ThreadFeedExtrasController,
    private val feed: StateFlow<ThreadFeedUiState>,
    /** The second value is true when a load is over and another one may start. */
    private val show: (ThreadOlderHistory, Boolean) -> Unit,
) {
    private val isRunning = AtomicBoolean(false)
    private val hasMore: Boolean get() = thread.value?.hasMoreHistory == true || extras.hasMoreInherited

    /** [isWanted]: whether the person still looks at the old end after [MAX_PAGES_WITHOUT_A_ROW] pages. */
    fun load(isWanted: () -> Boolean) {
        if (!isRunning.compareAndSet(false, true)) return
        show(ThreadOlderHistory.LOADING, false)
        scope.launch {
            var outcome = ThreadOlderHistory.FAILED
            try {
                if (loadUntilARowShows(isWanted)) outcome = ThreadOlderHistory.IDLE
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // The row at the top of the feed offers Retry.
            } finally {
                isRunning.set(false)
                show(outcome, true)
            }
        }
    }

    private suspend fun loadUntilARowShows(isWanted: () -> Boolean): Boolean {
        var pages = 0
        while (true) {
            val before = filterVisibleFeedRows(feed.value.rows)
            if (!loadPage()) return false
            if (!hasMore) return true
            // The rows are made from the thread a moment later.
            val now = withTimeoutOrNull(FOLLOWS_MS) { feed.first { it.historyStart == start() } } ?: return true
            val rows = filterVisibleFeedRows(now.rows)
            if (rows.size > before.size || rows.firstOrNull()?.key != before.firstOrNull()?.key) return true
            pages += 1
            if (pages >= MAX_PAGES_WITHOUT_A_ROW && !isWanted()) return true
        }
    }

    /** False when it failed, or when nothing came of it: a spinner that nobody ends helps nobody. */
    private suspend fun loadPage(): Boolean {
        val start = start()
        val before = thread.value
        val ownIsLoaded = before?.hasMoreHistory != true && extras.hasMoreInherited
        var result = if (ownIsLoaded) extras.loadOlderInherited() else coreClient.loadOlderThreadHistory(threadId)
        if (!ownIsLoaded && result == CoreActionResult.Accepted && before != null && extras.hasMoreInherited && ownLogHadNothing(before)) result = extras.loadOlderInherited()
        if (result != CoreActionResult.Accepted) return false
        return withTimeoutOrNull(FOLLOWS_MS) { merge(thread, extras.changes).first { !hasMore || start() != start } } != null || !hasMore || start() != start
    }

    private fun start() = historyStart(thread.value, extras.inheritedHistory)

    /**
     * The computer's "there is more" can mean only the part a fork inherited, and then the thread's own log adds nothing.
     * The app shows a copy of the thread that follows a moment later, so this waits until the copy has the answer.
     */
    private suspend fun ownLogHadNothing(before: ThreadDetailSnapshot): Boolean {
        val oldest = before.items.lastOrNull()?.id
        val after = withTimeoutOrNull(FOLLOWS_MS) {
            thread.first { it?.hasMoreHistory != true || it.items.lastOrNull()?.id != oldest || it.oldestSeq != before.oldestSeq }
        }
        return after != null && !after.hasMoreHistory && after.items.lastOrNull()?.id == oldest
    }

    private companion object {
        const val FOLLOWS_MS = 2_000L
        const val MAX_PAGES_WITHOUT_A_ROW = 8
    }
}

/** Asks for the page before the oldest row for as long as that row is on screen and the thread has more. */
@Composable
internal fun ThreadOlderHistoryEffect(listState: LazyListState, feed: ThreadFeedUiState, controller: ThreadFeedController) {
    val isAtOldEnd by remember(listState) { derivedStateOf { listState.isAtOldEnd() } }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // The list keeps its last place when the page is left, and the load goes on without the page.
    val isShown = remember(listState) { AtomicBoolean(true) }
    DisposableEffect(listState) {
        isShown.set(true)
        onDispose { isShown.set(false) }
    }
    val mayLoad = feed.hasMoreHistory && feed.olderHistory == ThreadOlderHistory.IDLE
    // A finished load counts by itself: it can leave the rows, the place and everything else as they were.
    LaunchedEffect(controller, isAtOldEnd, mayLoad, feed.olderLoads, feed.rows.firstOrNull()?.key) {
        if (!isAtOldEnd || !mayLoad) return@LaunchedEffect
        // Rows that came with this change are laid out by the next frame, and can have moved the end away.
        withFrameNanos { }
        if (listState.isAtOldEnd()) controller.loadOlderHistory { isShown.get() && lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) && listState.isAtOldEnd() }
    }
}

/** The list is laid out from the bottom up, so forward is towards older rows. */
private fun LazyListState.isAtOldEnd() = layoutInfo.totalItemsCount > 0 && !canScrollForward

/** One line of the log that no page can carry. */
@Composable
internal fun ThreadTooLargeLineRow() {
    Text(
        text = stringResource(R.string.b25h_message_too_large), style = PendingNoteStyle, color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
    )
}

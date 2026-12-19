package si.goat.mobile.features.pullrequests.list

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.distinctUntilChanged

/**
 * RN `onEndReached` with `onEndReachedThreshold={0.5}` (PullRequestsScreen.tsx:258-259): the next page loads once the
 * end of the list is within half a screen, including when a short first page leaves the end on screen.
 */
internal object PullRequestListPaging {
    /** Whether the last of [totalItems] rows is within half the visible rows of the last visible one. */
    fun nearEnd(lastVisibleIndex: Int?, visibleCount: Int, totalItems: Int): Boolean {
        if (lastVisibleIndex == null || totalItems == 0) return false
        return lastVisibleIndex >= totalItems - 1 - maxOf(1, visibleCount / 2)
    }
}

/** Calls [onEndReached] each time the list comes near its end while another page can load. */
@Composable
internal fun LoadMoreOnEndReached(listState: LazyListState, canLoadMore: Boolean, onEndReached: () -> Unit) {
    val canLoad by rememberUpdatedState(canLoadMore)
    val load by rememberUpdatedState(onEndReached)
    LaunchedEffect(listState) {
        snapshotFlow {
            val layout = listState.layoutInfo
            canLoad && PullRequestListPaging.nearEnd(
                lastVisibleIndex = layout.visibleItemsInfo.lastOrNull()?.index,
                visibleCount = layout.visibleItemsInfo.size,
                totalItems = layout.totalItemsCount,
            )
        }
            .distinctUntilChanged()
            .collect { reached -> if (reached) load() }
    }
}

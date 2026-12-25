package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.withFrameNanos
import androidx.compose.foundation.lazy.LazyListItemInfo
import androidx.compose.foundation.lazy.LazyListLayoutInfo
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import kotlin.math.abs
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first

/** A place in the feed: the row at the lower edge, counted from the newest, and how much of it is below that edge. */
internal data class FeedPlace(val index: Int, val offset: Int) {
    companion object {
        val End = FeedPlace(0, 0)
    }
}

/** A row on screen. [offset] is the distance of its lower end from the lower edge, negative below it. [size] is its height. */
internal data class FeedRowOnScreen(val key: Any, val index: Int, val offset: Int, val size: Int = 0)

/** Compose looks for the row at the edge only among the rows near its old index. */
internal const val ROWS_COMPOSE_SEARCHES = 90
private const val BLANK_GRACE_MS = 64L

/**
 * Where the list belongs after its rows changed from [before] to [after], both newest first. A person at the end stays there. Anybody
 * else keeps the lowest row on screen that is still in the list exactly where it was. When nothing on screen is left, the nearest older
 * row comes to the edge. Null when nothing of [before] is left.
 */
internal fun feedPlaceAfter(before: List<String>, after: List<String>, place: FeedPlace, shown: List<FeedRowOnScreen>): FeedPlace? {
    if (after.isEmpty()) return null
    if (place == FeedPlace.End) return FeedPlace.End
    val indexes = HashMap<Any, Int>(after.size)
    after.forEachIndexed { index, key -> indexes[key] = index }
    shown.forEach { row -> indexes[row.key]?.let { return FeedPlace(it, -row.offset) } }
    if (shown.isEmpty()) before.getOrNull(place.index)?.let(indexes::get)?.let { return FeedPlace(it, place.offset) }
    for (index in (shown.lastOrNull()?.index ?: place.index) + 1 until before.size) {
        indexes[before[index]]?.let { return FeedPlace(it, 0) }
    }
    for (index in minOf(place.index, before.lastIndex) downTo 0) {
        // What took the place of the rows on screen comes right after this one.
        indexes[before[index]]?.let { return FeedPlace(minOf(it + 1, after.lastIndex), 0) }
    }
    return null
}

/**
 * Keeps a reader's place while the feed changes. Nothing here moves a person who scrolled away to the end: only [goToEnd] and [showEnd]
 * do, for a tap on the button and for a message sent from the composer.
 *
 * The place is set before the changed rows are laid out, so no frame shows them somewhere else first. It outlives the list, for the time
 * another page covers the thread.
 */
internal class ThreadFeedAnchor {
    private class Kept(val keys: List<String>, val place: FeedPlace, val shown: List<FeedRowOnScreen>)

    private var keys: List<String> = emptyList()

    /** The place while there is no list to hold it: the page is left, or the rows are gone for a moment. */
    private var kept: Kept? = null

    /**
     * The place of a reader before the last change. The list can not show it when too few newer rows are left, but they may come back.
     * Only for a list at rest: where a finger or a fling takes the list is where the person wants to be.
     */
    private var wanted: Kept? = null

    /** The row at the edge when the place was kept. It can come back taller. */
    private var returningRow: FeedRowOnScreen? = null

    /** The layout the last request was made on, for as long as no newer one took it over. */
    private var requestedOn: LazyListLayoutInfo? = null
    private var requestedGrowth = 0
    private var jumpsToEnd = 0

    private val held = LinkedHashMap<Any, FeedRowGrowth>()
    private val holds = mutableIntStateOf(0)

    /** The list key each row has, by the row's own key. */
    private var rowKeys: Map<String, String> = emptyMap()

    /** [rows] newest first, each with a key it keeps for as long as it is in the list. */
    fun keyed(rows: List<ThreadFeedRow>): List<Pair<String, ThreadFeedRow>> =
        deduplicateStableFeedRowKeys(rows, rowKeys).also { keyed -> rowKeys = keyed.associate { (key, row) -> row.key to key } }

    /** Takes the new rows. Runs after composition and before layout. */
    fun commit(list: LazyListState, next: List<String>) {
        if (next.isEmpty()) {
            if (keys.isNotEmpty()) kept = kept ?: now(list)
            keys = next
            return
        }
        val current = if (keys.isEmpty()) null else now(list)
        val isAtRest = !list.isScrollInProgress
        val returning = kept ?: wanted?.takeIf { isAtRest && current != null && it.isOutOfReach(current) }
        val from = returning ?: current
        returningRow = kept?.takeIf { it.place != FeedPlace.End }?.shown?.firstOrNull()?.takeIf { it.offset < 0 }
        kept = null
        keys = next
        wanted = from?.takeIf { it.place != FeedPlace.End && isAtRest && jumpsToEnd == 0 }
        if (from == null || jumpsToEnd > 0) return
        if (returning == null && from.keys == next) return
        val target = feedPlaceAfter(from.keys, next, from.place, from.shown) ?: return
        val isPending = requestedOn != null && requestedOn === list.layoutInfo
        if (target == FeedPlace.End) {
            if (returning != null || from.keys.first() != next.first()) request(list, target)
            return
        }
        val edge = from.shown.firstOrNull()
        // Compose follows the row it has at the edge by itself, and that does not stop a fling.
        val isFollowed = edge != null && edge.index == from.place.index && next[target.index] == edge.key && abs(target.index - edge.index) <= ROWS_COMPOSE_SEARCHES
        if (returning == null && !isPending && isFollowed) return
        val growth = if (isPending) requestedGrowth else 0
        request(list, target.copy(offset = target.offset + growth), growth)
    }

    /** True while the list is at its end only because too little is left below this place. */
    private fun Kept.isOutOfReach(current: Kept): Boolean {
        if (current.place != FeedPlace.End) return false
        val now = current.shown.associateBy { it.key }
        val row = shown.firstOrNull { it.key in now } ?: return shown.none { it.key in current.keys }
        return now.getValue(row.key).offset < row.offset
    }

    /** The page is left. The rows can change before it comes back. */
    fun leave(list: LazyListState) {
        if (keys.isNotEmpty() && kept == null) kept = now(list)
    }

    /** The button to the end. A person who takes hold of the list on the way stays where he is. */
    suspend fun goToEnd(list: LazyListState) {
        jumpsToEnd += 1
        wanted = null
        try {
            list.animateScrollToItem(0)
            if (list.place() != FeedPlace.End) list.scrollToItem(0)
        } finally {
            jumpsToEnd -= 1
        }
    }

    fun showEnd(list: LazyListState) {
        wanted = null
        request(list, FeedPlace.End)
    }

    // ---- Rows that grow ----

    /** True for the row the lower edge cuts. More text in it would push up what is read. */
    fun isCut(list: LazyListState, key: Any): Boolean = Snapshot.withoutReadObservation {
        key == returningRow?.key || list.layoutInfo.visibleItemsInfo.any { it.key == key && it.offset < 0 && list.shows(it) }
    }

    /** For a row that comes back with its place: the height that place was measured with. */
    fun heightBefore(key: Any): Int = returningRow?.takeIf { it.key == key }?.size ?: -1

    fun hold(key: Any, growth: FeedRowGrowth) {
        held[key] = growth
        Snapshot.withoutReadObservation { holds.intValue += 1 }
    }

    /** The row is no longer laid out. It starts anew when it comes back. */
    fun drop(key: Any, growth: FeedRowGrowth) {
        if (held[key] === growth) held.remove(key)
    }

    /**
     * Gives held rows their new height together with the place that goes with it, once nobody scrolls. It waits for the frame: a finger that
     * comes down before the next layout would undo the place and leave the height.
     */
    suspend fun releaseHeldRows(list: LazyListState) =
        snapshotFlow { if (list.isScrollInProgress) -1 else holds.intValue }.collect { count ->
            if (count < 0) {
                wanted = null
                returningRow = null
            } else {
                withFrameNanos { if (!list.isScrollInProgress) release(list) }
            }
        }

    private fun release(list: LazyListState) {
        returningRow = null
        if (held.isEmpty()) return
        val visible = list.layoutInfo.visibleItemsInfo
        var growth = 0
        held.forEach { (key, row) ->
            val grown = row.release()
            if (visible.any { it.key == key && list.shows(it) }) growth += grown
        }
        held.clear()
        val place = list.place()
        // At the end the new text shows, like any other.
        if (growth != 0 && place != FeedPlace.End) request(list, place.copy(offset = place.offset + growth), growth)
    }

    /** A list that shows nothing although it has rows is laid out again at the row where it is. */
    suspend fun recoverBlankList(list: LazyListState) = snapshotFlow { list.showsNothing() }.collectLatest { isBlank ->
        if (!isBlank) return@collectLatest
        delay(BLANK_GRACE_MS)
        snapshotFlow { list.isScrollInProgress }.first { !it }
        if (list.showsNothing()) request(list, FeedPlace(list.firstVisibleItemIndex.coerceIn(0, list.layoutInfo.totalItemsCount - 1), 0))
    }

    private fun request(list: LazyListState, place: FeedPlace, growth: Int = 0) {
        requestedOn = list.layoutInfo
        requestedGrowth = growth
        list.requestScrollToItem(place.index, place.offset)
    }

    private fun now(list: LazyListState) = Kept(
        keys, list.place(),
        list.layoutInfo.visibleItemsInfo.filter(list::shows).map { FeedRowOnScreen(it.key, it.index, it.offset, it.size) },
    )
}

private fun LazyListState.place() = FeedPlace(firstVisibleItemIndex, firstVisibleItemScrollOffset)

/** The gap above a row belongs to it, as in the list's own first visible row. */
private fun LazyListState.shows(row: LazyListItemInfo) = row.offset + row.size + layoutInfo.mainAxisItemSpacing > 0

private fun LazyListState.showsNothing(): Boolean {
    val info = layoutInfo
    return info.totalItemsCount > 0 && info.viewportSize.height > 0 && info.visibleItemsInfo.none { it.size > 0 }
}

@Composable
internal fun ThreadFeedAnchorEffects(anchor: ThreadFeedAnchor, list: LazyListState, keys: List<String>) {
    SideEffect { anchor.commit(list, keys) }
    LaunchedEffect(anchor, list) { anchor.releaseHeldRows(list) }
    LaunchedEffect(anchor, list) { anchor.recoverBlankList(list) }
}

/**
 * Keeps the words still in a row the lower edge cuts. The list is laid out from its end, so a reply that grows would push them up. The
 * row keeps its old height until the new one and the place that goes with it can be laid out together: in the next frame, or when the
 * finger is lifted. A row that can not be held ([canHold]) grows as it likes, but one that is held stays so until then.
 */
internal fun Modifier.keepReadingPlace(list: LazyListState, anchor: ThreadFeedAnchor, key: Any, growth: FeedRowGrowth, canHold: Boolean): Modifier =
    this then Modifier.layout { measurable, constraints ->
        val placeable = measurable.measure(constraints)
        val height = growth.heightFor(placeable.height) { canHold && anchor.isCut(list, key) }
        if (height != placeable.height) anchor.hold(key, growth)
        layout(placeable.width, height) {
            if (height == placeable.height) {
                placeable.place(0, 0)
            } else {
                placeable.placeWithLayer(0, 0) {
                    clip = true
                    shape = UpperPart(height)
                }
            }
        }
    }

private class UpperPart(private val height: Int) : Shape {
    override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density) =
        Outline.Rectangle(Rect(0f, 0f, size.width, height.toFloat()))
}

/** The height a row shows, and the one it waits for. */
internal class FeedRowGrowth(private var shown: Int = -1) {
    private var wanted = -1

    /** Read while measuring, so that a release measures the row again. */
    private val releases = mutableIntStateOf(0)

    fun heightFor(next: Int, isCut: () -> Boolean): Int {
        releases.intValue
        if (shown >= 0 && next != shown && (wanted >= 0 || isCut())) {
            wanted = next
            return shown
        }
        shown = next
        wanted = -1
        return next
    }

    /** Lets the row have its new height and says how much taller that is. */
    fun release(): Int {
        if (wanted < 0) return 0
        val growth = wanted - shown
        shown = wanted
        wanted = -1
        releases.intValue += 1
        return growth
    }
}

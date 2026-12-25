package si.goat.mobile.features.richcontent.selection

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.util.lerp
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

private const val SETTLE_MILLIS = 200

/**
 * Selecting words takes the focus from the composer. The keyboard closes, the header and the composer change their height, and a feed that
 * rests at its end moves down with them. The finger is still on the screen then, and it would go on selecting from other words. So the feed
 * stays where it was until the finger lifts, and takes the new room after that.
 */
internal fun Modifier.keepWordsUnderFinger(): Modifier = composed {
    val scope = rememberCoroutineScope()
    val feed = remember { FeedUnderFinger() }
    pointerInput(feed) {
        awaitEachGesture {
            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            feed.press()
            try {
                do { val event = awaitPointerEvent(PointerEventPass.Initial) } while (event.changes.any { it.pressed })
            } finally {
                feed.lift(scope)
            }
        }
    }.drawWithContent {
        // The feed can reach under the header while it stays, and must not be drawn over it.
        if (feed.kept == null) drawContent() else clipRect(left = -size.width, right = 2 * size.width) { this@drawWithContent.drawContent() }
    }.layout { measurable, constraints ->
        val kept = feed.kept?.takeIf { constraints.hasBoundedHeight }
        val room = constraints.maxHeight
        val placeable = measurable.measure(
            if (kept == null) constraints else lerp(kept.height.coerceAtMost(room), room, feed.settled).let { constraints.copy(minHeight = it, maxHeight = it) },
        )
        layout(placeable.width, if (kept == null) placeable.height else room) {
            val top = coordinates?.positionInRoot()?.y
            val shift = if (kept == null || top == null) 0f else (kept.top - top) * (1f - feed.settled)
            if (top != null) feed.shown = FeedPlace(top + shift, placeable.height)
            placeable.place(0, shift.roundToInt())
        }
    }
}

private class FeedPlace(val top: Float, val height: Int)

private class FeedUnderFinger {
    /** Where the feed is now. Only read when a finger comes down. */
    var shown: FeedPlace? = null

    private var pressed by mutableStateOf<FeedPlace?>(null)
    private var settling: Job? = null

    /** How far the feed has gone from the kept place to its own, from 0 to 1. */
    var settled by mutableFloatStateOf(0f)
        private set

    /** The place to stay at. A press that selects nothing, as a scroll does, keeps nothing. */
    val kept: FeedPlace? get() = pressed.takeIf { MessageSelectionFocus.isHeld }

    fun press() {
        settling?.cancel()
        settled = 0f
        pressed = shown
    }

    fun lift(scope: CoroutineScope) {
        if (kept == null) {
            pressed = null
            return
        }
        settling = scope.launch {
            animate(0f, 1f, animationSpec = tween(SETTLE_MILLIS)) { value, _ -> settled = value }
            pressed = null
        }
    }
}

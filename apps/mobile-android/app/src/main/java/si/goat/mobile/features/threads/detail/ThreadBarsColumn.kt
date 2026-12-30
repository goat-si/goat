package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.adaptive.goatChatColumn

/** What the bars leave to the composer, and to the messages while no keyboard covers them. */
private val ComposerRoom = 116.dp
private val MessagesRoom = 120.dp

/** Two rows and a glimpse of the third stay visible over the keyboard. The rest scrolls. */
private val MaxHeightWithKeyboard = 188.dp
private const val MAX_SCREEN_FRACTION = 0.5f

/**
 * The height all bars above the composer share. [available] is the room under the header. An open request may use what the keyboard
 * leaves, because its buttons must stay on screen.
 */
internal fun threadBarsMaxHeight(available: Dp, screenHeight: Dp, keyboardOpen: Boolean, hasOpenRequest: Boolean): Dp {
    val room = available - ComposerRoom - if (keyboardOpen) 0.dp else MessagesRoom
    val wanted = when {
        !keyboardOpen -> screenHeight * MAX_SCREEN_FRACTION
        hasOpenRequest -> room
        else -> MaxHeightWithKeyboard
    }
    return minOf(room, wanted).coerceAtLeast(0.dp)
}

/**
 * Everything between the messages and the composer: [notices] that scroll, the status [line] that always shows, and the [queue],
 * which scrolls by itself. They share one height, so any number of them leaves room for the messages and the composer.
 */
@Composable
internal fun ThreadBarsColumn(hasOpenRequest: Boolean, notices: @Composable () -> Unit, line: @Composable () -> Unit, queue: @Composable () -> Unit) {
    val keyboardOpen = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val screenHeight = LocalConfiguration.current.screenHeightDp.dp
    Layout(
        contents = listOf(
            { Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) { notices() } },
            { Column(Modifier.fillMaxWidth()) { line() } },
            { Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) { queue() } },
        ),
        modifier = Modifier.goatChatColumn().testTag("thread_bars"),
    ) { (noticesPart, linePart, queuePart), constraints ->
        val available = if (constraints.hasBoundedHeight) constraints.maxHeight.toDp() else screenHeight
        val max = threadBarsMaxHeight(available, screenHeight, keyboardOpen, hasOpenRequest).roundToPx()
        fun room(height: Int) = Constraints(minWidth = constraints.maxWidth, maxWidth = constraints.maxWidth, maxHeight = height.coerceAtLeast(0))
        val shownLine = linePart.single().measure(room(max))
        val rest = (max - shownLine.height).coerceAtLeast(0)
        // The notices get what the queue does not need, and a request most of it.
        val shownQueue = queuePart.single().measure(room(if (hasOpenRequest) rest / 4 else rest / 2))
        val shownNotices = noticesPart.single().measure(room(rest - shownQueue.height))
        layout(constraints.maxWidth, shownNotices.height + shownLine.height + shownQueue.height) {
            shownNotices.place(0, 0)
            shownLine.place(0, shownNotices.height)
            shownQueue.place(0, shownNotices.height + shownLine.height)
        }
    }
}

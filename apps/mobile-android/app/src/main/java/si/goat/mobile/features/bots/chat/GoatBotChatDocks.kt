package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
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
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.threads.detail.threadBarsMaxHeight

internal const val BOT_CHAT_DOCKS_TAG = "goat-bot-chat-docks"
internal const val BOT_CHAT_TOP_BANNERS_TAG = "goat-bot-chat-top-banners"

/** The most the banners above the transcript (pool failover, briefing) may take together; the rest of them scrolls. */
private const val TOP_BANNERS_SCREEN_FRACTION = 0.3f

/**
 * The banners above the bot's transcript, in one scrolling block of at most [TOP_BANNERS_SCREEN_FRACTION] of the screen.
 * The docks below measure what is left after them ([GoatBotChatDocksColumn]), so together they still leave the transcript
 * its room.
 */
@Composable
internal fun GoatBotChatTopBanners(content: @Composable ColumnScope.() -> Unit) {
    val maxHeight = LocalConfiguration.current.screenHeightDp.dp * TOP_BANNERS_SCREEN_FRACTION
    Column(
        Modifier.fillMaxWidth().heightIn(max = maxHeight).verticalScroll(rememberScrollState()).testTag(BOT_CHAT_TOP_BANNERS_TAG),
        content = content,
    )
}

/**
 * Everything between the bot's transcript and its composer, in one height budget, as ThreadBarsColumn does for a thread:
 * [notices] (errors, approvals, questions, stalls) scroll, and the [footer] (live status, stop feedback, queued send) keeps
 * up to half of the budget and scrolls past that. However many show at once, the transcript keeps its room above them and
 * the composer below ([threadBarsMaxHeight]). An open request may use what the keyboard leaves, so its buttons stay on screen.
 */
@Composable
internal fun GoatBotChatDocksColumn(
    hasOpenRequest: Boolean,
    notices: @Composable ColumnScope.() -> Unit,
    footer: @Composable ColumnScope.() -> Unit,
) {
    val keyboardOpen = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val screenHeight = LocalConfiguration.current.screenHeightDp.dp
    Layout(
        contents = listOf(
            { Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), content = notices) },
            { Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), content = footer) },
        ),
        modifier = Modifier.fillMaxWidth().testTag(BOT_CHAT_DOCKS_TAG),
    ) { (noticesPart, footerPart), constraints ->
        val available = if (constraints.hasBoundedHeight) constraints.maxHeight.toDp() else screenHeight
        val max = threadBarsMaxHeight(available, screenHeight, keyboardOpen, hasOpenRequest).roundToPx()
        fun room(height: Int) = Constraints(minWidth = constraints.maxWidth, maxWidth = constraints.maxWidth, maxHeight = height.coerceAtLeast(0))
        val shownFooter = footerPart.single().measure(room(max / 2))
        val shownNotices = noticesPart.single().measure(room(max - shownFooter.height))
        layout(constraints.maxWidth, shownNotices.height + shownFooter.height) {
            shownNotices.place(0, 0)
            shownFooter.place(0, shownNotices.height)
        }
    }
}


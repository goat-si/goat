package si.goat.mobile.features.bots.chat

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta25TestScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** An artifact card stands right under its reply, and the time and the "..." of the reply stand once, under the last card. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
class BotArtifactCardLayoutTest {
    private val at = 1_000_000L
    private val sent = "Sent at " + formatBotMessageClock(at)
    private val menu = "Message actions"

    private fun reply(id: String, atMillis: Long = at) = GoatBotEntry.Bot(id, "Words of $id", atMillis)
    private fun card(id: String) = GoatBotEntry.Artifact(id, at, "art_$id", "Plan $id", 1, "markdown", host = "peer")
    private fun result(id: String) = GoatBotEntry.HtmlRender(id, at, id, "r", null, "Page")

    private fun state(vararg entries: GoatBotEntry) = GoatBotTranscriptState(
        settledRows = goatBotShownRows(GoatBotTimeline.build(entries.toList(), ZoneOffset.UTC, 5_000_000L, Locale.US)) { false }, canAnswer = true,
    )

    private fun shown(vararg entries: GoatBotEntry, check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
                    Box(Modifier.fillMaxSize()) {
                        GoatBotTranscript(
                            transcript = state(*entries), streamingFlow = MutableStateFlow(null), botName = "GOAT", focusedEntryId = null,
                            onLoadOlderHistory = {}, loadAvatarImage = null, onOpenArtifact = { _, _ -> }, onAnswer = { _, _ -> },
                            onAnswerFreeform = { _, _ -> }, onAnswerForm = { _, _ -> }, onRespond = { _, _ -> }, onResolve = { _, _ -> },
                            onRetryMessage = {}, onEditMessage = {}, onDiscardMessage = {}, onRecordVisit = {},
                            stepsOpenState = GoatBotStepsOpenState(), conversationKey = "c",
                        )
                    }
                }
            }
        }
        try { screen.check() } finally { screen.close() }
    }

    private fun Beta25TestScreen.cardBounds(id: String) = boundsOf("Plan $id, Markdown")

    /** 10 dp of padding stand between the words and the edge of their bubble. */
    private fun Beta25TestScreen.bubbleBottom(id: String) = boundsOf("Words of $id").bottom + 10

    private fun Beta25TestScreen.assertOneFooterBelow(bottom: Float) {
        assertEquals("one ellipsis", 1, countOf(menu))
        assertEquals("one time", 1, countOf(sent))
        assertTrue("the ellipsis is below", boundsOf(menu).top >= bottom - 1)
        assertEquals("on one line", boundsOf(menu).center.y, boundsOf(sent).center.y, 2f)
    }

    @Test
    fun aCardStandsRightUnderItsReplyAboveTheFooter() = shown(reply("a"), card("one")) {
        assertEquals(8f, cardBounds("one").top - bubbleBottom("a"), 1f)
        assertOneFooterBelow(cardBounds("one").bottom)
    }

    @Test
    fun severalCardsHaveOneFooterUnderTheLast() = shown(reply("a"), card("one"), card("two")) {
        assertEquals(8f, cardBounds("one").top - bubbleBottom("a"), 1f)
        assertEquals(8f, cardBounds("two").top - cardBounds("one").bottom, 1f)
        assertOneFooterBelow(cardBounds("two").bottom)
    }

    @Test
    fun aReplyWithoutACardKeepsItsFooter() = shown(reply("a")) { assertOneFooterBelow(bubbleBottom("a")) }

    @Test
    fun theLastBubbleOfAGroupHasTheFooter() = shown(reply("a"), card("one"), reply("b")) { assertOneFooterBelow(bubbleBottom("b")) }

    @Test
    fun aPageAfterAReplyLeavesTheEllipsisWithTheBubble() {
        val rows = state(reply("a"), result("page"), card("one")).settledRows.filterIsInstance<GoatBotChatRow.Item>()
        assertEquals(listOf("a"), rows.filter { it.hasFooter }.map { it.entry.id })
    }
}

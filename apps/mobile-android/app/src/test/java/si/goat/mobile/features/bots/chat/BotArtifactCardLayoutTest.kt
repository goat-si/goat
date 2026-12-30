package si.goat.mobile.features.bots.chat

import android.app.Application
import androidx.compose.runtime.CompositionLocalProvider
import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta25TestScreen
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Bot artifact card grouping, unread counting, and mesh-host offline state resolution. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
class BotArtifactCardLayoutTest {
    private val at = 1_000_000L

    private fun reply(id: String, atMillis: Long = at) = GoatBotEntry.Bot(id, "Words of $id", atMillis)
    private fun card(id: String) = GoatBotEntry.Artifact(id, at, "art_$id", "Plan $id", 1, "markdown", host = "peer")
    private fun result(id: String) = GoatBotEntry.HtmlRender(id, at, id, "r", null, "Page")

    private fun state(vararg entries: GoatBotEntry) = GoatBotTranscriptState(
        settledRows = goatBotShownRows(GoatBotTimeline.build(entries.toList(), ZoneOffset.UTC, 5_000_000L, Locale.US)) { false }, canAnswer = true,
    )

    /** A reply and its card are one message, as on iOS. */
    @Test
    fun aReplyWithACardIsOneNewMessage() {
        val chat = listOf(reply("old", 1_000L), reply("a"), card("one"), card("two"))
        assertEquals(listOf("old", "a"), goatBotNewBelowIds(chat))
        assertEquals(listOf("a"), computeGoatBotUnreadMark(chat, readUpToMillis = 1_000L, newestAtOpenMillis = at)?.ids)
    }

    private fun offlineCard(host: String?, check: Beta25TestScreen.() -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()).apply { machineOf = { mapOf("node-1" to "env")[it] } }
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(
                    LocalGoatNavigator provides navigator,
                    LocalRichContentScope provides RichContentScope(object : GoatRichContentHost {}, "env", "thr", "Mac"),
                ) {
                    GoatBotArtifactCard(GoatBotEntry.Artifact("c", at, "art_c", "Plan", 1, "markdown", host = host), isOnline = false, onOpen = { _, _ -> })
                }
            }
        }
        try { screen.check() } finally { screen.close() }
    }

    /** The link names the bot's own computer by its mesh id, not by the id this phone paired it under. */
    @Test
    fun aLinkToTheBotsOwnComputerShowsItsState() {
        offlineCard("node-1") { assertEquals(1, countOf("Plan, Markdown · Offline")) }
        offlineCard("env") { assertEquals(1, countOf("Plan, Markdown · Offline")) }
        offlineCard("node-2") { assertEquals("another computer", 1, countOf("Plan, Markdown")) }
    }

    @Test
    fun aPageAfterAReplyLeavesTheEllipsisWithTheBubble() {
        val rows = state(reply("a"), result("page"), card("one")).settledRows.filterIsInstance<GoatBotChatRow.Item>()
        assertEquals(listOf("a"), rows.filter { it.hasFooter }.map { it.entry.id })
    }
}

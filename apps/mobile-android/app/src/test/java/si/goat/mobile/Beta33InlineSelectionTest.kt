package si.goat.mobile

import android.app.Application
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.geometry.Offset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver

/** Links open on a tap, copied marks and prompt links leave out syntax and secret names, and a reply still being written is not quoted. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta33InlineSelectionTest {
    private val copied = mutableListOf<String>()
    /** The words selected for each quote. Null is a quote of the whole message. */
    private val quoted = mutableListOf<String?>()
    private val opened = mutableListOf<String>()

    private fun item(id: String, kind: ThreadMessageKind, body: String, at: Long, streaming: Boolean = false) =
        ThreadFeedItem(id, kind, "", body, "9:41", runId = "run-1", createdAtEpochMs = at, isStreaming = streaming)

    private fun reply(body: String, streaming: Boolean = false) = item("reply", ThreadMessageKind.ASSISTANT, body, 2_000, streaming)
    private fun prompt(body: String) = item("prompt", ThreadMessageKind.USER, body, 1_000)

    private fun rows(vararg items: ThreadFeedItem): List<ThreadFeedRow> =
        ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(null, items.toList().asReversed(), false), ThreadFeedDisclosure())

    private val actions = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = { copied += it }, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null, onQuoteReply = { _, _, selected -> quoted += selected },
    )

    @Composable
    private fun Feed(rows: List<ThreadFeedRow>) = ThreadFeedList(
        rows = rows, presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
        streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false,
    )

    private fun screen(content: @Composable () -> Unit, verify: Beta33TouchScreen.() -> Unit) {
        val screen = Beta33TouchScreen(onOpenWebLink = { opened += it; true }, content = content)
        try { screen.verify() } finally { screen.close() }
    }

    private fun feed(vararg items: ThreadFeedItem, verify: Beta33TouchScreen.() -> Unit) = rows(*items).let { rows -> screen({ Feed(rows) }, verify) }

    @Composable
    private fun BotReply(text: String, streaming: Boolean = false, tone: GoatBotBotTone = GoatBotBotTone.REPLY) = GoatBotProseRow(
        text = text, botName = "GOAT", tone = tone, proactive = false, position = GoatBotGroupPosition.SINGLE, createdAtMillis = 1_000L,
        isStreaming = streaming, entryId = "b1", canQuote = true, onQuote = { quoted += it }, onCopyFeedback = {}, onActionError = {},
    )

    @Test
    fun aMarkIsSelectedWithoutItsSyntax() {
        for (message in listOf<@Composable () -> Unit>({ Feed(rows(prompt("Go"), reply(MARKED))) }, { BotReply(MARKED) })) screen(message) {
            longPress(placeOf("careful"))
            toolbarClick("Select all")
            toolbarClick("Copy")
            assertEquals("Be careful now", clipboard())
        }
    }

    // ---- Links ----

    @Test
    fun aTapOpensALinkAndALongPressSelectsIt() {
        val linked = "Alpha bravo [charlie](https://example.com/a) delta"
        val shown: Map<String, @Composable () -> Unit> = mapOf("thread reply" to { Feed(rows(prompt("Go"), reply(linked))) }, "bot reply" to { BotReply(linked) })
        for ((name, message) in shown) screen(message) {
            opened.clear()
            tap(placeOf("charlie"))
            assertEquals(name, listOf("https://example.com/a"), opened)
            opened.clear()
            longPress(placeOf("charlie"))
            assertEquals("$name: a long press opens nothing", emptyList<String>(), opened)
            assertEquals("$name: it selects", 2, handles())
            tap(Offset(200 * density, 600 * density))
            tap(placeOf("charlie"))
            assertEquals("$name: the link still opens afterwards", listOf("https://example.com/a"), opened)
        }
    }

    @Test
    fun nothingIsQuotedFromAReplyThatIsStillWritten() = screen({ BotReply(WORDS, streaming = true) }) {
        longPress(placeOf("bravo"))
        assertEquals(2, handles())
        assertFalse("${toolbarItems()}", "Quote reply" in toolbarItems())
        assertTrue("${toolbarItems()}", "Copy" in toolbarItems())
    }

    @Test
    fun thePromptLinkLeavesTheNamesOfSecretsOut() = feed(prompt("Deploy it [secret:PROD_TOKEN]")) {
        click(MORE)
        click("Copy prompt link")
        assertTrue("$copied", copied.single().endsWith("new?prompt=Deploy%20it"))
    }

    private companion object {
        const val WORDS = "Alpha bravo charlie delta echo"
        const val MARKED = "Be :mark[careful]{tone=warn} now"
        const val MORE = "Message actions"
    }
}

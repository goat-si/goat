package si.goat.mobile

import android.app.Application
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.os.Bundle
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.UriHandler
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowToast
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.bots.chat.GoatBotUserBubble
import si.goat.mobile.features.prs.detail.openExternalUrl
import si.goat.mobile.features.prs.list.openExternalPullRequestUrl
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.settings.notifications.SettingsNotificationsPlatform
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.voice.openApplicationDetailsSettings
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/** Links with an icon or a chip, under a real finger, in a thread and in Bot Chat, and what opens them outside the app. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class LinkTapHardeningTest {
    private val opened = mutableListOf<String>()
    private lateinit var navigator: GoatNavigator

    private val actions = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null, onQuoteReply = { _, _, _ -> },
    )

    @Composable
    private fun Message(kind: ThreadMessageKind, body: String) = ThreadFeedList(
        rows = ThreadFeedPresenter.rows(
            ThreadFeedSourceResolver.resolve(null, listOf(ThreadFeedItem("m", kind, "", body, "9:41", runId = "run-1", createdAtEpochMs = 1_000)), false),
            ThreadFeedDisclosure(),
        ),
        presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
        streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false,
    )

    @Composable
    private fun BotReply(text: String) = GoatBotProseRow(
        text = text, botName = "GOAT", tone = GoatBotBotTone.REPLY, proactive = false, position = GoatBotGroupPosition.SINGLE, createdAtMillis = 1_000L,
        isStreaming = false, entryId = "b1", canQuote = true, onQuote = {}, onCopyFeedback = {}, onActionError = {},
    )

    @Composable
    private fun BotPrompt(text: String) = GoatBotUserBubble(
        entry = GoatBotEntry.User("u1", text, 1L, GoatBotDelivery.SENT), botName = "GOAT", showReceipt = true, canQuote = true, onQuote = {},
        onRetry = {}, onEdit = {}, onDiscard = {},
    )

    private fun replies(body: String): Map<String, @Composable () -> Unit> =
        mapOf("thread reply" to { Message(ThreadMessageKind.ASSISTANT, body) }, "bot reply" to { BotReply(body) })

    private fun messages(body: String): Map<String, @Composable () -> Unit> =
        replies(body) + mapOf("thread prompt" to { Message(ThreadMessageKind.USER, body) }, "bot prompt" to { BotPrompt(body) })

    private fun screen(content: @Composable () -> Unit, takesLinks: Boolean = true, verify: Beta33TouchScreen.() -> Unit) {
        opened.clear()
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadFile) { _ -> }
            register(GoatRouteName.Thread) { _ -> }
        }
        navigator = GoatNavigator(GoatNavigationState(), registry)
        val screen = Beta33TouchScreen(onOpenWebLink = { opened += it; takesLinks }) {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() }
        }
        try { screen.verify() } finally { screen.close() }
    }

    private fun assertDraws(name: String, body: String, word: String) {
        for ((surface, message) in messages(body)) try {
            screen(message) { assertTrue("$surface, $name: ${texts()}", texts().any { word in it }) }
        } catch (error: IllegalStateException) {
            throw AssertionError("$surface, $name does not draw", error)
        }
    }

    // ---- An icon or a chip at the start of a text ----

    @Test fun aMessageThatStartsWithAGitHubAddressDraws() = assertDraws("bare", REPOSITORY, "openmodeling")
    @Test fun aMessageThatStartsWithANamedGitHubLinkDraws() = assertDraws("named", "[repo]($REPOSITORY) after", "after")
    @Test fun aListItemThatStartsWithAGitHubLinkDraws() = assertDraws("item", "- $REPOSITORY\n- [repo]($REPOSITORY)", "openmodeling")
    @Test fun aTitleThatStartsWithAGitHubLinkDraws() = assertDraws("title", "# [repo]($REPOSITORY) title", "title")
    @Test fun aTableCellThatStartsWithAGitHubLinkDraws() =
        assertDraws("cell", "| [head]($REPOSITORY) | b |\n|---|---|\n| $REPOSITORY | after |", "after")
    @Test fun aMessageThatStartsWithAFileChipDraws() = assertDraws("file", "[humanoid.npz](src/humanoid.npz) after", "after")
    @Test fun aMessageThatStartsWithAThreadChipDraws() = assertDraws("thread", "[Other](goat-thread://v1/other) after", "after")
    @Test fun linksWithoutASpaceBetweenThemDraw() =
        assertDraws("side by side", "See [one]($REPOSITORY)[two](src/humanoid.npz)[three](goat-thread://v1/other) after", "after")
    @Test fun aLinkWithoutWordsDraws() = assertDraws("no words", "Before [](https://example.com/a)[two](src/humanoid.npz) after", "after")
    @Test fun aCellWithLineBreaksBetweenLinksDraws() =
        assertDraws("line break", "| a | b |\n|---|---|\n| one<br>$REPOSITORY<br>[f](src/humanoid.npz) | after |", "after")

    // ---- Tap, long press and drag ----

    /** The message that ended the iOS app. */
    @Test
    fun theReportedMessageOpensSelectsAndCopies() {
        for ((surface, message) in replies("Done:\n\n• 주소: $REPOSITORY\n• 파일: humanoid.npz")) screen(message) {
            tap(placeOf("openmodeling"))
            assertEquals(surface, listOf(REPOSITORY), opened)
            opened.clear()
            longPress(placeOf("lidge-jun"))
            assertEquals("$surface: a long press opens nothing", emptyList<String>(), opened)
            assertEquals("$surface: it selects", 2, handles())
            toolbarClick("Copy")
            down(placeOf("주소"))
            hold()
            moveTo(placeOf("파일"))
            up()
            assertEquals("$surface: a drag over the icon opens nothing", emptyList<String>(), opened)
            toolbarClick("Copy")
            assertEquals("$surface: the icon is not copied", "주소: $REPOSITORY\n• 파일", clipboard())
        }
    }

    @Test
    fun aLinkAtTheStartOpensFromItsIconAndFromEveryLineOfIt() {
        val address = "$REPOSITORY/blob/main/a/very/long/path/that/wraps/over/several/lines/end.md"
        for ((surface, message) in replies("- $address")) for (place in listOf("\uFFFC", "github", "wraps", "end.md")) screen(message) {
            tap(placeOf(place))
            assertEquals("$surface at $place", listOf(address), opened)
        }
    }

    @Test
    fun chipsOpenOnATapAndAreSelectedByALongPress() {
        val body = "[humanoid.npz](src/humanoid.npz) and [Other](goat-thread://v1/thread) after"
        for ((surface, message) in replies(body)) for ((chip, route) in listOf("humanoid.npz" to GoatRouteName.ThreadFile, "Other" to GoatRouteName.Thread)) {
            for (part in listOf(0.05f, 0.5f, 0.95f)) screen(message) {
                val start: GoatRoute? = navigator.topRoute
                val label = boundsOf(chip)
                val place = Offset((label.left + label.width * part) * density, label.center.y * density)
                longPress(place)
                assertEquals("$surface: a long press on $chip opens nothing", start, navigator.topRoute)
                toolbarClick("Copy")
                assertEquals(surface, chip, clipboard())
                tap(place)
                assertEquals("$surface: $chip opens at $part", route, navigator.topRoute?.name)
            }
        }
    }

    @Test
    fun aLinkWithFormulasAroundAndInItOpensFromItsWords() {
        for ((surface, message) in replies("\$x^2\$ $REPOSITORY [\$y^2\$ paper](https://example.com/p)")) screen(message) {
            tap(placeOf("openmodeling"))
            tap(placeOf("paper"))
            assertEquals(surface, listOf(REPOSITORY, "https://example.com/p"), opened)
            longPress(placeOf("paper"))
            assertEquals(surface, 2, handles())
        }
    }

    // ---- Out of the app ----

    @Test
    fun aGitHubLinkNoScreenTakesOpensTheBrowser() {
        for ((surface, message) in replies("• 주소: $REPOSITORY")) screen(message, takesLinks = false) {
            tap(placeOf("openmodeling"))
            val intent = shadowOf(activity).nextStartedActivity
            assertEquals(surface, Intent.ACTION_VIEW, intent?.action)
            assertEquals(surface, REPOSITORY, intent?.dataString)
        }
    }

    @Test
    fun aLinkNoBrowserTakesSaysSo() {
        val context = without(ActivityNotFoundException("no browser"))
        for ((surface, message) in replies("see $REPOSITORY")) screen({ CompositionLocalProvider(LocalContext provides context) { message() } }, takesLinks = false) {
            ShadowToast.reset()
            tap(placeOf("openmodeling"))
            assertEquals(surface, "Could not open the link.", ShadowToast.getTextOfLatestToast())
            assertEquals("$surface: once", 1, ShadowToast.shownToastCount())
        }
    }

    /** A context whose system refuses every activity. */
    private fun without(error: RuntimeException): Context = object : ContextWrapper(ApplicationProvider.getApplicationContext()) {
        override fun getApplicationContext(): Context = this
        override fun startActivity(intent: Intent?) = throw error
        override fun startActivity(intent: Intent?, options: Bundle?) = throw error
    }

    @Test
    fun nothingThatOpensOutsideEndsTheAppWhenTheSystemRefuses() {
        for (error in listOf(ActivityNotFoundException("none"), SecurityException("not exported"))) {
            val context = without(error)
            assertFalse(RichContentWebLinks.openBrowser(context, REPOSITORY))
            openExternalUrl(context, REPOSITORY)
            openExternalPullRequestUrl(context, REPOSITORY)
            openApplicationDetailsSettings(context)
            assertFalse(SettingsNotificationsPlatform.openSystemNotificationSettings(context))
        }
    }

    @Test
    fun theBrowserOfAScreenGetsOnlyWebPagesAndItsFailureIsTold() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        val asked = mutableListOf<String>()
        val browser = object : UriHandler { override fun openUri(uri: String) { asked += uri; if ("refused" in uri) throw IllegalArgumentException("no app") } }
        ShadowToast.reset()
        RichContentWebLinks.openBrowserOrSay(app, browser, "Https://GitHub.com/A/b")
        assertEquals("Android compares the scheme letter for letter", listOf("https://GitHub.com/A/b"), asked)
        assertEquals(0, ShadowToast.shownToastCount())
        RichContentWebLinks.openBrowserOrSay(app, browser, "https://refused.example.com")
        assertEquals(1, ShadowToast.shownToastCount())
        asked.clear()
        for (address in listOf("goat2://pair?pen=x", "https://goat.si/pair?pen=x", "file:///data/x")) RichContentWebLinks.openBrowserOrSay(app, browser, address)
        assertEquals(emptyList<String>(), asked)
        assertEquals("Each refusal is told", 4, ShadowToast.shownToastCount())
        RichContentWebLinks.openBrowser(app, "HTTPS://github.com/a/b")
        assertEquals("https://github.com/a/b", shadowOf(app).nextStartedActivity?.dataString)
    }

    @Test
    fun pullRequestAddressesOpenOnlyWebPagesAndNeverPairing() {
        val app = ApplicationProvider.getApplicationContext<Application>()
        for (address in listOf("goat2://pair?pen=x", "intent://x#Intent;end", "file:///data/x", "tel:123", "https://goat.si/pair?pen=x", "", "not an address")) {
            openExternalUrl(app, address)
            openExternalPullRequestUrl(app, address)
            RichContentWebLinks.openBrowser(app, address)
            assertNull(address, shadowOf(app).nextStartedActivity)
        }
        openExternalUrl(app, "mailto:a@b.c")
        assertEquals("mailto:a@b.c", shadowOf(app).nextStartedActivity?.dataString)
        openExternalPullRequestUrl(app, "$REPOSITORY/pull/1")
        assertEquals("$REPOSITORY/pull/1", shadowOf(app).nextStartedActivity?.dataString)
    }

    private companion object {
        const val REPOSITORY = "https://github.com/lidge-jun/openmodeling"
    }
}

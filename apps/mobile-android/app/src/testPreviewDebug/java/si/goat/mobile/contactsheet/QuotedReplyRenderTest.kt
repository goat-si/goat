package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.QuotedReplyCoreStandIn
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.quotes.GoatQuoteBlock
import si.goat.mobile.features.quotes.GoatQuoteStyle
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The real bot chat and thread screens with a quote in a sent message and in the composer, drawn without a device. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class QuotedReplyRenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/quoted-reply")
    private val excerpt = "형, 찾았어. 노원 공연은 자체 버전이야. 공연 안내에 나와 있어.\n노원 · 예술의전당\n음악은 같고 안무만 다시 만들었어. 결말도 조금 달라."
    private val quote = QuotedMessage(excerpt, "msg-0", authorLabel = "GOAT", authorKind = QuotedMessage.BOT)
    private val spoken = "Quoted message from GOAT: $excerpt"

    @Before
    fun setUp() { QuotedReplies.testCore = QuotedReplyCoreStandIn() }

    @After
    fun tearDown() { QuotedReplies.testCore = null; removeWindows() }

    private fun removeWindows() {
        val type = Class.forName("android.view.WindowManagerGlobal")
        val global = type.getMethod("getInstance").invoke(null)
        val remove = type.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    private fun shown(dark: Boolean, content: @Composable () -> Unit, verify: () -> Unit) {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        controller.get().setContent {
            GoatNativeTheme(darkTheme = dark, dynamicColor = false) { CompositionLocalProvider(LocalGoatNavigator provides navigator, content = content) }
        }
        ui.settle()
        try { verify() } catch (failure: Throwable) {
            save("failed.png")
            throw failure
        } finally {
            controller.pause().stop().destroy()
            removeWindows()
        }
    }

    private fun save(name: String) {
        outputDir.mkdirs()
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, name))
    }

    private fun botEntries() = buildList {
        add(GoatBotEntry.Bot("row-0", "The first answer, which the quote is about.", 1_000L, hostMessageId = "msg-0"))
        repeat(30) { add(GoatBotEntry.Bot("row-${it + 1}", "Answer number ${it + 1}", 2_000L + it, hostMessageId = "msg-${it + 1}")) }
        add(GoatBotEntry.User("mine", "곡은 같은데? 가격 때문에 공연 수준이 많이 떨어질까?", 90_000L, GoatBotDelivery.SENT, quote = quote, hostMessageId = "inp-1"))
    }

    private fun bot(dark: Boolean, entries: List<GoatBotEntry> = botEntries(), verify: (GoatBotFullViewModel) -> Unit) {
        val chat = GoatBotFullFixtures.snapshot(100_000L).copy(entries = entries, activeThreadId = "thr_a", environmentId = "env-hub")
        val model = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = chat, clock = { 100_000L }), clock = { 100_000L })
        model.load()
        shown(dark, { GoatBotChatScreen(viewModel = model, onBack = {}, onOpenArtifact = null) }) { verify(model) }
    }

    private fun thread(dark: Boolean, fillers: Int = 30, verify: (ThreadDraftStore) -> Unit) {
        val client = PreviewGoatCoreClient()
        val id = "thread-m3b"
        val old = ThreadFeedItem("a-0", ThreadMessageKind.ASSISTANT, "Assistant", "The first answer, which the quote is about.", "9:00", createdAtEpochMs = 1L, hostMessageId = "msg-0")
        val filler = List(fillers) { ThreadFeedItem("a-${it + 1}", ThreadMessageKind.ASSISTANT, "Assistant", "Answer number ${it + 1}", "9:01", createdAtEpochMs = 2L + it, hostMessageId = "msg-${it + 1}") }
        val mine = ThreadFeedItem("inp-1", ThreadMessageKind.USER, "You", "곡은 같은데? 가격 때문에 공연 수준이 많이 떨어질까?", "9:41", createdAtEpochMs = 90L, hostMessageId = "inp-1", quote = quote)
        val snapshot = client.observeThread(id).value!!
        client.updatePreviewSnapshot(snapshot.copy(
            items = (listOf(old) + filler + mine).asReversed(), feed = null, hasMoreHistory = false, isStreaming = false, runBoundaries = emptyList(),
            pendingApprovals = emptyList(), pendingUserInputs = emptyList(), outbox = emptyList(),
        ))
        val drafts = ThreadDraftStore(persistence = null)
        shown(dark, { ThreadDetailScreen(threadId = id, coreClient = client, onNavigateBack = {}, draftStore = drafts) }) { verify(drafts) }
    }

    /** One test method, because Compose's frame clock stays bound to the first one of a process. */
    @Test
    fun quotesInTheBotChatAndInAThread() {
        theScreensInLightAndDark()
        aQuoteInTheBotChatLeadsToItsOriginal()
        aQuoteWhoseOriginalIsGoneOpensItsWords()
        aQuoteInAThreadLeadsToItsOriginal()
        quoteReplyInAThreadPutsTheQuoteInTheComposerAndTheCloseButtonTakesItOff()
    }

    private fun theScreensInLightAndDark() {
        for (dark in listOf(false, true)) {
            val tone = if (dark) "dark" else "light"
            bot(dark) { model ->
                model.updateComposer("그럼 뭐가 달라?")
                model.setQuote(quote); ui.settle()
                ui.assertShows("Remove quote")
                save("bot-$tone.png")
            }
            thread(dark) { drafts ->
                val key = PreviewGoatCoreClient().threadKey("host-mac-lan", "thread-m3b")
                drafts.mutate(key) { it.copy(draftText = "그럼 뭐가 달라?", quote = quote) }; ui.settle()
                ui.assertShows("Remove quote")
                save("thread-$tone.png")
            }
            shown(dark, {
                CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, fontScale = 2f)) {
                    Column(Modifier.fillMaxSize().background(GoatTheme.colors.groupedCard).padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                        GoatQuoteBlock("GOAT", excerpt, GoatQuoteStyle.COMPOSER, onClose = {})
                        GoatQuoteBlock("나", "짧은 한 줄", GoatQuoteStyle.SENT, onClick = {})
                        GoatQuoteBlock(null, "A quote of an old message names nobody", GoatQuoteStyle.SENT, onClick = {})
                    }
                }
            }) { save("block-large-text-$tone.png") }
        }
    }

    private fun aQuoteInTheBotChatLeadsToItsOriginal() = bot(dark = false) {
        assertEquals("The old answer is far up", false, ui.isShowing("The first answer, which the quote is about."))
        ui.click(spoken, settleMillis = 300)
        assertTrue(ui.isShowing("The first answer, which the quote is about."))
        assertEquals("No sheet", false, ui.isShowing("The original message isn't shown here."))
    }

    private fun aQuoteWhoseOriginalIsGoneOpensItsWords() = bot(dark = false, entries = botEntries().drop(1)) {
        ui.click(spoken)
        ui.assertShows("The original message isn't shown here.")
        ui.assertShows(excerpt)
    }

    private fun aQuoteInAThreadLeadsToItsOriginal() = thread(dark = false) {
        assertEquals("The old answer is far up", false, ui.isShowing("The first answer, which the quote is about."))
        ui.click(spoken, settleMillis = 1_000)
        assertTrue(ui.isShowing("The first answer, which the quote is about."))
    }

    private fun quoteReplyInAThreadPutsTheQuoteInTheComposerAndTheCloseButtonTakesItOff() = thread(dark = false, fillers = 0) { drafts ->
        val key = PreviewGoatCoreClient().threadKey("host-mac-lan", "thread-m3b")
        drafts.mutate(key) { it.copy(draftText = "Draft") }; ui.settle()
        // The person's message. A reply in the middle of the turn has no "..." of its own.
        ui.click("Message actions")
        ui.click("Quote reply")
        val made = drafts.get(key).quote!!
        assertEquals("Draft", drafts.get(key).draftText)
        assertEquals("inp-1", made.messageId)
        assertEquals("The message's own words, without what it quotes", "곡은 같은데? 가격 때문에 공연 수준이 많이 떨어질까?", made.excerpt)
        assertEquals("You" to QuotedMessage.PERSON, made.authorLabel to made.authorKind)
        ui.click("Remove quote")
        assertEquals("Draft" to null, drafts.get(key).let { it.draftText to it.quote })
    }
}

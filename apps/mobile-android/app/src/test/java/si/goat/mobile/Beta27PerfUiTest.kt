package si.goat.mobile

import androidx.compose.runtime.Composable
import androidx.compose.runtime.Composer
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.CompositionTracer
import androidx.compose.runtime.InternalComposeTracingApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotPeerUpdate
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.threads.detail.CrossThreadBots
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Android Beta .27, first slice: what a person sees of it. */
@OptIn(ExperimentalCoroutinesApi::class, InternalComposeTracingApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta27perf"])
class Beta27PerfUiTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ShadowChoreographer.setPaused(false)
    }

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun screen(content: @Composable () -> Unit, verify: Beta22TestScreen.() -> Unit) {
        val shown = Beta22TestScreen { GoatNativeTheme { content() } }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }

    // ---- Markdown blocks ----

    @Test
    fun onlyTheBlockThatGrowsIsDrawnAgain() {
        val settled = """
            # Plan

            First **step** with a [link](https://example.com).

            - one
            - two
              - nested

            > quoted words

            | a | b |
            |---|---|
            | 1 | 2 |

            Last
        """.trimIndent()
        var markdown by mutableStateOf(settled)
        val drawn = HashMap<String, Int>()
        var counts = true
        val tracer = object : CompositionTracer {
            override fun isTraceInProgress() = counts
            override fun traceEventEnd() = Unit
            override fun traceEventStart(key: Int, dirty1: Int, dirty2: Int, info: String) {
                val name = info.substringBefore(" (").substringAfterLast('.')
                drawn[name] = (drawn[name] ?: 0) + 1
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        screen({ CompositionLocalProvider(LocalGoatNavigator provides navigator) { RichMarkdownDocument(markdown, streaming = true) } }) {
            assertTrue(texts().any { "nested" in it })
            Composer.setTracer(tracer)
            try {
                val pieces = 5
                repeat(pieces) { i ->
                    markdown += " word"
                    settleUntil { texts().any { "Last" + " word".repeat(i + 1) in it } }
                }
                println("B27 blocks drawn for $pieces pieces: ${drawn.filterKeys { "Rich" in it || "Markdown" in it || "Paragraph" in it }}")
                assertTrue("The words arrived", texts().any { "Last word word word word word" in it })
                assertTrue("The document is composed for each piece", drawn.getValue("RichMarkdownDocument") >= pieces)
                assertEquals("Only the last paragraph, once for each piece", pieces, drawn.getValue("RichBlockView"))
                for (still in listOf("RichListView", "RichQuoteView", "RichTableView")) assertEquals(still, null, drawn[still])
            } finally {
                counts = false
            }
        }
    }

    // ---- Find ----

    @Test
    fun findOpensTheFoldedMessageOfAnotherBot() {
        val ops = CrossThreadBots.of(
            BotSummary("ops", "Ops", "Hub", BotRunStatus.IDLE, "", 0, rosterEnvironmentId = "env-hub", sessionThreadId = "thr_ops", avatar = "bean"),
        )
        val vm = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(
                GoatBotFullSnapshot(
                    botName = "GOAT", machineName = "Mac", isOnline = true, routines = emptyList(), environmentId = "env-hub", activeThreadId = "thr_goat",
                    entries = listOf(
                        GoatBotEntry.User("u1", "Status?", 1_000L, GoatBotDelivery.READ),
                        GoatBotEntry.PeerMessage(
                            "p1", 2_000L, ops, "thr_ops",
                            listOf(GoatBotPeerUpdate("p1", "Backup done"), GoatBotPeerUpdate("p2", "Disk is fine\n\nThe zebra server restarted"), GoatBotPeerUpdate("p3", "All clear")),
                        ),
                        GoatBotEntry.Bot("b1", "Good.", 3_000L),
                    ),
                ),
            ),
            clock = { 4_000L }, zone = ZoneOffset.UTC, locale = Locale.KOREA,
        )
        vm.load()
        screen({ GoatBotChatScreen(viewModel = vm, onBack = {}, onOpenArtifact = null) }) {
            assertFalse("Folded at first", "Backup done" in texts())
            vm.openFind()
            vm.updateFindQuery("zebra")
            settle()
            assertEquals(listOf("p1"), vm.uiState.value.findMatchEntryIds)
            // The bar lists the hit too, so the message before it says whether the row is open.
            assertTrue("${texts()}", "Backup done" in texts())
        }
    }
}

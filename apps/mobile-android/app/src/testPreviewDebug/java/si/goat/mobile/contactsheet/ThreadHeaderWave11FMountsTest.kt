package si.goat.mobile.contactsheet

import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadBoardEntrySummary
import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchResult
import si.goat.mobile.features.threadboard.BoardPlanInput
import si.goat.mobile.features.threadboard.BoardPostInput
import si.goat.mobile.features.threadboard.BoardReceiptState
import si.goat.mobile.features.threadboard.BoardRescueClient
import si.goat.mobile.features.threadboard.BoardRescueResult
import si.goat.mobile.features.threadboard.BoardWriteResult
import si.goat.mobile.features.threadboard.ThreadBoardClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadWave11FHooks
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Verifies Wave 11F mounts in [ThreadDetailScreen] (per N5-201 devlog table) in its own Robolectric JVM:
 * - ConversationFindBar receives threadId, historySearchClient, and onOpenHistoryHit so Search history appears.
 * - Header overflow exposes Board when boardClient + chrome.board exist and opens ThreadBoardSheet.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadHeaderWave11FMountsTest {

    private val ui = ComposeWindowDriver()

    private fun removeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> runCatching { remove.invoke(global, view, true) } }
    }

    @Before
    fun configureChoreographer() {
        @Suppress("DEPRECATION")
        ShadowChoreographer.setPostFrameCallbackDelay(16)
        ShadowTrace.setEnabled(false)
    }

    @After
    fun tearDown() {
        removeWindows()
        ShadowChoreographer.reset()
        ShadowTrace.reset()
    }

    @Test
    fun threadDetailMountsWave11FHistorySearchAndBoardSheetWhenClientsProvided() {
        val client = PreviewGoatCoreClient()
        val chrome = requireNotNull(client.observeThreadChrome("thread-m3b", "host-mac-lan").value)
        client.updateThreadChrome(
            threadId = "thread-m3b",
            snapshot = chrome.copy(board = ThreadBoardEntrySummary("board-1", needsYou = 1, active = 2)),
            environmentId = "host-mac-lan",
        )
        val historyClient = HistorySearchClient { HistorySearchResult(hits = emptyList()) }
        val boardClient = object : ThreadBoardClient {
            override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) =
                BoardWriteResult.Ok
            override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) =
                BoardWriteResult.Ok
            override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
            override fun reload(boardId: String) {}
        }
        val rescueClient = object : BoardRescueClient {
            override suspend fun stop(threadId: String, runId: String) = BoardRescueResult.Ok
            override suspend fun forceStop(threadId: String, runId: String) = BoardRescueResult.Ok
        }
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    ThreadDetailScreen(
                        threadId = "thread-m3b",
                        coreClient = client,
                        onNavigateBack = {},
                        routeEnvironmentId = "host-mac-lan",
                        wave11FHooks = ThreadWave11FHooks(
                            historySearchClient = historyClient,
                            boardClient = boardClient,
                            boardRescueClient = rescueClient,
                            onOpenThread = {},
                        ),
                    )
                }
            }
        }
        ui.settle()

        // Find in thread exposes Search history when historySearchClient is attached.
        ui.click("Thread actions")
        ui.click("Find in thread")
        ui.assertShows("Search history")
        ui.click("Close find")

        // Header overflow exposes Board and opens ThreadBoardSheet when boardClient + chrome.board exist.
        ui.click("Thread actions")
        ui.assertShows("Board")
        ui.click("Board")
        ui.assertShows("Close")

        controller.pause().stop().destroy()
    }
}

package si.goat.mobile

import android.os.Looper
import androidx.activity.ComponentDialog
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.LocalLifecycleOwner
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.features.inbox.InboxHistoryHeader
import si.goat.mobile.features.library.projects.QrApprovalPhase
import si.goat.mobile.features.library.projects.QrApprovalSheet
import si.goat.mobile.features.library.projects.QrApprovalUiState
import si.goat.mobile.features.prs.review.PRInlineReviewContent
import si.goat.mobile.features.prs.review.ReviewDecisionsUiState
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardSheet
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.detail.ComposerModelPickerSheet
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTab

/** System Back in the sheets that answer it themselves. Each is shown as in the app: over a page that hands its own Back down. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class SheetBackTest {
    private var openUi: Beta26Ui? = null
    private var closed = 0

    @Before
    fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After
    fun tearDown() {
        openUi?.close()
        Dispatchers.resetMain()
    }

    private fun overAPage(sheet: @Composable () -> Unit) = Beta26Ui {
        val page = LocalLifecycleOwner.current
        val pageBack = remember {
            object : OnBackPressedDispatcherOwner {
                override val lifecycle = page.lifecycle
                override val onBackPressedDispatcher = OnBackPressedDispatcher {}
            }
        }
        CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides pageBack) { sheet() }
    }.also { openUi = it }

    /** The system gives Back to the window on top, which is the sheet. */
    private fun Beta26Ui.pressBack() {
        (ShadowDialog.getShownDialogs().last { it.isShowing } as ComponentDialog).onBackPressedDispatcher.onBackPressed()
        shadowOf(Looper.getMainLooper()).idle()
        repeat(4) { settle() }
    }

    @Test
    fun backInTheModelPickerFoldsTheListThenClosesTheSheet() {
        val model = ComposerModelOption(id = "sonnet", label = "Sonnet", provider = "Anthropic", efforts = listOf("Low", "High"), modes = listOf("Code"))
        val ui = overAPage {
            ComposerModelPickerSheet(
                listOf(model), ComposerSelection("sonnet", "Sonnet", "High", "Code"), onSelect = {}, onDismiss = { closed += 1 },
                initialFavoriteModelIds = emptySet(), initialHiddenModelIds = emptySet(),
            )
        }
        val openList = "Change model, current Sonnet"
        ui.click(openList)
        assertFalse("the list is open: ${ui.texts()}", ui.canClick(openList))
        ui.pressBack()
        assertTrue("Back leads from the list to the first page: ${ui.texts()}", ui.canClick(openList))
        assertEquals(0, closed)
        ui.pressBack()
        assertEquals(1, closed)
    }

    private object Board : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
        override suspend fun readPlan(boardId: String) = BoardPlanView(BoardGoal("Ship", "It is live"), revision = 1)
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
    }

    private fun board() = ThreadBoardViewModel(Board, "brd").also {
        it.applySnapshot(emptyList(), emptyMap(), emptyList(), 0, plan = BoardPlanView(BoardGoal("Ship", "It is live"), revision = 1))
    }

    @Test
    fun backClosesTheThreadBoard() {
        val board = board()
        val ui = overAPage { ThreadBoardSheet(board, onDismiss = { closed += 1 }) }
        ui.pressBack()
        assertEquals(1, closed)
    }

    @Test
    fun backInAnEditedBoardPlanAsksAndKeepsTheBoard() {
        val board = board()
        val ui = overAPage { ThreadBoardSheet(board, onDismiss = { closed += 1 }) }
        board.openPlanEditor()
        ui.settle()
        ui.type("Goal title", "Ship it")
        ui.pressBack()
        assertTrue("Back asks: ${ui.texts()}", ui.has("Discard your changes?"))
        ui.click("Keep editing")
        assertEquals("Ship it", board.planEditor.value?.state?.value?.goalTitle)
        assertEquals(0, closed)
    }

    private fun approval(phase: QrApprovalPhase) = overAPage {
        QrApprovalSheet(QrApprovalUiState(phase = phase), onCodeChange = {}, onApprove = {}, onClose = { closed += 1 }, onRequestKeyBind = {}, onSelectHost = {})
    }

    @Test
    fun backClosesAnApproval() {
        approval(QrApprovalPhase.REVIEW).pressBack()
        assertEquals(1, closed)
    }

    @Test
    fun backKeepsAnApprovalThatIsBeingSigned() {
        val ui = approval(QrApprovalPhase.SIGNING)
        ui.pressBack()
        assertEquals(0, closed)
        assertTrue("${ui.texts()}", ui.has("Approve"))
    }

    private fun comment(draft: String) = overAPage {
        PRInlineReviewContent(
            ReviewDecisionsUiState(composerOpen = true, commentDraft = draft), onLongPressLine = { _, _ -> }, onTapLine = { _, _ -> }, onRevealFile = {},
            onOpenComposer = {}, onDismissComposer = { closed += 1 }, onCommentChange = {}, onSubmit = {}, onDismissAlert = {},
        )
    }

    @Test
    fun backClosesAnInlineCommentWithoutText() {
        comment("").pressBack()
        assertEquals(1, closed)
    }

    @Test
    fun backFromTheDecisionHistoryLeadsToTheInboxAgain() {
        val registry = GoatDestinationRegistry()
        listOf(GoatRouteName.Settings, GoatRouteName.SettingsDecisionInbox).forEach { registry.register(it) {} }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.selectTab(WorkspaceTab.INBOX)
        overAPage { InboxHistoryHeader(navigator) }.click("Decision history")
        assertEquals(listOf(GoatRouteName.SettingsDecisionInbox), navigator.stack.map { it.route.name })
        navigator.goBack()
        assertTrue("Settings was never opened", navigator.stack.isEmpty())
        assertEquals(WorkspaceTab.INBOX, navigator.selectedTab)
    }
}

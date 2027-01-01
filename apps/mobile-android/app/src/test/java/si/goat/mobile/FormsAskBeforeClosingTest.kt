// discipline-allow: test-bloat-ratio Lost words and lost shares in forms, whose production files are in navigation/ and App/.
package si.goat.mobile

import android.content.Intent
import android.os.Looper
import androidx.activity.ComponentDialog
import androidx.activity.OnBackPressedDispatcher
import androidx.activity.OnBackPressedDispatcherOwner
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.designsystem.components.GoatDiscardGuard
import si.goat.mobile.designsystem.components.rememberGoatFormSheet
import si.goat.mobile.features.bots.tab.BotsNewBotSheet
import si.goat.mobile.features.devtools.diff.ReviewAddCommentModalSheet
import si.goat.mobile.features.devtools.terminal.TerminalComposeSheet
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.issues.IssueCommentPage
import si.goat.mobile.features.issues.IssueCreateScreen
import si.goat.mobile.features.issues.IssueDetail
import si.goat.mobile.features.issues.IssueDetailScreen
import si.goat.mobile.features.issues.IssueEditSheet
import si.goat.mobile.features.issues.IssueEditorState
import si.goat.mobile.features.issues.IssueRef
import si.goat.mobile.features.issues.IssueState
import si.goat.mobile.features.issues.IssueWriteInput
import si.goat.mobile.features.issues.IssuesHostCalls
import si.goat.mobile.features.issues.IssuesViewModel
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.prs.review.PRInlineReviewContent
import si.goat.mobile.features.prs.review.ReviewDecisionsUiState
import si.goat.mobile.features.settings.scheduledtasks.WebhookSecretOnceSheet
import si.goat.mobile.features.threads.ReportAiOutputSheet
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatWorkspaceApp
import si.goat.mobile.navigation.LocalUnsavedForms
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.navigation.open
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Text a person typed goes only when they say so: every way out of a form asks first. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-w411dp-h1800dp")
class FormsAskBeforeClosingTest {
    private var openUi: Beta26Ui? = null
    private var closed = 0
    private val question = "Discard changes?"
    private lateinit var pageBack: OnBackPressedDispatcher

    @Before
    fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After
    fun tearDown() {
        openUi?.close()
        Dispatchers.resetMain()
    }

    private val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})

    /** As in the app: over a page that hands its own Back down. */
    private fun page(content: @Composable () -> Unit) = Beta26Ui(navigator) {
        val page = LocalLifecycleOwner.current
        val owner = remember {
            object : OnBackPressedDispatcherOwner {
                override val lifecycle = page.lifecycle
                override val onBackPressedDispatcher = OnBackPressedDispatcher { closed += 1 }.also { pageBack = it }
            }
        }
        CompositionLocalProvider(LocalOnBackPressedDispatcherOwner provides owner, LocalUnsavedForms provides navigator) { content() }
    }.also { openUi = it }

    private fun Beta26Ui.back() {
        val sheet = ShadowDialog.getShownDialogs().lastOrNull { it.isShowing } as? ComponentDialog
        (sheet?.onBackPressedDispatcher ?: pageBack).onBackPressed()
        shadowOf(Looper.getMainLooper()).idle()
        repeat(4) { settle() }
    }

    /** The dimmed area behind a sheet. Material's name for it has invisible marks around it in this locale. */
    private fun Beta26Ui.tapOutside() {
        click(texts().first { "Close sheet" in it })
        repeat(4) { settle() }
    }

    /** Back asks, Keep editing keeps the form, and [close] asks as well until the person throws the text away. */
    private fun Beta26Ui.assertAsks(close: String) {
        back()
        assertTrue("Back asks: ${texts()}", has(question))
        assertEquals(0, closed)
        click("Keep editing")
        assertFalse(has(question))
        click(close)
        assertTrue("$close asks: ${texts()}", has(question))
        assertEquals(0, closed)
        click("Discard")
        assertEquals(1, closed)
    }

    private fun Beta26Ui.assertClosesOnBack() {
        back()
        assertFalse("${texts()}", has(question))
        assertEquals(1, closed)
    }

    private fun inlineComment(draft: String) = page {
        PRInlineReviewContent(
            ReviewDecisionsUiState(composerOpen = true, commentDraft = draft), onLongPressLine = { _, _ -> }, onTapLine = { _, _ -> }, onRevealFile = {},
            onOpenComposer = {}, onDismissComposer = { closed += 1 }, onCommentChange = {}, onSubmit = {}, onDismissAlert = {},
        )
    }

    @Test
    fun anInlineReviewComment() = inlineComment("Use a lock here").assertAsks("Close")

    @Test
    fun anEmptyInlineReviewCommentClosesAtOnce() = inlineComment(" ").assertClosesOnBack()

    private fun diffComment(draft: String) = page {
        ReviewAddCommentModalSheet(target = null, commentText = draft, onCommentTextChange = {}, onDismiss = { closed += 1 }, onSubmit = {})
    }

    @Test
    fun aCommentOnADiff() = diffComment("Use a lock here").assertAsks("Close")

    @Test
    fun aLinkWaitsForTheWordsInAForm() {
        val inbox = GoatDeepLink.Tab(WorkspaceTab.INBOX)
        val ui = diffComment("Use a lock here")
        fun open() {
            assertTrue(navigator.open(inbox))
            repeat(4) { ui.settle() }
        }
        open()
        assertTrue("the link asks: ${ui.texts()}", ui.has(question))
        ui.click("Keep editing")
        assertEquals(0, closed)
        assertNotEquals("the link is dropped", WorkspaceTab.INBOX, navigator.state.selectedTab)
        ui.back()
        ui.click("Discard")
        assertNotEquals("Back does not bring it back", WorkspaceTab.INBOX, navigator.state.selectedTab)
        open()
        ui.click("Discard")
        assertEquals(2, closed)
        assertEquals(WorkspaceTab.INBOX, navigator.state.selectedTab)
        assertFalse("asked once", ui.has(question))
    }

    @Test
    fun aLinkOpensAtOnceOverAnEmptyForm() {
        val ui = diffComment("")
        assertTrue(navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
        repeat(4) { ui.settle() }
        assertFalse(ui.has(question))
        assertEquals(WorkspaceTab.INBOX, navigator.state.selectedTab)
    }

    @Test
    fun aFormThatIsSavingStaysWhenALinkOpens() {
        val (isDirty, isBusy) = mutableStateOf(true) to mutableStateOf(true)
        val ui = page { rememberGoatFormSheet(isDirty.value, isBusy.value) { closed += 1 } }
        fun openAndDiscard() {
            assertTrue(navigator.open(GoatDeepLink.Tab(WorkspaceTab.INBOX)))
            repeat(4) { ui.settle() }
            assertTrue("the link waits: ${ui.texts()}", ui.has(question))
            ui.click("Discard")
        }
        for (dirty in listOf(true, false)) {
            isDirty.value = dirty
            repeat(4) { ui.settle() }
            openAndDiscard()
            assertEquals("the form stays, dirty $dirty", 0, closed)
            assertNotEquals("the link is dropped", WorkspaceTab.INBOX, navigator.state.selectedTab)
        }
        isDirty.value = true
        isBusy.value = false
        repeat(4) { ui.settle() }
        openAndDiscard()
        assertEquals(1, closed)
        assertEquals(WorkspaceTab.INBOX, navigator.state.selectedTab)
    }

    @Test
    fun aShareWaitsForTheWordsInAForm() {
        val (client, state) = PreviewGoatCoreClient() to GoatNavigationState()
        lateinit var shell: GoatNavigator
        val ui = Beta26Ui {
            shell = ViewModelProvider(LocalViewModelStoreOwner.current!!)[WorkspaceTabViewModelsHolder::class.java].navigator(state, client, true)
            GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true, navigation = state)
        }.also { openUi = it }
        val form = GoatDiscardGuard({ true }) {}
        shell.unsavedForms += form
        val share = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "From the browser")
        IncomingShareIntentInbox.ingestIntent(RuntimeEnvironment.getApplication(), share)
        repeat(4) { ui.settle() }
        assertTrue("the form asks and the page stays", form.isAsking && shell.stack.isEmpty())
        assertEquals("the share is kept", 1, IncomingShareIntentInbox.pending().size)
        shell.unsavedForms -= form
        repeat(4) { ui.settle() }
        assertEquals("its draft asks for a project when the form is gone", GoatRouteName.NewTaskProject, shell.topRoute?.name)
        assertTrue(IncomingShareIntentInbox.pending().isEmpty())
    }

    @Test
    fun anEmptyCommentOnADiffClosesAtOnce() = diffComment("").assertClosesOnBack()

    private fun terminalCommand() = page { TerminalComposeSheet(onDismiss = { closed += 1 }, onSendPayload = { error("nothing is sent") }) }

    @Test
    fun aTerminalCommand() {
        val ui = terminalCommand()
        ui.type("Terminal input", "git log --oneline")
        ui.tapOutside()
        assertTrue("A tap outside asks: ${ui.texts()}", ui.has(question))
        assertEquals(0, closed)
        ui.click("Keep editing")
        ui.assertAsks("Close Compose command")
    }

    @Test
    fun anEmptyTerminalCommandClosesAtOnce() = terminalCommand().assertClosesOnBack()

    /** The secret is shown once, so nothing but Done takes it away. */
    @Test
    fun aWebhookSecretStaysUntilDone() {
        val ui = page { WebhookSecretOnceSheet("whsec_test", onClose = { closed += 1 }) }
        ui.back()
        ui.tapOutside()
        assertEquals(0, closed)
        assertTrue("${ui.texts()}", ui.has("whsec_test"))
        ui.click("Done")
        assertEquals(1, closed)
    }

    private fun newBot(busy: Boolean = false) = page {
        BotsNewBotSheet(initialName = "Ada", machineName = "Mac", busy = busy, error = null, onClose = { closed += 1 }, onCreate = { _, _, _ -> })
    }

    @Test
    fun aNewBotWithANameOfItsOwn() {
        val ui = newBot()
        ui.type("Name", "Lantern keeper")
        ui.assertAsks("Close")
    }

    @Test
    fun aNewBotThatWasNotTouchedClosesAtOnce() = newBot().assertClosesOnBack()

    @Test
    fun aNewBotThatIsBeingMadeTurnsCloseOff() {
        val close = newBot(busy = true).clickable("Close").single()
        assertTrue(SemanticsProperties.Disabled in close.config)
    }

    @Test
    fun theWordsOfAReport() {
        val ui = page { ReportAiOutputSheet(null, onDismiss = { closed += 1 }) }
        ui.type("Details (optional)", "It told me to drink paint")
        ui.assertAsks("Cancel")
    }

    private val issue = IssueDetail("github.com", "goat-si/goat", 7, "https://github.com/goat-si/goat/issues/7", "Lantern", IssueState.OPEN, body = "It flickers")

    private fun issues() = IssuesViewModel(
        java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(IssuesHostCalls::class.java)) { _, _, _ -> null } as IssuesHostCalls,
        "mac", "/work", scope = CoroutineScope(Job().apply { cancel() }),
    )

    @Test
    fun anEditedIssue() {
        val editor = IssueEditorState.of(issue, canEditMetadata = false)
        assertFalse(editor.hasEdits)
        assertTrue("an emptied title counts too", editor.copy(title = "").hasEdits)
        val ui = page { IssueEditSheet(editor.copy(body = "It flickers at night"), isSaving = false, locale = Locale.US, viewModel = issues()) }
        ui.back()
        assertTrue("Back asks: ${ui.texts()}", ui.has(question))
        ui.click("Keep editing")
        ui.click("Close")
        assertTrue("Close asks: ${ui.texts()}", ui.has(question))
    }

    @Test
    fun anIssueOnlyHasNoCommentsOnceTheComputerSaysSo() {
        val answer = CompletableDeferred<CoreValueResult<IssueCommentPage>>()
        val none = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(IssuesHostCalls::class.java)) { _, _, _ -> null } as IssuesHostCalls
        val calls = object : IssuesHostCalls by none {
            override suspend fun getIssue(environmentId: String, cwd: String, issue: IssueRef, threadId: String?) =
                CoreValueResult.Success(this@FormsAskBeforeClosingTest.issue)
            override suspend fun listIssueComments(environmentId: String, cwd: String, issue: IssueRef, page: Int, threadId: String?) = answer.await()
            override suspend fun writeIssue(
                environmentId: String, cwd: String, issue: IssueRef, input: IssueWriteInput, expectedAccountId: String?, threadId: String?,
            ) = CoreValueResult.Failure("Read only.")
        }
        val viewModel = IssuesViewModel(calls, "mac", "/work", scope = CoroutineScope(Job() + Dispatchers.Main))
        viewModel.openIssue(issue.ref)
        val ui = page { IssueDetailScreen(viewModel, "comment", onRetry = {}, onNavigateBack = {}) }
        assertTrue(ui.has("Lantern"))
        assertFalse("still loading: ${ui.texts()}", ui.has("No comments yet."))
        answer.complete(CoreValueResult.Success(IssueCommentPage(emptyList(), hasOlder = false)))
        ui.settle()
        assertTrue("answered: ${ui.texts()}", ui.has("No comments yet."))
    }

    @Test
    fun aNewIssue() {
        val viewModel = issues()
        val ui = page { IssueCreateScreen(viewModel, "goat", onNavigateBack = { closed += 1 }, onCreated = { _, _ -> }) }
        ui.type("Title", "The lantern flickers")
        ui.assertAsks("Back")
    }

    @Test
    fun aNewIssueWithoutTextClosesAtOnce() {
        val viewModel = issues()
        page { IssueCreateScreen(viewModel, "goat", onNavigateBack = { closed += 1 }, onCreated = { _, _ -> }) }.assertClosesOnBack()
    }

    /** Done is the only way out of this sheet. */
    @Test
    @Config(qualifiers = "en-w360dp-h280dp-mdpi")
    fun aWebhookSecretKeepsAWholeDoneButtonInASmallWindow() {
        val done = page { si.goat.mobile.features.settings.scheduledtasks.WebhookSecretOnceSheet("whsec_" + "a1b2c3d4".repeat(8), onClose = {}) }.heightOf("Done")
        assertTrue("Done is ${done}dp high", done >= 48)
    }
}

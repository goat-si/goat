package si.goat.mobile

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.LiveApprovalOption
import si.goat.mobile.core.LiveDecisionError
import si.goat.mobile.core.LiveDecisionInboxSnapshot
import si.goat.mobile.core.LiveDecisionItem
import si.goat.mobile.core.LiveDecisionKind
import si.goat.mobile.core.LiveUserInputOption
import si.goat.mobile.core.LiveUserInputQuestion
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.newtask.PromptLinkRepository
import si.goat.mobile.features.reviewdecisions.DecisionEnvironment
import si.goat.mobile.features.reviewdecisions.DecisionHistoryFormat
import si.goat.mobile.features.reviewdecisions.DecisionHistoryPage
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.features.reviewdecisions.DecisionHistoryScreen
import si.goat.mobile.features.reviewdecisions.DecisionProjectScope
import si.goat.mobile.features.reviewdecisions.LiveDecisionInboxRepository
import si.goat.mobile.features.reviewdecisions.LiveDecisionsFormat
import si.goat.mobile.features.reviewdecisions.LiveDecisionsScreen
import si.goat.mobile.features.reviewdecisions.LiveDecisionsViewModel
import si.goat.mobile.features.reviewdecisions.PRInlineReviewScreen
import si.goat.mobile.features.reviewdecisions.PreviewReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.PromptLinkParse
import si.goat.mobile.features.reviewdecisions.PromptLinksResolver
import si.goat.mobile.features.reviewdecisions.REVIEW_COMMENT_MAX_ATTACHMENTS
import si.goat.mobile.features.reviewdecisions.REVIEW_COMMENT_MAX_IMAGE_BYTES
import si.goat.mobile.features.reviewdecisions.REVIEW_COMMENT_PASTE_ALERT_TITLE
import si.goat.mobile.features.reviewdecisions.ReviewAndDecisionsViewModel
import si.goat.mobile.features.reviewdecisions.ReviewCommentAttachmentReleaser
import si.goat.mobile.features.reviewdecisions.ReviewCommentImageAttachment
import si.goat.mobile.features.reviewdecisions.ReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.ReviewDiffParser
import si.goat.mobile.features.reviewdecisions.ThreadPromptLinkController
import si.goat.mobile.features.reviewdecisions.ThreadPromptLinkDialog
import si.goat.mobile.features.reviewdecisions.ThreadPromptLinkHost
import si.goat.mobile.features.reviewdecisions.ThreadPromptParse
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.registerWorkspaceDestinations

/** N4 Wave 12G review, decisions, and prompt-link tests (N4-05, N4-09, Decisions route, N4-03). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GReviewN4Test {
    @Before fun setUpMain() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDownMain() = Dispatchers.resetMain()

    private val samplePatch = "@@ -1,2 +1,3 @@ fun main()\n line one\n-old two\n+new two\n+new three"

    @Test
    fun n405_sameLineTapDuringPendingRangeOpensComposerAndClearsPendingRange() {
        val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
        val file = ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch)
        vm.loadReview("git:working-tree", "Working tree", listOf(file))

        vm.longPressLine("src/App.kt", 2)
        assertNotNull(vm.uiState.value.pendingRange)
        vm.tapLine("src/App.kt", 2)

        assertNull(vm.uiState.value.pendingRange)
        assertTrue(vm.uiState.value.composerOpen)
        assertEquals(2 to 2, vm.uiState.value.target?.startIndex to vm.uiState.value.target?.endIndex)
    }

    @Test
    fun n405_clearSelectionClearsPendingRangeAndMultiLineTarget() {
        val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
        vm.loadReview("git:working-tree", "Working tree", listOf(ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch)))
        vm.longPressLine("src/App.kt", 1)
        vm.tapLine("src/App.kt", 3)
        assertEquals(1 to 3, vm.uiState.value.target?.startIndex to vm.uiState.value.target?.endIndex)

        vm.clearSelection()
        assertNull(vm.uiState.value.pendingRange)
        assertNull(vm.uiState.value.target)
    }

    @Test
    fun n405_commentAttachmentsEnforceLimitsPasteAlertReleaseOnDismissAndCarryIntoComposer() {
        val releasedIds = mutableListOf<String>()
        val vm = ReviewAndDecisionsViewModel(
            repository = PreviewReviewDecisionsRepository(),
            attachmentReleaser = ReviewCommentAttachmentReleaser { released -> releasedIds += released.map { it.id } },
        )
        vm.loadReview("git:working-tree", "Working tree", listOf(ReviewDiffParser.parseFilePatch("f1", "src/App.kt", samplePatch)))
        fun img(id: String, size: Long = 1024L, mime: String = "image/png") =
            ReviewCommentImageAttachment(id = id, name = "$id.png", mimeType = mime, sizeBytes = size, fileUri = "file:///$id.png")

        vm.tapLine("src/App.kt", 2)
        vm.pasteCommentImages(listOf(img("too-big", size = REVIEW_COMMENT_MAX_IMAGE_BYTES + 1L)))
        assertEquals(REVIEW_COMMENT_PASTE_ALERT_TITLE, vm.uiState.value.alert?.title)
        assertEquals("A pasted image exceeds the 10 MB attachment limit.", vm.uiState.value.alert?.message)
        assertEquals(listOf("too-big"), releasedIds)
        vm.dismissAlert()

        vm.pasteCommentImages(listOf(img("bad-read", size = 0L)))
        assertEquals(REVIEW_COMMENT_PASTE_ALERT_TITLE, vm.uiState.value.alert?.title)
        assertEquals("Could not read a pasted image.", vm.uiState.value.alert?.message)
        assertTrue("bad-read" in releasedIds)
        vm.dismissAlert()

        vm.addPickedCommentImages(listOf(img("pick-1"), img("bad-mime", mime = "application/pdf")))
        assertEquals(listOf("pick-1"), vm.uiState.value.commentAttachments.map { it.id })
        assertEquals("Unsupported file type for 'bad-mime.png'.", vm.uiState.value.alert?.message)
        vm.dismissAlert()

        vm.pasteCommentImages(listOf(img("paste-1")))
        assertEquals(listOf("pick-1", "paste-1"), vm.uiState.value.commentAttachments.map { it.id })
        vm.removeCommentAttachment("pick-1")
        assertTrue("pick-1" in releasedIds)

        vm.dismissComposer()
        assertTrue(vm.uiState.value.commentAttachments.isEmpty())
        assertTrue("paste-1" in releasedIds)

        releasedIds.clear()
        vm.setComposerDraft("", caret = 0, attachments = (1..99).map { img("existing-$it") })
        vm.tapLine("src/App.kt", 2)
        vm.addPickedCommentImages(listOf(img("keep-100"), img("overflow-101")))
        vm.updateComment("Check screenshot")
        vm.submitComment()

        assertEquals(REVIEW_COMMENT_MAX_ATTACHMENTS, vm.uiState.value.composer.attachments.size)
        assertEquals("keep-100", vm.uiState.value.composer.attachments.last().id)
        assertEquals(listOf("overflow-101"), releasedIds)
        assertEquals(
            "1 comment attachment was not added. Messages can contain at most $REVIEW_COMMENT_MAX_ATTACHMENTS attachments.",
            vm.uiState.value.alert?.message,
        )
        assertTrue(vm.uiState.value.commentAttachments.isEmpty())
    }

    @Test
    fun n409_decisionHistoryPreservesCleanServerErrorMessageBeforeFallback() {
        val repo = object : ReviewDecisionsRepository {
            override suspend fun loadDecisions(query: DecisionHistoryQuery): Result<DecisionHistoryPage> =
                Result.failure(IllegalStateException("Host refused decision list for read-only token."))
        }
        val vm = ReviewAndDecisionsViewModel(repo, listOf(DecisionEnvironment("env-1", "Mac Studio")))
        vm.refreshHistory()
        assertEquals("Host refused decision list for read-only token.", vm.uiState.value.history.sections.single().error)
    }

    @Test
    fun n409_formatSettingsErrorMatchesRnTechnicalDumpAndStackFiltering() {
        val fallback = DecisionHistoryFormat.LOAD_ERROR_FALLBACK
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("", fallback))
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("[object Object]", fallback))
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("TypeError: Cannot read properties of undefined", fallback))
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("connect ECONNREFUSED 127.0.0.1:4000", fallback))
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("<!doctype html><html>502</html>", fallback))
        assertEquals(
            "Permission denied for this machine.",
            DecisionHistoryFormat.formatSettingsError("Permission denied for this machine.\n    at fetch (client.ts:42:11)", fallback),
        )
        assertEquals(fallback, DecisionHistoryFormat.formatSettingsError("    at fetch (client.ts:42:11)", fallback))
    }

    @Test
    fun n409_projectsSubmenuFiltersBySelectedEnvironmentsAndActivatesFilterIcon() {
        val studio = DecisionEnvironment("env-studio", "Mac Studio")
        val mini = DecisionEnvironment("env-mini", "Mac Mini")
        val goat = DecisionProjectScope("proj-goat", "goat", setOf("env-studio"))
        val legacy = DecisionProjectScope("proj-legacy", "legacy", setOf("env-mini"), archived = true)
        val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository(), listOf(studio, mini), listOf(goat, legacy))

        assertFalse(vm.uiState.value.history.hasActiveFilter)
        assertEquals("All environments", vm.uiState.value.history.environmentSummary)
        assertEquals("All projects", vm.uiState.value.history.selectedProjectLabel)
        assertEquals("legacy \u00b7 Archived", DecisionHistoryFormat.projectMenuLabel(legacy))

        vm.selectHistoryProject("proj-legacy")
        assertTrue(vm.uiState.value.history.hasActiveFilter)
        assertEquals("legacy", vm.uiState.value.history.selectedProjectLabel)

        vm.toggleHistoryEnvironment("env-mini")
        assertEquals("1 environment", vm.uiState.value.history.environmentSummary)
        assertEquals(listOf("proj-goat"), vm.uiState.value.history.selectableProjects.map { it.key })
        assertEquals("Unavailable project", vm.uiState.value.history.selectedProjectLabel)

        vm.selectAllHistoryEnvironments()
        vm.selectHistoryProject(null)
        assertFalse(vm.uiState.value.history.hasActiveFilter)
    }

    @Test
    fun decisionsRouteIsRegisteredOnWorkspaceNavigator() {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(PreviewGoatCoreClient(), ThreadDraftStore(), true) { null }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})

        assertTrue(navigator.canOpen(GoatRouteName.Decisions))
        assertTrue(navigator.navigate(GoatRoute.Decisions))
        assertEquals(GoatRoute.Decisions, navigator.topRoute)
        val historyRoute = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox))
        assertTrue(navigator.navigate(historyRoute))
        assertEquals(historyRoute, navigator.topRoute)
    }

    @Test
    fun liveDecisionsViewModelHandlesQueueSkipDurableDecisionApprovalUserInputAndErrors() {
        val answered = mutableListOf<Triple<String, String, String>>()
        val approved = mutableListOf<Pair<String, String>>()
        val submittedInputs = mutableListOf<Map<String, String>>()
        val record = PreviewReviewDecisionsRepository.samplePage().items.single()
        val decisionItem = LiveDecisionItem("item-decision", "env-studio", "Mac Studio", "thr-1", "Release cut", LiveDecisionKind.DECISION, record.title, record.context, record)
        val approvalItem = LiveDecisionItem("item-approval", "env-studio", "Mac Studio", "thr-2", "Deploy", LiveDecisionKind.APPROVAL, "Run a command", "pnpm release", requestId = "req-app-1", approvalOptions = listOf(LiveApprovalOption("accept", "Allow once"), LiveApprovalOption("decline", "Decline")))
        val questionItem = LiveDecisionItem("item-question", "env-studio", "Mac Studio", "thr-3", "API shape", LiveDecisionKind.USER_INPUT, "Clarify", requestId = "req-q-1", userInputQuestions = listOf(LiveUserInputQuestion("q1", "Which region?", listOf(LiveUserInputOption("us", "US East", "Primary")))))
        val remaining = mutableListOf(decisionItem, approvalItem, questionItem)
        val repo = object : LiveDecisionInboxRepository {
            override suspend fun loadLiveDecisionInbox() = Result.success(LiveDecisionInboxSnapshot(remaining.toList(), unlistedApprovals = 2))
            override suspend fun answerLiveDecision(environmentId: String, decisionId: String, answer: String): Result<Unit> {
                answered += Triple(environmentId, decisionId, answer)
                remaining.removeAll { it.id == "item-decision" }
                return Result.success(Unit)
            }
            override suspend fun respondLiveApproval(environmentId: String, threadId: String, requestId: String, decision: String): Result<Unit> {
                approved += requestId to decision
                remaining.removeAll { it.id == "item-approval" }
                return Result.success(Unit)
            }
            override suspend fun submitLiveUserInput(environmentId: String, threadId: String, requestId: String, answers: Map<String, String>): Result<Unit> {
                submittedInputs += answers
                remaining.removeAll { it.id == "item-question" }
                return Result.success(Unit)
            }
        }

        val vm = LiveDecisionsViewModel(repo)
        vm.refresh()
        assertEquals("item-decision", vm.uiState.value.current?.id)
        assertEquals("3 decisions waiting", LiveDecisionsFormat.queueCountLabel(3, partial = false))
        assertEquals("Mac Studio \u00b7 1 of 3", LiveDecisionsFormat.environmentStatusLine("Mac Studio", 1, 3))
        assertEquals("1 older approval is not listed here. It is docked in its thread, which the thread list shows as waiting for you.", LiveDecisionsFormat.unlistedApprovalsNotice(1))
        assertEquals("2 older approvals are not listed here. Each is docked in its thread, which the thread list shows as waiting for you.", LiveDecisionsFormat.unlistedApprovalsNotice(2))

        vm.selectDecisionOption("item-decision", "no")
        vm.skip()
        assertEquals("item-approval", vm.uiState.value.current?.id)
        assertEquals("no", vm.uiState.value.selectedDecisionOption(decisionItem))

        vm.respondCurrentApproval("accept")
        assertEquals(listOf("req-app-1" to "accept"), approved)
        assertEquals("item-question", vm.uiState.value.current?.id)

        assertNull(vm.uiState.value.resolvedUserInputAnswers(questionItem))
        vm.selectUserInputOption("item-question", "q1", "us")
        vm.submitCurrentUserInput()
        assertEquals(listOf(mapOf("q1" to "us")), submittedInputs)

        assertEquals("item-decision", vm.uiState.value.current?.id)
        vm.submitCurrentDecision()
        assertEquals(listOf(Triple("env-studio", record.id, "no")), answered)
        assertNull(vm.uiState.value.current)
    }

    @Test
    fun n403_buildNewThreadLinkWithoutPromptLinkParamsAndThreadPromptParsingMatchRn() {
        val link = PromptLinksResolver.buildNewThreadLink("Swear count & rating?", PromptLinkRepository("goat-si", "goat"), "claudeAgent", "opus")
        assertTrue(link.startsWith("goat2://new?"))
        val parsed = PromptLinksResolver.parseNewThreadLink(PromptLinksResolver.appPath(link)!!.query) as PromptLinkParse.NewThread
        assertEquals("Swear count & rating?", parsed.prompt.text)
        assertEquals("goat-si/goat", parsed.repository)
        assertEquals("claudeagent", parsed.provider)
        assertEquals("opus", parsed.model)
        assertFalse(PromptLinksResolver.buildNewThreadLink("Hi", model = "opus").contains("model="))
        assertEquals("https://app.t3.codes/new?prompt=Hi", PromptLinksResolver.buildNewThreadLink("Hi", origin = "https://app.t3.codes"))
        assertEquals("?panel=diff", PromptLinksResolver.withoutPromptLinkParams("?prompt=x&repo=a/b&panel=diff"))
        assertEquals("", PromptLinksResolver.withoutPromptLinkParams("?prompt=x&pr=a/b/1"))
        assertEquals("goat2-dev://threads/env-1/thr-1?prompt=Fix+it", PromptLinksResolver.promptLinkDeepLink("/env-1/thr-1?prompt=Fix+it", "goat2-dev"))
        assertEquals("Fix it", (PromptLinksResolver.parseThreadLinkPrompt("?prompt=Fix+it") as ThreadPromptParse.Ready).prompt?.text)
        assertNull((PromptLinksResolver.parseThreadLinkPrompt("?panel=diff") as ThreadPromptParse.Ready).prompt)
        assertEquals(
            "This prompt had only hidden characters, so it may be malicious. GOAT did not open it.",
            (PromptLinksResolver.parseThreadLinkPrompt(mapOf("prompt" to "\u200B")) as ThreadPromptParse.Refused).message,
        )
    }

    @Test
    fun n403_threadPromptLinkControllerHandlesFillKeepAskRefusedDraftLoadFailureAndDedupe() {
        val controller = ThreadPromptLinkController()
        var draft = ""
        var cleared = 0

        controller.handle("Review the diff", "env-1:thr-1", { draft }, { draft = it }, { cleared++ })
        assertEquals("Review the diff", draft)
        assertEquals(1, cleared)
        assertEquals("Prompt from a link", (controller.dialog.value as ThreadPromptLinkDialog.Notice).title)
        controller.dismiss()

        // Duplicate param ignored until reset to null.
        controller.handle("Review the diff", "env-1:thr-1", { draft }, { draft = "overwritten" }, { cleared++ })
        assertEquals(1, cleared)

        // KEEP when draft already equals prompt.
        controller.handle(null, "env-1:thr-1", { draft }, {}, {})
        var appliedOnKeep = false
        controller.handle("Review the diff", "env-1:thr-1", { draft }, { appliedOnKeep = true }, { cleared++ })
        assertFalse(appliedOnKeep)
        assertTrue(controller.dialog.value is ThreadPromptLinkDialog.Notice)
        controller.dismiss()

        // ASK when existing draft differs, with hidden-char notice.
        controller.handle(null, "env-1:thr-1", { draft }, {}, {})
        controller.handle("\u200BNew linked prompt", "env-1:thr-1", { draft }, { draft = it }, { cleared++ })
        val ask = controller.dialog.value as ThreadPromptLinkDialog.ConfirmReplace
        assertEquals("Linked prompt ready. Replace draft?", ask.title)
        assertEquals("This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.", ask.message)
        controller.confirmReplace { draft = it }
        assertEquals("New linked prompt", draft)

        // Drafts load failure refuses without modifying draft.
        controller.handle(null, "env-1:thr-1", { draft }, {}, {})
        controller.handle("Another", "env-1:thr-1", { draft }, { draft = it }, { cleared++ }, draftsLoadFailed = true)
        val failed = controller.dialog.value as ThreadPromptLinkDialog.Refused
        assertEquals("Could not open link", failed.title)
        assertEquals("Drafts could not be loaded, so the prompt was not added.", failed.message)
        assertEquals("New linked prompt", draft)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GReviewN4UiTest {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    private lateinit var root: RootForTest
    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
    private fun nodes(): List<SemanticsNode> {
        val views = runCatching {
            val wmg = Class.forName("android.view.WindowManagerGlobal")
            val instance = wmg.getMethod("getInstance").invoke(null)
            val field = wmg.getDeclaredField("mViews").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            (field.get(instance) as? List<android.view.View>).orEmpty()
        }.getOrDefault(emptyList())
        val roots = mutableListOf<RootForTest>()
        fun walk(v: android.view.View) {
            if (v is RootForTest) roots += v
            if (v is android.view.ViewGroup) {
                for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
        }
        views.forEach(::walk)
        val activeRoots = roots.ifEmpty { listOf(root) }
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        return activeRoots.flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }
    private fun texts() = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }
    private fun descriptions() = nodes().flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
    private fun clickByDescription(desc: String) {
        val node = nodes().first { desc in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
        assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
        idle()
    }
    private fun clickByText(label: String) {
        val node = nodes().first { label in it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }
        assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
        idle()
    }
    private fun mounted(content: @Composable () -> Unit, verify: () -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            idle()
            verify()
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }

    @Test
    fun n405_stickyRangeBarCancelsAndCommentSheetRendersPreviewAndAttachments() {
        val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
        val patch = "@@ -1,2 +1,3 @@\n keep\n-oldVal\n+newVal\n+extraVal"
        vm.loadReview("git:working-tree", "Working tree", listOf(ReviewDiffParser.parseFilePatch("f1", "src/Sample.kt", patch)))
        mounted({ PRInlineReviewScreen(vm) }) {
            vm.longPressLine("src/Sample.kt", 1)
            idle()
            assertTrue("Select range end" in descriptions())
            assertTrue("Cancel" in descriptions())
            clickByDescription("Cancel")
            assertFalse("Select range end" in descriptions())

            vm.tapLine("src/Sample.kt", 2)
            vm.addPickedCommentImages(listOf(ReviewCommentImageAttachment("img-1", "shot.png", "image/png", 512L, "file:///shot.png")))
            idle()
            assertTrue("Add Comment" in texts())
            assertTrue("newVal" in texts())
            assertTrue("Add image" in descriptions())
            assertTrue("shot.png" in texts())
            assertTrue("Remove shot.png" in descriptions())
        }
    }

    @Test
    fun n409_decisionHistoryFilterExposesProjectsSubmenuAndActiveState() {
        val vm = ReviewAndDecisionsViewModel(
            PreviewReviewDecisionsRepository(),
            listOf(DecisionEnvironment("env-studio", "Mac Studio")),
            listOf(DecisionProjectScope("proj-goat", "goat", setOf("env-studio"))),
        )
        mounted({ DecisionHistoryScreen(vm, onBack = {}, onPairMachine = {}) }) {
            val before = nodes().first { "Filter settings environments and projects" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertEquals(false, before.config.getOrNull(SemanticsProperties.Selected))
            clickByDescription("Filter settings environments and projects")
            assertTrue("Settings scope" in texts())
            assertTrue("All projects" in texts())
            clickByText("All projects")
            clickByText("goat")
            val after = nodes().first { "Filter settings environments and projects" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            assertEquals(true, after.config.getOrNull(SemanticsProperties.Selected))
            assertEquals("proj-goat", vm.uiState.value.history.selectedProjectKey)
        }
    }

    @Test
    fun liveDecisionsScreenRendersHistoryEntryErrorCopyAndGating() {
        var openedHistory = 0
        var openedThread: Pair<String, String>? = null
        val snapshot = LiveDecisionInboxSnapshot(
            errors = listOf(
                LiveDecisionError("env-old", "thr-old", code = "remote_outdated", message = "old", environmentLabel = "Mini"),
                LiveDecisionError("env-1", "thr-1", message = "Host timeout"),
            ),
            unlistedApprovals = 1,
        )
        val repo = object : LiveDecisionInboxRepository {
            override suspend fun loadLiveDecisionInbox() = Result.success(snapshot)
            override suspend fun answerLiveDecision(environmentId: String, decisionId: String, answer: String) = Result.success(Unit)
            override suspend fun respondLiveApproval(environmentId: String, threadId: String, requestId: String, decision: String) = Result.success(Unit)
            override suspend fun submitLiveUserInput(environmentId: String, threadId: String, requestId: String, answers: Map<String, String>) = Result.success(Unit)
        }
        val vm = LiveDecisionsViewModel(repo)
        mounted({ LiveDecisionsScreen(vm, onBack = {}, onOpenDecisionHistory = { openedHistory++ }, onOpenThread = { e, t -> openedThread = e to t }) }) {
            assertTrue("Decisions" in texts())
            assertTrue("Decision inbox and history" in texts())
            assertTrue("Update GOAT 2 on Mini" in texts())
            assertTrue("Some decisions could not be loaded." in texts())
            assertTrue("Host timeout" in texts())
            clickByDescription("Decision inbox and history")
            assertEquals(1, openedHistory)
            clickByDescription("Go to thread")
            assertEquals("env-1" to "thr-1", openedThread)
        }
        mounted({ LiveDecisionsScreen(vm, onBack = {}, onOpenDecisionHistory = null, onOpenThread = null) }) {
            assertFalse("Decision inbox and history" in texts())
            assertFalse("Go to thread" in texts())
        }
    }

    @Test
    fun n403_threadPromptLinkHostRendersReplaceConfirmationDialog() {
        var draft = "Existing draft"
        var cleared = 0
        mounted({ ThreadPromptLinkHost("Linked replacement", "env-1:thr-1", { draft }, { draft = it }, { cleared++ }) }) {
            assertEquals(1, cleared)
            assertTrue("Linked prompt ready. Replace draft?" in texts())
            assertTrue("Keep mine" in texts())
            clickByText("Replace")
            assertEquals("Linked replacement", draft)
        }
    }
}

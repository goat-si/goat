package si.goat.mobile

import android.net.Uri
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.lifecycle.ViewModelProvider
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.features.devtools.diff.DiffContextReveal
import si.goat.mobile.features.devtools.diff.DiffFileLines
import si.goat.mobile.features.devtools.diff.DiffReviewCommentDispatcher
import si.goat.mobile.features.devtools.diff.DiffViewerScreen
import si.goat.mobile.features.devtools.diff.DiffViewerViewModel
import si.goat.mobile.features.devtools.diff.DiffVirtualItem
import si.goat.mobile.features.devtools.diff.ReviewCommentImageAttachment
import si.goat.mobile.features.devtools.diff.ReviewPastedImageCache
import si.goat.mobile.features.devtools.diff.buildDiffVirtualItems
import si.goat.mobile.features.devtools.diff.diffContextGaps
import si.goat.mobile.features.devtools.files.FilesBrowserViewModel
import si.goat.mobile.features.devtools.files.FilesWorkspaceWatch
import si.goat.mobile.features.devtools.files.MAX_CLIPBOARD_CHARS
import si.goat.mobile.features.devtools.files.WorkspaceFileText
import si.goat.mobile.features.devtools.files.WorkspaceHtmlAssets
import si.goat.mobile.features.devtools.files.WorkspaceRichMediaState
import si.goat.mobile.features.devtools.files.copyableText
import si.goat.mobile.features.devtools.files.renderedPart
import si.goat.mobile.features.devtools.files.runFilesWorkspaceWatch
import si.goat.mobile.features.devtools.worktrees.LiveWorktreeInventoryCalls
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryRow
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryThread
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryViewModel
import si.goat.mobile.features.devtools.worktrees.WorktreeThreadScope
import si.goat.mobile.features.git.GitActionStateStore
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.git.GitStackedAction
import si.goat.mobile.features.git.GitStackedActionOutcome
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.features.git.GitText
import si.goat.mobile.features.git.WorkspaceChangedEvent
import si.goat.mobile.features.git.WorkspaceFrame
import si.goat.mobile.features.git.WorkspaceWatchingEvent
import si.goat.mobile.features.git.gitActionProgressFor
import si.goat.mobile.features.git.resolve
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.RustProjectedThreadBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FRemoteTarget
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.mcpapp.McpAppTestComposeHost
import si.goat.mobile.features.richcontent.media.PasteInlineResult
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BOARD_PLAN_GOAL_TITLE
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardPlanEditor
import si.goat.mobile.features.threads.board.ThreadBoardPlanEditorBody
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskDraftAttachmentSource
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskDraftScreen
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.registerNewTaskDestinations
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .22 lane A8: New Task files, the board plan editor, diffs, Files, worktrees, git progress, browser. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp")
class Beta22DevToolsNewTaskBoardTest {
    private var host: McpAppTestComposeHost? = null
    private val context get() = RuntimeEnvironment.getApplication()

    @After
    fun close() {
        host?.dispose()
        GitActionStateStore.clearAllForTest()
        GitLiveSubscriptionStore.resetForTesting()
        Dispatchers.resetMain()
    }

    // ---- New Task files ----

    @Test
    fun aFileTileOfTheDraftOpensTheFileOnThisPhone() {
        val file = localFile("notes.txt", "Hello from the draft".toByteArray())
        val registry = GoatDestinationRegistry()
        val client = HostClient()
        registry.registerNewTaskDestinations(client, ThreadDraftStore())
        registry.register(GoatRouteName.Thread) { route ->
            NewTaskDraftScreen(((route as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft, client, rememberNewTaskFlow(client))
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft("d1", "mac", "p1"))))
        lateinit var store: NewTaskFlowStore
        show(prepare = { activity ->
            val holder = ViewModelProvider(activity)[NewTaskFlowHolder::class.java]
            store = holder.store
            holder.controller(client).addAttachments("d1", listOf(attachment("a1", "notes.txt", "text/plain", file)))
        }) {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { navigator.topRoute?.let { registry.Content(it) } }
        }
        click("Open notes.txt")
        assertEquals("a1", (navigator.topRoute as GoatRoute.NewTaskAttachment).attachmentId)
        waitFor("the text of the file") { texts().any { "Hello from the draft" in it } }

        click("File actions")
        click("Remove from draft")
        assertTrue("the covered draft loses the file: ${texts()}", store.get("d1").attachments.isEmpty())
        assertTrue(navigator.topRoute is GoatRoute.Thread)
    }

    private fun draftSource(client: HostClient, store: NewTaskFlowStore, scope: CoroutineScope, vararg files: ComposerAttachment): NewTaskDraftAttachmentSource {
        val controller = NewTaskDraftController(client, store, scope)
        store.update("d1") { it.copy(project = NewTaskProjectRef("mac", "p1"), attachments = files.toList()) }
        return NewTaskDraftAttachmentSource(context, client, store, controller, "d1", Dispatchers.Unconfined)
    }

    @Test
    fun aFileOfAZipJoinsTheDraftUnderTheMachinesLimits() = runTest(UnconfinedTestDispatcher()) {
        val client = HostClient()
        val store = NewTaskFlowStore()
        val target = checkNotNull(draftSource(client, store, this).draftTarget)
        assertNull(target.addFile("src/deep/App.kt", "text/plain", "fun main()".toByteArray()))
        val added = store.get("d1").attachments.single()
        assertEquals("App.kt" to "text/plain", added.name to added.mimeType)
        assertEquals("fun main()", File(checkNotNull(Uri.parse(added.uriString).path)).readText())

        client.takesFiles = false
        assertNotNull("this machine takes no files", target.addFile("b.txt", "text/plain", ByteArray(5)))
        assertNull("but it takes images", target.addFile("img/b.png", "image/png", ByteArray(5)))
        assertEquals(AttachmentKind.IMAGE, store.get("d1").attachments.last().kind)
        client.takesFiles = true

        client.maxUploadBytes = 4
        assertNotNull("over the limit is refused with a reason", target.addFile("big.txt", "text/plain", ByteArray(5)))
        client.maxUploadBytes = 1_000
        store.update("d1") { it.copy(submitting = true) }
        assertNotNull("a task that is being sent takes nothing more", target.addFile("late.txt", "text/plain", ByteArray(5)))
        assertEquals(2, store.get("d1").attachments.size)
    }

    @Test
    fun pastingInlineKeepsTheMessageLimitAndMissingFilesSaySo() = runTest(UnconfinedTestDispatcher()) {
        val store = NewTaskFlowStore()
        val file = localFile("p.txt", "pasted".toByteArray())
        val source = draftSource(HostClient(), store, this, attachment("a1", "p.txt", "text/plain", file))
        assertEquals("pasted", (source.load("a1") as HostCallResult.Success).value.bytes.decodeToString())
        store.update("d1") { it.copy(text = "x".repeat(119_999)) }
        assertEquals(PasteInlineResult.ExceedsInputLimit, source.pasteInline("a1", "pasted"))
        store.update("d1") { it.copy(text = "Look") }
        assertEquals(PasteInlineResult.Pasted, source.pasteInline("a1", "pasted"))
        assertEquals("Look\n\npasted", store.get("d1").text)
        assertTrue(source.load("a1") is HostCallResult.Failure)
        assertFalse(source.canPasteInline("a1"))
    }

    // ---- Board plan ----

    private class PlanClient(var plan: BoardPlanView, var readable: Boolean = true) : ThreadBoardClient {
        val sent = mutableListOf<BoardPlanInput>()
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
        override suspend fun readPlan(boardId: String) = plan.takeIf { readable }
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult {
            sent += input
            if (input.expectedRevision != plan.revision) return BoardWriteResult.Refused(BOARD_PLAN_CONFLICT_CODE)
            plan = BoardPlanView(input.goal, plan.revision + 1, outcomes = input.outcomes.map { BoardOutcome(it.id, it.text, channel = it.channel, members = it.members) })
            return BoardWriteResult.Ok
        }
    }

    private val plan = BoardPlanView(
        BoardGoal("Ship", "It is live"), revision = 3,
        outcomes = listOf(BoardOutcome("o1", "Build", channel = "dev", members = listOf("m1")), BoardOutcome("o2", "Test"), BoardOutcome("o3", "Tell")),
    )

    private fun CoroutineScope.editor(client: PlanClient) = ThreadBoardPlanEditor("brd", client, this) { "new-1" }.also { it.load() }

    @Test
    fun theWholePlanIsEditedAndSavedAsOneRevision() = runTest(UnconfinedTestDispatcher()) {
        val client = PlanClient(plan)
        val editor = editor(client)
        assertFalse("nothing changed yet", editor.state.value.canSave)
        editor.setGoalTitle(" Ship it ")
        editor.setOutcome("o1", "Build twice")
        editor.removeOutcome("o2")
        editor.setNewOutcome(" Celebrate ")
        var saved = false
        editor.save { saved = true }
        assertTrue(saved)
        val sent = client.sent.single()
        assertEquals(3L to BoardGoal("Ship it", "It is live"), sent.expectedRevision to sent.goal)
        assertEquals(listOf("o1" to "Build twice", "o3" to "Tell", "new-1" to "Celebrate"), sent.outcomes.map { it.id to it.text })
        assertEquals("dev" to listOf("m1"), sent.outcomes.first().let { it.channel to it.members })

        editor.setGoalLine("")
        assertFalse("a goal needs both lines", editor.state.value.canSave)
        editor.setGoalLine("x".repeat(501))
        assertFalse(editor.state.value.canSave)
    }

    @Test
    fun aConflictMergesBothPlansAndSavesOnlyWhenAskedAgain() = runTest(UnconfinedTestDispatcher()) {
        val client = PlanClient(plan)
        val editor = editor(client)
        editor.setGoalTitle("Mine")
        editor.setOutcome("o1", "Build mine")
        editor.removeOutcome("o3")
        client.plan = plan.copy(
            goal = BoardGoal("Theirs", "All of it is live"), revision = 7,
            outcomes = listOf(plan.outcomes[0], BoardOutcome("o2", "Test theirs"), plan.outcomes[2], BoardOutcome("o4", "Added there")),
        )
        client.readable = false
        editor.save { error("not saved") }
        assertTrue("the new plan could not be read", editor.state.value.needsReload)
        assertFalse(editor.state.value.canSave)
        client.readable = true
        editor.reviewLatest()
        val merged = editor.state.value
        assertEquals("Mine" to "All of it is live", merged.goalTitle to merged.goalLine)
        assertEquals(listOf("Build mine", "Test theirs", "Added there"), merged.outcomes.map { it.text })
        assertEquals("only the field both changed is marked", setOf(BOARD_PLAN_GOAL_TITLE), merged.changedElsewhere.keys)
        assertEquals("nothing was sent again by itself", 1, client.sent.size)
        editor.save {}
        assertEquals(7L, client.sent.last().expectedRevision)
        assertEquals("Mine", client.plan.goal?.title)
    }

    @Test
    fun addingAnOutcomeToAPlanThatMovedAddsItToTheNewPlan() = runTest(UnconfinedTestDispatcher()) {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val client = PlanClient(plan.copy(revision = 8, outcomes = plan.outcomes + BoardOutcome("o4", "Added there")))
        val board = ThreadBoardViewModel(client, "brd", newRequestId = { "new-1" })
        board.applySnapshot(emptyList(), emptyMap(), emptyList(), 0, plan = plan)
        board.updateOutcomeDraft("Mine")
        board.addOutcome()
        assertEquals(listOf("Build", "Test", "Tell", "Added there", "Mine"), client.plan.outcomes.map { it.text })
        assertFalse(board.uiState.value.planConflict)
        board.applySnapshot(emptyList(), emptyMap(), emptyList(), 0, plan = plan.copy(readOnly = true))
        board.openPlanEditor()
        assertNull("a read-only board has no editor", board.planEditor.value)
    }

    @Test
    fun thePlanEditorReadsThePlanFromTheBoardsMachineAndSavesFromItsForm() {
        val client = HostClient { method, params ->
            val action = params.getJSONObject("action")
            val input = action.getJSONObject("input")
            check(method == "board_action" && input.getString("boardId") == "brd")
            val shown = JSONObject().put("revision", 4).put("goal", JSONObject().put("title", "Ship").put("line", "Live"))
                .put("outcomes", JSONArray().put(JSONObject().put("id", "o1").put("text", "Build")))
            JSONObject().put("plan", shown).toString()
        }
        val board = RustProjectedThreadBoardBinding("brd", client, Wave11FRemoteTarget("mac", "t1", null, null, null)).client
        var closed = false
        show {
            val scope = androidx.compose.runtime.rememberCoroutineScope()
            val editor = androidx.compose.runtime.remember { ThreadBoardPlanEditor("brd", board, scope) { "new-1" }.also { it.load() } }
            ThreadBoardPlanEditorBody(editor, onClose = { closed = true })
        }
        waitFor("the plan") { find("Goal title")?.config?.getOrNull(SemanticsProperties.EditableText)?.text == "Ship" }
        find("Goal title")!!.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Ship now"))
        idle()
        click("Cancel")
        assertTrue("edits are not dropped without a question: ${texts()}", "Discard your changes?" in texts())
        click("Keep editing")
        click("Remove outcome Build")
        click("Save")
        waitFor("the save") { closed }
        val update = client.calls.map { it.second.getJSONObject("action") }.last { it.getString("action") == "plan_update" }.getJSONObject("input")
        assertEquals(4, update.getInt("expectedRevision"))
        assertEquals("Ship now", update.getJSONObject("goal").getString("title"))
        assertEquals(0, update.getJSONArray("outcomes").length())
    }

    // ---- Diffs ----

    private val oldLines = (1..900).map { "line $it" }
    private val newLines = oldLines.toMutableList().apply { set(99, "changed 100"); set(499, "changed 500") }

    private fun contents() = JSONObject().put(
        "contents", JSONObject().put("oldContents", oldLines.joinToString("\n", postfix = "\n")).put("newContents", newLines.joinToString("\n", postfix = "\n")),
    ).toString()

    @Test
    fun aSmallChangeInALongFileIsASmallHunkWithItsSurroundingsBehindATap() {
        val detail = LiveGoatCoreClientDevParsers.parseDiffFileDetail(contents(), "a.txt")
        assertEquals(2 to 2, detail.summary.additions to detail.summary.deletions)
        val file = DiffFileLines.parse(contents())
        val gaps = diffContextGaps(detail.hunks, file)
        assertEquals(listOf(96, 393, 397), gaps.map { it.hiddenCount })

        val shown = diffContextGaps(detail.hunks, file, mapOf(1 to DiffContextReveal(afterPrevious = 20, beforeNext = 5)))
        assertEquals("line 104" to "line 496", shown[1].linesAfterPrevious.first().content to shown[1].linesBeforeNext.last().content)
        val items = buildDiffVirtualItems(detail, emptySet(), wordWrap = false, gaps = shown) { emptyList() }
        val revealed = items.filterIsInstance<DiffVirtualItem.CodeLine>().filter { it.isRevealedContext }
        assertEquals(25, revealed.size)
        assertTrue(revealed.all { it.line.kind == DiffLineKind.CONTEXT && it.line.oldLine == it.line.newLine })
        assertEquals("keys stay unique", items.size, items.map { it.stableKey }.toSet().size)
        assertEquals(368, items.filterIsInstance<DiffVirtualItem.ContextGap>()[1].gap.hiddenCount)
        assertTrue("sides that differ outside the hunks offer nothing", diffContextGaps(detail.hunks, DiffFileLines(oldLines.drop(1), newLines)).isEmpty())
    }

    private fun diffClient() = HostClient { method, _ ->
        when (method) {
            "vcs_diff" -> JSONObject().put(
                "diff",
                JSONObject().put("from", "a".repeat(40)).put("to", "b".repeat(40)).put("runId", "run-7")
                    .put("files", JSONArray().put(JSONObject().put("path", "a.txt").put("additions", 2).put("deletions", 2).put("changeType", "change"))),
            ).toString()
            "vcs_diff_file_contents" -> contents()
            else -> "{}"
        }
    }

    @Test
    fun aLinkToATurnOpensThatTurn() {
        val client = diffClient()
        show { DiffViewerScreen("t1", client, onNavigateBack = {}, environmentId = "mac", turnRunId = "run-7") }
        waitFor("the turn's diff") { client.calls.any { it.first == "vcs_diff" } }
        val asked = client.calls.first { it.first == "vcs_diff" }.second
        assertEquals("turn" to "run-7", asked.getString("scope") to asked.getString("runId"))
    }

    @Test
    fun revealedLinesTakeNoCommentAndACommentStaysInTheDraft() = runTest(UnconfinedTestDispatcher()) {
        val client = diffClient()
        val drafts = ThreadDraftStore(persistence = null)
        val viewModel = DiffViewerViewModel("mac::t1", DiffScope.WORKING_TREE, null, client, this, "mac", draftStore = drafts)
        viewModel.load()
        advanceUntilIdle()
        val state = viewModel.uiState.value
        val before = state.commentLines
        val hunk = checkNotNull(state.selectedFileDetail).hunks.first()
        viewModel.revealContext(1, after = 20, before = 0)
        val gap = diffContextGaps(state.selectedFileDetail!!.hunks, state.fileLines, viewModel.uiState.value.revealedContext)[1]
        assertEquals(before, viewModel.uiState.value.commentLines)
        assertNull("a revealed line is not part of the diff", viewModel.tapCommentLine(hunk.id, gap.linesAfterPrevious.first()))

        val asked = client.calls.size
        val target = viewModel.tapCommentLine(hunk.id, hunk.lines.first { it.kind == DiffLineKind.ADDITION })
        assertTrue(viewModel.addReviewCommentToDraft(target, "Why?"))
        advanceUntilIdle()
        assertEquals("a comment sends nothing", asked, client.calls.size)
        assertTrue(drafts.get(client.threadKey("mac", "t1")).draftText.contains("Why?"))
    }

    @Test
    fun oldReviewImagesGoOnceNoMessageCarriesThem() {
        val folder = File(context.cacheDir, ReviewPastedImageCache.FOLDER).apply { mkdirs() }
        val now = System.currentTimeMillis()
        fun image(name: String, ageHours: Long) = File(folder, name).apply {
            writeBytes(ByteArray(3))
            setLastModified(now - ageHours * 60 * 60 * 1000)
        }
        val orphan = image("1-orphan.png", 25)
        val kept = listOf(image("2-new.png", 23), image("3-draft.png", 48), image("4-queued.png", 48), image("5-writing.png", 48), image("6-taken-back.png", 48))
        fun file(image: File) = ReviewCommentImageAttachment(filename = image.name, mimeType = "image/png", bytes = ByteArray(3), uriString = Uri.fromFile(image).toString())
        val client = HostClient()
        val drafts = ThreadDraftStore()
        DiffReviewCommentDispatcher.appendToDraft(drafts, "mac::gone-from-the-list", "Look", listOf(file(kept[1])))
        drafts.put(client.workspace.value.threads.first().id, ThreadDraftEntry(attachments = listOf(attachment("a", "taken-back.png", "image/png", kept[4]))))
        val writing = listOf(attachment("w", "writing.png", "image/png", kept[3]))
        ReviewPastedImageCache.prune(context, client, drafts, writing) { null }
        assertTrue("an unknown queue keeps everything", orphan.exists())
        ReviewPastedImageCache.prune(context, client, drafts, writing) { listOf(JSONObject().put("uriString", Uri.fromFile(kept[2]).toString()).toString()) }
        assertFalse(orphan.exists())
        assertTrue(kept.all { it.exists() })

        kept[1].setLastModified(now - 48 * 60 * 60 * 1000)
        drafts.put("mac::gone-from-the-list", ThreadDraftEntry())
        ReviewPastedImageCache.prune(context, client, drafts, emptyList())
        assertFalse("sent or removed, so no longer needed", kept[1].exists())
        folder.deleteRecursively()
    }

    // ---- Files ----

    private fun listing(vararg paths: String) = JSONObject().put(
        "workspaceListing",
        JSONObject().put("entries", JSONArray(paths.map { JSONObject().put("path", it).put("name", it.substringAfterLast('/')).put("kind", if ('.' in it) "file" else "directory") })),
    ).toString()

    @Test
    fun theOpenFoldersFollowChangesOnDisk() = runTest(UnconfinedTestDispatcher()) {
        var root = arrayOf("src", "a.txt")
        val client = HostClient { _, params -> if (params.optString("directoryPath") == "src") listing("src/App.kt") else listing(*root) }
        val viewModel = FilesBrowserViewModel(coreClient = client, scope = backgroundScope, environmentId = "mac", explicitCwd = "/work/goat")
        val frames = MutableSharedFlow<WorkspaceFrame>(extraBufferCapacity = 8)
        val forgotten = mutableListOf<String>()
        val watch = FilesWorkspaceWatch(client, currentSubId = { _, _ -> null }, forget = { _, scopeId -> forgotten += scopeId })
        client.reachable = false
        val running = backgroundScope.launch { runFilesWorkspaceWatch(viewModel, watch, frames) }
        viewModel.load()
        advanceTimeBy(5_000)
        assertTrue("the machine is not back yet", client.watched.isEmpty())
        assertEquals("no watch that was not sent is replayed later", client.refused, forgotten)
        assertEquals("ids of other streams are left alone", emptyList<String>(), client.ended)
        client.reachable = true
        advanceTimeBy(2_500)
        assertEquals(listOf(""), client.watched.values.single())
        viewModel.toggleDirectory(viewModel.uiState.value.snapshot!!.visibleEntries.first { it.path == "src" })
        runCurrent()
        assertEquals("one watch, on both folders", listOf("", "src"), client.watched.values.single())
        val id = client.watched.keys.single()
        root += "early.txt"
        frames.tryEmit(WorkspaceWatchingEvent(id, listOf("", "src"), emptyList()))
        advanceTimeBy(200)
        assertTrue("a change before the new watch began is found", viewModel.uiState.value.snapshot!!.visibleEntries.any { it.path == "early.txt" })

        fun names() = viewModel.uiState.value.snapshot!!.visibleEntries.map { it.path }
        for (added in listOf("b.txt", "c.txt")) {
            root += added
            frames.tryEmit(WorkspaceChangedEvent(id, listOf(""), overflow = false))
            advanceTimeBy(200)
            assertTrue("${names()}", added in names() && "src/App.kt" in names())
        }
        val asked = client.calls.size
        frames.tryEmit(WorkspaceChangedEvent("another", listOf(""), overflow = true))
        advanceTimeBy(200)
        assertEquals("another screen's watch changes nothing here", asked, client.calls.size)
        running.cancel()
        watch.stop()
        assertTrue(client.watched.isEmpty())
    }

    @Test
    fun aLongDocumentIsRenderedWholeAndCanBeCopied() = runTest(UnconfinedTestDispatcher()) {
        val text = (1..600).joinToString("\n") { "Paragraph $it" }
        val client = HostClient { method, _ ->
            if (method == "workspace_read_file") JSONObject().put("workspaceFile", JSONObject().put("relativePath", "README.md").put("contents", text)).toString()
            else listing("README.md")
        }
        val viewModel = FilesBrowserViewModel(coreClient = client, scope = backgroundScope, environmentId = "mac", explicitCwd = "/work/goat")
        viewModel.load()
        viewModel.openFilePreview("README.md")
        runCurrent()
        val state = viewModel.uiState.value
        assertEquals(WorkspaceFileText(text, truncated = false), state.fileText)
        assertEquals("no second download, so Source stays available", WorkspaceRichMediaState.Idle, state.richMediaState)
        assertTrue(client.calls.none { it.first == "workspace_asset_url" })
        val preview = (state.previewState as si.goat.mobile.features.devtools.files.FilePreviewLoadState.Loaded).result
        assertEquals(200, preview.slice?.lines?.size)
        assertEquals(text, copyableText(preview, state.fileText))
        assertNull("one page is not the contents", copyableText(preview, null))
        assertNull(copyableText(preview, WorkspaceFileText("x".repeat(MAX_CLIPBOARD_CHARS + 1), false)))
        assertEquals(WorkspaceFileText("ab\ncd", truncated = true), renderedPart(WorkspaceFileText("ab\ncd\nefgh", false), maxChars = 7))
    }

    @Test
    fun aWebPageShowsItsOwnFolderAndNothingElse() = runBlocking {
        val files = mapOf("site/css/a.css" to "body{background:url(../img/b.png)}</style>", "site/img/b.png" to "PNG")
        val asked = mutableListOf<String>()
        val html = """<link rel="stylesheet" href="css/a.css"><img alt=x src='img/b.png'><img src="https://x.test/c.png"><img src="../../etc/d.png"><script src="e.js"></script>"""
        val page = WorkspaceHtmlAssets.inline(html, "site/index.html") { path ->
            asked += path
            files[path]?.let { CoreValueResult.Success(HostMediaPayload(path, if (path.endsWith("css")) "text/css" else "image/png", it.toByteArray())) }
                ?: CoreValueResult.Failure("missing")
        }
        assertEquals(listOf("site/css/a.css", "site/img/b.png"), asked)
        assertTrue(page, page.startsWith("""<style>body{background:url(data:image/png;base64,UE5H)}<\/style></style><img alt=x src="data:image/png;base64,UE5H">"""))
        assertTrue("other addresses stay as written", page.endsWith("""<img src="https://x.test/c.png"><img src="../../etc/d.png"><script src="e.js"></script>"""))
    }

    @Test
    fun aWebPagesOwnStylesFindTheirFilesToo() = runBlocking {
        val files = mapOf("a/main.css" to "@import 'deep/more.css' print;p{color:red}", "a/deep/more.css" to "b{background:url(x.png)}", "a/deep/x.png" to "X", "a/i.png" to "I")
        val html = """<style>@import url("main.css");i{background:url('i.png')}</style><p style="background:url(i.png)">url(i.png)</p><img srcset="big.png 2x" src="i.png">"""
        val page = WorkspaceHtmlAssets.inline(html, "a/index.html") { path ->
            files[path]?.let { CoreValueResult.Success(HostMediaPayload(path, "image/png", it.toByteArray())) } ?: CoreValueResult.Failure("missing")
        }
        val picture = "data:image/png;base64,SQ=="
        assertEquals(
            """<style>@media print{b{background:url(data:image/png;base64,WA==)}}p{color:red}i{background:url(${picture})}</style>""" +
                """<p style="background:url(${picture})">url(i.png)</p><img src="${picture}">""",
            page,
        )
    }

    private fun inlined(html: String, files: Map<String, String>) = runBlocking {
        WorkspaceHtmlAssets.inline(html, "index.html") { path ->
            files[path]?.let { CoreValueResult.Success(HostMediaPayload(path, "image/png", it.toByteArray())) } ?: CoreValueResult.Failure("missing")
        }
    }

    @Test
    fun aWebPageThatRepeatsItsFilesStaysSmall() {
        val again = "@import 'a.css';".repeat(100) + "p{color:red}"
        val page = inlined("<style>@import 'a.css';</style>", mapOf("a.css" to again))
        assertEquals("a stylesheet that imports itself is put in once", "<style>$again</style>", page)

        val sprites = inlined("<style>" + "i{background:url(s.png)}".repeat(200) + "</style>", mapOf("s.png" to "x".repeat(200_000)))
        assertTrue("${sprites.length}", sprites.length < WorkspaceHtmlAssets.MAX_ADDED_CHARS + 20_000)
        assertTrue("the rest stays as written", "url(data:" in sprites && sprites.endsWith("url(s.png)}</style>"))
    }

    @Test
    fun aWebPageKeepsImportConditionsAndPicturesThatOnlyHaveASrcset() {
        val files = mapOf("x.css" to "p{}", "a.png" to "I")
        fun imported(conditions: String) = inlined("<style>@import url(x.css) $conditions;</style>", files).removeSurrounding("<style>", "</style>")
        assertEquals("@layer base{p{}}", imported("layer(base)"))
        assertEquals("@media print{@supports (not (gap:1px)){@layer {p{}}}}", imported("layer supports(not (gap:1px)) print"))
        val picture = "data:image/png;base64,SQ=="
        assertEquals("""<picture><source srcset="$picture 2x"><img srcset="$picture"></picture>""", inlined("""<picture><source srcset="a.png 2x, b.png 3x"><img srcset='a.png, b.png 2x'></picture>""", files))
    }

    // ---- Worktrees and git ----

    @Test
    fun aRelayedThreadsWorktreeIsRemovedByItsThreadAndMachine() = runTest(UnconfinedTestDispatcher()) {
        val client = HostClient { method, params ->
            when {
                method == "get_thread_workspace_status" -> JSONObject().put("threadWorkspaceStatus", JSONObject().put("state", "present").put("worktreePath", "/wt/a").put("branch", "feat")).toString()
                params.optBoolean("force") -> JSONObject().put("worktreeRemoval", JSONObject().put("removed", true)).toString()
                else -> throw Refusal("failed_precondition", "The worktree has unsaved changes. Pass force to remove it anyway")
            }
        }
        val peer = JSONObject().put("nodeId", "box").put("name", "Box")
        val viewModel = WorktreeInventoryViewModel(
            LiveWorktreeInventoryCalls(client) { "hub" to peer }, "box", scope = this, thread = WorktreeThreadScope("box", "t1", relayed = true),
        )
        viewModel.load()
        assertTrue("a peer does not list its worktrees to this phone", client.calls.none { it.first == "list_worktrees" })
        viewModel.requestOwnRemoval()
        viewModel.confirmRemoval()
        assertTrue("unsaved work asks again", viewModel.uiState.value.removalPrompt!!.force)
        viewModel.confirmRemoval()
        val sent = client.calls.filter { it.first == "remove_worktree" }.map { it.second }
        assertEquals(listOf(false, true), sent.map { it.optBoolean("force") })
        assertTrue(sent.all { it.getString("threadId") == "t1" && it.getJSONObject("machine").getString("nodeId") == "box" && !it.has("path") })
    }

    @Test
    fun worktreesAreFoundByPathAndBranchAndSayWhoMadeThem() {
        val row = WorktreeInventoryRow("/wt/Alpha", "/work", branch = "feat/login", threads = listOf(WorktreeInventoryThread("t", "T", "running", busy = true)))
        assertTrue(row.matches("alpha") && row.matches(" LOGIN ") && row.matches("") && !row.matches("beta"))
        assertTrue(row.manual && row.busy && !row.removable)
        assertFalse(row.copy(managed = true).manual || row.copy(main = true).manual)
    }

    @Test
    fun aRunningGitActionShowsItsPhaseAndWhatItsHookWrites() = runTest(UnconfinedTestDispatcher()) {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        val ref = GoatThreadRef("mac", "t1")
        val answer = CompletableDeferred<CoreValueResult<GitStackedActionOutcome>>()
        val calls = object : GitHostCalls by HostClient() {
            override suspend fun runGitStackedAction(environmentId: String, threadId: String, request: GitStackedActionRequest) = answer.await()
        }
        GitActionStateStore.noteFolder(ref, "/work/goat")
        val running = async { GitActionStateStore.runnerFor(ref).runStackedAction(calls, GitStackedActionRequest(GitStackedAction.COMMIT_PUSH)).await() }
        fun event(cwd: String, vararg fields: Pair<String, Any>) = GitLiveSubscriptionStore.acceptFrame(
            JSONObject().put("type", "git_action_progress").put("reqId", "r").put("cwd", cwd).put("action", "commit_push").put("event", JSONObject(fields.toMap())), "mac",
        )
        fun shown() = gitActionProgressFor(GitActionStateStore.state.value, ref, 0L).let { it.label?.resolve(context.resources) to it.detail?.resolve(context.resources) }
        event("/work/goat", "kind" to "phase_started", "phase" to "commit", "label" to "Committing...")
        event("/work/goat", "kind" to "hook_started", "hookName" to "pre-commit")
        assertEquals("Committing" to "Running pre-commit", shown())
        event("/work/goat", "kind" to "hook_output", "hookName" to "pre-commit", "stream" to "stderr", "text" to "\u001B[32mlint ok\u001B[0m\n\n")
        event("/work/other", "kind" to "phase_started", "phase" to "push", "label" to "Pushing...")
        assertEquals("another folder's action is not this thread's", "Committing" to "lint ok", shown())
        event("/work/goat", "kind" to "hook_finished", "hookName" to "pre-commit", "exitCode" to 1)
        assertEquals("Committing" to "pre-commit failed with code 1", shown())
        event("/work/goat", "kind" to "phase_started", "phase" to "push", "label" to "Pushing...")
        assertEquals("Pushing" to null, shown())
        answer.complete(CoreValueResult.Failure("rejected"))
        running.await()
        assertTrue(GitActionStateStore.state.value.operationProgress.isEmpty())
        assertEquals(GitText.Raw("rejected"), GitActionStateStore.notificationFor(ref)?.description)
    }

    // ---- Browser ----

    @Test
    fun theBrowserSendsNoFramesToTheBackground() {
        var open = 0
        var connects = 0
        val unused = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RemoteBrowserClient::class.java)) { _, _, _ -> Unit } as RemoteBrowserClient
        val source = object : RemoteBrowserSource {
            override val client = unused
            override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
                open++
                connects++
                return AutoCloseable { open-- }
            }
        }
        val activity = show { RemoteBrowserDestination("t1", source, onBack = {}) }
        assertEquals(1, open)
        activity.pause().stop()
        idle()
        assertEquals("the feed ends with the app off screen", 0, open)
        activity.start().resume()
        idle()
        assertEquals(1 to 2, open to connects)
    }

    // ---- Helpers ----

    private class Refusal(val code: String, message: String) : Exception(message)

    private class HostClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        private val answer: (String, JSONObject) -> String = { _, _ -> "{}" },
    ) : GoatCoreClient by base, LiveViewHostRpc {
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val watched = LinkedHashMap<String, List<String>>()
        var maxUploadBytes = 1_000L
        var takesFiles = true
        val refused = mutableListOf<String>()
        val ended = mutableListOf<String>()
        var reachable = true
        private var nextId = 1
        override val newTaskCatalog = MutableStateFlow(
            NewTaskCatalog(
                attached = true, hasConnections = true, hasLoadedProjects = true,
                environments = listOf(NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)),
                projects = listOf(NewTaskProject("mac", "p1", "goat", "/work/goat")),
            ),
        )
        override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = CoreValueResult.Success(NewTaskModelCatalog(emptyList(), null))
        override suspend fun getComposerFileAttachmentCapability(environmentId: String) =
            CoreValueResult.Success(ComposerFileAttachmentCapability(supported = takesFiles, maxUploadBytes = maxUploadBytes))

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            calls += method to JSONObject(params.toString())
            return try {
                CoreValueResult.Success(answer(method, params))
            } catch (refusal: Refusal) {
                CoreValueResult.Failure(refusal.message.orEmpty(), errorCode = refusal.code)
            }
        }

        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? {
            if (!reachable) return null.also { refused += scopeId }
            val id = "sub-${nextId++}"
            if (topic == "subscribe_workspace") watched[id] = params!!.getJSONArray("directories").let { list -> List(list.length(), list::getString) }
            return id
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
            ended += subId
            watched -= subId
        }
    }

    private fun localFile(name: String, bytes: ByteArray) = File(context.cacheDir, name).apply { writeBytes(bytes) }

    private fun attachment(id: String, name: String, mimeType: String, file: File) =
        ComposerAttachment(id, name, AttachmentKind.FILE, "1 KB", Uri.fromFile(file).toString(), mimeType, file.length())

    private fun show(prepare: (ComponentActivity) -> Unit = {}, content: @Composable () -> Unit): ActivityController<ComponentActivity> {
        val shown = McpAppTestComposeHost().also { host = it }
        prepare(shown.activity)
        shown.setContent { GoatNativeTheme { content() } }
        idle()
        return shown.controller
    }

    /** Runs what is due. The host draws frames only here, so a spinner cannot keep this from ending. */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun idle() = repeat(3) {
        host?.pumpFrames(12)
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(120))
        // Menus and dialogs have windows of their own, and lists compose their rows only when they are laid out.
        roots().forEach { (it as? ViewRootForTest)?.measureAndLayoutForTest() }
    }

    private fun waitFor(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + Duration.ofSeconds(10).toNanos()
        while (!ready()) {
            assertTrue("$what never appeared: ${texts()}", System.nanoTime() < deadline)
            Thread.sleep(10) // discipline-allow: test-fixed-sleep polls a condition with a deadline
            idle()
        }
    }

    /** The Compose roots of every window, dialogs and menus first. */
    private fun roots(): List<RootForTest> {
        fun within(view: View): List<RootForTest> = when (view) {
            is RootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { within(view.getChildAt(it)) }
            else -> emptyList()
        }
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val windows = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return windows.toList().asReversed().flatMap(::within)
    }

    private fun nodes(): List<SemanticsNode> {
        fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)
        return roots().flatMap { all(it.semanticsOwner.unmergedRootSemanticsNode) }
    }

    private fun SemanticsNode.texts() = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
    private fun texts() = nodes().flatMap { it.texts() }.distinct()
    private fun find(label: String) = nodes().firstOrNull { label in it.texts() || label in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    private fun click(label: String) {
        val node = generateSequence(find(label)) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
        checkNotNull(node) { "nothing to click for '$label': ${texts()}" }.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }
}

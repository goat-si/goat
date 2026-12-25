package si.goat.mobile

import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.activity.ComponentActivity
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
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
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.MediaGenCardStatus
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.media.studio.MediaStudioDraftRegistry
import si.goat.mobile.core.media.MediaStudioMode
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.LIVE_COMMAND_OUTPUT_MAX_CHARS
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadMessageActionTarget
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.features.threads.detail.collectChildThreadRequests
import si.goat.mobile.features.threads.detail.filterVisibleFeedRows
import si.goat.mobile.features.threads.detail.isMediaGenRow
import si.goat.mobile.features.threads.detail.mediaGenChips
import si.goat.mobile.features.threads.detail.prepareMediaGenDraft
import si.goat.mobile.features.threads.detail.withLiveCommandOutput
import si.goat.mobile.features.threads.detail.withMediaGenRows
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .21 lane A6: reply fork, subagent approvals, media cards, silent replies and live command output. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21FeedForkApprovalsMediaGenTest {
    private val env = "env-a6"

    @Before
    fun setUp() = reset()

    @After
    fun tearDown() = reset()

    private fun reset() {
        TurnItemRichMetadataStore.clearForTests()
        Beta18NoReplySuppression.rustFilterForTests = null
        MediaStudioDraftRegistry.updateDraft(env) { si.goat.mobile.features.media.studio.EMPTY_MEDIA_STUDIO_DRAFT }
    }

    // ---- P1-56: Fork sends the reply's run id ----

    @Test
    fun forkButtonSendsTheRunIdOfTheReply() {
        val forked = mutableListOf<String>()
        withScreen({ Feed(rowsOf(assistant("item-9", runId = "run-7")), actions(onFork = { forked += it })) }) { screen ->
            screen.click("Fork")
            assertEquals(listOf("run-7"), forked)
        }
    }

    @Test
    fun replyWithoutARunHasNoForkButton() {
        withScreen({ Feed(rowsOf(assistant("item-9", runId = null)), actions(onFork = {})) }) { screen ->
            assertTrue(screen.has("Copy response"))
            assertFalse(screen.has("Fork"))
        }
    }

    @Test
    fun actionSheetForkSendsTheRunIdOfTheReply() {
        val forked = mutableListOf<String>()
        val item = assistant("item-9", runId = null)
        val target = ThreadMessageActionTarget(key = "k", item = item, isUser = false, rawMarkdown = item.body, runId = "run-7")
        withScreen({ MessageMenuOf(target, actions(onFork = { forked += it }), { _, _ -> }) }) { screen ->
            screen.click("Fork from here")
            assertEquals(listOf("run-7"), forked)
        }
    }

    @Test
    fun actionSheetHidesForkForAReplyWithoutARun() {
        val item = assistant("item-9", runId = null)
        val target = ThreadMessageActionTarget(key = "k", item = item, isUser = false, rawMarkdown = item.body, runId = null)
        withScreen({ MessageMenuOf(target, actions(onFork = {}), { _, _ -> }) }) { screen ->
            assertTrue(screen.has("Copy Markdown") || screen.has("Copy"))
            assertFalse(screen.has("Fork from here"))
        }
    }

    // ---- P1-02: subagent approvals in the parent thread ----

    @Test
    fun requestsComeFromSubagentsAtAnyDepthOnly() {
        val threads = listOf(
            thread("parent"), thread("child", "parent", "Builder"), thread("grandchild", "child", "Tester"),
            thread("launched", "parent", "Launched"), thread("other", null, "Other"),
        )
        val meta = mapOf(
            meta("child", subagent = true), meta("grandchild", subagent = true), meta("launched", subagent = false),
        )
        val queue = listOf(
            approval("child", "r1"), approval("grandchild", "r2"), approval("launched", "r3"), approval("other", "r4"),
            approval("parent", "r5"), question("child", "q1", routedToAgent = true), question("grandchild", "q2", routedToAgent = false),
        )
        val found = collectChildThreadRequests("$env::parent", queue, threads, meta)
        assertEquals(listOf("r1", "r2", "q2"), found.map { it.ref.requestId })
        assertEquals(listOf("Builder", "Tester", "Tester"), found.map { it.workerTitle })
        assertEquals("$env::grandchild", found[1].threadKey)
        assertNull("A question is answered in the worker", found[2].approval)
    }

    @Test
    fun aParentCycleEndsAndBiometricRequestsAreNotAnsweredHere() {
        val threads = listOf(thread("parent", "child"), thread("child", "parent", "Builder"))
        val found = collectChildThreadRequests(
            "$env::parent", listOf(approval("child", "r1").copy(requiresBiometricApproval = true)), threads, emptyMap(),
        )
        assertEquals(listOf("r1"), found.map { it.ref.requestId })
        assertNull(found.single().approval)
    }

    @Test
    fun childCardAnswersTheWorkersRequestAndOpensTheWorker() = runTest(UnconfinedTestDispatcher()) {
        val client = ChildClient()
        val controller = ThreadFeedController("$env::parent", client, backgroundScope)
        val navigator = navigator(GoatRouteName.Thread)
        withScreen({ Slot(controller, client) }, navigator) { screen ->
            assertTrue(screen.has("Approval from Builder"))
            assertEquals("The prompt is shown once", 1, screen.count("rm -rf build"))
            assertTrue(screen.has("Allow once"))
            assertFalse("The engine may have withheld it", screen.has("Allow session"))
            screen.click("Open worker")
            val route = navigator.topRoute as GoatRoute.Thread
            assertEquals(GoatThreadTarget.Existing(GoatThreadRef(env, "child")), route.target)
            screen.click("Decline")
            assertEquals(listOf("child" to "decline"), client.answers)
            screen.click("Decline")
            assertEquals("A second tap must not answer twice", 1, client.answers.size)
            client.queue.value = InboxQueueSnapshot()
            screen.settle()
            assertFalse(screen.has("Approval from Builder"))
        }
        assertEquals("Reading the queue must not open the worker thread", setOf("$env::parent"), client.observed)
    }

    @Test
    fun aRequestAnsweredElsewhereClosesAndAFailureCanBeRetried() = runTest(UnconfinedTestDispatcher()) {
        val client = ChildClient()
        val approvals = ThreadFeedController("$env::parent", client, backgroundScope).childApprovals
        val ref = approvals.requests.value.single().ref
        client.result = CoreActionResult.Unavailable("Offline")
        approvals.respond(ref, ProviderApprovalDecision.ACCEPT)
        assertEquals("Offline", approvals.requests.value.single().error)
        client.result = CoreActionResult.Rejected("gone", "request_not_found")
        approvals.respond(ref, ProviderApprovalDecision.ACCEPT)
        assertTrue(approvals.requests.value.single().closed)
        assertNull(approvals.requests.value.single().error)
        approvals.respond(ref, ProviderApprovalDecision.ACCEPT)
        assertEquals(listOf("child" to "accept", "child" to "accept"), client.answers)
    }

    @Test
    fun offeredChoicesAreKeptAndAShortenedRequestIsAnsweredInTheWorker() {
        val threads = listOf(thread("parent"), thread("child", "parent", "Builder"))
        val offered = approval("child", "r1").copy(
            approvalOptions = listOf(InboxApprovalOption("acceptForSession", "Allow session", "Allows every command"), InboxApprovalOption("decline", "Decline")),
        )
        val shortened = approval("child", "r2").copy(responseCapability = InboxResponseCapability.OTHER)
        val found = collectChildThreadRequests("$env::parent", listOf(offered, shortened), threads, emptyMap())
        assertEquals(listOf("Allow session", "Decline"), found[0].approval!!.options!!.map { it.label })
        assertEquals("Allows every command", found[0].approval!!.options!!.first().warning)
        assertNull(found[1].approval)
    }

    @Test
    fun aHeldPressNeverAnswersTheRequestThatTookItsPlace() = runTest(UnconfinedTestDispatcher()) {
        val client = ChildClient()
        val controller = ThreadFeedController("$env::parent", client, backgroundScope)
        withScreen({ Slot(controller, client) }) { screen ->
            screen.pressWhile("Allow once") {
                client.queue.value = InboxQueueSnapshot(listOf(approval("child", "r-newer"), approval("child", "r1")))
            }
            assertEquals(2, screen.count("Allow once"))
        }
        assertFalse("The newer request was never read", "r-newer" in client.answeredRequests)
    }

    @Test
    fun anAnswerQueuedOfflineIsNotAnsweredAgain() = runTest(UnconfinedTestDispatcher()) {
        val client = ChildClient()
        val approvals = ThreadFeedController("$env::parent", client, backgroundScope).childApprovals
        val ref = approvals.requests.value.single().ref
        client.result = CoreActionResult.QueuedOffline("o1", "Queued")
        approvals.respond(ref, ProviderApprovalDecision.ACCEPT)
        approvals.respond(ref, ProviderApprovalDecision.DECLINE)
        assertEquals(listOf("child" to "accept"), client.answers)
        assertEquals("Queued", approvals.requests.value.single().error)
    }

    // ---- P1-07: generated media ----

    @Test
    fun outputMetaBecomesACardThatStaysVisibleWhenTheTurnIsFolded() {
        val tool = parseTool(mediaItem())
        val data = TurnItemRichMetadataStore.mediaGenForItem("media-1")!!
        assertEquals(MediaKind.IMAGE, data.kind)
        assertEquals(MediaOperation.EDIT_IMAGE, data.operation)
        assertEquals(MediaGenCardStatus.COMPLETED, data.status)
        assertEquals("media-abc", data.attachmentId)
        assertEquals(listOf("1024×768", "4:3", "2 refs"), mediaGenChips(data))

        val items = listOf(assistant("answer", "run-1", at = 3_000), tool, user("prompt", "run-1"))
        val source = ThreadFeedSourceResolver.resolve(null, items, false, listOf(ThreadRunBoundary("run-1", 1_000, 3_000)))
        val folded = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        assertTrue(folded.any { it is ThreadFeedRow.RunFold })
        assertFalse("The work row is folded", folded.any { it is ThreadFeedRow.WorkRow })
        val rows = withMediaGenRows(folded, source)
        val card = rows.indexOfFirst { it is ThreadFeedRow.WorkRow && isMediaGenRow(it) }
        val answer = rows.indexOfFirst { it is ThreadFeedRow.Message && it.message.item.id == "answer" }
        assertEquals("The card sits right above the answer", answer - 1, card)
        assertEquals(folded.size + 1, rows.size)
    }

    @Test
    fun mediaToolsWithoutMetaAreReadFromTheirInputAndOutput() {
        parseTool(
            JSONObject().put("id", "video-1").put("type", "dynamic_tool").put("toolName", "mcp__goat__media_generate_video")
                .put("status", "running")
                .put("input", JSONObject().put("prompt", "Waves").put("duration", 8).put("audio", true).put("keyframes", JSONArray().put("a"))),
        )
        val running = TurnItemRichMetadataStore.mediaGenForItem("video-1")!!
        assertEquals(MediaKind.VIDEO, running.kind)
        assertEquals(MediaGenCardStatus.RUNNING, running.status)
        assertEquals(listOf("8s", "1 keyframe", "Audio"), mediaGenChips(running))

        parseTool(
            JSONObject().put("id", "image-1").put("type", "dynamic_tool").put("toolName", "generate_image")
                .put("status", "failed").put("output", JSONObject().put("error", "Quota reached")),
        )
        assertEquals("Quota reached", TurnItemRichMetadataStore.mediaGenForItem("image-1")!!.errorMessage)

        parseTool(JSONObject().put("id", "plain-1").put("type", "dynamic_tool").put("toolName", "read_file").put("status", "completed"))
        assertNull(TurnItemRichMetadataStore.mediaGenForItem("plain-1"))
    }

    @Test
    fun controllerFeedDrawsTheCardAndReuseOpensMediaStudio() = runTest(UnconfinedTestDispatcher()) {
        val items = listOf(assistant("answer", "run-1", at = 3_000), parseTool(mediaItem()), user("prompt", "run-1"))
        val base = PreviewGoatCoreClient()
        val snapshot = base.observeThread("thread-m3b").value!!.copy(
            items = items, feed = null, isStreaming = false, outbox = emptyList(),
            runBoundaries = listOf(ThreadRunBoundary("run-1", 1_000, 3_000)),
        )
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = MutableStateFlow(snapshot)
        }
        val controller = ThreadFeedController("$env::parent", client, backgroundScope)
        val navigator = navigator(GoatRouteName.MediaStudio)
        withScreen({ Feed(controller.uiState.value.rows, actions()) }, navigator) { screen ->
            assertTrue(screen.has("Edited image"))
            assertTrue(screen.has("2 refs"))
            assertTrue(screen.has("A red goat"))
            screen.click("Reuse")
            assertEquals(GoatRoute.MediaStudio(env), navigator.topRoute)
        }
        val draft = MediaStudioDraftRegistry.getDraft(env)
        assertEquals("A red goat", draft.prompt)
        assertEquals(MediaStudioMode.IMAGE, draft.mode)
        assertEquals("openai", draft.provider)
    }

    @Test
    fun editUsesTheLibraryItemOfThisMediaOrTheSavedFile() = runTest {
        parseTool(mediaItem())
        val data = TurnItemRichMetadataStore.mediaGenForItem("media-1")!!
        val library = object : MediaHostCalls {
            override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) = CoreValueResult.Success(
                MediaLibraryPage(listOf(libraryItem("ml_1", "/d/threads/t/attachments/media-other.png"), libraryItem("ml_2", "/d/threads/t/attachments/media-abc.png")), 2),
            )
        }
        prepareMediaGenDraft(env, data, edit = true, hostCalls = library)
        val fromLibrary = MediaStudioDraftRegistry.getDraft(env)
        assertEquals(MediaStudioMode.EDIT, fromLibrary.mode)
        assertEquals(listOf("ml_2"), fromLibrary.references.map { it.itemId })

        prepareMediaGenDraft(env, data.copy(savedPath = "/w/goat.png"), edit = true, hostCalls = null)
        assertEquals(listOf("/w/goat.png"), MediaStudioDraftRegistry.getDraft(env).references.map { it.path })

        prepareMediaGenDraft(env, data, edit = true, hostCalls = null)
        val promptOnly = MediaStudioDraftRegistry.getDraft(env)
        assertEquals(MediaStudioMode.IMAGE, promptOnly.mode)
        assertTrue(promptOnly.references.isEmpty())
    }

    // ---- P0-7: silent replies ----

    @Test
    fun rustDecidesSilentRepliesForEveryCaller() {
        val calls = mutableListOf<Pair<String, Boolean>>()
        Beta18NoReplySuppression.rustFilterForTests = { text, streaming -> calls += text to streaming; text == "rust says silent" }
        assertTrue(Beta18NoReplySuppression.isSuppressedSettledAssistant("rust says silent"))
        assertTrue(Beta18NoReplySuppression.isSuppressedStreamingAssistant("rust says silent"))
        assertFalse("Kotlin rules must not override Rust", Beta18NoReplySuppression.isSuppressedSettledAssistant("NO_REPLY"))
        assertFalse(Beta18NoReplySuppression.isSuppressedStreamingAssistant("NO_REP"))
        assertEquals(listOf("rust says silent" to false, "rust says silent" to true, "NO_REPLY" to false, "NO_REP" to true), calls)

        val rows = rowsOf(assistant("a", "run-1", body = "rust says silent"))
        fun List<ThreadFeedRow>.messageIds() = filterIsInstance<ThreadFeedRow.Message>().map { it.message.item.id }
        assertEquals(listOf("prompt", "a"), rows.messageIds())
        assertEquals(listOf("prompt"), filterVisibleFeedRows(rows).messageIds())
    }

    @Test
    fun withoutTheNativeLibraryThePlaceholderRulesStillApply() {
        assertTrue(Beta18NoReplySuppression.isSuppressedSettledAssistant("NO_REPLY"))
        assertTrue(Beta18NoReplySuppression.isSuppressedStreamingAssistant("NO_REP"))
        assertFalse(Beta18NoReplySuppression.isSuppressedSettledAssistant("Here is the answer."))
    }

    // ---- P2-12: live command output ----

    @Test
    fun commandOutputFramesReachTheRunningCommand() = runTest(UnconfinedTestDispatcher()) {
        val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val bridge = FakeNativeClientBridge()
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "Mac", 0, emptyList(), emptyList(), emptyList(), emptyList()),
            ),
            pairingFlow = MutableStateFlow(si.goat.mobile.core.auth.PairingState.Ready),
            threadFlows = flows,
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { null },
            allHostsProvider = { emptyList() },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 200_000L },
        )
        val frames = runtime.frames.threadFrames
        fun output() = frames.live.flush("$env::thr").let { flows["$env::thr"]!!.value!!.items.single { it.id == "cmd-1" }.toolCall!!.outputPreview }
        fun append(text: String, offset: Int, replace: Boolean = false) = frames.handleTextAppend(
            env,
            JSONObject().put("threadId", "thr").put("itemId", "cmd-1").put("streamKind", "command_output")
                .put("offset", offset).put("text", text).apply { if (replace) put("replace", true) },
        )
        val started = JSONObject().put("threadId", "thr").put("runId", "run-1").put(
            "item", JSONObject().put("id", "cmd-1").put("type", "command_execution").put("input", "cargo test"),
        )
        frames.handleItemStarted(env, started)
        append("line 1\n", 0)
        append("line 2\n", 7)
        assertEquals("line 1\nline 2\n", output())
        append("line 2\n", 7)
        append("2\nline 3\n", 12)
        assertEquals("Units already shown are skipped", "line 1\nline 2\nline 3\n", output())
        frames.handleItemStarted(env, started)
        assertEquals("A resent item_started keeps the output", "line 1\nline 2\nline 3\n", output())
        append("tail\n", 900, replace = true)
        append("next\n", 905)
        assertEquals("tail\nnext\n", output())
        frames.handleTextAppend(
            env,
            JSONObject().put("threadId", "thr").put("itemId", "cmd-1").put("streamKind", "reasoning_text").put("text", "thinking"),
        )
        assertEquals("tail\nnext\n", output())
    }

    @Test
    fun liveOutputShowsInTheWorkRowIsBoundedAndLeavesSettledItemsAlone() {
        val base = PreviewGoatCoreClient().observeThread("thread-m3b").value!!.copy(
            items = listOf(command("cmd-1", ToolCallStatus.RUNNING), command("cmd-0", ToolCallStatus.SUCCEEDED), user("prompt", "run-1")),
            feed = null, isStreaming = true, outbox = emptyList(), runBoundaries = listOf(ThreadRunBoundary("run-1", 1_000, null)),
        )
        val live = base.withLiveCommandOutput("cmd-1", "compiling", replace = false)
        val source = ThreadFeedSourceResolver.resolve(live)
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure(groups = source.entries.mapNotNull { "work-group:" + (it as? si.goat.mobile.features.threads.ThreadFeedSourceEntry.Activity)?.activity?.id }.toSet()))
        val activities = rows.flatMap { (it as? ThreadFeedRow.WorkGroup)?.activities ?: listOfNotNull((it as? ThreadFeedRow.WorkRow)?.activity) }
        assertEquals("compiling", activities.first { it.resolvedTurnItemId == "cmd-1" }.detail)
        assertTrue(base === base.withLiveCommandOutput("cmd-0", "late", replace = false))
        assertTrue(base === base.withLiveCommandOutput("missing", "late", replace = false))
        val long = base.withLiveCommandOutput("cmd-1", "\uD83D\uDC10".repeat(LIVE_COMMAND_OUTPUT_MAX_CHARS), replace = false)
            .withLiveCommandOutput("cmd-1", "x", replace = false).items.first().toolCall!!.outputPreview
        assertTrue(long.length <= LIVE_COMMAND_OUTPUT_MAX_CHARS)
        assertTrue("The tail starts on a whole character", long.first().isHighSurrogate())
        assertTrue(long.endsWith("x"))
    }

    // ---- fixtures ----

    private fun assistant(id: String, runId: String?, body: String = "All done.", at: Long = 2_000) =
        ThreadFeedItem(id, ThreadMessageKind.ASSISTANT, "Assistant", body, "now", runId = runId, createdAtEpochMs = at)

    private fun user(id: String, runId: String?) =
        ThreadFeedItem(id, ThreadMessageKind.USER, "You", "Go", "now", runId = runId, createdAtEpochMs = 1_000)

    private fun command(id: String, status: ToolCallStatus) = ThreadFeedItem(
        id, ThreadMessageKind.TOOL, "Command", "", "now", runId = "run-1", createdAtEpochMs = 2_000,
        toolCall = ToolCallPayload("shell", "cargo test", "cargo test", "", status, "", itemType = "command_execution"),
    )

    private fun rowsOf(reply: ThreadFeedItem): List<ThreadFeedRow> = ThreadFeedPresenter.rows(
        ThreadFeedSourceResolver.resolve(null, listOf(reply, user("prompt", reply.runId)), false), ThreadFeedDisclosure(),
    )

    private fun mediaItem() = JSONObject().put("id", "media-1").put("type", "dynamic_tool").put("toolName", "goat_call")
        .put("status", "completed").put("outputOmitted", true).put(
            "outputMeta",
            JSONObject().put(
                "mediaGen",
                JSONObject().put("kind", "image").put("operation", "edit_image").put("provider", "openai").put("model", "gpt-image")
                    .put("attachmentId", "media-abc").put("mimeType", "image/png").put("prompt", "A red goat").put("aspectRatio", "4:3")
                    .put("width", 1024).put("height", 768).put("referenceCount", 2).put("keyframeCount", 0).put("status", "completed"),
            ),
        )

    private fun parseTool(item: JSONObject): ThreadFeedItem = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
        item = item, seq = 5L, index = 0, timestampLabel = "now", runId = "run-1", tsMs = 2_000L,
        hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
    )!!

    private fun libraryItem(id: String, path: String) = MediaLibraryItem(
        id = id, kind = MediaKind.IMAGE, operation = MediaOperation.GENERATE_IMAGE, prompt = "", provider = "openai", model = "gpt-image",
        createdAtMs = 0, fileName = "x.png", mimeType = "image/png", inputPath = path,
    )

    private fun thread(id: String, parent: String? = null, title: String = id) = ThreadSummary(
        id = "$env::$id", title = title, projectName = "goat", environmentName = "Mac", updatedRelativeLabel = "now",
        environmentId = env, parentThreadId = parent,
    )

    private fun meta(id: String, subagent: Boolean) =
        "$env::$id" to ThreadListItemMetadata(threadId = "$env::$id", environmentId = env, isSubagent = subagent)

    private fun approval(threadId: String, requestId: String) = InboxQueueItem(
        id = "inbox-$requestId", kind = InboxQueueKind.APPROVAL, machineId = env, machineLabel = "Mac", threadTitle = threadId,
        title = "Run a command", environmentId = env, requestId = requestId, threadId = threadId, detail = "rm -rf build",
        // The live inbox repeats the prompt as the reason and sends no options.
        approvalReason = "rm -rf build", approvalRequestKind = InboxApprovalRequestKind.COMMAND, canOperate = true,
    )

    private fun question(threadId: String, requestId: String, routedToAgent: Boolean) = approval(threadId, requestId).copy(
        kind = InboxQueueKind.QUESTION, routedToAgent = routedToAgent, questions = listOf(InboxQuestion("q", "Which branch?")),
    )

    private inner class ChildClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) :
        GoatCoreClient by base, InboxQueueClient {
        val queue = MutableStateFlow(InboxQueueSnapshot(listOf(approval("child", "r1"))))
        val answers = mutableListOf<Pair<String, String>>()
        val answeredRequests = mutableListOf<String>()
        val observed = mutableSetOf<String>()
        var result: CoreActionResult = CoreActionResult.Accepted
        private val detail = MutableStateFlow<ThreadDetailSnapshot?>(
            base.observeThread("thread-m3b").value!!.copy(
                items = emptyList(), feed = null, outbox = emptyList(), pendingApprovals = emptyList(), pendingUserInputs = emptyList(),
            ),
        )
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(threads = listOf(thread("parent"), thread("child", "parent", "Builder"))),
        )
        override val inboxQueue: StateFlow<InboxQueueSnapshot> = queue
        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> {
            observed += threadId
            return detail
        }
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
            answers += ref.threadId to decision
            answeredRequests += ref.requestId
            return result
        }
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult =
            CoreActionResult.Accepted
    }

    private fun navigator(vararg routes: GoatRouteName) = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply { routes.forEach { register(it) {} } },
    )

    private fun actions(onFork: ((String) -> Unit)? = null) = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = onFork, onOpenThread = null,
    )

    @Composable
    private fun Feed(rows: List<ThreadFeedRow>, actions: ThreadFeedActions) = ThreadFeedList(
        rows = rows, presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
        streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false,
    )

    @Composable
    private fun Slot(controller: ThreadFeedController, client: GoatCoreClient) =
        ThreadPendingRequestSlot(controller.uiState.value, controller, env, client, onStop = {})

    private fun withScreen(content: @Composable () -> Unit, navigator: GoatNavigator = navigator(), block: (Screen) -> Unit) {
        val screen = Screen {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(PreviewGoatCoreClient(), env, "parent", "Mac")) { content() }
                }
            }
        }
        try {
            screen.settle()
            block(screen)
        } finally {
            screen.close()
        }
    }

    /** Owns its frame clock: Compose's shared one goes stale when many Robolectric classes run in one JVM. */
    private class Screen(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val activity = controller.get()
        private val frameClock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent(content)
                },
            )
        }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            frameNanos += 16_000_000L
            frameClock.sendFrame(frameNanos)
            ShadowLooper.idleMainLooper()
        }

        fun close() {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
            // A menu fades in the system's own frames. One that is left waiting would keep every later screen in this process from drawing.
            ShadowLooper.idleMainLooper(2, TimeUnit.SECONDS)
        }

        private fun nodes(): List<SemanticsNode> {
            val owners = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            // A menu or a dialog has a window of its own.
            WindowInspector.getGlobalWindowViews().forEach(::walk)
            return owners.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
            }
        }

        private fun matching(label: String) = nodes().filter { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label }
        }

        private fun find(label: String) = matching(label).firstOrNull()

        fun has(label: String) = find(label) != null

        fun count(label: String) = matching(label).size

        /** Puts a finger on [label], runs [change] while it is down, then lifts it at the same place. */
        fun pressWhile(label: String, change: () -> Unit) {
            val at = find(label)!!.boundsInRoot.center
            val root = (activity.findViewById<ViewGroup>(android.R.id.content).getChildAt(0) as ViewGroup).getChildAt(0)
            fun send(action: Int, time: Long) = MotionEvent.obtain(1_000, time, action, at.x, at.y, 0).let {
                root.dispatchTouchEvent(it)
                it.recycle()
            }
            send(MotionEvent.ACTION_DOWN, 1_000)
            settle()
            change()
            settle()
            send(MotionEvent.ACTION_UP, 1_200)
            settle()
        }

        fun click(label: String) {
            val node = find(label)
            assertNotNull("No node labelled $label", node)
            val target = generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
            assertNotNull("$label is not clickable", target)
            target!!.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }
    }
}

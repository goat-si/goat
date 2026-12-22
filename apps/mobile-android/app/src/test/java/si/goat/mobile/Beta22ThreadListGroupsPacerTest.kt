package si.goat.mobile

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.find.ThreadSearchAnswer
import si.goat.mobile.features.threads.find.ThreadSearchMatches
import si.goat.mobile.features.threads.find.ThreadSearchReply
import si.goat.mobile.features.threads.find.ThreadSearchTarget
import si.goat.mobile.features.threads.find.unavailableSearchHostNames
import si.goat.mobile.features.threads.list.ArrangeThreadsModel
import si.goat.mobile.features.threads.list.ComposeTestScreen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.PinOrderKeys
import si.goat.mobile.features.threads.list.ThreadBranchDraft
import si.goat.mobile.features.threads.list.ThreadGroupsAndAttentionController
import si.goat.mobile.features.threads.list.ThreadGroupsScope
import si.goat.mobile.features.threads.list.ThreadGroupsSection
import si.goat.mobile.features.threads.list.ThreadGroupsWireCodec
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadProjectGrouping
import si.goat.mobile.features.threads.list.ThreadsProjectionPacer
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.arrangeDropIndex
import si.goat.mobile.features.threads.list.arrangeThreadsRows
import si.goat.mobile.features.threads.list.threadGroupCards
import si.goat.mobile.features.threads.list.threadsAttentionRows
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .22 lane A7: paced and pausable projection, typed group status, attention strip, search failures, groups. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta22ThreadListGroupsPacerTest {
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        reset()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        reset()
    }

    private fun reset() {
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
        HostLiveFeatureFrameBus.clearForTesting()
        val app = ApplicationProvider.getApplicationContext<android.app.Application>()
        app.getSharedPreferences(FOLDS_PREFS, android.content.Context.MODE_PRIVATE).edit().clear().commit()
    }

    // ---- fixtures ----

    private data class RpcCall(val environmentId: String?, val method: String, val params: JSONObject)

    /** A live-shaped client whose threads, machines and frames the test decides. */
    private class ListClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        threads: List<ThreadSummary>,
        metadata: List<ThreadListItemMetadata> = emptyList(),
        hosts: List<HostConnectionSummary> = listOf(host("env_1", "Studio")),
        private val search: CoreValueResult<ThreadsIndexPageResult>? = null,
        private val reply: (RpcCall) -> CoreValueResult<String> = { CoreValueResult.Success("{}") },
    ) : GoatCoreClient by base, InboxQueueClient by base, ThreadsListClient by base,
        ThreadsListActionsClient by base, LiveViewHostRpc {
        val live = MutableStateFlow(
            base.workspace.value.copy(
                isOffline = false, isLoading = false,
                threads = threads, hosts = hosts, bots = emptyList(),
            ),
        )
        val cards = MutableStateFlow(metadata.associateBy { it.threadId })
        val rpcCalls = mutableListOf<RpcCall>()
        val subscriptions = mutableListOf<Triple<String?, String, JSONObject?>>()

        override val workspace: StateFlow<WorkspaceSnapshot> get() = live
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> get() = cards
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())

        override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) =
            search?.takeIf { request.searchQuery.isNotBlank() }
                ?: CoreValueResult.Success(ThreadsIndexPageResult(threads = live.value.threads))

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            RpcCall(environmentId, method, JSONObject(params.toString())).also { rpcCalls += it }.let(reply)

        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String {
            subscriptions += Triple(environmentId, topic, params)
            return subId(environmentId, topic)
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun thread(
        id: String,
        title: String,
        environmentId: String = "env_1",
        status: ThreadListStatus = ThreadListStatus.READY,
        project: String = "goat",
        unread: Int = 0,
        updated: Long = NOW,
        pinned: Boolean = false,
    ) = ThreadSummary(
        id = "$environmentId::$id", title = title, projectName = project, environmentName = environmentId,
        updatedRelativeLabel = "1m", environmentId = environmentId, threadStatus = status, unreadCount = unread,
        isRunning = status == ThreadListStatus.WORKING, updatedEpochMs = updated, isPinned = pinned,
    )

    private fun meta(
        thread: ThreadSummary,
        branch: String? = null,
        worktree: String? = null,
        projectId: String = "",
        pinOrderKey: String? = null,
    ) = ThreadListItemMetadata(
        threadId = thread.id, environmentId = thread.environmentId, status = thread.threadStatus ?: ThreadListStatus.READY,
        branchName = branch, worktreePath = worktree, projectId = projectId, hasUnseenCompletion = thread.unreadCount > 0,
        pinOrderKey = pinOrderKey,
    )

    private fun navigatorFor(client: GoatCoreClient): GoatNavigator = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = false, lastOpenedThreadId = { null })
        },
    )

    private fun viewModel(client: GoatCoreClient): ThreadsViewModel =
        ThreadsViewModel(coreClient = client, scope = CoroutineScope(UnconfinedTestDispatcher()))

    /** The drafts the new-thread screen reads in this activity. */
    private lateinit var draftStore: NewTaskFlowStore

    private fun screen(
        client: GoatCoreClient,
        model: ThreadsViewModel = viewModel(client),
        navigator: GoatNavigator = navigatorFor(client),
        onOpen: (String) -> Unit = {},
    ): ComposeTestScreen {
        val content: @Composable () -> Unit = {
            draftStore = rememberNewTaskFlow(client).store
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = onOpen, viewModel = model)
            }
        }
        return ComposeTestScreen(content)
    }

    private fun group(id: String, title: String, members: List<Pair<String, String>>, owner: String = "node_1", projectId: String? = null) = JSONObject()
        .put("groupId", id).put("title", title).put("ownerMachine", owner).put("createdBy", "person")
        .put("rollbackOnEmpty", false).put("position", 0).put("revision", 1L)
        .put("createdAt", "2026-12-22T00:00:00Z").put("updatedAt", "2026-12-22T00:00:00Z")
        .put(
            "members",
            JSONArray().apply {
                members.forEach { (machine, thread) ->
                    put(JSONObject().put("machineId", machine).put("threadId", thread).put("role", "member"))
                }
            },
        )
        .apply { projectId?.let { put("projectId", it) } }

    private fun sendGroups(environmentId: String, vararg groups: JSONObject) = HostLiveFeatureFrameBus.dispatch(
        environmentId,
        JSONObject().put("type", "thread_groups").put("subId", subId(environmentId, "subscribe_thread_groups"))
            .put("groups", JSONArray().apply { groups.forEach(::put) }),
    )

    private fun event(id: String, threadId: String, sequence: Long, kind: String, at: String = LATER) = JSONObject()
        .put("eventId", id).put("botId", "bot_1").put("botName", "Scout $id").put("threadId", threadId)
        .put("kind", kind).put("sequence", sequence).put("generation", 1).put("occurredAt", at)

    private fun sendAttention(environmentId: String, vararg events: JSONObject) = HostLiveFeatureFrameBus.dispatch(
        environmentId,
        JSONObject().put("type", "attention").put("subId", subId(environmentId, "subscribe_attention"))
            .put("events", JSONArray().apply { events.forEach(::put) }),
    )

    private fun cardStatus(vararg fields: Pair<String, Any?>): ThreadListStatus = LiveGoatCoreClientCardMetadata.parseCardMetadata(
        transportEnvironmentId = "env_1", scopedId = "env_1::thr_1", cardEnvId = "env_1",
        projectNames = emptyMap(), projectRootsById = emptyMap(), nowMs = NOW,
        obj = JSONObject().put("id", "thr_1").put("title", "Fix").put("status", "idle")
            .apply { fields.forEach { (key, value) -> put(key, value) } },
    ).status

    private fun needsYou(kind: String, summary: String = "s") = JSONObject().put("kind", kind).put("summary", summary)

    // ---- G3-08: card status ----

    @Test
    fun resendAsksForInputAndAnUnknownRequestStillAsks() {
        assertEquals(ThreadListStatus.INPUT, cardStatus("status" to "needs_you", "needsYou" to needsYou("resend")))
        assertEquals(ThreadListStatus.APPROVAL, cardStatus("status" to "needs_you", "needsYou" to needsYou("from_a_newer_host")))
        assertEquals(
            ThreadListStatus.FAILED,
            cardStatus(
                "status" to "needs_you", "latestRunOutcome" to "failed", "openResends" to 1,
                "needsYou" to needsYou("resend", "The engine could not start. Retry or drop?"),
            ),
        )
    }

    // ---- L2: typed group status ----

    @Test
    fun aGroupCountsItsWorkingThreadsKeepsThemWhenFoldedAndOffersForceStop() {
        val working = thread("thr_1", "Ship the build", status = ThreadListStatus.WORKING)
        val idle = thread("thr_2", "Write the notes")
        val cards = threadGroupCards(listOf(working, idle), listOf(working, idle).associate { it.id to meta(it) }, "env_1", ThreadHostAccessSnapshot())
        val controller = ThreadGroupsAndAttentionController(null, "env_1", CoroutineScope(Dispatchers.Unconfined))
        controller.onHostFrame(
            JSONObject().put("type", "thread_groups").put("subId", "s1")
                .put("groups", JSONArray().put(group("g1", "Release", listOf("node_1" to "thr_1", "node_1" to "thr_2")))),
        )
        controller.toggleCollapse("g1")
        controller.toggleBoard("g1")
        ComposeTestScreen {
            ThreadGroupsSection(
                state = controller.groupsState.value, cards = cards, onOpenThread = {}, onToggleCollapse = {}, onToggleBoard = {},
                onCreateGroup = {}, onRenameGroup = { _, _, _ -> }, onMoveGroup = { _, _ -> }, onDeleteGroup = { _, _ -> },
                onForceStop = { _, _, _ -> },
            )
        }.use { screen ->
            val texts = screen.texts()
            assertTrue("The count is missing in $texts", texts.any { it.contains("1 running") })
            assertTrue("A folded group hides its working thread in $texts", "Ship the build" in texts)
            assertFalse("A folded group shows an idle thread in $texts", "Write the notes" in texts)
            assertTrue("Force stop is missing in $texts", "Force stop" in texts)
        }
    }

    // ---- L1: New thread on branch ----

    @Test
    fun newThreadOnBranchKeepsTheProjectTheBranchAndTheWorktree() {
        val source = thread("thr_1", "Fix the parser")
        val client = ListClient(
            threads = listOf(source),
            metadata = listOf(meta(source, branch = "fix/parser", worktree = "/work/parser", projectId = "proj_1")),
        )
        val navigator = navigatorFor(client)
        screen(client, navigator = navigator).use { screen ->
            screen.awaitText("Fix the parser")
            screen.longPress("Fix the parser")
            screen.tap("New thread on branch")
            val draft = ((navigator.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
            assertEquals("env_1" to "proj_1", draft.environmentId to draft.projectId)
            val saved = draftStore.get(draft.requestId)
            assertEquals("fix/parser", saved.selectedBranch)
            assertEquals("env_1" to "proj_1", saved.project?.environmentId to saved.project?.projectId)
            assertEquals("/work/parser", saved.worktreePath)
            assertEquals(NewTaskWorkspaceMode.LOCAL, saved.workspaceMode)
        }
    }

    // ---- L3: attention strip ----

    @Test
    fun theAttentionStripShowsThreeRowsOnePerThreadWithTitles() {
        val threads = (1..5).map { thread("thr_$it", "Thread number $it", status = ThreadListStatus.APPROVAL) }
        val client = ListClient(threads = threads, metadata = threads.map(::meta))
        screen(client).use { screen ->
            sendAttention(
                "env_1",
                *(1..5).map { event("e$it", "thr_$it", it.toLong(), "approval") }.toTypedArray(),
                event("e6", "thr_5", 6, "question"),
                event("e7", "thr_unknown", 7, "failed"),
            )
            screen.settle()
            // The screen helper reads from the bottom up.
            val rows = screen.texts().asReversed().filter { it.startsWith("Scout ") }
            assertEquals("Three rows, newest first, one per thread", listOf("Scout e7", "Scout e6", "Scout e4"), rows.map { it.substringBefore(" ·") })
            assertFalse("A raw thread id shows in ${screen.texts()}", screen.texts().any { it.contains("thr_") })
        }
    }

    @Test
    fun dismissedAttentionStaysAwayAfterSearchTerminalsAndAnotherMachine() {
        val waiting = thread("thr_1", "Needs a yes", status = ThreadListStatus.APPROVAL)
        val client = ListClient(
            threads = listOf(waiting), metadata = listOf(meta(waiting)),
            hosts = listOf(host("env_1", "Studio"), host("env_2", "Laptop")),
        )
        val model = viewModel(client)
        screen(client, model).use { screen ->
            val approval = event("e1", "thr_1", 1, "approval")
            sendAttention("env_1", approval)
            screen.settle()
            screen.tap("Dismiss attention")
            val leave = listOf<() -> Unit>(
                { model.openSearch(); screen.settle(); model.cancelSearch() },
                { model.toggleTerminals(); screen.settle(); model.toggleTerminals() },
                { model.selectMachine("env_2"); screen.settle(); model.selectMachine(null) },
            )
            for (visit in leave) {
                visit()
                screen.settle()
                sendAttention("env_1", approval)
                screen.settle()
                assertFalse("The dismissed event is back in ${screen.texts()}", screen.texts().any { it.startsWith("Scout ") })
            }
        }
    }

    // ---- A3 / B5: search failures ----

    @Test
    fun aSearchNoMachineAnsweredIsShownAsAFailure() {
        val client = ListClient(
            threads = listOf(thread("thr_1", "Fix the parser")),
            search = CoreValueResult.Failure("Host is not connected.", isUnavailable = true),
        )
        val model = viewModel(client)
        model.openSearch()
        model.updateSearchQuery("deploy")
        assertTrue(model.uiState.value.searchFailed)
        screen(client, model).use { screen ->
            screen.awaitText("Search failed")
            assertFalse(screen.texts().any { it == "No results" })
        }
    }

    // ---- IA1-08: pacing ----

    private fun TestScope.pacedModel(client: GoatCoreClient): ThreadsViewModel {
        val dispatcher = StandardTestDispatcher(testScheduler)
        return ThreadsViewModel(
            coreClient = client, scope = CoroutineScope(dispatcher + backgroundScope.coroutineContext[kotlinx.coroutines.Job]!!), computeDispatcher = dispatcher,
            projectionIntervalMs = ThreadsProjectionPacer.MIN_INTERVAL_MS,
        )
    }

    @Test
    fun liveChangesShareOnePassPerInterval() = runTest {
        val client = ListClient(threads = listOf(thread("thr_1", "Title 0")))
        val model = pacedModel(client)
        delay(5_000)
        val shown = mutableSetOf<String>()
        backgroundScope.launch { model.uiState.collect { state -> state.allThreads.firstOrNull()?.let { shown += it.title } } }
        repeat(100) { index ->
            client.live.update { it.copy(threads = listOf(thread("thr_1", "Title ${index + 1}"))) }
            delay(20)
        }
        assertTrue("2 s of changes were projected ${shown.size} times", shown.size <= 5)
        delay(3_000)
        assertEquals("The newest change must reach the list", "Title 100", model.uiState.value.allThreads.single().title)
    }

    @Test
    fun aHiddenThreadsTabStopsProjecting() {
        val client = ListClient(threads = listOf(thread("thr_1", "Before")))
        val model = viewModel(client)
        screen(client, model).use { it.awaitText("Before") }
        client.live.update { it.copy(threads = listOf(thread("thr_1", "While hidden"))) }
        assertEquals("Before", model.uiState.value.allThreads.single().title)
        screen(client, model).use { it.awaitText("While hidden") }
    }

    // ---- L5 / L6: groups ----

    @Test
    fun everyConnectedMachinesGroupsShow() {
        val first = thread("thr_1", "On the studio")
        val second = thread("thr_2", "On the laptop", environmentId = "env_2")
        val client = ListClient(
            threads = listOf(first, second), metadata = listOf(meta(first), meta(second)),
            hosts = listOf(host("env_1", "Studio"), host("env_2", "Laptop")),
        )
        screen(client).use { screen ->
            sendGroups("env_1", group("g1", "Studio group", listOf("node_1" to "thr_1")))
            sendGroups("env_2", group("g2", "Laptop group", listOf("node_2" to "thr_2"), owner = "node_2"))
            screen.settle()
            screen.awaitText("Studio group")
            screen.awaitText("Laptop group")
        }
    }

    @Test
    fun groupsShowWithoutAnyThreadAndKeepTheirFold() {
        val client = ListClient(threads = emptyList())
        screen(client).use { screen ->
            sendGroups("env_1", group("g1", "Release", emptyList()))
            screen.settle()
            screen.awaitText("No threads in this group.")
            screen.tap("Release")
            assertFalse("No threads in this group." in screen.texts())
        }
        screen(client).use { screen ->
            sendGroups("env_1", group("g1", "Release", emptyList()))
            screen.settle()
            screen.awaitText("Release")
            assertFalse("The fold was forgotten", "No threads in this group." in screen.texts())
        }
    }

    @Test
    fun theRowMenuMovesAThreadIntoAGroup() {
        val row = thread("thr_1", "Fix the parser")
        val client = ListClient(threads = listOf(row), metadata = listOf(meta(row))) {
            CoreValueResult.Success(JSONObject().put("threadGroup", group("g1", "Release", listOf("node_1" to "thr_1")).put("revision", 2L)).toString())
        }
        screen(client).use { screen ->
            sendGroups("env_1", group("g1", "Release", emptyList()))
            screen.settle()
            screen.longPress("Fix the parser")
            screen.tap("Move to group")
            screen.tap("Release")
            val request = client.rpcCalls.single { it.method == "orchestration_change" }.params.getJSONObject("request")
            assertEquals("update_group", request.getString("op"))
            assertEquals("thr_1", request.getJSONObject("input").getJSONArray("addMembers").getJSONObject(0).getString("threadId"))
        }
    }

    /** The rows of the Rust test HOST_CARDS (crates/goat2-client-ffi/src/wire_rich_ffi.rs) that have a status of their own. */
    @Test
    fun theCardStatusMatchesTheRustRule() {
        val cards = mapOf(
            """{}""" to ThreadListStatus.READY,
            """{"activityRunStatus":"preparing"}""" to ThreadListStatus.WORKING,
            """{"status":"queued","workspace":{"preparation":"preparing"}}""" to ThreadListStatus.WORKING,
            """{"status":"queued","workspace":{"preparation":"failed"}}""" to ThreadListStatus.FAILED,
            """{"status":"running","activeRunId":"r","startHold":{"runId":"r","reason":"unowned_turn"}}""" to ThreadListStatus.WAITING,
            """{"status":"running","activeRunId":"r2","startHold":{"runId":"r1","reason":"unowned_turn"}}""" to ThreadListStatus.WORKING,
            """{"needsYou":{"kind":"question"},"openAsks":2}""" to ThreadListStatus.INPUT,
            """{"needsYou":{"kind":"usage_limit"}}""" to ThreadListStatus.LIMITED,
            """{"needsYou":{"kind":"usage_limit"},"openResends":1}""" to ThreadListStatus.INPUT,
            """{"status":"running","activeRunId":"r","providerWait":{"state":"silent"}}""" to ThreadListStatus.WAITING,
            """{"status":"failed","providerWait":{"state":"exhausted"}}""" to ThreadListStatus.FAILED,
            """{"runtime":{"status":"failed","lastErrorClass":"usage_limit"}}""" to ThreadListStatus.LIMITED,
            """{"children":{"total":2,"running":1}}""" to ThreadListStatus.WAITING,
            """{"activeBackgroundProcesses":[{"mode":"monitor"}]}""" to ThreadListStatus.READY,
            """{"pendingBackgroundTasks":[{"kind":"monitor","awaited":true}]}""" to ThreadListStatus.WAITING,
            """{"status":"needs_you","openAsks":1,"needsYou":{"kind":"decision"}}""" to ThreadListStatus.INPUT,
            """{"status":"needs_you","needsYou":{"kind":"handoff"}}""" to ThreadListStatus.REQUEST,
            """{"status":"running","activeRunId":"r","fenced":{"reason":"io"}}""" to ThreadListStatus.READY,
        )
        for ((json, status) in cards) {
            val card = JSONObject(json).apply { if (!has("status")) put("status", "idle") }
            assertEquals(json, status, LiveGoatCoreClientCardMetadata.cardStatus(card))
        }
    }

    // ---- L1: a branch the project folder is not on ----

    private fun branchClient(vararg branches: NewTaskBranch) = object : GoatCoreClient by PreviewGoatCoreClient() {
        override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) =
            CoreValueResult.Success(NewTaskBranchPage(branches.toList(), nextCursor = null))
    }

    @Test
    fun aBranchTheProjectFolderLeftStartsInItsOwnWorktree() = runTest {
        val source = ThreadBranchDraft(NewTaskProjectRef("env_1", "proj_1"), "fix/parser", worktreePath = null)
        fun draft(vararg branches: NewTaskBranch, change: (NewTaskFlowStore) -> Unit = {}) = NewTaskFlowStore().let { store ->
            source.writeTo(store, "r1")
            change(store)
            kotlinx.coroutines.runBlocking { source.settleWorkspace(branchClient(*branches), store, "r1") }
            store.get("r1").let { Triple(it.workspaceMode, it.selectedBranch, it.worktreePath) }
        }
        assertEquals(Triple(NewTaskWorkspaceMode.LOCAL, "fix/parser", null), draft(NewTaskBranch("fix/parser", current = true)))
        assertEquals(Triple(NewTaskWorkspaceMode.WORKTREE, "fix/parser", null), draft(NewTaskBranch("fix/parser")))
        assertEquals(Triple(NewTaskWorkspaceMode.LOCAL, "fix/parser", "/wt"), draft(NewTaskBranch("fix/parser", worktreePath = "/wt")))
        assertEquals(
            "The person's own choice stays",
            Triple(NewTaskWorkspaceMode.LOCAL, "main", null),
            draft(NewTaskBranch("fix/parser")) { store -> store.update("r1") { it.copy(selectedBranch = "main") } },
        )
    }

    // ---- L3: what counts as attention ----

    private fun attentionRows(threads: List<ThreadSummary>, vararg events: JSONObject): List<String> {
        val controller = ThreadGroupsAndAttentionController(null, "env_1", CoroutineScope(Dispatchers.Unconfined))
        controller.onHostFrame(JSONObject().put("type", "attention").put("subId", "s").put("events", JSONArray().apply { events.forEach(::put) }))
        return threadsAttentionRows(mapOf("env_1" to controller.attentionState.value), threads, threads.associate { it.id to meta(it) })
            .map { it.event.eventId }
    }

    @Test
    fun replayedAnsweredAndSeenEventsLeaveTheStrip() {
        val old = "2020-01-01T00:00:00Z"
        val waiting = thread("wait", "Waiting", status = ThreadListStatus.INPUT)
        val answered = thread("done", "Answered")
        val unread = thread("new", "Finished", unread = 1)
        val threads = listOf(waiting, answered, unread)
        assertEquals("A replayed question its thread still waits on", listOf("q"), attentionRows(threads, event("q", "wait", 1, "question", old)))
        assertEquals("Replayed results are old news", emptyList<String>(), attentionRows(threads, event("f", "new", 1, "finished", old)))
        assertEquals("An answered approval", emptyList<String>(), attentionRows(threads, event("a", "done", 1, "approval")))
        assertEquals("A result the person has not seen", listOf("n"), attentionRows(threads, event("n", "new", 1, "finished")))
        assertEquals("A result the person has seen", emptyList<String>(), attentionRows(threads, event("s", "done", 1, "finished")))
    }

    @Test
    fun aMachineThatComesBackContinuesAfterItsLastEvent() {
        val waiting = thread("thr_1", "Needs a yes", status = ThreadListStatus.APPROVAL)
        val client = ListClient(threads = listOf(waiting), metadata = listOf(meta(waiting)))
        val model = viewModel(client)
        screen(client, model).use { screen ->
            sendAttention("env_1", event("e7", "thr_1", 7, "approval"))
            screen.settle()
            client.live.update { it.copy(hosts = listOf(host("env_1", "Studio").copy(isOnline = false))) }
            screen.settle()
            client.live.update { it.copy(hosts = listOf(host("env_1", "Studio"))) }
            screen.settle()
        }
        val cursors = client.subscriptions.filter { it.second == "subscribe_attention" }.map { it.third?.opt("afterSequence") }
        assertEquals(listOf(null, 7L), cursors)
    }

    // ---- L4: Arrange threads ----

    @Test
    fun orderKeysMatchTheSharedPlanner() {
        assertEquals("n", PinOrderKeys.between(null, null))
        assertEquals("h", PinOrderKeys.between(null, "n"))
        assertEquals("u", PinOrderKeys.between("n", null))
        assertTrue(PinOrderKeys.between("b", "c")!!.let { it > "b" && it < "c" })
        assertTrue(PinOrderKeys.between("0n", "b")!!.let { it > "0n" && it < "b" })
        assertEquals("Keys from another alphabet are not usable", null, PinOrderKeys.between("V", "z"))
        assertEquals("Keys out of order are not usable", null, PinOrderKeys.between("t", "g"))
        val spread = PinOrderKeys.spread(400)
        assertEquals(spread.sorted().distinct(), spread)

        assertEquals("One write moves a thread", listOf("c" to "d"), PinOrderKeys.plan("c", listOf("c", "a", "b"), mapOf("a" to "g", "b" to "n", "c" to "t")))
        val fresh = PinOrderKeys.plan("c", listOf("a", "c", "b"), mapOf("a" to null, "b" to null, "c" to null, "hidden" to "n"))
        assertEquals(listOf("a", "c", "b"), fresh.map { it.first })
        assertEquals(fresh.map { it.second }.sorted(), fresh.map { it.second })
        assertFalse("A hidden thread keeps its key to itself", "n" in fresh.map { it.second })
    }

    @Test
    fun arrangingSendsOneOrderKeyAndShowsTheNewOrderAtOnce() {
        val pinned = listOf("a" to "g", "b" to "n", "c" to "t").map { (id, key) -> thread(id, "Pinned $id", pinned = true) to key }
        val client = ListClient(threads = pinned.map { it.first }, metadata = pinned.map { (thread, key) -> meta(thread, pinOrderKey = key) })
        val rows = arrangeThreadsRows(client.live.value.threads, client.cards.value, ThreadHostAccessSnapshot(), emptyList(), NOW)
        assertEquals(listOf("Pinned a", "Pinned b", "Pinned c"), rows.pinned.map { it.title })
        val model = ArrangeThreadsModel(client, CoroutineScope(Dispatchers.Unconfined))
        model.move(rows, from = 2, to = 0)
        val call = client.rpcCalls.single { it.method == "reorder_pinned_thread" }
        assertEquals("env_1" to "c", call.environmentId to call.params.getString("threadId"))
        assertEquals("d", call.params.getString("orderKey"))
        assertEquals(listOf("Pinned c", "Pinned a", "Pinned b"), model.state.value.ordered(rows.pinned).map { it.title })
        model.move(rows, from = 2, to = 1)
        assertEquals("The second move plans from the first one's key", "f", client.rpcCalls.last().params.getString("orderKey"))
    }

    @Test
    fun aRefusedMoveGoesBackAndSaysWhy() {
        val pinned = listOf(thread("a", "A", pinned = true), thread("b", "B", pinned = true))
        val client = ListClient(threads = pinned, metadata = listOf(meta(pinned[0], pinOrderKey = "g"), meta(pinned[1], pinOrderKey = "n"))) {
            CoreValueResult.Failure("This phone may only read.")
        }
        val rows = arrangeThreadsRows(pinned, client.cards.value, ThreadHostAccessSnapshot(), emptyList(), NOW)
        val model = ArrangeThreadsModel(client, CoroutineScope(Dispatchers.Unconfined))
        model.move(rows, from = 1, to = 0)
        assertEquals("This phone may only read.", model.state.value.failure)
        assertEquals(listOf("A", "B"), model.state.value.ordered(rows.pinned).map { it.title })
        assertFalse(model.state.value.isBusy)
    }

    @Test
    fun aDraggedRowLandsWhereItIsDropped() {
        assertEquals(0, arrangeDropIndex(from = 2, offsetPx = -190f, rowHeightPx = 100f, count = 4))
        assertEquals(2, arrangeDropIndex(from = 2, offsetPx = 40f, rowHeightPx = 100f, count = 4))
        assertEquals(3, arrangeDropIndex(from = 2, offsetPx = 900f, rowHeightPx = 100f, count = 4))
    }

    @Test
    fun theRowMenuOpensTheArrangeSheet() {
        val threads = listOf(thread("a", "Pinned a", pinned = true), thread("b", "Pinned b", pinned = true), thread("c", "Loose c"))
        val client = ListClient(threads = threads, metadata = threads.map(::meta))
        screen(client).use { screen ->
            screen.longPress("Pinned a")
            screen.tap("Arrange threads")
            screen.awaitText("Drag pinned threads into order")
            val texts = screen.texts()
            assertTrue("Handles are missing in $texts", "Reorder Pinned a" in texts && "Reorder Pinned b" in texts)
            assertTrue("The other threads are missing in $texts", "Pin Loose c" in texts)
        }
    }

    // ---- A3 / B5: partial answers ----

    @Test
    fun machinesThatDidNotAnswerASearchAreNamed() {
        val match = ThreadMessageSearchMatch("env_1", "env_1::thr_1", "m1", "assistant", "deploy done")
        val client = ListClient(
            threads = listOf(thread("thr_1", "Fix the parser")),
            search = CoreValueResult.Success(
                ThreadsIndexPageResult(threads = emptyList(), messageMatches = ThreadSearchMatches(listOf(match), listOf("Laptop", "Mac mini"))),
            ),
        )
        val model = viewModel(client)
        model.openSearch()
        model.updateSearchQuery("deploy")
        assertFalse(model.uiState.value.searchFailed)
        screen(client, model).use { screen ->
            screen.awaitText("No answer from Laptop, Mac mini. Results may be incomplete.")
            model.updateSearchQuery("")
            assertEquals(emptyList<String>(), model.uiState.value.searchUnavailableHosts)
        }
    }

    @Test
    fun unavailableHostsComeFromFailedConnectionsAndFromTheReply() {
        val reply = ThreadSearchReply.parse(
            """{"searchThreads":{"matches":[{"host":null,"threadId":"t","messageId":"m","snippet":"s"}],
               "unavailableHosts":[{"host":"node_3","name":"Mac mini","reason":"offline"},{"host":"node_2","name":"Laptop","reason":"offline"}]}}""",
            "env_1",
        )!!
        assertEquals(listOf("env_1" to "t"), reply.matches.map { it.environmentId to it.threadId })
        val hub = ThreadSearchTarget("env_1", includesLocal = true, relayedHostIds = emptySet())
        val laptop = ThreadSearchTarget("env_2", includesLocal = true, relayedHostIds = emptySet())
        val hosts = listOf(host("env_1", "Studio"), host("env_2", "Laptop"))
        fun names(requested: Set<String>, vararg answers: ThreadSearchAnswer) = unavailableSearchHostNames(answers.toList(), requested, hosts)
        val both = setOf("env_1", "env_2")
        assertEquals(listOf("Laptop", "Mac mini"), names(both, ThreadSearchAnswer(hub, reply), ThreadSearchAnswer(laptop, null)))
        val empty = ThreadSearchReply(emptyList(), emptyList())
        assertEquals("The laptop answered on its own connection", listOf("Mac mini"), names(both, ThreadSearchAnswer(hub, reply), ThreadSearchAnswer(laptop, empty)))
        assertEquals("A search of one machine names no other", emptyList<String>(), names(setOf("env_1"), ThreadSearchAnswer(hub, reply)))
        assertEquals("An answer without results is no answer", null, ThreadSearchReply.parse("{}", "env_1"))
    }

    // ---- IA1-08: what does not wait ----

    @Test
    fun aFilterAFoldASearchAndARowActionDoNotWaitForTheInterval() = runTest {
        val working = thread("thr_1", "Working one", status = ThreadListStatus.WORKING)
        val client = ListClient(threads = listOf(working), metadata = listOf(meta(working).copy(isWorkingShelfCandidate = true)))
        val model = pacedModel(client)
        delay(5_000)
        fun rename(title: String) = client.live.update { it.copy(threads = listOf(working.copy(title = title))) }
        rename("First")
        delay(1)
        rename("Second")
        delay(1)
        assertEquals("A second live change waits", "First", model.uiState.value.allThreads.single().title)
        model.selectProject("goat")
        delay(1)
        assertEquals("A filter projects the newest data at once", "goat", model.uiState.value.selectedProjectKey)
        assertEquals("Second", model.uiState.value.allThreads.single().title)
        rename("Before the fold")
        model.toggleBotsFold()
        delay(1)
        assertEquals("A fold too", "Before the fold", model.uiState.value.allThreads.single().title)
        rename("Before the search")
        model.updateSearchQuery("before")
        delay(300)
        assertEquals("A search too", "Before the search", model.uiState.value.allThreads.single().title)
        model.togglePin("env_1::thr_1")
        rename("Third")
        delay(1)
        assertEquals("What follows a row action shows at once", "Third", model.uiState.value.allThreads.single().title)
    }

    @Test
    fun theIntervalGrowsWithThePassAndStaysBetweenOneAndThreeSeconds() {
        assertEquals(1_000L, ThreadsProjectionPacer.intervalAfter(passMs = 5))
        assertEquals(1_600L, ThreadsProjectionPacer.intervalAfter(passMs = 200))
        assertEquals(3_000L, ThreadsProjectionPacer.intervalAfter(passMs = 2_000))
    }

    // ---- L5 / L6: more group actions ----

    @Test
    fun theRowMenuStartsAGroupWithTheThreadAndTakesItOut() {
        val row = thread("thr_1", "Fix the parser")
        val client = ListClient(threads = listOf(row), metadata = listOf(meta(row, projectId = "proj_1")))
        screen(client).use { screen ->
            sendGroups("env_1", group("g1", "Release", listOf("node_1" to "thr_1")))
            screen.settle()
            fun requests() = client.rpcCalls.filter { it.method == "orchestration_change" }.map { it.params.getJSONObject("request") }
            screen.longPress("Fix the parser")
            screen.tap("Remove from Release")
            assertEquals("thr_1", requests().last().getJSONObject("input").getJSONArray("removeMembers").getJSONObject(0).getString("threadId"))
            screen.longPress("Fix the parser")
            screen.tap("Move to group")
            screen.tap("New group with this thread")
            screen.type("Parser work")
            screen.tap("Create")
            val created = requests().last()
            assertEquals("create_group", created.getString("op"))
            assertEquals("Parser work", created.getJSONObject("input").getString("title"))
            assertEquals("proj_1", created.getJSONObject("input").getString("projectId"))
            assertEquals("thr_1", created.getJSONObject("input").getJSONArray("members").getJSONObject(0).getString("threadId"))
        }
    }

    @Test
    fun groupsFollowTheProjectAndMachineFilters() {
        val parser = thread("thr_1", "Parser", project = "goat")
        val site = thread("thr_2", "Site", project = "website")
        val threads = listOf(parser, site)
        val metadata = threads.associate { it.id to meta(it) }
        val cards = threadGroupCards(threads, metadata, "env_1", ThreadHostAccessSnapshot())
        val groups = listOf(group("g1", "A", listOf("node_1" to "thr_1")), group("g2", "B", listOf("node_1" to "thr_2")), group("g3", "Empty", emptyList()))
            .map { ThreadGroupsWireCodec.parseThreadGroup(it)!! }
        fun shown(machine: String?, project: String?) =
            ThreadGroupsScope(machine, project, ThreadProjectGrouping.Default, threads, metadata).shown("env_1", groups, cards).map { it.groupId }
        assertEquals(listOf("g1", "g2", "g3"), shown(null, null))
        assertEquals(listOf("g1"), shown(null, "goat"))
        assertEquals(listOf("g1", "g2", "g3"), shown("env_1", null))
        assertEquals(emptyList<String>(), shown("env_2", null))
    }

    private companion object {
        const val NOW = 1_800_000_000_000L

        /** After every test run starts, so an event is never old news. */
        const val LATER = "2199-01-01T00:00:00Z"
        const val FOLDS_PREFS = "goat2_thread_group_folds"

        fun host(id: String, name: String) = HostConnectionSummary(
            id = id, name = name, routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = true, isOnline = true,
        )

        fun subId(environmentId: String?, topic: String) = "$topic@$environmentId"
    }
}

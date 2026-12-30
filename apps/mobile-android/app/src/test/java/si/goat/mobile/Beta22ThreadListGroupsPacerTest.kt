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
import si.goat.mobile.features.threads.find.ThreadSearchReply
import si.goat.mobile.features.threads.find.ThreadSearchTarget
import si.goat.mobile.features.threads.find.unavailableSearchHostNames
import si.goat.mobile.features.threads.list.ArrangeThreadsModel
import si.goat.mobile.features.threads.list.ComposeTestScreen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.PinOrderKeys
import si.goat.mobile.features.threads.list.ThreadBranchDraft
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadsProjectionPacer
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.arrangeThreadsRows
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Paced projection, folds of groups, the shared card status and pin order rules, refused moves, and drafts on a branch the folder left. */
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

    private companion object {
        const val NOW = 1_800_000_000_000L
        const val FOLDS_PREFS = "goat2_thread_group_folds"

        fun host(id: String, name: String) = HostConnectionSummary(
            id = id, name = name, routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = true, isOnline = true,
        )

        fun subId(environmentId: String?, topic: String) = "$topic@$environmentId"
    }
}

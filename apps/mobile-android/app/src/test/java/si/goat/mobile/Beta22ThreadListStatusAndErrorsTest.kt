package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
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
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsPolicy
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.find.unavailableSearchHosts
import si.goat.mobile.features.threads.list.ArrangeThreadsList
import si.goat.mobile.features.threads.list.ArrangeThreadsModel
import si.goat.mobile.features.threads.list.ArrangeThreadsRows
import si.goat.mobile.features.threads.list.ArrangeThreadsUiState
import si.goat.mobile.features.threads.list.ComposeTestScreen
import si.goat.mobile.features.threads.list.ThreadGroupsAndAttentionController
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadsLiveStatusReconciler
import si.goat.mobile.features.threads.list.ThreadsLiveWorkingGuard
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.threadGroupCards
import si.goat.mobile.features.threads.list.threadsAttentionRows
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/** What the Threads list shows for a host card, and what it says when a host refuses or does not answer. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta22ThreadListStatusAndErrorsTest {
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        HostLiveFeatureFrameBus.clearForTesting()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        HostLiveFeatureFrameBus.clearForTesting()
    }

    private fun parse(json: String): Pair<ThreadSummary, ThreadListItemMetadata> {
        val card = JSONObject(json).put("id", "thr_1").put("title", "Card").apply { if (!has("status")) put("status", "idle") }
        val summary = LiveThreadCardParser.parseThreadCard("env_1", "Studio", emptyMap(), card, NOW)!!.first
        return summary to LiveGoatCoreClientCardMetadata.parseCardMetadata("env_1", summary.id, "env_1", emptyMap(), emptyMap(), card, NOW)
    }

    /** The status after the list's own pass, and after a group or the attention strip resolves that result again. */
    private fun shown(summary: ThreadSummary, metadata: ThreadListItemMetadata): ThreadListStatus {
        val (threads, reconciled) = ThreadsLiveStatusReconciler.reconcileForProjection(listOf(summary), mapOf(summary.id to metadata), nowEpochMs = NOW)
        val status = reconciled.getValue(summary.id).status
        assertEquals("A second look changes the status", status, ThreadsLiveStatusReconciler.resolveLiveRawStatus(threads.single(), reconciled.getValue(summary.id)))
        return status
    }

    @Test
    fun theListShowsTheStatusTheCardRuleGives() {
        val cards = mapOf(
            """{"needsYou":{"kind":"usage_limit"},"openResends":1}""" to ThreadListStatus.INPUT,
            """{"needsYou":{"kind":"resend"}}""" to ThreadListStatus.INPUT,
            """{"needsYou":{"kind":"something_new"}}""" to ThreadListStatus.APPROVAL,
            """{"status":"running","activeRunId":"r","pendingSubagentRequest":"approval"}""" to ThreadListStatus.APPROVAL,
            """{"status":"running","activeRunId":"r","hasPendingApprovals":true}""" to ThreadListStatus.APPROVAL,
            """{"status":"queued","workspace":{"preparation":"failed"}}""" to ThreadListStatus.FAILED,
            """{"children":{"total":2,"running":1}}""" to ThreadListStatus.WAITING,
            """{"runtime":{"status":"failed","lastErrorClass":"usage_limit"}}""" to ThreadListStatus.LIMITED,
            """{"activeBackgroundProcesses":[{"mode":"monitor"}]}""" to ThreadListStatus.READY,
            """{"activeBackgroundProcesses":[{"mode":"completion"}]}""" to ThreadListStatus.WAITING,
            """{"status":"running","activeRunId":"r"}""" to ThreadListStatus.WORKING,
            """{}""" to ThreadListStatus.READY,
        )
        for ((json, status) in cards) parse(json).let { (summary, metadata) -> assertEquals(json, status, shown(summary, metadata)) }
    }

    @Test
    fun aRunEventStillReplacesTheStatusOfTheLastCard() {
        fun after(json: String, isRunning: Boolean) = parse(json).let { (summary, metadata) ->
            shown(LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(summary, isRunning, null, NOW + 1, NOW + 1), metadata)
        }
        assertEquals(ThreadListStatus.WORKING, after("""{}""", isRunning = true))
        assertEquals("A retry", ThreadListStatus.WORKING, after("""{"status":"queued","workspace":{"preparation":"failed"}}""", isRunning = true))
        assertEquals("An answered request", ThreadListStatus.WORKING, after("""{"status":"needs_you","needsYou":{"kind":"approval"}}""", isRunning = true))
        assertEquals(ThreadListStatus.READY, after("""{"status":"running","activeRunId":"r"}""", isRunning = false))
        assertEquals(ThreadListStatus.READY, after("""{"status":"running","activeRunId":"r","providerWait":{"state":"silent"}}""", isRunning = false))
    }

    @Test
    fun aHeldBackStaleSnapshotKeepsItsWaitingStatus() {
        val guard = ThreadsLiveWorkingGuard()
        fun pass(thread: ThreadSummary, metadata: ThreadListItemMetadata, now: Long) =
            ThreadsLiveStatusReconciler.reconcileForProjection(listOf(thread), mapOf(thread.id to metadata), guard, now).let { (threads, reconciled) ->
                ThreadsLiveStatusReconciler.resolveLiveRawStatus(threads.single(), reconciled.getValue(thread.id))
            }
        val (waiting, waitingMetadata) = parse("""{"children":{"total":1,"running":1}}""")
        val (idle, idleMetadata) = parse("""{}""")
        assertEquals(ThreadListStatus.WAITING, pass(waiting.copy(updatedEpochMs = NOW), waitingMetadata, NOW))
        assertEquals("An older snapshot", ThreadListStatus.WAITING, pass(idle.copy(updatedEpochMs = NOW - 5), idleMetadata, NOW + 1))
        assertEquals("A newer one", ThreadListStatus.READY, pass(idle.copy(updatedEpochMs = NOW + 5), idleMetadata, NOW + 2))
    }

    private fun event(id: String, sequence: Long, at: String) = JSONObject()
        .put("eventId", id).put("botId", "bot_1").put("botName", "Scout").put("threadId", "thr_$id")
        .put("kind", "failed").put("sequence", sequence).put("generation", 1).put("occurredAt", at)

    @Test
    fun laterPagesOfOldAttentionAreOldNewsToo() {
        val controller = ThreadGroupsAndAttentionController(null, "env_1", CoroutineScope(Dispatchers.Unconfined))
        fun page(vararg events: JSONObject) = controller.onHostFrame(
            JSONObject().put("type", "attention").put("subId", "s").put("events", JSONArray().apply { events.forEach(::put) }),
        )
        page(*(1L..50L).map { event("a$it", it, OLD) }.toTypedArray())
        page(event("b", 51, OLD), event("c", 52, LATER))
        page(event("d", 53, OLD))
        val rows = threadsAttentionRows(mapOf("env_1" to controller.attentionState.value), emptyList(), emptyMap())
        assertEquals("After the history an event is news, also from a machine whose clock is behind", listOf("c", "d"), rows.map { it.event.eventId })
    }

    @Test
    fun aHeldRunCountsAsRunningAndCanBeStopped() {
        val (held, heldMetadata) = parse("""{"status":"running","activeRunId":"r","blockedOnThreadWait":true}""")
        val (parked, parkedMetadata) = parse("""{"children":{"total":1,"running":1}}""")
        fun card(thread: ThreadSummary, metadata: ThreadListItemMetadata) =
            threadGroupCards(listOf(thread), mapOf(thread.id to metadata), "env_1", ThreadHostAccessSnapshot()).single()
        assertEquals(ThreadListStatus.WAITING, card(held, heldMetadata).status)
        assertTrue(card(held, heldMetadata).isRunning)
        assertTrue(card(held, heldMetadata).canForceStop)
        assertTrue("Its subagents still run", card(parked, parkedMetadata).isRunning)
        assertFalse("It has no run of its own to stop", card(parked, parkedMetadata).canForceStop)
    }

    private class GroupsClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, LiveViewHostRpc {
        override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
            base.workspace.value.copy(
                isOffline = false, isLoading = false, threads = emptyList(), bots = emptyList(),
                hosts = listOf("env_1" to "Studio", "env_2" to "Laptop").map { (id, name) ->
                    HostConnectionSummary(id = id, name = name, routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = true, isOnline = true)
                },
            ),
        )

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> =
            CoreValueResult.Failure("This phone may only read.")

        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = "$topic@$environmentId"

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    @Test
    fun aRefusedGroupChangeIsShownForAMachineWithoutGroups() {
        val client = GroupsClient()
        val model = ThreadsViewModel(coreClient = client, scope = CoroutineScope(UnconfinedTestDispatcher()))
        val navigator = GoatNavigator(
            GoatNavigationState(),
            GoatDestinationRegistry().apply {
                registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = false, lastOpenedThreadId = { null })
            },
        )
        ComposeTestScreen {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}, viewModel = model)
            }
        }.use { screen ->
            fun groups(environmentId: String, groups: JSONArray) = HostLiveFeatureFrameBus.dispatch(
                environmentId,
                JSONObject().put("type", "thread_groups").put("subId", "subscribe_thread_groups@$environmentId").put("groups", groups),
            )
            groups(
                "env_1",
                JSONArray().put(
                    JSONObject().put("groupId", "g1").put("title", "Release").put("ownerMachine", "node_1").put("createdBy", "person")
                        .put("rollbackOnEmpty", false).put("position", 0).put("revision", 1L)
                        .put("createdAt", OLD).put("updatedAt", OLD).put("members", JSONArray()),
                ),
            )
            groups("env_2", JSONArray())
            screen.settle()
            screen.awaitText("Release")
            model.groupsHub!!.machines.value.single { it.environmentId == "env_2" }.createGroup("Parser work")
            screen.settle()
            screen.awaitText("This phone may only read.")
            screen.awaitText("Laptop")
            screen.tap("Dismiss")
            assertFalse("The message stays", "This phone may only read." in screen.texts())
        }
    }

    private fun pinned(id: String) = ThreadSummary(
        id = "env_1::$id", title = "Pinned $id", projectName = "goat", environmentName = "Studio", updatedRelativeLabel = "1m",
        environmentId = "env_1", isPinned = true, updatedEpochMs = NOW,
    )

    @Test
    fun theReorderHandleItselfCarriesTheMoveActions() {
        val threads = listOf(pinned("a"), pinned("b"), pinned("c"))
        val moves = mutableListOf<Pair<Int, Int>>()
        val rows = ArrangeThreadsRows(pinned = threads, movableIds = threads.mapTo(HashSet()) { it.id })
        ComposeTestScreen {
            ArrangeThreadsList(rows, ArrangeThreadsUiState(), onMove = { from, to -> moves += from to to }, onSetPinned = { _, _ -> })
        }.use { screen ->
            val nodes = ComposeTestScreen::class.java.getDeclaredMethod("nodes").apply { isAccessible = true }
            @Suppress("UNCHECKED_CAST")
            val handle = (nodes.invoke(screen) as List<SemanticsNode>)
                .single { "Reorder Pinned b" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
            val actions = handle.config.getOrNull(SemanticsActions.CustomActions).orEmpty()
            assertEquals(listOf("Move up", "Move down"), actions.map { it.label })
            actions.forEach { it.action() }
            assertEquals(listOf(1 to 0, 1 to 2), moves)
        }
    }

    @Test
    fun aMoveThatNeedsAReadOnlyThreadsKeyIsNotHalfWritten() {
        val written = mutableListOf<String>()
        val base = PreviewGoatCoreClient()
        val client = object : ThreadsListActionsClient by base {
            override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult {
                written += threadId
                return CoreActionResult.Accepted
            }
        }
        val threads = listOf(pinned("a"), pinned("b"), pinned("c"))
        val rows = ArrangeThreadsRows(
            pinned = threads, pinOrderKeys = threads.associate { it.id to null }, movableIds = setOf("env_1::a", "env_1::c"),
        )
        val model = ArrangeThreadsModel(client, CoroutineScope(Dispatchers.Unconfined))
        model.move(rows, from = 2, to = 0)
        assertEquals(emptyList<String>(), written)
        assertTrue(model.state.value.needsReadOnlyThread)
        assertEquals(threads, model.state.value.ordered(rows.pinned))
    }

    @Test
    fun aLiveSearchFailsOnlyWhenNoComputerAnswers() = runTest {
        var laptopAnswers = false
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "search_threads" && !(laptopAnswers && rpc.environmentId == "env_2")) false to "offline"
            else true to """{"matches":[]}"""
        }
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        listOf("env_1" to "Studio", "env_2" to "Laptop").forEachIndexed { index, (id, label) ->
            bridge.emitChange(
                NativeClientChange(
                    revision = index + 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id,
                    socketId = "socket-$id", attachmentEpoch = 1L, connected = true,
                ),
            )
            bridge.emitInboundFrame(id, "socket-$id", JSONObject().put("type", "phone_hello").put("environmentId", id).put("label", label).toString())
        }
        val none = client.searchThreadMessages(listOf("env_1", "env_2"), "deploy")
        assertTrue("$none", none is CoreValueResult.Failure)
        laptopAnswers = true
        val some = client.searchThreadMessages(listOf("env_1", "env_2"), "deploy")
        assertEquals("$some", listOf("Studio"), (some as CoreValueResult.Success).value.unavailableSearchHosts)
    }

    private companion object {
        const val NOW = 1_800_000_000_000L
        const val OLD = "2020-01-01T00:00:00Z"
        const val LATER = "2199-01-01T00:00:00Z"
    }
}

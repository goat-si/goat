package si.goat.mobile

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.registerInboxDestinations
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.list.ComposeTestScreen as Screen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.SCRATCH_PROJECT_KEY
import si.goat.mobile.features.threads.list.ThreadGroupCardInfo
import si.goat.mobile.features.threads.list.ThreadGroupMemberInputSpec
import si.goat.mobile.features.threads.list.ThreadGroupsAndAttentionController
import si.goat.mobile.features.threads.list.ThreadGroupsSection
import si.goat.mobile.features.threads.list.ThreadHostAccess
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadHostRoute
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadParentRules
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadsListGroupsMountState
import si.goat.mobile.features.threads.list.ThreadsRowActionsController
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.filterNewTaskDrafts
import si.goat.mobile.features.threads.list.setThreadParentOnHost
import si.goat.mobile.features.threads.list.threadGroupCards
import si.goat.mobile.features.threads.list.threadsHiddenUnderBots
import si.goat.mobile.features.threads.list.ThreadsGroupsMount
import si.goat.mobile.features.threads.list.threadsAttentionRows
import si.goat.mobile.features.threads.list.withHostAccess
import si.goat.mobile.features.threads.list.withManualUnread
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .21 lane D: thread list groups, parent menu, delete dialog, decisions row, drafts and row action scope. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
// The app class loads preferences in the background, which can outlive a test and fail the next one.
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta21ThreadListAndDecisionsTest {
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
    }

    // ---- helpers ----

    private data class RpcCall(val environmentId: String?, val method: String, val params: JSONObject)

    /** A live-shaped client: row actions plus the host RPC seam every production wrapper implements. */
    private class LiveShapedClient(
        private val base: PreviewGoatCoreClient,
        private val reply: (RpcCall) -> CoreValueResult<String> = { CoreValueResult.Success("{}") },
    ) : GoatCoreClient by base, InboxQueueClient by base, ThreadsListClient by base,
        ThreadsListActionsClient by base, LiveViewHostRpc {
        val rpcCalls = mutableListOf<RpcCall>()
        var markUnreadCalls = 0

        /** What the live client answers whenever `list_delete_receipts` succeeds, soft delete on or off. */
        override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? = true

        override suspend fun markThreadUnread(threadId: String): CoreActionResult {
            markUnreadCalls++
            return CoreActionResult.Accepted
        }

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
            RpcCall(environmentId, method, JSONObject(params.toString())).also { rpcCalls += it }.let(reply)

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun previewRow(scope: CoroutineScope = CoroutineScope(UnconfinedTestDispatcher()), id: String = "thread-pen-relay"): ThreadListV2Entry.ThreadRow =
        ThreadsViewModel(coreClient = PreviewGoatCoreClient(), scope = scope).uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.ThreadRow>().first { it.thread.id == id }

    private fun card(vararg fields: Pair<String, Any?>): JSONObject = JSONObject()
        .put("id", "thr_1")
        .put("title", "Fix the build")
        .put("status", "idle")
        .put("latestRunCompletedAt", "2026-12-22T00:00:00Z")
        .apply { fields.forEach { (key, value) -> put(key, value ?: JSONObject.NULL) } }

    private fun metadata(card: JSONObject, cardEnv: String = "env_1"): ThreadListItemMetadata =
        LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env_1", scopedId = "$cardEnv::thr_1", cardEnvId = cardEnv,
            projectNames = emptyMap(), projectRootsById = emptyMap(), obj = card, nowMs = 1_800_000_000_000L,
        )

    private fun needsYou(kind: String) = JSONObject().put("kind", kind).put("summary", "s")

    private fun composeTexts(content: @Composable () -> Unit): List<String> = Screen(content).use { it.texts() }

    private fun groupJson(id: String, vararg members: Pair<String, String>, createdBy: String = "person", revision: Long = 1L) =
        JSONObject()
            .put("groupId", id)
            .put("title", "Group $id")
            .put("ownerMachine", "node_hub")
            .put("createdBy", createdBy)
            .put("rollbackOnEmpty", false)
            .put("position", 0)
            .put("revision", revision)
            .put("createdAt", "2026-12-22T00:00:00Z")
            .put("updatedAt", "2026-12-22T00:00:00Z")
            .put(
                "members",
                JSONArray().apply {
                    members.forEach { (machine, thread) ->
                        put(JSONObject().put("machineId", machine).put("threadId", thread).put("role", "member"))
                    }
                },
            )

    private fun groupsFrame(vararg groups: JSONObject) = JSONObject()
        .put("type", "thread_groups")
        .put("subId", "s1")
        .put("groups", JSONArray().apply { groups.forEach(::put) })

    // ---- A-4: thread groups ----

    @Test
    fun groupMembersMatchHostScopedCardsByWireThreadId() = runTest {
        val controller = ThreadGroupsAndAttentionController(LiveShapedClient(PreviewGoatCoreClient()), "env_1", this)
        controller.onHostFrame(groupsFrame(groupJson("g1", "node_hub" to "thr_1")))
        val texts = composeTexts {
            ThreadGroupsSection(
                state = controller.groupsState.value,
                cards = listOf(ThreadGroupCardInfo("env_1::thr_1", "env_1", "Fix the build", ThreadListStatus.WORKING)),
                onOpenThread = {}, onToggleCollapse = {}, onToggleBoard = {}, onCreateGroup = {},
                onRenameGroup = { _, _, _ -> }, onMoveGroup = { _, _ -> }, onDeleteGroup = { _, _ -> },
                onForceStop = { _, _, _ -> },
            )
        }
        assertTrue("Member must show its thread title, got $texts", texts.any { it == "Fix the build" })
        assertFalse(texts.any { it == "Untitled thread" })
    }

    // ---- P1-54: delete dialog ----

    @Test
    fun deleteDialogNeverPromisesRecoveryTheHostHasNotConfirmed() = runTest(UnconfinedTestDispatcher()) {
        val controller = ThreadsRowActionsController(LiveShapedClient(PreviewGoatCoreClient()), backgroundScope) { 0L }
        controller.performAction(ThreadRowAction.Delete, previewRow(backgroundScope), null)
        val message = controller.state.value.deleteDialog?.message
        assertNotNull(message)
        assertFalse("Unconfirmed recovery was promised: $message", message!!.contains("You can restore it"))
    }

    // ---- P1-82: decisions row ----

    @Test
    fun threadsScreenShowsDecisionsWaitingRow() {
        threadsScreen(PreviewGoatCoreClient()).use {
            it.awaitText("decisions waiting")
            it.awaitText("Pen relay")
            assertEquals(1, it.texts().count { text -> text.endsWith("decisions waiting") })
        }
    }

    // ---- P2-75: mark unread ----

    @Test
    fun markUnreadIsOfferedOnlyForAFinishedReadThread() {
        assertTrue(metadata(card()).canMarkUnread)
        assertFalse(metadata(card("unread" to true)).canMarkUnread)
        assertFalse("never ran", metadata(card("latestRunCompletedAt" to null)).canMarkUnread)
        assertFalse("running", metadata(card("status" to "running", "activeRunId" to "run_1")).canMarkUnread)
    }

    @Test
    fun markUnreadNeverSendsTheHostAReadMarkThatOnlyMovesForward() = runTest(UnconfinedTestDispatcher()) {
        val client = LiveShapedClient(PreviewGoatCoreClient())
        ThreadsRowActionsController(client, backgroundScope) { 0L }
            .performAction(ThreadRowAction.MarkUnread, previewRow(backgroundScope), null)
        assertEquals(0, client.markUnreadCalls)
        assertTrue(client.rpcCalls.isEmpty())
    }

    // ---- P2-76: snooze eligibility ----

    @Test
    fun snoozeIsWithheldWhileARequestOrQueuedStartWouldWakeTheThread() {
        for (kind in listOf("approval", "secret", "handoff", "signin")) {
            assertFalse(kind, metadata(card("status" to "needs_you", "needsYou" to needsYou(kind))).canSnooze)
        }
        assertFalse("queued", metadata(card("status" to "queued")).canSnooze)
        for (kind in listOf("question", "decision", "resend", "usage_limit")) {
            assertTrue(kind, metadata(card("status" to "needs_you", "needsYou" to needsYou(kind))).canSnooze)
        }
        assertTrue(metadata(card()).canSnooze)
        assertTrue(metadata(card("status" to "running", "activeRunId" to "run_1")).canSnooze)
    }

    // ---- tapping through the real composables ----

    private fun threadsScreen(client: GoatCoreClient): Screen {
        val registry = GoatDestinationRegistry().apply { registerInboxDestinations(client) }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        return Screen {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {})
            }
        }
    }

    private fun orchestrationInputs(client: LiveShapedClient): List<Pair<String, JSONObject>> =
        client.rpcCalls.filter { it.method == "orchestration_change" }.map {
            val request = it.params.getJSONObject("request")
            request.getString("op") to request.getJSONObject("input")
        }

    private fun liveMount(controller: ThreadGroupsAndAttentionController, cards: List<ThreadGroupCardInfo>, canEdit: Boolean = true, onOpen: (String, String) -> Unit = { _, _ -> }): @Composable () -> Unit = {
        val groups by controller.groupsState.collectAsState()
        val attention by controller.attentionState.collectAsState()
        val threads = cards.map { summary(it.threadId, it.machineId.orEmpty()).copy(title = it.title.orEmpty(), threadStatus = it.status) }
        val mount = ThreadsGroupsMount(
            machines = listOf(ThreadsListGroupsMountState(controller, groups, attention, cards, canEdit, environmentId = "env_1")),
            attention = threadsAttentionRows(mapOf("env_1" to attention), threads, emptyMap()),
        )
        LazyColumn { with(mount) { header(onOpen) } }
    }

    @Test
    fun tappingCreateGroupSendsTheFirstGroupToTheHost() {
        val client = LiveShapedClient(PreviewGoatCoreClient()) {
            CoreValueResult.Success(JSONObject().put("threadGroup", groupJson("g1")).toString())
        }
        val controller = ThreadGroupsAndAttentionController(client, "env_1", CoroutineScope(Dispatchers.Unconfined))
        controller.onHostFrame(groupsFrame())
        Screen(liveMount(controller, emptyList())).use { screen ->
            screen.tap("Create group")
            screen.type("Release train")
            screen.tap("Create")
            val (op, input) = orchestrationInputs(client).single()
            assertEquals("create_group", op)
            assertEquals("Release train", input.getString("title"))
            screen.awaitText("Group g1")
            assertFalse("The entry leaves once a group exists", screen.texts().contains("Create group"))
        }
    }

    @Test
    fun createGroupStaysHiddenUntilTheHostSendsItsGroupsAndForAReadOnlyPhone() = runTest {
        val controller = ThreadGroupsAndAttentionController(LiveShapedClient(PreviewGoatCoreClient()), "env_1", this)
        assertFalse(composeTexts(liveMount(controller, emptyList())).contains("Create group"))
        controller.onHostFrame(groupsFrame())
        assertTrue(composeTexts(liveMount(controller, emptyList())).contains("Create group"))
        assertFalse(composeTexts(liveMount(controller, emptyList(), canEdit = false)).contains("Create group"))
    }

    // ---- P2-101: group members ----

    @Test
    fun groupMenuAddsAndRemovesMembersWithTheHostsIds() {
        val client = LiveShapedClient(PreviewGoatCoreClient()) {
            CoreValueResult.Success(JSONObject().put("threadGroup", groupJson("g1", "node_hub" to "thr_1", revision = 2L)).toString())
        }
        val controller = ThreadGroupsAndAttentionController(client, "env_1", CoroutineScope(Dispatchers.Unconfined))
        controller.onHostFrame(groupsFrame(groupJson("g1", "node_hub" to "thr_1")))
        val cards = listOf(
            ThreadGroupCardInfo("env_1::thr_1", "env_1", "Fix the build", ThreadListStatus.READY, canJoinGroup = true),
            ThreadGroupCardInfo("env_2::thr_2", "env_2", "Remote review", ThreadListStatus.READY, wireMachineId = "node_2", canJoinGroup = true),
            ThreadGroupCardInfo("env_3::thr_3", "env_3", "Another hub", ThreadListStatus.READY),
        )
        Screen(liveMount(controller, cards)).use { screen ->
            screen.tap("Group actions")
            screen.tap("Add thread…")
            assertFalse("A thread this host cannot reach is not offered", screen.texts().contains("Another hub"))
            screen.tap("Remote review")
            val (addOp, add) = orchestrationInputs(client).single()
            assertEquals("update_group", addOp)
            assertEquals(1L, add.getLong("expectedRevision"))
            val added = add.getJSONArray("addMembers").getJSONObject(0)
            assertEquals("thr_2", added.getString("threadId"))
            assertEquals("node_2", added.getString("machineId"))

            screen.tap("Group actions")
            screen.tap("Remove thread…")
            screen.tap("Fix the build")
            val remove = orchestrationInputs(client).last().second
            assertEquals(2L, remove.getLong("expectedRevision"))
            assertEquals("thr_1", remove.getJSONArray("removeMembers").getJSONObject(0).getString("threadId"))
        }
    }

    @Test
    fun addingAThreadTakesItOutOfOtherGroupsAPersonMade() = runTest {
        val client = LiveShapedClient(PreviewGoatCoreClient())
        val controller = ThreadGroupsAndAttentionController(client, "env_1", this)
        controller.onHostFrame(
            groupsFrame(
                groupJson("target"),
                groupJson("mine", "node_hub" to "thr_1", revision = 5L),
                groupJson("spawned", "node_hub" to "thr_1", createdBy = "agent"),
                groupJson("elsewhere", "node_9" to "thr_1"),
            ),
        )
        controller.addMember("target", ThreadGroupMemberInputSpec("env_1::thr_1"), 1L)
        advanceUntilIdle()
        val inputs = orchestrationInputs(client).map { it.second }
        assertEquals(listOf("target", "mine"), inputs.map { it.getString("groupId") })
        assertEquals(5L, inputs[1].getLong("expectedRevision"))
        assertEquals("thr_1", inputs[1].getJSONArray("removeMembers").getJSONObject(0).getString("threadId"))
    }

    @Test
    fun aFailedAddLeavesTheThreadInItsOldGroup() = runTest {
        val client = LiveShapedClient(PreviewGoatCoreClient()) { CoreValueResult.Failure("revision_conflict") }
        val controller = ThreadGroupsAndAttentionController(client, "env_1", this)
        controller.onHostFrame(groupsFrame(groupJson("target"), groupJson("mine", "node_hub" to "thr_1")))
        controller.addMember("target", ThreadGroupMemberInputSpec("env_1::thr_1"), 1L)
        advanceUntilIdle()
        assertEquals(1, orchestrationInputs(client).size)
        assertEquals("revision_conflict", controller.groupsState.value.errorMessage)
    }

    @Test
    fun onlyThreadsTheGroupsHostCanReachMayJoin() {
        val threads = listOf(summary("env_1::a", "env_1"), summary("env_2::b", "env_2"), summary("env_3::c", "env_3"))
        val routes = mapOf(
            "env_2" to listOf(ThreadHostRoute("env_1", "node_2", "Laptop"), ThreadHostRoute("env_9", "node_2b", "Laptop")),
            "env_3" to listOf(ThreadHostRoute("env_9", "node_3", "Other")),
        )
        val cards = threadGroupCards(threads, emptyMap(), "env_1", ThreadHostAccessSnapshot(routes = routes))
        assertEquals(listOf(true, true, false), cards.map { it.canJoinGroup })
        assertEquals(listOf(null, "node_2", null), cards.map { it.wireMachineId })
    }

    // ---- host facts from real inbound frames ----

    private fun runtimeWithSocket(bridge: FakeNativeClientBridge): LiveGoatCoreClientRuntime {
        val hub = PersistedPairedHost(
            environmentId = "env-hub", label = "Studio Hub", nodeId = "node-hub", remoteNoisePubB64 = "pk-hub",
            deviceId = "dev-1", relays = emptyList(), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = bridge,
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(
                    connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = "Studio Hub", accountInitial = "G",
                    needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
                ),
            ),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == hub.environmentId) hub else null }, allHostsProvider = { listOf(hub) },
            ioDispatcher = Dispatchers.Unconfined, clockMs = { 50_000L },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        return runtime
    }

    private fun access(environmentId: String) = ThreadHostAccessStore.snapshot.value.accessFor(environmentId)

    @Test
    fun inboundHelloAndStatusFramesReachTheThreadList() {
        val bridge = FakeNativeClientBridge()
        runtimeWithSocket(bridge)
        fun send(json: String) = bridge.emitInboundFrame("env-hub", "sock-1", json)

        send("""{"type":"phone_hello","environmentId":"env-hub"}""")
        assertEquals("A hello without scopes is an older pairing", ThreadHostAccess(canOperate = true), access("env-hub"))
        send("""{"type":"host_status","subId":"s","softDeleteReceipts":false,"remoteThreadCommands":true}""")
        assertEquals(ThreadHostAccess(true, softDeleteReceipts = false, remoteThreadCommands = true), access("env-hub"))
        send("""{"type":"host_status","subId":"s"}""")
        assertEquals("An older host says neither", ThreadHostAccess(true, null, false), access("env-hub"))
        send("""{"type":"phone_hello","environmentId":"env-hub","scopes":["orchestration:read"]}""")
        assertEquals(ThreadHostAccess(canOperate = false), access("env-hub"))
        send("""{"type":"phone_hello","environmentId":"env-hub","scopes":["orchestration:read","orchestration:operate"]}""")
        assertEquals(true, access("env-hub")?.canOperate)
        send("""{"type":"host_status","subId":"s","machine":{"nodeId":"n2","name":"Other"},"softDeleteReceipts":true}""")
        assertNull("Another machine's status is not this host's", access("env-hub")?.softDeleteReceipts)
    }

    private fun deleteMessage(metadata: ThreadListItemMetadata? = null): String {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val controller = ThreadsRowActionsController(LiveShapedClient(PreviewGoatCoreClient()), scope) { 0L }
        controller.performAction(ThreadRowAction.Delete, previewRow(), metadata)
        return controller.state.value.deleteDialog!!.message
    }

    private fun status(environmentId: String, vararg fields: Pair<String, Any>) = ThreadHostAccessStore.acceptFrame(
        environmentId, JSONObject().put("type", "host_status").apply { fields.forEach { (k, v) -> put(k, v) } },
    )

    private fun hello(environmentId: String, vararg scopes: String) = ThreadHostAccessStore.acceptFrame(
        environmentId, JSONObject().put("type", "phone_hello").put("scopes", JSONArray(scopes.toList())),
    )

    @Test
    fun deleteDialogSaysWhatTheHostReported() {
        val environmentId = previewRow().thread.environmentId
        hello(environmentId, "orchestration:operate")
        assertTrue(deleteMessage().contains("may be deleted permanently"))
        status(environmentId, "softDeleteReceipts" to true)
        assertTrue(deleteMessage().contains("You can restore it for 7 days"))
        status(environmentId, "softDeleteReceipts" to false)
        val permanent = deleteMessage()
        assertTrue(permanent, permanent.endsWith("are deleted permanently."))
        assertFalse(permanent.contains("7 days"))
        val remote = deleteMessage(ThreadListItemMetadata("t", environmentId, isRemoteMachine = true, remoteMachineName = "Laptop"))
        assertTrue(remote.contains("Only Laptop can restore it"))
    }

    // ---- P2-76: operate scope and remote commands ----

    private fun menuIds(metadata: ThreadListItemMetadata, canSetParent: Boolean = true): List<String> {
        val row = previewRow().copy(variant = ThreadListV2RowVariant.CARD, isUnread = false)
        return ThreadRowActionResolver.resolveMenu(
            ThreadRowActionContext(row, metadata, ThreadListActionCall.entries.toSet(), canSetParent = canSetParent),
        ).map { it.id }
    }

    @Test
    fun rowActionsFollowTheOperateScope() {
        val parsed = metadata(card())
        assertEquals("Before the host answers only settle and snooze are offered", listOf("settle", "snooze"), menuIds(parsed.withHostAccess(access("env_1"))))
        hello("env_1", "orchestration:read")
        assertTrue(menuIds(parsed.withHostAccess(access("env_1"))).isEmpty())
        hello("env_1", "orchestration:operate")
        val allowed = menuIds(parsed.withHostAccess(access("env_1")))
        assertTrue("$allowed", allowed.containsAll(listOf("settle", "snooze", "rename", "mark-unread", "move-under-thread", "delete")))
    }

    @Test
    fun remoteRowsOfferForwardedActionsOnlyWhenTheRelayingHostForwardsThem() {
        val remote = metadata(card("machine" to JSONObject().put("nodeId", "node_2").put("name", "Laptop")), cardEnv = "env_2")
        assertEquals(listOf(ThreadHostRoute("env_1", "node_2", "Laptop")), ThreadHostAccessStore.snapshot.value.routes["env_2"])
        hello("env_1", "orchestration:operate")
        status("env_1")
        assertEquals(listOf("copy-thread", "copy-thread-id"), menuIds(remote.withHostAccess(access("env_2"))))
        status("env_1", "remoteThreadCommands" to true)
        val forwarded = menuIds(remote.withHostAccess(access("env_2")))
        assertTrue("$forwarded", forwarded.containsAll(listOf("pin", "settle", "snooze", "rename", "move-under-thread")))
        val waiting = metadata(
            card(
                "machine" to JSONObject().put("nodeId", "node_2").put("name", "Laptop"),
                "status" to "needs_you", "needsYou" to needsYou("approval"),
            ),
            cardEnv = "env_2",
        )
        assertFalse(menuIds(waiting.withHostAccess(access("env_2"))).contains("snooze"))
    }

    @Test
    fun rowsWithoutAHostConnectionKeepTheirOwnValues() {
        val preview = ThreadListItemMetadata("t", "env_1", remoteThreadCommandsSupported = true)
        assertEquals(preview, preview.withHostAccess(null))
    }

    @Test
    fun anActionTakenAfterTheHostRefusedIsStopped() = runTest(UnconfinedTestDispatcher()) {
        val client = LiveShapedClient(PreviewGoatCoreClient())
        val controller = ThreadsRowActionsController(client, backgroundScope) { 0L }
        val row = previewRow(backgroundScope)
        hello(row.thread.environmentId, "orchestration:read")
        controller.performAction(ThreadRowAction.Delete, row, metadata(card()))
        assertNull(controller.state.value.deleteDialog)
        assertEquals("This connection cannot change threads.", controller.state.value.alert?.message)
        controller.dismissAlert()
        hello(row.thread.environmentId, "orchestration:operate")
        val waiting = ThreadListItemMetadata("t", row.thread.environmentId, canSnooze = false, status = ThreadListStatus.APPROVAL)
        controller.performAction(ThreadRowAction.Snooze(10_000L), row, waiting)
        assertTrue(controller.state.value.alert!!.message.startsWith("This thread is waiting on you."))
    }

    // ---- P2-75: marks on this phone ----

    @Test
    fun aManualUnreadMarkShowsPersistsAndEndsWhenTheThreadIsRead() = runTest(UnconfinedTestDispatcher()) {
        val row = previewRow(backgroundScope).copy(isUnread = false, variant = ThreadListV2RowVariant.CARD, timeLabel = "5m")
        val id = row.thread.id
        val context = ApplicationProvider.getApplicationContext<android.app.Application>()
        ManualUnreadThreads.attach(context)
        ThreadsRowActionsController(LiveShapedClient(PreviewGoatCoreClient()), backgroundScope) { 1_000L }
            .performAction(ThreadRowAction.MarkUnread, row, null)
        val marked = row.withManualUnread(ManualUnreadThreads.marks.value)
        assertTrue(marked.isUnread)
        assertEquals("", marked.timeLabel)
        val stored = context.getSharedPreferences("goat2_manual_unread_threads", android.content.Context.MODE_PRIVATE).getString("threads", null)
        assertEquals(1_000L, JSONObject(stored!!).getLong(id))

        ManualUnreadThreads.dropRead(mapOf(id to ThreadListItemMetadata(id, "e", lastVisitedAtEpochMs = 900L)))
        assertTrue("A visit before the mark does not end it", id in ManualUnreadThreads.marks.value)
        ManualUnreadThreads.dropRead(mapOf(id to ThreadListItemMetadata(id, "e", lastVisitedAtEpochMs = 1_001L)))
        assertFalse(id in ManualUnreadThreads.marks.value)
        assertFalse(row.withManualUnread(ManualUnreadThreads.marks.value).isUnread)
    }

    // ---- A-10: parent menu ----

    private fun summary(id: String, environmentId: String = "env_1", updated: Long = 0L) = ThreadSummary(
        id = id, title = "Thread $id", projectName = "goat", environmentName = environmentId, updatedRelativeLabel = "1m",
        environmentId = environmentId, updatedEpochMs = updated,
    )

    private fun child(id: String, parent: String, environmentId: String = "env_1") =
        ThreadListItemMetadata(id, environmentId, launchedByThreadId = parent, launchedByEnvironmentId = environmentId)

    @Test
    fun aThreadMovesOnlyUnderRowsOfItsMachineThatAreNotItsOwnDescendants() {
        val threads = listOf(
            summary("env_1::a"), summary("env_1::b", updated = 1L), summary("env_1::c", updated = 2L), summary("env_1::free", updated = 3L),
            summary("env_2::far", "env_2"), summary("env_1::worker"), summary("env_1::side"), summary("env_1::orphan"),
        )
        val metadata = mapOf(
            "env_1::b" to child("env_1::b", "a"),
            "env_1::c" to child("env_1::c", "b"),
            "env_1::worker" to ThreadListItemMetadata("env_1::worker", "env_1", directParentThreadId = "a"),
            "env_1::side" to ThreadListItemMetadata("env_1::side", "env_1", isSideChat = true),
            "env_1::orphan" to child("env_1::orphan", "not-loaded"),
        )
        val rules = ThreadParentRules(threads, metadata)
        assertEquals(listOf("env_1::free"), rules.candidatesFor(threads[0]).map { it.id })
        assertEquals(listOf("env_1::free", "env_1::b", "env_1::a"), rules.candidatesFor(threads[2]).map { it.id })
        assertTrue(rules.candidatesFor(threads[5]).isEmpty())
        val loop = mapOf("env_1::a" to child("env_1::a", "b"), "env_1::b" to child("env_1::b", "a"))
        assertFalse(ThreadParentRules(threads, loop).canNest(threads[3], threads[0]))
    }

    @Test
    fun moveToTopLevelIsOfferedOnlyUnderAParent() {
        val operate = ThreadHostAccess(canOperate = true)
        val top = metadata(card()).withHostAccess(operate)
        assertTrue(menuIds(top).contains("move-under-thread"))
        assertFalse(menuIds(top).contains("unparent"))
        assertTrue(menuIds(metadata(card("organizedParentThreadId" to "thr_0")).withHostAccess(operate)).contains("unparent"))
        assertFalse(menuIds(top, canSetParent = false).contains("move-under-thread"))
    }

    @Test
    fun setParentSendsRawIdsAndNamesARelayedMachine() = runTest {
        val client = LiveShapedClient(PreviewGoatCoreClient())
        val snapshot = { ThreadHostAccessStore.snapshot.value }
        assertEquals(CoreActionResult.Accepted, setThreadParentOnHost(client, summary("env_1::thr_1"), "env_1::thr_0", snapshot()))
        client.rpcCalls.single().let {
            assertEquals("env_1", it.environmentId)
            assertEquals("set_thread_parent", it.method)
            assertEquals("thr_1", it.params.getString("threadId"))
            assertEquals("thr_0", it.params.getString("parentThreadId"))
            assertFalse(it.params.has("machine"))
        }
        ThreadHostAccessStore.recordRoute("env_2", ThreadHostRoute("env_1", "node_2", "Laptop"))
        setThreadParentOnHost(client, summary("env_2::thr_2", "env_2"), null, snapshot())
        client.rpcCalls.last().let {
            assertEquals("env_1", it.environmentId)
            assertTrue(it.params.has("parentThreadId") && it.params.isNull("parentThreadId"))
            assertEquals("node_2", it.params.getJSONObject("machine").getString("nodeId"))
        }
    }

    @Test
    fun setParentFallsBackToTheRelayWhenTheMachinesOwnConnectionIsDown() = runTest {
        ThreadHostAccessStore.recordRoute("env_2", ThreadHostRoute("env_1", "node_2", "Laptop"))
        hello("env_2", "orchestration:operate")
        val client = LiveShapedClient(PreviewGoatCoreClient()) {
            if (it.environmentId == "env_2") CoreValueResult.Failure("Host is not connected.", isUnavailable = true) else CoreValueResult.Success("{}")
        }
        val result = setThreadParentOnHost(client, summary("env_2::thr_2", "env_2"), null, ThreadHostAccessStore.snapshot.value)
        assertEquals(CoreActionResult.Accepted, result)
        assertEquals(listOf("env_2", "env_1"), client.rpcCalls.map { it.environmentId })
        assertFalse(client.rpcCalls.first().params.has("machine"))
    }

    @Test
    fun theRowMenuMovesAThreadUnderThePickedOne() {
        val base = PreviewGoatCoreClient()
        val client = LiveShapedClient(base)
        runBlocking { base.loadMoreThreads() }
        val rules = ThreadParentRules(base.workspace.value.threads, base.threadsListMetadata.value)
        val (row, target) = ThreadsViewModel(base, CoroutineScope(UnconfinedTestDispatcher())).uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .firstNotNullOf { row -> rules.candidatesFor(row.thread).firstOrNull()?.let { row to it } }
        threadsScreen(client).use { screen ->
            screen.awaitText(row.thread.title)
            screen.longPress(row.thread.title)
            screen.tap("Move under thread…")
            screen.type(target.title)
            screen.tap(target.title)
            val call = client.rpcCalls.single { it.method == "set_thread_parent" }
            assertEquals(row.thread.id, call.params.getString("threadId"))
            assertEquals(target.id, call.params.getString("parentThreadId"))
        }
    }

    // ---- P2-73: drafts follow the list filters ----

    @Test
    fun newTaskDraftsFollowMachineProjectAndSearch() {
        val catalog = NewTaskCatalog(
            attached = true,
            projects = listOf(
                NewTaskProject("env_1", "p1", "goat", "/home/me/goat"),
                NewTaskProject("env_2", "p2", "goat", "/srv/goat"),
                NewTaskProject("env_1", "p3", "site", "/home/me/site"),
                NewTaskProject("env_1", "p4", "No project", "~", isScratch = true),
            ),
        )
        fun draft(id: String, environmentId: String, projectId: String, text: String) =
            NewTaskDraftState(requestId = id, project = NewTaskProjectRef(environmentId, projectId), text = text)
        val drafts = listOf(
            draft("a", "env_1", "p1", "Fix the Build"),
            draft("b", "env_2", "p2", "Write docs"),
            draft("c", "env_1", "p3", "Fix the footer"),
            draft("d", "env_1", "p4", "Ask a question"),
            NewTaskDraftState(requestId = "e", text = "Fix without a project"),
        )
        fun ids(machine: String? = null, project: String? = null, query: String = "") =
            filterNewTaskDrafts(drafts, catalog, machine, project, query).map { it.requestId }
        assertEquals(listOf("a", "b", "c", "d", "e"), ids())
        assertEquals(listOf("a", "c", "d"), ids(machine = "env_1"))
        assertEquals("One project on two machines", listOf("a", "b"), ids(project = "goat"))
        assertEquals(listOf("d"), ids(project = SCRATCH_PROJECT_KEY))
        assertEquals(listOf("a", "c", "e"), ids(query = "  fix "))
        assertEquals(listOf("c"), ids(machine = "env_1", project = "site", query = "FIX"))
    }

    // ---- review round 1 ----

    @Test
    fun threadsHiddenWithABotAreNotOfferedAsParentOrGroupMember() {
        val threads = listOf(summary("env_1::a"), summary("env_1::b"), summary("env_1::bot"), summary("env_1::under-bot"), summary("env_1::session"))
        val metadata = mapOf(
            "env_1::bot" to ThreadListItemMetadata("env_1::bot", "env_1", isBotSession = true),
            "env_1::under-bot" to child("env_1::under-bot", "bot").copy(launchedByKind = "launch", rawLaunchedByThreadId = "bot"),
        )
        val bot = PreviewGoatCoreClient().workspace.value.bots.first().copy(rosterEnvironmentId = "env_1", sessionThreadId = "session")
        assertEquals(listOf("env_1::b"), ThreadParentRules(threads, metadata, listOf(bot)).candidatesFor(threads[0]).map { it.id })
        val hidden = threadsHiddenUnderBots(threads, metadata, listOf(bot))
        val cards = threadGroupCards(threads, metadata, "env_1", ThreadHostAccessSnapshot(), hidden)
        assertEquals(listOf("env_1::a", "env_1::b"), cards.filter { it.canJoinGroup }.map { it.threadId })
        assertEquals("A hidden thread already in a group keeps its card", 5, cards.size)
    }

    @Test
    fun aThreadDoesNotMoveUnderOneItLaunchedEvenWhenTheListShowsThatAtTheTop() {
        val threads = listOf(summary("env_1::a"), summary("env_1::promoted"))
        val launched = ThreadListItemMetadata("env_1::promoted", "env_1", launchedByKind = "promotion", rawLaunchedByThreadId = "a")
        assertFalse(ThreadParentRules(threads, mapOf(launched.threadId to launched)).canNest(threads[0], threads[1]))
        val detached = launched.copy(launchedByDetached = true)
        assertTrue(ThreadParentRules(threads, mapOf(detached.threadId to detached)).canNest(threads[0], threads[1]))
    }

    @Test
    fun openingAThreadScreenFromAnywhereClearsItsMark() {
        val context = ApplicationProvider.getApplicationContext<android.app.Application>()
        val stored = JSONObject().put("env_1::thr_1", 1_000L).put("env_2::thr_1", 1_000L).toString()
        context.getSharedPreferences("goat2_manual_unread_threads", android.content.Context.MODE_PRIVATE)
            .edit().putString("threads", stored).commit()
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = false, lastOpenedThreadId = { null })
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        // A notification names the thread by the host's own id, and the list has not loaded the marks yet.
        fun draw(threadId: String, entryStore: ViewModelStore): Set<String> {
            val owner = object : ViewModelStoreOwner { override val viewModelStore = entryStore }
            val route = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env_1", threadId)))
            return Screen {
                CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalViewModelStoreOwner provides owner) { registry.Content(route) }
            }.use { ManualUnreadThreads.marks.value.keys }
        }
        val entry = ViewModelStore()
        assertEquals("The same id on another machine keeps its mark", setOf("env_2::thr_1"), draw("thr_1", entry))
        ManualUnreadThreads.mark("env_1::thr_1", 2_000L)
        assertTrue("Rotation draws the open thread again and keeps a new mark", "env_1::thr_1" in draw("thr_1", entry))
        draw("thr_2", entry)
        assertFalse("Coming back from another thread opens it again", "env_1::thr_1" in draw("thr_1", entry))
        ManualUnreadThreads.mark("env_1::thr_1", 3_000L)
        assertFalse("A new entry opens it", "env_1::thr_1" in draw("thr_1", ViewModelStore()))
    }

    @Test
    fun theAttentionStripOpensTheThreadByThePhonesId() {
        val controller = ThreadGroupsAndAttentionController(LiveShapedClient(PreviewGoatCoreClient()), "env_1", CoroutineScope(Dispatchers.Unconfined))
        val event = JSONObject().put("eventId", "ev_1").put("botId", "bot_1").put("botName", "Scout").put("threadId", "thr_1")
            .put("kind", "needs_input").put("sequence", 1L).put("occurredAt", "2199-01-01T00:00:00Z")
        controller.onHostFrame(JSONObject().put("type", "attention").put("subId", "s2").put("events", JSONArray().put(event)))
        val cards = listOf(ThreadGroupCardInfo("env_2::thr_1", "env_2", "Other", ThreadListStatus.READY), ThreadGroupCardInfo("env_1::thr_1", "env_1", "Mine", ThreadListStatus.READY))
        val opened = mutableListOf<Pair<String, String>>()
        Screen(liveMount(controller, cards) { environmentId, threadId -> opened += environmentId to threadId }).use { it.tap("Scout") }
        assertEquals(listOf("env_1" to "env_1::thr_1"), opened)
    }

    @Test
    fun aReadOnlyPhoneIsNotOfferedGroupMemberChanges() {
        val controller = ThreadGroupsAndAttentionController(LiveShapedClient(PreviewGoatCoreClient()), "env_1", CoroutineScope(Dispatchers.Unconfined))
        controller.onHostFrame(groupsFrame(groupJson("g1")))
        Screen(liveMount(controller, emptyList(), canEdit = false)).use { screen ->
            screen.tap("Group actions")
            assertFalse(screen.texts().any { it == "Add thread…" || it == "Remove thread…" })
        }
    }

    @Test
    fun twoHubsThatRelayOneMachineKeepTheirOwnRoutes() = runTest {
        val viaHub1 = ThreadHostRoute("env_1", "node_2", "Laptop")
        val viaHub2 = ThreadHostRoute("env_9", "node_2", "Laptop")
        ThreadHostAccessStore.recordRoute("env_2", viaHub1)
        ThreadHostAccessStore.recordRoute("env_2", viaHub2)
        ThreadHostAccessStore.recordRoute("env_2", viaHub1)
        val snapshot = { ThreadHostAccessStore.snapshot.value }
        assertEquals(viaHub1, snapshot().routeThrough("env_1", "env_2"))
        assertEquals(viaHub2, snapshot().routeThrough("env_9", "env_2"))

        hello("env_9", "orchestration:read")
        hello("env_1", "orchestration:operate")
        status("env_1", "remoteThreadCommands" to true)
        assertEquals("The hub that may change threads decides", ThreadHostAccess(true, null, true), access("env_2"))

        hello("env_9", "orchestration:operate")
        val client = LiveShapedClient(PreviewGoatCoreClient()) {
            if (it.environmentId == "env_1") CoreValueResult.Failure("Host is not connected.", isUnavailable = true) else CoreValueResult.Success("{}")
        }
        assertEquals(CoreActionResult.Accepted, setThreadParentOnHost(client, summary("env_2::thr_2", "env_2"), null, snapshot()))
        assertEquals(listOf("env_1", "env_9"), client.rpcCalls.map { it.environmentId })
    }
}

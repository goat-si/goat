package si.goat.mobile

import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.threads.RequestAnswer
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.FeedReadReceiptRow
import si.goat.mobile.core.rpc.FeedRowDeliveryState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveHostRpcSessionCoordinator
import si.goat.mobile.core.rpc.LiveRequestWire
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeRpcOutboundFrame
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.core.rpc.ReplayedHostSubscription
import si.goat.mobile.core.rpc.RustRpcFfiAdapter
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveWireAndroid5Test {

    @After
    fun tearDown() {
        MobileWireFfi.resetTestAdapter()
    }

    private fun testWorkspace(hosts: List<HostConnectionSummary> = emptyList()): WorkspaceSnapshot =
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected(
                environmentId = "env-1",
                environmentName = "Mac Studio",
                transportLabel = "Pen Relay",
            ),
            activeEnvironmentName = "Mac Studio",
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )

    // -------------------------------------------------------------------------
    // 1. RS-6: HostRpcClientHandle maxPendingPerEnv=128, Revocation & Replay
    // -------------------------------------------------------------------------

    @Test
    fun rs6_defaultMaxPendingPerEnvIs128_andEnforcesFairPerEnvironmentQuota() {
        assertEquals(128, LiveHostRpcSessionCoordinator.DEFAULT_MAX_PENDING_PER_ENV)

        val coord = LiveHostRpcSessionCoordinator(maxPendingPerEnv = 2)
        coord.attachSocket("env-a", "sock-a1")
        coord.attachSocket("env-b", "sock-b1")

        val t1 = coord.tryAcquirePendingQuota("env-a")
        val t2 = coord.tryAcquirePendingQuota("env-a")
        val t3 = coord.tryAcquirePendingQuota("env-a")
        assertNotNull(t1)
        assertNotNull(t2)
        assertNull("3rd concurrent RPC on env-a must be rejected at maxPendingPerEnv=2", t3)

        // Fair per-env quota: env-b must remain completely unblocked while env-a is saturated.
        val b1 = coord.tryAcquirePendingQuota("env-b")
        assertNotNull("env-b must remain unblocked when env-a hits quota", b1)

        // Releasing a slot on env-a allows the next request.
        coord.releasePendingQuota("env-a", t1!!)
        val t4 = coord.tryAcquirePendingQuota("env-a")
        assertNotNull(t4)
    }

    @Test
    fun rs6_revocation4401LatchesAndBlocksAttachAndReplayUntilExplicitClear() {
        val coord = LiveHostRpcSessionCoordinator(maxPendingPerEnv = 128)
        val epoch1 = coord.attachSocket("env-rev", "sock-1")
        assertTrue(epoch1 >= 1L)
        coord.registerSubscription(
            scopeId = "ws:cards:env-rev",
            environmentId = "env-rev",
            socketId = "sock-1",
            attachmentEpoch = epoch1,
            topic = "subscribe_cards",
            paramsJson = """{"includeRemote":true}""",
            cursor = null,
        )

        coord.onSocketClosed("env-rev", "sock-1", epoch1, closeCode = 4401, refusalReason = "unlisted")
        assertTrue(coord.isRevoked("env-rev"))

        // Attach and replay fail closed while revoked.
        assertNull(coord.attachSocketOrNull("env-rev", "sock-2"))
        assertTrue(coord.replaySubscriptionsForEnvironment("env-rev", "sock-2", epoch1 + 1L).isEmpty())

        // Explicit revocation clear restores attach & replay.
        assertTrue(coord.clearRevocation("env-rev"))
        assertFalse(coord.isRevoked("env-rev"))
        val epoch2 = coord.attachSocketOrNull("env-rev", "sock-2")
        assertNotNull(epoch2)
        assertTrue(epoch2!! > epoch1)
    }

    @Test
    fun rs6_reconnectReplaysRetainedHostAndThreadSubscriptionsWithLatestCursors() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost(
            environmentId = "11111111-2222-3333-4444-555555555555",
            deviceId = "dev-mac-studio",
            label = "Mac Studio",
            nodeId = "ABCDEFGHJKLMNPQRSTUVWXYZ23",
            remoteNoisePubB64 = "pub",
            relays = listOf("https://relay.goat.si"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        lateinit var runtime: LiveGoatCoreClientRuntime
        runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = MutableStateFlow(testWorkspace()),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == host.environmentId) host else null },
            allHostsProvider = { listOf(host) },
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
            // The wait before a dial comes from a seed all tests share and can be 0 ms, and this clock stands still: a dial that opens
            // nothing would be tried again without end.
            reconnectHostCallback = { runtime.pendingSockets[it.environmentId] = "sock-2" },
        )

        // Initial connect on sock-1.
        bridge.emitInboundFrame(
            host.environmentId,
            "sock-1",
            """{"type":"phone_hello","environmentId":"${host.environmentId}","label":"Mac Studio"}""",
        )
        runCurrent()

        val initialSubCount = bridge.sentSubscriptions.size
        assertTrue("Initial connect must register host subscriptions", initialSubCount >= 9)

        // Subscribe to an active thread and deliver cursors for both cards and thread.
        runtime.setActiveThreadPresence(host.environmentId, "thr-99")
        runtime.ensureThreadSubscribed(
            si.goat.mobile.core.models.HostScopedThreadId(host.environmentId, "thr-99"),
            loadInitialPage = false,
        )
        bridge.emitInboundFrame(
            host.environmentId,
            "sock-1",
            JSONObject()
                .put("type", "cards_caught_up")
                .put("subId", "sub-ws:cards:${host.environmentId}")
                .put("cursor", JSONObject().put("epoch", "ep-cards").put("cardSeq", 77L))
                .toString(),
        )
        bridge.emitInboundFrame(
            host.environmentId,
            "sock-1",
            JSONObject()
                .put("type", "thread_caught_up")
                .put("subId", "sub-thread:${host.environmentId}::thr-99")
                .put("threadId", "thr-99")
                .put("cursor", JSONObject().put("epoch", "ep-thr").put("seq", 42L))
                .toString(),
        )
        runCurrent()

        // Disconnect sock-1 (transient 1006), then reconnect on sock-2.
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = host.environmentId,
                socketId = "sock-1",
                attachmentEpoch = 1L,
                connected = false,
                closeCode = 1006,
            ),
        )
        runtime.scheduleDrain()
        runCurrent()

        val subsBeforeReconnect = bridge.sentSubscriptions.size
        bridge.emitInboundFrame(
            host.environmentId,
            "sock-2",
            """{"type":"phone_hello","environmentId":"${host.environmentId}","label":"Mac Studio"}""",
        )
        runCurrent()

        val replayed = bridge.sentSubscriptions.drop(subsBeforeReconnect)
        val replayedCards = replayed.firstOrNull { it.topic == "subscribe_cards" }
        assertNotNull("Reconnect must replay subscribe_cards", replayedCards)
        assertEquals(77L, JSONObject(replayedCards!!.cursor!!).getLong("cardSeq"))

        val replayedThread = replayed.firstOrNull { it.topic == "subscribe_thread" }
        assertNotNull("Reconnect must replay retained active thread subscription", replayedThread)
        assertEquals("thr-99", JSONObject(replayedThread!!.paramsJson!!).getString("threadId"))
        assertEquals(42L, JSONObject(replayedThread.cursor!!).getLong("seq"))
    }

    @Test
    fun rs6_rustAdapterWiringPassesMaxPending128AndReplaysOutboundFrames() {
        val replayCalls = CopyOnWriteArrayList<Triple<String, String, Long>>()
        var configuredMaxPending: Int? = null
        val fakeRustAdapter = object : RustRpcFfiAdapter {
            override fun configuredMaxPendingPerEnv(): Int = configuredMaxPending ?: 128
            override fun attachSocket(environmentId: String, socketId: String): Long = 5L
            override fun clearRevocation(environmentId: String): Boolean = true
            override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?): Boolean =
                closeCode == 4401
            override fun subscribe(
                scopeId: String,
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
                topic: String,
                paramsJson: String?,
                cursor: String?,
            ): ReplayedHostSubscription = ReplayedHostSubscription(
                subscriptionId = "rust-sub-1",
                scopeId = scopeId,
                environmentId = environmentId,
                topic = topic,
                paramsJson = paramsJson,
                cursor = cursor,
                payloadJson = """{"type":"$topic","subId":"rust-sub-1"}""",
                fromRustFfi = true,
            )
            override fun unsubscribe(subscriptionId: String): String? =
                """{"type":"unsubscribe","subId":"$subscriptionId"}"""
            override fun replaySubscriptionsForEnvironment(
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
            ): List<ReplayedHostSubscription> {
                replayCalls.add(Triple(environmentId, socketId, attachmentEpoch))
                return listOf(
                    ReplayedHostSubscription(
                        subscriptionId = "rust-sub-cards",
                        scopeId = "ws:cards:$environmentId",
                        environmentId = environmentId,
                        topic = "subscribe_cards",
                        paramsJson = """{"includeRemote":true}""",
                        cursor = """{"epoch":"ep-1","cardSeq":9}""",
                        payloadJson = """{"type":"subscribe_cards","subId":"rust-sub-cards","includeRemote":true}""",
                        fromRustFfi = true,
                    ),
                )
            }
        }
        configuredMaxPending = 128
        val coord = LiveHostRpcSessionCoordinator(maxPendingPerEnv = 128, ffiAdapter = fakeRustAdapter)
        val epoch = coord.attachSocket("env-rust", "sock-rust-1")
        assertEquals(5L, epoch)
        coord.registerSubscription(
            scopeId = "ws:cards:env-rust",
            environmentId = "env-rust",
            socketId = "sock-rust-1",
            attachmentEpoch = epoch,
            topic = "subscribe_cards",
            paramsJson = """{"includeRemote":true}""",
            cursor = """{"epoch":"ep-1","cardSeq":9}""",
        )
        val replayed = coord.replaySubscriptionsForEnvironment("env-rust", "sock-rust-1", epoch)
        assertEquals(1, replayCalls.size)
        assertEquals(1, replayed.size)
        assertTrue(replayed[0].fromRustFfi)
        assertEquals("rust-sub-cards", replayed[0].subscriptionId)
    }

    // -------------------------------------------------------------------------
    // 2. RS-9 Routing/Feed/CaughtUp + RS-8 Rules + LiveRequestWire Replacement
    // -------------------------------------------------------------------------

    @Test
    fun rs9_liveRequestWireRoutesThroughMobileWireFfiAndValidatesContract() {
        val validatedMethods = CopyOnWriteArrayList<Pair<String, String>>()
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun validatePhoneClientFrame(method: String, paramsJson: String): MobileWireFfi.ContractValidation {
                    validatedMethods.add(method to paramsJson)
                    return MobileWireFfi.ContractValidation(valid = true)
                }
            },
        )
        val approval = LiveRequestWire.approval("thr-1", "req-1", ProviderApprovalDecision.ACCEPT_FOR_SESSION)
        assertEquals("acceptForSession", approval.getString("outcome"))
        val answers = LiveRequestWire.answer("thr-1", "req-2", RequestAnswer.ByQuestion(mapOf("q1" to InboxQuestionAnswer.Single("yes"))))
        assertEquals("answered", answers.getString("outcome"))
        val dismiss = LiveRequestWire.dismiss("thr-1", "req-3")
        assertEquals("cancel", dismiss.getString("outcome"))
        val file = ComposerAttachment("a1", "f.txt", AttachmentKind.FILE, "1 B", "content://x", "text/plain", 1L)
        assertTrue(LiveRequestWire.hasAttachments(mapOf("q1" to listOf(file))))
        assertFalse(LiveRequestWire.hasAttachments(mapOf("q1" to emptyList())))

        assertEquals(3, validatedMethods.size)
        assertTrue(validatedMethods.all { it.first == "resolve_request" })
    }

    @Test
    fun rs9_routingEnforcesIdSpaceAndDirectOnlyRelays() {
        val hostUuid = "11111111-2222-3333-4444-555555555555"
        val penNodeId = "ABCDEFGHJKLMNPQRSTUVWXYZ23"
        assertTrue(MobileWireFfi.isValidHostEnvironmentId(hostUuid))
        assertFalse(MobileWireFfi.isValidHostEnvironmentId(penNodeId))
        assertTrue(MobileWireFfi.isValidPenNodeId(penNodeId))
        assertFalse(MobileWireFfi.isValidPenNodeId(hostUuid))

        val hosts = listOf(MobileWireFfi.PairedHost(hostUuid, penNodeId, "Mac Studio"))
        val resolved = MobileWireFfi.resolveMachineRef(hostUuid, hosts)
        assertNotNull(resolved)
        assertEquals(hostUuid, resolved!!.nodeId)
        assertEquals("Mac Studio", resolved.name)

        // Pen transport nodeId must be rejected where a host environment ID is required (P0-01).
        assertNull(MobileWireFfi.resolveMachineRef(penNodeId, hosts))

        // Direct-only host must NEVER fall back to default relays.
        assertEquals(
            emptyList<String>(),
            MobileWireFfi.resolvePenRelays(
                relays = emptyList(),
                directEndpoints = listOf("10.0.0.5:4433"),
                defaultRelays = listOf("https://relay.goat.si"),
            ),
        )
        assertEquals(
            listOf("https://relay.goat.si"),
            MobileWireFfi.resolvePenRelays(
                relays = emptyList(),
                directEndpoints = emptyList(),
                defaultRelays = listOf("https://relay.goat.si"),
            ),
        )
    }

    @Test
    fun rs8_and_rs9_streamKindNoReplySuppressionCaughtUpAndLatestReadUserRowId() {
        // RS-9 streamKind guard
        assertTrue(MobileWireFfi.isAssistantMarkdownStream(null))
        assertTrue(MobileWireFfi.isAssistantMarkdownStream(""))
        assertTrue(MobileWireFfi.isAssistantMarkdownStream("assistant_text"))
        assertFalse(MobileWireFfi.isAssistantMarkdownStream("command_output"))
        assertFalse(MobileWireFfi.isAssistantMarkdownStream("reasoning_text"))
        assertFalse(MobileWireFfi.isAssistantMarkdownStream("widget_html"))

        // RS-8 isNoReplySuppressed
        assertTrue(MobileWireFfi.isNoReplySuppressed("NO_REPLY"))
        assertTrue(MobileWireFfi.isNoReplySuppressed("  [SILENT] quiet  "))
        assertTrue(MobileWireFfi.isNoReplySuppressed("nothing_to_do"))
        assertTrue(MobileWireFfi.isNoReplySuppressed("(응답 없음)"))
        assertTrue(MobileWireFfi.isNoReplySuppressed("No response."))
        assertFalse(MobileWireFfi.isNoReplySuppressed("Here is the actual reply."))

        // RS-8 resolveLatestReadUserRowId
        val latest = MobileWireFfi.resolveLatestReadUserRowId(
            listOf(
                FeedReadReceiptRow("u-1", isUser = true, delivery = FeedRowDeliveryState.READ),
                FeedReadReceiptRow("a-1", isUser = false, delivery = FeedRowDeliveryState.READ),
                FeedReadReceiptRow("u-2", isUser = true, delivery = FeedRowDeliveryState.READ),
                FeedReadReceiptRow("u-3", isUser = true, delivery = FeedRowDeliveryState.SENDING),
                FeedReadReceiptRow("  ", isUser = true, delivery = FeedRowDeliveryState.READ),
            ),
        )
        assertEquals("u-2", latest)

        // Verify LiveGoatCoreClientFrames wires RS-8 NO_REPLY suppression + RS-9 thread_caught_up projection
        val ws = MutableStateFlow(testWorkspace())
        val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val deltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
        val latestSeq = ConcurrentHashMap<String, Long>()
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = ws,
            threadFlows = threadFlows,
            streamingDeltaFlows = deltaFlows,
            latestSeqByThread = latestSeq,
            defaultThreadSnapshot = { tid ->
                ThreadDetailSnapshot(
                    threadId = tid,
                    title = tid,
                    environmentName = "Mac Studio",
                    modelLabel = "Claude",
                    isStreaming = false,
                    items = emptyList(),
                )
            },
            isConnected = { true },
            clockMs = { 1_766_200_000_000L },
        )

        // Feed a NO_REPLY completed assistant item -> must be suppressed from visible feed.
        frames.handleInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 5L)
                        .put("type", "item.completed")
                        .put(
                            "item",
                            JSONObject()
                                .put("id", "asst-silent")
                                .put("type", "assistant_message")
                                .put("text", "NO_REPLY"),
                        ),
                )
                .toString(),
        )
        val afterSilent = threadFlows["env-1::thr-1"]?.value?.items.orEmpty()
        assertTrue(
            "NO_REPLY assistant message must be suppressed by RS-8",
            afterSilent.none { it.id == "asst-silent" },
        )

        // thread_caught_up projects cursor + remote machine scoping via RS-9 projector
        frames.handleInboundFrame(
            "env-hub",
            "sock-1",
            JSONObject()
                .put("type", "thread_caught_up")
                .put("threadId", "thr-remote")
                .put("machine", JSONObject().put("nodeId", "peer-2").put("name", "Linux"))
                .put("cursor", JSONObject().put("epoch", "ep-r").put("seq", 19L))
                .put("fold", JSONObject().put("activeRunId", JSONObject.NULL))
                .toString(),
        )
        val cursor = frames.threadCursorFor("peer-2::thr-remote")
        assertNotNull(cursor)
        assertEquals(19L, JSONObject(cursor!!).getLong("seq"))
    }

    // -------------------------------------------------------------------------
    // 3. PAR-04 + RS-9: Live Thread Boards via MobileWireBoardProjector
    // -------------------------------------------------------------------------

    @Test
    fun par04_rs9_boardProjectorHandlesRustSnakeCaseAndRawWireWithMachineScoping() {
        var readProjectorCalled = false
        var updateProjectorCalled = false
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun projectBoardReadResultJson(rawJson: String): String {
                    readProjectorCalled = true
                    return JSONObject()
                        .put("boardId", "brd_rust")
                        .put("epoch", "ep-rust")
                        .put("highWater", 11L)
                        .put(
                            "events",
                            JSONArray().put(
                                JSONObject()
                                    .put("boardId", "brd_rust")
                                    .put("epoch", "ep-rust")
                                    .put("seq", 11L)
                                    .put("eventId", "ev-11")
                                    .put("author", JSONObject().put("kind", "member").put("member_id", "m-rust"))
                                    .put("kind", "ask")
                                    .put("text", "Approve deploy?")
                                    .put("rootEventId", "ev-11")
                                    .put("isResolved", true)
                                    .put("createdAt", "2026-12-20T12:00:00Z"),
                            ),
                        )
                        .put("resolvedReceipts", JSONArray())
                        .put(
                            "members",
                            JSONArray().put(
                                JSONObject()
                                    .put("memberId", "m-rust")
                                    .put("threadKey", "thr-rust")
                                    .put("origin", "owner")
                                    .put("active", true)
                                    .put("muted", false),
                            ),
                        )
                        .toString()
                }

                override fun projectBoardUpdateJson(rawJson: String): String {
                    updateProjectorCalled = true
                    return JSONObject()
                        .put("boardId", "brd_rust")
                        .put("machine", JSONObject().put("nodeId", "peer-uuid-1").put("name", "Mac"))
                        .put(
                            "update",
                            JSONObject()
                                .put("updateType", "summary")
                                .put("board_id", "brd_rust")
                                .put("high_water", 15L),
                        )
                        .toString()
                }
            },
        )

        val readProjected = MobileWireBoardProjector.projectBoardReadResult("""{"boardId":"brd_rust"}""")
        assertTrue(readProjectorCalled)
        assertNotNull(readProjected)
        assertEquals("brd_rust", readProjected!!.boardId)
        assertEquals("ep-rust", readProjected.epoch)
        assertEquals(11L, readProjected.highWater)
        assertEquals(1, readProjected.events.size)
        assertEquals(BoardAuthor.Member("m-rust"), readProjected.events[0].author)
        assertEquals(BoardEventKind.ASK, readProjected.events[0].kind)
        assertEquals(BoardReceiptState.RESOLVED, readProjected.receipts["ev-11"])
        assertEquals(1, readProjected.members.size)

        // Rust summary omits readOnly/tombstoned/activeMemberCount; projector preserves them from raw JSON.
        val rawSummaryFrame = JSONObject()
            .put("boardId", "brd_rust")
            .put("machine", JSONObject().put("nodeId", "peer-uuid-1").put("name", "Mac"))
            .put(
                "update",
                JSONObject()
                    .put("type", "summary")
                    .put(
                        "summary",
                        JSONObject()
                            .put("boardId", "brd_rust")
                            .put("highWater", 15L)
                            .put("activeMemberCount", 3)
                            .put("readOnly", true)
                            .put("tombstoned", false),
                    ),
            )
            .toString()

        // Wrong machine nodeId must be ignored.
        assertNull(MobileWireBoardProjector.projectBoardUpdate(rawSummaryFrame, expectedMachineNodeId = "other-node"))

        val update = MobileWireBoardProjector.projectBoardUpdate(rawSummaryFrame, expectedMachineNodeId = "peer-uuid-1")
        assertTrue(updateProjectorCalled)
        assertTrue(update is ProjectedBoardUpdate.Summary)
        val summary = update as ProjectedBoardUpdate.Summary
        assertEquals(15L, summary.highWater)
        assertEquals(3, summary.activeMemberCount)
        assertEquals(true, summary.readOnly)
        assertEquals(false, summary.tombstoned)
    }

    @Test
    fun par04_liveWave11FServicesBoardWiresSubscribeUnsubscribeActionAndBoardUpdates() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val rpcCalls = CopyOnWriteArrayList<Triple<String, JSONObject, String?>>()
        val boardListeners = CopyOnWriteArrayList<(JSONObject) -> Unit>()

        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher = dispatcher

            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                rpcCalls.add(Triple(method, params, clientRequestId))
                return when (method) {
                    "subscribe_board" -> CoreValueResult.Success(
                        JSONObject().put(
                            "boardSubscription",
                            JSONObject().put(
                                "summary",
                                JSONObject()
                                    .put("boardId", "brd_live_1")
                                    .put("epoch", "ep-1")
                                    .put("highWater", 1L)
                                    .put("activeMemberCount", 2)
                                    .put("readOnly", false)
                                    .put("tombstoned", false),
                            ),
                        ).toString(),
                    )
                    "unsubscribe_board" -> CoreValueResult.Success("{}")
                    "board_action" -> {
                        val action = params.getJSONObject("action").getString("action")
                        when (action) {
                            "list_for_thread" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject().put(
                                            "boards",
                                            JSONArray().put(
                                                JSONObject().put(
                                                    "summary",
                                                    JSONObject()
                                                        .put("boardId", "brd_live_1")
                                                        .put("epoch", "ep-1")
                                                        .put("highWater", 1L)
                                                        .put("activeMemberCount", 2)
                                                        .put("readOnly", false)
                                                        .put("tombstoned", false),
                                                ),
                                            ),
                                        ),
                                    ),
                                ).toString(),
                            )
                            "read" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject()
                                            .put("boardId", "brd_live_1")
                                            .put("epoch", "ep-1")
                                            .put("highWater", 1L)
                                            .put(
                                                "events",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("seq", 1L)
                                                        .put("eventId", "ev-1")
                                                        .put("author", JSONObject().put("kind", "member").put("memberId", "m-1"))
                                                        .put("kind", "ask")
                                                        .put("text", "Ready?")
                                                        .put("rootEventId", "ev-1"),
                                                ),
                                            ),
                                    ),
                                ).toString(),
                            )
                            "members" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject().put(
                                            "memberships",
                                            JSONArray().put(
                                                JSONObject()
                                                    .put("memberId", "m-1")
                                                    .put("threadKey", "thr-1")
                                                    .put("origin", "owner")
                                                    .put("active", true),
                                            ),
                                        ),
                                    ),
                                ).toString(),
                            )
                            "plan_read" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject().put("plan", JSONObject().put("revision", 2L)),
                                    ),
                                ).toString(),
                            )
                            "channel" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put("result", JSONObject().put("channels", JSONArray())),
                                ).toString(),
                            )
                            "post" -> CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject().put(
                                            "event",
                                            JSONObject()
                                                .put("seq", 2L)
                                                .put("eventId", "ev-2")
                                                .put("author", JSONObject().put("kind", "person"))
                                                .put("kind", "instruction")
                                                .put("text", "Go ahead")
                                                .put("rootEventId", "ev-2"),
                                        ),
                                    ),
                                ).toString(),
                            )
                            else -> CoreValueResult.Success("{}")
                        }
                    }
                    else -> CoreValueResult.Success("{}")
                }
            }

            override fun subscribeLiveViewTopicWithId(
                scopeId: String,
                environmentId: String?,
                topic: String,
                params: JSONObject?,
            ): String = "sub-$scopeId"

            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable =
                AutoCloseable {}

            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable =
                AutoCloseable {}

            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable {
                boardListeners.add(listener)
                return AutoCloseable { boardListeners.remove(listener) }
            }

            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
                AutoCloseable {}

            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
                AutoCloseable {}

            override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> =
                CoreValueResult.Failure("unused", isUnavailable = true)

            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> =
                CoreValueResult.Failure("unused", isUnavailable = true)

            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> =
                CoreValueResult.Failure("unused", isUnavailable = true)
        }

        val services = liveWave11FServices(fakeClient)
        val boardFlow = services.thread!!.board("env-1", "env-1::thr-1")
        runCurrent()
        val binding = boardFlow.value
        assertNotNull("LiveWave11FThreadServices.board must resolve a live board binding", binding)
        assertEquals("brd_live_1", binding!!.boardId)

        val vm = ThreadBoardViewModel(client = binding.client, boardId = binding.boardId)
        val handle = binding.connect(vm)
        runCurrent()

        assertTrue(rpcCalls.any { it.first == "subscribe_board" && it.third == null })
        assertEquals(1, vm.uiState.value.events.size)

        // Push live board_update event frame -> updates VM via MobileWireBoardProjector
        boardListeners.forEach { listener ->
            listener(
                JSONObject()
                    .put("boardId", "brd_live_1")
                    .put(
                        "update",
                        JSONObject()
                            .put("type", "event")
                            .put(
                                "event",
                                JSONObject()
                                    .put("seq", 3L)
                                    .put("eventId", "ev-3")
                                    .put("author", JSONObject().put("kind", "member").put("memberId", "m-1"))
                                    .put("kind", "progress")
                                    .put("text", "Halfway done")
                                    .put("rootEventId", "ev-3"),
                            ),
                    ),
            )
        }
        assertTrue(vm.uiState.value.events.any { it.eventId == "ev-3" })

        val postResult = binding.client.post(
            "brd_live_1",
            BoardPostInput(kind = BoardPostKind.INSTRUCTION, text = "Go ahead", to = listOf("m-1")),
            "cid-post-1",
        )
        assertEquals(BoardWriteResult.Ok, postResult)
        assertTrue(vm.uiState.value.events.any { it.eventId == "ev-2" })

        handle.close()
        runCurrent()
        assertTrue(rpcCalls.any { it.first == "unsubscribe_board" && it.third == null })
    }

    // -------------------------------------------------------------------------
    // 4. C-Gate Round 1 Regression Proofs (P0 + P1 #2..#6 + P2 #7/#10)
    // -------------------------------------------------------------------------

    @Test
    fun cgate_rs6_multipleSameTopicThreadReplayPreservesDistinctScopesAndLatestCursors() {
        val fakeRustAdapter = object : RustRpcFfiAdapter {
            override fun configuredMaxPendingPerEnv(): Int = 128
            override fun attachSocket(environmentId: String, socketId: String): Long = 2L
            override fun clearRevocation(environmentId: String): Boolean = true
            override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?): Boolean = false
            override fun subscribe(
                scopeId: String,
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
                topic: String,
                paramsJson: String?,
                cursor: String?,
            ): ReplayedHostSubscription = ReplayedHostSubscription(
                subscriptionId = "rust-$scopeId",
                scopeId = scopeId,
                environmentId = environmentId,
                topic = topic,
                paramsJson = paramsJson,
                cursor = cursor,
                payloadJson = """{"type":"$topic"}""",
                fromRustFfi = true,
            )
            override fun unsubscribe(subscriptionId: String): String? = null
            override fun replaySubscriptionsForEnvironment(
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
            ): List<ReplayedHostSubscription> = listOf(
                ReplayedHostSubscription("sub-a", "", environmentId, "subscribe_thread", null, null, """{"type":"subscribe_thread","threadId":"thr-1"}""", true),
                ReplayedHostSubscription("sub-b", "", environmentId, "subscribe_thread", null, null, """{"type":"subscribe_thread","threadId":"thr-2"}""", true),
            )
        }
        val coord = LiveHostRpcSessionCoordinator(maxPendingPerEnv = 128, ffiAdapter = fakeRustAdapter)
        val epoch = coord.attachSocket("env-1", "sock-1")
        coord.registerSubscription("thread:env-1::thr-1", "env-1", "sock-1", epoch, "subscribe_thread", """{"threadId":"thr-1"}""", null)
        coord.registerSubscription("thread:env-1::thr-2", "env-1", "sock-1", epoch, "subscribe_thread", """{"threadId":"thr-2"}""", null)
        coord.updateSubscriptionCursor("env-1", "thread:env-1::thr-1", """{"epoch":"e1","seq":10}""")
        coord.updateSubscriptionCursor("env-1", "thread:env-1::thr-2", """{"epoch":"e2","seq":20}""")

        val replayed = coord.replaySubscriptionsForEnvironment("env-1", "sock-1", epoch)
        assertEquals(2, replayed.size)
        assertEquals(setOf("thread:env-1::thr-1", "thread:env-1::thr-2"), replayed.map { it.scopeId }.toSet())
        assertEquals("""{"epoch":"e1","seq":10}""", replayed.first { it.scopeId == "thread:env-1::thr-1" }.cursor)
        assertEquals("""{"epoch":"e2","seq":20}""", replayed.first { it.scopeId == "thread:env-1::thr-2" }.cursor)
    }

    @Test
    fun cgate_rs6_performRoutedRpcEnforcesRevocationAndQuota_andMachineRefResolvesPenNodeId() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val hostUuid = "11111111-2222-3333-4444-555555555555"
        val penNodeId = "ABCDEFGHJKLMNPQRSTUVWXYZ23"
        val host = PersistedPairedHost(
            environmentId = hostUuid,
            deviceId = "dev-1",
            label = "Mac Studio",
            nodeId = penNodeId,
            remoteNoisePubB64 = "pub",
            relays = listOf("https://relay.goat.si"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = MutableStateFlow(testWorkspace()),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == hostUuid) host else null },
            allHostsProvider = { listOf(host) },
            ioDispatcher = dispatcher,
            clockMs = { 1_766_200_000_000L },
        )

        // P2 #7: Passing a 26-char Pen nodeId must resolve to the host UUID, never emit Pen nodeId.
        val ref = runtime.machineRefJson(penNodeId)
        assertEquals(hostUuid, ref.getString("nodeId"))
        assertEquals("Mac Studio", ref.getString("name"))

        // P1 #3 + P2 #10: Revoked env reports errorCode="revoked" (not pending_limit_exceeded) on performRoutedRpc.
        runtime.rpcCoordinator.attachSocket(hostUuid, "sock-1")
        runtime.rpcCoordinator.onSocketClosed(hostUuid, "sock-1", closeCode = 4401, refusalReason = "unlisted")
        val revokedRes = runtime.performRoutedRpc(hostUuid, "list_files", JSONObject(), null)
        assertTrue(revokedRes is CoreValueResult.Failure)
        assertEquals("revoked", (revokedRes as CoreValueResult.Failure).errorCode)
    }

    @Test
    fun cgate_par04_strictMachineScopeEquality_andFlatRustBoardUpdatesAndResyncEpoch() {
        val remoteFrame = JSONObject()
            .put("boardId", "brd_1")
            .put("machine", JSONObject().put("nodeId", "peer-2").put("name", "Linux"))
            .put(
                "update",
                JSONObject()
                    .put("type", "receipt")
                    .put("receipt", JSONObject().put("eventId", "ev-1").put("state", "resolved")),
            )
            .toString()
        val localFrame = JSONObject()
            .put("boardId", "brd_1")
            .put(
                "update",
                JSONObject()
                    .put("type", "resync")
                    .put("error", JSONObject().put("code", "epoch_changed").put("currentEpoch", "ep-new-9")),
            )
            .toString()

        // P1 #4: Strict scope equality: local rejects remote, remote rejects local.
        assertNull(
            MobileWireBoardProjector.projectBoardUpdate(remoteFrame, expectedMachineNodeId = null, enforceMachineScope = true),
        )
        assertNull(
            MobileWireBoardProjector.projectBoardUpdate(localFrame, expectedMachineNodeId = "peer-2", enforceMachineScope = true),
        )
        val localResync = MobileWireBoardProjector.projectBoardUpdate(localFrame, expectedMachineNodeId = null, enforceMachineScope = true)
        assertTrue(localResync is ProjectedBoardUpdate.Resync)
        assertEquals("ep-new-9", (localResync as ProjectedBoardUpdate.Resync).currentEpoch)

        // P1 #5: Flat Rust snake_case receipt update decodes cleanly.
        MobileWireFfi.setTestAdapter(
            object : MobileWireFfi.Adapter {
                override fun projectBoardUpdateJson(rawJson: String): String =
                    JSONObject()
                        .put("boardId", "brd_1")
                        .put(
                            "update",
                            JSONObject()
                                .put("updateType", "receipt")
                                .put("event_id", "ev-99")
                                .put("state", "read"),
                        )
                        .toString()
            },
        )
        val flatReceipt = MobileWireBoardProjector.projectBoardUpdate("""{"boardId":"brd_1"}""", null, enforceMachineScope = true)
        assertTrue(flatReceipt is ProjectedBoardUpdate.Receipt)
        assertEquals("ev-99", (flatReceipt as ProjectedBoardUpdate.Receipt).eventId)
        assertEquals(BoardReceiptState.READ, flatReceipt.state)
    }

    @Test
    fun cgate_par04_boardDiscoveryRecoversAfterTransientParseErrorOrThrow() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        var attempts = 0
        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher = dispatcher
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                attempts += 1
                if (attempts == 1) return CoreValueResult.Success("{malformed-json")
                return CoreValueResult.Success(
                    JSONObject().put(
                        "boardAction",
                        JSONObject().put(
                            "result",
                            JSONObject().put(
                                "boards",
                                JSONArray().put(JSONObject().put("summary", JSONObject().put("boardId", "brd_retry"))),
                            ),
                        ),
                    ).toString(),
                )
            }
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String = "sub-$scopeId"
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> = CoreValueResult.Failure("unused", isUnavailable = true)
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> = CoreValueResult.Failure("unused", isUnavailable = true)
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> = CoreValueResult.Failure("unused", isUnavailable = true)
        }
        val services = liveWave11FServices(fakeClient)
        val firstFlow = services.thread!!.board("env-1", "env-1::thr-retry")
        runCurrent()
        assertNull("First malformed discovery should stay null without poisoning retry", firstFlow.value)

        val secondFlow = services.thread!!.board("env-1", "env-1::thr-retry")
        runCurrent()
        assertNotNull("Second discovery attempt must recover and bind board", secondFlow.value)
        assertEquals("brd_retry", secondFlow.value!!.boardId)
    }

    // -------------------------------------------------------------------------
    // 5. C-Gate Round 2 Regression Proofs (P1 #1 & P1 #2)
    // -------------------------------------------------------------------------

    @Test
    fun cgateR2_rs6_disconnectAndUnregisterUseSeparateFfiSubIdAndPreventZombieReplay() {
        val unsubscribedFfiIds = CopyOnWriteArrayList<String>()
        val removedScopes = CopyOnWriteArrayList<String>()
        val fakeRustAdapter = object : RustRpcFfiAdapter {
            override fun configuredMaxPendingPerEnv(): Int = 128
            override fun attachSocket(environmentId: String, socketId: String): Long = 3L
            override fun clearRevocation(environmentId: String): Boolean = true
            override fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?): Boolean = false
            override fun subscribe(
                scopeId: String,
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
                topic: String,
                paramsJson: String?,
                cursor: String?,
            ): ReplayedHostSubscription = ReplayedHostSubscription(
                subscriptionId = "ffi-id-$scopeId",
                scopeId = scopeId,
                environmentId = environmentId,
                topic = topic,
                paramsJson = paramsJson,
                cursor = cursor,
                payloadJson = """{"type":"$topic"}""",
                fromRustFfi = true,
            )
            override fun unsubscribe(subscriptionId: String): String? {
                unsubscribedFfiIds.add(subscriptionId)
                return null
            }
            override fun removeScope(scopeId: String) {
                removedScopes.add(scopeId)
            }
            override fun replaySubscriptionsForEnvironment(
                environmentId: String,
                socketId: String,
                attachmentEpoch: Long,
            ): List<ReplayedHostSubscription> = listOf(
                // Even if Rust had stale entries, coordinator must never resurrect cleared/removed scopes.
                ReplayedHostSubscription("ffi-id-stale", "", environmentId, "subscribe_cards", null, null, """{"type":"subscribe_cards"}""", true),
            )
        }
        val coord = LiveHostRpcSessionCoordinator(maxPendingPerEnv = 128, ffiAdapter = fakeRustAdapter)
        val epoch = coord.attachSocket("env-1", "sock-1")
        coord.registerSubscription("thread:env-1::thr-x", "env-1", "sock-1", epoch, "subscribe_thread", """{"threadId":"thr-x"}""", null)
        // Binding bridge subscription ID must NOT clobber ffiSubscriptionId.
        coord.bindSubscriptionId("env-1", "thread:env-1::thr-x", "bridge-sub-thr-x")
        coord.unregisterSubscription("env-1", "bridge-sub-thr-x")
        assertTrue(
            "Unregistering via bridge subId must unsubscribe the Rust ffiSubscriptionId",
            unsubscribedFfiIds.contains("ffi-id-thread:env-1::thr-x"),
        )
        assertTrue(removedScopes.contains("thread:env-1::thr-x"))

        // Explicit disconnect / clearEnvironmentSubscriptions prevents zombie replay on next connect.
        coord.registerSubscription("ws:cards:env-1", "env-1", "sock-1", epoch, "subscribe_cards", """{"includeRemote":true}""", null)
        coord.clearEnvironmentSubscriptions("env-1")
        assertTrue(removedScopes.contains("ws:cards:env-1"))
        assertTrue(
            "Cleared environment must not replay zombie subscriptions",
            coord.replaySubscriptionsForEnvironment("env-1", "sock-1", epoch).isEmpty(),
        )
    }

    @Test
    fun cgateR2_par04_boardResyncEpochChangeClearsOldEventsReceiptsAndHighWater() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        var currentEpoch = "ep-1"
        val subscribeBoardParams = CopyOnWriteArrayList<JSONObject>()
        val boardListeners = CopyOnWriteArrayList<(JSONObject) -> Unit>()

        val fakeClient = object : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
            override val liveViewDispatcher = dispatcher
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> = when (method) {
                "subscribe_board" -> {
                    subscribeBoardParams.add(params)
                    CoreValueResult.Success("{}")
                }
                "unsubscribe_board" -> CoreValueResult.Success("{}")
                "board_action" -> {
                    when (params.getJSONObject("action").getString("action")) {
                        "list_for_thread" -> CoreValueResult.Success(
                            JSONObject().put(
                                "boardAction",
                                JSONObject().put(
                                    "result",
                                    JSONObject().put(
                                        "boards",
                                        JSONArray().put(
                                            JSONObject().put(
                                                "summary",
                                                JSONObject().put("boardId", "brd_ep").put("epoch", "ep-1").put("highWater", 500L),
                                            ),
                                        ),
                                    ),
                                ),
                            ).toString(),
                        )
                        "read" -> if (currentEpoch == "ep-1") {
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject()
                                            .put("boardId", "brd_ep")
                                            .put("epoch", "ep-1")
                                            .put("highWater", 500L)
                                            .put(
                                                "events",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("seq", 500L)
                                                        .put("eventId", "ev-old-500")
                                                        .put("author", JSONObject().put("kind", "member").put("memberId", "m-1"))
                                                        .put("kind", "ask")
                                                        .put("text", "Old epoch")
                                                        .put("rootEventId", "ev-old-500"),
                                                ),
                                            )
                                            .put(
                                                "resolvedReceipts",
                                                JSONArray().put(
                                                    JSONObject().put("eventId", "ev-old-500").put("state", "resolved"),
                                                ),
                                            ),
                                    ),
                                ).toString(),
                            )
                        } else {
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put(
                                        "result",
                                        JSONObject()
                                            .put("boardId", "brd_ep")
                                            .put("epoch", "ep-2")
                                            .put("highWater", 2L)
                                            .put(
                                                "events",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("seq", 2L)
                                                        .put("eventId", "ev-new-2")
                                                        .put("author", JSONObject().put("kind", "member").put("memberId", "m-1"))
                                                        .put("kind", "progress")
                                                        .put("text", "New epoch")
                                                        .put("rootEventId", "ev-new-2"),
                                                ),
                                            ),
                                    ),
                                ).toString(),
                            )
                        }
                        "members" -> CoreValueResult.Success(JSONObject().put("boardAction", JSONObject().put("result", JSONObject().put("memberships", JSONArray()))).toString())
                        "plan_read" -> CoreValueResult.Success(JSONObject().put("boardAction", JSONObject().put("result", JSONObject().put("plan", JSONObject().put("revision", 1L)))).toString())
                        "channel" -> CoreValueResult.Success(JSONObject().put("boardAction", JSONObject().put("result", JSONObject().put("channels", JSONArray()))).toString())
                        else -> CoreValueResult.Success("{}")
                    }
                }
                else -> CoreValueResult.Success("{}")
            }
            override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String = "sub-$scopeId"
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable {
                boardListeners.add(listener)
                return AutoCloseable { boardListeners.remove(listener) }
            }
            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable = AutoCloseable {}
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> = CoreValueResult.Failure("unused", isUnavailable = true)
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> = CoreValueResult.Failure("unused", isUnavailable = true)
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> = CoreValueResult.Failure("unused", isUnavailable = true)
        }

        val services = liveWave11FServices(fakeClient)
        val binding = services.thread!!.board("env-1", "env-1::thr-ep").value!!
        val vm = ThreadBoardViewModel(client = binding.client, boardId = binding.boardId)
        val handle = binding.connect(vm)
        try {
            runCurrent()
            assertEquals(listOf("ev-old-500"), vm.uiState.value.events.map { it.eventId })

            // Switch server to ep-2 and send Resync(currentEpoch = "ep-2").
            currentEpoch = "ep-2"
            boardListeners.forEach { listener ->
                listener(
                    JSONObject()
                        .put("boardId", "brd_ep")
                        .put(
                            "update",
                            JSONObject()
                                .put("type", "resync")
                                .put("error", JSONObject().put("code", "epoch_changed").put("currentEpoch", "ep-2")),
                        ),
                )
            }
            runCurrent()

            assertEquals(
                "Old epoch events must not leak into new epoch after Resync",
                listOf("ev-new-2"),
                vm.uiState.value.events.map { it.eventId },
            )
            assertFalse(
                "Old epoch receipts must be dropped on epoch change",
                vm.uiState.value.receipts.containsKey("ev-old-500"),
            )
            val resub = subscribeBoardParams.last()
            assertEquals("ep-2", resub.getString("epoch"))
            assertEquals(2L, resub.getLong("afterSeq"))
        } finally {
            handle.close()
        }
    }
}

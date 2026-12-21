package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeShellCardRecord
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaContract
import si.goat.mobile.features.threads.attach.DynamicPickVisualMediaInput
import si.goat.mobile.features.threads.attach.resolveComposerMediaPickerPlan
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.deduplicateFeedRowKeys
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadsViewModel
import java.io.File
import si.goat.mobile.app.CutoverMigrationState

/**
 * Red-first contract suite for Android TF3-B real-device fixes:
 * 1. Sent/inline photos via `create_asset_url` + `workspace_asset_url` + PenHttp `sinkPath` & picker reopen.
 * 2. Live streaming `run.started` -> `thread_delta` -> `item.completed` -> `run.finished` + `card_changed(idle)`,
 *    stale truncated bubble cleanup, role alignment, and chronological `seq` ordering.
 * 3. Live `Threads` tab reactivity (`Working`/`Waiting`/`Needs you`/`Failed`/`Idle`) & live open `Terminals`.
 * 4. Child-thread folding (`parent.threadId`, cross-machine `launchedBy`, `children.{total,running}` rollup,
 *    persisted expand/collapse state across live updates).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveTF3AndroidMediaLiveFoldTest {

    private fun attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: kotlinx.coroutines.CoroutineDispatcher,
        envId: String = "env-mac-1",
    ): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            ioDispatcher = dispatcher,
        )
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = envId,
                socketId = "pen-$envId-1",
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            envId,
            "pen-$envId-1",
            JSONObject()
                .put("type", "phone_hello")
                .put("environmentId", envId)
                .put("label", "jun's Mac Studio")
                .toString(),
        )
        return client
    }

    // ---- Area 1: Sent Photos & PenHttp Asset URLs ----

    @Test
    fun loadThreadAttachmentUsesCreateAssetUrlRpcInsteadOfLegacyAttachmentsPath() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        val mintedUrl = "/api/assets/tok_abc123/photo.png"
        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_asset_url" -> {
                    val params = JSONObject(req.paramsJson)
                    assertEquals("thr-1", params.getString("threadId"))
                    assertEquals("att-photo-1", params.getString("attachmentId"))
                    true to JSONObject()
                        .put("assetUrl", JSONObject().put("relativeUrl", mintedUrl).put("expiresAt", 1_900_000_000_000L))
                        .toString()
                }
                else -> true to "{}"
            }
        }

        // Trigger loadThreadAttachment; verify canonical `create_asset_url` RPC was sent.
        live.loadThreadAttachment("env-mac-1", "env-mac-1::thr-1", "att-photo-1")
        assertTrue(
            "Expected create_asset_url RPC to be invoked; saw methods=${bridge.sentRpcs.map { it.method }}",
            bridge.sentRpcs.any { it.method == "create_asset_url" },
        )
    }

    @Test
    fun penHttpFetchBytesWritesGetSinkPathAndReadsExactBytes() = runTest {
        val pngBytes = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 1, 2, 3, 4)
        val capturedRequests = mutableListOf<JSONObject>()
        val host = PersistedPairedHost(
            environmentId = "env-mac-1",
            label = "Mac",
            nodeId = "node-mac-1",
            remoteNoisePubB64 = "cHVibGlj",
            deviceId = "dev-1",
            relays = listOf("https://relay.example.com"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val identity = PenPhoneIdentityRecord(
            nodeId = "phone-1",
            noisePubB64 = "cGhvbmU=",
            signPubB64 = "c2lnbg==",
            noiseKeyB64 = "c2VjcmV0",
        )
        val http = LivePenHttp(
            channel = PenChannel.DEV,
            hostFor = { if (it == host.environmentId) host else null },
            identityFor = { identity },
            socketFor = { if (it == host.environmentId) "sock-1" else null },
            execute = { req, _ ->
                capturedRequests.add(req)
                val sink = File(req.getString("sinkPath"))
                sink.writeBytes(pngBytes)
                JSONObject()
                    .put("status", 200)
                    .put("contentType", "image/png")
                    .put("bytesWritten", pngBytes.size)
            },
        )

        val (bytes, mime) = http.fetchBytes("env-mac-1", "/api/assets/tok_1/photo.png")
        assertArrayEquals(pngBytes, bytes)
        assertEquals("image/png", mime)
        assertEquals(1, capturedRequests.size)
        assertEquals("GET", capturedRequests[0].optString("method"))
        assertEquals("/api/assets/tok_1/photo.png", capturedRequests[0].getString("path"))
    }

    @Test
    fun photoPickerPlanAllowsReopeningAfterFirstSecondAndThirdPhoto() {
        val first = resolveComposerMediaPickerPlan(existingCount = 0, maxVideoBytes = null, platformMaxItems = 100)
        val second = resolveComposerMediaPickerPlan(existingCount = 1, maxVideoBytes = null, platformMaxItems = 100)
        val third = resolveComposerMediaPickerPlan(existingCount = 2, maxVideoBytes = null, platformMaxItems = 100)
        assertTrue(first is si.goat.mobile.features.threads.attach.ComposerMediaPickerPlan.Multiple)
        assertTrue(second is si.goat.mobile.features.threads.attach.ComposerMediaPickerPlan.Multiple)
        assertTrue(third is si.goat.mobile.features.threads.attach.ComposerMediaPickerPlan.Multiple)
    }

    // ---- Area 2 + Addendum (825CC3DE): Live Streaming, Stale Bubble, Seq Ordering, Role Alignment ----

    @Test
    fun liveRunStartedDeltaItemCompletedRunFinishedClearsWorkingThinkingAndStalePartial() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val threadKey = "env-mac-1::thr-live-1"
        val feedController = ThreadFeedController(threadKey, live, backgroundScope)
        runCurrent()

        // 1. Live run starts
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-live-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 10L)
                        .put("type", "run.started")
                        .put("runId", "run-1")
                        .put("at", "2026-12-20T08:15:00Z"),
                )
                .toString(),
        )
        // 2. Partial streaming text arrives
        bridge.emitChange(
            NativeClientChange(
                revision = 2L,
                kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
                environmentId = "env-mac-1",
                threadId = "thr-live-1",
                itemId = "stream-partial-1",
                text = "iOS GOAT 2 Native 1.0.0 (2)... **이번 `1.",
                isFinal = true,
            ),
        )
        runCurrent()

        // 3. Final assistant reply item.completed + run.finished arrive
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "thread_event_batch")
                .put("threadId", "thr-live-1")
                .put(
                    "lines",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("seq", 11L)
                                .put("type", "item.completed")
                                .put("runId", "run-1")
                                .put("at", "2026-12-20T08:15:05Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-asst-1")
                                        .put("type", "assistant_message")
                                        .put("text", "최종 응답이 정상 도착했습니다."),
                                ),
                        )
                        .put(
                            JSONObject()
                                .put("seq", 12L)
                                .put("type", "run.finished")
                                .put("runId", "run-1")
                                .put("at", "2026-12-20T08:15:06Z"),
                        ),
                )
                .toString(),
        )
        runCurrent()

        val snapshot = live.observeThread(threadKey).value
        assertNotNull(snapshot)
        assertFalse("Thread must not stay stuck streaming after run.finished", snapshot!!.isStreaming)
        assertEquals("", live.observeStreamingDelta(threadKey).value)
        assertTrue(
            "Stale partial stream-* item must be evicted when final assistant_message arrives; items=${snapshot.items.map { it.id }}",
            snapshot.items.none { it.id.startsWith("stream-") },
        )
        assertEquals(listOf("msg-asst-1"), snapshot.items.map { it.id })
        assertEquals(ThreadMessageKind.ASSISTANT, snapshot.items.single().kind)

        val rows = feedController.uiState.value.rows
        assertTrue("Working row must clear after run.finished; rows=$rows", rows.none { it is ThreadFeedRow.Working })
        assertTrue("Thinking row must clear after run.finished; rows=$rows", rows.none { it is ThreadFeedRow.Thinking })
    }

    @Test
    fun cardChangedIdleClosesOpenRunBoundarySoThreadDetailNeverStaysStuckWorking() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val threadKey = "env-mac-1::thr-stuck-1"
        val feedController = ThreadFeedController(threadKey, live, backgroundScope)
        runCurrent()

        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-stuck-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 20L)
                        .put("type", "run.started")
                        .put("runId", "run-stuck")
                        .put("at", "2026-12-20T08:17:00Z"),
                )
                .toString(),
        )
        runCurrent()
        assertTrue(feedController.uiState.value.rows.any { it is ThreadFeedRow.Working })

        // Host publishes card_changed(status = "idle", no activeRunId) when run finishes.
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-stuck-1")
                        .put("title", "근데 디자인")
                        .put("status", "idle")
                        .put("updatedAt", "2026-12-20T08:19:00Z"),
                )
                .toString(),
        )
        runCurrent()

        val rows = feedController.uiState.value.rows
        assertFalse(live.observeThread(threadKey).value!!.isStreaming)
        assertTrue("card_changed(idle) must clear Working row; rows=$rows", rows.none { it is ThreadFeedRow.Working })
        assertTrue("card_changed(idle) must clear Thinking row; rows=$rows", rows.none { it is ThreadFeedRow.Thinking })
    }

    @Test
    fun outOfOrderThreadEventsMergeStrictlyInChronologicalSeqOrder() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val threadKey = "env-mac-1::thr-seq-1"
        live.observeThread(threadKey)
        runCurrent()

        // Newer message (seq 50, 5:15 PM) arrives first
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-seq-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 50L)
                        .put("type", "item.completed")
                        .put("at", "2026-12-20T08:15:00Z")
                        .put("item", JSONObject().put("id", "msg-515").put("type", "assistant_message").put("text", "5:15 PM reply")),
                )
                .toString(),
        )
        // Older message (seq 30, 5:08 PM) arrives late
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "thread_event")
                .put("threadId", "thr-seq-1")
                .put(
                    "line",
                    JSONObject()
                        .put("seq", 30L)
                        .put("type", "item.completed")
                        .put("at", "2026-12-20T08:08:00Z")
                        .put("item", JSONObject().put("id", "msg-508").put("type", "assistant_message").put("text", "5:08 PM older reply")),
                )
                .toString(),
        )
        runCurrent()

        val items = live.observeThread(threadKey).value!!.items
        // Stored newest-first for LazyColumn(reverseLayout = true): index 0 is bottom (newest seq 50).
        assertEquals(listOf("msg-515", "msg-508"), items.map { it.id })
    }

    @Test
    fun assistantRoleIsNeverMisclassifiedAsUserBubble() {
        val explicitRoleAssistant = LiveGoatCoreClientItemParser.parseFlatFeedItem(
            obj = JSONObject()
                .put("seq", 12L)
                .put("id", "msg-a1")
                .put("type", "assistant_input_summary")
                .put("role", "assistant")
                .put("text", "iOS GOAT 2 Native 1.0.0 (2) TestFlight 업로드 완료됐습니다."),
            index = 0,
            timestampLabel = "5:08 PM",
            runId = "run-1",
            tsMs = 1_000L,
        )
        assertNotNull(explicitRoleAssistant)
        assertEquals(ThreadMessageKind.ASSISTANT, explicitRoleAssistant!!.kind)

        val childInput = LiveGoatCoreClientFeedParser.parseLogLine(
            obj = JSONObject()
                .put("seq", 13L)
                .put("type", "input.accepted")
                .put("inputId", "child-1")
                .put("from", JSONObject().put("kind", "child").put("threadId", "thr-child-1"))
                .put("text", "Child thread completed"),
            index = 1,
        )
        assertTrue(childInput == null || childInput.kind != ThreadMessageKind.USER)

        val systemInput = LiveGoatCoreClientFeedParser.parseLogLine(
            obj = JSONObject()
                .put("seq", 14L)
                .put("type", "input.accepted")
                .put("inputId", "sys-1")
                .put("from", JSONObject().put("kind", "system"))
                .put("text", "PR checks updated"),
            index = 2,
        )
        assertTrue(systemInput == null || systemInput.kind != ThreadMessageKind.USER)

        val agentCreatedInput = LiveGoatCoreClientFeedParser.parseLogLine(
            obj = JSONObject()
                .put("seq", 15L)
                .put("type", "input.accepted")
                .put("inputId", "agent-1")
                .put("createdBy", "agent")
                .put("text", "Automated follow-up"),
            index = 3,
        )
        assertTrue(agentCreatedInput == null || agentCreatedInput.kind != ThreadMessageKind.USER)

        val humanInput = LiveGoatCoreClientFeedParser.parseLogLine(
            obj = JSONObject()
                .put("seq", 16L)
                .put("type", "input.accepted")
                .put("inputId", "human-1")
                .put("from", JSONObject().put("kind", "user"))
                .put("text", "Hello from user"),
            index = 4,
        )
        assertNotNull(humanInput)
        assertEquals(ThreadMessageKind.USER, humanInput!!.kind)
    }

    // ---- Area 3: Live Reactivity in Threads Tab + Live Open Terminals ----

    @Test
    fun threadsTabReflectsLiveWorkingWaitingIdleStatusAndIgnoresStaleCacheClobber() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        bridge.shellCards.add(
            NativeShellCardRecord(
                environmentId = "env-mac-1",
                threadId = "thr-react-1",
                title = "Live reactivity thread",
                projectId = "goat2",
                status = "idle",
                sortTsMs = 1_000L,
                unreadCount = 0,
                owned = true,
                subtitle = "Old cached excerpt",
            ),
        )
        val live = attachLiveClient(bridge, dispatcher)
        val vm = ThreadsViewModel(
            coreClient = live,
            scope = backgroundScope,
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
        )
        runCurrent()

        // Live card_changed sets thread to Working with fresh excerpt
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-react-1")
                        .put("title", "Live reactivity thread")
                        .put("status", "running")
                        .put("activeRunId", "run-99")
                        .put("latestAnswerExcerpt", "Running tests now")
                        .put("updatedAt", "2026-12-20T08:20:00Z"),
                )
                .toString(),
        )
        runCurrent()

        // Stale WORKSPACE_INVALIDATED must NOT clobber live Working card back to cached Idle!
        bridge.emitChange(
            NativeClientChange(
                revision = 3L,
                kind = NativeChangeKind.WORKSPACE_INVALIDATED,
                environmentId = "env-mac-1",
            ),
        )
        runCurrent()

        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>().single()
        assertEquals(ThreadListStatus.WORKING, row.status)
        assertEquals("Running tests now", row.thread.lastMessagePreview)
    }

    @Test
    fun liveTerminalsUpdateTerminalsChipCountAndRosterOnOpenAndHostFrames() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()

        val liveAsCore: si.goat.mobile.core.models.GoatCoreClient = live
        val gatedAsCore: si.goat.mobile.core.models.GoatCoreClient = gated
        assertTrue("LiveGoatCoreClient must implement ThreadsTerminalClient", liveAsCore is ThreadsTerminalClient)
        assertTrue("CutoverGatedGoatCoreClient must implement ThreadsTerminalClient", gatedAsCore is ThreadsTerminalClient)

        bridge.rpcResponder = { req ->
            when (req.method) {
                "terminal_open" -> true to JSONObject().put(
                    "terminal",
                    JSONObject()
                        .put("terminalId", "term-claude-1")
                        .put("threadId", "thr-term-1")
                        .put("cwd", "/Users/jun/Developer/goat")
                        .put("title", "Claude Code")
                        .put("live", true),
                ).toString()
                "terminal_list" -> true to JSONObject().put(
                    "terminals",
                    JSONArray().put(
                        JSONObject()
                            .put("terminalId", "term-claude-1")
                            .put("threadId", "thr-term-1")
                            .put("cwd", "/Users/jun/Developer/goat")
                            .put("title", "Claude Code")
                            .put("live", true),
                    ),
                ).toString()
                else -> true to "{}"
            }
        }

        val vm = ThreadsViewModel(
            coreClient = gated,
            scope = backgroundScope,
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
        )
        runCurrent()

        val opened = gated.createTerminalSession("env-mac-1::thr-term-1", "/Users/jun/Developer/goat", "Claude Code")
        assertTrue(opened is CoreValueResult.Success)
        runCurrent()

        assertEquals(1, vm.uiState.value.runningTerminalsCount)
        assertEquals(1, vm.uiState.value.terminalRoster.size)
        assertEquals("term-claude-1", vm.uiState.value.terminalRoster.single().sessionId)

        // Live terminal_exited frame transitions terminal to EXITED and drops running count to 0.
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "terminal_exited")
                .put("subId", "terminal:term-claude-1")
                .put("terminalId", "term-claude-1")
                .put("reason", "exited")
                .put("exitCode", 0)
                .toString(),
        )
        runCurrent()
        assertEquals(0, vm.uiState.value.runningTerminalsCount)

        // Verify parser treats live=false without explicit status string as EXITED.
        val parsed = LiveGoatCoreClientDevParsers.parseTerminalSnapshot(
            JSONObject().put(
                "terminals",
                JSONArray().put(
                    JSONObject()
                        .put("terminalId", "t-dead")
                        .put("threadId", "thr-1")
                        .put("cwd", "/tmp")
                        .put("title", "zsh")
                        .put("live", false),
                ),
            ).toString(),
        )
        assertEquals(TerminalStatus.EXITED, parsed.sessions.single().status)
    }

    // ---- Area 4: Child-Thread Folding (Launch Groups) in Threads Tab ----

    @Test
    fun liveChildThreadsFoldUnderParentWithCrossMachineAndChildrenRollupAndPersistedState() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore())
        val vm = ThreadsViewModel(
            coreClient = live,
            scope = backgroundScope,
            filterStore = filterStore,
        )
        runCurrent()

        // Parent card carries children.{total=3, running=1}; 2 children present (1 local parent, 1 cross-machine launchedBy)
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("id", "thr-parent")
                                .put("title", "Coordinator")
                                .put("status", "idle")
                                .put("children", JSONObject().put("total", 3).put("running", 1))
                                .put("updatedAt", "2026-12-20T08:20:00Z"),
                        )
                        .put(
                            JSONObject()
                                .put("id", "thr-child-local")
                                .put("title", "Local worker")
                                .put("kind", "worker")
                                .put("status", "running")
                                .put("activeRunId", "run-c1")
                                .put("parent", JSONObject().put("threadId", "thr-parent").put("byItemId", "it-1"))
                                .put("updatedAt", "2026-12-20T08:21:00Z"),
                        )
                        .put(
                            JSONObject()
                                .put("id", "thr-child-remote")
                                .put("title", "Remote lane")
                                .put("status", "idle")
                                .put("machine", JSONObject().put("nodeId", "env-linux-2").put("name", "lidge"))
                                .put(
                                    "launchedBy",
                                    JSONObject()
                                        .put("kind", "launch")
                                        .put("threadId", "thr-parent")
                                        .put("environmentId", "env-mac-1")
                                        .put("environmentLabel", "jun's Mac Studio")
                                        .put("threadTitle", "Coordinator"),
                                )
                                .put("updatedAt", "2026-12-20T08:22:00Z"),
                        ),
                )
                .toString(),
        )
        runCurrent()

        // Default collapsed: only parent + LaunchGroupRow are visible; both children are folded!
        val collapsedRows = vm.uiState.value.listItems
        val visibleThreadRows = collapsedRows.filterIsInstance<ThreadListV2Entry.ThreadRow>()
        assertEquals(listOf("env-mac-1::thr-parent"), visibleThreadRows.map { it.thread.id })
        val groupRow = collapsedRows.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertFalse(groupRow.expanded)
        assertEquals(3, groupRow.kindCounts.totalCount)
        assertTrue(
            "Launch group label should reflect rollup breakdown (subthread + subagent) and running=1; actual='${groupRow.label}'",
            groupRow.label.contains("subthread") &&
                groupRow.label.contains("subagent") &&
                groupRow.label.contains("1 working"),
        )

        // Expand launch group: both children appear at depth 1
        vm.toggleLaunchGroup(groupRow.parentKey, expanded = false)
        runCurrent()
        val expandedChildren = vm.uiState.value.listItems
            .filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .filter { it.depth == 1 }
        assertEquals(2, expandedChildren.size)

        // Live card_changed update preserves expanded state!
        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-parent")
                        .put("title", "Coordinator (updated)")
                        .put("status", "idle")
                        .put("children", JSONObject().put("total", 3).put("running", 0))
                        .put("updatedAt", "2026-12-20T08:23:00Z"),
                )
                .toString(),
        )
        runCurrent()
        val afterLiveUpdateGroup = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertTrue("Expanded state must persist across live card_changed updates", afterLiveUpdateGroup.expanded)
    }

    @Test
    fun dynamicPhotoPickerContractReopensCleanlyAcrossSequentialPhotoAttachments() {
        val context = RuntimeEnvironment.getApplication()
        val req = PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)

        // Stateless singleton object guarantees stable reference identity across recompositions.
        val i1 = DynamicPickVisualMediaContract.createIntent(context, DynamicPickVisualMediaInput(req, maxItems = 100))
        val i2 = DynamicPickVisualMediaContract.createIntent(context, DynamicPickVisualMediaInput(req, maxItems = 99))
        val i3 = DynamicPickVisualMediaContract.createIntent(context, DynamicPickVisualMediaInput(req, maxItems = 98))
        val iLast = DynamicPickVisualMediaContract.createIntent(context, DynamicPickVisualMediaInput(req, maxItems = 1))
        assertNotNull(i1)
        assertNotNull(i2)
        assertNotNull(i3)
        assertNotNull(iLast)

        // Stateless parseResult handles both single-URI (intent.data) and multi-URI (intent.clipData).
        val uri1 = android.net.Uri.parse("content://media/picker/1")
        val uri2 = android.net.Uri.parse("content://media/picker/2")
        val singleIntent = android.content.Intent().apply { data = uri1 }
        assertEquals(
            listOf(uri1),
            DynamicPickVisualMediaContract.parseResult(android.app.Activity.RESULT_OK, singleIntent),
        )
        val multiIntent = android.content.Intent().apply {
            clipData = android.content.ClipData.newRawUri("photos", uri1).apply {
                addItem(android.content.ClipData.Item(uri2))
            }
        }
        assertEquals(
            listOf(uri1, uri2),
            DynamicPickVisualMediaContract.parseResult(android.app.Activity.RESULT_OK, multiIntent),
        )
    }

    @Test
    fun loadThreadAttachmentRejectsUnsafePathsAndLoadThreadImageDecodesAssetUrlRelativeUrl() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        runCurrent()

        bridge.rpcResponder = { req ->
            when (req.method) {
                "create_asset_url" -> true to JSONObject()
                    .put("assetUrl", JSONObject().put("relativeUrl", "https://evil.example/leak.png"))
                    .toString()
                "workspace_asset_url" -> true to JSONObject()
                    .put("assetUrl", JSONObject().put("relativeUrl", "/api/assets/tok_ws/diagram.png"))
                    .toString()
                else -> true to "{}"
            }
        }

        val badAtt = live.loadThreadAttachment("env-mac-1", "env-mac-1::thr-1", "att-bad")
        assertTrue("External/untrusted asset URL must be refused", badAtt is HostCallResult.Failure)

        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            """{"type":"card_changed","subId":"sc","card":{"id":"thr-1","title":"Local","cwd":"/Users/jun/repo","status":"idle","updatedAt":"2026-12-20T06:00:00Z"}}""",
        )
        runCurrent()
        live.loadThreadImage("env-mac-1", "env-mac-1::thr-1", "docs/diagram.png")
        assertTrue(
            "Expected workspace_asset_url RPC to be invoked",
            bridge.sentRpcs.any { it.method == "workspace_asset_url" },
        )
    }

    @Test
    fun forwardCompatibleRootPagingShowsChildrenRollupEvenWhenZeroChildrenLoaded() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val live = attachLiveClient(bridge, dispatcher)
        val vm = ThreadsViewModel(
            coreClient = live,
            scope = backgroundScope,
            filterStore = ThreadsFilterStore(InMemoryFleetKeyValueStore()),
        )
        runCurrent()

        bridge.emitInboundFrame(
            "env-mac-1",
            "pen-env-mac-1-1",
            JSONObject()
                .put("type", "card_changed")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-root-paged")
                        .put("title", "Root with unloaded children")
                        .put("status", "idle")
                        .put("children", JSONObject().put("total", 5).put("running", 2))
                        .put("updatedAt", "2026-12-20T08:25:00Z"),
                )
                .toString(),
        )
        runCurrent()

        val group = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single()
        assertEquals("5 subthreads · 2 working", group.label)
    }

    // ---- Perf & Crash Guard Addendum: 120Hz Markdown Memoization + 10+ Older History Pages ----

    @Test
    fun markdownBlockCacheAvoidsReparsingAcross120HzScrollRecyclesAndFeedKeysStayUnique() {
        ThreadMarkdownBlockCache.clearForTests()
        val sample = "## Summary\n- Item one\n- Item two\n```kotlin\nval x = 1\n```"
        val first = ThreadMarkdownBlockCache.getOrParse(sample)
        repeat(120) {
            assertEquals(first, ThreadMarkdownBlockCache.getOrParse(sample))
        }
        assertEquals("Repeated 120Hz recycles must hit LRU cache without re-parsing", 1L, ThreadMarkdownBlockCache.parseCount)

        val msg = ThreadFeedMessage(
            item = ThreadFeedItem("dup-id", ThreadMessageKind.ASSISTANT, "Assistant", "hello", "now"),
            runId = "r1",
            createdAt = 100L,
        )
        val rows = listOf(
            ThreadFeedRow.Message("message:dup-id", msg, showsAssistantMeta = false),
            ThreadFeedRow.Message("message:dup-id", msg, showsAssistantMeta = true),
        )
        val keyed = deduplicateFeedRowKeys(rows)
        assertEquals(2, keyed.map { it.first }.toSet().size)
    }

    @Test
    fun repeatedOlderHistoryPaginationLoadsTwelvePagesWithoutCrashOrDuplicateKeys() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val totalMessages = 120 // 12 pages x 10 messages (seq 1..120)
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") {
                val params = JSONObject(req.paramsJson)
                val before = params.getLong("before")
                val endSeq = minOf(before - 1L, totalMessages.toLong())
                val startSeq = maxOf(1L, endSeq - 9L)
                val lines = JSONArray()
                if (endSeq >= 1L) {
                    for (s in startSeq..endSeq) {
                        lines.put(
                            JSONObject()
                                .put("seq", s)
                                .put("type", "item.completed")
                                .put("at", "2026-12-20T08:00:00Z")
                                .put(
                                    "item",
                                    JSONObject()
                                        .put("id", "msg-$s")
                                        .put("type", if (s % 2L == 1L) "user_message" else "assistant_message")
                                        .put("text", "Message #$s"),
                                ),
                        )
                    }
                }
                true to JSONObject()
                    .put("lines", lines)
                    .put("hasMore", startSeq > 1L)
                    .toString()
            } else {
                true to "{}"
            }
        }

        val live = attachLiveClient(bridge, dispatcher)
        val threadKey = "env-mac-1::thr-pages-12"
        val controller = ThreadFeedController(threadKey, live, backgroundScope)
        runCurrent()

        // Initial page loads seq 111..120; paginate 11 more times down to seq 1!
        repeat(12) {
            assertEquals(CoreActionResult.Accepted, live.loadOlderThreadHistory(threadKey))
            runCurrent()
        }

        val snapshot = live.observeThread(threadKey).value!!
        assertFalse("hasMoreHistory must settle to false at seq 1", snapshot.hasMoreHistory)
        assertEquals(totalMessages, snapshot.items.size)
        // Stored newest-first: index 0 is seq 120, last is seq 1, strictly descending with zero duplicates.
        assertEquals("msg-120", snapshot.items.first().id)
        assertEquals("msg-1", snapshot.items.last().id)
        assertEquals(totalMessages, snapshot.items.map { it.id }.toSet().size)

        val rows = controller.uiState.value.rows
        val keyed = deduplicateFeedRowKeys(rows.asReversed())
        assertEquals(keyed.size, keyed.map { it.first }.toSet().size)
    }
}

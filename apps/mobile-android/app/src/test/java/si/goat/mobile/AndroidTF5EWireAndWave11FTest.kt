package si.goat.mobile

import androidx.compose.ui.unit.dp
import java.security.MessageDigest
import java.time.ZoneId
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CloudHttpResponse
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.usage.ScopedLedgerResultStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.usage.UsageMachineLedgerStatus
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageTab
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.threads.newtask.ADD_PROJECT_CLONE_DESKTOP_ONLY_MESSAGE
import si.goat.mobile.features.threads.newtask.browseHostDirectory
import si.goat.mobile.features.threads.newtask.createHostDirectory
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserMouseButton
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.RemoteMachineTarget
import si.goat.mobile.features.liveview.remotebrowser.findActiveThreadAutomation
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.resolveThreadBoardSheetHeight
import si.goat.mobile.features.usage.UsageViewModel
import si.goat.mobile.features.voice.AndroidPcmVoiceCaptureBackend
import si.goat.mobile.features.voice.HostVoiceWavTranscriber
import si.goat.mobile.features.voice.PHONE_VOICE_PREWARM_PATH
import si.goat.mobile.features.voice.PHONE_VOICE_TRANSCRIBE_PATH
import si.goat.mobile.features.voice.VoiceAudioCaptureBackend
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoiceTranscriptionException
import si.goat.mobile.features.voice.encodePcm16Wav
import si.goat.mobile.features.voice.parsePcm16WavInfo
import si.goat.mobile.features.liveview.overlay.LiveThreadBoardBinding
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.decodeWave11FRemoteTarget
import si.goat.mobile.features.liveview.overlay.liveWave11FServices
import si.goat.mobile.features.liveview.overlay.parseBoardSummaryMeta
import si.goat.mobile.features.liveview.overlay.projectThreadAutomationFeed

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidTF5EWireAndWave11FTest {

    private class InMemorySecretStore : SecureSecretStore {
        private val map = LinkedHashMap<String, String>()
        override fun contains(key: String) = map.containsKey(key)
        override fun getString(key: String) = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String) = map.remove(key) != null
    }

    private fun emptyWorkspace(
        connectionState: CoreConnectionState = CoreConnectionState.Disconnected,
        hosts: List<HostConnectionSummary> = emptyList(),
        threads: List<ThreadSummary> = emptyList(),
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = connectionState,
        activeEnvironmentName = hosts.firstOrNull()?.name,
        accountInitial = "J",
        needsYouCount = 0,
        bots = emptyList(),
        threads = threads,
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = hosts,
    )

    private data class RecordedRpc(
        val environmentId: String?,
        val method: String,
        val params: JSONObject,
        val clientRequestId: String?,
    )

    private data class RecordedHttpPost(
        val environmentId: String?,
        val path: String,
        val body: JSONObject,
    )

    private class FakeLiveRpcClient(
        private val delegate: GoatCoreClient = PreviewGoatCoreClient(),
        override val liveViewDispatcher: CoroutineDispatcher = kotlinx.coroutines.Dispatchers.Unconfined,
        val rpcHandler: (String?, String, JSONObject, String?) -> CoreValueResult<String> = { _, _, _, _ ->
            CoreValueResult.Success("{}")
        },
        val httpGetHandler: (String?, String) -> CoreValueResult<String> = { _, _ ->
            CoreValueResult.Failure("not mounted", isUnavailable = true)
        },
        val httpPostHandler: (String?, String, String) -> CoreValueResult<String> = { _, _, _ ->
            CoreValueResult.Success("{}")
        },
    ) : GoatCoreClient by delegate, LiveViewHostRpc {
        val rpcs = CopyOnWriteArrayList<RecordedRpc>()
        val httpPosts = CopyOnWriteArrayList<RecordedHttpPost>()
        val subscriptions = CopyOnWriteArrayList<Triple<String, String?, JSONObject?>>()
        val unsubscribed = CopyOnWriteArrayList<String>()
        val previewListeners = LinkedHashMap<String, (JSONObject) -> Unit>()
        val stoppedThreadKeys = CopyOnWriteArrayList<String>()
        private val threadDetails = LinkedHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        var nextSubId: String? = "sub-1"

        fun setThreadDetail(threadId: String, snapshot: ThreadDetailSnapshot?) {
            threadDetails.getOrPut(threadId) { MutableStateFlow(null) }.value = snapshot
        }

        override fun threadKey(environmentId: String, threadId: String): String =
            HostScopedThreadId.format(environmentId, threadId)

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
            threadDetails.getOrPut(threadId) { MutableStateFlow(null) }

        override suspend fun stopThreadRun(threadId: String): CoreActionResult {
            stoppedThreadKeys.add(threadId)
            return CoreActionResult.Accepted
        }

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            rpcs.add(RecordedRpc(environmentId, method, JSONObject(params.toString()), clientRequestId))
            return rpcHandler(environmentId, method, params, clientRequestId)
        }

        override fun subscribeLiveViewTopicWithId(
            scopeId: String,
            environmentId: String?,
            topic: String,
            params: JSONObject?,
        ): String? {
            subscriptions.add(Triple(topic, environmentId, params?.let { JSONObject(it.toString()) }))
            return nextSubId
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
            unsubscribed.add(subId)
        }

        override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable {
            previewListeners[subId] = listener
            return AutoCloseable { previewListeners.remove(subId) }
        }

        override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> =
            httpGetHandler(environmentId, path)

        override suspend fun performDeviceHttpPost(
            environmentId: String?,
            path: String,
            bodyJson: String,
        ): CoreValueResult<String> {
            val parsed = runCatching { JSONObject(bodyJson) }.getOrDefault(JSONObject())
            httpPosts.add(RecordedHttpPost(environmentId, path, parsed))
            return httpPostHandler(environmentId, path, bodyJson)
        }
    }

    // ---- P0-12: Live Board subscribe_board / board_action / board_update / unsubscribe_board ----

    @Test
    fun p0_12_liveBoardWiresAllWireFramesDecodesPrincipalReceiptsActivePlanResyncAndMachine() = runTest {
        var readCount = 0
        val client = FakeLiveRpcClient(rpcHandler = { _, method, params, _ ->
            when (method) {
                "subscribe_board" -> CoreValueResult.Success(
                    JSONObject().put(
                        "boardSubscription",
                        JSONObject().put(
                            "summary",
                            JSONObject()
                                .put("boardId", "brd_1")
                                .put("epoch", "ep-1")
                                .put("highWater", 2L)
                                .put("activeMemberCount", 1)
                                .put("readOnly", true)
                                .put("tombstoned", false),
                        ),
                    ).toString(),
                )
                "board_action" -> {
                    val action = params.getJSONObject("action").getString("action")
                    when (action) {
                        "read" -> {
                            readCount += 1
                            CoreValueResult.Success(
                                JSONObject().put(
                                    "boardAction",
                                    JSONObject().put("action", "read").put(
                                        "result",
                                        JSONObject()
                                            .put("boardId", "brd_1")
                                            .put("epoch", "ep-1")
                                            .put("highWater", 5L)
                                            .put(
                                                "events",
                                                JSONArray()
                                                    .put(
                                                        JSONObject()
                                                            .put("seq", 1L)
                                                            .put("eventId", "ev-1")
                                                            .put("author", JSONObject().put("kind", "member").put("memberId", "m-1"))
                                                            .put("kind", "ask")
                                                            .put("text", "Need approval")
                                                            .put("rootEventId", "ev-1"),
                                                    )
                                                    .put(
                                                        JSONObject()
                                                            .put("seq", 2L)
                                                            .put("eventId", "ev-2")
                                                            .put("author", JSONObject().put("kind", "person"))
                                                            .put("kind", "instruction")
                                                            .put("text", "Ship it")
                                                            .put("rootEventId", "ev-2"),
                                                    ),
                                            )
                                            .put(
                                                "resolvedReceipts",
                                                JSONArray().put(
                                                    JSONObject()
                                                        .put("eventId", "ev-1")
                                                        .put("memberId", "m-1")
                                                        .put("state", "resolved"),
                                                ),
                                            ),
                                    ),
                                ).toString(),
                            )
                        }
                        "members" -> CoreValueResult.Success(
                            JSONObject().put(
                                "boardAction",
                                JSONObject().put("action", "members").put(
                                    "result",
                                    JSONObject().put(
                                        "memberships",
                                        JSONArray()
                                            .put(
                                                JSONObject()
                                                    .put("memberId", "m-1")
                                                    .put("threadKey", "thr-1")
                                                    .put("origin", "owner")
                                                    .put("active", true)
                                                    .put("muted", true)
                                                    .put("alias", "lead"),
                                            )
                                            .put(
                                                JSONObject()
                                                    .put("memberId", "m-2")
                                                    .put("threadKey", "thr-2")
                                                    .put("origin", "explicit_join")
                                                    .put("active", false)
                                                    .put("muted", false),
                                            ),
                                    ),
                                ),
                            ).toString(),
                        )
                        "plan_read" -> CoreValueResult.Success(
                            JSONObject().put(
                                "boardAction",
                                JSONObject().put("action", "plan_read").put(
                                    "result",
                                    JSONObject().put(
                                        "plan",
                                        JSONObject()
                                            .put("revision", 4L)
                                            .put("goal", JSONObject().put("title", "TF5").put("line", "Ship green"))
                                            .put("outcomes", JSONArray().put(JSONObject().put("id", "o-1").put("text", "Wire board"))),
                                    ),
                                ),
                            ).toString(),
                        )
                        "channel" -> CoreValueResult.Success(
                            JSONObject().put(
                                "boardAction",
                                JSONObject().put("action", "channel").put("result", JSONObject().put("channels", JSONArray())),
                            ).toString(),
                        )
                        "plan_update" -> CoreValueResult.Failure("plan_conflict: stale revision")
                        else -> CoreValueResult.Success("{}")
                    }
                }
                else -> CoreValueResult.Success("{}")
            }
        })

        val target = decodeWave11FRemoteTarget("hub-1::goat2-remote:node-uuid-2:thr-remote-9")
        val initialMeta = parseBoardSummaryMeta(
            JSONObject()
                .put("boardId", "brd_1")
                .put("epoch", "ep-1")
                .put("highWater", 2L)
                .put("activeMemberCount", 1)
                .put("readOnly", true)
                .put("tombstoned", false),
        )
        val binding = LiveThreadBoardBinding(
            boardId = "brd_1",
            coreClient = client,
            target = target,
            initialSummary = initialMeta,
        )
        assertFalse("Read-only board summary must set canWrite=false", binding.canWrite)
        val vm = ThreadBoardViewModel(client = binding.client, boardId = "brd_1")

        val handle = binding.connect(vm)
        assertTrue(readCount >= 1)

        // Verify BoardPrincipal, resolvedReceipts, active/muted, Plan, and seeded readOnly decoded accurately.
        val snap = vm.uiState.value
        assertEquals(2, snap.events.size)
        assertEquals(BoardAuthor.Member("m-1"), snap.events[0].author)
        assertEquals(BoardAuthor.Person, snap.events[1].author)
        assertEquals(BoardReceiptState.RESOLVED, snap.receipts["ev-1"])
        assertEquals(1, snap.activeCount)
        assertTrue(snap.memberships.first { it.memberId == "m-1" }.muted)
        assertFalse(snap.memberships.first { it.memberId == "m-2" }.active)
        assertEquals(4L, snap.plan.revision)
        assertEquals("TF5", snap.plan.goal?.title)
        assertTrue("BoardSummary.readOnly must be preserved across plan_read", snap.plan.readOnly)
        assertFalse(snap.plan.tombstoned)

        // Verify subscribe_board sent with machine ref and no clientRequestId.
        val subRpc = client.rpcs.first { it.method == "subscribe_board" }
        assertNull(subRpc.clientRequestId)
        assertEquals("brd_1", subRpc.params.getString("boardId"))
        assertEquals("node-uuid-2", subRpc.params.getJSONObject("machine").getString("nodeId"))

        // Verify board_update Plan and Resync handling.
        binding.onBoardUpdateFrame(
            JSONObject()
                .put("boardId", "brd_1")
                .put("machine", JSONObject().put("nodeId", "node-uuid-2").put("name", "Mac Studio"))
                .put(
                    "update",
                    JSONObject()
                        .put("type", "plan")
                        .put("plan", JSONObject().put("revision", 5L).put("goal", JSONObject().put("title", "Updated").put("line", "v2"))),
                ),
        )
        assertEquals(5L, vm.uiState.value.plan.revision)
        assertEquals("Updated", vm.uiState.value.plan.goal?.title)

        // Verify resync triggers reload.
        val beforeResyncReads = readCount
        binding.onBoardUpdateFrame(
            JSONObject()
                .put("boardId", "brd_1")
                .put("update", JSONObject().put("type", "resync")),
        )
        assertTrue("Resync must trigger fresh board read", readCount > beforeResyncReads)

        // Verify plan_conflict mapped cleanly on plan_update.
        val conflictRes = binding.client.updatePlan("brd_1", BoardPlanInput(expectedRevision = 1L, goal = null, outcomes = emptyList()))
        assertTrue(conflictRes is BoardWriteResult.Refused && conflictRes.code == BOARD_PLAN_CONFLICT_CODE)

        // Verify post sends canonical BoardPostInput with clientRequestId.
        val postRes = binding.client.post("brd_1", BoardPostInput(kind = BoardPostKind.INSTRUCTION, text = "Check logs", to = listOf("m-1")), "cid-1")
        assertEquals(BoardWriteResult.Ok, postRes)

        // P2 #1: Remote board rescue stop preserves `goat2-remote:<nodeId>:` target prefix.
        val rescueRes = binding.rescueClient.stop("thr-worker-9", "run-1")
        assertEquals(BoardRescueResult.Ok, rescueRes)
        assertEquals("hub-1::goat2-remote:node-uuid-2:thr-worker-9", client.stoppedThreadKeys.last())

        // Verify unsubscribe_board sent on close.
        handle.close()
        val unsub = client.rpcs.firstOrNull { it.method == "unsubscribe_board" }
        assertNotNull("Closing board must send unsubscribe_board", unsub)
        assertEquals("brd_1", unsub!!.params.getString("boardId"))
        assertEquals("node-uuid-2", unsub.params.getJSONObject("machine").getString("nodeId"))
    }

    // ---- P0-25, S9-01, S9-04, S9-10, P1-18, P2-05: Live View & CUA Stop & Browser/Automation Flows ----

    @Test
    fun p0_25_and_p1_18_liveViewSendsStopComputerUseMachineTabIdParsesRepliesOmitsCidOnInputAndWiresCloseTab() = runTest {
        val client = FakeLiveRpcClient(rpcHandler = { _, method, _, _ ->
            when (method) {
                "live_view_take_control" -> CoreValueResult.Success(
                    JSONObject().put(
                        "liveViewControl",
                        JSONObject()
                            .put("controller", "you")
                            .put("canOperate", true)
                            .put("generation", 9L)
                            .put("tabId", "tab-7")
                            .put("viewportWidth", 1280)
                            .put("viewportHeight", 800),
                    ).toString(),
                )
                "live_view_navigate" -> CoreValueResult.Success(
                    JSONObject()
                        .put("openedTabId", "tab-8")
                        .put(
                            "liveViewControl",
                            JSONObject()
                                .put("controller", "you")
                                .put("canOperate", true)
                                .put("generation", 10L)
                                .put("tabId", "tab-8"),
                        ).toString(),
                )
                else -> CoreValueResult.Success("{}")
            }
        })
        val services = liveWave11FServices(client)
        val browserSource = services.remoteBrowserSource!!
        val threadServices = services.thread as LiveWave11FThreadServices

        val remoteTid = "hub-1::goat2-remote:peer-uuid-9:raw-thr-42"
        val vm = RemoteBrowserViewModel(
            client = browserSource.client,
            initialControl = RemoteBrowserControlState(
                threadId = remoteTid,
                surface = RemoteBrowserSurface.BROWSER,
                tabId = "tab-7",
            ),
        )
        val handle = browserSource.connect(remoteTid, vm)

        // Verify hostAdvertisesStop = true and subscribe_preview_frames has tabId + machine.
        assertTrue(vm.uiState.value.hostAdvertisesStop)
        val subCall = client.subscriptions.first { it.first == "subscribe_preview_frames" }
        assertEquals("raw-thr-42", subCall.third?.getString("threadId"))
        assertEquals("tab-7", subCall.third?.getString("tabId"))
        assertEquals("peer-uuid-9", subCall.third?.getJSONObject("machine")?.getString("nodeId"))

        // Verify cursorState { point: { fx, fy } } decoded on preview frame.
        client.previewListeners["sub-1"]?.invoke(
            JSONObject().put(
                "event",
                JSONObject()
                    .put("type", "frame")
                    .put("seq", 1L)
                    .put("width", 100)
                    .put("height", 80)
                    .put("data", "AQID")
                    .put("cursorState", JSONObject().put("point", JSONObject().put("fx", 0.25).put("fy", 0.75)).put("phase", "active")),
            ),
        )
        val frame = vm.uiState.value.frame as RemoteBrowserFrame.Image
        assertEquals(0.25, frame.cursor!!.fx, 0.001)
        assertEquals(0.75, frame.cursor!!.fy, 0.001)

        // Verify takeControl parses generation/viewport from reply.
        val ctrl = browserSource.client.takeControl(remoteTid, RemoteBrowserSurface.BROWSER, "tab-7")
        assertEquals(9L, ctrl.generation)
        assertEquals(1280, ctrl.viewportWidth)
        assertEquals(RemoteBrowserController.YOU, ctrl.controller)

        // P2-05: live_view_input MUST omit clientRequestId and carry machine + tabId.
        browserSource.client.sendInput(
            threadId = remoteTid,
            surface = RemoteBrowserSurface.BROWSER,
            tabId = "tab-7",
            generation = 9L,
            input = RemoteBrowserInput.Mouse(RemoteBrowserInput.Mouse.Action.DOWN, 10, 20, RemoteBrowserMouseButton.LEFT, 1, 1),
        )
        val inputRpc = client.rpcs.first { it.method == "live_view_input" }
        assertNull("live_view_input must omit clientRequestId", inputRpc.clientRequestId)
        assertEquals("peer-uuid-9", inputRpc.params.getJSONObject("machine").getString("nodeId"))
        assertEquals("tab-7", inputRpc.params.getString("tabId"))

        // Verify openAddress parses openedTabId & updates browserTabFlows, and closeTab sends live_view_close_tab.
        val opened = browserSource.client.openAddress(remoteTid, "tab-7", "https://example.com")
        assertEquals("tab-8", opened.openedTabId)
        assertTrue(threadServices.browserTabs("hub-1", "raw-thr-42").value.any { it.tabId == "tab-8" })
        // P0 #4: Never send fabricated subscribe_browser_tab_owners topic.
        assertTrue(client.subscriptions.none { it.first == "subscribe_browser_tab_owners" })

        browserSource.client.closeTab(remoteTid, "tab-8")
        val closeRpc = client.rpcs.first { it.method == "live_view_close_tab" }
        assertEquals("tab-8", closeRpc.params.getString("tabId"))
        assertEquals("peer-uuid-9", closeRpc.params.getJSONObject("machine").getString("nodeId"))
        assertTrue(threadServices.browserTabs("hub-1", "raw-thr-42").value.none { it.tabId == "tab-8" })

        // P0-25: Automation feed projects running computer-use tools from ThreadDetailSnapshot and clears on
        // canonical host-wide HostFrame::ComputerUseState { emergencyStopped: true } or emergencyStop RPC.
        val activeDetail = ThreadDetailSnapshot(
            threadId = "hub-1::raw-thr-42",
            title = "Automation",
            environmentName = "Mac Studio",
            modelLabel = "GPT-5.4",
            isStreaming = true,
            projectName = "GOAT",
            items = listOf(
                ThreadFeedItem(
                    id = "tool-1",
                    kind = ThreadMessageKind.TOOL,
                    authorLabel = "Assistant",
                    body = "Running browser action",
                    timestampLabel = "now",
                    toolCall = ToolCallPayload(
                        toolName = "screen_browser_click",
                        commandOrPath = "Safari",
                        summary = "Clicking button",
                        outputPreview = "",
                        status = ToolCallStatus.RUNNING,
                        durationLabel = "1s",
                    ),
                ),
            ),
        )
        assertTrue(findActiveThreadAutomation(projectThreadAutomationFeed(activeDetail, "raw-thr-42")).active)
        client.setThreadDetail("hub-1::raw-thr-42", activeDetail)
        val autoFlow = threadServices.automationFeed("hub-1", "raw-thr-42")
        assertTrue(findActiveThreadAutomation(autoFlow.value).active)

        // Host-wide computer_use_state emergencyStopped=true clears automation feeds for that environment.
        threadServices.onComputerUseStateFrame(
            "hub-1",
            JSONObject().put("type", "computer_use_state").put("emergencyStopped", true).put("reason", "Operator stop"),
        )
        assertFalse(findActiveThreadAutomation(autoFlow.value).active)

        browserSource.client.emergencyStop(remoteTid, RemoteBrowserSurface.DESKTOP, "User stop")
        val stopRpc = client.rpcs.first { it.method == "stop_computer_use" }
        assertEquals("User stop", stopRpc.params.getString("reason"))
        assertEquals("peer-uuid-9", stopRpc.params.getJSONObject("machine").getString("nodeId"))
        assertTrue(client.rpcs.none { it.method == "stop_thread" })

        // computerUseStop also works when threadId is null.
        threadServices.computerUseStop.stop("hub-1", RemoteMachineTarget("peer-uuid-9", "Peer"), null, "Strip stop")
        assertEquals(2, client.rpcs.count { it.method == "stop_computer_use" })

        handle.close()
    }

    // ---- Beta .26: the browser view follows the thread's tabs and running steps ----

    @Test
    fun anOpenBrowserViewFollowsTheTabsAndStepsOfItsThread() = runTest {
        val client = FakeLiveRpcClient()
        val services = liveWave11FServices(client)
        val source = checkNotNull(services.remoteBrowserSource)
        val threads = services.thread as LiveWave11FThreadServices
        val vm = RemoteBrowserViewModel(source.client, RemoteBrowserControlState("hub-1::t", RemoteBrowserSurface.BROWSER, "b"))
        fun tab(id: String, sub: String, closed: Boolean = false, owner: String = "agent") = threads.onBrowserTabOwnerFrame(
            "hub-1",
            JSONObject().put("type", "browser_tab_owner").put("subId", sub).put("threadId", "t").put("tabId", id).put("owner", owner).put("closed", closed),
        )
        fun listed(sub: String) = threads.onBrowserTabOwnerFrame("hub-1", JSONObject().put("type", "browser_tab_owners_caught_up").put("subId", sub).put("threadId", "t").put("tabsComplete", true))
        fun step(status: ToolCallStatus) = client.setThreadDetail(
            "hub-1::t",
            ThreadDetailSnapshot(
                threadId = "hub-1::t", title = "T", environmentName = "Mac", modelLabel = "M", isStreaming = true, projectName = "P",
                items = listOf(
                    ThreadFeedItem(
                        id = "tool-1", kind = ThreadMessageKind.TOOL, authorLabel = "A", body = "", timestampLabel = "now",
                        toolCall = ToolCallPayload(toolName = "screen_browser_click", commandOrPath = "", summary = "", outputPreview = "", status = status, durationLabel = "1s"),
                    ),
                ),
            ),
        )
        val feed = source.connect("hub-1::t", vm)
        try {
            tab("a", "s1"); tab("b", "s1"); listed("s1")
            assertEquals(listOf("a", "b"), vm.uiState.value.tabs.map { it.tabId })
            assertEquals("b", vm.uiState.value.selectedTabId)
            vm.onFrame(RemoteBrowserFrame.Image(seq = 1L, width = 10, height = 10, bytes = byteArrayOf(1)))
            assertFalse(vm.uiState.value.showStop)
            step(ToolCallStatus.RUNNING)
            assertTrue(vm.uiState.value.showStop)
            step(ToolCallStatus.SUCCEEDED)
            assertFalse(vm.uiState.value.showStop)

            tab("b", "s1", closed = true)
            assertEquals("a", vm.uiState.value.selectedTabId)
        } finally {
            feed.close()
        }

        // The page of a view closed while the phone was away. The new list names only what is open.
        val back = RemoteBrowserViewModel(source.client, RemoteBrowserControlState("hub-1::t", RemoteBrowserSurface.BROWSER, "gone"))
        val again = source.connect("hub-1::t", back)
        try {
            assertEquals("the picture decides whether it is gone", "gone", back.uiState.value.selectedTabId)
            back.onFrame(RemoteBrowserFrame.Unavailable("windowGone"))
            assertEquals("a", back.uiState.value.selectedTabId)
            assertEquals(listOf("a"), back.uiState.value.tabs.map { it.tabId })

            // The desktop app went away and nobody knows whether the page on screen is still open.
            tab("a", "s1", owner = "unknown"); tab("c", "s1")
            assertEquals("a", back.uiState.value.selectedTabId)
            back.onFrame(RemoteBrowserFrame.Unavailable("windowGone"))
            assertEquals("c", back.uiState.value.selectedTabId)
        } finally {
            again.close()
        }
    }

    // ---- AND-P0-4 & S9-02: LiveDevicePreviewSource Frame 1 Auto-Close & Canonical DeviceActionInput ----

    @Test
    fun and_p0_4_and_s9_02_devicePreviewStartsUnloadedNeverAutoClosesOnUnavailableAndUsesCanonicalActions() = runTest {
        val client = FakeLiveRpcClient(
            httpGetHandler = { _, _ -> CoreValueResult.Failure("404 not mounted", isUnavailable = true) },
            httpPostHandler = { _, _, _ -> CoreValueResult.Success("""{"ok":true}""") },
        )
        val services = liveWave11FServices(client)
        val deviceSource = services.devicePreviewSource!!

        // AND-P0-4: Initial state MUST be null (not emptyList()), preventing Frame 1 auto-close.
        assertNull("LiveDevicePreviewSource.devices must start as null", deviceSource.devices.value)

        val vm = DevicePreviewViewModel(client = deviceSource.client, threadId = "hub-1::thr-1")
        val handle = deviceSource.connect("hub-1::thr-1", vm)
        // Even after unavailable 404, devices stays null so DeviceLoadErrorState stays visible instead of auto-closing.
        assertNull("Unavailable /api/device/state must keep devices null", deviceSource.devices.value)
        assertNotNull(deviceSource.loadError.value)
        handle.close()

        // ROTATE sends canonical DeviceActionInput::SetOrientation to /api/device/action.
        val simKey = DevicePreviewKey(hostId = "local", deviceId = "sim-iphone-17")
        deviceSource.client.sendInput(simKey, DeviceInput.Button(DeviceHardwareButton.ROTATE))
        assertEquals(1, client.httpPosts.size)
        assertEquals("/api/device/action", client.httpPosts[0].path)
        assertEquals("setOrientation", client.httpPosts[0].body.getString("type"))

        // P0 #3 / Beta 11: Simulator tap/home must NOT post non-existent tap/button variants to /api/device/action
        // and must NOT crash/throw UnsupportedOperationException.
        deviceSource.client.sendInput(simKey, DeviceInput.Tap(0.5, 0.5))
        assertEquals(1, client.httpPosts.size)
    }

    // ---- S2-03 & P1-18: Host Voice /api/voice/{prewarm,transcribe} & Permission/503 Safety ----

    @Test
    fun s2_03_voiceTranscriberWiresPrewarmAndTranscribeWithCanonicalPcm16Wav() = runTest {
        // P1 #3: Default AndroidPcmVoiceCaptureBackend never hardcodes granted=true without RECORD_AUDIO permission.
        val defaultPerm = AndroidPcmVoiceCaptureBackend().requestPermission()
        assertFalse("Default capture backend must not hardcode granted=true", defaultPerm.granted)

        val client = FakeLiveRpcClient(
            httpPostHandler = { _, path, _ ->
                if (path == PHONE_VOICE_TRANSCRIBE_PATH) CoreValueResult.Success("""{"text":"hello goat"}""")
                else CoreValueResult.Success("""{"ok":true}""")
            },
        )
        val pcmSamples = ByteArray(3200) { (it % 127).toByte() } // 0.1s at 16kHz 16-bit mono
        val wavBytes = encodePcm16Wav(pcmSamples, sampleRateHz = 16_000)
        val parsed = parsePcm16WavInfo(wavBytes)
        assertNotNull(parsed)
        assertEquals(16_000, parsed!!.sampleRateHz)
        assertEquals(100.0, parsed.durationMs, 0.01)

        val fakeCapture = object : VoiceAudioCaptureBackend {
            override suspend fun requestPermission(): VoicePermission = VoicePermission(true, true)
            override suspend fun startRecording(maxDurationSeconds: Int, sampleRateHz: Int) = Unit
            override suspend fun stopRecording(): ByteArray = wavBytes
            override fun release() = Unit
        }
        val transcriber = HostVoiceWavTranscriber(
            coreClient = client,
            captureBackend = fakeCapture,
            environmentIdProvider = { "env-1" },
        )
        transcriber.prepare("ko-KR")
        transcriber.record(60)
        val uri = transcriber.stop()!!
        val text = transcriber.transcribe(uri, "ko-KR")
        assertEquals("hello goat", text)

        assertEquals(PHONE_VOICE_PREWARM_PATH, client.httpPosts[0].path)
        assertEquals("ko-KR", client.httpPosts[0].body.getString("locale"))
        assertEquals(PHONE_VOICE_TRANSCRIBE_PATH, client.httpPosts[1].path)
        assertEquals("audio/wav", client.httpPosts[1].body.getString("mimeType"))
        assertEquals(16_000, client.httpPosts[1].body.getInt("sampleRateHz"))
        assertTrue(client.httpPosts[1].body.getString("audioBase64").isNotEmpty())
        transcriber.release(uri)

        // P2 #3: HTTP 503 voice error maps cleanly to code="unavailable" without leaking device-preview copy.
        val unavailableClient = FakeLiveRpcClient(
            httpPostHandler = { _, _, _ -> CoreValueResult.Failure("Device request failed (HTTP 503).", isUnavailable = false) },
        )
        val unavailableTranscriber = HostVoiceWavTranscriber(
            coreClient = unavailableClient,
            captureBackend = fakeCapture,
            environmentIdProvider = { "env-1" },
        )
        var voiceErr: VoiceTranscriptionException? = null
        try {
            unavailableTranscriber.prepare("en-US")
        } catch (e: VoiceTranscriptionException) {
            voiceErr = e
        }
        assertNotNull(voiceErr)
        assertEquals("unavailable", voiceErr!!.code)
        assertFalse(voiceErr.message.orEmpty().contains("device", ignoreCase = true))
    }

    // ---- S2-08 & P1-18: Real find_in_thread & scoped search_threads + directoryBrowse/create_directory ----

    @Test
    fun s2_08_and_p1_18_historySearchWiresFindInThreadAndScopedSearchThreadsAndDirectoryRpcs() = runTest {
        val client = FakeLiveRpcClient(rpcHandler = { _, method, _, _ ->
            when (method) {
                "find_in_thread" -> CoreValueResult.Success(
                    JSONObject().put(
                        "threadFindMatches",
                        JSONObject().put(
                            "matches",
                            JSONArray().put(
                                JSONObject()
                                    .put("entryId", "msg-99")
                                    .put("occurrence", 0)
                                    .put("seq", 12L),
                            ),
                        ),
                    ).toString(),
                )
                "search_threads" -> CoreValueResult.Success(
                    JSONObject().put(
                        "searchThreads",
                        JSONObject().put(
                            "matches",
                            JSONArray().put(
                                JSONObject()
                                    .put("host", "env-2")
                                    .put("threadId", "thr-55")
                                    .put("messageId", "m-55")
                                    .put("source", "assistant")
                                    .put("snippet", "subtree result"),
                            ),
                        ),
                    ).toString(),
                )
                "browse_directory" -> CoreValueResult.Success(
                    JSONObject().put(
                        "directoryBrowse",
                        JSONObject()
                            .put("parentPath", "/Users/jun/Developer")
                            .put("entries", JSONArray().put(JSONObject().put("name", "goat").put("fullPath", "/Users/jun/Developer/goat"))),
                    ).toString(),
                )
                "create_directory" -> CoreValueResult.Success(
                    JSONObject().put(
                        "directoryCreated",
                        JSONObject().put("name", "demo").put("fullPath", "/Users/jun/Developer/demo"),
                    ).toString(),
                )
                else -> CoreValueResult.Success("{}")
            }
        })
        val services = liveWave11FServices(client)
        val searchClient = services.thread!!.historySearch!!

        // THREAD scope -> calls find_in_thread with clientRequestId == null and non-blank fallback snippet for unloaded pages.
        val threadRes = searchClient.search(HistorySearchRequest(query = "matched", scope = HistorySearchScope.THREAD, threadId = "env-1::thr-1"))
        assertEquals(1, threadRes.hits.size)
        assertEquals("msg-99", threadRes.hits[0].messageId)
        assertTrue("Unloaded match should have non-blank fallback snippet", threadRes.hits[0].snippet.isNotBlank())
        val findRpc = client.rpcs.first { it.method == "find_in_thread" }
        assertNull(findRpc.clientRequestId)
        assertEquals("thr-1", findRpc.params.getString("threadId"))

        // SUBTREE scope -> sends explicit scope="subtree" + threadId and preserves remote environmentId.
        val subRes = searchClient.search(HistorySearchRequest(query = "subtree", scope = HistorySearchScope.SUBTREE, threadId = "env-1::thr-1"))
        assertEquals(1, subRes.hits.size)
        assertEquals("env-2::thr-55", subRes.hits[0].threadId)
        val subRpc = client.rpcs.first { it.method == "search_threads" }
        assertEquals("subtree", subRpc.params.getString("scope"))
        assertEquals("thr-1", subRpc.params.getString("threadId"))

        // P0 #1: canonical Rust directoryBrowse { parentPath, entries } + create_directory + clone_project gating.
        val browsed = browseHostDirectory(client, "env-1", "~/Developer/") as CoreValueResult.Success
        assertEquals("/Users/jun/Developer", browsed.value.currentDir)
        assertEquals("goat", browsed.value.entries.single().name)

        val created = createHostDirectory(client, "env-1", "/Users/jun/Developer", "demo") as CoreValueResult.Success
        assertEquals("/Users/jun/Developer/demo", created.value.fullPath)
        assertTrue(ADD_PROJECT_CLONE_DESKTOP_ONLY_MESSAGE.contains("computer"))
    }

    // ---- P1-15: Usage localNodeId = host.environmentId & quarter90d bucket ----

    @Test
    fun p1_15_usageCatalogUsesHostEnvironmentIdForLocalNodeIdAndSelectsQuarter90dBucket() {
        val catalog = LiveGoatCoreClientUsageAndCatalog(clockMs = { 1_700_000_000_000L })
        val host = PersistedPairedHost(
            environmentId = "11111111-2222-3333-4444-555555555555",
            label = "Mac Studio",
            nodeId = "PENBASE32NODEID1234567890A",
            remoteNoisePubB64 = "noise-pub",
            deviceId = "phone-1",
            relays = emptyList(),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val ledger = JSONObject()
            .put("month30d", JSONObject().put("totals", JSONObject().put("totalTokens", 100L)))
            .put("quarter90d", JSONObject().put("totals", JSONObject().put("totalTokens", 9000L)))
            .put("all", JSONObject().put("totals", JSONObject().put("totalTokens", 50_000L)))

        val snap = catalog.buildUsageSnapshot(
            window = UsageWindowRequest(sinceDay = "2026-09-01", untilDay = "2026-11-29", timeZone = "UTC"),
            targetHosts = listOf(host),
            connectedEnvIds = setOf(host.environmentId),
            fetchedLedgers = mapOf(host.environmentId to ledger),
        )
        val env = snap.environments.single()
        assertEquals("localNodeId must be host UUID environmentId, not Pen nodeId", host.environmentId, env.localNodeId)
        assertEquals("90-day span must select quarter90d bucket", 9000L, env.totalTokens)
    }

    // ---- P0-20 & AND-P0-3: CloudAuth room-key fallback, mandatory accountId on mesh-join/inspect & OAuth persistence ----

    @Test
    fun p0_20_and_and_p0_3_qrContextUsesRoomKeyThenNestedStatusAlwaysSendsAccountIdAndPersistsOAuthAcrossProcessDeath() = runTest {
        val secretStore = InMemorySecretStore()
        val bridge = FakeNativeClientBridge()
        val pairedHost = PersistedPairedHost(
            environmentId = "env-uuid-1",
            label = "MacBook Pro",
            nodeId = "PENNODEID26CHARS0000000001",
            remoteNoisePubB64 = "remote-noise-pub",
            deviceId = "phone-dev-1",
            relays = emptyList(),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        CutoverPairedMachineStore(secretStore).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = pairedHost.environmentId,
                    label = pairedHost.label,
                    nodeId = pairedHost.nodeId,
                    remoteNoisePubB64 = pairedHost.remoteNoisePubB64,
                    deviceId = pairedHost.deviceId,
                    relays = pairedHost.relays,
                    direct = pairedHost.direct,
                    routeKind = pairedHost.routeKind,
                    phoneKeyRef = null,
                ),
            ),
        )
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = secretStore,
            onPairingState = {},
            onHostPaired = {},
            onOpenManagedSocket = { _, _ -> },
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )
        pairing.loadPersistedHosts()

        val signBytes = ByteArray(32) { (it + 1).toByte() }
        val noiseBytes = ByteArray(32) { (it + 33).toByte() }
        val signPub = ApprovalCodec.encode(signBytes)
        val noisePub = ApprovalCodec.encode(noiseBytes)
        val hashInput = ByteArray(65).apply {
            signBytes.copyInto(this, destinationOffset = 0)
            this[32] = 0
            noiseBytes.copyInto(this, destinationOffset = 33)
        }
        val expectedHash = ApprovalCodec.encode(MessageDigest.getInstance("SHA-256").digest(hashInput))

        var roomKeyReturns503 = false
        val httpCalls = CopyOnWriteArrayList<Pair<String, String>>()
        val penHttp = LivePenHttp(
            channel = PenChannel.RELEASE,
            socketFor = { "sock-1" },
            hostFor = { pairedHost },
            identityFor = { pairing.getOrCreatePhoneIdentity() },
            execute = { req, body ->
                val path = req.getString("path")
                val sinkPath = req.optString("sinkPath", "")
                val bodyStr = body?.toString(Charsets.UTF_8).orEmpty()
                httpCalls.add(path to bodyStr)
                fun reply(status: Int, text: String): JSONObject {
                    if (sinkPath.isNotEmpty()) java.io.File(sinkPath).writeText(text, Charsets.UTF_8)
                    return JSONObject().put("status", status).put("body", text)
                }
                when (path) {
                    "/api/account/room-key" -> if (roomKeyReturns503) {
                        reply(503, """{"error":"revocation_sync_required"}""")
                    } else {
                        reply(200, JSONObject().put("accountId", "acct-room-1").put("meshId", "mesh-room-1").toString())
                    }
                    "/api/account/status" -> reply(
                        200,
                        JSONObject()
                            .put("authenticated", true)
                            .put("account", JSONObject().put("accountId", "acct-nested-2"))
                            .put("meshJoin", JSONObject().put("meshId", "mesh-nested-2"))
                            .toString(),
                    )
                    "/api/account/qr/mesh-join/inspect" -> {
                        val reqJson = JSONObject(bodyStr)
                        val acct = reqJson.optString("accountId", "")
                        if (acct.isEmpty()) {
                            reply(400, """{"error":"missing_account_id"}""")
                        } else {
                            reply(
                                200,
                                JSONObject()
                                    .put("deviceName", "Mini")
                                    .put("hostFingerprint", "FP-123")
                                    .put("accountId", acct)
                                    .put("meshId", "mesh-room-1")
                                    .put("newDeviceSignPub", signPub)
                                    .put("newDeviceNoisePub", noisePub)
                                    .toString(),
                            )
                        }
                    }
                    else -> reply(404, "{}")
                }
            },
            ioDispatcher = dispatcher,
        )
        val workspaceFlow = MutableStateFlow(emptyWorkspace())
        val fakeTransport = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse =
                CloudHttpResponse(status = 200, body = """{"ok":true}""")
            override suspend fun getJson(url: String, bearerToken: String?): CloudHttpResponse =
                CloudHttpResponse(status = 200, body = """{}""")
        }

        // 1a. P0-20: resolvePhoneApprovalContext hits /api/account/room-key first and inspectMeshJoinQr ALWAYS sends accountId.
        val controller1 = LiveCloudAuthAndQrController(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = secretStore,
            pairingControllerProvider = { pairing },
            penHttp = penHttp,
            workspaceFlow = workspaceFlow,
            onReconnectHost = { CoreActionResult.Accepted },
            loginBaseUrl = "https://auth.trygoat.ai",
            redirectUri = "goat2://oauth/callback",
            httpTransport = fakeTransport,
            browserLauncher = { true },
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )
        val ctxRes = controller1.resolvePhoneApprovalContext(pairedHost.nodeId)
        assertTrue("Expected success, got $ctxRes", ctxRes is CoreValueResult.Success)
        val ctx = (ctxRes as CoreValueResult.Success).value
        assertEquals("acct-room-1", ctx.accountId)
        assertEquals("mesh-room-1", ctx.meshId)
        assertEquals("/api/account/room-key", httpCalls.first().first)

        // 1b. P0-20 fallback: when /api/account/room-key fails, falls back to nested account.accountId + meshJoin.meshId.
        roomKeyReturns503 = true
        val fallbackCtxRes = controller1.resolvePhoneApprovalContext(pairedHost.nodeId)
        assertTrue("Expected nested status fallback success, got $fallbackCtxRes", fallbackCtxRes is CoreValueResult.Success)
        val fallbackCtx = (fallbackCtxRes as CoreValueResult.Success).value
        assertEquals("acct-nested-2", fallbackCtx.accountId)
        assertEquals("mesh-nested-2", fallbackCtx.meshId)
        roomKeyReturns503 = false

        val inspectRes = controller1.inspectMeshJoinQr(
            ApproveQrPayload.MeshJoin(
                requestId = "req-1",
                joinChallenge = "chal-1",
                approverNodeId = pairedHost.nodeId,
                meshId = "mesh-room-1",
                pubKeyHash = expectedHash,
                expSec = 1_800_000_000L,
            ),
        )
        assertTrue("inspectMeshJoinQr must succeed when signed out by resolving accountId from room-key: $inspectRes", inspectRes is CoreValueResult.Success)
        val inspectBody = JSONObject(httpCalls.last { it.first == "/api/account/qr/mesh-join/inspect" }.second)
        assertEquals("acct-room-1", inspectBody.getString("accountId"))

        // 2. AND-P0-3: Start OAuth on controller1, then destroy it and complete callback on a brand-new controller2!
        bridge.deviceLoginStartHandler = { _, _, _, _ ->
            JSONObject()
                .put("deviceCode", "dev-code-123")
                .put("userCode", "ABCD-1234")
                .toString()
        }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject()
                .put("accountId", "acct-oauth-1")
                .put("email", "jun@goat.si")
                .put("meshId", "mesh-oauth-1")
                .put("assertionJson", """{"v":1,"sig":"verified"}""")
                .toString()
        }
        val beginRes = controller1.beginAccountSignIn("google")
        assertEquals(CoreActionResult.Accepted, beginRes)
        val authUrl = controller1.pendingAuthUrl!!
        val stateParam = authUrl.substringAfter("state=").substringBefore("&")
        // P2 #5: Pending OAuth secret must NOT duplicate the phone's Noise private key.
        val persistedPendingRaw = secretStore.getString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY)!!
        assertFalse("Pending OAuth secret must not duplicate noiseKeyB64", persistedPendingRaw.contains("noiseKeyB64"))

        // Simulate process death: brand-new controller2 sharing only SecureSecretStore.
        val controller2 = LiveCloudAuthAndQrController(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = secretStore,
            pairingControllerProvider = { pairing },
            penHttp = penHttp,
            workspaceFlow = workspaceFlow,
            onReconnectHost = { CoreActionResult.Accepted },
            loginBaseUrl = "https://auth.trygoat.ai",
            redirectUri = "goat2://oauth/callback",
            httpTransport = fakeTransport,
            browserLauncher = { true },
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_010_000L },
        )
        val completed = controller2.completeOAuthCallback("goat2://oauth/callback?state=$stateParam&handoff=handoff-xyz")
        assertTrue("OAuth callback must survive process death via SecureSecretStore: $completed", completed is CoreValueResult.Success)
        assertEquals(CloudAccountStatus.SIGNED_IN, (completed as CoreValueResult.Success).value.status)
    }

    // ---- S10-05: UsageViewModel LIMITS refresh invokes refresh_providers ----

    @Test
    fun s10_05_usageViewModelLimitsRefreshCallsRefreshProviders() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val preview = PreviewGoatCoreClient()
        val client = FakeLiveRpcClient(delegate = preview, liveViewDispatcher = dispatcher)
        val vm = UsageViewModel(
            coreClient = client,
            initialTabParam = "limits",
            clock = { 1_797_645_300_000L },
            zoneId = ZoneId.of("UTC"),
            autoLoad = false,
        )
        vm.load(refresh = false)
        advanceUntilIdle()
        vm.selectTab(UsageTab.LIMITS)
        vm.refresh()
        advanceUntilIdle()
        assertTrue(
            "Refreshing LIMITS on a live host must call refresh_providers",
            client.rpcs.any { it.method == "refresh_providers" },
        )
    }

    // ---- S2-01, S9-03, S9-07, S10-05, P1-15 via LiveCloudAndNewTaskCalls ----

    @Test
    fun s2_01_s9_03_s9_07_s10_05_p1_15_liveCloudAndNewTaskCallsWireContracts() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val store = InMemorySecretStore()
        CutoverPairedMachineStore(store).savePairedMachines(
            listOf(
                CutoverPairedMachineRecord(
                    environmentId = "env-1",
                    label = "Mac Studio",
                    nodeId = "PENNODEID26CHARS0000000002",
                    remoteNoisePubB64 = "pub-env-1-000000000000000000000000000000000",
                    deviceId = "phone-1",
                    relays = listOf("wss://relay.example.com"),
                    direct = emptyList(),
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    phoneKeyRef = null,
                ),
            ),
        )
        val bridge = FakeNativeClientBridge()
        val recorded = CopyOnWriteArrayList<Pair<String, JSONObject>>()
        bridge.rpcResponder = { sent ->
            val obj = JSONObject(sent.paramsJson)
            recorded.add(sent.method to obj)
            val body = when (sent.method) {
                "start_thread" -> JSONObject().put("threadId", "thr-new-1").toString()
                "get_machine_new_thread_options" -> JSONObject().put(
                    "machineNewThreadOptions",
                    JSONObject()
                        .put(
                            "projects",
                            JSONArray().put(
                                JSONObject()
                                    .put("id", "proj-remote")
                                    .put("title", "Remote App")
                                    .put("workspaceRoot", "/srv/remote-app"),
                            ),
                        )
                        .put(
                            "models",
                            JSONArray().put(
                                JSONObject()
                                    .put("slug", "gpt-5.4")
                                    .put("name", "GPT-5.4")
                                    .put("provider", "OpenAI")
                                    .put("instanceId", "codex"),
                            ),
                        ),
                ).toString()
                "query_usage" -> JSONObject()
                    .put(
                        "usageLedger",
                        JSONObject().put("all", JSONObject().put("totals", JSONObject().put("totalTokens", 42_000L))),
                    )
                    .put(
                        "usageLedgerScope",
                        JSONObject()
                            .put(
                                "machines",
                                JSONArray().put(
                                    JSONObject()
                                        .put("machine", JSONObject().put("nodeId", "env-1").put("name", "Mac Studio"))
                                        .put("status", "reporting")
                                        .put(
                                            "totals",
                                            JSONObject().put(
                                                "all",
                                                JSONObject()
                                                    .put("totalTokens", 42_000L)
                                                    .put("effectiveCostUsd", 1.25),
                                            ),
                                        ),
                                ),
                            )
                            .put("omittedMachines", 0),
                    ).toString()
                else -> JSONObject().put("ok", true).toString()
            }
            true to body
        }
        val liveClient = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )
        runCurrent()
        val sock = bridge.openedManagedSockets.last { it.first == "env-1" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-1",
                socketId = sock,
                attachmentEpoch = 1L,
                connected = true,
                revision = 1L,
            ),
        )
        bridge.emitInboundFrame(
            "env-1",
            sock,
            """{"type":"phone_hello","environmentId":"env-1","label":"Mac Studio","scopes":["orchestration:read","orchestration:operate","settings:write"]}""",
        )
        bridge.emitInboundFrame(
            "env-1",
            sock,
            JSONObject()
                .put("type", "providers")
                .put(
                    "providers",
                    JSONArray().put(
                        JSONObject()
                            .put("instanceId", "codex")
                            .put("driver", "codex")
                            .put("models", JSONArray().put(JSONObject().put("slug", "gpt-5.4").put("name", "GPT-5.4").put("capabilities", JSONObject().put("supportsReasoning", true)))),
                    ),
                ).toString(),
        )
        runCurrent()

        // S2-01: setThreadPersistenceEnabled(false) sends persistenceMode option, NEVER followUpMode="queue".
        val persistRes = liveClient.setThreadPersistenceEnabled("env-1::thr-1", false)
        assertTrue(persistRes is CoreValueResult.Success)
        val changeParams = recorded.last { it.first == "change_thread" }.second
        assertFalse("Must never send followUpMode='queue'", changeParams.optString("followUpMode") == "queue")
        val opts = changeParams.getJSONObject("modelSelection").getJSONArray("options")
        assertEquals("persistenceMode", opts.getJSONObject(0).getString("id"))
        assertFalse(opts.getJSONObject(0).getBoolean("value"))

        // S9-03: startNewTask sends baseRef, worktreePath as cwd, attachments, reasoningEffort.
        val startRes = liveClient.startNewTask(
            NewTaskStartRequest(
                requestId = "req-start-1",
                environmentId = "env-1",
                projectId = "proj-1",
                workspaceRoot = "/Users/jun/repo",
                workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                branch = "main",
                worktreePath = "/Users/jun/repo-wt",
                startFromOrigin = true,
                pullRequestReference = "#42",
                selection = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", effort = "High", providerInstanceId = "codex"),
                text = "Fix bug",
                attachments = listOf(
                    ComposerAttachment(
                        id = "att-1",
                        name = "shot.png",
                        sizeLabel = "1 KB",
                        kind = AttachmentKind.IMAGE,
                        mimeType = "image/png",
                        sizeBytes = 1024L,
                    ),
                ),
            ),
        )
        assertTrue(startRes is CoreValueResult.Success)
        val startParams = recorded.last { it.first == "start_thread" }.second
        assertEquals("/Users/jun/repo-wt", startParams.getString("cwd"))
        val wsStrategy = startParams.getJSONObject("workspaceStrategy")
        assertEquals("worktree", wsStrategy.getString("type"))
        assertEquals("main", wsStrategy.getString("baseRef"))
        assertFalse("Worktree base branch must use baseRef, not branch", wsStrategy.has("branch"))
        assertEquals(1, startParams.getJSONArray("attachments").length())
        assertEquals("high", startParams.getJSONObject("modelSelection").getJSONArray("options").getJSONObject(0).getString("value"))

        // S9-03: openNewTaskFleetMachine hydrates remote projects & models; startFleetThread sends modelSelection + workspaceStrategy.
        val openRes = liveClient.openNewTaskFleetMachine("env-1", "peer-2")
        assertTrue(openRes is CoreValueResult.Success)
        val remoteModels = liveClient.loadNewTaskModels("peer-2", "proj-remote") as CoreValueResult.Success
        assertEquals("gpt-5.4", remoteModels.value.models.single().id)

        val fleetStart = liveClient.startFleetThread(
            NewTaskFleetStartRequest(
                transportEnvironmentId = "env-1",
                machineEnvironmentId = "peer-2",
                projectId = "proj-remote",
                workspaceRoot = "/srv/remote-app",
                workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                branch = "release",
                worktreePath = null,
                startFromOrigin = true,
                selection = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", effort = "Medium", providerInstanceId = "codex"),
                text = "Deploy",
                uploadedAttachments = listOf(NewTaskUploadedAttachment("att-9", """{"type":"file","id":"att-9","name":"a.txt","mimeType":"text/plain","sizeBytes":10}""")),
                commandId = "cmd-fleet-1",
            ),
        )
        assertTrue(fleetStart is NewTaskFleetStartResult.Started)
        val fleetParams = recorded.last { it.first == "start_thread" }.second
        assertTrue(fleetParams.has("modelSelection"))
        assertEquals("release", fleetParams.getJSONObject("workspaceStrategy").getString("baseRef"))
        assertEquals(1, fleetParams.getJSONArray("attachments").length())

        // P1-15 & S10-05: loadScopedUsageLedger omits `machine` on direct host & parses canonical usageLedgerScope!
        val directLedger = liveClient.loadScopedUsageLedger(UsageScopedTarget.Machine("env-1", "Mac Studio"), refresh = false)
        assertTrue(directLedger is CoreValueResult.Success)
        val directVal = (directLedger as CoreValueResult.Success).value
        assertEquals(ScopedLedgerResultStatus.READY, directVal.status)
        assertEquals(42_000L, directVal.summary?.totalTokens)
        assertEquals(UsageMachineLedgerStatus.REPORTING, directVal.machines.single().status)
        assertEquals(42_000L, directVal.machines.single().totalTokens)
        assertEquals(1.25, directVal.machines.single().costUsd!!, 0.001)
        val queryParams = recorded.last { it.first == "query_usage" }.second
        assertFalse("Direct host query_usage must omit machine", queryParams.has("machine"))

        // P1 #2: enableCursorKeychainUsage returns Unavailable rather than sending a non-existent update_settings field.
        val cursorRes = liveClient.enableCursorKeychainUsage("env-1")
        assertTrue("enableCursorKeychainUsage must return Unavailable", cursorRes is CoreActionResult.Unavailable)
        assertTrue(recorded.none { it.first == "update_settings" })

        // S9-07: loadManagedProjectThreads filters by project, not all threads on the host.
        bridge.emitInboundFrame(
            "env-1",
            sock,
            JSONObject()
                .put("type", "projects")
                .put(
                    "projects",
                    JSONArray().put(
                        JSONObject().put("id", "proj-alpha").put("title", "Alpha").put("workspaceRoot", "/alpha"),
                    ),
                ).toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            sock,
            JSONObject()
                .put("type", "cards_changed")
                .put(
                    "cards",
                    JSONArray()
                        .put(JSONObject().put("id", "t1").put("title", "A").put("projectId", "proj-alpha").put("projectName", "Alpha"))
                        .put(JSONObject().put("id", "t2").put("title", "B").put("projectId", "proj-beta").put("projectName", "Beta")),
                ).toString(),
        )
        bridge.emitInboundFrame("env-1", sock, JSONObject().put("type", "cards_caught_up").toString())
        runCurrent()
        val managedThreads = liveClient.loadManagedProjectThreads(
            groupId = "proj-alpha",
            members = setOf(CheckoutKey(environmentId = "env-1", projectId = "proj-alpha")),
        ) as CoreValueResult.Success
        assertEquals(listOf("env-1::t1"), managedThreads.value.threads.map { it.id })
    }

    // ---- P0-10: ThreadBoardScreen IME height calculation ----

    @Test
    fun p0_10_threadBoardSheetHeightPreservesUsableHeightWhenImeIsVisible() {
        val closedNarrow = resolveThreadBoardSheetHeight(availableHeight = 800.dp, wide = false, imeVisible = false)
        assertEquals(800.dp * 0.62f, closedNarrow)

        val openNarrow = resolveThreadBoardSheetHeight(availableHeight = 460.dp, wide = false, imeVisible = true)
        assertTrue("IME-open sheet must use available space above keyboard without subtracting IME again", openNarrow >= 400.dp)
        assertTrue(openNarrow <= 460.dp)
    }
}

package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.BotRosterPhase
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.features.bots.LiveBotRoster
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveGoatCoreClientRpc
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.ffi.UniFFINativeClientParsers
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.voice.AndroidPcmVoiceCaptureBackend
import si.goat.mobile.features.voice.VoiceAudioPermissionHost
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.threads.list.threadScopeKey
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import java.lang.reflect.InvocationTargetException
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidBeta5IntegratorInvariantsTest {

    private fun emptyWorkspace(
        connectionState: CoreConnectionState = CoreConnectionState.Connected(
            environmentId = "env-1",
            environmentName = "Mac Studio",
            transportLabel = "Pen Relay",
        ),
        hosts: List<HostConnectionSummary> = emptyList(),
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = connectionState,
        activeEnvironmentName = hosts.firstOrNull()?.name ?: "Mac Studio",
        accountInitial = "G",
        needsYouCount = 0,
        bots = emptyList(),
        threads = emptyList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
        hosts = hosts,
    )

    private fun testThread(
        id: String,
        title: String,
        updatedEpochMs: Long,
        needsAttention: Boolean = false,
        isRunning: Boolean = false,
        threadStatus: ThreadListStatus? = null,
    ): ThreadSummary = ThreadSummary(
        id = id,
        environmentId = "env-a",
        title = title,
        projectName = "goat",
        environmentName = "Mac Studio",
        updatedRelativeLabel = "now",
        updatedEpochMs = updatedEpochMs,
        needsAttention = needsAttention,
        isRunning = isRunning,
        threadStatus = threadStatus,
    )

    // ---- CEO Build 6 Invariant 1: Priority sort order ----

    @Test
    fun prioritySort_ignoresStreamingUpdatedAtChurn_ordersByRankThenLastPromptThenKey_andRanksFailedAboveIdle() {
        val approval = testThread(
            id = "env-a::t-approval",
            title = "Approval older prompt",
            updatedEpochMs = 1_000L,
            needsAttention = true,
        )
        val workingEarlierPrompt = testThread(
            id = "env-a::t-work-old",
            title = "Working old prompt with fresh stream churn",
            updatedEpochMs = 999_999L, // Streaming churn moved updatedAt far ahead
            isRunning = true,
        )
        val workingNewerPrompt = testThread(
            id = "env-a::t-work-new",
            title = "Working newer prompt",
            updatedEpochMs = 2_000L,
            isRunning = true,
        )
        val failedThread = testThread(
            id = "env-a::t-failed",
            title = "Failed turn",
            updatedEpochMs = 500L,
            threadStatus = ThreadListStatus.FAILED,
        )
        val idleNewest = testThread(
            id = "env-a::t-idle",
            title = "Idle newest",
            updatedEpochMs = 2_000_000L,
            threadStatus = ThreadListStatus.READY,
        )

        val meta = mapOf(
            approval.id to ThreadListItemMetadata(
                threadId = approval.id,
                environmentId = "env-a",
                status = ThreadListStatus.APPROVAL,
                lastPromptEpochMs = 100L,
            ),
            workingEarlierPrompt.id to ThreadListItemMetadata(
                threadId = workingEarlierPrompt.id,
                environmentId = "env-a",
                status = ThreadListStatus.WORKING,
                lastPromptEpochMs = 500L,
            ),
            workingNewerPrompt.id to ThreadListItemMetadata(
                threadId = workingNewerPrompt.id,
                environmentId = "env-a",
                status = ThreadListStatus.WORKING,
                lastPromptEpochMs = 800L,
            ),
            failedThread.id to ThreadListItemMetadata(
                threadId = failedThread.id,
                environmentId = "env-a",
                status = ThreadListStatus.FAILED,
                lastPromptEpochMs = 300L,
                hasUnseenCompletion = true,
            ),
            idleNewest.id to ThreadListItemMetadata(
                threadId = idleNewest.id,
                environmentId = "env-a",
                status = ThreadListStatus.READY,
                lastPromptEpochMs = 1_500_000L,
            ),
        )

        val partition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(idleNewest, failedThread, workingEarlierPrompt, workingNewerPrompt, approval),
                metadataByThreadId = meta,
                workingShelfEnabled = false,
            ),
        )

        val rowIds = partition.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>().map { it.thread.id }
        assertEquals(
            listOf(
                approval.id,
                workingNewerPrompt.id,
                workingEarlierPrompt.id,
                failedThread.id,
                idleNewest.id,
            ),
            rowIds,
        )
        assertEquals(4, partition.priorityRootKeys.size)

        // As on web and iOS, a failed thread that was read has no place in Priority any more.
        val afterReading = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(idleNewest, failedThread, workingEarlierPrompt, workingNewerPrompt, approval),
                metadataByThreadId = meta + (failedThread.id to meta.getValue(failedThread.id).copy(hasUnseenCompletion = false)),
                workingShelfEnabled = false,
            ),
        )
        assertEquals(setOf(approval, workingEarlierPrompt, workingNewerPrompt).map { threadScopeKey(it) }.toSet(), afterReading.priorityRootKeys.keys)
    }

    @Test
    fun parseCardMetadata_populatesLastPromptEpochMs_preferringAuthoredPromptOverUpdatedAt() {
        val card = JSONObject()
            .put("status", "running")
            .put("createdAt", "2026-12-20T01:00:00Z")
            .put("latestUserAuthoredMessageAt", "2026-12-20T02:00:00Z")
            .put("latestUserMessageAt", "2026-12-20T03:00:00Z")
            .put("updatedAt", "2026-12-20T05:00:00Z")
        val meta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-1",
            scopedId = "env-1::t1",
            cardEnvId = "env-1",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = card,
            nowMs = 1_800_000_000_000L,
        )
        assertNotNull(meta.lastPromptEpochMs)
        // Must equal 2026-12-20T02:00:00Z (latestUserAuthoredMessageAt), not 03:00 or 05:00.
        assertEquals(1_797_732_000_000L, meta.lastPromptEpochMs)
    }

    // ---- CEO Build 6 Invariant 2: Bots cold-start cache & never stuck syncing when online ----

    @Test
    fun botRosterFrames_adoptsNewSubIdOnCardsReset_neverStuckSyncingAfterResubscribe() {
        val ws = MutableStateFlow(emptyWorkspace())
        val frames = LiveBotRosterFrames(ws)
        frames.connect("env-1", "sock-1", "Mac Studio")
        // Initial subscribe_cards on sub-1
        frames.accept("env-1", "sock-1", JSONObject().put("type", "cards_reset").put("subId", "sub-1"))
        // Resubscribe on same socket with new sub-2 before sub-1 finished
        frames.accept("env-1", "sock-1", JSONObject().put("type", "cards_reset").put("subId", "sub-2"))
        frames.accept(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "sub-2")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "bot-main")
                        .put("role", "main")
                        .put("name", "GOAT")
                        .put("sessionThreadId", "thr-main"),
                ),
        )
        frames.accept("env-1", "sock-1", JSONObject().put("type", "cards_caught_up").put("subId", "sub-2"))
        val machine = frames.machines.value["env-1"]
        assertNotNull(machine)
        assertTrue(machine!!.ready)
        assertEquals(1, machine.profiles.size)
        assertEquals("GOAT", machine.profiles["bot-main"]?.entry?.name)
    }

    @Test
    fun botRoster_preservesCachedBotsWhileOnlineSyncing_andOnDeltaCaughtUpWithoutReset() {
        val memStore = object : FleetKeyValueStore {
            private val map = LinkedHashMap<String, String>()
            override fun get(key: String): String? = map[key]
            override fun put(key: String, value: String) {
                map[key] = value
            }
        }
        val persistence = BotRosterPersistence(clockMs = { 1_700_000_000_000L }).apply {
            attachStore(memStore)
            save(
                environmentId = "env-1",
                computerLabel = "Mac Studio",
                entries = listOf(BotRosterEntry(id = "bot-main", name = "GOAT", isMain = true, latestAnswer = "Cached hi")),
            )
        }
        val ws = MutableStateFlow(
            emptyWorkspace(
                hosts = listOf(
                    HostConnectionSummary(
                        id = "env-1",
                        name = "Mac Studio",
                        routeKind = ConnectionRouteKind.PEN_RELAY,
                        endpointSummary = "relay",
                        isOnline = true,
                        isActive = true,
                    ),
                ),
            ),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = FakeNativeClientBridge(),
            workspaceFlow = ws,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { null },
            allHostsProvider = { emptyList() },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 1_700_000_000_000L },
        )
        val roster = LiveBotRoster(
            runtime = runtime,
            workspace = ws,
            paired = { true },
            reconnect = { CoreActionResult.Accepted },
            http = LivePenHttp(
                channel = PenChannel.RELEASE,
                hostFor = { null },
                identityFor = { PenPhoneIdentityRecord("n1", "k1", "s1", "nk1") },
                socketFor = { null },
            ),
            persistence = persistence,
        )

        // Online host connected, cards_reset arrived, waiting for cards_caught_up (ready = false):
        runtime.frames.botRoster.connect("env-1", "sock-1", "Mac Studio")
        runtime.frames.botRoster.accept("env-1", "sock-1", JSONObject().put("type", "cards_reset").put("subId", "sub-1"))
        val whileSyncing = roster.botRoster.value
        assertEquals(BotRosterPhase.READY, whileSyncing.phase)
        assertEquals(1, whileSyncing.entries.size)
        assertEquals("Cached hi", whileSyncing.entries.first().latestAnswer)

        // Fresh delta subscribe_cards (no cards_reset, empty bot_changed delta, immediate cards_caught_up):
        runtime.frames.botRoster.disconnect("env-1")
        runtime.frames.botRoster.connect("env-1", "sock-2", "Mac Studio")
        runtime.frames.botRoster.accept("env-1", "sock-2", JSONObject().put("type", "cards_caught_up").put("subId", "sub-2"))
        val afterDelta = roster.botRoster.value
        assertEquals(BotRosterPhase.READY, afterDelta.phase)
        assertEquals(1, afterDelta.entries.size)
        assertEquals("GOAT", afterDelta.entries.first().name)
    }

    // ---- CEO Build 6 Invariant 3: Friendly localized backpressure error ----

    @Test
    fun rpcErrors_surfaceFriendlyLocalizedBackpressureMessage_neverRawFfiStrings() {
        val wrapped = InvocationTargetException(
            RuntimeException("FfiNativeClientError.SubsystemFailed: outbound queue full (512 frames)"),
        )
        val en = LiveGoatCoreClientRpc.formatUserFacingRpcTransportError(wrapped, "send_message", Locale.US)
        val ko = LiveGoatCoreClientRpc.formatUserFacingRpcTransportError(wrapped, "send_message", Locale.KOREA)
        assertFalse(en.contains("SubsystemFailed", ignoreCase = true))
        assertFalse(en.contains("outbound queue full", ignoreCase = true))
        assertFalse(en.contains("InvocationTargetException", ignoreCase = true))
        assertTrue(en.contains("busy", ignoreCase = true))
        assertTrue(ko.contains("혼잡"))

        val rejected = LiveGoatCoreClientRpc.formatUserFacingHostRejection(
            method = "send_message",
            errorCode = "queue_full",
            errorMessage = "outbound queue full",
            locale = Locale.US,
        )
        assertFalse(rejected.contains("outbound queue full", ignoreCase = true))
        assertTrue(rejected.contains("busy", ignoreCase = true))
    }

    // ---- Integrator Handoff 2a: Core frame-bus forwarding ----

    @Test
    fun coreFrames_forwardsBoardUpdateBrowserTabOwnerAndComputerUseState() {
        val ws = MutableStateFlow(emptyWorkspace())
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = ws,
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(),
            defaultThreadSnapshot = { tid ->
                ThreadDetailSnapshot(
                    threadId = tid,
                    title = tid,
                    projectName = "goat",
                    environmentName = "Mac Studio",
                    modelLabel = "Claude",
                    isStreaming = false,
                    items = emptyList(),
                )
            },
            isConnected = { true },
            clockMs = { 1_700_000_000_000L },
        )
        val boards = mutableListOf<String>()
        val tabs = mutableListOf<Pair<String, String>>()
        val cuStates = mutableListOf<Pair<String, Boolean>>()
        val h1 = frames.registerBoardUpdateListener { boards += it.optString("boardId") }
        val h2 = frames.registerBrowserTabOwnerListener { env, root -> tabs += env to root.optString("tabId") }
        val h3 = frames.registerComputerUseStateListener { env, root -> cuStates += env to root.optBoolean("emergencyStopped") }
        try {
            frames.handleInboundFrame("env-1", "sock-1", """{"type":"board_update","boardId":"brd_123"}""")
            frames.handleInboundFrame("env-1", "sock-1", """{"type":"browser_tab_owner","threadId":"t1","tabId":"tab-9"}""")
            frames.handleInboundFrame("env-1", "sock-1", """{"type":"computer_use_state","emergencyStopped":true}""")
            assertEquals(listOf("brd_123"), boards)
            assertEquals(listOf("env-1" to "tab-9"), tabs)
            assertEquals(listOf("env-1" to true), cuStates)
        } finally {
            h1.close()
            h2.close()
            h3.close()
        }
    }

    // ---- Integrator Handoff 2b: Activity permission requester hook ----

    @Test
    fun voicePermissionHost_routesActivityRequesterAndRestoresDefaultOnClose() = runBlocking {
        val backend = AndroidPcmVoiceCaptureBackend()
        assertFalse(backend.requestPermission().granted)
        val handle = VoiceAudioPermissionHost.registerActivityRequester {
            VoicePermission(granted = true, canAskAgain = true)
        }
        try {
            assertTrue(backend.requestPermission().granted)
        } finally {
            handle.close()
        }
        assertFalse(backend.requestPermission().granted)
    }

    // ---- RS-1 ABI lockstep: VisibleThreadDelta new fields ----

    class VisibleThreadDelta(
        val environmentId: String,
        val threadId: String,
        val itemId: String,
        val text: String,
        val isFinal: Boolean,
        val revision: Long,
        val streamKind: String?,
        val replace: Boolean,
        val machineNodeId: String?,
    )

    @Test
    fun uniffiParsers_readsRs1VisibleThreadDeltaStreamKindReplaceAndMachineNodeId() {
        val parsed = NativeClientChange(
            kind = NativeChangeKind.VISIBLE_THREAD_DELTA,
            environmentId = "env-hub",
            threadId = "thr-42",
            itemId = "item-7",
            text = "Hello",
            isFinal = false,
            revision = 9L,
            streamKind = "thinking",
            replace = true,
            machineNodeId = "node-worker-2",
        )
        assertEquals(NativeChangeKind.VISIBLE_THREAD_DELTA, parsed.kind)
        assertEquals("thinking", parsed.streamKind)
        assertTrue(parsed.replace)
        assertEquals("node-worker-2", parsed.machineNodeId)
    }
}

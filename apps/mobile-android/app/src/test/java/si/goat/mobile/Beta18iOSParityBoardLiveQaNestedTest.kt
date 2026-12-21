package si.goat.mobile

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.unit.dp
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.notes.NoteStartWorkRequest
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.diagnostics.ObservableSettingsStreamDiagnosticsSource
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsCopy
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsStartupCrashLogStatus
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.settingsTextResId
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.board.BOARD_CHANNEL_ALL
import si.goat.mobile.features.threads.board.BOARD_DEFAULT_VISIBLE_ACTIVITY
import si.goat.mobile.features.threads.board.BOARD_DEFAULT_VISIBLE_MEMBERS
import si.goat.mobile.features.threads.board.BOARD_DEFAULT_VISIBLE_RECIPIENTS
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardMemberStatus
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardBody
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.usage.UsageFormatting
import si.goat.mobile.features.usage.UsageLimitAccount
import si.goat.mobile.features.usage.UsageLimitGroup
import si.goat.mobile.features.usage.UsageLimitOriginKind
import si.goat.mobile.features.usage.UsageLimitWindow
import si.goat.mobile.features.usage.UsageLimitsPane
import si.goat.mobile.features.usage.UsageContentPhase
import si.goat.mobile.features.usage.UsagePeerMachine
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageScope
import si.goat.mobile.features.usage.UsageScreenUiState
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Focused parity test suite for Android Beta .18 covering all 4 iOS Build 18/19 live-QA & parity fixes:
 * 1. Large Coordinator Board performance (300 members + 1,000 posts windowing, virtualization & O(1) upsert)
 * 2. Live QA 3-Pack: Notes NoteError/routing, Usage 20-peer empty collapse + EN/KO copy, Diagnostics native copy + live stream telemetry
 * 3. Nested Subthreads depth 2+ / 3+ cross-machine omitted-env fallback + unfolded pinned/detached count subtraction
 * 4. Settings Machine Device Overrides transport wiring (Disable Host, Custom Direct Addresses redial, Set as Hub promotion + remote cards handoff)
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta18iOSParityBoardLiveQaNestedTest {

    private val testDispatcher = UnconfinedTestDispatcher()

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    @Before
    fun setUp() {
        SettingsThreadStreamDiagnosticsRegistry.clear()
    }

    @After
    fun tearDown() {
        SettingsThreadStreamDiagnosticsRegistry.clear()
    }

    // =========================================================================
    // 1. Large Coordinator Board Performance (iOS Build 18/19 seq 844)
    // =========================================================================

    @Test
    fun largeBoard300Members1000PostsWindowsPrioritizesAndSupportsIncrementalUpsert() {
        val fakeClient = object : ThreadBoardClient {
            override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
            override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
            override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
            override fun reload(boardId: String) = Unit
        }
        val vm = ThreadBoardViewModel(client = fakeClient, boardId = "brd_large")

        val members = buildList(300) {
            for (i in 1..300) {
                val status = when {
                    i == 250 -> BoardMemberStatus.WORKING
                    i == 299 -> BoardMemberStatus.WORKING
                    else -> BoardMemberStatus.WAITING
                }
                add(
                    BoardMembership(
                        memberId = "m_$i",
                        active = true,
                        threadKey = "thr_$i",
                        status = status,
                    ),
                )
            }
        }
        val events = buildList(1000) {
            for (i in 1..1000) {
                add(
                    BoardEvent(
                        seq = i.toLong(),
                        eventId = "ev_$i",
                        author = if (i == 995) BoardAuthor.Member("m_280") else BoardAuthor.Member("m_${((i - 1) % 300) + 1}"),
                        kind = if (i == 995) BoardEventKind.BLOCKED else BoardEventKind.PROGRESS,
                        text = "Update #$i",
                        channel = if (i % 5 == 0) "qa" else "main",
                    ),
                )
            }
        }

        val t0 = System.nanoTime()
        vm.applySnapshot(
            events = events,
            receipts = emptyMap(),
            memberships = members,
            activeCount = 300,
            channels = listOf(BoardChannel("main", 1L), BoardChannel("qa", 2L), BoardChannel("qa", 3L)),
        )
        val state = vm.uiState.value

        // Member windowing: default 8, prioritizing needsYou (m_280) and working (m_250, m_299) first.
        assertEquals(300, state.activeMembers.size)
        assertEquals(BOARD_DEFAULT_VISIBLE_MEMBERS, state.visibleMembers.size)
        assertTrue(state.hasMoreMembers)
        assertEquals(292, state.remainingMembersCount)
        assertEquals("m_280", state.visibleMembers[0].memberId)
        assertEquals("m_250", state.visibleMembers[1].memberId)
        assertEquals("m_299", state.visibleMembers[2].memberId)

        vm.showMoreMembers()
        assertEquals(BOARD_DEFAULT_VISIBLE_MEMBERS + 16, vm.uiState.value.visibleMembers.size)
        assertTrue(vm.uiState.value.canCollapseMembers)

        vm.showAllMembers()
        assertEquals(300, vm.uiState.value.visibleMembers.size)
        assertFalse(vm.uiState.value.hasMoreMembers)

        vm.showFewerMembers()
        assertEquals(BOARD_DEFAULT_VISIBLE_MEMBERS, vm.uiState.value.visibleMembers.size)

        // Recipient windowing: default 24 + Load more + preserves selected recipient even outside first 24.
        assertEquals(BOARD_DEFAULT_VISIBLE_RECIPIENTS, vm.uiState.value.visibleRecipientIds.size)
        assertTrue(vm.uiState.value.hasMoreRecipients)
        vm.selectMember("m_260")
        assertTrue(
            "Selected recipient beyond initial window must stay visible in composer strip",
            "m_260" in vm.uiState.value.visibleRecipientIds,
        )
        vm.showMoreRecipients()
        assertTrue(vm.uiState.value.visibleRecipientIds.size >= BOARD_DEFAULT_VISIBLE_RECIPIENTS + 24)

        // Activity feed latest-50 pagination + Load earlier + jumpToEvent window expansion.
        assertEquals(BOARD_DEFAULT_VISIBLE_ACTIVITY, vm.uiState.value.visibleTimeline.size)
        assertEquals(951L, vm.uiState.value.visibleTimeline.first().seq)
        assertEquals(1000L, vm.uiState.value.visibleTimeline.last().seq)
        assertEquals(950, vm.uiState.value.earlierActivityCount)
        assertTrue(vm.uiState.value.hasEarlierActivity)

        vm.loadEarlierActivity()
        assertEquals(100, vm.uiState.value.visibleTimeline.size)
        assertEquals(901L, vm.uiState.value.visibleTimeline.first().seq)

        val jump = vm.jumpToEvent(seq = 12L, reduceMotion = false, wide = false)
        assertFalse(jump.isMissing)
        assertEquals(BOARD_CHANNEL_ALL, vm.uiState.value.channel)
        assertTrue(
            "jumpToEvent to an older post must expand visibleTimeline so seq 12 is visible",
            vm.uiState.value.visibleTimeline.any { it.seq == 12L },
        )

        // Incremental O(1) upsert burst + dedup + failed/loading state refusal.
        for (k in 1001..1500) {
            vm.upsertEvent(
                BoardEvent(
                    seq = k.toLong(),
                    eventId = "ev_$k",
                    author = BoardAuthor.Member("m_1"),
                    kind = BoardEventKind.PROGRESS,
                    text = "Burst #$k",
                ),
            )
        }
        assertEquals(1500, vm.uiState.value.events.size)
        // Duplicate eventId updates in-place (latest wins, no duplicate count).
        vm.upsertEvent(
            BoardEvent(
                seq = 1500L,
                eventId = "ev_1500",
                author = BoardAuthor.Member("m_1"),
                kind = BoardEventKind.DONE,
                text = "Burst #1500 updated",
            ),
        )
        assertEquals(1500, vm.uiState.value.events.size)
        assertEquals("Burst #1500 updated", vm.uiState.value.events.last().text)

        val elapsedMs = (System.nanoTime() - t0) / 1_000_000L
        assertTrue("300-member / 1,500-event load + burst took ${elapsedMs}ms (budget < 3000ms)", elapsedMs < 3000L)

        // Refuse upsertEvent while loadState is Error or Loading (iOS d7e132d533 C-Gate P1 parity).
        vm.applyError(message = "Offline", code = "unavailable", boardKnown = true)
        val countBeforeFailedUpsert = vm.uiState.value.events.size
        vm.upsertEvent(
            BoardEvent(
                seq = 9999L,
                eventId = "ev_should_ignore",
                author = BoardAuthor.System,
                kind = BoardEventKind.SYSTEM,
                text = "Should not apply while failed",
            ),
        )
        assertEquals(countBeforeFailedUpsert, vm.uiState.value.events.size)
        assertTrue(vm.uiState.value.events.none { it.eventId == "ev_should_ignore" })
    }

    @Test
    @Config(sdk = [34], qualifiers = "w411dp-h1600dp")
    fun largeBoard300Members1000PostsComposesWindowedInRobolectricWithoutEagerExplosion() {
        val fakeClient = object : ThreadBoardClient {
            override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
            override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
            override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
            override fun reload(boardId: String) = Unit
        }
        val vm = ThreadBoardViewModel(client = fakeClient, boardId = "brd_compose")
        val members = (1..300).map { i ->
            BoardMembership(memberId = "m_$i", active = true, threadKey = "thr_$i")
        }
        val events = (1..1000).map { i ->
            BoardEvent(seq = i.toLong(), eventId = "ev_$i", author = BoardAuthor.Member("m_1"), kind = BoardEventKind.PROGRESS, text = "Post #$i")
        }
        vm.applySnapshot(events = events, receipts = emptyMap(), memberships = members, activeCount = 300)

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller.get().setContent {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(1600.dp)) {
                    ThreadBoardBody(viewModel = vm, onOpenEvent = {}, wide = false)
                }
            }
        }
        repeat(4) { ShadowLooper.idleMainLooper() }
        val texts = collectSemanticsTexts(controller.get())
        assertTrue("Members window control must render", texts.any { it.contains("Show 16 more") })
        assertTrue("Activity earlier pagination control must render", texts.any { it.contains("Load earlier (950)") })
        assertTrue("First recipient pill must render", texts.any { it == "m_1" })
        assertFalse("Unexpanded 300th member must NOT eagerly compose", texts.any { it.contains("thr_300") })
        assertFalse("Offscreen 300th recipient pill must NOT eagerly compose", texts.any { it == "m_300" })
    }

    // =========================================================================
    // 2A. Live QA 3-Pack: Notes NoteError & Remote Machine Routing (seq 847)
    // =========================================================================

    @Test
    fun notesHostCallsRejectsStructuredNoteErrorEnvelopesAndRoutesRemoteMachine() = runTest(testDispatcher) {
        val bridge = FakeNativeClientBridge()
        val hub = PersistedPairedHost(
            "env-hub", "Studio Hub", "node-hub", "pk-hub", "dev-1",
            emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY,
        )
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                CoreConnectionState.Disconnected, null, "Studio Hub", 0,
                emptyList(), emptyList(), emptyList(), emptyList(),
            ),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == hub.environmentId) hub else null },
            allHostsProvider = { listOf(hub) },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 50_000L },
        )
        try {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            bridge.emitInboundFrame("env-hub", "sock-1", """{"type":"phone_hello","environmentId":"env-hub"}""")
            bridge.emitInboundFrame(
                "env-hub",
                "sock-1",
                """{"type":"fleet","snapshot":{"machines":[{"penNodeId":"peer-mini","status":{"machine":{"nodeId":"peer-mini","name":"Mac Mini"},"state":"online","path":"relayed"}}]}}""",
            )
            val notes = LiveNotesHostCalls(runtime)

            // 1. S1-P1-19: notes.list on a relayed peer fails closed locally without issuing a remote RPC,
            //    while notes.list on the direct Hub returning a structured NoteError must surface Failure (never empty feed!).
            val peerListRes = notes.loadNotesFeed("peer-mini")
            assertTrue("Relayed peer notes.list must fail closed: $peerListRes", peerListRes is CoreValueResult.Failure)
            assertEquals("local_only", (peerListRes as CoreValueResult.Failure).errorCode)
            assertTrue(peerListRes.isUnavailable)
            assertTrue("Relayed peer notes.list must not send an RPC", bridge.sentRpcs.none { it.method == "notes.list" })

            bridge.rpcResponder = { _ ->
                true to """{"_tag":"NoteError","reason":"forbidden","message":"Notes access denied on env-hub."}"""
            }
            val listRes = notes.loadNotesFeed("env-hub")
            val lastListRpc = bridge.sentRpcs.last()
            assertEquals("notes.list", lastListRpc.method)
            assertEquals("env-hub", lastListRpc.environmentId)
            assertTrue(
                "Direct Hub notes.list must omit machine routing, got: ${lastListRpc.paramsJson}",
                JSONObject(lastListRpc.paramsJson).optJSONObject("machine") == null,
            )
            assertTrue("Structured NoteError on notes.list must fail honestly: $listRes", listRes is CoreValueResult.Failure)
            val listMsg = (listRes as CoreValueResult.Failure).message
            assertTrue("Expected NoteError message but got: $listMsg", listMsg.contains("Notes access denied"))

            // 2. notes.read returning NoteError must fail honestly (never blank NoteDocumentItem!).
            bridge.rpcResponder = { _ ->
                true to """{"_tag":"NoteError","reason":"not_found","message":"Note does not exist."}"""
            }
            val readRes = notes.readNote("env-hub", "missing.md")
            assertEquals("notes.read", bridge.sentRpcs.last().method)
            assertTrue("Structured NoteError on notes.read must fail honestly", readRes is CoreValueResult.Failure)
            assertTrue((readRes as CoreValueResult.Failure).message.contains("Note does not exist"))

            // 3. notes.write returning NoteError (non-conflict/non-exists) must fail honestly (never Saved!).
            bridge.rpcResponder = { _ ->
                true to """{"_tag":"NoteError","reason":"read_only","message":"Notes vault is read-only."}"""
            }
            val writeRes = notes.writeNote("env-hub", NoteWriteRequest(path = "plan.md", body = "hi"))
            assertEquals("notes.write", bridge.sentRpcs.last().method)
            assertTrue("Structured NoteError on notes.write must fail honestly", writeRes is CoreValueResult.Failure)
            assertTrue((writeRes as CoreValueResult.Failure).message.contains("read-only"))

            // 4. result-wrapped NoteConflictError on notes.write & notes.delete, and NoteError on notes.start_work.
            bridge.rpcResponder = { _ ->
                true to """{"result":{"_tag":"NoteConflictError","reason":"conflict","message":"Edited elsewhere","current":{"path":"plan.md","body":"newer","revision":"rev-2"}}}"""
            }
            val conflictWrite = notes.writeNote("env-hub", NoteWriteRequest(path = "plan.md", body = "old", baseRevision = "rev-1"))
            assertTrue("result-wrapped NoteConflictError on write must surface Conflict", conflictWrite is CoreValueResult.Success && conflictWrite.value is si.goat.mobile.features.notes.NoteWriteOutcome.Conflict)
            val conflictDelete = notes.deleteNote("env-hub", "plan.md", baseRevision = "rev-1")
            assertTrue("result-wrapped NoteConflictError on delete must surface Conflict", conflictDelete is CoreValueResult.Success && conflictDelete.value is si.goat.mobile.features.notes.NoteDeleteOutcome.Conflict)

            bridge.rpcResponder = { _ ->
                true to """{"result":{"_tag":"NoteError","reason":"not_found","message":"Note disappeared before starting work."}}"""
            }
            val startRes = notes.startNoteWork(
                "env-hub",
                NoteStartWorkRequest(
                    path = "plan.md",
                    requestId = "req-start-1",
                    target = si.goat.mobile.features.notes.NoteWorkTarget.Hub("proj-1"),
                ),
            )
            assertEquals("notes.startWork", bridge.sentRpcs.last().method)
            assertTrue("Structured NoteError on notes.startWork must fail honestly", startRes is CoreValueResult.Failure)
            assertTrue((startRes as CoreValueResult.Failure).message.contains("disappeared"))
        } finally {
            runtime.scope.cancel()
        }
    }

    // =========================================================================
    // 2B. Live QA 3-Pack: Usage Empty/Offline Peer Collapse + EN/KO Copy (seq 847)
    // =========================================================================

    @Test
    fun usageCollapsesEmptyPeersInAllScopeAndPreservesSingleMachineInspection() {
        val activePeer = UsagePeerMachine(
            nodeId = "peer-active",
            name = "Mac Studio",
            viaEnvironmentId = "env-hub",
            online = true,
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "g-1",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "a-1",
                            accountId = "acct-1",
                            environmentId = "env-hub",
                            provider = UsageProviderKind.CODEX,
                            displayName = "jun@example.com",
                            windows = listOf(UsageLimitWindow(id = "w-5h", label = "5h", usedPercent = 25.0)),
                        ),
                    ),
                ),
            ),
        )
        val emptyPeers = (1..20).map { i ->
            UsagePeerMachine(
                nodeId = "peer-empty-$i",
                name = "Worker $i",
                viaEnvironmentId = "env-hub",
                online = i <= 12,
                limitGroups = emptyList(),
            )
        }
        val snap = UsageSnapshotData(
            window = UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"),
            peers = listOf(activePeer) + emptyPeers,
        )

        // All-environments scope collapses 20 empty peers out of visibleLimitPeers.
        val allState = UsageScreenUiState(scope = UsageScope.Connected, snapshot = snap)
        assertEquals(listOf("peer-active"), allState.visibleLimitPeers.map { it.nodeId })
        assertEquals(20, allState.collapsedEmptyLimitPeers.size)

        // Single-machine scope preserves inspection of an empty peer without collapsing it.
        val singleEmpty = UsageScreenUiState(scope = UsageScope.Machine("peer-empty-1", "Worker 1"), snapshot = snap)
        assertEquals(listOf("peer-empty-1"), singleEmpty.visibleLimitPeers.map { it.nodeId })
        assertTrue(singleEmpty.collapsedEmptyLimitPeers.isEmpty())

        // All-empty fleet (no active peer at all) must stay READY (limitsEmptyMessage == null) so the
        // collapsed disclosure card renders instead of being replaced by a generic empty state!
        val allEmptySnap = UsageSnapshotData(
            window = UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"),
            peers = emptyPeers,
        )
        val allEmptyState = UsageScreenUiState(scope = UsageScope.Connected, snapshot = allEmptySnap)
        assertEquals(UsageContentPhase.READY, allEmptyState.limitsContentPhase)
        assertEquals(null, allEmptyState.limitsEmptyMessage)
        assertEquals(20, allEmptyState.collapsedEmptyLimitPeers.size)

        // EN and KO copy parity with iOS Build 19.
        assertEquals("20 machines without limit readings", UsageFormatting.emptyLimitPeersSummary(emptyPeers, Locale.US))
        assertEquals("한도 정보 없는 머신 20대", UsageFormatting.emptyLimitPeersSummary(emptyPeers, Locale.KOREAN))
        assertEquals("12 online · 8 offline", UsageFormatting.emptyLimitPeersDetail(emptyPeers, Locale.US))
        assertEquals("온라인 12대 · 오프라인 8대", UsageFormatting.emptyLimitPeersDetail(emptyPeers, Locale.KOREAN))
        assertEquals("Machines not asked: 4", UsageFormatting.omittedMachinesNotice(4, Locale.US))
        assertEquals("조회하지 않은 머신: 4대", UsageFormatting.omittedMachinesNotice(4, Locale.KOREAN))
        assertEquals("No reading", UsageFormatting.noReadingLabel(Locale.US))
        assertEquals("측정값 없음", UsageFormatting.noReadingLabel(Locale.KOREAN))

        // Compose render check: UsageLimitsPane renders 1 compact summary card, NOT 20 empty worker cards.
        val prevLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        try {
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            controller.get().setContent {
                GoatNativeTheme {
                    UsageLimitsPane(
                        state = allState,
                        onOpenAccount = { _, _, _ -> },
                        onEnableCursorKeychain = {},
                        onOpenExternalUrl = {},
                    )
                }
            }
            repeat(4) { ShadowLooper.idleMainLooper() }
            val texts = collectSemanticsTexts(controller.get())
            assertTrue("Compact collapsed summary must render", texts.any { it.contains("20 machines without limit readings") })
            assertTrue("Online/offline breakdown must render", texts.any { it.contains("12 online · 8 offline") })
            assertFalse("Collapsed empty peer Worker 20 must NOT flood screen before expanding", texts.any { it == "Worker 20" })
        } finally {
            Locale.setDefault(prevLocale)
        }
    }

    // =========================================================================
    // 2C. Live QA 3-Pack: Diagnostics Native Copy + Live Thread Stream Telemetry
    // =========================================================================

    @Test
    fun diagnosticsHasNativeCopyAndRecordsLiveThreadStreamEventsWithoutMessageText() = runTest(testDispatcher) {
        // Native copy invariant: zero stale JS/RN terms in user-facing copy + full l10n mappings.
        val userCopy = listOf(
            SettingsDiagnosticsCopy.FOOTER,
            SettingsDiagnosticsCopy.CRASH_LOG_UNAVAILABLE_DETAIL,
            SettingsDiagnosticsCopy.THREAD_STREAMS_EMPTY,
            SettingsDiagnosticsCopy.emptyCrashLogDetail(SettingsStartupCrashLogStatus.KEPT),
        ).joinToString("\n")
        assertFalse(userCopy.contains("JavaScript", ignoreCase = true))
        assertFalse(userCopy.contains("component stack", ignoreCase = true))
        assertFalse(userCopy.contains("expo-updates", ignoreCase = true))
        listOf(
            SettingsDiagnosticsCopy.READING_CRASH_LOG,
            SettingsDiagnosticsCopy.CRASH_LOG_UNAVAILABLE_TITLE,
            SettingsDiagnosticsCopy.CRASH_LOG_UNAVAILABLE_DETAIL,
            SettingsDiagnosticsCopy.emptyCrashLogDetail(SettingsStartupCrashLogStatus.KEPT),
            SettingsDiagnosticsCopy.emptyCrashLogDetail(SettingsStartupCrashLogStatus.UNREADABLE),
            SettingsDiagnosticsCopy.THREAD_STREAMS_EMPTY,
            SettingsDiagnosticsCopy.FOOTER,
            SettingsDiagnosticsCopy.ACTIONS_SECTION,
            SettingsDiagnosticsCopy.COPY_CRASH_REPORT,
            SettingsDiagnosticsCopy.COPY_STREAM_REPORT,
            SettingsDiagnosticsCopy.COPIED,
        ).forEach { canonical ->
            assertTrue("Missing Korean l10n resource mapping for: $canonical", settingsTextResId(canonical) != null)
        }

        // Live wire thread frames actively feed SettingsThreadStreamDiagnosticsRegistry without leaking prose.
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost(
            "env-diag", "Mac Studio", "node-diag", "pk", "dev",
            emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY,
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(
                    CoreConnectionState.Disconnected, null, "Mac Studio", 0,
                    emptyList(), emptyList(), emptyList(), emptyList(),
                ),
            ),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host },
            allHostsProvider = { listOf(host) },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 200_000L },
        )
        try {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            bridge.emitInboundFrame("env-diag", "sock-1", """{"type":"phone_hello","environmentId":"env-diag"}""")
            val secretProse = "SUPER_SECRET_USER_PROMPT_SHOULD_NEVER_APPEAR_IN_DIAGNOSTICS"
            bridge.emitInboundFrame(
                "env-diag",
                "sock-1",
                """{"type":"text_append","threadId":"thr_live_stream_1","itemId":"it_1","streamKind":"assistant_text","text":"$secretProse"}""",
            )
            bridge.emitInboundFrame(
                "env-diag",
                "sock-1",
                """{"type":"thread_caught_up","threadId":"thr_live_stream_1","cursor":{"epoch":"ep1","seq":7},"fold":{"activeRunId":"run_1"}}""",
            )
            val lines = SettingsThreadStreamDiagnosticsRegistry.lines()
            assertTrue("Live thread stream frames must populate Diagnostics Thread streams registry", lines.isNotEmpty())
            val joined = lines.joinToString("\n")
            assertTrue("Stream line must track event & char metadata", joined.contains("chars=${secretProse.length}"))
            assertFalse("Stream diagnostics must NEVER store message text", joined.contains(secretProse))

            val wrappedObservableSource = object : ObservableSettingsStreamDiagnosticsSource {
                override val linesFlow = SettingsThreadStreamDiagnosticsRegistry.linesFlow
                override fun lines(): List<String> = SettingsThreadStreamDiagnosticsRegistry.lines()
            }
            val diagVm = SettingsDiagnosticsViewModel(
                crashes = null,
                streams = wrappedObservableSource,
                version = "0.1.0",
                build = "18",
            )
            diagVm.load()
            ShadowLooper.idleMainLooper()
            assertEquals(lines.size, diagVm.uiState.value.streamCount)

            // Live stream update after load() must propagate through wrapped ObservableSettingsStreamDiagnosticsSource!
            bridge.emitInboundFrame(
                "env-diag",
                "sock-1",
                """{"type":"text_append","threadId":"thr_live_stream_2","itemId":"it_2","streamKind":"assistant_text","text":"ping"}""",
            )
            ShadowLooper.idleMainLooper()
            assertEquals(
                "Live thread stream arriving while Diagnostics is open must update ViewModel state",
                2,
                diagVm.uiState.value.streamCount,
            )

            // Recording 25 passive workspace threads MUST NOT evict active live stream telemetry entries!
            val passiveThreads = (1..25).map { idx ->
                ThreadSummary(
                    id = "thr_passive_$idx",
                    title = "Passive $idx",
                    environmentId = "env-diag",
                    environmentName = "Mac Studio",
                    projectName = "goat",
                    lastMessagePreview = "",
                    updatedRelativeLabel = "1m",
                    updatedEpochMs = 10_000L + idx,
                    unreadCount = 0,
                    isRunning = false,
                    needsAttention = false,
                    isPinned = false,
                )
            }
            SettingsThreadStreamDiagnosticsRegistry.recordWorkspaceThreads(passiveThreads)
            val afterPassive = SettingsThreadStreamDiagnosticsRegistry.lines().joinToString("\n")
            assertTrue("Passive workspace threads must not evict live stream telemetry (thr_live_stream_1)", afterPassive.contains("chars=${secretProse.length}"))
            assertTrue("Passive workspace threads must not evict live stream telemetry (thr_live_stream_2)", afterPassive.contains("chars=4"))
        } finally {
            runtime.scope.cancel()
        }
    }

    // =========================================================================
    // 3. Nested Subthreads Depth 2+ / 3+ Cross-Machine & Unfolded Count Parity
    // =========================================================================

    @Test
    fun nestedSubthreadsCrossMachineOmittedEnvFoldsDepth3AndSubtractsPinnedUnfolded() {
        val hubRoot = ThreadSummary(
            id = "hub-env::thr_root",
            title = "Hub Coordinator",
            environmentId = "hub-env",
            environmentName = "Studio",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 50_000L,
            unreadCount = 0,
            isRunning = false,
            needsAttention = false,
            isPinned = false,
            childrenTotal = 2,
        )
        val pinnedChild = ThreadSummary(
            id = "hub-env::thr_pinned",
            title = "Pinned Depth-1 Child",
            environmentId = "hub-env",
            environmentName = "Studio",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 49_000L,
            unreadCount = 0,
            isRunning = false,
            needsAttention = false,
            isPinned = true,
            parentThreadId = "thr_root",
            parentEnvironmentId = null,
        )
        val sameMachineChild = ThreadSummary(
            id = "hub-env::thr_local_d1",
            title = "Hub Local Depth 1",
            environmentId = "hub-env",
            environmentName = "Studio",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 48_500L,
            unreadCount = 0,
            isRunning = false,
            needsAttention = false,
            isPinned = false,
            parentThreadId = "thr_root",
            parentEnvironmentId = null,
        )
        val remoteDepth1 = ThreadSummary(
            id = "peer-a::thr_d1",
            title = "Peer A Depth 1",
            environmentId = "peer-a",
            environmentName = "Peer A",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 48_000L,
            unreadCount = 0,
            isRunning = false,
            needsAttention = false,
            isPinned = false,
            parentThreadId = "thr_root",
            parentEnvironmentId = null,
        )
        val remoteDepth2 = ThreadSummary(
            id = "peer-b::thr_d2",
            title = "Peer B Depth 2",
            environmentId = "peer-b",
            environmentName = "Peer B",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 47_000L,
            unreadCount = 0,
            isRunning = true,
            needsAttention = false,
            isPinned = false,
            parentThreadId = "thr_d1",
            parentEnvironmentId = null,
            threadStatus = ThreadListStatus.WORKING,
        )
        val remoteDepth3 = ThreadSummary(
            id = "peer-c::thr_d3",
            title = "Peer C Depth 3",
            environmentId = "peer-c",
            environmentName = "Peer C",
            projectName = "goat",
            lastMessagePreview = "",
            updatedRelativeLabel = "now",
            updatedEpochMs = 46_000L,
            unreadCount = 0,
            isRunning = false,
            needsAttention = false,
            isPinned = false,
            parentThreadId = "thr_d2",
            parentEnvironmentId = null,
        )

        val result = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(hubRoot, pinnedChild, sameMachineChild, remoteDepth1, remoteDepth2, remoteDepth3),
                metadataByThreadId = mapOf(
                    hubRoot.id to ThreadListItemMetadata(hubRoot.id, "hub-env", launchUnsentCount = 1),
                    sameMachineChild.id to ThreadListItemMetadata(sameMachineChild.id, "hub-env", launchedByThreadId = "thr_root"),
                    remoteDepth1.id to ThreadListItemMetadata(remoteDepth1.id, "peer-a", launchedByThreadId = "thr_root"),
                    remoteDepth2.id to ThreadListItemMetadata(remoteDepth2.id, "peer-b", launchedByThreadId = "thr_d1", status = ThreadListStatus.WORKING),
                    remoteDepth3.id to ThreadListItemMetadata(remoteDepth3.id, "peer-c", launchedByThreadId = "thr_d2"),
                    pinnedChild.id to ThreadListItemMetadata(pinnedChild.id, "hub-env", launchedByThreadId = "thr_root"),
                ),
                launchGroupsExpanded = mapOf(
                    "hub-env:hub-env::thr_root" to true,
                    "peer-a:peer-a::thr_d1" to true,
                    "peer-b:peer-b::thr_d2" to true,
                ),
            ),
        )
        val rows = result.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
        assertEquals(0, rows.first { it.thread.id == hubRoot.id }.depth)
        assertEquals(0, rows.first { it.thread.id == pinnedChild.id }.depth)
        assertEquals("Cross-machine depth-1 child with omitted env must fold at depth 1", 1, rows.first { it.thread.id == remoteDepth1.id }.depth)
        assertEquals("Cross-machine depth-2 grandchild with omitted env must fold at depth 2", 2, rows.first { it.thread.id == remoteDepth2.id }.depth)
        assertEquals("Cross-machine depth-3 great-grandchild with omitted env must fold at depth 3", 3, rows.first { it.thread.id == remoteDepth3.id }.depth)

        val rootMoreRows = result.entries
            .filterIsInstance<ThreadListV2Entry.LaunchMoreRow>()
            .filter { it.parentKey == "hub-env:hub-env::thr_root" }
        assertTrue("Pinned unfolded child must be subtracted from parent totalCount (2 - 1 = 1) so no phantom LaunchMoreRow appears", rootMoreRows.isEmpty())

        // Cross-machine unscoped-ID collision guard (C-Gate P2-5): same-machine parent wins over another
        // machine's unscoped raw ID, and an ambiguous raw ID on a third machine does NOT hijack onto env-a.
        val envAUnscoped = ThreadSummary(
            id = "thr_shared", title = "Env A Shared", environmentId = "env-a", environmentName = "A",
            projectName = "goat", lastMessagePreview = "", updatedRelativeLabel = "now", updatedEpochMs = 40_000L,
            unreadCount = 0, isRunning = false, needsAttention = false, isPinned = false,
        )
        val envBScoped = ThreadSummary(
            id = "env-b::thr_shared", title = "Env B Shared", environmentId = "env-b", environmentName = "B",
            projectName = "goat", lastMessagePreview = "", updatedRelativeLabel = "now", updatedEpochMs = 40_000L,
            unreadCount = 0, isRunning = false, needsAttention = false, isPinned = false,
        )
        val envBChild = ThreadSummary(
            id = "env-b::child_b", title = "Env B Child", environmentId = "env-b", environmentName = "B",
            projectName = "goat", lastMessagePreview = "", updatedRelativeLabel = "now", updatedEpochMs = 39_000L,
            unreadCount = 0, isRunning = false, needsAttention = false, isPinned = false,
            parentThreadId = "thr_shared", parentEnvironmentId = null,
        )
        val envCChild = ThreadSummary(
            id = "env-c::child_c", title = "Env C Ambiguous Child", environmentId = "env-c", environmentName = "C",
            projectName = "goat", lastMessagePreview = "", updatedRelativeLabel = "now", updatedEpochMs = 38_000L,
            unreadCount = 0, isRunning = false, needsAttention = false, isPinned = false,
            parentThreadId = "thr_shared", parentEnvironmentId = null,
        )
        val collisionPartition = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(envAUnscoped, envBScoped, envBChild, envCChild),
                metadataByThreadId = mapOf(
                    envBChild.id to ThreadListItemMetadata(envBChild.id, "env-b", launchedByThreadId = "thr_shared"),
                    envCChild.id to ThreadListItemMetadata(envCChild.id, "env-c", launchedByThreadId = "thr_shared"),
                ),
                launchGroupsExpanded = mapOf(
                    "env-a:thr_shared" to true,
                    "env-b:env-b::thr_shared" to true,
                ),
            ),
        )
        val collisionRows = collisionPartition.entries.filterIsInstance<ThreadListV2Entry.ThreadRow>()
        val idxEnvB = collisionRows.indexOfFirst { it.thread.id == envBScoped.id }
        val idxChildB = collisionRows.indexOfFirst { it.thread.id == envBChild.id }
        assertEquals("Same-machine child must fold under env-b::thr_shared", 1, collisionRows[idxChildB].depth)
        assertEquals("Same-machine child must appear directly beneath env-b::thr_shared", idxEnvB + 1, idxChildB)
        assertEquals(
            "Ambiguous cross-machine child on env-c must stay root (depth 0) instead of hijacking env-a",
            0,
            collisionRows.first { it.thread.id == envCChild.id }.depth,
        )
    }

    // =========================================================================
    // 4. Settings Machine Device Overrides Transport Wiring (iOS seq 818)
    // =========================================================================

    @Test
    fun settingsMachineDeviceOverridesWireDisableHostDirectAddressRedialAndHubPromotion() = runTest(testDispatcher) {
        val bridge = FakeNativeClientBridge()
        val secretStore = InMemorySecretStore()
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                CoreConnectionState.Disconnected, null, "Mac Studio", 0,
                emptyList(), emptyList(), emptyList(), emptyList(),
            ),
        )
        lateinit var pairing: LiveGoatCoreClientPairing
        lateinit var runtime: LiveGoatCoreClientRuntime
        lateinit var connector: LiveGoatCoreClientHostConnector

        runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { pairing.getHost(it) },
            allHostsProvider = { pairing.allHosts() },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 300_000L },
        )
        pairing = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = PenChannel.DEV,
            secretStore = secretStore,
            onPairingState = {},
            onHostPaired = {},
            onOpenManagedSocket = { host, identity ->
                LiveGoatCoreClientRuntimeSocketLifecycle.openSerially(runtime, host, identity)
            },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 300_000L },
        )
        val noOpPushGateway = object : LivePushGateway {
            override suspend fun register(
                noiseKeyB64: String,
                baseUrl: String,
                accountId: String,
                deviceId: String,
                platform: String,
                pushToken: String,
                environment: String,
                entitlement: String,
            ) = true

            override suspend fun unregister(
                noiseKeyB64: String,
                baseUrl: String,
                accountId: String,
                deviceId: String,
                entitlement: String,
            ) = true
        }
        connector = LiveGoatCoreClientHostConnector(
            bridge = bridge,
            runtime = runtime,
            workspaceFlow = workspace,
            pairingControllerProvider = { pairing },
            pushController = LiveFcmPushController(
                gateway = noOpPushGateway,
                connectedEnvironments = { emptyList() },
                pushTargetForEnvironment = { null },
                noiseKeyForEnvironment = { null },
                deviceIdForEnvironment = { "dev-test" },
                entitlementProvider = { "development" },
                onStateChanged = {},
            ),
            botAvatarCache = LiveBotAvatarCache(),
            terminalsStore = LiveThreadsTerminalsStore(runtime),
            missingKeyText = { "Missing key for $it" },
            isVisible = { true },
            onPushStateSynced = {},
            clockMs = { 300_000L },
        )

        val settingsService = LiveSettingsSuiteService(
            runtime = runtime,
            reconnectHost = { envId -> connector.reconnectHostById(envId) },
            removeHost = { envId -> connector.removeHost(envId) },
            switchActiveHost = { envId -> connector.switchActiveHost(envId) },
            updateHostConnection = { envId, label, url -> connector.updateHost(envId, label, url) },
            addHostDirectAddress = { envId, addr -> connector.addHostDirectAddress(envId, addr) },
            removeHostDirectAddress = { envId, addr -> connector.removeHostDirectAddress(envId, addr) },
            pairedHostLookup = { envId -> pairing.getHost(envId) },
        )

        try {
            bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
            pairing.upsertCloudAdmittedHost(
                environmentId = "env-studio",
                nodeId = "node-studio",
                label = "Mac Studio",
                remoteNoisePubB64 = "pk-studio",
                deviceId = "dev-1",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
            pairing.upsertCloudAdmittedHost(
                environmentId = "env-mini",
                nodeId = "node-mini",
                label = "Mac Mini",
                remoteNoisePubB64 = "pk-mini",
                deviceId = "dev-2",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
            pairing.upsertCloudAdmittedHost(
                environmentId = "env-air",
                nodeId = "node-air",
                label = "MacBook Air",
                remoteNoisePubB64 = "pk-air",
                deviceId = "dev-3",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
            runtime.activeEnvironmentId = "env-studio"
            runtime.rebuildHostList()

            // Open & attach Studio as Hub, plus attach non-active peer Air on a 3-host fleet.
            assertEquals(CoreActionResult.Accepted, connector.reconnectHostById("env-studio"))
            val studioSock = bridge.openedManagedSockets.last().second.socketId
            bridge.emitInboundFrame("env-studio", studioSock, """{"type":"phone_hello","environmentId":"env-studio"}""")
            assertTrue(runtime.isConnected("env-studio"))
            assertTrue(LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(runtime, "env-studio"))

            assertEquals(CoreActionResult.Accepted, connector.reconnectHostById("env-air"))
            val airSock = bridge.openedManagedSockets.last { it.first == "env-air" }.second.socketId
            bridge.emitInboundFrame("env-air", airSock, """{"type":"phone_hello","environmentId":"env-air"}""")
            assertTrue("Explicit reconnect on 3rd host must connect", runtime.isConnected("env-air"))

            // 1. Custom Direct Address on connected NON-ACTIVE peer in a 3-host fleet must redial immediately!
            val openCountBeforeAirDirect = bridge.openedManagedSockets.size
            val addAirRes = settingsService.addEnvironmentDirectAddress("env-air", "100.64.0.99:47022")
            assertTrue("Adding custom direct address on non-active peer must succeed", addAirRes is M4CResult.Success<*>)
            assertTrue(
                "3-host fleet redial on non-active peer must actually open a fresh socket (explicit demand)",
                bridge.openedManagedSockets.size > openCountBeforeAirDirect &&
                    bridge.openedManagedSockets.last().first == "env-air",
            )
            assertTrue("100.64.0.99:47022" in bridge.openedManagedSockets.last().second.direct)

            // 1b. Custom Direct Address on connected Hub Studio also redials immediately.
            val openCountBeforeDirect = bridge.openedManagedSockets.size
            val addRes = settingsService.addEnvironmentDirectAddress("env-studio", "100.64.0.10:47022")
            assertTrue("Adding custom direct address must succeed", addRes is M4CResult.Success<*>)
            assertTrue(
                "Adding a custom direct address on a connected host must redial immediately",
                bridge.openedManagedSockets.size > openCountBeforeDirect,
            )
            val redialedReq = bridge.openedManagedSockets.last().second
            assertEquals("env-studio", bridge.openedManagedSockets.last().first)
            assertTrue("Redialed socket must pass new custom direct address", "100.64.0.10:47022" in redialedReq.direct)
            bridge.emitInboundFrame("env-studio", redialedReq.socketId, """{"type":"phone_hello","environmentId":"env-studio"}""")

            // 2. Set as Hub on UNCONNECTED env-mini: must NOT strip env-studio's remote cards until env-mini connects!
            val hubRes = settingsService.setEnvironmentAsHub("env-mini")
            assertTrue("Set as Hub must succeed for enabled peer", hubRes is M4CResult.Success<*>)
            assertTrue(
                "Prior connected Hub must retain includeRemote=true until newly promoted Hub connects",
                LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(runtime, "env-studio"),
            )
            val miniSock = bridge.openedManagedSockets.last { it.first == "env-mini" }.second.socketId
            bridge.sentSubscriptions.clear()
            bridge.emitInboundFrame("env-mini", miniSock, """{"type":"phone_hello","environmentId":"env-mini"}""")
            assertEquals("env-mini", runtime.activeEnvironmentId)
            assertEquals("env-mini", runtime.reconnect.currentHomeHostId())
            assertTrue(
                "Once promoted Hub connects, it must own includeRemote=true",
                LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(runtime, "env-mini"),
            )
            assertFalse(
                "Previous Hub must be downgraded to includeRemote=false once promoted Hub connects",
                LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(runtime, "env-studio"),
            )
            // refreshCardsAndBotsInPlace on non-Hub Studio must respect includeRemote=false (C-Gate P1-4).
            bridge.sentSubscriptions.clear()
            assertTrue(runtime.refreshCardsAndBotsInPlace("env-studio"))
            val studioRefreshSub = bridge.sentSubscriptions.last {
                it.environmentId == "env-studio" && it.topic == "subscribe_cards"
            }
            assertFalse(
                "refreshCardsAndBotsInPlace on non-Hub socket must pass includeRemote=false",
                JSONObject(studioRefreshSub.paramsJson ?: "{}").optBoolean("includeRemote", true),
            )

            // 3. Disable Host: Settings setEnvironmentEnabled(false) must persist disabled, disconnect socket,
            // deny redials, and fail over active hub to Studio!
            val disableRes = settingsService.setEnvironmentEnabled("env-mini", false)
            assertTrue("Disable Host must succeed via live transport wiring", disableRes is M4CResult.Success<*>)
            assertFalse((disableRes as M4CResult.Success).value.enabled)
            assertFalse("Disabled host must be disconnected", runtime.isConnected("env-mini"))
            assertFalse("Disabled host must persist isEnabled=false", pairing.getHost("env-mini")!!.isEnabled)
            assertEquals("Disabling active Hub must fail over to enabled standby host", "env-studio", runtime.activeEnvironmentId)

            // Disabled host must be refused by reconnectHostById and switchActiveHost (Set as Hub)!
            val blockedReconnect = connector.reconnectHostById("env-mini")
            assertTrue("Reconnect on disabled host must be rejected", blockedReconnect is CoreActionResult.Rejected)
            val blockedHub = connector.switchActiveHost("env-mini")
            assertTrue("Set as Hub on disabled host must be rejected", blockedHub is CoreActionResult.Rejected)

            // Disabling ALL remaining enabled hosts must transition workspaceFlow to Disconnected + offline (C-Gate P1-5).
            assertTrue(settingsService.setEnvironmentEnabled("env-air", false) is M4CResult.Success<*>)
            assertTrue(settingsService.setEnvironmentEnabled("env-studio", false) is M4CResult.Success<*>)
            assertEquals(CoreConnectionState.Disconnected, workspace.value.connectionState)
            assertTrue("Workspace must be offline when last enabled host is disabled", workspace.value.isOffline)

            // Re-enable Host must persist enabled and allow dialing again!
            val enableRes = settingsService.setEnvironmentEnabled("env-mini", true)
            assertTrue("Re-enabling Host must succeed", enableRes is M4CResult.Success<*>)
            assertTrue((enableRes as M4CResult.Success).value.enabled)
            assertTrue(pairing.getHost("env-mini")!!.isEnabled)
        } finally {
            runtime.scope.cancel()
        }
    }

    private fun collectSemanticsTexts(activity: ComponentActivity): List<String> {
        val out = mutableListOf<String>()
        fun walkViews(view: android.view.View) {
            if (view is ViewRootForTest) {
                val nodes: List<SemanticsNode> = view.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
                for (node in nodes) {
                    node.config.getOrNull(SemanticsProperties.Text)?.forEach { out.add(it.text) }
                    node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { out.add(it) }
                }
            }
            if (view is android.view.ViewGroup) {
                for (i in 0 until view.childCount) walkViews(view.getChildAt(i))
            }
        }
        walkViews(activity.window.decorView)
        return out
    }
}

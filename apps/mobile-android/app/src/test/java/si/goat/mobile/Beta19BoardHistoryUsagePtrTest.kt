package si.goat.mobile

import android.content.res.Configuration
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import java.io.File
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.math.max
import kotlin.math.min
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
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
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaLibraryPage
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaProviderStatus
import si.goat.mobile.core.media.MediaRouteKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.profileColorSwatchCheckTint
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.BOARD_SYNTHETIC_ACTIVE_RUN_ID
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.RustProjectedThreadBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FFeedOverlays
import si.goat.mobile.features.liveview.overlay.Wave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.Wave11FRemoteTarget
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.rememberWave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolveWave11FHistoryHitAction
import si.goat.mobile.features.media.studio.MediaCapabilitiesStatus
import si.goat.mobile.features.media.studio.MediaLibraryStatus
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.projectBoardAttention
import si.goat.mobile.features.threads.find.ConversationFindBar
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchResult
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.threads.find.isRemoteMachineThreadId
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.features.threads.list.ThreadsTerminalsView
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.deriveThreadsFilteredEmptyState
import si.goat.mobile.features.usage.UsageAccountContent
import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageExternalLink
import si.goat.mobile.features.usage.UsageLimitAccount
import si.goat.mobile.features.usage.UsageLimitGroup
import si.goat.mobile.features.usage.UsageLimitOriginKind
import si.goat.mobile.features.usage.UsageLimitWindow
import si.goat.mobile.features.usage.UsageLimitsPane
import si.goat.mobile.features.usage.UsagePeerMachine
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageScreenContent
import si.goat.mobile.features.usage.UsageScreenUiState
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageTab
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Behavioral regression suite for Android Beta .19 lane AND-20A:
 * S2-P0-3, S2-P0-4, S2-P1-12, S2-P1-13, S2-P1-14, S2-P2-4, S2-P2-5.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19BoardHistoryUsagePtrTest {

    private val testDispatcher = UnconfinedTestDispatcher()
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
    }

    private data class RecordedRpc(
        val environmentId: String?,
        val method: String,
        val params: JSONObject,
        val clientRequestId: String?,
    )

    private class RecordingRpcCoreClient(
        private val delegate: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        private val dispatcher: CoroutineDispatcher,
        private val rpcHandler: (RecordedRpc) -> CoreValueResult<String> = { CoreValueResult.Success("{}") },
    ) : GoatCoreClient by delegate, LiveViewHostRpc {
        val recordedRpcs = mutableListOf<RecordedRpc>()
        val stoppedThreads = mutableListOf<String>()
        val loadOlderCalls = mutableListOf<String>()
        val observedThreadCalls = mutableListOf<String>()
        private val threadFlows = LinkedHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val customWorkspace = MutableStateFlow(delegate.workspace.value)

        override val workspace: StateFlow<WorkspaceSnapshot> get() = customWorkspace
        override val liveViewDispatcher: CoroutineDispatcher get() = dispatcher
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        fun setThreadSnapshot(key: String, snapshot: ThreadDetailSnapshot?) {
            threadFlows.getOrPut(key) { MutableStateFlow(snapshot) }.value = snapshot
        }

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> {
            observedThreadCalls += threadId
            return threadFlows.getOrPut(threadId) { MutableStateFlow(null) }
        }

        override suspend fun stopThreadRun(threadId: String): CoreActionResult {
            stoppedThreads += threadId
            return CoreActionResult.Accepted
        }

        override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
            loadOlderCalls += threadId
            return CoreActionResult.Accepted
        }

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            val call = RecordedRpc(environmentId, method, JSONObject(params.toString()), clientRequestId)
            recordedRpcs += call
            return rpcHandler(call)
        }
    }

    private class FallbackOnlyCoreClient(
        private val delegate: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        private val searchMatches: List<ThreadMessageSearchMatch> = emptyList(),
    ) : GoatCoreClient by delegate {
        val stoppedThreads = mutableListOf<String>()
        val customWorkspace = MutableStateFlow(delegate.workspace.value)
        override val workspace: StateFlow<WorkspaceSnapshot> get() = customWorkspace

        override suspend fun stopThreadRun(threadId: String): CoreActionResult {
            stoppedThreads += threadId
            return CoreActionResult.Accepted
        }

        override suspend fun searchThreadMessages(
            environmentIds: List<String>,
            query: String,
        ): CoreValueResult<List<ThreadMessageSearchMatch>> = CoreValueResult.Success(searchMatches)
    }

    private fun mainSrcFile(relPath: String): File =
        listOf(File("app/src/main/java/si/goat/mobile/$relPath"), File("src/main/java/si/goat/mobile/$relPath"))
            .firstOrNull { it.isFile } ?: error("Missing $relPath")

    private fun resFile(relPath: String): File =
        listOf(File("app/src/main/res/$relPath"), File("src/main/res/$relPath"))
            .firstOrNull { it.isFile } ?: error("Missing res $relPath")

    private fun findComposeViewRoot(view: View): ViewRootForTest? {
        if (view is ViewRootForTest) return view
        if (view is ViewGroup) {
            for (i in 0 until view.childCount) findComposeViewRoot(view.getChildAt(i))?.let { return it }
        }
        return null
    }

    private fun rootSemantics(activity: ComponentActivity, merged: Boolean = false): SemanticsNode {
        val owner = requireNotNull(findComposeViewRoot(activity.window.decorView)).semanticsOwner
        return if (merged) owner.rootSemanticsNode else owner.unmergedRootSemanticsNode
    }

    private fun collectSemanticsText(root: SemanticsNode): List<String> = buildList {
        root.config.getOrNull(SemanticsProperties.Text)?.forEach { add(it.text) }
        root.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { add(it) }
        root.children.forEach { addAll(collectSemanticsText(it)) }
    }

    private fun findSemanticsNode(root: SemanticsNode, predicate: (SemanticsNode) -> Boolean): SemanticsNode? {
        if (predicate(root)) return root
        for (child in root.children) findSemanticsNode(child, predicate)?.let { return it }
        return null
    }

    private fun wcagContrastRatio(fg: Color, bg: Color): Double {
        val l1 = fg.luminance().toDouble()
        val l2 = bg.luminance().toDouble()
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    private fun threadSummary(id: String, envId: String, isRunning: Boolean) = ThreadSummary(
        id = id,
        title = "Thread $id",
        projectName = "goat",
        environmentName = envId,
        updatedRelativeLabel = "now",
        isRunning = isRunning,
        environmentId = envId,
    )

    // -------------------------------------------------------------------------
    // S2-P0-3: ThreadBoard canonical force_stop RPC & 296-member perf polish
    // -------------------------------------------------------------------------

    @Test
    fun s2P0_3_boardRescueForceStopDispatchesOrchestrationChangeAndStripsSyntheticRunId() = runTest(testDispatcher) {
        val client = RecordingRpcCoreClient(dispatcher = testDispatcher)
        val binding = RustProjectedThreadBoardBinding(
            boardId = "brd_thr_parent",
            coreClient = client,
            target = Wave11FRemoteTarget(
                transportEnvironmentId = "env-hub",
                rawThreadId = "thr-parent",
                remoteNodeId = "node-worker-2",
                remoteMachineName = "Worker 2",
                machineRefJson = JSONObject().put("nodeId", "node-worker-2").put("name", "Worker 2"),
            ),
        )

        val explicitRes = binding.rescueClient.forceStop("goat2-remote:node-worker-2:thr-child-7", "run-stuck-99")
        assertEquals(BoardRescueResult.Ok, explicitRes)
        assertTrue(client.stoppedThreads.isEmpty())
        val firstInput = client.recordedRpcs.last().params.getJSONObject("request").getJSONObject("input")
        assertEquals("force_stop", client.recordedRpcs.last().params.getJSONObject("request").getString("op"))
        assertEquals("thr-child-7", firstInput.getString("threadId"))
        assertEquals("run-stuck-99", firstInput.getString("runId"))
        assertEquals("node-worker-2", firstInput.getString("host"))
        assertEquals("env-hub", client.recordedRpcs.last().environmentId)

        val syntheticRes = binding.rescueClient.forceStop("goat2-remote:node-worker-2:thr-child-7", BOARD_SYNTHETIC_ACTIVE_RUN_ID)
        assertEquals(BoardRescueResult.Ok, syntheticRes)
        val secondInput = client.recordedRpcs.last().params.getJSONObject("request").getJSONObject("input")
        assertFalse("Synthetic sentinel runId must be omitted on wire", secondInput.has("runId"))
    }

    @Test
    fun s2P0_3_boardRescueForceStopNeverFallsBackToSoftStopWithoutRpc() = runTest(testDispatcher) {
        val fallbackClient = FallbackOnlyCoreClient()
        val binding = RustProjectedThreadBoardBinding(
            boardId = "brd_local",
            coreClient = fallbackClient,
            target = Wave11FRemoteTarget("env-local", "thr-1", null, null, null),
        )
        val result = binding.rescueClient.forceStop("thr-child", "run-1")
        assertTrue(result is BoardRescueResult.Failure)
        assertTrue(fallbackClient.stoppedThreads.isEmpty())
    }

    @Test
    fun s2P0_3_boardSnapshotAvoidsObserveThreadOn296MembersAndClearsStoppedRuns() = runTest(testDispatcher) {
        val membersJson = (1..296).joinToString(",") { i ->
            """{"memberId":"m-$i","threadKey":"thr-child-$i","alias":"worker-$i","active":true,"lastReadSeq":$i}"""
        }
        val client = RecordingRpcCoreClient(dispatcher = testDispatcher) { rpc ->
            when (rpc.params.optJSONObject("action")?.optString("action").orEmpty()) {
                "read" -> CoreValueResult.Success("""{"events":[],"highWater":0,"epoch":"ep-1"}""")
                "members" -> CoreValueResult.Success("""{"memberships":[$membersJson]}""")
                "plan_read" -> CoreValueResult.Success("""{"plan":{"revision":1,"outcomes":[]}}""")
                "channel" -> CoreValueResult.Success("""{"channels":[]}""")
                else -> CoreValueResult.Success("{}")
            }
        }
        client.customWorkspace.value = client.customWorkspace.value.copy(
            threads = listOf(threadSummary("env-hub::thr-child-1", "env-hub", isRunning = true)),
        )
        val binding = RustProjectedThreadBoardBinding(
            boardId = "brd_296",
            coreClient = client,
            target = Wave11FRemoteTarget("env-hub", "thr-parent", null, null, null),
        )
        val vm = ThreadBoardViewModel(binding.client, "brd_296", canWrite = true, rescueClient = binding.rescueClient)
        val handle = binding.connect(vm)
        try {
            assertTrue("pushSnapshotToViewModels must NEVER call observeThread()", client.observedThreadCalls.isEmpty())
            assertTrue(vm.uiState.value.threadForceStopSupported)
            assertTrue(vm.uiState.value.forceStopAllowed)
            val row1 = vm.uiState.value.rescueRows.first { it.memberId == "m-1" }
            assertTrue(row1.canStop && row1.canForceStop)
            vm.requestForceStopMember("m-1")
            assertTrue(vm.uiState.value.rescue.pendingForceStop != null)

            // When all runs finish, a subsequent snapshot must clear activeRunIds & pending confirmation.
            client.customWorkspace.value = client.customWorkspace.value.copy(
                threads = listOf(threadSummary("env-hub::thr-child-1", "env-hub", isRunning = false)),
            )
            assertTrue(binding.loadSnapshotOnce())
            assertTrue("observeThread must still never be called", client.observedThreadCalls.isEmpty())
            val stoppedRow = vm.uiState.value.rescueRows.first { it.memberId == "m-1" }
            assertFalse("Stopped run must clear canStop", stoppedRow.canStop)
            assertFalse("Stopped run must clear canForceStop", stoppedRow.canForceStop)
            assertEquals("Stale force-stop confirmation must be pruned", null, vm.uiState.value.rescue.pendingForceStop)
        } finally {
            handle.close()
        }
    }

    @Test
    fun s2P0_3_boardOverviewSourceHasZeroEagerLoopAndNeedsYouCountIsExactOn296Members() {
        assertFalse(mainSrcFile("features/threads/board/ThreadBoardOverview.kt").readText().contains("members.forEach"))
        val memberships = (1..296).map { i -> BoardMembership(memberId = "m-$i", threadKey = "thr-$i", alias = "w-$i", active = i <= 200, lastReadSeq = i.toLong()) }
        val events = (1..1000).map { seq ->
            when {
                seq <= 100 -> BoardEvent(eventId = "ev-$seq", seq = seq.toLong(), kind = BoardEventKind.ASK, author = BoardAuthor.Member("m-$seq"), text = "Ask $seq", createdAtMs = seq * 1000L)
                seq in 101..120 -> BoardEvent(eventId = "ev-$seq", seq = seq.toLong(), kind = BoardEventKind.ASK, author = BoardAuthor.Member("m-${100 + seq}"), text = "Dep $seq", createdAtMs = seq * 1000L)
                seq in 501..550 -> BoardEvent(eventId = "ev-$seq", seq = seq.toLong(), kind = BoardEventKind.DONE, author = BoardAuthor.Member("m-${seq - 500}"), text = "Done", createdAtMs = seq * 1000L)
                else -> BoardEvent(eventId = "ev-$seq", seq = seq.toLong(), kind = BoardEventKind.PROGRESS, author = BoardAuthor.Member("m-${((seq - 1) % 296) + 1}"), text = "P", createdAtMs = seq * 1000L)
            }
        }
        assertEquals(50, boardNeedsYouCount(projectBoardAttention(events, emptyMap()), events, memberships))
    }

    // -------------------------------------------------------------------------
    // S2-P0-4: Cross-machine HistorySearchSheet opens hits on target host
    // -------------------------------------------------------------------------

    @Test
    fun s2P0_4_crossHostAndSameRawIdHistoryHitsResolveAccurately() {
        val crossHostHit = HistorySearchHit(
            threadId = "env-linux::thr-1",
            title = "Linux Thread",
            source = HistoryHitSource.ASSISTANT,
            snippet = "Fixed",
            messageId = "msg-9",
            hostName = "Linux Box",
        )
        // Same raw threadId ("thr-1") on a DIFFERENT host ("env-linux" vs "env-mac") must NOT jump locally!
        assertEquals(
            Wave11FHistoryHitAction.OpenThread(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-linux", "thr-1")))),
            resolveWave11FHistoryHitAction("env-mac", "thr-1", emptyList(), crossHostHit) { true },
        )

        val sameThreadScopedHit = HistorySearchHit("env-mac::thr-1", "Current", HistoryHitSource.ASSISTANT, "Target", "msg-2")
        val items = listOf(ThreadFeedItem("msg-2", ThreadMessageKind.ASSISTANT, "assistant", "Target", "now"))
        assertEquals(
            Wave11FHistoryHitAction.JumpInThread(0),
            resolveWave11FHistoryHitAction("env-mac", "thr-1", items, sameThreadScopedHit) { true },
        )

        assertTrue(isRemoteMachineThreadId("goat2-remote:node-b:thr-9"))
        assertTrue(isRemoteMachineThreadId("env-a::goat2-remote:node-b:thr-9"))
        assertFalse(isRemoteMachineThreadId("env-a::thr-9"))
    }

    @Test
    fun s2P0_4_fallbackHistorySearchFiltersThreadScopeByHostAndPreservesCrossHostEnv() = runTest(testDispatcher) {
        val fallbackClient = FallbackOnlyCoreClient(
            searchMatches = listOf(
                ThreadMessageSearchMatch(
                    environmentId = "env-mac",
                    threadId = "thr-1",
                    messageId = "m-mac",
                    source = "assistant",
                    snippet = "mac hit",
                    messageCreatedAt = null,
                ),
                ThreadMessageSearchMatch(
                    environmentId = "env-linux",
                    threadId = "thr-1",
                    messageId = "m-linux",
                    source = "assistant",
                    snippet = "linux hit",
                    messageCreatedAt = null,
                ),
            ),
        )
        fallbackClient.customWorkspace.value = fallbackClient.customWorkspace.value.copy(
            hosts = listOf(
                HostConnectionSummary("env-mac", "Mac", ConnectionRouteKind.PEN_RELAY, "mac.local", true, true),
                HostConnectionSummary("env-linux", "Linux", ConnectionRouteKind.PEN_RELAY, "linux.local", true, false),
            ),
        )
        val services = LiveWave11FThreadServices(fallbackClient)
        try {
            val threadOnly = services.historySearch.search(HistorySearchRequest("hit", HistorySearchScope.THREAD, "env-mac::thr-1"))
            assertEquals("THREAD scope must exclude same-raw-id hit from env-linux", 1, threadOnly.hits.size)
            assertEquals("env-mac", threadOnly.hits.single().environmentId)

            val allResult = services.historySearch.search(HistorySearchRequest("hit", HistorySearchScope.ALL, "thr-1"))
            val linuxHit = allResult.hits.first { it.messageId == "m-linux" }
            assertEquals(
                Wave11FHistoryHitAction.OpenThread(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-linux", "thr-1")))),
                resolveWave11FHistoryHitAction("env-mac", "thr-1", emptyList(), linuxHit) { true },
            )
        } finally {
            services.close()
        }
    }

    @Test
    fun s2P0_4_wave11fFeedOverlaysPassesHostScopedThreadIdToFindBarForSecondaryHost() {
        val surfaces = Wave11FThreadSurfaces(
            services = Wave11FServices.None,
            environmentId = "env-a",
            threadId = "thr-1",
        )
        assertEquals("env-a::thr-1", surfaces.scopedThreadKey)
        // Cross-host same-raw-ID hit must NOT match surfaces.scopedThreadKey
        val crossHostHit = HistorySearchHit(
            threadId = "env-b::thr-1",
            title = "Host B",
            source = HistoryHitSource.ASSISTANT,
            snippet = "cross-host match",
            messageId = "m-b",
            environmentId = "env-b",
        )
        val opened = mutableListOf<HistorySearchHit>()
        var localQueryMutated = false
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                ConversationFindBar(
                    entries = emptyList(),
                    hasOlderHistory = false,
                    onRevealMatch = {},
                    onClose = {},
                    initialQuery = "match",
                    onQueryChange = { localQueryMutated = true },
                    threadId = surfaces.scopedThreadKey,
                    historySearchClient = HistorySearchClient { HistorySearchResult(hits = listOf(crossHostHit)) },
                    onOpenHistoryHit = { hit, _ -> opened += hit },
                )
            }
        }
        ShadowLooper.idleMainLooper()
        assertFalse(localQueryMutated)
        assertTrue(opened.isEmpty())
    }

    // -------------------------------------------------------------------------
    // S2-P1-12 & S2-P1-13: Usage KO, 20-peer collapse, PTR on Fleet/Account/Terminals/Media
    // -------------------------------------------------------------------------

    @Config(sdk = [34], qualifiers = "w412dp-h2400dp")
    @Test
    fun s2P1_12_usageLimitsAndUsageScreenTabsLocalizeFullyInKoreanAndCollapse20Peers() {
        Locale.setDefault(Locale.KOREAN)
        val emptyPeers = (1..20).map { i -> UsagePeerMachine("peer-$i", "Host $i", "env-1", online = i % 2 == 0) }
        val env = UsageEnvironmentSummary(
            environmentId = "env-1",
            label = "Mac Studio",
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "grp-codex",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Main Codex",
                    openCodexReadings = "42%",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "acc-1",
                            accountId = "acc-1",
                            environmentId = "env-1",
                            provider = UsageProviderKind.CODEX,
                            displayName = "alice@example.com",
                            alsoVia = listOf("Mac mini"),
                            windows = listOf(UsageLimitWindow("w-5h", "5h", usedPercent = 35.0)),
                        ),
                    ),
                ),
            ),
            needsCursorKeychainEnable = true,
            externalUsageLinks = listOf(UsageExternalLink("Claude Web", "https://claude.ai/settings/usage")),
        )
        val state = UsageScreenUiState(
            tab = UsageTab.LIMITS,
            availableTabs = listOf(UsageTab.FLEET, UsageTab.LIMITS, UsageTab.USAGE),
            snapshot = UsageSnapshotData(
                window = UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"),
                environments = listOf(env),
                peers = emptyPeers,
                limitRefreshFailedLabels = listOf("Linux Box"),
            ),
            nowEpochMs = 1_000_000L,
        )
        assertEquals(20, state.collapsedEmptyLimitPeers.size)
        assertTrue(state.visibleLimitPeers.isEmpty())

        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        @Suppress("DEPRECATION")
        activity.resources.updateConfiguration(Configuration().apply { setLocale(Locale.KOREAN) }, activity.resources.displayMetrics)
        activity.setContent {
            GoatNativeTheme {
                UsageScreenContent(state = state)
            }
        }
        ShadowLooper.idleMainLooper()
        val allText = collectSemanticsText(rootSemantics(activity)).joinToString("\n")
        assertTrue("Expected Korean Fleet tab: $allText", allText.contains("플릿"))
        assertTrue("Expected Korean Remaining tab: $allText", allText.contains("남은 한도"))
        assertTrue("Expected Korean Tokens & cost tab: $allText", allText.contains("토큰 및 비용"))
        assertTrue("Expected Korean 20-peer collapsed summary: $allText", allText.contains("한도 정보 없는 기기 20대"))
        assertFalse(allText.contains("65% left"))
        assertFalse(allText.contains("OpenCodex reports"))
        assertFalse(allText.contains("Also via"))
    }

    @Test
    fun s2P1_12_stringsUsageLimitsXmlMatchesExactlyAcrossAll9Locales() {
        fun parseKeys(file: File): Map<String, String> {
            val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
            val nodes = doc.getElementsByTagName("string")
            return buildMap {
                for (i in 0 until nodes.length) {
                    val el = nodes.item(i)
                    put(el.attributes.getNamedItem("name").nodeValue, el.textContent)
                }
            }
        }
        val base = parseKeys(resFile("values/strings_usage_limits.xml"))
        assertTrue(base.size >= 50)
        for (dir in listOf("values-de", "values-es", "values-fr", "values-ja", "values-ko", "values-pt-rBR", "values-ru", "values-zh")) {
            val localized = parseKeys(resFile("$dir/strings_usage_limits.xml"))
            assertEquals("Key parity mismatch in $dir", base.keys, localized.keys)
            assertTrue(localized.values.all { it.isNotBlank() })
        }
    }

    @Test
    fun s2P1_13_usageFleetAccountTerminalsAndMediaStudioBehaviorallySupportPtr() = runTest(testDispatcher) {
        // 1. UsageAccountContent MissingAccount exposes Retry -> onRefresh + PTR
        var accountRefreshCalls = 0
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                UsageAccountContent(
                    detail = null,
                    nowEpochMs = 1_000L,
                    canPullToRefresh = true,
                    onNavigateBack = {},
                    onRefresh = { accountRefreshCalls += 1 },
                )
            }
        }
        ShadowLooper.idleMainLooper()
        val retryNode = findSemanticsNode(rootSemantics(activity, merged = true)) { node ->
            node.config.getOrNull(SemanticsProperties.Text)?.any { it.text.equals("Retry", ignoreCase = true) } == true &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue("MissingAccount must expose Retry recovery action", retryNode != null)
        retryNode!!.config[SemanticsActions.OnClick].action?.invoke()
        assertEquals(1, accountRefreshCalls)

        // 2. UsageScreenContent Fleet tab & ThreadsTerminalsView compose cleanly with PTR + scrollToTopNonce
        val fleetState = UsageScreenUiState(
            tab = UsageTab.FLEET,
            availableTabs = listOf(UsageTab.FLEET, UsageTab.LIMITS, UsageTab.USAGE),
            isSummaryRefreshing = false,
        )
        activity.setContent {
            GoatNativeTheme {
                UsageScreenContent(state = fleetState, onRefreshFleet = {})
            }
        }
        ShadowLooper.idleMainLooper()
        activity.setContent {
            GoatNativeTheme {
                ThreadsTerminalsView(
                    terminals = emptyList(),
                    connectedMachines = emptyList(),
                    threadTitles = emptyMap(),
                    onNewTerminal = null,
                    onOpenTerminal = null,
                    isRefreshing = false,
                    onRefresh = {},
                    scrollToTopNonce = 1,
                )
            }
        }
        ShadowLooper.idleMainLooper()

        // 3. MediaStudioController.pullRefresh toggles isRefreshing and preserves capabilities on error
        val gate = CompletableDeferred<CoreValueResult<MediaLibraryPage>>()
        var failNext = false
        val hostCalls = object : MediaHostCalls {
            override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery): CoreValueResult<MediaLibraryPage> =
                if (failNext) CoreValueResult.Failure("offline") else gate.await()

            override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
                if (failNext) {
                    CoreValueResult.Failure("offline")
                } else {
                    CoreValueResult.Success(
                        MediaCapabilitiesResponse(
                            models = emptyList(),
                            providers = listOf(
                                MediaProviderStatus(
                                    provider = "openai",
                                    displayName = "OpenAI",
                                    routeKind = MediaRouteKind.BYOK,
                                    enabled = true,
                                    ready = true,
                                ),
                            ),
                        ),
                    )
                }
        }
        val controller = MediaStudioController("env-1", hostCalls, this)
        val job = controller.pullRefresh()
        assertTrue(controller.state.value.isRefreshing)
        gate.complete(CoreValueResult.Success(MediaLibraryPage(items = emptyList(), total = 0, nextCursor = null)))
        job.join()
        assertFalse(controller.state.value.isRefreshing)
        assertEquals(MediaLibraryStatus.READY, controller.state.value.status)
        assertEquals(1, controller.capabilities.value.data?.providers?.size)

        failNext = true
        controller.pullRefresh().join()
        assertFalse(controller.state.value.isRefreshing)
        assertEquals(MediaLibraryStatus.ERROR, controller.state.value.status)
        assertEquals(MediaCapabilitiesStatus.ERROR, controller.capabilities.value.status)
        assertEquals("Transient capabilities error must preserve prior provider data", 1, controller.capabilities.value.data?.providers?.size)
    }

    // -------------------------------------------------------------------------
    // S2-P1-14: ThreadsEmptyState KO localization
    // -------------------------------------------------------------------------

    @Test
    fun s2P1_14_threadsEmptyStateCatalogAndFilteredLocalizeKoAndPreserveEn() {
        val koCatalog = deriveThreadsEmptyState(ThreadsCatalogEmptyInput(hasConnections = false), 0, Locale.KOREAN)
        val enCatalog = deriveThreadsEmptyState(ThreadsCatalogEmptyInput(hasConnections = false), 0, Locale.US)
        assertEquals("컴퓨터를 연결하세요", koCatalog.title)
        assertEquals("Connect your computer", enCatalog.title)

        val koSearching = deriveThreadsFilteredEmptyState("deploy", true, false, null, null, Locale.KOREAN)
        val koNoResults = deriveThreadsFilteredEmptyState("deploy", false, false, null, null, Locale.KOREAN)
        val koProject = deriveThreadsFilteredEmptyState("", false, false, "goat", null, Locale.KOREAN)
        val enProject = deriveThreadsFilteredEmptyState("", false, false, "goat", null, Locale.US)
        assertEquals("스레드 메시지 검색 중…", koSearching.title)
        assertEquals("결과 없음", koNoResults.title)
        assertEquals("goat에 스레드가 없습니다", koProject.title)
        assertEquals("No threads in goat", enProject.title)
    }

    // -------------------------------------------------------------------------
    // S2-P2-4: GoatProfileColorSwatch WCAG contrast
    // -------------------------------------------------------------------------

    @Test
    fun s2P2_4_profileColorSwatchMaximizesWcagContrastAcrossPaletteAndPastels() {
        val fallback = Color(0xFF111111)
        assertEquals(fallback, profileColorSwatchCheckTint(null, fallback))
        val allSwatches = listOf(
            0xFF18181B, 0xFF5F6672, 0xFFB4644A, 0xFF1B4ED8, 0xFF7259D6,
            0xFFBE5A97, 0xFFD6A23F, 0xFFE9782F, 0xFF5C9A57, 0xFF3E9DA0,
            0xFF8C8279, 0xFFFFE4B5, 0xFFFEF9C3, 0xFFE0F2FE, 0xFFFFFFFF,
        )
        for (hex in allSwatches) {
            val bg = Color(hex)
            val chosen = profileColorSwatchCheckTint(bg, fallback)
            val other = if (chosen == Color.White) Color(0xFF18181B) else Color.White
            assertTrue("Chosen tint must beat alternate ink on 0x${hex.toString(16)}", wcagContrastRatio(chosen, bg) >= wcagContrastRatio(other, bg))
            assertTrue("Contrast on 0x${hex.toString(16)} must be >= 4.3:1", wcagContrastRatio(chosen, bg) >= 4.3)
        }
        // Translucent light tint over white backing must switch to dark ink.
        assertEquals(Color(0xFF18181B), profileColorSwatchCheckTint(Color(0x33000000), fallback, backingSurface = Color.White))
    }

    // -------------------------------------------------------------------------
    // S2-P2-5: Thread Detail Find-in-Thread onLoadOlder pagination
    // -------------------------------------------------------------------------

    @Test
    fun s2P2_5_wave11fFeedOverlaysWiresHasOlderHistoryAndOnLoadOlder() {
        val client = RecordingRpcCoreClient(dispatcher = testDispatcher)
        val scopedKey = client.threadKey("env-1", "thr-1")
        client.setThreadSnapshot(
            scopedKey,
            ThreadDetailSnapshot(
                threadId = "thr-1",
                title = "Long Thread",
                environmentName = "Mac",
                modelLabel = "Codex",
                isStreaming = false,
                items = listOf(ThreadFeedItem("m-1", ThreadMessageKind.USER, "user", "hello world", "now")),
                hasMoreHistory = true,
            ),
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {} })
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        lateinit var surfacesRef: Wave11FThreadSurfaces
        activity.setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme {
                    val surfaces = rememberWave11FThreadSurfaces(client, "env-1", "thr-1")
                    surfacesRef = surfaces
                    Box(Modifier.fillMaxSize()) {
                        Wave11FFeedOverlays(
                            surfaces = surfaces,
                            items = listOf(ThreadFeedItem("m-1", ThreadMessageKind.USER, "user", "hello world", "now")),
                            listState = rememberLazyListState(),
                        )
                    }
                }
            }
        }
        ShadowLooper.idleMainLooper()
        surfacesRef.openFind(query = "older-token")
        ShadowLooper.idleMainLooper()

        val loadOlderNode = findSemanticsNode(rootSemantics(activity, merged = true)) { node ->
            node.config.getOrNull(SemanticsProperties.Text)?.any { it.text.contains("Load older", ignoreCase = true) } == true &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue("Expected clickable 'Load older' in ConversationFindBar", loadOlderNode != null)
        loadOlderNode!!.config[SemanticsActions.OnClick].action?.invoke()
        ShadowLooper.idleMainLooper()
        assertEquals(listOf(scopedKey), client.loadOlderCalls)
    }
}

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
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.GoatProfileColorSwatch
import si.goat.mobile.designsystem.components.profileColorSwatchCheckTint
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.RustProjectedThreadBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FFeedOverlays
import si.goat.mobile.features.liveview.overlay.Wave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.Wave11FRemoteTarget
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.rememberWave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolveWave11FHistoryHitAction
import si.goat.mobile.features.media.studio.MediaLibraryStatus
import si.goat.mobile.features.media.studio.MediaStudioController
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.projectBoardAttention
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.threads.list.ThreadsCatalogConnectionPhase
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.features.threads.list.deriveThreadsEmptyState
import si.goat.mobile.features.threads.list.deriveThreadsFilteredEmptyState
import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageExternalLink
import si.goat.mobile.features.usage.UsageLimitAccount
import si.goat.mobile.features.usage.UsageLimitGroup
import si.goat.mobile.features.usage.UsageLimitOriginKind
import si.goat.mobile.features.usage.UsageLimitWindow
import si.goat.mobile.features.usage.UsageLimitsPane
import si.goat.mobile.features.usage.UsagePeerMachine
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageScreenUiState
import si.goat.mobile.features.usage.UsageSnapshotData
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
 * Red-first regression suite for Android Beta .19 lane AND-20A:
 * - S2-P0-3: ThreadBoard canonical `force_stop` RPC + 296-member perf polish
 * - S2-P0-4: Cross-machine HistorySearchSheet HostScopedThreadId unwrapping
 * - S2-P1-12: UsageLimitsPane 20-peer collapse + full KO localization
 * - S2-P1-13: Terminals / Usage (Fleet & Account) / Media Studio Pull-to-Refresh + scrollToTop
 * - S2-P1-14: ThreadsEmptyState KO localization
 * - S2-P2-4: GoatProfileColorSwatch WCAG luminance checkmark contrast
 * - S2-P2-5: Thread Detail Find-in-Thread `onLoadOlder` pagination wiring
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
        private val threadFlows = LinkedHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
        val customWorkspace = MutableStateFlow(delegate.workspace.value)

        override val workspace: StateFlow<WorkspaceSnapshot> get() = customWorkspace
        override val liveViewDispatcher: CoroutineDispatcher get() = dispatcher
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        fun setThreadSnapshot(key: String, snapshot: ThreadDetailSnapshot?) {
            threadFlows.getOrPut(key) { MutableStateFlow(snapshot) }.value = snapshot
        }

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
            threadFlows.getOrPut(threadId) { MutableStateFlow(null) }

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

    private fun mainSrcFile(relPath: String): File {
        val candidates = listOf(
            File("app/src/main/java/si/goat/mobile/$relPath"),
            File("src/main/java/si/goat/mobile/$relPath"),
        )
        return candidates.firstOrNull { it.isFile }
            ?: error("Could not locate main source file $relPath from ${File(".").absolutePath}")
    }

    private fun resFile(relPath: String): File {
        val candidates = listOf(
            File("app/src/main/res/$relPath"),
            File("src/main/res/$relPath"),
        )
        return candidates.firstOrNull { it.isFile }
            ?: error("Could not locate res file $relPath from ${File(".").absolutePath}")
    }

    private fun findComposeViewRoot(view: View): ViewRootForTest? {
        if (view is ViewRootForTest) return view
        if (view is ViewGroup) {
            for (i in 0 until view.childCount) {
                findComposeViewRoot(view.getChildAt(i))?.let { return it }
            }
        }
        return null
    }

    private fun rootSemantics(activity: ComponentActivity, merged: Boolean = false): SemanticsNode {
        val owner = requireNotNull(findComposeViewRoot(activity.window.decorView)) {
            "Could not find Compose ViewRootForTest in activity hierarchy"
        }.semanticsOwner
        return if (merged) owner.rootSemanticsNode else owner.unmergedRootSemanticsNode
    }

    private fun wcagContrastRatio(fg: Color, bg: Color): Double {
        val l1 = fg.luminance().toDouble()
        val l2 = bg.luminance().toDouble()
        val lighter = max(l1, l2)
        val darker = min(l1, l2)
        return (lighter + 0.05) / (darker + 0.05)
    }
    private fun collectSemanticsText(root: SemanticsNode): List<String> {
        val out = mutableListOf<String>()
        root.config.getOrNull(SemanticsProperties.Text)?.forEach { out += it.text }
        root.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { out += it }
        root.children.forEach { out += collectSemanticsText(it) }
        return out
    }

    private fun findSemanticsNode(root: SemanticsNode, predicate: (SemanticsNode) -> Boolean): SemanticsNode? {
        if (predicate(root)) return root
        for (child in root.children) {
            val found = findSemanticsNode(child, predicate)
            if (found != null) return found
        }
        return null
    }

    // -------------------------------------------------------------------------
    // S2-P0-3: ThreadBoard canonical force_stop RPC & 296-member perf polish
    // -------------------------------------------------------------------------

    @Test
    fun s2P0_3_boardRescueForceStopDispatchesOrchestrationChangeForceStopNotSoftStop() = runTest(testDispatcher) {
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

        val result = binding.rescueClient.forceStop(
            threadId = "goat2-remote:node-worker-2:thr-child-7",
            runId = "run-stuck-99",
        )

        assertEquals(BoardRescueResult.Ok, result)
        assertTrue(
            "forceStop must NOT alias to soft stopThreadRun; stopped=${client.stoppedThreads}",
            client.stoppedThreads.isEmpty(),
        )
        val call = client.recordedRpcs.firstOrNull { it.method == "orchestration_change" }
        assertTrue(
            "forceStop must dispatch orchestration_change RPC; recorded=${client.recordedRpcs.map { it.method }}",
            call != null,
        )
        val req = call!!.params.getJSONObject("request")
        assertEquals("force_stop", req.getString("op"))
        val input = req.getJSONObject("input")
        assertEquals("thr-child-7", input.getString("threadId"))
        assertEquals("run-stuck-99", input.getString("runId"))
        assertEquals("node-worker-2", input.getString("host"))
        assertEquals("env-hub", call.environmentId)
    }

    @Test
    fun s2P0_3_boardRescueForceStopNeverFallsBackToSoftStopWithoutRpc() = runTest(testDispatcher) {
        val fallbackClient = FallbackOnlyCoreClient()
        val binding = RustProjectedThreadBoardBinding(
            boardId = "brd_local",
            coreClient = fallbackClient,
            target = Wave11FRemoteTarget(
                transportEnvironmentId = "env-local",
                rawThreadId = "thr-1",
                remoteNodeId = null,
                remoteMachineName = null,
                machineRefJson = null,
            ),
        )

        val result = binding.rescueClient.forceStop("thr-child", "run-1")

        assertTrue("forceStop must fail cleanly when RPC is unavailable instead of soft-stopping", result is BoardRescueResult.Failure)
        assertTrue("forceStop must never invoke soft stopThreadRun", fallbackClient.stoppedThreads.isEmpty())
    }

    @Test
    fun s2P0_3_boardOverviewSourceHasZeroEagerMembersForEachLoop() {
        val overviewSrc = mainSrcFile("features/threads/board/ThreadBoardOverview.kt").readText()
        assertFalse(
            "ThreadBoardOverview.kt must not retain eager members.forEach loop",
            overviewSrc.contains("members.forEach"),
        )
    }

    @Test
    fun s2P0_3_boardNeedsYouCountHandles296MembersAnd1000EventsAccurately() {
        val memberships = (1..296).map { i ->
            BoardMembership(
                memberId = "m-$i",
                threadKey = "thr-$i",
                alias = "worker-$i",
                active = i <= 200,
                lastReadSeq = i.toLong(),
            )
        }
        val events = (1..1000).map { seq ->
            when {
                // 100 asks from active members m-1..m-100
                seq <= 100 -> BoardEvent(
                    eventId = "ev-$seq",
                    seq = seq.toLong(),
                    kind = BoardEventKind.ASK,
                    author = BoardAuthor.Member("m-$seq"),
                    text = "Active ask $seq",
                    createdAtMs = seq * 1000L,
                )
                // 20 asks from departed members m-201..m-220 (stale)
                seq in 101..120 -> BoardEvent(
                    eventId = "ev-$seq",
                    seq = seq.toLong(),
                    kind = BoardEventKind.ASK,
                    author = BoardAuthor.Member("m-${100 + seq}"),
                    text = "Departed ask $seq",
                    createdAtMs = seq * 1000L,
                )
                // 50 DONE events finishing m-1..m-50 (makes their earlier asks stale)
                seq in 501..550 -> BoardEvent(
                    eventId = "ev-$seq",
                    seq = seq.toLong(),
                    kind = BoardEventKind.DONE,
                    author = BoardAuthor.Member("m-${seq - 500}"),
                    text = "Done ${seq - 500}",
                    createdAtMs = seq * 1000L,
                )
                else -> BoardEvent(
                    eventId = "ev-$seq",
                    seq = seq.toLong(),
                    kind = BoardEventKind.PROGRESS,
                    author = BoardAuthor.Member("m-${((seq - 1) % 296) + 1}"),
                    text = "Progress $seq",
                    createdAtMs = seq * 1000L,
                )
            }
        }
        val attention = projectBoardAttention(events, emptyMap())
        val count = boardNeedsYouCount(attention, events, memberships)
        // 100 active asks minus 50 finished = 50 live needs-you; 20 departed asks also stale.
        assertEquals(50, count)
    }

    @Test
    fun s2P0_3_boardSnapshotPopulatesRescueForceStopSupportAndActiveRunIds() = runTest(testDispatcher) {
        val client = RecordingRpcCoreClient(dispatcher = testDispatcher) { rpc ->
            val action = rpc.params.optJSONObject("action")?.optString("action").orEmpty()
            when (action) {
                "read" -> CoreValueResult.Success("""{"events":[],"highWater":0,"epoch":"ep-1"}""")
                "members" -> CoreValueResult.Success(
                    """{"memberships":[{"memberId":"m-1","threadKey":"thr-child-1","alias":"worker-1","active":true,"lastReadSeq":1}]}""",
                )
                "plan_read" -> CoreValueResult.Success("""{"plan":{"revision":1,"outcomes":[]}}""")
                "channel" -> CoreValueResult.Success("""{"channels":[]}""")
                else -> CoreValueResult.Success("{}")
            }
        }
        val scopedMemberKey = client.threadKey("env-hub", "thr-child-1")
        client.setThreadSnapshot(
            scopedMemberKey,
            ThreadDetailSnapshot(
                threadId = "thr-child-1",
                title = "Worker 1",
                environmentName = "Hub",
                modelLabel = "Codex",
                isStreaming = true,
                items = listOf(
                    ThreadFeedItem(
                        id = "item-1",
                        kind = ThreadMessageKind.ASSISTANT,
                        authorLabel = "assistant",
                        body = "Working...",
                        timestampLabel = "now",
                        runId = "run-live-42",
                    ),
                ),
                runBoundaries = listOf(ThreadRunBoundary(runId = "run-live-42")),
            ),
        )
        val binding = RustProjectedThreadBoardBinding(
            boardId = "brd_rescue",
            coreClient = client,
            target = Wave11FRemoteTarget(
                transportEnvironmentId = "env-hub",
                rawThreadId = "thr-parent",
                remoteNodeId = null,
                remoteMachineName = null,
                machineRefJson = null,
            ),
        )
        val vm = ThreadBoardViewModel(
            client = binding.client,
            boardId = "brd_rescue",
            canWrite = true,
            rescueClient = binding.rescueClient,
        )
        val handle = binding.connect(vm)
        try {
            val state = vm.uiState.value
            assertTrue("threadForceStopSupported should be true when LiveViewHostRpc is available", state.threadForceStopSupported)
            assertTrue("forceStopAllowed should be true on writable board", state.forceStopAllowed)
            val row = state.rescueRows.firstOrNull { it.memberId == "m-1" }
            assertTrue("Expected active rescue row for m-1", row != null)
            assertEquals("run-live-42", row!!.activeRunId)
            assertTrue("canStop must be true for streaming member", row.canStop)
            assertTrue("canForceStop must be true for streaming member", row.canForceStop)
        } finally {
            handle.close()
        }
    }

    // -------------------------------------------------------------------------
    // S2-P0-4: Cross-machine HistorySearchSheet opens hits on target host
    // -------------------------------------------------------------------------

    @Test
    fun s2P0_4_crossHostHistoryHitUnwrapsHostScopedThreadIdAndOpensOnTargetHost() {
        val hit = HistorySearchHit(
            threadId = "env-linux::thr-remote-42",
            title = "Linux Build",
            source = HistoryHitSource.ASSISTANT,
            snippet = "Fixed the flaky test",
            messageId = "msg-9",
            hostName = "Linux Box",
        )

        val action = resolveWave11FHistoryHitAction(
            environmentId = "env-mac",
            currentThreadId = "thr-local-1",
            items = emptyList(),
            hit = hit,
            canDrawThread = { true },
        )

        assertEquals(
            Wave11FHistoryHitAction.OpenThread(
                GoatRoute.Thread(
                    GoatThreadTarget.Existing(
                        GoatThreadRef(environmentId = "env-linux", threadId = "thr-remote-42"),
                    ),
                ),
            ),
            action,
        )
    }

    @Test
    fun s2P0_4_sameThreadHistoryHitMatchesAcrossScopedAndUnscopedIds() {
        val items = listOf(
            ThreadFeedItem(id = "msg-2", kind = ThreadMessageKind.ASSISTANT, authorLabel = "assistant", body = "Target match", timestampLabel = "now"),
            ThreadFeedItem(id = "msg-1", kind = ThreadMessageKind.USER, authorLabel = "user", body = "Question", timestampLabel = "now"),
        )
        val hit = HistorySearchHit(
            threadId = "env-mac::thr-local-1",
            title = "Current thread",
            source = HistoryHitSource.ASSISTANT,
            snippet = "Target match",
            messageId = "msg-2",
            hostName = "Mac Studio",
        )

        val action = resolveWave11FHistoryHitAction(
            environmentId = "env-mac",
            currentThreadId = "thr-local-1",
            items = items,
            hit = hit,
            canDrawThread = { true },
        )

        assertEquals(Wave11FHistoryHitAction.JumpInThread(0), action)
    }

    @Test
    fun s2P0_4_fallbackHistorySearchPreservesCrossHostEnvironmentId() = runTest(testDispatcher) {
        val fallbackClient = FallbackOnlyCoreClient(
            searchMatches = listOf(
                ThreadMessageSearchMatch(
                    environmentId = "env-linux",
                    threadId = "thr-remote-99",
                    source = "assistant",
                    snippet = "cross host match",
                    messageId = "msg-7",
                    messageCreatedAt = null,
                ),
            ),
        )
        fallbackClient.customWorkspace.value = fallbackClient.customWorkspace.value.copy(
            hosts = listOf(
                HostConnectionSummary(
                    id = "env-mac",
                    name = "Mac",
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = "mac.local",
                    isOnline = true,
                    isActive = true,
                ),
                HostConnectionSummary(
                    id = "env-linux",
                    name = "Linux",
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = "linux.local",
                    isOnline = true,
                    isActive = false,
                ),
            ),
        )
        val services = LiveWave11FThreadServices(fallbackClient)
        try {
            val result = services.historySearch.search(
                HistorySearchRequest(
                    query = "cross host",
                    scope = HistorySearchScope.ALL,
                    threadId = "thr-local-1",
                ),
            )
            assertEquals(1, result.hits.size)
            val action = resolveWave11FHistoryHitAction(
                environmentId = "env-mac",
                currentThreadId = "thr-local-1",
                items = emptyList(),
                hit = result.hits.single(),
                canDrawThread = { true },
            )
            assertEquals(
                Wave11FHistoryHitAction.OpenThread(
                    GoatRoute.Thread(
                        GoatThreadTarget.Existing(
                            GoatThreadRef(environmentId = "env-linux", threadId = "thr-remote-99"),
                        ),
                    ),
                ),
                action,
            )
        } finally {
            services.close()
        }
    }

    // -------------------------------------------------------------------------
    // S2-P1-12: UsageLimitsPane 20-peer collapse + Korean localization
    // -------------------------------------------------------------------------

    @Config(sdk = [34], qualifiers = "w412dp-h2400dp")
    @Test
    fun s2P1_12_usageLimitsPaneCollapses20EmptyPeersAndLocalizesCopyInKorean() {
        Locale.setDefault(Locale.KOREAN)
        val emptyPeers = (1..20).map { i ->
            UsagePeerMachine(
                nodeId = "peer-$i",
                name = "Host $i",
                viaEnvironmentId = "env-1",
                online = i % 2 == 0,
                limitGroups = emptyList(),
            )
        }
        val group = UsageLimitGroup(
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
                    windows = listOf(
                        UsageLimitWindow(id = "w-5h", label = "5h", usedPercent = 35.0),
                    ),
                ),
            ),
        )
        val env = UsageEnvironmentSummary(
            environmentId = "env-1",
            label = "Mac Studio",
            limitGroups = listOf(group),
            needsCursorKeychainEnable = true,
            externalUsageLinks = listOf(
                UsageExternalLink(label = "Claude Web", url = "https://claude.ai/settings/usage"),
            ),
        )
        val state = UsageScreenUiState(
            snapshot = UsageSnapshotData(
                window = UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"),
                environments = listOf(env),
                peers = emptyPeers,
                limitRefreshFailedLabels = listOf("Linux Box"),
            ),
            nowEpochMs = 1_000_000L,
        )

        assertEquals("All 20 empty peers must collapse", 20, state.collapsedEmptyLimitPeers.size)
        assertTrue("Zero empty peers should render as full cards", state.visibleLimitPeers.isEmpty())

        val koConfig = Configuration().apply { setLocale(Locale.KOREAN) }
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        activity.resources.updateConfiguration(koConfig, activity.resources.displayMetrics)
        activity.setContent {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(2000.dp)) {
                    UsageLimitsPane(
                        state = state,
                        onOpenAccount = { _, _, _ -> },
                        onEnableCursorKeychain = {},
                        onOpenExternalUrl = {},
                    )
                }
            }
        }
        ShadowLooper.idleMainLooper()

        val root = rootSemantics(activity)
        val allText = collectSemanticsText(root).joinToString("\n")

        assertTrue("Expected Korean collapsed summary in rendered text: $allText", allText.contains("한도 정보 없는 머신 20대"))
        assertFalse("Hardcoded English '% left' must not leak in KO: $allText", allText.contains("65% left"))
        assertFalse("Hardcoded English 'OpenCodex reports' must not leak in KO: $allText", allText.contains("OpenCodex reports"))
        assertFalse("Hardcoded English 'Also via' must not leak in KO: $allText", allText.contains("Also via"))
        assertFalse("Hardcoded English 'could not refresh limits' must not leak in KO: $allText", allText.contains("could not refresh limits"))
    }

    @Test
    fun s2P1_12_stringsUsageLimitsXmlMatchesExactlyBetweenEnAndKo() {
        fun parseKeys(file: File): Map<String, String> {
            val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file)
            val nodes = doc.getElementsByTagName("string")
            val out = LinkedHashMap<String, String>()
            for (i in 0 until nodes.length) {
                val el = nodes.item(i)
                val name = el.attributes.getNamedItem("name").nodeValue
                out[name] = el.textContent
            }
            return out
        }
        val en = parseKeys(resFile("values/strings_usage_limits.xml"))
        val ko = parseKeys(resFile("values-ko/strings_usage_limits.xml"))
        assertEquals("EN and KO strings_usage_limits.xml must have identical key sets", en.keys, ko.keys)
        assertTrue("Expected >= 30 localized usage limit/account strings", en.size >= 30)
        for ((k, v) in ko) {
            assertTrue("KO value for $k must not be blank", v.isNotBlank())
        }
    }

    @Test
    fun s2P1_13_mediaStudioControllerPullRefreshTogglesIsRefreshingOnSuccessAndFailure() = runTest(testDispatcher) {
        val gate = CompletableDeferred<CoreValueResult<MediaLibraryPage>>()
        var failNext = false
        val hostCalls = object : MediaHostCalls {
            override suspend fun fetchMediaLibrary(
                environmentId: String,
                query: MediaLibraryQuery,
            ): CoreValueResult<MediaLibraryPage> = if (failNext) {
                CoreValueResult.Failure("offline")
            } else {
                gate.await()
            }

            override suspend fun fetchMediaCapabilities(environmentId: String): CoreValueResult<MediaCapabilitiesResponse> =
                CoreValueResult.Success(MediaCapabilitiesResponse(models = emptyList(), providers = emptyList()))
        }
        val controller = MediaStudioController(
            environmentId = "env-1",
            hostCalls = hostCalls,
            scope = this,
        )
        val job = controller.pullRefresh()
        assertTrue("pullRefresh must set isRefreshing=true while request is in flight", controller.state.value.isRefreshing)
        gate.complete(CoreValueResult.Success(MediaLibraryPage(items = emptyList(), nextCursor = null, total = 0)))
        job.join()
        assertFalse("pullRefresh must clear isRefreshing=false after success", controller.state.value.isRefreshing)
        assertEquals(MediaLibraryStatus.READY, controller.state.value.status)

        failNext = true
        controller.pullRefresh().join()
        assertFalse("pullRefresh must clear isRefreshing=false after failure", controller.state.value.isRefreshing)
        assertEquals(MediaLibraryStatus.ERROR, controller.state.value.status)
    }

    // -------------------------------------------------------------------------
    // S2-P1-13: Terminals / Usage Fleet & Account / Media Studio PTR
    // -------------------------------------------------------------------------

    @Test
    fun s2P1_13_terminalsUsageFleetAccountAndMediaStudioWirePullToRefresh() {
        val terminalsSrc = mainSrcFile("features/threads/list/ThreadsTerminalsView.kt").readText()
        val usageScreenSrc = mainSrcFile("features/usage/UsageScreen.kt").readText()
        val usageAccountSrc = mainSrcFile("features/usage/UsageAccountScreen.kt").readText()
        val mediaScreenSrc = mainSrcFile("features/media/studio/MediaStudioScreen.kt").readText()

        assertTrue("ThreadsTerminalsView must wire PullToRefresh", terminalsSrc.contains("PullToRefresh"))
        assertTrue("UsageAccountScreen must wire pullToRefresh", usageAccountSrc.contains("pullToRefresh"))
        assertTrue("MediaStudioScreen must wire pullToRefresh", mediaScreenSrc.contains("pullToRefresh"))

        val fleetBranch = usageScreenSrc.substringAfter("UsageTab.FLEET ->").substringBefore("UsageTab.LIMITS ->")
        assertTrue("UsageScreen UsageTab.FLEET branch must wire pullToRefresh", fleetBranch.contains("pullToRefresh"))
    }

    // -------------------------------------------------------------------------
    // S2-P1-14: ThreadsEmptyState KO localization
    // -------------------------------------------------------------------------

    @Test
    fun s2P1_14_threadsEmptyStateCatalogAndFilteredReturnKoreanUnderKoreanLocale() {
        Locale.setDefault(Locale.KOREAN)

        val catalogEmpty = deriveThreadsEmptyState(
            ThreadsCatalogEmptyInput(hasConnections = false),
            projectCount = 0,
        )
        assertFalse(
            "Catalog empty title must be localized in KO, got '${catalogEmpty.title}'",
            catalogEmpty.title == "Connect your hub",
        )

        val searching = deriveThreadsFilteredEmptyState(
            searchQuery = "deploy",
            isSearchPending = true,
            searchFailed = false,
            selectedProjectTitle = null,
            selectedMachineLabel = null,
        )
        val noResults = deriveThreadsFilteredEmptyState(
            searchQuery = "deploy",
            isSearchPending = false,
            searchFailed = false,
            selectedProjectTitle = null,
            selectedMachineLabel = null,
        )
        val noThreadsInProject = deriveThreadsFilteredEmptyState(
            searchQuery = "",
            isSearchPending = false,
            searchFailed = false,
            selectedProjectTitle = "goat",
            selectedMachineLabel = null,
        )

        assertFalse("Searching title must be Korean, got '${searching.title}'", searching.title == "Searching thread messages…")
        assertFalse("No results title must be Korean, got '${noResults.title}'", noResults.title == "No results")
        assertFalse("Project empty title must be Korean, got '${noThreadsInProject.title}'", noThreadsInProject.title.startsWith("No threads in"))
    }

    // -------------------------------------------------------------------------
    // S2-P2-4: GoatProfileColorSwatch luminance checkmark contrast
    // -------------------------------------------------------------------------

    @Test
    fun s2P2_4_profileColorSwatchSwitchesCheckmarkContrastOnLightSwatches() {
        val swatchSrc = mainSrcFile("designsystem/components/GoatProfileColorSwatch.kt").readText()
        assertFalse(
            "GoatProfileColorSwatch must not hardcode Color.White for every non-null color",
            swatchSrc.contains("if (color == null) theme.foreground else Color.White"),
        )

        val fallback = Color(0xFF111111)
        assertEquals(fallback, profileColorSwatchCheckTint(null, fallback))

        val darkSwatches = listOf(0xFF18181B, 0xFF5F6672, 0xFFB4644A, 0xFF1B4ED8, 0xFF7259D6)
        for (hex in darkSwatches) {
            val bg = Color(hex)
            val tint = profileColorSwatchCheckTint(bg, fallback)
            assertEquals("Dark swatch 0x${hex.toString(16)} should use White checkmark", Color.White, tint)
            assertTrue(
                "Chosen tint on 0x${hex.toString(16)} must have higher contrast than dark ink",
                wcagContrastRatio(tint, bg) >= wcagContrastRatio(Color(0xFF18181B), bg),
            )
            assertTrue("Contrast on 0x${hex.toString(16)} must meet >= 4.3:1", wcagContrastRatio(tint, bg) >= 4.3)
        }

        val lightAndPastelSwatches = listOf(0xFFBE5A97, 0xFFD6A23F, 0xFFE9782F, 0xFF5C9A57, 0xFF3E9DA0, 0xFF8C8279, 0xFFFFE4B5, 0xFFFEF9C3, 0xFFE0F2FE, 0xFFFFFFFF)
        for (hex in lightAndPastelSwatches) {
            val bg = Color(hex)
            val tint = profileColorSwatchCheckTint(bg, fallback)
            assertEquals("Light/pastel swatch 0x${hex.toString(16)} should use dark ink checkmark", Color(0xFF18181B), tint)
            assertTrue(
                "Chosen tint on 0x${hex.toString(16)} must beat White contrast",
                wcagContrastRatio(tint, bg) > wcagContrastRatio(Color.White, bg),
            )
            assertTrue("Contrast on 0x${hex.toString(16)} must meet >= 4.3:1", wcagContrastRatio(tint, bg) >= 4.3)
        }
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
                items = listOf(
                    ThreadFeedItem(id = "m-1", kind = ThreadMessageKind.USER, authorLabel = "user", body = "hello world", timestampLabel = "now"),
                ),
                hasMoreHistory = true,
            ),
        )
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Thread) {}
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        lateinit var surfacesRef: Wave11FThreadSurfaces
        activity.setContent {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme {
                    val surfaces = rememberWave11FThreadSurfaces(client, "env-1", "thr-1")
                    surfacesRef = surfaces
                    val listState = rememberLazyListState()
                    Box(Modifier.fillMaxSize()) {
                        Wave11FFeedOverlays(
                            surfaces = surfaces,
                            items = listOf(
                                ThreadFeedItem(id = "m-1", kind = ThreadMessageKind.USER, authorLabel = "user", body = "hello world", timestampLabel = "now"),
                            ),
                            listState = listState,
                        )
                    }
                }
            }
        }
        ShadowLooper.idleMainLooper()
        surfacesRef.openFind(query = "older-token")
        ShadowLooper.idleMainLooper()

        val root = rootSemantics(activity, merged = true)
        val loadOlderNode = findSemanticsNode(root) { node ->
            val texts = node.config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty()
            texts.any { it.contains("Load older", ignoreCase = true) } &&
                node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        assertTrue(
            "Expected 'Load older' clickable action in ConversationFindBar when hasMoreHistory=true; texts=${collectSemanticsText(root)}",
            loadOlderNode != null,
        )
        loadOlderNode!!.config[SemanticsActions.OnClick].action?.invoke()
        ShadowLooper.idleMainLooper()

        assertTrue(
            "Clicking Load older in Find bar must call coreClient.loadOlderThreadHistory; calls=${client.loadOlderCalls}",
            client.loadOlderCalls.isNotEmpty(),
        )
    }
}

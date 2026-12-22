package si.goat.mobile

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import java.io.ByteArrayInputStream
import java.io.File
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertTrue
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ShareIntentIntake
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.navigation.GoatThreadRef
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.usage.UsageRange
import si.goat.mobile.features.usage.UsageViewModel

/** Android Beta .21 lane A7: usage date ranges, New Task delivery and shared attachments. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21NewTaskOutboxAndUsageRangeTest {
    private val mainDispatcher = UnconfinedTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(mainDispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private fun aggregate(tokens: Long, cost: Double) = JSONObject()
        .put("eventCount", 1).put("inputTokens", tokens).put("cacheReadTokens", 0).put("cacheWriteTokens", 0)
        .put("outputTokens", 0).put("reasoningTokens", 0).put("totalTokens", tokens).put("effectiveCostUsd", cost)

    private fun usageResponse(omitMonth: Boolean = false): String {
        val windows = linkedMapOf("today" to 10L, "week7d" to 70L, "month30d" to 300L, "all" to 9_000L)
            .filterKeys { !(omitMonth && it == "month30d") }
        val ledger = JSONObject()
        val totals = JSONObject()
        windows.forEach { (key, tokens) ->
            ledger.put(key, JSONObject().put("window", key).put("totals", aggregate(tokens, tokens / 10.0)))
            totals.put(key, aggregate(tokens, tokens / 10.0))
        }
        val machine = JSONObject()
            .put("machine", JSONObject().put("nodeId", "node-mini").put("name", "Mac mini"))
            .put("status", "reporting").put("totals", totals)
        return JSONObject().put("usageLedger", ledger)
            .put("usageLedgerScope", JSONObject().put("machines", JSONArray().put(machine)).put("omittedMachines", 0))
            .toString()
    }

    private fun attachLiveClient(bridge: FakeNativeClientBridge, dispatcher: CoroutineDispatcher): LiveGoatCoreClient {
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = dispatcher)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = SOCKET, attachmentEpoch = 1L, connected = true,
            ),
        )
        bridge.emitInboundFrame(ENV, SOCKET, JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Studio").toString())
        return client
    }

    /** The app's own chain: view model, cutover gate, live client, host. */
    private fun TestScope.usageViewModel(response: String): UsageViewModel {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge().apply { rpcResponder = { true to response } }
        val live = attachLiveClient(bridge, dispatcher)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        runCurrent()
        return UsageViewModel(gated, "usage", { NOW_MS }, ZoneId.of("UTC"), autoLoad = false)
    }

    @Test
    fun p08_fleetTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectAllMachines()
        for ((range, tokens) in listOf(
            UsageRange.DAY_1 to 10L, UsageRange.DAYS_7 to 70L, UsageRange.DAYS_30 to 300L, UsageRange.ALL to 9_000L,
        )) {
            vm.selectRange(range)
            runCurrent()
            val ledger = vm.uiState.value.scopedLedger
            assertEquals("summary for $range", tokens, ledger?.summary?.totalTokens)
            assertEquals("machine row for $range", tokens, ledger?.machines?.single()?.totalTokens)
            assertEquals("machine cost for $range", tokens / 10.0, ledger?.machines?.single()?.costUsd ?: -1.0, 0.0001)
        }
    }

    @Test
    fun p08_singleMachineTotalsFollowTheSelectedRange() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse())
        vm.selectRange(UsageRange.DAYS_7)
        vm.selectPeerMachine("node-mini", "Mac mini")
        runCurrent()
        assertEquals(70L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
        vm.selectRange(UsageRange.DAYS_30)
        runCurrent()
        assertEquals(300L, vm.uiState.value.scopedLedger?.summary?.totalTokens)
    }

    @Test
    fun p08_missingWindowIsNotReportedAsAllTime() = runTest(mainDispatcher) {
        val vm = usageViewModel(usageResponse(omitMonth = true))
        vm.selectRange(UsageRange.DAYS_30)
        vm.selectAllMachines()
        runCurrent()
        val machine = vm.uiState.value.scopedLedger?.machines?.single()
        assertEquals("node-mini", machine?.nodeId)
        assertNull(machine?.totalTokens)
        assertNull(machine?.costUsd)
    }

    private fun prStart() = NewTaskStartRequest(
        requestId = "req-pr", environmentId = ENV, projectId = "proj-goat", workspaceRoot = "/work/goat",
        workspaceMode = NewTaskWorkspaceMode.WORKTREE, branch = "feat/x", worktreePath = null, startFromOrigin = true,
        pullRequestReference = "https://github.com/goat-si/goat/pull/42",
        selection = ComposerSelection(modelId = "", modelLabel = ""), text = "Fix it", attachments = emptyList(),
    )

    private fun checkoutResponse(worktreePath: String?, onHead: Boolean) = JSONObject().put(
        "gitPreparePullRequestThread",
        JSONObject().put("branch", "pr/42").put("worktreePath", worktreePath ?: JSONObject.NULL).put("isOnPullRequestHead", onHead),
    ).toString()

    @Test
    fun p120_pullRequestIsCheckedOutBeforeTheThreadStarts() = runTest(mainDispatcher) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            true to if (rpc.method == "git_prepare_pull_request_thread") checkoutResponse("/work/.wt/pr-42", true) else """{"threadId":"thr-new"}"""
        }
        val live = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val result = live.startNewTask(prStart())
        assertTrue("start: $result", result is CoreValueResult.Success)
        assertEquals(
            listOf("git_prepare_pull_request_thread", "start_thread"),
            bridge.sentRpcs.map { it.method }.filter { it == "git_prepare_pull_request_thread" || it == "start_thread" },
        )
        val checkout = JSONObject(bridge.sentRpcs.first { it.method == "git_prepare_pull_request_thread" }.paramsJson)
        assertEquals("/work/goat", checkout.getString("cwd"))
        assertEquals("https://github.com/goat-si/goat/pull/42", checkout.getString("reference"))
        assertEquals("worktree", checkout.getString("mode"))
        val start = JSONObject(bridge.sentRpcs.last { it.method == "start_thread" }.paramsJson)
        assertEquals("/work/.wt/pr-42", start.getString("cwd"))
        assertEquals("root", start.getJSONObject("workspaceStrategy").getString("type"))
        assertEquals("pr/42", start.getJSONObject("workspaceStrategy").getString("branch"))
    }

    @Test
    fun p120_staleOrMissingPullRequestWorktreeStartsNothing() = runTest(mainDispatcher) {
        for (response in listOf(checkoutResponse(null, true), checkoutResponse("/work/.wt/pr-42", false))) {
            val bridge = FakeNativeClientBridge()
            bridge.rpcResponder = { rpc -> true to if (rpc.method == "git_prepare_pull_request_thread") response else """{"threadId":"thr-new"}""" }
            val live = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
            assertTrue(live.startNewTask(prStart()) is CoreValueResult.Failure)
            assertTrue(bridge.sentRpcs.none { it.method == "start_thread" })
        }
    }

    @Test
    fun p180_sharedFileIsCopiedIntoTheAppBeforeItsPermissionExpires() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val uri = Uri.parse("content://com.example.photos/shot.png")
        val bytes = ByteArray(4_096) { (it % 251).toByte() }
        shadowOf(context.contentResolver).registerInputStream(uri, ByteArrayInputStream(bytes))
        val drafts = ThreadDraftStore()
        val intent = Intent(Intent.ACTION_SEND).setType("image/png").putExtra(Intent.EXTRA_STREAM, uri)
        ShareIntentIntake.routeShareIntent(
            context, intent, GoatThreadRef(ENV, "thr-1"), { env, thread -> "$env::$thread" }, drafts,
            mimeResolver = { "image/png" }, metadataResolver = { "shot.png" to bytes.size.toLong() },
        )
        val deadline = System.nanoTime() + 10_000_000_000L
        fun shared() = drafts.get("$ENV::thr-1").attachments.single()
        while (!shared().uriString.orEmpty().startsWith("file:") && System.nanoTime() < deadline) Thread.sleep(10)
        assertEquals("file", Uri.parse(shared().uriString).scheme)
        assertArrayEquals(bytes, File(Uri.parse(shared().uriString).path!!).readBytes())
        assertEquals("shot.png", shared().name)
    }

    private companion object {
        const val ENV = "env-hub-1"
        const val SOCKET = "pen-env-hub-1-1"
        val NOW_MS: Long = Instant.parse("2026-12-22T09:00:00Z").toEpochMilli()
    }
}

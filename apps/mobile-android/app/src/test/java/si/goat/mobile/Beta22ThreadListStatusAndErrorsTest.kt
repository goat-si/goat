package si.goat.mobile

import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsPolicy
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.find.unavailableSearchHosts
import si.goat.mobile.features.threads.list.ArrangeThreadsModel
import si.goat.mobile.features.threads.list.ArrangeThreadsRows
import si.goat.mobile.features.threads.list.ThreadHostAccessSnapshot
import si.goat.mobile.features.threads.list.ThreadsLiveStatusReconciler
import si.goat.mobile.features.threads.list.ThreadsLiveWorkingGuard
import si.goat.mobile.features.threads.list.threadGroupCards
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Card status after late and stale frames, a move that cannot finish, and a live search that no computer answers. */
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

    private fun pinned(id: String) = ThreadSummary(
        id = "env_1::$id", title = "Pinned $id", projectName = "goat", environmentName = "Studio", updatedRelativeLabel = "1m",
        environmentId = "env_1", isPinned = true, updatedEpochMs = NOW,
    )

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
    }
}

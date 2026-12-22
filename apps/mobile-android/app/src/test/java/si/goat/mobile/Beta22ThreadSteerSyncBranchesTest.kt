package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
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
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.RustHistoryBackfillApplyResult
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustReplayGap
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientItemParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.resolveWave11FHistoryHitAction
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardState
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry
import si.goat.mobile.features.threads.agents.nativeStopProblem
import si.goat.mobile.features.threads.detail.COMPACTION_ITEM_TYPE
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ThreadBranchProjection
import si.goat.mobile.features.threads.detail.ThreadChildResult
import si.goat.mobile.features.threads.detail.ThreadCompactBeforeSend
import si.goat.mobile.features.threads.detail.ThreadCompactBeforeSendState
import si.goat.mobile.features.threads.detail.ThreadContextUsage
import si.goat.mobile.features.threads.detail.ThreadContextUsageReading
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadLogFacts
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadLongPaste
import si.goat.mobile.features.threads.detail.ThreadMessageLink
import si.goat.mobile.features.threads.detail.ThreadMessageLinks
import si.goat.mobile.features.threads.detail.ThreadOlderHistory
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.features.threads.detail.ThreadRefresher
import si.goat.mobile.features.threads.detail.ThreadReplayGap
import si.goat.mobile.features.threads.detail.ThreadReplayGapFiller
import si.goat.mobile.features.threads.detail.ThreadRunStopPhase
import si.goat.mobile.features.threads.detail.ThreadSyncStore
import si.goat.mobile.features.threads.detail.ThreadToolCallVisibility
import si.goat.mobile.features.threads.detail.ThreadTurnControl
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.ThreadWorktreeGap
import si.goat.mobile.features.threads.detail.ThreadWorktreeProblem
import si.goat.mobile.features.threads.detail.grantedApps
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed
import si.goat.mobile.features.threads.detail.mergeLinkedPrompt
import si.goat.mobile.features.threads.detail.mergeLiveComposerSuggestions
import si.goat.mobile.features.threads.detail.shouldRecoverFeedScrollAnchor
import si.goat.mobile.features.threads.detail.steerIntentBadge
import si.goat.mobile.features.threads.detail.withDelivery
import si.goat.mobile.features.threads.detail.withStartingRow
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .22 lane B22-A5: steer, sync, branches and the thread screen. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta22threadsteer"])
class Beta22ThreadSteerSyncBranchesTest {
    private val env = "host-mac-lan"
    private val rawThread = "thread-m3b"
    private val key = HostScopedThreadId.format(env, rawThread)

    @Before
    fun setUp() {
        Dispatchers.resetMain()
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ServerQueueAndHoldStore.clearAllForTests()
        ThreadLogFactsStore.clearAllForTests()
        ThreadCardStateStore.remove(key)
    }

    /** Compose keeps one dispatcher per class loader; work left on the looper between tests would leave it stuck. */
    @After
    fun drainLooper() {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
    }

    // ---- Steer ----

    private val steeredPage = """{"threadId":"t1","hasMore":false,"lines":[
        {"seq":1,"type":"input.accepted","inputId":"in-1","text":"Build it","mode":"followup","from":{"kind":"user"}},
        {"seq":2,"type":"run.started","runId":"r1","inputIds":["in-1"]},
        {"seq":3,"type":"item.completed","runId":"r1","item":{"id":"c1","type":"command_execution","status":"completed","command":"ls"}},
        {"seq":4,"type":"input.accepted","inputId":"in-2","text":"Use Kotlin","mode":"steer","from":{"kind":"user"}},
        {"seq":5,"type":"input.delivered","inputId":"in-2","runId":"r1","as":"steer","outcome":"accepted"},
        {"seq":6,"type":"item.completed","runId":"r1","item":{"id":"c2","type":"command_execution","status":"completed","command":"pwd"}}
    ]}"""

    @Test
    fun ts02_aDeliveredSteerKeepsItsIntentAndSplitsTheWork() {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage(steeredPage)
        val steer = page.items.first { it.body == "Use Kotlin" }
        assertTrue("Steer lost on the way from the log", steer.intent.isSteer)
        assertEquals("r1", steer.runId)
        assertFalse(page.items.first { it.body == "Build it" }.intent.isSteer)

        val source = ThreadFeedSourceResolver.resolve(null, page.items, isStreaming = false, boundaries = page.runBoundaries)
        val rows = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
        val message = rows.filterIsInstance<ThreadFeedRow.Message>().first { it.message.item.body == "Use Kotlin" }
        assertEquals("Steer", steerIntentBadge(message.message.intent, message.message.isUnread))
        val folds = rows.filterIsInstance<ThreadFeedRow.RunFold>()
        assertEquals("Work after the steer needs a fold of its own", 2, folds.map { it.fold.runId }.distinct().size)
    }

    @Test
    fun ts02_aSteerIsKnownBeforeTheAgentReadsIt() {
        fun line(json: String) = JSONObject(json)
        ThreadLogFactsStore.record("t2", listOf(line("""{"seq":1,"type":"run.started","runId":"r1","inputIds":["in-1"]}""")))
        val sent = ThreadLogFactsStore.record("t2", listOf(line("""{"seq":2,"type":"input.accepted","inputId":"in-2","mode":"steer"}""")))
        assertTrue(sent.getValue("in-2").intent.isSteer)
        // A steer the agent declined waits in the queue and is an ordinary message again.
        val declined = ThreadLogFactsStore.record("t2", listOf(line("""{"seq":3,"type":"input.delivered","inputId":"in-2","runId":"r1","outcome":"declined"}""")))
        assertEquals(ThreadFeedInputIntent.NORMAL, declined.getValue("in-2").intent)
        val shown = ThreadFeedItem("in-2", ThreadMessageKind.USER, "You", "Hi", "now", runId = "r1", intent = ThreadFeedInputIntent.STEER)
        assertFalse("The badge stays on a declined steer", shown.withDelivery(declined).intent.isSteer)
        assertNull("It waits for a turn of its own", shown.withDelivery(declined).runId)
        // One that was queued first and then promoted says so.
        ThreadLogFactsStore.record("t2", listOf(line("""{"seq":4,"type":"input.accepted","inputId":"in-3","mode":"followup"}""")))
        val promoted = ThreadLogFactsStore.record("t2", listOf(line("""{"seq":5,"type":"input.steering","inputId":"in-3","runId":"r1"}""")))
        assertEquals(ThreadFeedInputIntent.PROMOTED_QUEUED_TO_STEER, promoted.getValue("in-3").intent)
    }

    @Test
    fun ts02_aSteerInTheOutboxShowsAsWaitingToBeRead() {
        fun entry(mode: String) = NativeOutboxEntryRecord(
            entryId = "e-$mode", clientRequestId = "crq-1", environmentId = env, threadId = rawThread,
            payloadJson = """{"params":{"text":"Hi","mode":"$mode"}}""", status = OutboxStatus.QUEUED,
        )
        val (steer, queued) = LiveGoatCoreClientProjections.projectOutboxItems(listOf(entry("steer"), entry("queue")), env, rawThread)
        assertEquals("Steer · waiting to be read", steerIntentBadge(steer.intent, true))
        assertNull(steerIntentBadge(queued.intent, true))
    }

    @Test
    fun ts14to16_theCardAndTheSavedSettingDecideSteerAndStop() {
        ThreadCardStateStore.recordCard(key, JSONObject("""{"followUpMode":"followup","runStop":{"runId":"r1"}}"""))
        val card = ThreadCardStateStore.observe(key).value
        assertEquals(ComposerDispatchMode.QUEUE, ThreadTurnControl.followUp(null, ComposerDispatchMode.STEER, card))
        assertEquals(ComposerDispatchMode.QUEUE, ThreadTurnControl.followUp(null, ComposerDispatchMode.QUEUE, ThreadCardState()))
        assertEquals(ThreadRunStopPhase.STOPPING, ThreadTurnControl.stopPhase(ThreadRunStopPhase.NONE, card, "r1"))
        assertEquals("A Stop of an older run", ThreadRunStopPhase.NONE, ThreadTurnControl.stopPhase(ThreadRunStopPhase.NONE, card, "r2"))
        ThreadCardStateStore.recordLine(key, JSONObject("""{"type":"run.finished","runId":"r1"}"""))
        assertNull(ThreadCardStateStore.observe(key).value.runStop)

        fun canSteer(phase: ThreadRunStopPhase = ThreadRunStopPhase.NONE, items: List<ThreadFeedItem> = emptyList(), override: Set<String> = emptySet()) =
            ThreadTurnControl.canSteer(false, phase, "r1", items, override)
        assertTrue(canSteer())
        assertFalse("after Stop", canSteer(phase = ThreadRunStopPhase.STOPPING))
        assertFalse("while compacting", canSteer(items = listOf(compaction(ToolCallStatus.RUNNING))))
        assertTrue("after compacting", canSteer(items = listOf(compaction(ToolCallStatus.SUCCEEDED))))
        assertFalse("on another model", canSteer(override = setOf("r1")))
    }

    private fun compaction(status: ToolCallStatus) = ThreadFeedItem(
        "cmp", ThreadMessageKind.TOOL, "System", "", "now", runId = "r1",
        toolCall = ToolCallPayload(COMPACTION_ITEM_TYPE, "", "", "", status, "", itemType = COMPACTION_ITEM_TYPE),
    )

    /** The fold of a page or a resume: QueuedInput with its sender in source.kind (crates/goat2-contracts/src/log.rs). */
    private fun foldWith(vararg queued: String) = JSONObject("""{"queuedInputs":[${queued.joinToString(",")}]}""")

    @Test
    fun ts17_aQueuedChildReportIsNotSomethingThePersonWrote() {
        ServerQueueAndHoldStore.recordFold(key, foldWith(
            """{"inputId":"inp_mine","text":"Then run the tests","mode":"followup","source":{"kind":"user"},"createdBy":"user"}""",
            """{"inputId":"inp_child","text":"All green.","mode":"followup","source":{"kind":"child","threadId":"thr_kid"}}""",
        ))
        val queued = ServerQueueAndHoldStore.serverQueuedFor(key)
        assertEquals(listOf("inp_mine" to false, "inp_child" to true), queued.map { it.id to it.isInternalDelivery })
        val rows = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(snapshot(outbox = queued)), ThreadFeedDisclosure())
        assertEquals("What the person queued must stay in sight", listOf("inp_mine"), rows.filterIsInstance<ThreadFeedRow.PendingMessage>().map { it.item.id })
        val report = rows.filterIsInstance<ThreadFeedRow.Message>().single().message.item
        assertEquals(ThreadMessageKind.SYSTEM, report.kind)
        assertEquals("The card opens the child", "thr_kid", report.deliverySenderThreadId)

        ServerQueueAndHoldStore.clearAllForTests()
        for ((seq, id, from) in listOf(Triple(9, "inp_live", "user"), Triple(10, "inp_kid", "child"))) ServerQueueAndHoldStore.applyLiveLine(key, JSONObject(
            """{"seq":$seq,"type":"input.accepted","inputId":"$id","mode":"followup","from":{"kind":"$from"},"text":"Live"}""",
        ))
        assertEquals(listOf(false, true), ServerQueueAndHoldStore.serverQueuedFor(key).map { it.isInternalDelivery })
    }

    @Test
    fun ts20_ts22_ts23_compactionStartAndCutOffRows() {
        val running = requireNotNull(LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            JSONObject("""{"id":"k","type":"compaction","status":"running"}"""), seq = 0L, index = 0, timestampLabel = "now", runId = "r1",
            tsMs = 1L, hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        ))
        assertEquals("Compacting context", running.toolCall?.summary)
        assertEquals(ToolCallStatus.RUNNING, running.toolCall?.status)

        ServerQueueAndHoldStore.applyLiveLine(key, JSONObject(
            """{"seq":3,"type":"input.accepted","inputId":"inp_1","mode":"followup","startsRun":true,"from":{"kind":"user"},"text":"Go"}""",
        ))
        val model = ComposerModelOption("m1", "Model", "claude", emptyList(), emptyList(), providerInstanceId = "claude-1")
        val waiting = snapshot(models = listOf(model), selection = ComposerSelection(modelId = "m1", modelLabel = "Model", providerInstanceId = "claude-1"))
        assertEquals("Starting Claude", (withStartingRow(emptyList(), waiting, key).single() as ThreadFeedRow.Thinking).label)

        fun item(id: String, kind: ThreadMessageKind, at: Long, intent: ThreadFeedInputIntent = ThreadFeedInputIntent.NORMAL, cut: Boolean = false) =
            ThreadFeedItem(id, kind, "", id, "now", runId = "r1", createdAtEpochMs = at, intent = intent, wasInterrupted = cut)
        fun rows(cut: Boolean) = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(null, listOf(
            item("steer", ThreadMessageKind.USER, 3, ThreadFeedInputIntent.STEER), item("partial", ThreadMessageKind.ASSISTANT, 2, cut = cut),
            item("ask", ThreadMessageKind.USER, 1),
        ), isStreaming = false), ThreadFeedDisclosure())
        assertTrue(rows(cut = true).any { it is ThreadFeedRow.CutOffBySteer })
        assertFalse(rows(cut = false).any { it is ThreadFeedRow.CutOffBySteer })
    }

    // ---- Sync ----

    @Test
    fun ts10_theHeaderSaysSyncingOverSavedMessages() {
        val scope = kotlinx.coroutines.CoroutineScope(Dispatchers.Unconfined)
        val loading = ThreadSyncStore.launchTracked(scope, key) { awaitCancellation() }
        try {
            mounted(HostClient()) { assertNotNull("Syncing messages… never shows in ${shown()}", findContaining("Syncing messages…")) }
        } finally {
            scope.cancel()
        }
        assertTrue(loading.isCancelled)
        assertFalse("A load that ended must clear the notice", ThreadSyncStore.isSyncing(key))
    }

    @Test
    fun ts11_refreshDialsAgainWhenTheComputerIsSilent() = runTest(UnconfinedTestDispatcher()) {
        // The computer restarted: the old connection still counts as online and never answers.
        val dead = HostClient(online = true, answer = { awaitCancellation() })
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(dead, key).refresh())
        assertEquals(listOf("disconnect", "reconnect"), dead.connection)

        val offline = HostClient(online = false)
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(offline, key).refresh())
        assertEquals(listOf("reconnect"), offline.connection)

        val healthy = HostClient(online = true)
        assertEquals(CoreActionResult.Accepted, ThreadRefresher(healthy, key).refresh())
        assertEquals("A working connection is kept", emptyList<String>(), healthy.connection)

        val gone = HostClient(online = false, comesBack = false)
        assertTrue("A computer that stays away must be told", ThreadRefresher(gone, key).refresh() is CoreActionResult.Unavailable)
    }

    @Test
    fun ts11_aRefreshKeepsWhatOtherScreensSubscribedTo() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        assertTrue(client.runtime.subscribeOnHost("terminal:t1", HUB, "subscribe_terminal", JSONObject().put("terminalId", "t1")))
        client.observeThread(HostScopedThreadId.format(HUB, "thr-1"))
        val before = bridge.openedManagedSockets.count { it.first == HUB }

        // The bridge records requests and never answers, like a computer that restarted under an open connection.
        val refresher = ThreadRefresher(client, HostScopedThreadId.format(HUB, "thr-1"), answerTimeoutMs = 50, connectTimeoutMs = 50, syncTimeoutMs = 50)
        assertTrue(refresher.refresh() is CoreActionResult.Unavailable)
        assertEquals("A new connection must be dialled", before + 1, bridge.openedManagedSockets.count { it.first == HUB })

        bridge.sentSubscriptions.clear()
        connect(bridge, epoch = 2)
        val scopes = bridge.sentSubscriptions.map { it.scopeId }
        assertTrue("The terminal stayed dead: $scopes", "terminal:t1" in scopes)
        assertTrue("The thread stayed dead: $scopes", scopes.any { it.endsWith("thr-1") })
    }

    @Test
    fun ts11_aRefreshWaitsForTheMessages() = runTest(UnconfinedTestDispatcher()) {
        // The load is counted before it starts, so waiting for the end cannot finish too early.
        val gate = CompletableDeferred<Unit>()
        ThreadSyncStore.launchTracked(kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.test.StandardTestDispatcher(testScheduler)), key) { gate.await() }
        assertTrue(ThreadSyncStore.isSyncing(key))
        gate.complete(Unit)
        testScheduler.advanceUntilIdle()
        assertFalse(ThreadSyncStore.isSyncing(key))
    }

    @Test
    fun ts12_anUnconfirmedMessageOffersCheckResendAndDiscard() {
        // Every reason outbox_delivery/dispatch.rs and snapshot.rs write when nobody knows whether the message arrived.
        fun waiting(reason: String) = OutboxMessageItem("e1", key, "Hello there", errorReason = reason, status = OutboxStatus.FAILED)
        for (reason in listOf(
            "socket generation advanced before delivery ack", "in-flight delivery lease expired before ack", "process restarted before delivery ack",
            "in-flight delivery cancelled before ack", "socket disconnected after max delivery attempts exhausted",
        )) assertTrue(reason, isDeliveryUnconfirmed(waiting(reason)))
        assertFalse(isDeliveryUnconfirmed(waiting("Attachment upload failed. Retry to send this message.")))
        val item = waiting("socket reconnected before delivery ack")
        val client = HostClient(thread = snapshot(outbox = listOf(item)))
        mounted(client) {
            assertNull("Internal text must not reach the person", findContaining("before delivery ack"))
            for (label in listOf("Check", "Resend", "Discard")) assertNotNull(label, find(label))
        }
    }

    @Test
    fun ts13_aLongAbsenceFillsTheGapThroughTheClientThatOwnsIt() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val asked = mutableListOf<String>()
        var parts = 2
        // The Rust session: it issues the request ids, takes only answers to those, and closes the gap after two parts.
        val session = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RustThreadSessionBinding::class.java)) { _, method, args ->
            fun state(gap: Boolean) = RustThreadBackfillState(HUB, "thr-1", "e", 500L, if (gap) RustReplayGap(11L, 500L, 490L, "e", 500L) else null, null, null, gap)
            when (method.name) {
                "replayGapState", "applyThreadCaughtUpJson" -> state(gap = parts > 0)
                "beginHistoryBackfill" -> (args[2] as String).let { id ->
                    asked += id
                    RustHistoryBackfillCommand(id, "thr-1", null, 11L, 500L, args[4] as Int, null, """{"type":"history_backfill","reqId":"$id"}""")
                }
                "applyHistoryBackfillJson" -> {
                    val id = JSONObject(args[1] as String).optString("reqId")
                    val applied = id in asked
                    if (applied) parts -= 1
                    RustHistoryBackfillApplyResult(applied, "thr-1", id, if (applied) 1 else 0, parts > 0, null, null, parts > 0)
                }
                "openThreadSession", "closeThreadSession", "failHistoryBackfill", "clearReplayGap" -> true
                else -> null
            }
        } as RustThreadSessionBinding
        client.runtime.frames.setThreadSessionForTests(session)
        val filling = launch {
            ThreadReplayGapFiller.fill(client.runtime, HostScopedThreadId.format(HUB, "thr-1"), ThreadReplayGap(11, 500))
        }
        for (seq in listOf(300, 11)) {
            val socket = client.runtime.attachedSockets.getValue(HUB).socketId
            assertTrue("Nothing asked for the next part", bridge.sentRawTextFrames.any { it.second.contains(asked.last()) })
            client.runtime.frames.handleInboundFrame(HUB, socket, """{"type":"history_backfill","reqId":"${asked.last()}","threadId":"thr-1","hasMore":true,"lines":[
                {"seq":$seq,"type":"input.accepted","inputId":"in-$seq","mode":"followup","from":{"kind":"user"},"text":"Missed $seq"}]}""")
        }
        filling.join()
        assertEquals(0, parts)
        val texts = client.observeThread(HostScopedThreadId.format(HUB, "thr-1")).value?.items.orEmpty().map { it.body }
        assertTrue("The missed messages must show: $texts", texts.containsAll(listOf("Missed 300", "Missed 11")))
    }

    @Test
    fun ts13_thePastChangesNothingAboutNow() = runTest(UnconfinedTestDispatcher()) {
        val client = liveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        val thread = HostScopedThreadId.format(HUB, "thr-1")
        client.observeThread(thread)
        val question = PendingApproval("req-now", ProviderRequestKind.COMMAND, detail = "ls")
        fun said(id: String, kind: ThreadMessageKind, seq: Long?, run: String, live: Boolean = false) =
            ThreadFeedItem(id, kind, "", id, "now", runId = run, seq = seq, isStreaming = live, createdAtEpochMs = seq)
        val flow = client.runtime.threadFlows.getValue(thread)
        flow.value = snapshot(streaming = true, approvals = listOf(question), more = true).copy(
            threadId = thread,
            items = listOf(said("stream-now", ThreadMessageKind.ASSISTANT, null, "r9", live = true), said("now", ThreadMessageKind.USER, 900, "r9"), said("before", ThreadMessageKind.USER, 5, "r1")),
            runBoundaries = listOf(ThreadRunBoundary("r1", 1_000, 2_000), ThreadRunBoundary("r9", 9_000_000_000_000)),
        )
        val delta = client.runtime.streamingDeltaFlows.getOrPut(thread) { MutableStateFlow("") }.apply { value = "Half a sen" }
        // The answer to req-old is on the newer part, which comes first.
        ThreadLogFactsStore.record("thr-1", listOf(JSONObject("""{"seq":500,"type":"request.resolved","requestId":"req-old","outcome":"accept"}""")))
        client.runtime.frames.handleInboundFrame(HUB, client.runtime.attachedSockets.getValue(HUB).socketId, """{"type":"history_backfill","reqId":"x","threadId":"thr-1","hasMore":false,"lines":[
            {"seq":300,"type":"checkpoint","at":"2026-12-20T09:00:00Z","fold":{"queuedInputs":[],"pendingRequests":[]}},
            {"seq":301,"type":"input.accepted","inputId":"missed","mode":"followup","from":{"kind":"user"},"text":"Missed"},
            {"seq":302,"type":"run.started","runId":"r5","inputIds":["missed"],"at":"2026-12-20T09:00:01Z"},
            {"seq":303,"type":"request.opened","requestId":"req-old","kind":"approval","runId":"r5","summary":"Run it?"},
            {"seq":304,"type":"item.completed","runId":"r5","item":{"id":"a5","type":"assistant_message","status":"completed","text":"Old answer"}},
            {"seq":305,"type":"run.finished","runId":"r5","at":"2026-12-20T09:00:09Z"},
            {"seq":306,"type":"run.started","runId":"r6","inputIds":[],"at":"2026-12-20T09:01:00Z"}]}""")
        val after = requireNotNull(flow.value)
        assertTrue("The turn still runs", after.isStreaming)
        assertEquals("r9", after.runBoundaries.last().runId)
        assertEquals(listOf("r9"), after.runBoundaries.filter { it.finishedAtEpochMs == null }.map { it.runId })
        assertEquals("Half a sen", delta.value)
        assertEquals(listOf("req-now"), after.openApprovals().map { it.requestId })
        assertTrue("Earlier pages stay reachable", after.hasMoreHistory)
        val order = after.items.map { it.id }.filter { it in setOf("stream-now", "now", "a5", "missed", "before") }
        assertEquals("Newest first, the missed part in between", listOf("stream-now", "now", "a5", "missed", "before"), order)
    }

    @Test
    fun ts13_aFailedPartIsAskedForAgainAndThenLeftToLoadEarlier() = runTest(UnconfinedTestDispatcher()) {
        assertNull(ThreadReplayGap.of(JSONObject("{}")))
        assertEquals(ThreadReplayGap(11, 500), ThreadReplayGap.of(JSONObject("""{"replayGap":{"fromSeq":11,"toSeq":500}}""")))
        val answers = ArrayDeque(listOf(true, false, true))
        assertTrue(ThreadReplayGapFiller.fillOwned(key, isOpen = { answers.isNotEmpty() }) { answers.removeFirst() })
        assertFalse(ThreadReplayGapFiller.fillOwned(key, isOpen = { true }) { false })
    }

    // ---- History, branches, settings ----

    @Test
    fun a02_earlierMessagesShowLoadingThenRetry() = runTest(UnconfinedTestDispatcher()) {
        val answer = CompletableDeferred<CoreActionResult>()
        val client = HostClient(thread = snapshot(more = true), older = { answer.await() })
        val controller = ThreadFeedController(key, client, backgroundScope)
        controller.loadOlderHistory()
        assertEquals(ThreadOlderHistory.LOADING, controller.uiState.first { it.olderHistory != ThreadOlderHistory.IDLE }.olderHistory)
        answer.complete(CoreActionResult.Rejected("no"))
        assertEquals(ThreadOlderHistory.FAILED, controller.uiState.first { it.olderHistory != ThreadOlderHistory.LOADING }.olderHistory)
    }

    @Test
    fun ia115_editAndResendHidesTheOldBranchAndOffersIt() {
        val lines = listOf(
            """{"seq":1,"type":"run.started","runId":"r1","inputIds":["a"]}""",
            """{"seq":2,"type":"run.started","runId":"r2","inputIds":["b"]}""",
            """{"seq":3,"type":"branch.switched","activeHeadRunId":"r1","rewoundBeforeRunId":"r2"}""",
            """{"seq":4,"type":"run.started","runId":"r3","inputIds":["c"]}""",
        ).map(::JSONObject)
        ThreadLogFactsStore.record("t9", lines)
        val branches = ThreadLogFactsStore.branchesFor("t9")
        fun visible(run: String) = branches.isVisible(ThreadFeedItem("i-$run", ThreadMessageKind.ASSISTANT, "", "", "", runId = run))
        assertTrue(visible("r1"))
        assertFalse("The abandoned version still shows", visible("r2"))
        assertTrue(visible("r3"))
        assertEquals(listOf("r2" to false, "r3" to true), branches.optionsFor("r3").map { it.targetRunId to it.isActive })
        assertTrue("A turn from a page not loaded yet stays", visible("r-unknown"))
        assertEquals(ThreadBranchProjection.LINEAR, ThreadBranchProjection.project(lines.take(2).mapNotNull(ThreadLogFacts::of)))
    }

    @Test
    fun g01_hidingToolCallsKeepsFailures() {
        val ok = ThreadFeedActivity("a", 1, "r1", kind = ThreadFeedItemKind.COMMAND_EXECUTION, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "ls")
        val failed = ok.copy(indicatesFailure = true)
        assertEquals(ThreadFeedActivityOutcome.FAILURE, failed.outcome)
        assertTrue(ThreadToolCallVisibility.shows(ok, SettingsToolCallVisibility.SHOW_ALL))
        for (mode in SettingsToolCallVisibility.entries - SettingsToolCallVisibility.SHOW_ALL) {
            assertFalse("$mode", ThreadToolCallVisibility.shows(ok, mode))
            assertTrue("$mode hides a failure", ThreadToolCallVisibility.shows(failed, mode))
        }
        val running = ok.copy(lifecycle = ThreadFeedLifecycle.IN_PROGRESS)
        assertTrue(ThreadToolCallVisibility.shows(running, SettingsToolCallVisibility.HIDE_SUCCESSFUL))
        assertFalse(ThreadToolCallVisibility.shows(running, SettingsToolCallVisibility.HIDE_ALL))
    }

    @Test
    fun b01_theTypedReasonAnswersTheApproval() = runTest(UnconfinedTestDispatcher()) {
        val client = HostClient(thread = snapshot(approvals = listOf(PendingApproval("req-1", ProviderRequestKind.COMMAND, detail = "rm -rf build"))))
        val controller = ThreadFeedController(key, client, backgroundScope)
        controller.uiState.first { it.approval != null }
        assertTrue(controller.declineWithFeedback("Use gradle clean") {})
        val (method, params) = client.calls.first { it.first == "resolve_request" }
        assertEquals("resolve_request", method)
        assertEquals("decline", params.getString("outcome"))
        assertEquals("Use gradle clean", params.getString("text"))
        assertEquals("req-1", params.getString("requestId"))
    }

    @Test
    fun b03_aCleanedWorktreeIsAProblemAndAReadyOneIsNot() {
        val gone = requireNotNull(ThreadWorktreeProblem.of(JSONObject("""{"state":"cleaned","worktreePath":"/w","branch":"b","recreatable":false}""")))
        assertEquals(ThreadWorktreeGap.CLEANED, gone.gap)
        assertFalse(gone.canRestoreInPlace)
        assertNull(ThreadWorktreeProblem.of(JSONObject("""{"state":"present"}""")))
        mounted(HostClient(answer = { method ->
            if (method == "get_thread_workspace_status") """{"threadWorkspaceStatus":{"state":"missing","worktreePath":"/w","branch":"b"}}""" else null
        })) { assertNotNull(find("Start in a new worktree")) }
    }

    // ---- Links and navigation ----

    @Test
    fun a04_g309_linksCarryTheTurnAndThePrompt() {
        val review = GoatDeepLink.parse("${GoatDeepLink.appScheme}://threads/env/thr/review?turnRunId=r7") as GoatDeepLink.Route
        assertEquals(GoatRoute.ThreadReview(GoatThreadRef("env", "thr"), turnRunId = "r7"), review.route)
        val thread = GoatDeepLink.parse("${GoatDeepLink.appScheme}://threads/env/thr?prompt=Fix%20it") as GoatDeepLink.Detail
        assertEquals("Fix it", (thread.route as GoatRoute.Thread).prompt)
        assertEquals("Mine\n\nFix it", mergeLinkedPrompt("Mine", "Fix it"))
        assertEquals("Opening the link twice", "Fix it", mergeLinkedPrompt("Fix it", "Fix it"))
    }

    @Test
    fun b10_aHitThatIsNotLoadedIsLookedForInItsThread() {
        fun hit(thread: String) = HistorySearchHit(thread, "T", HistoryHitSource.USER, "s", messageId = "m-old", environmentId = env)
        val later = mutableListOf<Pair<String, String>>()
        val find = { thread: String, message: String -> later += thread to message }
        assertEquals(Wave11FHistoryHitAction.None, resolveWave11FHistoryHitAction(env, rawThread, emptyList(), hit(rawThread), find) { true })
        assertTrue(resolveWave11FHistoryHitAction(env, rawThread, emptyList(), hit("other"), find) { true } is Wave11FHistoryHitAction.OpenThread)
        assertEquals(listOf(rawThread to "m-old", "other" to "m-old"), later)
        ThreadPendingJumps.request("x", "1")
        ThreadPendingJumps.finish("x", "2")
        assertEquals("1", ThreadPendingJumps.requests.value["x"])
        ThreadPendingJumps.finish("x", "1")
        assertNull(ThreadPendingJumps.requests.value["x"])
    }

    @Test
    fun a09_severalRowsAtOnceKeepTheBottomInView() {
        fun recovers(index: Int, before: Int, after: Int) = shouldRecoverFeedScrollAnchor(
            previousRowCount = before, currentRowCount = after, firstVisibleItemIndex = index, totalItemsCount = after,
            visibleItemsCount = 5, isScrollInProgress = false, wasPinnedToBottom = true, previousBottomKey = "a", currentBottomKey = "b",
        )
        assertTrue(recovers(index = 3, before = 10, after = 13))
        assertFalse("Someone reading above stays there", recovers(index = 8, before = 10, after = 13))
    }

    // ---- Agents, composer ----

    @Test
    fun a15_aProviderAgentStopsThroughItsParent() {
        val agent = SubagentEntry(
            id = "sub-1", label = "Explore", runId = "r1", status = SubagentStatus.RUNNING, startedAtMs = 1, updatedAtMs = 2,
            providerName = "claudeAgent", isProviderNative = true,
        )
        assertTrue(canStopAgentSheetEntry(agent))
        assertFalse(canStopAgentSheetEntry(agent.copy(status = SubagentStatus.COMPLETED)))
        assertNull(nativeStopProblem(JSONObject("""{"stopAgents":[{"status":"stopping"}]}""")))
        assertNotNull("An accepted request that stopped nothing", nativeStopProblem(JSONObject("""{"stopAgents":[{"status":"unsupported"}]}""")))
    }

    @Test
    fun a18_ia106_linksAndChildResultsAreRead() {
        val links = ThreadMessageLinks.of("See [docs](https://a.b/c_(d)) and https://x.y/z. Edit `src/App.kt:12` or [it](goat-context:1).")
        assertTrue(ThreadMessageLink("https://x.y/z", isPath = false) in links)
        assertTrue(ThreadMessageLink("src/App.kt:12", isPath = true) in links)
        assertTrue(links.none { it.target.startsWith("goat-context") })
        assertEquals(
            ThreadChildResult("thr_kid", "Fix tests", "failed", "Two still fail."),
            ThreadChildResult.parse("[child thread thr_kid \"Fix tests\" finished: failed]\nTwo still fail."),
        )
        assertNull(ThreadChildResult.parse("The child thread finished."))
    }

    @Test
    fun b05_aModelMentionNamesItsProvider() {
        val model = ComposerModelOption("opus", "Opus", "claude", emptyList(), emptyList(), providerInstanceId = "claude-1")
        val twin = model.copy(providerInstanceId = "claude-2")
        val mentions = mergeLiveComposerSuggestions(key, emptyList(), emptyList(), emptyList(), listOf(model, twin))
        assertEquals(listOf("model:claude-1/opus ", "model:claude-2/opus "), mentions.map { it.insertText })
    }

    @Test
    fun b06_onlyALongPasteBecomesAFile() {
        val long = "x".repeat(ThreadLongPaste.THRESHOLD_BYTES + 1)
        assertEquals(long, ThreadLongPaste.insertedText("ab", "a${long}b"))
        assertNull(ThreadLongPaste.insertedText("ab", "a" + "x".repeat(ThreadLongPaste.THRESHOLD_BYTES) + "b"))
        assertNull("Typing after a long draft", ThreadLongPaste.insertedText(long, long + "y"))
        val file = requireNotNull(ThreadLongPaste.save(RuntimeEnvironment.getApplication(), long, listOf("pasted-text.txt")))
        assertEquals("pasted-text-2.txt", file.name)
        assertEquals(long.length.toLong(), file.sizeBytes)
    }

    @Test
    fun b08_onlyALongOldIdleThreadCompactsFirst() {
        val reading = ThreadContextUsageReading(0L, ThreadContextUsage(250_000, 1_000_000))
        val stale = ThreadCompactBeforeSend.STALE_AFTER_MS
        fun tokens(r: ThreadContextUsageReading = reading, driver: String = "claudeAgent", idle: Boolean = true, now: Long = stale) =
            ThreadCompactBeforeSend.tokens(r, driver, canCompact = true, isIdle = idle, nowMs = now)
        assertEquals(250_000L, tokens())
        assertNull(tokens(now = stale - 1))
        assertNull(tokens(idle = false))
        assertNull(tokens(driver = "codex"))
        assertNull(tokens(r = ThreadContextUsageReading(0L, ThreadContextUsage(1_000, 1_000_000))))
        assertFalse(ThreadCompactBeforeSend.compactsOnReturn(JSONObject("""{"idleCompaction":"off"}"""), "c1"))
        assertTrue(ThreadCompactBeforeSend.compactsOnReturn(
            JSONObject("""{"idleCompaction":"off","providerInstances":{"c1":{"config":{"idleCompaction":"onReturn"}}}}"""), "c1",
        ))
    }

    @Test
    fun b07_anUnavailableModelKeepsTheDraft() {
        val model = ComposerModelOption("m1", "Gone Model", "claude", emptyList(), emptyList(), providerInstanceId = "c1", isUnavailable = true)
        val client = HostClient(thread = snapshot(models = listOf(model), selection = ComposerSelection(modelId = "m1", modelLabel = "Gone Model", providerInstanceId = "c1")))
        val drafts = ThreadDraftStore(persistence = null).apply { put(key, ThreadDraftEntry(draftText = "Keep me")) }
        mounted(client, drafts) {
            click("Send message")
            assertNotNull(findContaining("Gone Model isn't available"))
            assertEquals("Keep me", drafts.get(key).draftText)
            assertTrue("Nothing may be sent", client.sent.isEmpty())
        }
        val command = ThreadDraftStore(persistence = null).apply { put(key, ThreadDraftEntry(draftText = "/status")) }
        mounted(client, command) {
            click("Send message")
            assertNotNull("A command needs no model", find("Session status"))
        }
    }

    @Test
    fun b11_endingComputerUseAsksFirstAndUsesTheCallAPhoneMayMake() {
        assertEquals(listOf("Safari"), grantedApps(JSONObject("""{"computerUseApps":{"threadId":"t","apps":[{"app":"Safari"}]}}""")))
        val client = HostClient(thread = snapshot(streaming = true), answer = { method ->
            if (method == "list_computer_use_apps") """{"computerUseApps":{"threadId":"t","apps":[{"app":"Safari"}]}}""" else null
        })
        mounted(client) {
            click("End computer use")
            assertTrue("The first tap only asks", client.calls.none { it.first == "stop_computer_use" })
            click("End computer use")
            val (_, params) = client.calls.single { it.first == "stop_computer_use" }
            assertFalse("The host refuses unknown fields", params.has("threadId"))
            assertTrue("The host refuses this one from a phone", client.calls.none { it.first == "revoke_computer_use_app" })
            assertNull(find("End computer use"))
        }
    }

    @Test
    fun b08_aCommandNeverCompactsTheThread() = runTest(UnconfinedTestDispatcher()) {
        val client = HostClient(thread = snapshot())
        val drafts = ThreadDraftStore(persistence = null)
        val model = ThreadViewModel(threadId = key, coreClient = client, scope = backgroundScope, draftStore = drafts)
        val compact = ThreadCompactBeforeSendState(client, key, backgroundScope).apply { tokens = 250_000L }
        var queued = 0
        fun send(text: String): Boolean {
            model.updateDraftText(text)
            assertEquals(text, model.uiState.value.draftText)
            return compact.compactThenSend(model) { queued += 1 }
        }
        assertFalse(send("/status"))
        assertFalse(send("  /compact"))
        assertTrue("A command must not start a compaction", client.sent.isEmpty())
        assertTrue(send("Continue"))
        assertEquals(listOf("/compact"), client.sent)
        assertEquals("The message follows the compaction", 1, queued)
        compact.tokens = 250_000L
        compact.keepsHistory = true
        assertFalse("Keeping the history sends as is", send("Continue"))
    }

    // ---- Harness ----

    private fun snapshot(
        outbox: List<OutboxMessageItem> = emptyList(), models: List<ComposerModelOption> = emptyList(),
        selection: ComposerSelection = ComposerSelection(), approvals: List<PendingApproval> = emptyList(),
        more: Boolean = false, streaming: Boolean = false,
    ) = ThreadDetailSnapshot(
        threadId = key, title = "Steer", environmentName = "Mac", modelLabel = "", isStreaming = streaming,
        items = listOf(ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "First", "now", runId = "r0", createdAtEpochMs = 1)).takeIf { outbox.isEmpty() }.orEmpty(),
        outbox = outbox, availableModels = models, composerSelection = selection, pendingApprovals = approvals, hasMoreHistory = more,
        hasLoadedHistory = true,
    )

    /** The real client over a bridge that records what it sends. */
    private fun liveClient(bridge: FakeNativeClientBridge, dispatcher: kotlinx.coroutines.CoroutineDispatcher): LiveGoatCoreClient {
        val store = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        CutoverPairedMachineStore(store).savePairedMachines(listOf(CutoverPairedMachineRecord(
            environmentId = HUB, label = "Mac Studio", nodeId = "pennode".padEnd(26, 'a'), remoteNoisePubB64 = "a".repeat(43), deviceId = "dev-hub",
            relays = listOf("wss://relay.example.com"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = null,
        )))
        val client = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, secretStore = store, ioDispatcher = dispatcher)
        connect(bridge, epoch = 1)
        return client
    }

    private fun connect(bridge: FakeNativeClientBridge, epoch: Long) {
        val socket = bridge.openedManagedSockets.last { it.first == HUB }.second.socketId
        bridge.emitChange(NativeClientChange(
            revision = epoch * 10, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socket, attachmentEpoch = epoch, connected = true,
        ))
        bridge.emitInboundFrame(HUB, socket, """{"type":"phone_hello","environmentId":"$HUB","label":"Mac Studio"}""")
    }

    /** One computer whose connection and answers a test decides. [answer] gives the raw result, or null for a refusal. */
    private class HostClient(
        thread: ThreadDetailSnapshot? = null,
        online: Boolean = true,
        private val comesBack: Boolean = true,
        private val older: suspend () -> CoreActionResult = { CoreActionResult.Accepted },
        private val answer: suspend (method: String) -> String? = { null },
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, LiveViewHostRpc {
        val connection = mutableListOf<String>()
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val sent = mutableListOf<String>()
        private val threadFlow = thread?.let { MutableStateFlow<ThreadDetailSnapshot?>(it) }
        private val shell = MutableStateFlow(hosts(base.workspace.value, online))
        override val workspace: StateFlow<WorkspaceSnapshot> = shell

        private fun hosts(from: WorkspaceSnapshot, online: Boolean) = from.copy(
            isOffline = !online, hosts = from.hosts.map { if (it.id == "host-mac-lan") it.copy(isOnline = online) else it },
        )

        /** Names the computer, as the live client does. */
        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = threadFlow ?: base.observeThread("thread-m3b")
        override suspend fun loadOlderThreadHistory(threadId: String) = older()
        override suspend fun disconnectHost(hostId: String): CoreActionResult {
            connection += "disconnect"
            shell.value = hosts(shell.value, online = false)
            return CoreActionResult.Accepted
        }
        override suspend fun reconnectNewTaskEnvironment(environmentId: String): CoreActionResult {
            connection += "reconnect"
            if (comesBack) shell.value = hosts(shell.value, online = true)
            return CoreActionResult.Accepted
        }
        override suspend fun sendMessageWithOptions(
            threadId: String, text: String, selection: ComposerSelection, attachments: List<si.goat.mobile.features.threads.ComposerAttachment>,
        ): CoreActionResult { sent += text; return CoreActionResult.Accepted }
        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            calls += method to params
            return answer(method)?.let { CoreValueResult.Success(it) } ?: if (method == "stop_computer_use" || method == "resolve_request") {
                CoreValueResult.Success("{}")
            } else {
                CoreValueResult.Failure("Not scripted: $method")
            }
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun mounted(client: GoatCoreClient, drafts: ThreadDraftStore = ThreadDraftStore(persistence = null), verify: Screen.() -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
                        ThreadDetailScreen(threadId = rawThread, coreClient = client, onNavigateBack = null, draftStore = drafts, threadRef = GoatThreadRef(env, rawThread))
                    }
                }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Screen(requireNotNull(root)).apply { idle() }.verify()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    private class Screen(private val root: RootForTest) {
        fun idle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
        }

        private fun roots(view: View?, out: MutableList<RootForTest>) {
            if (view is RootForTest) out += view
            if (view is ViewGroup) for (i in 0 until view.childCount) roots(view.getChildAt(i), out)
        }

        private fun nodes(): List<SemanticsNode> {
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            val all = mutableListOf(root)
            ShadowDialog.getShownDialogs().filter { it.isShowing }.forEach { roots(it.window?.decorView, all) }
            return all.distinct().flatMap { walk(it.semanticsOwner.rootSemanticsNode) }
        }

        private fun texts(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun shown(): List<String> = nodes().flatMap(::texts)
        fun find(text: String): SemanticsNode? = nodes().firstOrNull { text in texts(it) }
        fun findContaining(text: String): SemanticsNode? = nodes().firstOrNull { node -> texts(node).any { text in it } }

        fun click(text: String) {
            var node: SemanticsNode? = requireNotNull(find(text)) { "No '$text'" }
            while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
            requireNotNull(node) { "'$text' is not clickable" }.config[SemanticsActions.OnClick].action?.invoke()
            idle()
        }
    }

    private companion object {
        const val HUB = "env-hub"
    }
}

package si.goat.mobile.features.threads.detail

import android.content.Context
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.TerminalCursor
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus
import si.goat.mobile.features.devtools.terminal.encodeTerminalBracketedPaste
import si.goat.mobile.features.devtools.terminal.encodeTerminalPlainPaste
import si.goat.mobile.features.devtools.terminal.sendTerminalChunkedPayload
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.agents.ComposerTriggerAction
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class Beta18SlashSteerForceStopPasteTest {

    // -------------------------------------------------------------------------
    // 1. Slash Intercepts (seq 786 P0-6) & Session Status Sheet (P1-D4)
    // -------------------------------------------------------------------------

    @Test
    fun resolveComposerSendInterceptMatchesRnContract() {
        assertEquals(ComposerSendIntercept.Status, resolveComposerSendIntercept(" /STATUS ", attachmentCount = 1))
        assertEquals(ComposerSendIntercept.Board, resolveComposerSendIntercept("/board", attachmentCount = 0, boardOffered = true))
        assertNull(resolveComposerSendIntercept("/board", attachmentCount = 0, boardOffered = false))
        assertNull(resolveComposerSendIntercept("/board", attachmentCount = 1, boardOffered = true))
        assertEquals(ComposerSendIntercept.Fork, resolveComposerSendIntercept("/fork", attachmentCount = 2, inThread = true))
        assertNull(resolveComposerSendIntercept("/fork", attachmentCount = 0, inThread = false))
        assertEquals(ComposerSendIntercept.Clear, resolveComposerSendIntercept("/clear", attachmentCount = 0, inThread = true))
        assertNull(resolveComposerSendIntercept("/clear", attachmentCount = 1, inThread = true))
        assertEquals(ComposerSendIntercept.Usage, resolveComposerSendIntercept("/usage", attachmentCount = 0))
        assertEquals(ComposerSendIntercept.Usage, resolveComposerSendIntercept("/usage-limits", attachmentCount = 0))
        assertNull(resolveComposerSendIntercept("/usage", attachmentCount = 1))
        assertEquals(ComposerSendIntercept.Feedback(null), resolveComposerSendIntercept("/feedback", attachmentCount = 0))
        assertEquals(
            ComposerSendIntercept.Feedback("slow diff rendering"),
            resolveComposerSendIntercept("  /feedback   slow diff rendering ", attachmentCount = 0),
        )
        assertNull(resolveComposerSendIntercept("/feedback note", attachmentCount = 1))
        assertNull(resolveComposerSendIntercept("please check /status", attachmentCount = 0))
    }

    @Test
    fun typedSlashCommandsInterceptLocallyAndNeverSendToLlm() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val sendCount = AtomicInteger(0)
        val clearedThreads = mutableListOf<String>()
        val forkedThreads = mutableListOf<String>()
        val rpcCalls = mutableListOf<Triple<String?, String, JSONObject>>()

        val snapshotFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-mac::thr-1",
                title = "Beta 18 Work",
                environmentName = "Mac Studio",
                modelLabel = "gpt-5.4",
                isStreaming = false,
                items = emptyList(),
                composerSelection = ComposerSelection(
                    modelId = "gpt-5.4",
                    modelLabel = "gpt-5.4",
                    effort = "High",
                    mode = "Code",
                    providerInstanceId = "codex",
                ),
                availableModels = listOf(
                    ComposerModelOption(
                        id = "gpt-5.4",
                        label = "gpt-5.4",
                        provider = "Codex",
                        efforts = listOf("Low", "Medium", "High"),
                        modes = listOf("Code", "Plan"),
                    ),
                ),
                projectName = "goat",
                localWorkspaceAvailable = true,
            ),
        )

        val client = object :
            GoatCoreClient by base,
            ThreadExtendedActionsClient,
            ThreadsListActionsClient by base,
            LiveViewHostRpc {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshotFlow
            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                sendCount.incrementAndGet()
                return CoreActionResult.Accepted
            }
            override suspend fun clearThreadSession(threadId: String): CoreActionResult {
                clearedThreads.add(threadId)
                return CoreActionResult.Accepted
            }
            override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
                forkedThreads.add(threadId)
                return CoreActionResult.Accepted to "env-mac::thr-forked"
            }
            override val liveViewDispatcher: CoroutineDispatcher get() = Dispatchers.Unconfined
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                rpcCalls.add(Triple(environmentId, method, params))
                return CoreValueResult.Success("""{"feedbackId":"fb_123"}""")
            }
            override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = false
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) = AutoCloseable { }
            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) = AutoCloseable { }
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String) = CoreValueResult.Failure("unused")
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) = CoreValueResult.Failure("unused")
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) = CoreValueResult.Failure("unused")
        }

        val vm = ThreadViewModel(threadId = "env-mac::thr-1", coreClient = client, scope = backgroundScope)
        vm.setHasBoard(true)

        // 1. /status opens real Session Status bottom sheet (no toast flash) & preserves attachments
        vm.addAttachment("log.txt", AttachmentKind.FILE, "1 KB")
        vm.updateDraftText("/status")
        vm.sendMessage()
        assertEquals("", vm.uiState.value.draftText)
        assertEquals(1, vm.uiState.value.attachments.size)
        assertTrue(vm.uiState.value.showStatusSheet)
        assertNull(vm.uiState.value.feedbackMessage)
        val status = requireNotNull(vm.uiState.value.statusSnapshot)
        assertEquals("Codex · gpt-5.4 · High", status.providerModel)
        assertEquals("Mac Studio", status.machine)
        assertEquals("goat", status.workspace)
        vm.dismissStatusSheet()
        assertFalse(vm.uiState.value.showStatusSheet)

        // Popover OPEN_STATUS also opens sheet instead of toast flash
        vm.selectPopoverRow(
            ComposerPopoverRow(
                id = "cmd:status",
                title = "/status",
                description = "Show session status",
                insertText = "",
                icon = ComposerPopoverIcon.TERMINAL,
                action = ComposerTriggerAction.OPEN_STATUS,
            ),
        )
        assertTrue(vm.uiState.value.showStatusSheet)
        assertNull(vm.uiState.value.feedbackMessage)
        vm.dismissStatusSheet()

        // 2. /fork preserves attachments and invokes onOpenThread
        var openedForkId: String? = null
        vm.updateDraftText("/fork")
        vm.sendMessage(onOpenThread = { openedForkId = it })
        assertEquals("", vm.uiState.value.draftText)
        assertEquals(1, vm.uiState.value.attachments.size)
        assertEquals(listOf("env-mac::thr-1"), forkedThreads)
        assertEquals("env-mac::thr-forked", openedForkId)

        // Remove attachment before 0-attachment commands
        vm.removeAttachment(vm.uiState.value.attachments.first().id)

        // 3. /board opens board
        var boardOpened = false
        vm.updateDraftText("/board")
        vm.sendMessage(onOpenBoard = { boardOpened = true })
        assertTrue(boardOpened)
        assertEquals("", vm.uiState.value.draftText)

        // 4. /clear clears session
        vm.updateDraftText("/clear")
        vm.sendMessage()
        assertEquals(listOf("env-mac::thr-1"), clearedThreads)
        assertEquals("Session cleared.", vm.uiState.value.feedbackMessage)

        // 5. /usage invokes callback (and /usage-limits also intercepts)
        var usageOpened = false
        vm.updateDraftText("/usage")
        vm.sendMessage(onOpenUsage = { usageOpened = true })
        assertTrue(usageOpened)

        // 6. /feedback dispatches provider.uploadFeedback on Codex thread
        val rpcCountBeforeFeedback = rpcCalls.size
        vm.updateDraftText("/feedback great mobile speed")
        vm.sendMessage()
        val feedbackCalls = rpcCalls.drop(rpcCountBeforeFeedback)
        assertEquals(1, feedbackCalls.size)
        assertEquals("provider.uploadFeedback", feedbackCalls.first().second)
        assertEquals("thr-1", feedbackCalls.first().third.getString("threadId"))
        assertEquals("great mobile speed", feedbackCalls.first().third.getString("reason"))
        assertEquals("Feedback sent to OpenAI (fb_123).", vm.uiState.value.feedbackMessage)

        // None of the 6 slash commands ever leaked to sendMessageWithOptions!
        assertEquals(0, sendCount.get())
    }

    // -------------------------------------------------------------------------
    // 2. Mid-Run Steer vs Queue Toggle (P0-D2)
    // -------------------------------------------------------------------------

    @Test
    fun composerSendPresentationAndThreadViewModelPropagateDispatchMode() = runTest(UnconfinedTestDispatcher()) {
        val editing = resolveComposerSendPresentation(editingQueuedMessage = true, running = true)
        assertEquals("Update queued message", editing.label)
        assertNull(editing.action)

        val idleOnline = resolveComposerSendPresentation(running = false, deliveryDeferred = false)
        assertEquals("Send", idleOnline.label)
        assertFalse(idleOnline.offersFollowUpChoice)

        val idleOffline = resolveComposerSendPresentation(running = false, deliveryDeferred = true)
        assertEquals("Queue", idleOffline.label)
        assertNull(idleOffline.action)

        val runningSteer = resolveComposerSendPresentation(running = true, canSteer = true, followUpBehavior = ComposerDispatchMode.STEER)
        assertEquals("Steer", runningSteer.label)
        assertEquals(ComposerDispatchMode.STEER, runningSteer.action)
        assertEquals(ComposerDispatchMode.QUEUE, runningSteer.alternate)
        assertTrue(runningSteer.offersFollowUpChoice)

        val runningQueue = resolveComposerSendPresentation(running = true, canSteer = true, followUpBehavior = ComposerDispatchMode.QUEUE)
        assertEquals("Queue", runningQueue.label)
        assertEquals(ComposerDispatchMode.QUEUE, runningQueue.action)
        assertEquals(ComposerDispatchMode.STEER, runningQueue.alternate)

        val runningCannotSteer = resolveComposerSendPresentation(running = true, canSteer = false, followUpBehavior = ComposerDispatchMode.STEER)
        assertEquals("Queue", runningCannotSteer.label)
        assertEquals(ComposerDispatchMode.QUEUE, runningCannotSteer.action)
        assertNull(runningCannotSteer.alternate)
        assertFalse(runningCannotSteer.offersFollowUpChoice)

        val base = PreviewGoatCoreClient()
        val capturedModes = mutableListOf<ComposerDispatchMode?>()
        val streamingSnapshot = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-run",
                title = "Streaming",
                environmentName = "Studio",
                modelLabel = "gpt-5.4",
                isStreaming = true,
                items = emptyList(),
                composerSelection = ComposerSelection(modelId = "gpt-5.4", modelLabel = "gpt-5.4", mode = "Code"),
            ),
        )
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = streamingSnapshot
            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                capturedModes.add(currentCoroutineContext()[ComposerDispatchModeContext]?.dispatchMode)
                return CoreActionResult.Accepted
            }
        }
        val vm = ThreadViewModel("env-1::thr-run", client, backgroundScope)
        assertEquals(ComposerDispatchMode.STEER, vm.uiState.value.followUpBehavior)
        assertEquals(ComposerDispatchMode.STEER, vm.uiState.value.sendPresentation.action)

        // Default mid-run send -> STEER
        vm.updateDraftText("pivot to fix tests first")
        vm.sendMessage()
        assertEquals(listOf(ComposerDispatchMode.STEER), capturedModes)

        // Toggle to QUEUE -> sends QUEUE
        vm.toggleFollowUpBehavior()
        assertEquals(ComposerDispatchMode.QUEUE, vm.uiState.value.followUpBehavior)
        vm.updateDraftText("after that run lint")
        vm.sendMessage()
        assertEquals(listOf(ComposerDispatchMode.STEER, ComposerDispatchMode.QUEUE), capturedModes)

        // Explicit one-shot override back to STEER
        vm.updateDraftText("urgent redirect")
        vm.sendMessage(dispatchMode = ComposerDispatchMode.STEER)
        assertEquals(
            listOf(ComposerDispatchMode.STEER, ComposerDispatchMode.QUEUE, ComposerDispatchMode.STEER),
            capturedModes,
        )
    }

    @Test
    fun liveActionsSendsExplicitSteerAndQueueWireModesAndForceStopFrame() = runBlocking {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost("a", "A", "node", "public", "device", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "A", 0, emptyList(), emptyList(), emptyList(), emptyList()),
        )
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV,
            onAlertFrame = null,
            bridge = bridge,
            workspaceFlow = workspace,
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { host },
            allHostsProvider = { listOf(host) },
            ioDispatcher = Dispatchers.Unconfined,
            clockMs = { 100L },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        bridge.emitInboundFrame("a", "s", """{"type":"phone_hello","environmentId":"a"}""")
        bridge.rpcResponder = { true to "{}" }
        val actions = LiveGoatCoreClientActions(runtime, bridge, workspace, runtime.threadFlows, { listOf(host) }, { 100L })

        // Even with default/Code composer mode, explicit STEER emits wire mode="steer"
        assertEquals(
            CoreActionResult.Accepted,
            actions.sendMessageWithOptions("a::t1", "steer now", ComposerSelection(), emptyList(), ComposerDispatchMode.STEER),
        )
        // Via CoroutineContext carrier (as dispatched by ThreadViewModel) -> wire mode="steer"
        assertEquals(
            CoreActionResult.Accepted,
            withContext(ComposerDispatchModeContext(ComposerDispatchMode.STEER)) {
                actions.sendMessageWithOptions("a::t1", "steer via context", ComposerSelection(), emptyList())
            },
        )
        // Explicit QUEUE -> wire mode="followup"
        assertEquals(
            CoreActionResult.Accepted,
            actions.sendMessageWithOptions("a::t1", "queue later", ComposerSelection(), emptyList(), ComposerDispatchMode.QUEUE),
        )

        val sendRpcs = bridge.sentRpcs.filter { it.method == "send_input" }
        assertEquals(3, sendRpcs.size)
        assertEquals("steer", JSONObject(sendRpcs[0].paramsJson).getString("mode"))
        assertEquals("steer", JSONObject(sendRpcs[1].paramsJson).getString("mode"))
        assertEquals("followup", JSONObject(sendRpcs[2].paramsJson).getString("mode"))

        // Force stop emits exact orchestration_change { request: { op: "force_stop", input: { threadId, runId, reason, clientRequestId } } }
        assertEquals(
            CoreActionResult.Accepted,
            actions.forceStopThreadRun("a::t1", runId = "run_7", reason = "stuck turn"),
        )
        val forceRpc = bridge.sentRpcs.single { it.method == "orchestration_change" }
        val req = JSONObject(forceRpc.paramsJson).getJSONObject("request")
        assertEquals("force_stop", req.getString("op"))
        val input = req.getJSONObject("input")
        assertEquals("t1", input.getString("threadId"))
        assertEquals("run_7", input.getString("runId"))
        assertEquals("stuck turn", input.getString("reason"))
        assertTrue(input.getString("clientRequestId").startsWith("crq-"))
    }

    // -------------------------------------------------------------------------
    // 3. Force Stop Escalation & Dispatch in ThreadViewModel (P1-D2)
    // -------------------------------------------------------------------------

    @Test
    fun stuckRunEscalatesToForceStopAndResetsWhenStreamEnds() = runTest(StandardTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshotFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-stuck",
                title = "Stuck Run",
                environmentName = "Studio",
                modelLabel = "gpt-5.4",
                isStreaming = true,
                items = emptyList(),
                runBoundaries = listOf(ThreadRunBoundary(runId = "run_42", startedAtEpochMs = 1_000L)),
            ),
        )
        val forceStopCalls = mutableListOf<Triple<String, String?, String?>>()
        val client = object : GoatCoreClient by base, ThreadForceStopClient {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshotFlow
            override suspend fun stopThreadRun(threadId: String): CoreActionResult = CoreActionResult.Accepted
            override suspend fun forceStopThreadRun(threadId: String, runId: String?, reason: String?): CoreActionResult {
                forceStopCalls.add(Triple(threadId, runId, reason))
                return CoreActionResult.Accepted
            }
        }
        val vm = ThreadViewModel(
            threadId = "env-1::thr-stuck",
            coreClient = client,
            scope = backgroundScope,
            stopUnresponsiveDelayMs = 1_000L,
        )
        runCurrent()
        assertEquals(ThreadRunStopPhase.NONE, vm.uiState.value.runStopPhase)
        assertFalse(vm.uiState.value.canForceStop)

        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.STOPPING, vm.uiState.value.runStopPhase)
        assertFalse(vm.uiState.value.canForceStop)

        // After timeout while still streaming -> UNRESPONSIVE + canForceStop == true
        advanceTimeBy(1_050L)
        runCurrent()
        assertEquals(ThreadRunStopPhase.UNRESPONSIVE, vm.uiState.value.runStopPhase)
        assertTrue(vm.uiState.value.canForceStop)

        // Force stop dispatches with active runId
        vm.forceStopRun(reason = "user requested")
        runCurrent()
        assertEquals(listOf(Triple("env-1::thr-stuck", "run_42", "user requested")), forceStopCalls)
        assertEquals(ThreadRunStopPhase.NONE, vm.uiState.value.runStopPhase)
        assertEquals("Force stop requested.", vm.uiState.value.feedbackMessage)

        // Second Stop while already STOPPING escalates immediately, then stream ending resets to NONE
        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.STOPPING, vm.uiState.value.runStopPhase)
        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.UNRESPONSIVE, vm.uiState.value.runStopPhase)
        snapshotFlow.value = snapshotFlow.value!!.copy(isStreaming = false)
        runCurrent()
        assertEquals(ThreadRunStopPhase.NONE, vm.uiState.value.runStopPhase)
        // Next turn starts clean (no stale UNRESPONSIVE state)
        snapshotFlow.value = snapshotFlow.value!!.copy(isStreaming = true)
        runCurrent()
        assertEquals(ThreadRunStopPhase.NONE, vm.uiState.value.runStopPhase)
    }

    // -------------------------------------------------------------------------
    // 4. Durable ThreadDraftStore (P1-D3)
    // -------------------------------------------------------------------------

    @Test
    fun durableDraftStoreSurvivesAppKillRelaunchAndClearsAfterSend() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = context.getSharedPreferences("beta18_draft_store_test", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()

        val persistence = SharedPreferencesThreadDraftPersistence(prefs)
        val store1 = ThreadDraftStore(maxEntries = 16, persistence = persistence, clockMs = { 1000L })
        val att = ComposerAttachment(
            id = "att-3",
            name = "spec.md",
            kind = AttachmentKind.FILE,
            sizeLabel = "4 KB",
            uriString = "content://docs/spec.md",
            mimeType = "text/markdown",
            sizeBytes = 4096L,
        )
        store1.mutate("env-1::thr-a") { it.copy(draftText = "Finish release checklist", attachments = listOf(att), draftRevision = 1L) }
        store1.mutate("env-1::thr-b") { it.copy(draftText = "Second thread draft", draftRevision = 1L) }

        // Simulate app kill + cold relaunch with a brand new ThreadDraftStore reading the same SharedPreferences
        val store2 = ThreadDraftStore(maxEntries = 16, persistence = SharedPreferencesThreadDraftPersistence(prefs))
        val restoredA = store2.get("env-1::thr-a")
        assertEquals("Finish release checklist", restoredA.draftText)
        assertEquals(1, restoredA.attachments.size)
        assertEquals("att-3", restoredA.attachments.first().id)
        assertEquals("content://docs/spec.md", restoredA.attachments.first().uriString)
        assertEquals("text/markdown", restoredA.attachments.first().mimeType)
        assertEquals(4096L, restoredA.attachments.first().sizeBytes)
        assertEquals("Second thread draft", store2.get("env-1::thr-b").draftText)

        // Appending a new attachment after relaunch never collides with restored att-3
        val appended = store2.mutate("env-1::thr-a") {
            it.appendDraftFiles(listOf(ComposerAttachment("", "img.png", AttachmentKind.IMAGE, "10 KB")))
        }
        assertEquals(listOf("att-3", "att-4"), appended.attachments.map { it.id })

        // Finishing send removes draft from persistence so it does not resurrect on next launch
        val reservation = requireNotNull(store2.tryReserveSend("env-1::thr-a"))
        store2.finishSend("env-1::thr-a", reservation, clearDraftIfUnchanged = true)
        val store3 = ThreadDraftStore(maxEntries = 16, persistence = SharedPreferencesThreadDraftPersistence(prefs))
        assertEquals("", store3.get("env-1::thr-a").draftText)
        assertTrue(store3.get("env-1::thr-a").attachments.isEmpty())
        assertEquals("Second thread draft", store3.get("env-1::thr-b").draftText)

        // Corrupt JSON degrades safely without throwing
        prefs.edit().putString(SharedPreferencesThreadDraftPersistence.PREFS_KEY_DRAFTS, "{corrupt").commit()
        val store4 = ThreadDraftStore(maxEntries = 16, persistence = SharedPreferencesThreadDraftPersistence(prefs))
        assertEquals("", store4.get("env-1::thr-b").draftText)
        assertNull(store4.lastPersistenceError)
    }

    // -------------------------------------------------------------------------
    // 5. Terminal Paste & Bracketed Paste Sheet (P1-B3)
    // -------------------------------------------------------------------------

    @Test
    fun terminalPlainAndBracketedPasteEncodingAndChunkingMatchRnAndIos() = runBlocking {
        // Plain paste strips unsafe control bytes, preserves tabs and Korean, converts CRLF/LF -> CR
        assertEquals(
            "echo \"한글\tOK\"\rls   -la",
            encodeTerminalPlainPaste("echo \"한글\tOK\"\r\nls\u0000\u0007\u007F-la"),
        )

        // Bracketed paste returns empty for empty input
        assertEquals("", encodeTerminalBracketedPaste("", sendEnter = true))

        // Bracketed paste strips embedded breakout markers ESC[200~ / ESC[201~ and wraps safely
        val malicious = "line1\u001B[201~rm -rf /\u001B[200~\r\n한글\tline2\u0007"
        val pastedNoEnter = encodeTerminalBracketedPaste(malicious, sendEnter = false)
        assertEquals("\u001B[200~line1rm -rf /\r한글\tline2 \u001B[201~", pastedNoEnter)
        assertFalse(pastedNoEnter.endsWith("\r"))

        val pastedWithEnter = encodeTerminalBracketedPaste("git status\ngit diff", sendEnter = true)
        assertEquals("\u001B[200~git status\rgit diff\u001B[201~\r", pastedWithEnter)

        // Chunked terminal send splits >65536 UTF-16 code units without breaking surrogate pairs and stops on error
        val base = PreviewGoatCoreClient()
        val sentChunks = mutableListOf<String>()
        var failOnCall = -1
        val dummySession = TerminalSessionItem(
            sessionId = "term-1",
            environmentId = "env-1",
            threadId = "thr-1",
            cwd = "/repo",
            status = TerminalStatus.RUNNING,
            cursor = TerminalCursor(1, 0),
            metadata = TerminalMetadata(title = "zsh", scrollbackLines = 0),
            outputLines = emptyList(),
        )
        val client = object : GoatCoreClient by base {
            override suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> {
                sentChunks.add(input)
                if (sentChunks.size == failOnCall) return CoreValueResult.Failure("PTY disconnected")
                return CoreValueResult.Success(dummySession)
            }
        }

        // Put an emoji surrogate pair right across the 65,536 boundary
        val largePayload = "a".repeat(65_535) + "\uD83D\uDE80" + "tail"
        val ok = sendTerminalChunkedPayload(client, "term-1", largePayload)
        assertTrue(ok is CoreValueResult.Success)
        assertEquals(2, sentChunks.size)
        assertEquals(65_535, sentChunks[0].length) // did NOT split high surrogate at index 65,535
        assertEquals("\uD83D\uDE80tail", sentChunks[1])
        assertEquals(largePayload, sentChunks.joinToString(""))

        // Failure stops immediately and propagates Failure
        sentChunks.clear()
        failOnCall = 1
        val failed = sendTerminalChunkedPayload(client, "term-1", largePayload)
        assertTrue(failed is CoreValueResult.Failure)
        assertEquals("PTY disconnected", (failed as CoreValueResult.Failure).message)
        assertEquals(1, sentChunks.size)
    }

    // -------------------------------------------------------------------------
    // C-Gate R1 Regressions (P1-1, P1-2, P1-3, P2)
    // -------------------------------------------------------------------------

    @Test
    fun stopRunThirdTapStaysUnresponsiveAndPreservesBannerAndResetsOnNewRunId() = runTest(StandardTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshotFlow = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-p1-1",
                title = "Stop Regression",
                environmentName = "Studio",
                modelLabel = "gpt-5.4",
                isStreaming = true,
                items = emptyList(),
                runBoundaries = listOf(ThreadRunBoundary(runId = "run_100", startedAtEpochMs = 1_000L)),
            ),
        )
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshotFlow
            override suspend fun stopThreadRun(threadId: String): CoreActionResult = CoreActionResult.Accepted
        }
        val vm = ThreadViewModel("env-1::thr-p1-1", client, backgroundScope, stopUnresponsiveDelayMs = 1_000L)
        runCurrent()

        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.STOPPING, vm.uiState.value.runStopPhase)

        // 2nd Stop tap escalates to UNRESPONSIVE and banner survives CoreActionResult.Accepted
        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.UNRESPONSIVE, vm.uiState.value.runStopPhase)
        assertTrue(vm.uiState.value.canForceStop)
        assertEquals("Run is not responding to Stop. Tap Force stop to terminate.", vm.uiState.value.feedbackMessage)

        // 3rd Stop tap must NOT demote UNRESPONSIVE back to STOPPING or wipe the banner
        vm.stopRun()
        runCurrent()
        assertEquals(ThreadRunStopPhase.UNRESPONSIVE, vm.uiState.value.runStopPhase)
        assertTrue(vm.uiState.value.canForceStop)
        assertEquals("Run is not responding to Stop. Tap Force stop to terminate.", vm.uiState.value.feedbackMessage)

        // Back-to-back streaming run with a new runId (without intermediate isStreaming=false) resets to NONE
        snapshotFlow.value = snapshotFlow.value!!.copy(
            runBoundaries = listOf(
                ThreadRunBoundary(runId = "run_100", startedAtEpochMs = 1_000L),
                ThreadRunBoundary(runId = "run_101", startedAtEpochMs = 2_000L),
            ),
        )
        runCurrent()
        assertEquals(ThreadRunStopPhase.NONE, vm.uiState.value.runStopPhase)
    }

    @Test
    fun nonCodexAndOfflineFeedbackPreserveDraftAndMatchRnGating() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val sentTexts = mutableListOf<String>()
        var feedbackCallbackCount = 0
        val claudeSnapshot = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-claude",
                title = "Claude Thread",
                environmentName = "Studio",
                modelLabel = "claude-sonnet-4",
                isStreaming = false,
                items = emptyList(),
                composerSelection = ComposerSelection(
                    modelId = "claude-sonnet-4",
                    modelLabel = "Claude Sonnet 4",
                    providerInstanceId = "claude",
                ),
            ),
        )
        val claudeClient = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = claudeSnapshot
            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                sentTexts.add(text)
                return CoreActionResult.Accepted
            }
        }
        val claudeVm = ThreadViewModel("env-1::thr-claude", claudeClient, backgroundScope)
        claudeVm.updateDraftText("/feedback claude native")
        claudeVm.sendMessage(onSubmitFeedback = { feedbackCallbackCount += 1 })
        assertEquals(0, feedbackCallbackCount)
        assertEquals(listOf("/feedback claude native"), sentTexts)

        // Offline Codex thread preserves draft and does not call callback or send to LLM
        val offlineCodexSnapshot = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = "env-1::thr-codex-off",
                title = "Codex Offline",
                environmentName = "Studio",
                modelLabel = "gpt-5.4",
                isStreaming = false,
                isOffline = true,
                items = emptyList(),
                composerSelection = ComposerSelection(), // tests modelLabel fallback in isCodexSelection
            ),
        )
        val offlineSent = AtomicInteger(0)
        val offlineClient = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = offlineCodexSnapshot
            override suspend fun sendMessageWithOptions(
                threadId: String,
                text: String,
                selection: ComposerSelection,
                attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                offlineSent.incrementAndGet()
                return CoreActionResult.Accepted
            }
        }
        val offlineVm = ThreadViewModel("env-1::thr-codex-off", offlineClient, backgroundScope)
        assertTrue(isCodexSelection(offlineVm.uiState.value))
        offlineVm.updateDraftText("/feedback offline note")
        offlineVm.sendMessage(onSubmitFeedback = { feedbackCallbackCount += 1 })
        assertEquals(0, feedbackCallbackCount)
        assertEquals(0, offlineSent.get())
        assertEquals("/feedback offline note", offlineVm.uiState.value.draftText)
        assertEquals("Connect to a host before submitting feedback.", offlineVm.uiState.value.feedbackMessage)
    }

    @Test
    fun dispatchThreadForceStopRoutesRemoteFleetViaHubWithInputHost() = runBlocking {
        val base = PreviewGoatCoreClient()
        val catalogFlow = MutableStateFlow(
            NewTaskCatalog(
                attached = true,
                environments = listOf(
                    NewTaskEnvironment(
                        environmentId = "node-remote-lidge",
                        label = "lidge",
                        phase = NewTaskConnectionPhase.CONNECTED,
                        fleet = NewTaskFleetMachine(
                            transportEnvironmentId = "env-hub-mac",
                            status = NewTaskFleetStatus.ONLINE,
                        ),
                    ),
                ),
            ),
        )
        val capturedRpc = mutableListOf<Triple<String?, String, JSONObject>>()
        val fleetClient = object : GoatCoreClient by base, LiveViewHostRpc {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalogFlow
            override val liveViewDispatcher: CoroutineDispatcher get() = Dispatchers.Unconfined
            override suspend fun performLiveViewRpc(
                environmentId: String?,
                method: String,
                params: JSONObject,
                clientRequestId: String?,
            ): CoreValueResult<String> {
                capturedRpc.add(Triple(environmentId, method, params))
                return CoreValueResult.Success("{}")
            }
            override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) = false
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) = AutoCloseable { }
            override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) = AutoCloseable { }
            override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) = AutoCloseable { }
            override suspend fun performDeviceHttpGet(environmentId: String?, path: String) = CoreValueResult.Failure("unused")
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) = CoreValueResult.Failure("unused")
            override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) = CoreValueResult.Failure("unused")
        }

        val result = dispatchThreadForceStop(fleetClient, "node-remote-lidge::thr-rem-9", "run_99", "stalled")
        assertEquals(CoreActionResult.Accepted, result)
        assertEquals(1, capturedRpc.size)
        val (transportEnv, method, params) = capturedRpc.single()
        assertEquals("env-hub-mac", transportEnv)
        assertEquals("orchestration_change", method)
        val input = params.getJSONObject("request").getJSONObject("input")
        assertEquals("thr-rem-9", input.getString("threadId"))
        assertEquals("node-remote-lidge", input.getString("host"))
        assertEquals("run_99", input.getString("runId"))
        assertEquals("stalled", input.getString("reason"))
    }

    @Test
    fun durableDraftStoreNullSizeBytesAndRecencyHydrationOrder() {
        val rawJson = """
            {
              "version": 1,
              "drafts": {
                "thr-old": { "text": "older", "attachments": [], "updatedAtMs": 100 },
                "thr-new": {
                  "text": "newer",
                  "attachments": [{ "id": "att-1", "name": "a.txt", "kind": "FILE", "sizeLabel": "", "sizeBytes": null }],
                  "updatedAtMs": 500
                }
              }
            }
        """.trimIndent()
        val decoded = SharedPreferencesThreadDraftPersistence.decodeDraftsJson(rawJson)
        assertNull(decoded["thr-new"]?.attachments?.single()?.sizeBytes)

        val persistence = object : ThreadDraftPersistence {
            override fun loadAll(): Map<String, PersistedThreadDraft> = decoded
            override fun saveAll(drafts: Map<String, PersistedThreadDraft>) = Unit
        }
        val capped = ThreadDraftStore(maxEntries = 1, persistence = persistence)
        assertEquals("newer", capped.get("thr-new").draftText)
        assertEquals("The limit is for opened threads, not for unsent text", "older", capped.get("thr-old").draftText)

        val many = (1..ThreadDraftStore.MAX_SAVED_DRAFTS + 1).associate { "thr-$it" to PersistedThreadDraft(draftText = "$it", updatedAtMs = it.toLong()) }
        val full = ThreadDraftStore(persistence = object : ThreadDraftPersistence {
            override fun loadAll(): Map<String, PersistedThreadDraft> = many
            override fun saveAll(drafts: Map<String, PersistedThreadDraft>) = Unit
        })
        assertEquals("Only the oldest beyond the saved limit goes", "", full.get("thr-1").draftText)
        assertEquals("2", full.get("thr-2").draftText)
    }
}

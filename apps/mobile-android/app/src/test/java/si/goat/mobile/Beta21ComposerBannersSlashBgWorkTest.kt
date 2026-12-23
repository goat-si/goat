package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.coroutines.coroutineContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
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
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.*
import si.goat.mobile.features.threads.detail.*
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
 * Android Beta .21 lane B21-A5: composer banners, resume, follow-up choice, background work and tasks
 * (audit B22 P1-09..12, P1-58, P1-60, P1-61, P1-81, P2-14, P2-103).
 * The mounted tests drive the real [ThreadDetailScreen], so a control that is only built fails here.
 * instrumentedPackages gives this class its own Robolectric class loader (see Beta21ThreadDetailWiringTest).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta21composerbanners"])
class Beta21ComposerBannersSlashBgWorkTest {

    @Before
    fun setUp() {
        Dispatchers.resetMain()
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        ServerQueueAndHoldStore.clearAllForTests()
    }

    /** The app's startup work must end with its test. Left running, it fails the next runTest instead. */
    @After
    fun endAppWork() {
        val application = RuntimeEnvironment.getApplication() as GoatNativeApplication
        val scope = GoatNativeApplication::class.java.getDeclaredField("appScope").apply { isAccessible = true }.get(application) as CoroutineScope
        val work = requireNotNull(scope.coroutineContext[Job]).apply { cancel() }
        val deadline = System.nanoTime() + 5_000_000_000L
        while (!work.isCompleted && System.nanoTime() < deadline) shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(10))
        assertTrue("App work still runs", work.isCompleted)
    }

    private val env = "host-mac-lan"
    private val rawThread = "thread-m3b"
    private val threadKey get() = PreviewGoatCoreClient().threadKey(env, rawThread)

    // ---- P1-09: preview a draft attachment ----

    @Test
    fun p109_tappingADraftAttachmentPreviewsItAndRemoveStillWorks() {
        val drafts = ThreadDraftStore(persistence = null)
        drafts.put(
            threadKey,
            ThreadDraftEntry(
                attachments = listOf(
                    ComposerAttachment("a1", "notes.pdf", AttachmentKind.FILE, "12 KB", mimeType = "application/pdf"),
                    ComposerAttachment("a2", "shot.png", AttachmentKind.IMAGE, "80 KB", mimeType = "image/png"),
                ),
            ),
        )
        mountedThread(client = HostClient(idle()), drafts = drafts) {
            val dialogsBefore = shownDialogs()
            clickDescription("Preview notes.pdf")
            assertEquals(dialogsBefore + 1, shownDialogs())
            assertTrue(hasTextContaining("application/pdf"))
            clickDescription("Close preview")
            assertEquals(dialogsBefore, shownDialogs())
            assertEquals("Preview keeps the draft", 2, drafts.get(threadKey).attachments.size)
            clickDescription("Remove notes.pdf")
            assertEquals(listOf("shot.png"), drafts.get(threadKey).attachments.map { it.name })
            assertEquals("Remove does not open the preview", dialogsBefore, shownDialogs())
            clickDescription("Preview shot.png")
            assertEquals(dialogsBefore + 1, shownDialogs())
        }
    }

    // ---- P1-10: the model stopped answering ----

    @Test
    fun p110_anExhaustedProviderWaitOffersRetryAndChangeModel() {
        val client = HostClient(
            idle(),
            card = """"providerWait":{"state":"exhausted","runId":"run-1","since":"2026-12-22T09:00:00Z",
                "failure":{"class":"transport_error","message":"Socket closed","code":null,"retryable":true}}""",
        )
        mountedThread(client = client) {
            waitUntil { findByText("Lost the connection to the model") != null }
            assertTrue(hasTextContaining("Socket closed"))
            clickText("Retry")
            waitUntil { client.calls("retry_thread").isNotEmpty() }
            val params = client.calls("retry_thread").single()
            assertEquals(rawThread, params.getString("threadId"))
            assertEquals("run-1", params.getString("expectedRunId"))
            val dialogsBefore = shownDialogs()
            clickText("Change model")
            assertEquals("Change model opens the picker", dialogsBefore + 1, shownDialogs())
        }
    }

    // ---- P1-11: goal ----

    @Test
    fun p111_anActiveGoalCanBePausedAndCleared() {
        val client = HostClient(running(), card = """"activeRunId":"run-1","goal":{"objective":"Ship the beta","status":"active","checks":2}""")
        mountedThread(client = client) {
            waitUntil { findByText("Pursuing goal") != null }
            clickText("Pursuing goal")
            assertNotNull("The sheet shows all of the goal", findByText("Ship the beta"))
            assertNull(findByText("Resume"))
            clickText("Pause")
            waitUntil { client.calls("goal_control").size == 1 }
            waitUntil { findByText("Clear goal")?.config?.contains(SemanticsProperties.Disabled) == false }
            clickText("Clear goal")
            assertNotNull("Clear asks first", findByText("Clear this goal?"))
            assertEquals("Nothing is cleared yet", 1, client.calls("goal_control").size)
            clickLastText("Clear goal")
            waitUntil { client.calls("goal_control").size == 2 }
            assertEquals(listOf("pause", "clear"), client.calls("goal_control").map { it.getString("action") })
        }
    }

    @Test
    fun p111_aPausedGoalCanBeResumed() {
        val client = HostClient(idle(), card = """"goal":{"objective":"Ship the beta","status":"paused"}""")
        mountedThread(client = client) {
            waitUntil { findByText("Goal paused") != null }
            clickText("Goal paused")
            assertNull(findByText("Pause"))
            clickText("Resume")
            waitUntil { client.calls("goal_control").isNotEmpty() }
            assertEquals("resume", client.calls("goal_control").single().getString("action"))
        }
    }

    // ---- P1-12: Persistence mode ----

    @Test
    fun p112_aRunningPersistentThreadCanBePausedAndStopped() {
        val client = HostClient(running().persistent(), card = """"activeRunId":"run-1"""")
        mountedThread(client = client) {
            waitUntil { findByDescription("Pause Persistence mode") != null }
            assertTrue(hasTextContaining("Persistence mode · Running"))
            clickDescription("Pause Persistence mode")
            waitUntil { client.calls("persistence_control").isNotEmpty() }
            val params = client.calls("persistence_control").single()
            assertEquals("pause", params.getString("action"))
            assertEquals("run-1", params.getString("expectedRunId"))
            assertTrue("An accepted pause waits for the host to confirm", hasTextContaining("Pausing…"))
            clickDescription("Stop Persistence mode")
            waitUntil { client.stopped.isNotEmpty() }
            assertEquals(listOf(threadKey), client.stopped.toList())
        }
    }

    @Test
    fun p112_aPausedPersistentThreadResumesThePausedRun() {
        val client = HostClient(idle().persistent(), card = """"persistencePausedRunId":"run-7","latestRunOutcome":"interrupted"""")
        mountedThread(client = client) {
            waitUntil { findByDescription("Resume Persistence mode") != null }
            clickDescription("Resume Persistence mode")
            waitUntil { client.calls("persistence_control").isNotEmpty() }
            val params = client.calls("persistence_control").single()
            assertEquals("resume" to "run-7", params.getString("action") to params.getString("expectedRunId"))
        }
    }

    @Test
    fun p112_anOrdinaryThreadShowsNoBanner() = mountedThread(client = HostClient(idle(), card = """"latestRunOutcome":"completed"""")) {
        assertFalse(hasTextContaining("Persistence mode"))
        assertFalse(hasTextContaining("goal"))
        assertNull(findByText("Retry"))
        assertFalse(hasTextContaining("Running:"))
    }

    @Test
    fun p112_aBotChatOrAModelWithoutPersistenceShowsNoBanner() {
        val run = """"activeRunId":"run-1""""
        val unsupported = running().persistent().copy(availableModels = running().availableModels)
        for (client in listOf(HostClient(running().persistent(), run, botSession = true), HostClient(unsupported, run))) {
            mountedThread(client = client) {
                waitUntil { client.calls("read_page").isNotEmpty() }
                idle()
                assertFalse(hasTextContaining("Persistence mode"))
            }
        }
    }

    // ---- P1-58: resume without queued messages ----

    @Test
    fun p158_aStoppedRunResumesWithAnEmptyQueue() {
        val client = HostClient(idle(), card = """"latestRunOutcome":"stopped_by_person"""")
        mountedThread(client = client) {
            waitUntil { client.calls("read_page").isNotEmpty() }
            idle()
            clickDescription("Thread actions")
            clickText("Resume run")
            waitUntil { client.sent.isNotEmpty() }
            assertEquals("Continue where you left off.", client.sent.single().first)
            assertTrue("An empty queue has nothing to release", client.calls("resume_queue").isEmpty())
        }
    }

    @Test
    fun p158_aFinishedRunOffersNoResume() {
        val client = HostClient(idle(), card = """"latestRunOutcome":"completed"""")
        mountedThread(client = client) {
            waitUntil { client.calls("read_page").isNotEmpty() }
            idle()
            clickDescription("Thread actions")
            assertNull(findByText("Resume run"))
            assertNull(findByText("Resume queue"))
        }
    }

    // ---- P1-60: commands sent with the button ----

    @Test
    fun p160_theSendButtonRunsCommandsAndKeepsNavigation() {
        val opened = CopyOnWriteArrayList<String>()
        val client = HostClient(idle())
        mountedThread(draft = "/fork", client = client, onOpenThread = opened::add) {
            clickDescription("Send message")
            waitUntil { opened.isNotEmpty() }
            assertTrue("A command never reaches the agent", client.sent.isEmpty())
        }
        mountedThread(draft = "/status", client = client) {
            clickDescription("Send message")
            assertNotNull(findByText("Session status"))
        }
    }

    // ---- P1-61: choose the other follow-up by touch ----

    @Test
    fun p161_longPressOnSendOffersSteerAndQueueWhileARunIsActive() {
        val client = HostClient(running())
        mountedThread(draft = "Also check the docs", client = client) {
            longClickDescription("Send message")
            assertNotNull(findByText("Steer now"))
            clickText("Queue")
            waitUntil { client.sent.isNotEmpty() }
            assertEquals("Also check the docs" to ComposerDispatchMode.QUEUE, client.sent.single())
        }
    }

    @Test
    fun p161_anIdleThreadOffersNoFollowUpChoice() = mountedThread(draft = "Hello", client = HostClient(idle())) {
        val send = requireNotNull(findByDescription("Send message"))
        assertNull(send.config.getOrNull(SemanticsActions.OnLongClick))
    }

    @Test
    fun p161_aMenuLeftOpenByAnEndingRunDoesNotComeBack() {
        val client = HostClient(running())
        val (busy, done) = running() to idle()
        mountedThread(draft = "Also check the docs", client = client) {
            longClickDescription("Send message")
            assertNotNull(findByText("Steer now"))
            client.thread.value = done
            waitUntil { findByText("Steer now") == null }
            client.thread.value = busy
            waitUntil { findByDescription("Send message")?.config?.getOrNull(SemanticsActions.OnLongClick) != null }
            assertNull("Only a long press opens it", findByText("Steer now"))
        }
    }

    // ---- P1-81: background work ----

    @Test
    fun p181_anIdleParentShowsItsRunningChildAndCanOpenAndStopIt() {
        val client = HostClient(idle(), childRunning = true)
        val navigator = navigator(GoatRouteName.Thread)
        mountedThread(client = client, navigator = navigator) {
            waitUntil { findByDescription("Stop the agents") != null }
            clickText("Agents 1/1")
            clickText("Write the tests")
            assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(env, "thr-child"))), navigator.topRoute)
            clickDescription("Stop the agents")
            waitUntil { client.stopped.isNotEmpty() }
            assertEquals("Only the agent", listOf(client.threadKey(env, "thr-child")), client.stopped.toList())
            assertNotNull("Stop stays pending until the work is gone", findByText("Stopping…"))
        }
    }

    @Test
    fun p181_stopNeverReachesARunningThread() {
        val process = """"activeBackgroundProcesses":[{"processId":"p1","label":"npm run dev","mode":"monitor","startedAt":"2026-12-22T09:00:00Z"}]"""
        val goal = """"goal":{"status":"active","objective":"Card is loaded"}"""
        val reconnecting = HostClient(idle(), card = """"activeRunId":"run-1",$process,$goal""", childRunning = true)
        mountedThread(client = reconnecting) {
            waitUntil { hasTextContaining("Goal set") }
            clickDescription("Stop the agents")
            waitUntil { reconnecting.stopped.isNotEmpty() }
            assertEquals("The card names a run before the snapshot does", listOf(reconnecting.threadKey(env, "thr-child")), reconnecting.stopped.toList())
        }
        val client = HostClient(running(), card = "$process,$goal")
        val done = idle()
        mountedThread(client = client) {
            waitUntil { hasTextContaining("Pursuing goal") }
            assertNull("Stop here would end the turn", findByDescription("Stop the background work"))
            client.thread.value = done
            waitUntil { hasTextContaining("Running: npm run dev") }
            clickDescription("Stop the background work")
            waitUntil { client.stopped.isNotEmpty() }
            assertEquals(listOf(threadKey), client.stopped.toList())
        }
    }

    // ---- P2-14: tasks ----

    @Test
    fun p214_theTodoListShowsProgressAndExpands() {
        val client = HostClient(
            running().withTodo(),
            card = """"activeRunId":"run-1"""",
            turnItem = """{"turnItem":{"id":"todo-1","type":"todo_list","steps":[
                {"id":"s1","text":"Read the code","status":"completed"},
                {"id":"s2","text":"Write the banner","status":"running"},
                {"id":"s3","text":"Run the tests","status":"pending"}]}}""",
        )
        mountedThread(client = client) {
            waitUntil { findByText("1/3 tasks") != null }
            assertNotNull("The active step shows without expanding", findByText("Write the banner"))
            assertNull(findByText("Run the tests"))
            clickText("1/3 tasks")
            assertNotNull(findByText("Run the tests"))
            assertNotNull(findByText("Read the code"))
        }
    }

    // ---- P2-103: Force stop is only named where the host advertises it ----

    @Test
    fun p2103_forceStopIsNamedOnlyWhereTheHostAdvertisesIt() = runTest(UnconfinedTestDispatcher()) {
        for (advertised in listOf(false, true)) {
            val bridge = FakeNativeClientBridge()
            val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge = bridge, ioDispatcher = Dispatchers.Unconfined)
            val key = "env-hub::thr-stuck"
            client.runtime.threadFlows[key] = MutableStateFlow(running().copy(threadId = key))
            val capability = if (advertised) "threadForceStop" else "host_memory"
            client.runtime.frames.handleInboundFrame(
                "env-hub", "sock-1", """{"type":"phone_hello","hello":{"nodeId":"n1","capabilities":["$capability"]}}""",
            )
            val vm = ThreadViewModel(key, client, backgroundScope)
            runCurrent()
            vm.stopRun()
            vm.stopRun()
            runCurrent()
            val message = vm.uiState.value.feedbackMessage.orEmpty()
            assertTrue(message, message.startsWith("Run is not responding to Stop"))
            assertEquals(message, advertised, "Force stop" in message)
            assertTrue("The control itself stays available", vm.uiState.value.canForceStop)
        }
    }

    // ---- The live card and the rules behind the banners ----

    @Test
    fun liveCardFramesDriveTheStateAndConfirmAPause() = runTest(UnconfinedTestDispatcher()) {
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge = FakeNativeClientBridge(), ioDispatcher = Dispatchers.Unconfined)
        val frames = client.runtime.frames
        frames.hostFrameRouterOverride = { raw -> routed(JSONObject(raw).getString("type"), raw) }
        val operations = ThreadOperationsController(client, "env-hub::thr-1", GoatThreadRef("env-hub", "thr-1"), backgroundScope, {})
        backgroundScope.launch { operations.run() }
        fun frame(json: String) {
            frames.handleInboundFrame("env-hub", "sock-1", json)
            runCurrent()
        }

        frame("""{"type":"card_changed","subId":"s","card":{"id":"thr-other","parent":{"threadId":"thr-1"},"activeRunId":"run-x"}}""")
        assertNull("Another thread that names this one is not this thread", operations.card.value)
        frame("""{"type":"card_changed","subId":"s","card":{"id":"thr-1","machine":{"nodeId":"peer-b","name":"B"},"activeRunId":"run-b"}}""")
        assertNull("The same id on another machine is not this thread", operations.card.value)
        frame(
            """{"type":"cards_changed","subId":"s","cards":[{"id":"thr-other"},{"id":"thr-1","appliedSeq":7,"activeRunId":"run-1",
               "activeBackgroundProcesses":[{"processId":"p1","label":"npm run dev","mode":"monitor","startedAt":"2026-12-22T09:00:00Z"}],
               "providerWait":{"state":"silent","runId":"run-1","since":"2026-12-22T09:00:00Z"}}]}""",
        )
        assertEquals("run-1", operations.card.value?.activeRunId)
        assertEquals("silent", operations.card.value?.providerWait?.state)
        assertEquals(listOf("npm run dev"), operations.card.value?.processes?.map { it.label })

        // The host clears a wait at the same sequence.
        frame("""{"type":"card_changed","subId":"s","card":{"id":"thr-1","appliedSeq":7,"activeRunId":"run-1"}}""")
        assertNull(operations.card.value?.providerWait)

        frame("""{"type":"card_changed","subId":"s","card":{"id":"thr-1","appliedSeq":8,"fenced":{"at":"x"},"activeRunId":"run-1"}}""")
        assertNull("A fenced thread has no live run", operations.card.value?.activeRunId)
    }

    @Test
    fun aPauseEndsWhenTheCardConfirmsItOrSaysSoWhenItNeverDoes() = runTest {
        val feedback = mutableListOf<String>()
        val client = HostClient(running(), card = """"activeRunId":"run-1"""")
        val operations = ThreadOperationsController(client, threadKey, GoatThreadRef(env, rawThread), backgroundScope, feedback::add)
        operations.controlPersistence(PersistenceControlAction.PAUSE, "run-1")
        operations.controlPersistence(PersistenceControlAction.PAUSE, "run-1")
        runCurrent()
        assertEquals("A second tap sends nothing", 1, client.calls("persistence_control").size)
        assertEquals(ThreadPersistenceStatus.PAUSING, operations.pending.value.persistence)
        advanceTimeBy(15_001L)
        runCurrent()
        assertNull(operations.pending.value.persistence)
        assertEquals(listOf("No confirmation yet. Check the thread before retrying."), feedback)
    }

    @Test
    fun aSecondCommandWaitsForTheFirstCallToReturn() = runTest {
        val client = HostClient(running()).apply { gate = CompletableDeferred() }
        val operations = ThreadOperationsController(client, threadKey, GoatThreadRef(env, rawThread), backgroundScope, {})
        operations.controlPersistence(PersistenceControlAction.PAUSE, "run-1")
        advanceTimeBy(15_001L)
        runCurrent()
        operations.controlPersistence(PersistenceControlAction.PAUSE, "run-1")
        assertNull("Nothing was sent, so nothing is pending", operations.pending.value.persistence)
        client.gate?.complete(Unit)
        runCurrent()
        operations.controlPersistence(PersistenceControlAction.PAUSE, "run-1")
        runCurrent()
        assertEquals(2, client.calls("persistence_control").size)
    }

    @Test
    fun aButtonStaysDisabledUntilItsCallReturns() {
        val client = HostClient(running().persistent(), card = """"activeRunId":"run-1"""")
        mountedThread(client = client) {
            fun disabled() = findByDescription("Pause Persistence mode")?.config?.contains(SemanticsProperties.Disabled)
            waitUntil { disabled() == false }
            client.gate = CompletableDeferred()
            clickDescription("Pause Persistence mode")
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(16))
            waitUntil { hasTextContaining("Persistence mode · Running") }
            assertEquals("A tap would be dropped", true, disabled())
            client.gate?.complete(Unit)
            waitUntil { disabled() == false }
        }
    }

    @Test
    fun aStoredCardNeverReplacesANewerFrame() = runTest(UnconfinedTestDispatcher()) {
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge = FakeNativeClientBridge(), ioDispatcher = Dispatchers.Unconfined)
        fun card(seq: Int, wait: Boolean) = """{"id":"thr-1","appliedSeq":$seq""" +
            (if (wait) ""","providerWait":{"state":"silent","runId":"run-1","since":"2026-12-22T09:00:00Z"}""" else "") + "}"
        var stored = card(7, wait = true)
        var whileReading: () -> Unit = {}
        val operations = ThreadOperationsController(
            client, "env-hub::thr-1", GoatThreadRef("env-hub", "thr-1"), backgroundScope, {},
            readStoredCard = { JSONObject(stored).also { whileReading() } },
        )
        fun frame(card: String) = operations.acceptFrame(client.runtime, routed("card_changed", """{"type":"card_changed","card":$card}"""))
        assertTrue(operations.loadLocalCard())
        assertNotNull("The store fills the card when the screen opens", operations.card.value?.providerWait)
        whileReading = { frame(card(7, wait = false)) }
        operations.loadLocalCard()
        assertNull("A wait cleared during the read stays cleared", operations.card.value?.providerWait)
        whileReading = {}
        frame(card(9, wait = false))
        stored = card(8, wait = true)
        operations.loadLocalCard()
        assertNull("An older sequence is ignored", operations.card.value?.providerWait)
    }

    @Test
    fun aRefusedStopNamesTheThreadAndCanBeRetried() = runTest {
        val feedback = mutableListOf<String>()
        val client = HostClient(idle(), childRunning = true).apply { refuseStopOf = childKey }
        val operations = ThreadOperationsController(client, threadKey, GoatThreadRef(env, rawThread), backgroundScope, feedback::add)
        operations.stopBackgroundWork(listOf(ThreadBackgroundTask(client.childKey, "Write the tests", true, client.childKey)))
        runCurrent()
        assertEquals("The other targets are still stopped", listOf(threadKey, client.childKey), client.stopped.toList())
        assertEquals(listOf("Could not stop Write the tests (Busy)"), feedback)
        assertTrue(operations.pending.value.stoppingTaskIds.isEmpty())
    }

    @Test
    fun theLogRebuildsTheCardAfterItsLastCheckpoint() {
        val card = ThreadOperationalCard.parsePage(
            """{"page":{"lines":[
               {"seq":5,"type":"run.finished","runId":"run-2","outcome":"interrupted","stoppedBy":"persistence_pause"},
               {"seq":4,"type":"goal.updated","goal":null},
               {"seq":3,"type":"run.started","runId":"run-2"},
               {"seq":2,"type":"checkpoint","card":{"id":"t","latestRunOutcome":"completed","goal":{"objective":"Old","status":"active"}}},
               {"seq":1,"type":"run.finished","runId":"run-0","outcome":"failed"}]}}""",
        )
        assertEquals(ThreadOperationalCard(latestRunOutcome = "interrupted", persistencePausedRunId = "run-2"), card)
        assertNull(ThreadOperationalCard.parsePage("""{"lines":[]}"""))
    }

    @Test
    fun resumePicksWhatTheHostCanContinue() {
        fun target(card: ThreadOperationalCard?, queued: Boolean = false, streaming: Boolean = false, operate: Boolean = true) =
            resolveThreadResumeTarget(card, queued, streaming, operate)
        val stopped = ThreadOperationalCard(latestRunOutcome = "stopped_by_person")
        assertEquals(ThreadResumeTarget.QUEUE, target(stopped, queued = true))
        assertEquals(ThreadResumeTarget.INTERRUPTED_RUN, target(stopped))
        assertEquals(ThreadResumeTarget.PAUSED_RUN, target(stopped.copy(persistencePausedRunId = "run-1")))
        assertNull(target(stopped, streaming = true))
        assertNull(target(stopped, operate = false))
        assertNull("An open question comes first", target(stopped.copy(needsYou = true)))
        assertNull(target(stopped.copy(activeRunId = "run-2")))
        assertNull("A failed run has its own Retry", target(ThreadOperationalCard(latestRunOutcome = "failed")))
        assertNull(target(null))
    }

    @Test
    fun aSilenceNoticeHidesOnceTheThreadMovesAgain() {
        val silent = ThreadProviderWait("silent", "run-1", sinceMs = 10_000L)
        fun notice(running: Boolean = false, last: Long? = null) = ThreadOperationalCopy.providerWait(silent, running, last, ko = false) { "09:00" }
        assertEquals(ThreadProviderWaitNotice("No response from the model", "Nothing since 09:00. Stop ends the turn.", false), notice())
        assertNotNull("The event that began the silence is not new activity", notice(last = 14_000L))
        assertNull(notice(last = 15_001L))
        assertNull(notice(running = true))
        val retrying = ThreadProviderWait("retrying", "run-1", 0L, "usage_limit", "Slow down", attempt = 2, maxAttempts = 5, nextRetryAtMs = 1L)
        assertEquals(
            ThreadProviderWaitNotice("The provider is rate limiting", "Attempt 2 of 5 · next try at 09:00 · Slow down", false),
            ThreadOperationalCopy.providerWait(retrying, false, null, ko = false) { "09:00" },
        )
    }

    @Test
    fun aTaskListHidesWhenItIsDoneOrReplacedByALaterRun() {
        val runs = listOf(ThreadRunBoundary("run-1", 1L, 2L), ThreadRunBoundary("run-2", 3L))
        fun list(runId: String, vararg done: ThreadTaskStatus) =
            ThreadTaskList("todo", runId, done.mapIndexed { i, status -> ThreadTaskStep("s$i", "Step $i", status) })
        val open = arrayOf(ThreadTaskStatus.COMPLETED, ThreadTaskStatus.PENDING)
        assertEquals("Step 1", presentThreadTasks(list("run-2", *open), true, runs, false)?.currentStep)
        assertNotNull("An unfinished list stays after its run ends", presentThreadTasks(list("run-2", *open), false, runs, false))
        assertNull(presentThreadTasks(list("run-1", *open), true, runs, keepAcrossRuns = false))
        assertNotNull("Claude keeps its list", presentThreadTasks(list("run-1", *open), true, runs, keepAcrossRuns = true))
        assertNotNull(presentThreadTasks(list("run-2", ThreadTaskStatus.COMPLETED), true, runs, false))
        assertNull(presentThreadTasks(list("run-2", ThreadTaskStatus.COMPLETED), false, runs, false))
    }

    // ---- Harness ----

    private fun routed(type: String, raw: String) = RustNormalizedHostFrame(
        kindName = type, domainName = "CARDS", wireType = type, subId = "s", reqId = null, machineNodeId = null, machineName = null,
        threadId = null, itemId = null, botId = null, boardId = null, terminalId = null, cwd = null, sequence = null, epoch = null,
        ok = null, count = null, errorCode = null, errorMessage = null, hasReplayGap = false, requiresResync = false, rawJson = raw,
    )

    private fun idle() = ThreadDetailSnapshot(
        threadId = threadKey, title = "Beta banners", environmentName = "Mac Studio", modelLabel = "Claude Sonnet 4",
        isStreaming = false,
        items = listOf(ThreadFeedItem("m1", ThreadMessageKind.USER, "You", "Go", "1m", runId = "run-1", createdAtEpochMs = 1_000L)),
        composerSelection = ComposerSelection("claude-sonnet-4", "Claude Sonnet 4", "High", "Code"),
        availableModels = requireNotNull(PreviewGoatCoreClient().observeThread(threadKey).value).availableModels,
        runBoundaries = listOf(ThreadRunBoundary("run-1", 1_000L, 2_000L)),
    )

    private fun running() = idle().copy(isStreaming = true, runBoundaries = listOf(ThreadRunBoundary("run-1", 1_000L)))

    private fun ThreadDetailSnapshot.persistent() = copy(
        composerSelection = composerSelection.copy(optionSelections = mapOf("persistenceMode" to ComposerOptionValue.Flag(true))),
        availableModels = availableModels.map { it.copy(modes = it.modes + "Persistent") },
    )

    private fun ThreadDetailSnapshot.withTodo() = copy(
        items = listOf(
            ThreadFeedItem(
                id = "todo-1", kind = ThreadMessageKind.TOOL, authorLabel = "todo_list", body = "", timestampLabel = "now",
                runId = "run-1", createdAtEpochMs = 1_500L,
                toolCall = ToolCallPayload("todo_list", "", "Updated plan", "", ToolCallStatus.SUCCEEDED, "", itemType = "todo_list"),
            ),
        ) + items,
    )

    /** A connected host: [card] holds the extra ThreadCard fields its log checkpoint carries. */
    private inner class HostClient(
        snapshot: ThreadDetailSnapshot,
        private val card: String = "",
        private val turnItem: String? = null,
        childRunning: Boolean = false,
        botSession: Boolean = false,
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base, ThreadsListClient by base, LiveViewHostRpc {
        val rpcs = CopyOnWriteArrayList<Pair<String, JSONObject>>()
        val stopped = CopyOnWriteArrayList<String>()
        val sent = CopyOnWriteArrayList<Pair<String, ComposerDispatchMode?>>()
        val childKey = HostScopedThreadId.format(env, "thr-child")
        var refuseStopOf: String? = null
        var gate: CompletableDeferred<Unit>? = null
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(snapshot)

        fun calls(method: String): List<JSONObject> = rpcs.filter { it.first == method }.map { it.second }

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread

        override val workspace: StateFlow<WorkspaceSnapshot> = base.workspace.value.let { current ->
            val threads = current.threads.map { it.copy(botId = null) }
            val child = threads.first().copy(id = childKey, title = "Write the tests", environmentId = env, isRunning = true)
            MutableStateFlow(current.copy(threads = if (childRunning) threads + child else threads))
        }
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(
            if (childRunning) {
                mapOf(childKey to ThreadListItemMetadata(threadId = childKey, environmentId = env, directParentThreadId = rawThread, hasActiveRun = true))
            } else if (botSession) {
                mapOf(threadKey to ThreadListItemMetadata(threadId = threadKey, environmentId = env, isBotSession = true))
            } else {
                emptyMap()
            },
        )

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            rpcs += method to params
            gate?.await()
            return when (method) {
                "read_page" -> CoreValueResult.Success(
                    """{"hasMore":false,"lines":[{"seq":9,"type":"checkpoint","at":"2026-12-22T09:00:00Z",
                       "card":{"id":"$rawThread"${if (card.isEmpty()) "" else ",$card"}},"fold":{}}]}""",
                )
                "get_turn_item" -> turnItem?.let { CoreValueResult.Success(it) } ?: CoreValueResult.Failure("No item")
                else -> CoreValueResult.Success("{}")
            }
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun stopThreadRun(threadId: String): CoreActionResult {
            stopped += threadId
            return if (threadId == refuseStopOf) CoreActionResult.Rejected("Busy") else CoreActionResult.Accepted
        }

        override suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> =
            CoreActionResult.Accepted to "thr-fork"

        override suspend fun sendMessageWithOptions(
            threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
        ): CoreActionResult {
            sent += text to coroutineContext[ComposerDispatchModeContext]?.dispatchMode
            return CoreActionResult.Accepted
        }
    }

    private fun navigator(vararg names: GoatRouteName) = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply { names.forEach { register(it) {} } },
    )

    private fun mountedThread(
        client: GoatCoreClient,
        draft: String = "",
        drafts: ThreadDraftStore = ThreadDraftStore(persistence = null),
        navigator: GoatNavigator = navigator(),
        onOpenThread: ((String) -> Unit)? = null,
        verify: Harness.() -> Unit,
    ) {
        if (draft.isNotEmpty()) drafts.put(threadKey, ThreadDraftEntry(draftText = draft))
        mounted({
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadDetailScreen(
                    threadId = rawThread,
                    coreClient = client,
                    onNavigateBack = null,
                    draftStore = drafts,
                    onOpenThread = onOpenThread,
                    threadRef = GoatThreadRef(env, rawThread),
                )
            }
        }, verify)
    }

    private fun mounted(content: @Composable () -> Unit, verify: Harness.() -> Unit) {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        var root: RootForTest? = null
        try {
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme { content() }
            }
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
            Harness(requireNotNull(root)).apply { idle() }.verify()
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private class Harness(private val root: RootForTest) {
        fun idle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
            roots().forEach { it.measureAndLayoutForTest() }
        }

        fun shownDialogs(): Int = ShadowDialog.getShownDialogs().count { it.isShowing }

        fun waitUntil(condition: () -> Boolean) {
            val deadline = System.nanoTime() + 5_000_000_000L
            while (!condition()) {
                check(System.nanoTime() < deadline) { "Condition not met in 5 s" }
                Thread.sleep(10) // discipline-allow: test-fixed-sleep bounded poll that lets the IO copy finish
                idle()
            }
        }

        private fun roots(view: View?, out: MutableList<RootForTest>) {
            if (view is RootForTest) out += view
            if (view is ViewGroup) for (i in 0 until view.childCount) roots(view.getChildAt(i), out)
        }

        private fun roots(): List<RootForTest> {
            val all = mutableListOf(root)
            ShadowDialog.getShownDialogs().filter { it.isShowing }.forEach { roots(it.window?.decorView, all) }
            popupRoots().forEach { roots(it, all) }
            return all.distinct()
        }

        private fun nodes(): List<SemanticsNode> {
            fun walk(n: SemanticsNode): List<SemanticsNode> = listOf(n) + n.children.flatMap(::walk)
            return roots().flatMap { walk(it.semanticsOwner.rootSemanticsNode) }
        }

        private fun popupRoots(): List<View> =
            org.robolectric.util.ReflectionHelpers.callStaticMethod<Any>(
                Class.forName("android.view.WindowManagerGlobal"), "getInstance",
            ).let { global -> org.robolectric.util.ReflectionHelpers.getField<List<View>>(global, "mViews") }.toList()

        fun findByText(text: String): SemanticsNode? = nodes().firstOrNull { n ->
            n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text }
        }

        fun findByDescription(text: String): SemanticsNode? =
            nodes().firstOrNull { text in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

        fun clickText(text: String) = click(requireNotNull(findByText(text)) { "No text '$text'" })
        fun clickLastText(text: String) = click(nodes().last { n -> n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == text } })
        fun clickDescription(text: String) = click(requireNotNull(findByDescription(text)) { "No description '$text'" })

        private fun click(node: SemanticsNode) {
            var cur: SemanticsNode? = node
            while (cur != null && cur.config.getOrNull(SemanticsActions.OnClick) == null) cur = cur.parent
            requireNotNull(cur) { "Nothing clickable" }.config[SemanticsActions.OnClick].action?.invoke()
            idle()
        }

        fun longClickDescription(text: String) {
            var cur: SemanticsNode? = requireNotNull(findByDescription(text)) { "No description '$text'" }
            while (cur != null && cur.config.getOrNull(SemanticsActions.OnLongClick) == null) cur = cur.parent
            requireNotNull(cur) { "'$text' has no long press" }.config[SemanticsActions.OnLongClick].action?.invoke()
            idle()
        }

        fun hasTextContaining(part: String): Boolean =
            nodes().any { n -> n.config.getOrNull(SemanticsProperties.Text).orEmpty().any { part in it.text } }
    }
}

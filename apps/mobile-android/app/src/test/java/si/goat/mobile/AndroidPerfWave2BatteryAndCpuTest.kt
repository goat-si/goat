package si.goat.mobile

import android.app.Application
import android.app.NotificationManager
import android.app.job.JobScheduler
import android.content.Context
import android.content.Intent
import android.os.Looper
import android.os.PowerManager
import androidx.activity.ComponentActivity
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatAndroidLifecycleDriver
import si.goat.mobile.app.GoatBackgroundSyncScheduler
import si.goat.mobile.app.GoatBackgroundSyncWorker
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.rpc.FeedRowFacts
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.rpc.ToolOutputLink
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.bots.face.BotFaceArbiter
import si.goat.mobile.features.bots.face.BotFaceFrame
import si.goat.mobile.features.bots.face.BotFaceMotion
import si.goat.mobile.features.bots.face.BotFacePlace
import si.goat.mobile.features.bots.face.BotFaceState
import si.goat.mobile.features.bots.face.BotFaceWish
import si.goat.mobile.features.bots.face.FakeBotFaceEngines
import si.goat.mobile.features.bots.face.faceFrame
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.DeferredFoldStatusStore
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedRunFold
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailState
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailStore
import si.goat.mobile.features.threads.detail.onThreadFeedListComposeForTests
import si.goat.mobile.features.usage.widget.AgentActivityLiveUpdateNotifier
import si.goat.mobile.features.usage.widget.AgentActivityWidgetStore
import si.goat.mobile.features.usage.widget.buildAgentActivitySnapshot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicInteger

@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidPerfWave2BatteryAndCpuTest {

    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        resetStores()
    }

    @After
    fun tearDown() {
        resetStores()
    }

    private fun resetStores() {
        GoatBackgroundSyncScheduler.powerSaveModeOverrideForTests = null
        GoatBackgroundSyncScheduler.cancelPeriodicSync(context)
        TurnItemRichMetadataStore.clearForTests()
        TurnItemLazyDetailStore.clearForTests()
        DeferredFoldStatusStore.clearForTests()
        FeedRowFactsStore.clearForTests()
        onThreadFeedListComposeForTests = null
    }

    // =========================================================================
    // Lane G: Background Wake Guard & Power-Save Parity
    // =========================================================================

    private data class ConnectorFixture(
        val bridge: FakeNativeClientBridge,
        val workspace: MutableStateFlow<WorkspaceSnapshot>,
        val pairing: LiveGoatCoreClientPairing,
        val connector: LiveGoatCoreClientHostConnector,
    )

    private fun createConnectorFixture(
        hostCount: Int,
        isVisible: () -> Boolean,
        isPowerSaveMode: () -> Boolean,
        lifecycleDriver: GoatAndroidLifecycleDriver? = null,
    ): ConnectorFixture {
        val bridge = FakeNativeClientBridge()
        val workspace = MutableStateFlow(
            WorkspaceSnapshot(
                CoreConnectionState.Disconnected, null, "G", 0,
                emptyList(), emptyList(), emptyList(), emptyList(),
            ),
        )
        val secretMap = ConcurrentHashMap<String, String>()
        val secretStore = object : SecureSecretStore {
            override fun getString(key: String): String? = secretMap[key]
            override fun putString(key: String, value: String): Boolean { secretMap[key] = value; return true }
            override fun remove(key: String): Boolean = secretMap.remove(key) != null
            override fun contains(key: String): Boolean = secretMap.containsKey(key)
        }
        lateinit var pairing: LiveGoatCoreClientPairing
        val runtime = LiveGoatCoreClientRuntime(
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
            clockMs = { 500_000L },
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
            clockMs = { 500_000L },
        )
        repeat(hostCount) { idx ->
            val envId = "env-${idx + 1}"
            pairing.upsertCloudAdmittedHost(
                environmentId = envId,
                nodeId = "node-$envId",
                label = "Mac ${idx + 1}",
                remoteNoisePubB64 = "pk-$envId",
                deviceId = "dev-$envId",
                relays = listOf("https://relay.goat.si"),
                direct = emptyList(),
            )
        }
        pairing.saveActiveHostId("env-1")

        val noOpPush = object : LivePushGateway {
            override suspend fun register(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, platform: String, pushToken: String, environment: String, entitlement: String) = true
            override suspend fun unregister(noiseKeyB64: String, baseUrl: String, accountId: String, deviceId: String, entitlement: String) = true
        }
        val connector = LiveGoatCoreClientHostConnector(
            bridge = bridge,
            runtime = runtime,
            workspaceFlow = workspace,
            pairingControllerProvider = { pairing },
            pushController = LiveFcmPushController(
                gateway = noOpPush,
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
            isVisible = isVisible,
            clockMs = { 500_000L },
            isPowerSaveMode = isPowerSaveMode,
            lifecycleDriverOverride = { lifecycleDriver },
        )
        bridge.subscribeWake { _, _ -> runtime.scheduleDrain() }
        return ConnectorFixture(bridge, workspace, pairing, connector)
    }

    @Test
    fun backgroundWakeGuardDefersStartupDialingUntilLifecycleForegroundResume() {
        val owner = TestLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(executor = Executor { it.run() })
        driver.attach(context, owner)
        // Even if client visibility defaults to true, ProcessAppState.BACKGROUND blocks startup dialing.
        val fixture = createConnectorFixture(
            hostCount = 2,
            isVisible = { true },
            isPowerSaveMode = { false },
            lifecycleDriver = driver,
        )

        // Background wake (e.g. 15-min JobService cold wake): loads persisted host list without dialing.
        assertTrue(fixture.connector.readAndDialSavedHosts())
        assertEquals(2, fixture.workspace.value.hosts.size)
        assertTrue("Background wake must open 0 sockets", fixture.bridge.openedManagedSockets.isEmpty())

        // Foreground arrival automatically triggers deferred startup dial via GoatLifecycleParticipant.
        owner.handle(Lifecycle.Event.ON_START)
        assertEquals(
            "Foreground transition must dial saved hosts via deferred participant",
            listOf("env-1", "env-2"),
            fixture.bridge.openedManagedSockets.map { it.first },
        )
        driver.detach()
    }

    @Test
    fun refreshWorkspaceDoesNotRedialUserDisconnectedHost() = runTest {
        val fixture = createConnectorFixture(hostCount = 2, isVisible = { true }, isPowerSaveMode = { false })
        assertTrue(fixture.connector.readAndDialSavedHosts())
        assertEquals(listOf("env-1", "env-2"), fixture.bridge.openedManagedSockets.map { it.first })

        // User explicitly disconnects env-1, then pulls to refresh -> env-1 must NOT be redialled.
        assertEquals(CoreActionResult.Accepted, fixture.connector.disconnectHost("env-1"))
        val countBeforeRefresh = fixture.bridge.openedManagedSockets.size
        fixture.connector.refreshWorkspace()
        assertEquals(
            "Pull to refresh must not reconnect a user-disconnected host",
            countBeforeRefresh,
            fixture.bridge.openedManagedSockets.size,
        )
    }

    @Test
    fun foregroundPowerSaveModeDialsOnlyPrimaryHostAndNeverFallsBackToPeerWhenPrimaryPending() = runTest {
        val fixture = createConnectorFixture(hostCount = 2, isVisible = { true }, isPowerSaveMode = { true })

        assertTrue(fixture.connector.readAndDialSavedHosts())
        assertEquals(
            "Power Saver startup dialing must open only the primary active host",
            listOf("env-1"),
            fixture.bridge.openedManagedSockets.map { it.first },
        )

        // Even if primary was already pending before startup dial ran, Power Saver must NOT fall back to env-2.
        val fixture2 = createConnectorFixture(hostCount = 2, isVisible = { true }, isPowerSaveMode = { true })
        assertEquals(CoreActionResult.Accepted, fixture2.connector.reconnectHostById("env-1"))
        assertEquals(listOf("env-1"), fixture2.bridge.openedManagedSockets.map { it.first })
        assertTrue(fixture2.connector.readAndDialSavedHosts())
        assertEquals(
            "Power Saver must not fall back to dialing peer env-2 when primary env-1 is already pending",
            listOf("env-1"),
            fixture2.bridge.openedManagedSockets.map { it.first },
        )

        // Explicit user reconnect still works even under Power Saver.
        assertEquals(CoreActionResult.Accepted, fixture.connector.reconnectHostById("env-2"))
        assertTrue(fixture.bridge.openedManagedSockets.any { it.first == "env-2" })
    }

    @Test
    fun backgroundSyncSchedulerAndLifecycleDriverRespectPowerSaveModeTransitions() {
        var simulatedPowerSave = false
        val observedPowerStates = mutableListOf<Boolean>()
        val owner = TestLifecycleOwner()
        val driver = GoatAndroidLifecycleDriver(
            executor = Executor { it.run() },
            powerSaveModeProvider = { simulatedPowerSave },
            onPowerSaveModeChanged = { observedPowerStates += it },
        )

        driver.attach(context, owner)
        assertFalse(driver.isPowerSaveMode)
        val scheduler = context.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler
        assertEquals(
            GoatBackgroundSyncScheduler.DEFAULT_PERIODIC_INTERVAL_MS,
            scheduler.getPendingJob(GoatBackgroundSyncScheduler.JOB_ID_PERIODIC_SYNC)!!.intervalMillis,
        )

        // Power Saver turns ON -> broadcast updates driver state and reschedules sync from 15m to 30m.
        simulatedPowerSave = true
        GoatBackgroundSyncScheduler.powerSaveModeOverrideForTests = { true }
        driver.handlePowerSaveModeBroadcast(context)
        assertTrue(driver.isPowerSaveMode)
        assertEquals(listOf(true), observedPowerStates)
        assertEquals(
            GoatBackgroundSyncScheduler.POWER_SAVE_PERIODIC_INTERVAL_MS,
            scheduler.getPendingJob(GoatBackgroundSyncScheduler.JOB_ID_PERIODIC_SYNC)!!.intervalMillis,
        )

        // Power Saver turns OFF -> reschedules back to 15m.
        simulatedPowerSave = false
        GoatBackgroundSyncScheduler.powerSaveModeOverrideForTests = { false }
        driver.handlePowerSaveModeBroadcast(context)
        assertFalse(driver.isPowerSaveMode)
        assertEquals(listOf(true, false), observedPowerStates)
        assertEquals(
            GoatBackgroundSyncScheduler.DEFAULT_PERIODIC_INTERVAL_MS,
            scheduler.getPendingJob(GoatBackgroundSyncScheduler.JOB_ID_PERIODIC_SYNC)!!.intervalMillis,
        )

        driver.detach()
    }

    @Test
    fun backgroundSyncWorkerCancelsStaleNotificationEvenInPowerSaveMode() {
        GoatBackgroundSyncScheduler.powerSaveModeOverrideForTests = { true }
        val nowMs = 1_800_000_000_000L
        val emptyWorkspace = WorkspaceSnapshot(
            CoreConnectionState.Disconnected, null, "G", 0,
            emptyList(), emptyList(), emptyList(), emptyList(),
        )
        val snapshot = buildAgentActivitySnapshot(emptyWorkspace, nowEpochMs = nowMs)
        AgentActivityWidgetStore.saveSnapshot(context, snapshot)
        val notifManager = context.getSystemService(NotificationManager::class.java)!!
        val staleNotif = AgentActivityLiveUpdateNotifier.buildNotification(context, snapshot, nowMs)
        notifManager.notify(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID, staleNotif)
        assertNotNull(shadowOf(notifManager).getNotification(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID))

        val staleNowMs = nowMs + 4L * 60L * 60L * 1_000L
        GoatBackgroundSyncWorker.runDefaultBackgroundSync(context, nowEpochMs = staleNowMs)
        assertNull(shadowOf(notifManager).getNotification(AgentActivityLiveUpdateNotifier.NOTIFICATION_ID))
    }

    // =========================================================================
    // Lane I: Bot Face 60s Idle Rest (iOS #7744 Parity)
    // =========================================================================

    private class BotClockHarness {
        val engines = FakeBotFaceEngines()
        val arbiter = BotFaceArbiter()
        var nanos = 0L
        val screen = BroadcastFrameClock()
        var clock: Job? = null

        fun motion(seed: String = "bot") = BotFaceMotion("goat", seed, arbiter, engines::open, engines::rule) { nanos }

        fun wish(state: BotFaceState = BotFaceState.IDLE, canMove: Boolean = true) =
            BotFaceWish(state, 96f, BotFacePlace.HERO, sinceMs = null, canMove = canMove)

        fun TestScope.start(motion: BotFaceMotion) {
            clock = backgroundScope.launch(screen) { motion.run() }
            runCurrent()
        }

        fun TestScope.tick(periodNanos: Long): Boolean {
            nanos += periodNanos
            val target = nanos / 1_000_000
            if (target > currentTime) advanceTimeBy(target - currentTime)
            runCurrent()
            val asked = screen.hasAwaiters
            screen.sendFrame(nanos)
            runCurrent()
            return asked
        }
    }

    @Test
    fun idleBotFaceEntersIndefiniteRestAfterSixtySecondsAndRequestsZeroFrames() = runTest {
        val h = BotClockHarness()
        val motion = h.motion()
        motion.restFrameProvider = { _, _ -> faceFrame() }
        motion.update(h.wish(BotFaceState.IDLE))
        with(h) {
            start(motion)
            tick(16_666_667)
            val engine = engines.moving.single()
            // Engine rests for 2s between moves until 60s total quiet elapsed.
            engine.restMs = 2_000.0
            repeat(29) {
                tick(2_000_000_000L)
                assertFalse("Must not idle-rest before 60s", motion.isIdleResting)
            }
            // Crossing 60s at rest enters indefinite idle rest.
            tick(2_000_000_000L)
            assertTrue("Must enter indefinite idle rest at >=60s", motion.isIdleResting)
            assertFalse("Idle-resting face must ask for zero display frames", screen.hasAwaiters)

            val picturesAtRest = motion.pictures
            val stepsAtRest = engine.steps.size
            // Advance 10 full minutes without touch or news -> zero wakeups, zero steps, zero pictures.
            repeat(600) {
                assertFalse(tick(1_000_000_000L))
            }
            assertEquals(picturesAtRest, motion.pictures)
            assertEquals(stepsAtRest, engine.steps.size)
            motion.leave()
            runCurrent()
            assertTrue(clock!!.isCompleted)
        }
    }

    @Test
    fun botFaceDoesNotIdleRestWhenFrameDiffersFromRestPictureOrStateIsWorking() = runTest {
        val h = BotClockHarness()
        // Non-matching rest frame (e.g., mid-animation pose) must not cut the move short.
        val nonMatching = h.motion("mid-move").apply {
            restFrameProvider = { _, _ -> faceFrame(shift = 99f) }
        }
        nonMatching.update(h.wish(BotFaceState.IDLE))
        with(h) {
            start(nonMatching)
            tick(16_666_667)
            engines.moving.single().restMs = 65_000.0
            tick(65_000_000_000L)
            assertFalse("Must not idle-rest when frame does not match rest picture", nonMatching.isIdleResting)
            nonMatching.leave()
            clock?.cancel()
            runCurrent()
        }

        // WORKING state must never enter 60s idle rest.
        val working = h.motion("working").apply {
            restFrameProvider = { _, _ -> faceFrame() }
        }
        working.update(h.wish(BotFaceState.WORKING))
        with(h) {
            start(working)
            tick(16_666_667)
            engines.moving.single().restMs = 2_000.0
            repeat(65) { tick(2_000_000_000L) }
            assertFalse("WORKING face must never idle-rest", working.isIdleResting)
            working.leave()
            clock?.cancel()
            runCurrent()
        }
    }

    @Test
    fun touchAndWishNewsWakeIdleRestingBotFace() = runTest {
        val h = BotClockHarness()
        val motion = h.motion()
        motion.restFrameProvider = { _, _ -> faceFrame() }
        motion.update(h.wish(BotFaceState.IDLE))
        with(h) {
            start(motion)
            tick(16_666_667)
            val engine = engines.moving.single()
            engine.restMs = 2_000.0
            repeat(30) { tick(2_000_000_000L) }
            assertTrue(motion.isIdleResting)

            // Touch wakes the face and advances elapsed rest time.
            nanos += 10_000_000_000L
            advanceTimeBy(10_000)
            engine.calls.clear()
            motion.tap()
            runCurrent()
            assertFalse(motion.isIdleResting)
            assertTrue("Engine must advance elapsed rest before tap", "advance 10000" in engine.calls)
            assertTrue("tap" in engine.calls)
            assertTrue("Frame loop must resume after wake", tick(16_666_667))

            // Enter idle rest again (3s touch hold + 60s quiet), then wake via wish change.
            engine.restMs = 2_000.0
            repeat(35) { tick(2_000_000_000L) }
            assertTrue(motion.isIdleResting)
            motion.update(wish(BotFaceState.WORKING))
            runCurrent()
            assertFalse("Wish state change must wake resting face", motion.isIdleResting)
            assertTrue(tick(16_666_667))
            motion.leave()
            runCurrent()
        }
    }

    // =========================================================================
    // Lane J: Feed Row Per-Item Recomposition Isolation
    // =========================================================================

    @Test
    fun updatingStoreForOneItemDoesNotRecomposeThreadFeedList() {
        var feedComposeCount = 0
        onThreadFeedListComposeForTests = { feedComposeCount += 1 }

        val rows = listOf(
            ThreadFeedRow.Message(
                key = "msg-1",
                message = ThreadFeedMessage(
                    item = ThreadFeedItem("item-msg-1", ThreadMessageKind.ASSISTANT, "GOAT", "All checks ready.", "1m"),
                    runId = "run-msg-1",
                    createdAt = 1_000L,
                ),
                showsAssistantMeta = true,
            ),
            ThreadFeedRow.WorkRow(
                key = "work-1",
                activity = ThreadFeedActivity(
                    id = "work-1",
                    createdAt = 900L,
                    runId = "run-1",
                    kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                    lifecycle = ThreadFeedLifecycle.COMPLETED,
                    label = "Run targeted unit tests",
                    callText = "./gradlew :app:testPreviewDebugUnitTest",
                    patchOmitted = true,
                ),
                expanded = true,
            ),
            ThreadFeedRow.WorkRow(
                key = "work-2",
                activity = ThreadFeedActivity(
                    id = "work-2",
                    createdAt = 800L,
                    runId = "run-1",
                    kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                    lifecycle = ThreadFeedLifecycle.COMPLETED,
                    label = "Check ratchets",
                    callText = "pnpm check:ratchets",
                    patchOmitted = true,
                ),
                expanded = true,
            ),
            ThreadFeedRow.RunFold(
                key = "fold-1",
                fold = ThreadFeedRunFold(
                    runId = "fold-run-1",
                    createdAt = 700L,
                    hiddenEntryIds = setOf("h1", "h2", "h3"),
                    label = "Earlier turn work",
                    deferredWork = true,
                ),
                expanded = false,
            ),
            ThreadFeedRow.ErrorRow(
                key = "err-1",
                message = "Initial error",
                usageLimit = false,
            ),
        )

        val actions = ThreadFeedActions(
            onToggleRunFold = {},
            onToggleWorkGroup = {},
            onToggleWorkRow = { _, _ -> },
            onCopy = {},
            onRetryLoad = null,
            onRetryPending = {},
            onCancelPending = {},
            onEditPending = {},
            onFork = null,
            onOpenThread = null,
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())

        val screen = FeedHarness {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(PreviewGoatCoreClient(), "env-1", "thr-1", "Mac")) {
                        ThreadFeedList(
                            rows = rows,
                            presentation = ThreadContentPresentation.Ready(),
                            listState = rememberLazyListState(),
                            streamingState = mutableStateOf(""),
                            actions = actions,
                            hasFloatingChips = false,
                        )
                    }
                }
            }
        }
        try {
            screen.settle()
            val baselineComposeCount = feedComposeCount
            assertTrue("Initial ThreadFeedList composition must have occurred", baselineComposeCount >= 1)

            // 1. Update lazy detail for ONLY work-1: list itself must NOT recompose, work-1 updates.
            TurnItemLazyDetailStore.put(
                "work-1",
                TurnItemLazyDetailState.Loaded(
                    callText = "./gradlew :app:testPreviewDebugUnitTest",
                    outputText = "BUILD SUCCESSFUL",
                    links = listOf(ToolOutputLink("https://goat.si/report-1", "Artifact Report 1")),
                ),
            )
            screen.settle()
            assertEquals("Lazy detail update for work-1 must cause 0 ThreadFeedList recompositions", baselineComposeCount, feedComposeCount)
            assertTrue("Updated link for work-1 must render", screen.has("Artifact Report 1"))

            // 2. Update rich metadata checkpoint for run-msg-1: 0 ThreadFeedList recompositions.
            TurnItemRichMetadataStore.recordCheckpoint(ThreadFeedCheckpoint("run-msg-1", fileCount = 2, additions = 12, deletions = 3))
            screen.settle()
            assertEquals("Checkpoint update must cause 0 ThreadFeedList recompositions", baselineComposeCount, feedComposeCount)

            // 3. Update deferred fold error for fold-run-1: 0 ThreadFeedList recompositions.
            DeferredFoldStatusStore.setError("fold-run-1", "Deferred fold retryable failure")
            screen.settle()
            assertEquals("Deferred fold update must cause 0 ThreadFeedList recompositions", baselineComposeCount, feedComposeCount)
            assertTrue(screen.has("Deferred fold retryable failure"))

            // 4. Update FeedRowFactsStore for unrelated item -> 0 ThreadFeedList recompositions.
            FeedRowFactsStore.record(FeedRowFacts("unrelated-item-999", isRetrying = true))
            screen.settle()
            assertEquals("Unrelated FeedRowFacts update must cause 0 ThreadFeedList recompositions", baselineComposeCount, feedComposeCount)
        } finally {
            screen.close()
        }
    }

    private class TestLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handle(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }

    private class FeedHarness(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val activity = controller.get()
        private val frameClock = BroadcastFrameClock()
        private val job = Job()
        private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
        private val recomposer = Recomposer(scope.coroutineContext)
        private var frameNanos = 0L

        init {
            scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
            activity.setContentView(
                ComposeView(activity).apply {
                    setParentCompositionContext(recomposer)
                    setContent(content)
                },
            )
        }

        fun settle() = repeat(6) {
            Snapshot.sendApplyNotifications()
            frameNanos += 16_000_000L
            frameClock.sendFrame(frameNanos)
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun close() {
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }

        private fun allTexts(): List<String> {
            val owners = mutableListOf<ViewRootForTest>()
            fun walk(view: android.view.View) {
                if (view is ViewRootForTest) owners += view
                if (view is android.view.ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(activity.window.decorView)
            return owners.flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
                    .flatMap { node ->
                        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
                    }
            }
        }

        fun has(label: String): Boolean = allTexts().any { it.contains(label) }
    }
}

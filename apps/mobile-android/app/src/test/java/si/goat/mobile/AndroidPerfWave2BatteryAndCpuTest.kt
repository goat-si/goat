package si.goat.mobile

import android.app.NotificationManager
import android.app.job.JobScheduler
import android.content.Context
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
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
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.threads.detail.DeferredFoldStatusStore
import si.goat.mobile.features.threads.detail.TurnItemLazyDetailStore
import si.goat.mobile.features.threads.detail.onThreadFeedListComposeForTests
import si.goat.mobile.features.usage.widget.AgentActivityLiveUpdateNotifier
import si.goat.mobile.features.usage.widget.AgentActivityWidgetStore
import si.goat.mobile.features.usage.widget.buildAgentActivitySnapshot
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor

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

    private class TestLifecycleOwner : LifecycleOwner {
        private val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
        fun handle(event: Lifecycle.Event) {
            registry.handleLifecycleEvent(event)
        }
    }
}

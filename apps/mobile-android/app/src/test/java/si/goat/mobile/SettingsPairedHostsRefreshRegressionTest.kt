package si.goat.mobile

import android.app.Application
import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsHub
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.visibleSnapshot

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SettingsPairedHostsRefreshRegressionTest {

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean = true.also { data[key] = value }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun pairedHostJson(envId: String, label: String): String = JSONArray().put(
        JSONObject()
            .put("environmentId", envId)
            .put("label", label)
            .put("nodeId", "node-$envId")
            .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 }))
            .put("deviceId", "phone-1")
            .put("relays", JSONArray().put("wss://relay.example"))
            .put("direct", JSONArray()),
    ).toString()

    private fun app(): Application = RuntimeEnvironment.getApplication()

    private fun TestScope.newLiveClient(
        bridge: FakeNativeClientBridge,
        store: SecureSecretStore,
    ): LiveGoatCoreClient {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        bridge.rpcResponder = { _ -> true to "{}" }
        return LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = app(),
        )
    }

    private suspend fun TestScope.awaitLoaded(vm: SettingsSuiteViewModel) {
        runCurrent()
        withContext(Dispatchers.Default.limitedParallelism(1)) {
            withTimeout(5_000L) {
                vm.uiState.first { it.loadState is SettingsSuiteLoadState.Loaded }
            }
        }
        runCurrent()
    }

    private fun SettingsSuiteViewModel.loadedSnapshot(): SettingsSuiteSnapshot? =
        (uiState.value.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot

    @Test
    fun settingsHubAndMachinesUpdateImmediatelyWhenHostPairsAndConnectsAfterInitialEmptyLoad() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val client = newLiveClient(bridge, store)
        runCurrent()

        // 1. User opens Settings BEFORE any host is paired: snapshot loads with 0 paired hosts.
        val vm = SettingsSuiteViewModelHolder().forClient(client, app())
        vm.load()
        awaitLoaded(vm)
        val initial = vm.loadedSnapshot()!!
        assertEquals(0, initial.hubInputs.pairedCount)
        assertEquals("None", SettingsHub.pairedHostsValue(initial.hubInputs.pairedCount, initial.hubInputs.fleetCount))
        assertTrue(initial.machines.isEmpty())
        assertTrue(initial.environments.isEmpty())

        // 2. Host is paired & connects (simulating QR/account pairing + fleet sync without restarting the app).
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-hub-1", "Mac Studio"))
        client.runtime.allHostsProvider()
        // Simulate saved-hosts load + pairing completion (live pairing calls onHostPaired -> rebuildHostList).
        client.refreshWorkspace()
        runCurrent()
        // Note: if startup dialing already cached savedHostsRead=true on empty boot, directly simulate a fresh host pairing via workspace/bridge.
        if (bridge.openedManagedSockets.isEmpty()) {
            client.runtime.workspaceFlow.value = client.runtime.workspaceFlow.value.copy(
                connectionState = CoreConnectionState.Connected("env-hub-1", "Mac Studio", "Pen Relay", ConnectionRouteKind.PEN_RELAY),
                activeEnvironmentName = "Mac Studio",
                hosts = listOf(
                    HostConnectionSummary(
                        id = "env-hub-1",
                        name = "Mac Studio",
                        routeKind = ConnectionRouteKind.PEN_RELAY,
                        endpointSummary = "wss://relay.example",
                        isActive = true,
                        isOnline = true,
                    ),
                    HostConnectionSummary(
                        id = "peer-mini",
                        name = "Mac mini",
                        routeKind = ConnectionRouteKind.PEN_RELAY,
                        endpointSummary = "wss://relay.example",
                        isActive = false,
                        isOnline = true,
                    ),
                    HostConnectionSummary(
                        id = "peer-linux",
                        name = "lidge",
                        routeKind = ConnectionRouteKind.OFFLINE,
                        endpointSummary = "wss://relay.example",
                        isActive = false,
                        isOnline = false,
                    ),
                ),
            )
        } else {
            val socketId = bridge.openedManagedSockets.last().second.socketId
            bridge.emitChange(
                NativeClientChange(
                    revision = 1L,
                    kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                    environmentId = "env-hub-1",
                    socketId = socketId,
                    attachmentEpoch = 1L,
                    connected = true,
                ),
            )
            bridge.emitInboundFrame(
                environmentId = "env-hub-1",
                socketId = socketId,
                rawJson = JSONObject()
                    .put("type", "fleet_summary")
                    .put(
                        "machines",
                        JSONArray()
                            .put(JSONObject().put("nodeId", "env-hub-1").put("name", "Mac Studio").put("state", "online").put("isLocal", true))
                            .put(JSONObject().put("nodeId", "peer-mini").put("name", "Mac mini").put("state", "online").put("isLocal", false))
                            .put(JSONObject().put("nodeId", "peer-linux").put("name", "lidge").put("state", "offline").put("isLocal", false)),
                    )
                    .toString(),
            )
        }
        advanceTimeBy(300)
        advanceUntilIdle()

        // 3. Settings Hub & Paired Hosts screen MUST reflect the paired & connected machines without manual reload!
        val updated = vm.loadedSnapshot()!!
        assertTrue("Expected pairedCount >= 1 after pairing, got ${updated.hubInputs.pairedCount}", updated.hubInputs.pairedCount >= 1)
        assertTrue("Expected fleetCount >= 3 after fleet sync, got ${updated.hubInputs.fleetCount}", updated.hubInputs.fleetCount >= 3)
        assertTrue("Expected environments non-empty after pairing", updated.environments.isNotEmpty())
        assertTrue("Expected at least one connected environment", updated.environments.any { it.connected })
        assertTrue("Expected machines list populated for Paired Hosts screen", updated.machines.any { it.id == "env-hub-1" && it.online })

        val hubRows = vm.uiState.value.hubSections.flatMap { it.rows }
        val pairedRow = hubRows.first { it.route == SettingsRoute.PAIRED_HOSTS }
        assertFalse("Paired hosts row must not stay 'None' after pairing", pairedRow.value == "None")
        assertTrue(
            "Automations/GOAT Bot row must appear once a host connects",
            hubRows.any { it.route == SettingsRoute.GOAT_BOT },
        )
    }

    @Test
    fun settingsRecoversFromPreCutoverFailureBehindHotShellOverlayOnceCutoverAndHostsHydrate() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { _ -> true to "{}" }
        val store = InMemorySecretStore()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-hub-2", "MacBook Pro"))

        val cutover = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Pending)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV,
            cutoverState = cutover,
            underlyingProvider = {
                LiveGoatCoreClient(
                    penChannel = PenChannel.DEV,
                    bridge = bridge,
                    secretStore = store,
                    ioDispatcher = dispatcher,
                    applicationContext = app(),
                )
            },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )
        val cachedSnapshot = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = "MacBook Pro",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary(
                    id = "env-hub-2",
                    name = "MacBook Pro",
                    routeKind = ConnectionRouteKind.OFFLINE,
                    endpointSummary = "wss://relay.example",
                    isActive = true,
                    isOnline = false,
                ),
            ),
            cacheSummary = ClientCacheSummary(),
        )
        val overlay = HotShellOverlayGoatCoreClient(
            gated = gated,
            cutoverState = cutover,
            hotShellWorkspace = MutableStateFlow(cachedSnapshot),
            scope = backgroundScope,
            dispatcher = dispatcher,
        )

        val vm = SettingsSuiteViewModelHolder().forClient(overlay, app())
        // User opens Settings while cutover is still Pending -> initial load fails closed.
        vm.load()
        runCurrent()
        assertTrue("Expected initial pre-cutover load to fail", vm.uiState.value.loadState is SettingsSuiteLoadState.Failed)

        // Cutover completes -> LiveGoatCoreClient opens, reads persisted hosts, and dials.
        cutover.value = CutoverMigrationState.NoLegacyData
        advanceTimeBy(300)
        advanceUntilIdle()

        val recovered = vm.loadedSnapshot()
        assertTrue("Settings must recover to Loaded after cutover completes, got ${vm.uiState.value.loadState}", recovered != null)
        assertTrue("Recovered snapshot must include persisted paired host", recovered!!.machines.any { it.id == "env-hub-2" })
        assertEquals(1, recovered.hubInputs.pairedCount)
    }

    @Test
    fun liveSettingsServiceHasApplicationContextEvenBeforeViewModelHolderAttaches() = runTest {
        LiveSettingsSuiteRuntimeBindings.appContext = null
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val client = newLiveClient(bridge, store)
        runCurrent()

        val liveService = client.settingsSuite as LiveSettingsSuiteService
        val ctx: Context? = liveService.contextProvider()
        assertTrue("LiveSettingsSuiteService must fall back to LiveGoatCoreClient applicationContext", ctx != null)
    }

    @Test
    fun liveSettingsSnapshotIncludesPersistedHostsEvenBeforeWorkspaceHostsRebuild() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-persisted", "Studio Hub"))
        val client = newLiveClient(bridge, store)
        runCurrent()

        // Simulate a transient empty ws.hosts while pairingController still holds the persisted host.
        client.runtime.workspaceFlow.value = client.runtime.workspaceFlow.value.copy(hosts = emptyList())
        val snap = (client.settingsSuite.loadSnapshot() as M4CResult.Success).value
        assertTrue("Environments must include persisted paired hosts", snap.environments.any { it.id == "env-persisted" })
        assertTrue("Machines must include persisted paired hosts", snap.machines.any { it.id == "env-persisted" })
        assertTrue("pairedCount must be >= 1", snap.hubInputs.pairedCount >= 1)
    }

    @Test
    fun unrelatedWorkspaceChangesDoNotTriggerWastedSettingsReloads() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        val workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen Relay", ConnectionRouteKind.PEN_RELAY),
                activeEnvironmentName = "Mac Studio",
                accountInitial = "J",
                needsYouCount = 0,
                bots = emptyList(),
                threads = emptyList(),
                inboxItems = emptyList(),
                librarySections = emptyList(),
                hosts = listOf(
                    HostConnectionSummary(
                        id = "env-1",
                        name = "Mac Studio",
                        routeKind = ConnectionRouteKind.PEN_RELAY,
                        endpointSummary = "wss://relay.example",
                        isActive = true,
                        isOnline = true,
                    ),
                ),
                cacheSummary = ClientCacheSummary(),
            ),
        )
        var loadCalls = 0
        val sample = si.goat.mobile.preview.SettingsSuiteFixtures.snapshot()
        val service = object : si.goat.mobile.features.settings.SettingsSuiteService {
            override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
                loadCalls += 1
                return M4CResult.Success(sample)
            }
            override suspend fun apply(mutation: si.goat.mobile.features.settings.pages.SettingsMutation) =
                M4CResult.Success(sample)
            override suspend fun deleteAccount(email: String, phrase: String) =
                M4CResult.Success(sample)
        }
        val vm = SettingsSuiteViewModel(service = service, workspaceFlow = workspaceFlow)
        vm.load()
        advanceUntilIdle()
        assertEquals(1, loadCalls)

        // Non-host workspace churn (needsYouCount / accountInitial) must NOT re-trigger load().
        workspaceFlow.value = workspaceFlow.value.copy(needsYouCount = 5, accountInitial = "K")
        advanceTimeBy(500)
        advanceUntilIdle()
        assertEquals("Unrelated workspace churn must not trigger wasted reloads", 1, loadCalls)

        // Adding a newly paired host MUST trigger a debounced reload.
        workspaceFlow.value = workspaceFlow.value.copy(
            hosts = workspaceFlow.value.hosts + HostConnectionSummary(
                id = "env-2",
                name = "Mac mini",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "wss://relay.example",
                isActive = false,
                isOnline = true,
            ),
        )
        advanceTimeBy(300)
        advanceUntilIdle()
        assertEquals("Host topology change must trigger reload", 2, loadCalls)
    }

    @Test
    fun refreshIfLoadedPicksUpPhoneAlertPreferenceChangesImmediately() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val client = newLiveClient(bridge, store)
        runCurrent()

        val prefs = PhoneAlertPreferences(app())
        prefs.enabled = false
        val vm = SettingsSuiteViewModelHolder().forClient(client, app())
        vm.load()
        awaitLoaded(vm)
        assertFalse(vm.loadedSnapshot()!!.notifications.botAlertsOnDevice)

        // User enables local alerts in Notifications screen or OS resume -> refreshIfLoaded updates immediately.
        prefs.enabled = true
        vm.refreshIfLoaded(reloadRemote = false)
        assertTrue(
            "Checklist/notification state must reflect enabled local alerts immediately without app restart",
            vm.loadedSnapshot()!!.notifications.botAlertsOnDevice,
        )
    }

    @Test
    fun settingsUpdatesOnDisconnectReconnectAndHostRemovalWithoutRestart() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-hub-3", "Mac Studio"))
        val client = newLiveClient(bridge, store)
        runCurrent()

        val vm = SettingsSuiteViewModelHolder().forClient(client, app())
        vm.load()
        awaitLoaded(vm)
        val socketId = bridge.openedManagedSockets.last().second.socketId

        // 1. Connect host -> verify connected status updates immediately.
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-3",
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        advanceTimeBy(250)
        advanceUntilIdle()
        assertTrue(vm.loadedSnapshot()!!.environments.any { it.id == "env-hub-3" && it.connected })
        assertTrue(vm.loadedSnapshot()!!.machines.any { it.id == "env-hub-3" && it.online })

        // 2. Disconnect host -> verify offline status updates immediately.
        client.disconnectHost("env-hub-3")
        advanceTimeBy(250)
        advanceUntilIdle()
        assertTrue(vm.loadedSnapshot()!!.environments.any { it.id == "env-hub-3" && !it.connected })
        assertTrue(vm.loadedSnapshot()!!.machines.any { it.id == "env-hub-3" && !it.online })

        // 3. Remove host -> verify Settings drops back to 0 paired hosts cleanly.
        client.removeHost("env-hub-3")
        advanceTimeBy(250)
        advanceUntilIdle()
        assertTrue(vm.loadedSnapshot()!!.environments.isEmpty())
        assertTrue(vm.loadedSnapshot()!!.machines.isEmpty())
        assertEquals(0, vm.loadedSnapshot()!!.hubInputs.pairedCount)
    }

    @Test
    fun localRefreshDoesNotCancelInFlightRemoteReload() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-hub-4", "Mac Studio"))
        val client = newLiveClient(bridge, store)
        runCurrent()

        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-4",
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()

        val vm = SettingsSuiteViewModelHolder().forClient(client, app())
        vm.load()
        awaitLoaded(vm)

        // Hold back RPCs on a reload, call refreshIfLoaded(reloadRemote = false) mid-flight (e.g. navigating
        // to a sub-screen or ON_RESUME), then complete the RPCs and verify the remote reload still commits.
        bridge.rpcResponder = null
        bridge.sentRpcs.clear()
        vm.load(preserveStatus = true)
        runCurrent()
        vm.refreshIfLoaded(reloadRemote = false)
        for (rpc in bridge.sentRpcs.toList()) {
            val payload = if (rpc.method == "list_scheduled_tasks") {
                JSONObject().put(
                    "scheduledTasks",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "task-live-1")
                            .put("title", "Morning brief")
                            .put("prompt", "Summarize")
                            .put("enabled", true),
                    ),
                ).toString()
            } else "{}"
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = rpc.environmentId,
                    requestId = rpc.requestId,
                    method = rpc.method,
                    ok = true,
                    resultJson = payload,
                ),
            )
        }
        advanceUntilIdle()
        assertEquals(
            "In-flight remote reload must still commit after a local-only refresh",
            listOf("Morning brief"),
            vm.loadedSnapshot()!!.scheduledTasks.map { it.title },
        )
    }

    @Test
    fun effectiveWorkspaceHostsDeduplicatesFleetPeerMatchingPairedHubNodeIdAndPreservesPairedVsFleetCount() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val twoHubs = JSONArray()
            .put(
                JSONObject()
                    .put("environmentId", "env-hub-a")
                    .put("label", "Hub A")
                    .put("nodeId", "node-hub-a")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x31 }))
                    .put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            )
            .put(
                JSONObject()
                    .put("environmentId", "env-hub-b")
                    .put("label", "Hub B")
                    .put("nodeId", "node-hub-b")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x32 }))
                    .put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            )
            .toString()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, twoHubs)
        val client = newLiveClient(bridge, store)
        runCurrent()

        val hubASocket = bridge.openedManagedSockets.first { it.first == "env-hub-a" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-a",
                socketId = hubASocket,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        // Hub A reports Hub B as a fleet peer with nodeId == "node-hub-b" and empty penNodeId, plus a 3rd peer "peer-c".
        bridge.emitInboundFrame(
            environmentId = "env-hub-a",
            socketId = hubASocket,
            rawJson = JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "node-hub-a").put("name", "Hub A").put("state", "online").put("isLocal", true))
                        .put(JSONObject().put("nodeId", "node-hub-b").put("name", "Hub B").put("state", "online").put("isLocal", false))
                        .put(JSONObject().put("nodeId", "peer-c").put("name", "Linux Box").put("state", "online").put("isLocal", false)),
                )
                .toString(),
        )
        runCurrent()

        val snap = (client.settingsSuite.loadSnapshot() as M4CResult.Success).value
        // Must have exactly 3 distinct machines (Hub A, Hub B, Linux Box) — NO duplicate "node-hub-b"!
        assertEquals(listOf("env-hub-a", "env-hub-b", "peer-c"), snap.machines.map { it.id })
        assertEquals(2, snap.hubInputs.pairedCount)
        assertEquals(3, snap.hubInputs.fleetCount)
        assertEquals("2 · 3 in fleet", SettingsHub.pairedHostsValue(snap.hubInputs.pairedCount, snap.hubInputs.fleetCount))
    }

    @Test
    fun workspaceChangesDoNotFireBackgroundRpcsWhileSettingsScreenIsClosed() = runTest {
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        store.putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, pairedHostJson("env-hub-bg", "Mac Studio"))
        val client = newLiveClient(bridge, store)
        runCurrent()

        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-hub-bg",
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()

        val vm = SettingsSuiteViewModelHolder().forClient(client, app())
        vm.load()
        awaitLoaded(vm)

        // Settings screen is NOT visible (closed/backgrounded). Fleet peer joins -> local snapshot updates,
        // but NO background host RPCs are fired until a Settings screen becomes visible.
        bridge.sentRpcs.clear()
        bridge.emitInboundFrame(
            environmentId = "env-hub-bg",
            socketId = socketId,
            rawJson = JSONObject()
                .put("type", "fleet_summary")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "env-hub-bg").put("name", "Mac Studio").put("state", "online").put("isLocal", true))
                        .put(JSONObject().put("nodeId", "peer-bg").put("name", "Peer BG").put("state", "online").put("isLocal", false)),
                )
                .toString(),
        )
        advanceTimeBy(400)
        advanceUntilIdle()
        assertTrue("Local snapshot must still reflect new fleet peer immediately", vm.loadedSnapshot()!!.machines.any { it.id == "peer-bg" })
        assertEquals("Closed Settings must not fire background RPCs on fleet churn", emptyList<String>(), bridge.sentRpcs.map { it.method })
    }
}

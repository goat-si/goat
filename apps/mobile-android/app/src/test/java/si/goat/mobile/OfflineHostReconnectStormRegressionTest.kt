package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.threads.list.ThreadsSeamReloadKey
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle
import si.goat.mobile.core.transport.LiveFastRecovery
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.testsupport.InMemorySecretStore
import org.json.JSONArray
import org.json.JSONObject

/**
 * RED -> GREEN regression tests for #7768 follow-up #1:
 * Offline paired-host ~8s reconnect storm and redundant thread-list refetches.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class OfflineHostReconnectStormRegressionTest {

    @Test
    fun foregroundRetryCapAndCircuitCooldownDoNotClampToEightSeconds() {
        assertTrue(
            "FOREGROUND_RETRY_CAP_MS must not clamp Rust backoff to 8s",
            LiveGoatCoreClientReconnect.FOREGROUND_RETRY_CAP_MS >= 30_000L,
        )
        assertTrue(
            "DEFAULT_CIRCUIT_COOLDOWN_MS must align with Rust 60s default",
            LiveGoatCoreClientReconnect.DEFAULT_CIRCUIT_COOLDOWN_MS >= 60_000L,
        )
    }

    @Test
    fun backoffTimerRespectsSupervisorDelayBeyondEightSeconds() = runTest {
        val host = PersistedPairedHost(
            environmentId = "env-offline",
            label = "Offline Mac",
            nodeId = "node-offline",
            remoteNoisePubB64 = "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=",
            deviceId = "dev-1",
            relays = listOf("wss://relay.example.test"),
            direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
            isEnabled = true,
        )
        var nowMs = 1_000_000L
        var dialCount = 0
        val fakeSupervisor = object : SupervisorFleetBinding {
            private var state: SupervisorHostState = SupervisorHostState.Disconnected
            override fun syncCatalog(hosts: List<SupervisorHostSpec>, homeHostId: String?): List<SupervisorAction> = emptyList()
            override fun requestConnect(environmentId: String, nowMs: Long): List<SupervisorAction> = emptyList()
            override fun onSocketConnected(environmentId: String, nowMs: Long): List<SupervisorAction> = emptyList()
            override fun onSocketClosed(environmentId: String, closeCode: Int?, reason: String, nowMs: Long): SupervisorHostState {
                state = SupervisorHostState.Backoff(attempt = 5, retryAtMs = nowMs + 25_000L, lastError = reason)
                return state
            }
            override fun onSocketActivity(environmentId: String, nowMs: Long): Boolean = false
            override fun focusHost(environmentId: String?, nowMs: Long): List<SupervisorAction> = emptyList()
            override fun setForeground(active: Boolean, nowMs: Long): List<SupervisorAction> = emptyList()
            override fun onNetworkPathChanged(nowMs: Long): List<SupervisorAction> = emptyList()
            override fun tick(nowMs: Long): List<SupervisorAction> = emptyList()
            override fun setHomeHost(environmentId: String?): List<SupervisorAction> = emptyList()
            override val isNativeRust: Boolean = false
            override fun close() = Unit
            override fun requestDisconnect(environmentId: String): List<SupervisorAction> { state = SupervisorHostState.Disconnected; return emptyList() }
            override fun clearHostForManualRetry(environmentId: String): List<SupervisorAction> { state = SupervisorHostState.Disconnected; return emptyList() }
            override fun revokeHost(environmentId: String): List<SupervisorAction> = emptyList()
            override fun isRevoked(environmentId: String): Boolean = false
            override fun hostState(environmentId: String): SupervisorHostState = state
            override fun activeSocketCount(): Int = 0
            override fun trackedSocketId(environmentId: String): String? = null
        }

        val reconnect = LiveGoatCoreClientReconnect(
            scope = backgroundScope,
            hostLookup = { if (it == host.environmentId) host else null },
            allHostsProvider = { listOf(host) },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialCount += 1 },
            clockMs = { nowMs },
            supervisorOverride = fakeSupervisor,
        )

        reconnect.scheduleBackoffIfEligible(host.environmentId, closeCode = 1006, reason = "timeout", nowMs = nowMs)
        runCurrent()

        // Advance 10s (past old 8s clamp): must NOT have redialed yet.
        nowMs += 10_000L
        advanceTimeBy(10_000L)
        runCurrent()
        assertEquals("Should not redial at 10s when supervisor scheduled 25s backoff", 0, dialCount)

        // Advance remaining 15s (to 25s): now it dials once.
        nowMs += 15_000L
        advanceTimeBy(15_000L)
        runCurrent()
        assertEquals("Should redial once supervisor 25s backoff elapses", 1, dialCount)

        // Instant manual retry bypasses backoff immediately.
        reconnect.scheduleBackoffIfEligible(host.environmentId, closeCode = 1006, reason = "timeout", nowMs = nowMs)
        runCurrent()
        reconnect.redialNow(host.environmentId)
        assertEquals("Manual retry must dial immediately", 2, dialCount)
    }

    @Test
    fun automaticRetryOfOfflineActiveHostDoesNotEvictOnlineHosts() = runTest {
        val ids = listOf("env-offline", "env-online-1", "env-online-2")
        val store = InMemorySecretStore().apply {
            putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray(ids.map { id ->
                    JSONObject().put("environmentId", id).put("label", "Host $id").put("nodeId", "node-$id")
                        .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=")
                        .put("deviceId", "dev-$id").put("relays", JSONArray().put("wss://relay.example.test"))
                        .put("direct", JSONArray())
                }).toString(),
            )
        }
        val bridge = FakeNativeClientBridge()
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { 1_770_000_000_000L + testScheduler.currentTime },
        )
        runCurrent()
        val rt = client.runtime
        rt.activeEnvironmentId = "env-offline"
        rt.reconnect.setHomeHostId("env-online-1")
        // Mark env-online-1 and env-online-2 as attached live sockets occupying both mobile slots.
        rt.attachedSockets["env-online-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-online-1", "sock-1", 1L)
        rt.attachedSockets["env-online-2"] = LiveGoatCoreClientRuntime.AttachedSocket("env-online-2", "sock-2", 1L)
        rt.reconnect.onConnected("env-online-1", nowMs = 1_770_000_000_000L, managedByDial = false)
        rt.reconnect.onConnected("env-online-2", nowMs = 1_770_000_000_000L, managedByDial = false)

        val offlineHost = rt.allHostsProvider().first { it.environmentId == "env-offline" }
        val identity = si.goat.mobile.core.ffi.PenPhoneIdentityRecord(
            nodeId = "phone-node-1",
            noiseKeyB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            noisePubB64 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=",
            signPubB64 = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC=",
        )
        // Automatic retry (no markExplicitDemand) must NOT evict live online sockets.
        LiveGoatCoreClientRuntimeSocketLifecycle.openSerially(rt, offlineHost, identity)
        assertTrue("env-online-1 must remain attached", rt.attachedSockets.containsKey("env-online-1"))
        assertTrue("env-online-2 must remain attached", rt.attachedSockets.containsKey("env-online-2"))
    }

    @Test
    fun seamReloadKeyIgnoresOfflineConnectingChurnButReactsToOnlineTransitions() {
        val hostsOffline = listOf(
            HostConnectionSummary(id = "env-offline", name = "Offline Mac", endpointSummary = "Pen relay", isOnline = false, isActive = true, routeKind = ConnectionRouteKind.PEN_RELAY),
            HostConnectionSummary(id = "env-online", name = "Online Studio", endpointSummary = "Direct LAN", isOnline = true, isActive = false, routeKind = ConnectionRouteKind.DIRECT_LAN),
        )
        val base = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = "Offline Mac",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            isOffline = true,
            hosts = hostsOffline,
        )
        val connecting = base.copy(connectionState = CoreConnectionState.Connecting("Offline Mac"))
        assertEquals(
            "Disconnected <-> Connecting churn must not trigger thread-list seam reloads",
            ThreadsSeamReloadKey.from(base),
            ThreadsSeamReloadKey.from(connecting),
        )

        val connected = base.copy(
            connectionState = CoreConnectionState.Connected("env-offline", "Offline Mac", "Pen relay"),
            isOffline = false,
            hosts = listOf(
                hostsOffline[0].copy(isOnline = true),
                hostsOffline[1],
            ),
        )
        assertNotEquals(
            "Real connection transition must trigger seam reload",
            ThreadsSeamReloadKey.from(base),
            ThreadsSeamReloadKey.from(connected),
        )
    }

    @Test
    fun stalledDialDoesNotWipeGlobalPathsWhileAnotherHostIsOnline() = runTest {
        val store = InMemorySecretStore()
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
        )
        val rt = client.runtime
        var forgetPathsCalls = 0
        val fastRecovery = LiveFastRecovery(rt = rt, forgetPaths = { forgetPathsCalls += 1 })

        // With another host live, stalled dial must NOT call global forgetPaths.
        rt.attachedSockets["env-online"] = LiveGoatCoreClientRuntime.AttachedSocket("env-online", "sock-live", 1L)
        fastRecovery.onDialStalled("env-offline")
        assertEquals("Must not wipe global Pen paths while another host is connected", 0, forgetPathsCalls)

        // With all sockets down, stalled dial DOES reset paths to recover from stale network routes.
        rt.attachedSockets.clear()
        fastRecovery.onDialStalled("env-offline")
        assertEquals("Should reset Pen paths when all sockets are down", 1, forgetPathsCalls)
    }
}

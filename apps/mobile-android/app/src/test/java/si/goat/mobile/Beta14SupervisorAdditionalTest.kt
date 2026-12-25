package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.ChartJsonType
import si.goat.mobile.features.richcontent.chart.parseChartJson
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.buildInlineMarkdownPresentation
import java.io.File
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta14SupervisorAdditionalTest : Beta14SupervisorFixtures() {

    @Test
    fun waveB4ChartAndThreadMarkdownStayParityCleanWithZeroNewReflection() {
        val chart = parseChartJson(
            """{"type":"bar","title":"Beta 14","labels":["A","B"],"values":[10,20]}""",
            streaming = false,
        )
        assertTrue(chart is ChartJsonParseResult.Ok)
        assertEquals(ChartJsonType.BAR, (chart as ChartJsonParseResult.Ok).spec.type)

        val blocks = ThreadMarkdownBlockCache.getOrParse("# Title\n\n- item\n\n```kt\nval a = 1\n```")
        assertTrue(blocks.any { it is MarkdownBlock.Heading })
        assertTrue(blocks.any { it is MarkdownBlock.Bullet })
        assertTrue(blocks.any { it is MarkdownBlock.CodeBlock })
        assertEquals(1L, ThreadMarkdownBlockCache.parseCount)

        val inline = buildInlineMarkdownPresentation(
            raw = "**bold** `code` [thread](goat-thread://v1/thr_14)",
            colors = GoatThemePalettes.resolve("paper").light,
        )
        assertEquals(1, inline.threadChips.size)
        assertEquals("thr_14", inline.threadChips.first().threadId)

        // Zero reflection across DirectSupervisorUniFfi (direct & stub) and reconnect/lifecycle wiring.
        val appSrc = listOf(File("src"), File("app/src"), File("apps/mobile-android/app/src")).first { it.isDirectory }
        val checkedFiles = listOf(
            "uniffiDirect/java/si/goat/mobile/core/ffi/DirectSupervisorUniFfi.kt",
            "uniffiStub/java/si/goat/mobile/core/ffi/DirectSupervisorUniFfi.kt",
            "main/java/si/goat/mobile/core/transport/LiveGoatCoreClientReconnect.kt",
            "coreStandIn/java/si/goat/mobile/core/transport/SupervisorFallbackEngine.kt",
            "main/java/si/goat/mobile/core/rpc/LiveGoatCoreClientRuntimeSocketLifecycle.kt",
        )
        for (rel in checkedFiles) {
            val file = File(appSrc, rel)
            assertTrue("Expected file $rel to exist", file.isFile)
            val src = file.readText()
            assertFalse("$rel must not use Class.forName", src.contains("Class.forName"))
            assertFalse("$rel must not import java.lang.reflect", src.contains("java.lang.reflect"))
        }
    }

    @Test
    fun ephemeralDirectPeerReleasesAfter15sSwitchGraceAnd60sRelayIdle() = runTest {
        val home = host("env-home")
        val directA = host("env-direct-a")
        val directB = host("env-direct-b")
        val all = listOf(home, directA, directB)
        var nowMs = 1_000L
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> all.firstOrNull { it.environmentId == id } },
            allHostsProvider = { all },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = {},
            activeEnvironmentIdProvider = { home.environmentId },
            clockMs = { nowMs },
        )

        // Connect Home Hub (Slot #1).
        assertTrue(reconnect.reserveSlotForDial(home.environmentId, isExplicitDemand = true, nowMs = nowMs).permitted)
        reconnect.onConnected(home.environmentId, nowMs)
        assertEquals(1, reconnect.activeSupervisorSocketCount())

        // Demand Direct peer A (Slot #2) and stay focused on A for 60s relay idle -> Idle eviction!
        assertTrue(reconnect.reserveSlotForDial(directA.environmentId, isExplicitDemand = true, nowMs = nowMs).permitted)
        reconnect.onConnected(directA.environmentId, nowMs)
        assertEquals(2, reconnect.activeSupervisorSocketCount())

        nowMs += 59_000L
        reconnect.onSocketActivity(home.environmentId, nowMs)
        assertTrue("Relay direct peer must not evict before 60s idle", reconnect.tickSupervisor(nowMs).none {
            it is si.goat.mobile.core.transport.SupervisorAction.CloseSocket && it.environmentId == directA.environmentId
        })
        nowMs += 1_500L
        reconnect.onSocketActivity(home.environmentId, nowMs)
        val idleActions = reconnect.tickSupervisor(nowMs)
        assertTrue(
            "Relay direct peer must evict after 60s idle",
            idleActions.any {
                it is si.goat.mobile.core.transport.SupervisorAction.CloseSocket &&
                    it.environmentId == directA.environmentId &&
                    it.reason == si.goat.mobile.core.transport.SupervisorEvictionKind.IDLE
            },
        )
        assertEquals("Home Hub stays open after Direct idle release", 1, reconnect.activeSupervisorSocketCount())

        // Demand Direct peer B (Slot #2), then switch focus back to Home -> 15s SwitchGrace eviction!
        assertTrue(reconnect.reserveSlotForDial(directB.environmentId, isExplicitDemand = true, nowMs = nowMs).permitted)
        reconnect.onConnected(directB.environmentId, nowMs)
        assertEquals(2, reconnect.activeSupervisorSocketCount())

        reconnect.focusHost(home.environmentId, nowMs)
        nowMs += 14_000L
        reconnect.onSocketActivity(home.environmentId, nowMs)
        assertTrue("Switch grace must not evict before 15s", reconnect.tickSupervisor(nowMs).none {
            it is si.goat.mobile.core.transport.SupervisorAction.CloseSocket && it.environmentId == directB.environmentId
        })
        nowMs += 1_500L
        reconnect.onSocketActivity(home.environmentId, nowMs)
        val graceActions = reconnect.tickSupervisor(nowMs)
        assertTrue(
            "Direct peer must evict after 15s switch grace when focus returns to Home",
            graceActions.any {
                it is si.goat.mobile.core.transport.SupervisorAction.CloseSocket &&
                    it.environmentId == directB.environmentId &&
                    it.reason == si.goat.mobile.core.transport.SupervisorEvictionKind.SWITCH_GRACE
            },
        )
        assertEquals("Only Home Hub remains open after SwitchGrace release", 1, reconnect.activeSupervisorSocketCount())
    }

    @Test
    fun backgroundResumeRestartsKeepaliveRestores4430AndNetworkClearsCircuitBreaker() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        seedHosts(store, listOf("env-fg"))
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            clockMs = { testScheduler.currentTime },
        )
        runCurrent()
        val sock1 = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-fg",
                socketId = sock1,
                connected = true,
                attachmentEpoch = 1L,
                revision = 1L,
            ),
        )
        runCurrent()

        // Background -> foreground must restart steady-state keepalive monitor for surviving socket (P1-1).
        client.didEnterBackground()
        runCurrent()
        assertFalse("Keepalive ticker stops in background", client.runtime.reconnect.hasActiveKeepaliveMonitor())
        client.didBecomeActive()
        runCurrent()
        assertTrue("Keepalive ticker must restart on foreground resume", client.runtime.reconnect.hasActiveKeepaliveMonitor())

        // 4430 close -> background -> foreground bounce must restore 4430 timer instead of stranding offline (P1-4a).
        val opensBefore4430 = bridge.openedManagedSockets.size
        bridge.emitCloseDetail("env-fg", sock1, 4430, "over_cap", "ERR_PEN_OVER_CAP")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "env-fg",
                socketId = sock1,
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 4430,
                revision = 2L,
            ),
        )
        runCurrent()
        client.didEnterBackground()
        runCurrent()
        advanceTimeBy(10_000L)
        client.didBecomeActive()
        runCurrent()
        assertTrue("4430 timer must be restored after background->foreground bounce", client.hasPendingReconnectTimer("env-fg"))
        assertEquals("4430 must NOT dial early on foreground bounce", opensBefore4430, bridge.openedManagedSockets.size)

        advanceTimeBy(51_000L)
        runCurrent()
        assertEquals("4430 must dial once 60s floor expires after bounce", opensBefore4430 + 1, bridge.openedManagedSockets.size)

        // Trip 5-failure circuit breaker (non-4430) -> onNetworkAvailable must clear CircuitOpen & dial immediately (P1-4b).
        repeat(5) { idx ->
            val pendingSock = bridge.openedManagedSockets.last().second.socketId
            bridge.emitCloseDetail("env-fg", pendingSock, 1006, "network_error", null)
            runCurrent()
            if (idx < 4) {
                advanceTimeBy(30_000L)
                runCurrent()
            }
        }
        val opensAtTrip = bridge.openedManagedSockets.size
        client.onNetworkAvailable()
        runCurrent()
        assertEquals(
            "Network path change must clear non-4430 CircuitOpen and retry immediately",
            opensAtTrip + 1,
            bridge.openedManagedSockets.size,
        )
        client.disconnectHost("env-fg")
    }

    @Test
    fun keepalivePingSendFailureSchedulesBackoffAndDirectIdleEvictsEvenAfterKeepalivePong() = runTest {
        val home = host("env-h")
        val direct = host("env-d")
        var currentActive = home.environmentId
        val all = mutableListOf(home, direct)
        var homeConnected = true
        var directConnected = true
        var homeInbound = 0L
        var directInbound = 0L
        var directEvictedReason: si.goat.mobile.core.transport.SupervisorEvictionKind? = null
        var sendFailedCount = 0
        var homeRedialCount = 0

        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> all.firstOrNull { it.environmentId == id } },
            allHostsProvider = { all.toList() },
            isConnected = { id -> (id == home.environmentId && homeConnected) || (id == direct.environmentId && directConnected) },
            hasPendingSocket = { false },
            reconnectHost = { if (it.environmentId == home.environmentId) homeRedialCount++ },
            activeEnvironmentIdProvider = { currentActive },
            clockMs = { testScheduler.currentTime },
        )

        reconnect.reserveSlotForDial(home.environmentId, isExplicitDemand = true, nowMs = 0L)
        reconnect.onConnected(home.environmentId, 0L)
        currentActive = direct.environmentId
        reconnect.reserveSlotForDial(direct.environmentId, isExplicitDemand = true, nowMs = 0L)
        reconnect.onConnected(direct.environmentId, 0L)

        reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                environmentId = home.environmentId,
                isDirectLan = false,
                isSameSocketConnected = { homeConnected },
                lastInboundMsProvider = { homeInbound },
                onSendKeepalivePing = { null }, // Simulate send failure (P1-3)
                onPongReceived = {},
                onKeepaliveTimeout = {},
                onKeepaliveSendFailed = {
                    sendFailedCount++
                    homeConnected = false
                    reconnect.scheduleBackoffIfEligible(home.environmentId, closeCode = 1006, reason = "keepalive_send_failed")
                },
                onDirectEvicted = {},
            ),
        )
        reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                environmentId = direct.environmentId,
                isDirectLan = false,
                isSameSocketConnected = { directConnected },
                lastInboundMsProvider = { directInbound },
                onSendKeepalivePing = {
                    // Simulate keepalive pong arriving immediately at t=45s (P1-2b: must NOT extend 60s Direct Idle!)
                    directInbound = testScheduler.currentTime + 10L
                    "ka-direct-1"
                },
                onPongReceived = {},
                onKeepaliveTimeout = {},
                onKeepaliveSendFailed = {},
                onDirectEvicted = { reason ->
                    directEvictedReason = reason
                    directConnected = false
                },
            ),
        )

        // At 45s: Home ping send fails -> schedules & fires backoff redial within 300ms (P1-3); Direct gets keepalive pong!
        advanceTimeBy(45_500L)
        runCurrent()
        assertEquals("Home keepalive send failure must invoke onKeepaliveSendFailed", 1, sendFailedCount)
        assertTrue(
            "Keepalive send failure must schedule & fire backoff retry (not strand)",
            homeRedialCount >= 1 || reconnect.hasPendingTimer(home.environmentId),
        )
        assertTrue("Direct peer stays connected at 45.5s after keepalive pong", directConnected)

        // At 60.5s: Direct peer MUST STILL evict as IDLE despite the 45s keepalive pong (P1-2b)!
        advanceTimeBy(15_500L)
        runCurrent()
        assertEquals(
            "Direct peer must evict as IDLE at 60s even after a 45s keepalive pong",
            si.goat.mobile.core.transport.SupervisorEvictionKind.IDLE,
            directEvictedReason,
        )
        assertFalse(directConnected)
        reconnect.markUserDisconnected(home.environmentId)
        reconnect.markUserDisconnected(direct.environmentId)
    }

    @Test
    fun disablingHomeHubPromotesReplacementHomeHost() = runTest {
        var h1 = host("env-1")
        val h2 = host("env-2")
        val hosts = mutableListOf(h1, h2)
        val dialed = mutableListOf<String>()
        val reconnect = LiveGoatCoreClientReconnect(
            scope = this,
            hostLookup = { id -> hosts.firstOrNull { it.environmentId == id } },
            allHostsProvider = { hosts.toList() },
            isConnected = { false },
            hasPendingSocket = { false },
            reconnectHost = { dialed += it.environmentId },
            clockMs = { testScheduler.currentTime },
        )

        // Initially env-1 is Home Hub.
        assertTrue(reconnect.reserveSlotForDial("env-1", isExplicitDemand = true, nowMs = 0L).permitted)
        // Disable env-1 -> env-2 must be promoted as the new Home Hub (P1-5).
        hosts[0] = h1.copy(isEnabled = false)
        assertTrue(reconnect.reserveSlotForDial("env-2", isExplicitDemand = false, nowMs = 1_000L).permitted)
        reconnect.retryOfflineHostsImmediately("foreground")
        runCurrent()
        assertEquals(listOf("env-2"), dialed)
    }
}

package si.goat.mobile

import android.content.Context
import android.net.ConnectivityManager
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowNetwork
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.flow.CameraSessionCoordinator
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import si.goat.mobile.features.pairing.pairing.PairingWorkspaceSignal
import si.goat.mobile.features.settings.machines.PhoneNetworkProbe
import si.goat.mobile.testsupport.InMemorySecretStore

/**
 * Regression tests for:
 * - LivePairingHost workspaceFlow projection filtering unrelated workspace ticks
 * - QrCameraSession generation fencing & off-main-thread open recovery
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PairingHostAndCameraRecoveryTest {

    @Test
    fun pairingWorkspaceSignalIgnoresUnrelatedWorkspaceTicks() {
        val host = HostConnectionSummary(
            id = "env-1",
            name = "Mac Studio",
            endpointSummary = "Direct LAN",
            isOnline = true,
            isActive = true,
            routeKind = ConnectionRouteKind.DIRECT_LAN,
        )
        val base = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Direct LAN", ConnectionRouteKind.DIRECT_LAN),
            activeEnvironmentName = "Mac Studio",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(host),
            isOffline = false,
        )
        val streamingTick = base.copy(
            needsYouCount = 3,
            threads = listOf(
                ThreadSummary(
                    id = "thr-1",
                    title = "Streaming reply",
                    projectName = "goat",
                    environmentId = "env-1",
                    environmentName = "Mac Studio",
                    updatedRelativeLabel = "now",
                    isRunning = true,
                ),
            ),
        )
        assertEquals(
            "Unrelated thread/inbox/needsYou workspace ticks must not change PairingWorkspaceSignal",
            PairingWorkspaceSignal.from(base),
            PairingWorkspaceSignal.from(streamingTick),
        )

        val offlineFlip = base.copy(
            connectionState = CoreConnectionState.Disconnected,
            isOffline = true,
            hosts = listOf(host.copy(isOnline = false)),
        )
        assertNotEquals(
            "Host connectivity change must update PairingWorkspaceSignal",
            PairingWorkspaceSignal.from(base),
            PairingWorkspaceSignal.from(offlineFlip),
        )
    }

    private fun phone(body: suspend TestScope.(Beta34Phone) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val phone = Beta34Phone(this)
        runCurrent()
        try {
            body(phone)
        } finally {
            phone.client.didEnterBackground()
            phone.client.runtime.scope.cancel()
        }
    }

    @Test
    fun aComputerThatIsAwayDoesNotMakeThePhoneOffline() = phone { p ->
        val page = p.client.pairingHost
        val socket = p.connect()
        advanceTimeBy(2_000L)
        assertFalse(page.connections.value.networkOffline)
        p.drop(socket)
        p.refuseDial()
        advanceTimeBy(2_000L)
        assertTrue("The workspace has no connection", p.client.workspace.value.isOffline)
        assertFalse("The phone still has its network", page.connections.value.networkOffline)
    }

    @Test
    fun aPhoneWithoutANetworkSaysSoUntilItHasOneAgain() = phone { p ->
        val context = ApplicationProvider.getApplicationContext<Context>()
        val callbacks = shadowOf(context.getSystemService(ConnectivityManager::class.java)).networkCallbacks
        val before = callbacks.toSet()
        p.connect()
        val page = LivePairingHost(
            scope = backgroundScope,
            workspaceFlow = MutableStateFlow(p.client.workspace.value),
            pairingController = LiveGoatCoreClientPairing(
                bridge = FakeNativeClientBridge(), penChannel = PenChannel.DEV, secretStore = InMemorySecretStore(),
                onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
            ),
            cloudAuth = p.client.cloudAuthController,
            isConnected = { true },
            isAuthExpired = { false },
            onSelectHost = { CoreActionResult.Accepted },
            onReconnectHost = { CoreActionResult.Accepted },
            onForgetHost = { CoreActionResult.Accepted },
            phoneOnline = { PhoneNetworkProbe.isOnline(context) },
            phoneOnlineChanges = PhoneNetworkProbe.changes(context),
        )
        runCurrent()
        val listeners = callbacks - before
        assertEquals("The page listens to Android", 1, listeners.size)
        assertFalse(page.connections.value.networkOffline)
        val network = ShadowNetwork.newInstance(7)
        listeners.forEach { it.onLost(network) }
        runCurrent()
        assertTrue("Also while a socket still looks open", page.connections.value.networkOffline)
        listeners.forEach { it.onAvailable(network) }
        runCurrent()
        assertFalse(page.connections.value.networkOffline)
    }

    @Test
    fun cameraSessionCoordinatorRecoversCleanlyAfterDisconnectAndReopen() {
        val coordinator = CameraSessionCoordinator()
        val gen1 = coordinator.beginOpen()
        assertTrue(coordinator.isOpen)

        // Simulate transient camera disconnect (e.g. another app/call grabbed camera).
        val disconnect = coordinator.onDeviceErrorOrDisconnect(gen1)
        assertTrue(disconnect.notifyUnavailable)
        assertFalse(coordinator.isOpen)
        assertTrue(coordinator.shouldNotifyUnavailable(gen1))

        // Reopen starts a fresh generation and suppresses any stale gen1 notification.
        val gen2 = coordinator.beginOpen()
        assertTrue(coordinator.isOpen)
        assertFalse(coordinator.shouldNotifyUnavailable(gen1))
        val opened = coordinator.onDeviceOpened(gen2)
        assertTrue(opened.accept)
        assertFalse(opened.closeResource)
    }
}

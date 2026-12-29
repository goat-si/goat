package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.pairing.flow.CameraSessionCoordinator
import si.goat.mobile.features.pairing.pairing.PairingWorkspaceSignal

/**
 * Regression tests for:
 * - LivePairingHost workspaceFlow projection filtering unrelated workspace ticks
 * - QrCameraSession generation fencing & off-main-thread open recovery
 */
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

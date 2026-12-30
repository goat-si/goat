package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.FleetPeerMachineRecord
import si.goat.mobile.core.transport.PairingHostPersistence
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.pairing.flow.ClassifiedPairingInput
import si.goat.mobile.features.pairing.flow.PairingInput
import si.goat.mobile.features.settings.computeDependentFleetLabelsForHub
import si.goat.mobile.features.settings.workspaceHostSignal

/**
 * 1:1 iOS <-> Android Pairing & Paired Hosts parity regression tests (G-03, G-05, G-09, G-11).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PairingAndHostsParityRegressionTest {

    @Test
    fun nativeAppSchemesAreClassifiedForBothReleaseAndDevChannels() {
        val release = PairingInput.classify("goat2-native://pair?pen=AQIDBAUG", PenChannel.RELEASE)
        assertTrue("goat2-native:// must classify as PenLink", release is ClassifiedPairingInput.PenLink)
        val releaseLink = release as ClassifiedPairingInput.PenLink
        assertEquals("goat2-native", releaseLink.scheme)
        assertEquals(null, releaseLink.channelMismatch)

        val dev = PairingInput.classify("goat2-native-dev://pair?pen=AQIDBAUG", PenChannel.DEV)
        assertTrue("goat2-native-dev:// must classify as PenLink", dev is ClassifiedPairingInput.PenLink)
        val devLink = dev as ClassifiedPairingInput.PenLink
        assertEquals("goat2-native-dev", devLink.scheme)
        assertEquals(null, devLink.channelMismatch)

        val mismatch = PairingInput.classify("goat2-native-dev://pair?pen=AQIDBAUG", PenChannel.RELEASE)
        assertTrue(mismatch is ClassifiedPairingInput.PenLink)
        assertNotNull((mismatch as ClassifiedPairingInput.PenLink).channelMismatch)
    }

    @Test
    fun dependentFleetLabelsExcludeDirectlyPairedAndMultiHubPeers() {
        val hubA = PersistedPairedHost(
            environmentId = "hub-a", label = "Mac Studio", nodeId = "node-a",
            remoteNoisePubB64 = "kA", deviceId = "dA", relays = listOf("wss://r"),
            direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val directPeer = PersistedPairedHost(
            environmentId = "env-win", label = "Windows PC", nodeId = "node-win",
            remoteNoisePubB64 = "kW", deviceId = "dW", relays = listOf("wss://r"),
            direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val fleet = listOf(
            // Local hub entry should be ignored
            FleetPeerMachineRecord("hub-a", "node-a", "Mac Studio", true, ConnectionRouteKind.DIRECT_LAN, "", 0, 0, isLocalHub = true, penNodeId = "node-a"),
            // Directly paired peer should NOT be warned as dependent
            FleetPeerMachineRecord("hub-a", "peer-win", "Windows PC", true, ConnectionRouteKind.PEN_RELAY, "", 0, 0, isLocalHub = false, penNodeId = "node-win"),
            // Peer reachable via another hub should NOT be warned as dependent
            FleetPeerMachineRecord("hub-a", "peer-shared", "Linux Build", true, ConnectionRouteKind.PEN_RELAY, "", 0, 0, isLocalHub = false, penNodeId = "node-linux"),
            FleetPeerMachineRecord("hub-b", "peer-shared", "Linux Build", true, ConnectionRouteKind.PEN_RELAY, "", 0, 0, isLocalHub = false, penNodeId = "node-linux"),
            // Peer reachable ONLY through hub-a MUST be included
            FleetPeerMachineRecord("hub-a", "peer-only", "Office Mini", true, ConnectionRouteKind.PEN_RELAY, "", 0, 0, isLocalHub = false, penNodeId = "node-mini"),
        )
        assertEquals(
            listOf("Office Mini"),
            computeDependentFleetLabelsForHub("hub-a", listOf(hubA, directPeer), fleet),
        )
    }

    @Test
    fun tailscaleEndpointDetectionCoversIpv4Ipv6AndMagicDns() {
        assertEquals(ConnectionRouteKind.TAILSCALE, PairingHostPersistence.computeRouteKind(listOf("100.64.1.2:47022")))
        assertEquals(ConnectionRouteKind.TAILSCALE, PairingHostPersistence.computeRouteKind(listOf("[fd7a:115c:a1e0::1]:47022")))
        assertEquals(ConnectionRouteKind.TAILSCALE, PairingHostPersistence.computeRouteKind(listOf("fd7a:115c:a1e0::2")))
        assertEquals(ConnectionRouteKind.TAILSCALE, PairingHostPersistence.computeRouteKind(listOf("studio.tail0b1c.ts.net:47022")))
        assertEquals(ConnectionRouteKind.DIRECT_LAN, PairingHostPersistence.computeRouteKind(listOf("192.168.1.42:47022")))
        assertEquals(ConnectionRouteKind.PEN_RELAY, PairingHostPersistence.computeRouteKind(emptyList()))
    }

    @Test
    fun settingsWorkspaceHostSignalDetectsDirectToRelayRouteTransition() {
        val baseHost = HostConnectionSummary(
            id = "env-1",
            name = "Mac Studio",
            endpointSummary = "192.168.1.42:47022",
            isOnline = true,
            isActive = true,
            routeKind = ConnectionRouteKind.DIRECT_LAN,
        )
        val wsDirect = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Direct LAN", ConnectionRouteKind.DIRECT_LAN),
            activeEnvironmentName = "Mac Studio",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(baseHost),
        )
        val wsRelay = wsDirect.copy(hosts = listOf(baseHost.copy(routeKind = ConnectionRouteKind.PEN_RELAY)))
        assertFalse(
            "Direct -> Relay transport path change must emit a distinct Settings host signal",
            workspaceHostSignal(wsDirect) == workspaceHostSignal(wsRelay),
        )
    }
}

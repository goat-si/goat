package si.goat.mobile.ui.features.pairing

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.PairingInputMode
import si.goat.mobile.core.PairingState
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.cutover.MigrationFailure
import si.goat.mobile.cutover.MigrationFailureReason
import si.goat.mobile.cutover.MigrationReport

@OptIn(ExperimentalCoroutinesApi::class)
class PairingViewModelTest {

    @Test
    fun pairingModesValidationAndRouteClassificationWorkDeterministically() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient(penChannel = PenChannel.RELEASE)
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val vm = PairingViewModel(
            coreClient = client,
            cutoverStateFlow = cutoverFlow,
            onRetryCutover = {},
            scope = backgroundScope,
        )

        // Blank payload rejected cleanly
        vm.submitPairingPayload("   ")
        assertTrue(vm.uiState.value.feedbackIsError)
        assertNotNull(vm.uiState.value.feedbackMessage)

        // Invalid payload rejected cleanly
        vm.updateRawInput("not valid !@#")
        vm.submitPairingPayload()
        assertTrue(vm.uiState.value.feedbackIsError)
        assertTrue(client.pairingState.value is PairingState.Failed)

        // Malformed prefix URL rejected cleanly (strict URI parsing)
        vm.updateRawInput("goat2://pair-invalid")
        vm.submitPairingPayload()
        assertTrue(vm.uiState.value.feedbackIsError)
        assertTrue(client.pairingState.value is PairingState.Failed)

        // Tailscale URL with explicit route param switches active route to TAILSCALE and clears input
        vm.selectInputMode(PairingInputMode.PAIRING_URL)
        vm.updateRawInput("goat2-native://pair?pen=token_abc123&route=tailscale")
        vm.submitPairingPayload()
        assertFalse(vm.uiState.value.feedbackIsError)
        assertEquals("", vm.uiState.value.rawInput)
        assertEquals(ConnectionRouteKind.TAILSCALE, vm.uiState.value.routeKind)
        assertTrue(vm.uiState.value.connectionState is CoreConnectionState.Connected)

        // Manual code pairs via Pen relay
        vm.selectInputMode(PairingInputMode.MANUAL_CODE)
        vm.updateRawInput("GOAT_998877")
        vm.submitPairingPayload()
        assertEquals(ConnectionRouteKind.PEN_RELAY, vm.uiState.value.routeKind)
        assertEquals("", vm.uiState.value.rawInput)
    }

    @Test
    fun hostSwitcherOfflineReconnectingAndAuthExpiredStatesRecoverCleanly() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val vm = PairingViewModel(client, cutoverFlow, onRetryCutover = {}, scope = backgroundScope)

        vm.openHostSwitcher()
        assertTrue(vm.uiState.value.showHostSwitcherSheet)

        vm.switchHost("host-cc03-ts")
        assertFalse(vm.uiState.value.showHostSwitcherSheet)
        assertEquals("cc-03 (Linux Builder)", vm.uiState.value.activeHost?.name)
        assertEquals(ConnectionRouteKind.TAILSCALE, vm.uiState.value.routeKind)

        // Offline & Reconnecting states
        client.simulateConnectionState(CoreConnectionState.Reconnecting("cc-03 (Linux Builder)", attempt = 2))
        assertTrue(vm.uiState.value.routeStatusHeadline.contains("Reconnecting"))
        assertTrue(vm.uiState.value.routeStatusHeadline.contains("attempt 2"))

        // Reconnect restores Connected state
        vm.reconnectActiveHost()
        assertTrue(vm.uiState.value.connectionState is CoreConnectionState.Connected)

        // AuthExpired propagates into both connectionState and pairingState
        client.simulateConnectionState(
            CoreConnectionState.AuthExpired("cc-03 (Linux Builder)", "Token revoked"),
        )
        assertTrue(vm.uiState.value.connectionState is CoreConnectionState.AuthExpired)
        assertTrue(vm.uiState.value.pairingState is PairingState.AuthExpired)
        assertTrue(vm.uiState.value.routeStatusHeadline.contains("Session expired"))
    }

    @Test
    fun cutoverMigrationBannerVisibilityAndRetryWiring() = runTest(UnconfinedTestDispatcher()) {
        val client = UnboundGoatCoreClient(penChannel = PenChannel.RELEASE)
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        var retryCalls = 0
        val vm = PairingViewModel(
            coreClient = client,
            cutoverStateFlow = cutoverFlow,
            onRetryCutover = { retryCalls++ },
            scope = backgroundScope,
        )

        assertFalse(vm.uiState.value.showsCutoverBanner)

        // Failed cutover shows banner and invokes retry callback
        cutoverFlow.value = CutoverMigrationState.Failed("KeyStoreException", retryable = true)
        assertTrue(vm.uiState.value.showsCutoverBanner)
        vm.retryCutoverMigration()
        assertEquals(1, retryCalls)

        // Incomplete cutover also shows banner
        cutoverFlow.value = CutoverMigrationState.Incomplete(
            report = MigrationReport(
                alreadyMigrated = false,
                markedComplete = false,
                migratedKeys = listOf("k1"),
                skippedExistingKeys = emptyList(),
                failures = listOf(
                    MigrationFailure("key_v1-k2", "k2", MigrationFailureReason.KEY_NOT_FOUND, "missing"),
                ),
            ),
            retryable = true,
        )
        assertTrue(vm.uiState.value.showsCutoverBanner)

        // Honest Unbound client never fabricates paired host
        vm.submitPairingPayload("goat2-native://pair?pen=abc123")
        assertTrue(vm.uiState.value.feedbackIsError)
        assertTrue(vm.uiState.value.hosts.isEmpty())
    }
}

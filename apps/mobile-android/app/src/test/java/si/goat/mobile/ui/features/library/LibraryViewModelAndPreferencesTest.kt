package si.goat.mobile.ui.features.library

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.library.memory.LibraryViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class LibraryViewModelAndPreferencesTest {

    @Test
    fun notificationPrivacyDefaultsToSafeGenericAndUpdatesCleanly() = runTest(UnconfinedTestDispatcher()) {
        val unbound = UnboundGoatCoreClient()
        assertEquals(
            NotificationPrivacyMode.SAFE_GENERIC,
            unbound.preferences.value.notificationPrivacy,
        )
        assertEquals("safe_generic", unbound.preferences.value.notificationPrivacy.wireName)

        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData)
        val vm = LibraryViewModel(
            coreClient = unbound,
            cutoverStateFlow = cutoverFlow,
            onRetryCutover = {},
            scope = backgroundScope,
        )

        // Appearance and notification privacy update even on Unbound client
        vm.setThemeMode(AppThemeMode.DARK)
        vm.setDynamicColor(true)
        vm.setNotificationPrivacy(NotificationPrivacyMode.FULL)

        assertEquals(AppThemeMode.DARK, vm.uiState.value.preferences.themeMode)
        assertTrue(vm.uiState.value.preferences.dynamicColorEnabled)
        assertEquals(
            NotificationPrivacyMode.FULL,
            vm.uiState.value.preferences.notificationPrivacy,
        )
    }

    @Test
    fun clearVolatileCacheEvictsMessagesWhilePreservingOutboxHostsAndPreferences() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            client.emitStreamingDelta("thread-m3b", "cached-stream-delta")
            client.setOfflineMode(true)
            client.sendMessage("thread-m3b", "Pending offline message must survive cache clear")
            assertEquals(1, client.observeThread("thread-m3b").value!!.outbox.size)
            assertTrue(client.observeThread("thread-m3b").value!!.items.isNotEmpty())

            val cutoverFlow = MutableStateFlow<CutoverMigrationState>(
                CutoverMigrationState.Failed("KeyStoreException", retryable = true),
            )
            var retried = 0
            val vm = LibraryViewModel(
                coreClient = client,
                cutoverStateFlow = cutoverFlow,
                onRetryCutover = { retried++ },
                scope = backgroundScope,
            )

            assertTrue(vm.uiState.value.cacheSummary.volatileBytes > 0L)
            assertEquals("14.0 MB", vm.uiState.value.formattedVolatileCacheSize)
            val initialHostCount = vm.uiState.value.hosts.size

            // Request -> Confirm evicts volatile messages & streaming delta while preserving outbox/hosts
            vm.requestClearVolatileCache()
            assertTrue(vm.uiState.value.confirmClearCacheVisible)
            vm.confirmClearVolatileCache()
            assertFalse(vm.uiState.value.confirmClearCacheVisible)
            assertEquals(0L, vm.uiState.value.cacheSummary.volatileBytes)
            assertEquals("0 B", vm.uiState.value.formattedVolatileCacheSize)
            assertEquals(0, vm.uiState.value.cacheSummary.cachedMessagesCount)
            assertTrue(vm.uiState.value.cacheSummary.durableMetadataPreserved)
            assertNotNull(vm.uiState.value.cacheSummary.lastClearedLabel)
            assertTrue(client.observeThread("thread-m3b").value!!.items.isEmpty())
            assertEquals("", client.observeStreamingDelta("thread-m3b").value)
            assertEquals(1, client.observeThread("thread-m3b").value!!.outbox.size)
            assertEquals(initialHostCount, vm.uiState.value.hosts.size)

            // Regression (P2 #4): Removing an inactive host preserves active host; removing active host
            // derives consistent connectionState, isOffline, and pairingState!
            client.setOfflineMode(false)
            vm.switchHost("host-cc03-ts")
            assertTrue(vm.uiState.value.hosts.first { it.id == "host-cc03-ts" }.isActive)

            vm.removeHost("host-cloud-pen")
            assertTrue(vm.uiState.value.hosts.first { it.id == "host-cc03-ts" }.isActive)
            assertEquals("cc-03 (Linux Builder)", client.workspace.value.activeEnvironmentName)

            vm.disconnectHost("host-cc03-ts")
            assertTrue(vm.uiState.value.connectionState is CoreConnectionState.Disconnected)
            assertTrue(client.workspace.value.isOffline)

            // Removing offline active host promotes remaining online host with isOffline=false
            vm.removeHost("host-cc03-ts")
            assertTrue(client.workspace.value.connectionState is CoreConnectionState.Connected)
            assertFalse(client.workspace.value.isOffline)
            assertTrue(client.pairingState.value is PairingState.Paired)

            // Cutover diagnostics retry hook
            assertTrue(vm.uiState.value.cutoverCanRetry)
            assertTrue(vm.uiState.value.cutoverStatusLabel.contains("KeyStoreException"))
            vm.retryCutover()
            assertEquals(1, retried)
        }
}

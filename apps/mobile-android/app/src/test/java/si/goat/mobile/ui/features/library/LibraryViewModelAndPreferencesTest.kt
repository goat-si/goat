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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UnboundGoatCoreClient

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
        vm.setNotificationPrivacy(NotificationPrivacyMode.THREAD_TITLE_ONLY)

        assertEquals(AppThemeMode.DARK, vm.uiState.value.preferences.themeMode)
        assertTrue(vm.uiState.value.preferences.dynamicColorEnabled)
        assertEquals(
            NotificationPrivacyMode.THREAD_TITLE_ONLY,
            vm.uiState.value.preferences.notificationPrivacy,
        )
    }

    @Test
    fun clearVolatileCachePreservesDurableMetadataAndHostsManagementWorks() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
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

        // Request -> Confirm clears volatile bytes while preserving hosts & durable metadata
        vm.requestClearVolatileCache()
        assertTrue(vm.uiState.value.confirmClearCacheVisible)
        vm.confirmClearVolatileCache()
        assertFalse(vm.uiState.value.confirmClearCacheVisible)
        assertEquals(0L, vm.uiState.value.cacheSummary.volatileBytes)
        assertEquals("0 B", vm.uiState.value.formattedVolatileCacheSize)
        assertEquals(0, vm.uiState.value.cacheSummary.cachedMessagesCount)
        assertTrue(vm.uiState.value.cacheSummary.durableMetadataPreserved)
        assertNotNull(vm.uiState.value.cacheSummary.lastClearedLabel)
        assertEquals(initialHostCount, vm.uiState.value.hosts.size)

        // Host switch, disconnect, and remove
        vm.switchHost("host-cc03-ts")
        assertTrue(vm.uiState.value.hosts.first { it.id == "host-cc03-ts" }.isActive)

        vm.disconnectHost("host-cc03-ts")
        assertTrue(vm.uiState.value.connectionState is CoreConnectionState.Disconnected)

        vm.removeHost("host-cloud-pen")
        assertEquals(initialHostCount - 1, vm.uiState.value.hosts.size)

        // Cutover diagnostics retry hook
        assertTrue(vm.uiState.value.cutoverCanRetry)
        assertTrue(vm.uiState.value.cutoverStatusLabel.contains("KeyStoreException"))
        vm.retryCutover()
        assertEquals(1, retried)
    }
}

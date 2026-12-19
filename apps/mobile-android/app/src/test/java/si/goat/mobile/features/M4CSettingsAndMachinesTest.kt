package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.NotificationPrivacyMode
import si.goat.mobile.features.machines.MachineConnectionStatus
import si.goat.mobile.features.machines.MachinesFilterOption
import si.goat.mobile.features.machines.MachinesViewModel
import si.goat.mobile.features.machines.PreviewMachinesService
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.PreviewSettingsService
import si.goat.mobile.features.settings.SettingsViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class M4CSettingsAndMachinesTest {

    @Test
    fun settingsSupportsAppearanceNotificationPrivacySecurityTogglesAndSignOutReverseFlow() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewSettingsService()
            val vm = SettingsViewModel(
                service = service,
                scope = backgroundScope,
                biometricAuthorizer = M4CBiometricAuthorizer { M4CBiometricOutcome.Authorized },
            )

            vm.load()
            assertEquals(AppThemeMode.SYSTEM, vm.uiState.value.snapshot?.appearance)
            assertEquals(NotificationPrivacyMode.SAFE_GENERIC, vm.uiState.value.snapshot?.notificationPrivacy)
            assertEquals(true, vm.uiState.value.snapshot?.showAgentCursor)
            assertEquals(true, vm.uiState.value.snapshot?.requireBiometricLock)
            assertEquals(3, vm.uiState.value.snapshot?.protectedAppCount)

            vm.updateAppearance(AppThemeMode.DARK)
            assertEquals(AppThemeMode.DARK, vm.uiState.value.snapshot?.appearance)
            vm.updateAppearance(AppThemeMode.LIGHT)
            assertEquals(AppThemeMode.LIGHT, vm.uiState.value.snapshot?.appearance)

            vm.updateNotificationPrivacy(NotificationPrivacyMode.THREAD_TITLE_ONLY)
            assertEquals(NotificationPrivacyMode.THREAD_TITLE_ONLY, vm.uiState.value.snapshot?.notificationPrivacy)
            vm.setPushNotificationsEnabled(false)
            assertEquals(false, vm.uiState.value.snapshot?.pushNotificationsEnabled)
            vm.setPushNotificationsEnabled(true)
            assertEquals(true, vm.uiState.value.snapshot?.pushNotificationsEnabled)
            vm.setQuietHoursEnabled(true)
            assertEquals(true, vm.uiState.value.snapshot?.quietHoursEnabled)

            vm.setShowAgentCursor(false)
            assertEquals(false, vm.uiState.value.snapshot?.showAgentCursor)
            vm.setShowAgentCursor(true)
            assertEquals(true, vm.uiState.value.snapshot?.showAgentCursor)

            vm.toggleProtectedApp("app-messages")
            assertEquals(4, vm.uiState.value.snapshot?.protectedAppCount)
            vm.toggleProtectedApp("app-messages")
            assertEquals(3, vm.uiState.value.snapshot?.protectedAppCount)

            vm.setRequireBiometricLock(false)
            assertEquals(false, vm.uiState.value.snapshot?.requireBiometricLock)
            vm.setRequireBiometricLock(true)
            assertEquals(true, vm.uiState.value.snapshot?.requireBiometricLock)

            vm.requestSignOutConfirmation()
            assertNotNull(vm.uiState.value.pendingConfirmation)
            vm.cancelConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)
            assertEquals(true, vm.uiState.value.snapshot?.account?.isSignedIn)

            vm.requestSignOutConfirmation()
            vm.confirmSignOut()
            assertEquals(false, vm.uiState.value.snapshot?.account?.isSignedIn)
            assertNull(vm.uiState.value.pendingConfirmation)

            vm.signBackIn()
            assertEquals(true, vm.uiState.value.snapshot?.account?.isSignedIn)
        }

    @Test
    fun settingsBiometricLockFailsClosedWhenUnavailableOrDenied() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewSettingsService()
            val vm = SettingsViewModel(
                service = service,
                scope = backgroundScope,
                biometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
            )
            vm.load()
            assertEquals(true, vm.uiState.value.snapshot?.requireBiometricLock)

            vm.setRequireBiometricLock(false)
            assertEquals(true, vm.uiState.value.snapshot?.requireBiometricLock)
            assertTrue(vm.uiState.value.actionErrorMessage?.contains("blocked") == true)
        }

    @Test
    fun machinesSupportsFiltersSelectSetHomeReconnectForgetConfirmationAndReAddReverseState() =
        runTest(UnconfinedTestDispatcher()) {
            val service = PreviewMachinesService()
            val vm = MachinesViewModel(service = service, scope = backgroundScope)

            vm.load()
            assertEquals(4, vm.uiState.value.snapshot?.hosts?.size)
            assertEquals(2, vm.uiState.value.snapshot?.onlineCount)
            assertEquals("host-mac-studio", vm.uiState.value.snapshot?.homeHost?.id)

            vm.selectFilter(MachinesFilterOption.ONLINE)
            assertEquals(listOf("host-mac-studio", "host-cc-05"), vm.uiState.value.filteredHosts.map { it.id })
            vm.selectFilter(MachinesFilterOption.RELAY)
            assertEquals(listOf("host-gpu-relay"), vm.uiState.value.filteredHosts.map { it.id })
            vm.selectFilter(MachinesFilterOption.ALL)
            vm.updateSearchQuery("cc-linux")
            assertEquals(listOf("host-cc-05"), vm.uiState.value.filteredHosts.map { it.id })
            vm.resetFilters()
            assertEquals(4, vm.uiState.value.filteredHosts.size)

            vm.selectMachine("host-cc-05")
            assertEquals("host-cc-05", vm.uiState.value.snapshot?.selectedHost?.id)
            vm.setHomeMachine("host-cc-05")
            assertEquals("host-cc-05", vm.uiState.value.snapshot?.homeHost?.id)

            vm.reconnectMachine("host-mbp-travel")
            val reconnected = vm.uiState.value.snapshot?.hosts?.firstOrNull { it.id == "host-mbp-travel" }
            assertEquals(MachineConnectionStatus.ONLINE, reconnected?.status)
            assertNotNull(reconnected?.latencyMillis)

            val homeHost = vm.uiState.value.snapshot?.homeHost!!
            vm.requestForgetConfirmation(homeHost)
            assertNotNull(vm.uiState.value.pendingConfirmation)
            vm.confirmForgetMachine()
            assertEquals(3, vm.uiState.value.snapshot?.hosts?.size)
            assertEquals(listOf("host-cc-05"), vm.uiState.value.snapshot?.forgottenHosts?.map { it.id })
            assertNotEquals("host-cc-05", vm.uiState.value.snapshot?.homeHost?.id)
            assertNotNull(vm.uiState.value.snapshot?.homeHost)

            vm.reAddMachine("host-cc-05")
            assertEquals(4, vm.uiState.value.snapshot?.hosts?.size)
            assertFalse(vm.uiState.value.snapshot?.forgottenHosts?.isNotEmpty() == true)
            assertEquals(
                MachineConnectionStatus.ONLINE,
                vm.uiState.value.snapshot?.hosts?.firstOrNull { it.id == "host-cc-05" }?.status,
            )
        }
}

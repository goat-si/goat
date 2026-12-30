package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.settings.machines.EnvironmentDirectMode
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailViewModel
import si.goat.mobile.features.settings.machines.SettingsHubNodesLogic
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.applyDeletionSnapshot

/** An outdated hub, direct addresses of a computer, account deletion polling, and what notifications show on the lock screen. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave2ASettingsParityTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
        SettingsThreadStreamDiagnosticsRegistry.clear()
    }

    @After
    fun tearDown() {
        SettingsThreadStreamDiagnosticsRegistry.clear()
        Dispatchers.resetMain()
    }

    @Test
    fun hubNodesModelReflectsOutdatedHubNoticeAndHealthyHub() {
        val base = SettingsSuiteFixtures.snapshot()
        val outdatedHub = base.copy(
            machines = listOf(
                SettingsMachine(
                    id = "env-studio",
                    label = "Demo Mac",
                    isHub = true,
                    online = true,
                    serverUpdateRequired = true,
                ),
            ),
            hubDevices = emptyList(),
        )
        val outdatedModel = SettingsHubNodesLogic.build(outdatedHub)
        assertEquals("Demo Mac", outdatedModel.hubLabel)
        assertFalse(outdatedModel.supportsHubAccess)
        assertFalse(outdatedModel.supportsDisposableAttach)
        assertFalse(outdatedModel.supportsDeviceList)
        assertNotNull(outdatedModel.linkStateError)
        assertTrue(SettingsHubNodesLogic.updateHubBody("Demo Mac").contains("pair again with access to its devices"))

        val healthyHub = outdatedHub.copy(
            machines = outdatedHub.machines.map { it.copy(serverUpdateRequired = false) },
        )
        val healthyModel = SettingsHubNodesLogic.build(healthyHub)
        assertTrue(healthyModel.supportsHubAccess)
        assertTrue(healthyModel.supportsDisposableAttach)
        assertTrue(healthyModel.supportsDeviceList)
        assertNull(healthyModel.linkStateError)
    }

    @Test
    fun environmentDetailDirectAddressesAndConnectionEditWork() = runTest(dispatcher) {
        val baseService = PreviewSettingsSuiteService(SettingsSuiteFixtures.snapshot())
        val vm = SettingsEnvironmentDetailViewModel("env-studio", baseService)
        vm.load()
        advanceUntilIdle()

        val initial = vm.uiState.value.detail!!
        assertEquals(EnvironmentDirectMode.LAN_AND_TAILNET, initial.directConnection.directMode)

        assertNotNull(vm.addDirectAddress("http://10.0.0.1"))
        assertNull(vm.addDirectAddress("studio.ts.net:47022"))
        advanceUntilIdle()
        assertNotNull(vm.addDirectAddress("studio.ts.net:47022"))
        val afterAdd = vm.uiState.value.detail!!.directConnection.savedAddresses
        assertEquals(1, afterAdd.size)
        assertEquals("MagicDNS", afterAdd.single().networkLabel)

        vm.tryDirectConnection()
        advanceUntilIdle()
        assertEquals("Direct", vm.uiState.value.detail!!.directConnection.activePath)

        vm.removeDirectAddress("studio.ts.net:47022")
        advanceUntilIdle()
        assertTrue(vm.uiState.value.detail!!.directConnection.savedAddresses.isEmpty())

        vm.updateConnectionDetails("Demo Mac", "demo.local")
        advanceUntilIdle()
        assertEquals("Demo Mac", vm.uiState.value.detail!!.label)
        assertEquals("demo.local", vm.uiState.value.detail!!.displayUrl)
    }

    @Test
    fun accountDeletionPollingCompletesWhenSignedOutWithoutPendingFlag() {
        val snap = SettingsSuiteFixtures.snapshot()
        val signedOutDone = snap.copy(
            account = snap.account.copy(
                signedIn = false,
                deleted = false,
                deletionPending = false,
                deletionInFlight = false,
            ),
        )
        val result = applyDeletionSnapshot(SettingsSuiteUiState(), signedOutDone)
        assertEquals(1, result.deletionCompletions)
        assertNull(result.actionErrorMessage)
    }

    @Test
    fun notificationsIncludeLockScreenToggleAndAgentAlertScope() = runTest(dispatcher) {
        val base = SettingsSuiteFixtures.snapshot()
        val page = SettingsPages.build(SettingsRoute.NOTIFICATIONS, base, SettingsPageUi())
        val goatBotControls = page.sections.first { it.title == "GOAT Bot" }.controls
        assertTrue(goatBotControls.any { it.id == SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE })

        val agentScopeSection = page.sections.firstOrNull { it.title == "Alerts from agents" }
        assertNotNull(agentScopeSection)
        val scopeChoice = agentScopeSection!!.controls.filterIsInstance<SettingsControl.Choice>().single()
        assertEquals(listOf("All agents", "Only my agents"), scopeChoice.options)

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE, false))
        vm.apply(SettingsMutation.Choose(SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE, 1))
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.notifications
        assertFalse(updated.lockScreenHideContent)
        assertEquals(SettingsAgentAlertScope.ONLY_MY_AGENTS, updated.agentAlertScope)
    }
}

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
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.settings.pages.SettingsAppThemeStore
import si.goat.mobile.features.settings.pages.withAppTheme
import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.machines.EnvironmentDirectMode
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsAppearanceModel
import si.goat.mobile.features.settings.SettingsChannel
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.diagnostics.SettingsDiagnosticsViewModel
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailViewModel
import si.goat.mobile.features.settings.machines.SettingsHubNodesLogic
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.pages.SettingsVoiceBenchmark
import si.goat.mobile.features.settings.pages.SettingsVoiceModel
import si.goat.mobile.features.settings.applyDeletionSnapshot
import si.goat.mobile.features.settings.bot.builtInIntegrationsFor
import si.goat.mobile.features.settings.registerSettingsSuite
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName

/**
 * Focused unit tests for Wave 2A Android Settings RN 1:1 parity fixes:
 * - Built-in integrations (GitHub, Slack, Discord, Telegram) always present on Connectors
 * - Hub devices dedicated presentation model (outdated hub, normal hub, helper copy)
 * - Diagnostics thread streams registry + ViewModel wiring
 * - Environment detail direct connection / direct addresses / inline edit mutations
 * - Account deletion polling completion when signed out and not pending
 * - Appearance select-both themes + 0.5 pt Terminal slider steps
 * - Notifications lock-screen preview toggle + Alerts from agents section
 * - Keyboard route registration, search terms, Return key & Prompt suggestions
 * - Microphone CPU-only GPU benchmark suppression & single error rendering
 */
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
    fun connectorsBuiltInIntegrationsAlwaysExposeFourEntriesAndReflectChannelStatus() {
        val emptyChannels = SettingsSuiteFixtures.snapshot().copy(channels = emptyList())
        val items = builtInIntegrationsFor(emptyChannels)
        assertEquals(listOf("GitHub", "Slack", "Discord", "Telegram"), items.map { it.title })
        assertEquals("Open Source Control", items[0].ctaLabel)
        assertEquals(SettingsRoute.SOURCE_CONTROL, items[0].route)
        assertTrue(items.drop(1).all { it.ctaLabel == "Open Channels" && it.route == SettingsRoute.CHANNELS })
        assertTrue(items.none { it.connected })

        val withSlack = emptyChannels.copy(
            channels = listOf(SettingsChannel(SettingsChannelPlatform.SLACK, connected = true, workspaceLabel = "Acme")),
        )
        val updated = builtInIntegrationsFor(withSlack)
        assertTrue(updated.first { it.id == "slack" }.connected)
        assertFalse(updated.first { it.id == "discord" }.connected)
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
        assertTrue(SettingsHubNodesLogic.updateHubBody("Demo Mac").contains("pair again with hub access"))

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
    fun diagnosticsThreadStreamRegistryDrivesDiagnosticsViewModel() = runTest(dispatcher) {
        SettingsThreadStreamDiagnosticsRegistry.record("thr_1", "Thread thr_1\n  status: live")
        SettingsThreadStreamDiagnosticsRegistry.record("thr_2", "Thread thr_2\n  status: live")

        val vm = SettingsDiagnosticsViewModel(
            crashes = null,
            streams = SettingsThreadStreamDiagnosticsRegistry,
            version = "2.0.0",
            build = "10",
        )
        vm.load()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.showsThreadStreams)
        assertTrue(vm.uiState.value.canCopyStreamReport)
        assertEquals(2, vm.uiState.value.streamLines.size)
        assertTrue(vm.uiState.value.streamLines.first().startsWith("Thread thr_2"))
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
    fun appearanceSupportsSelectBothAndHalfPointTerminalFontSize() = runTest(dispatcher) {
        val base = SettingsSuiteFixtures.snapshot().copy(dynamicColorAvailable = false)
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()

        val options = SettingsAppearanceModel.availableThemeOptions(false)
        val groveIndex = options.indexOfFirst { it.id == "grove" }
        assertTrue(groveIndex >= 0)

        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_BOTH_THEMES, groveIndex))
        vm.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF, 23)) // 11.5 pt
        advanceUntilIdle()

        val appearance = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.appearance
        assertEquals("grove", appearance.lightThemeId)
        assertEquals("grove", appearance.darkThemeId)
        assertEquals(11.5, appearance.terminalFontPt, 0.001)
    }

    @Test
    fun appearanceBoundThemeStoreProjectsDynamicColorAndSelectBothWithoutOffByOne() = runTest(dispatcher) {
        val prefsFlow = MutableStateFlow(AppPreferences())
        val themeStore = object : SettingsAppThemeStore {
            override val preferences: StateFlow<AppPreferences> = prefsFlow
            override val dynamicColorAvailable: Boolean = true
            override suspend fun setThemeMode(mode: AppThemeMode): CoreActionResult {
                prefsFlow.value = prefsFlow.value.copy(themeMode = mode)
                return CoreActionResult.Accepted
            }
            override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult {
                prefsFlow.value = prefsFlow.value.withThemeIdForAppearance(darkTheme, themeId)
                return CoreActionResult.Accepted
            }
        }
        val base = SettingsSuiteFixtures.snapshot().copy(dynamicColorAvailable = false)
        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base), appThemeStore = themeStore)
        vm.load()
        advanceUntilIdle()

        val projected = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.withAppTheme(vm.uiState.value.appTheme)
        assertTrue("withAppTheme must project dynamicColorAvailable=true from store", projected.dynamicColorAvailable)
        val options = SettingsAppearanceModel.availableThemeOptions(projected.dynamicColorAvailable)
        assertEquals(SettingsAppearanceModel.MATERIAL_YOU_ID, options[1].id)
        val groveIndex = options.indexOfFirst { it.id == "grove" }
        assertEquals(3, groveIndex)

        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_BOTH_THEMES, groveIndex))
        advanceUntilIdle()

        val updatedProjected = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.withAppTheme(vm.uiState.value.appTheme)
        assertEquals("grove", updatedProjected.appearance.lightThemeId)
        assertEquals("grove", updatedProjected.appearance.darkThemeId)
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

    @Test
    fun keyboardRouteRegisteredAndMutatesReturnKeyAndPromptSuggestions() = runTest(dispatcher) {
        assertEquals(GoatRouteName.SettingsKeyboard, SettingsSuiteRoutes.nameOf(SettingsRoute.KEYBOARD))
        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        assertTrue(registry.isRegistered(GoatRouteName.SettingsKeyboard))

        val base = SettingsSuiteFixtures.snapshot()
        val page = SettingsPages.build(SettingsRoute.KEYBOARD, base, SettingsPageUi())
        assertEquals(listOf("Return key", "Composer"), page.sections.map { it.title })

        val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService(base))
        vm.load()
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.KEYBOARD_RETURN_KEY, 1))
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS, false))
        advanceUntilIdle()
        val updated = (vm.uiState.value.loadState as SettingsSuiteLoadState.Loaded).snapshot.keyboard
        assertEquals(SettingsReturnKeyBehavior.INSERT_NEW_LINE, updated.returnKey)
        assertFalse(updated.promptSuggestions)
    }

    @Test
    fun microphoneSuppressesGpuBenchmarkOnCpuOnlyAndDoesNotDuplicateErrorFooter() {
        val model = SettingsVoiceModel(
            id = "whisper-small",
            name = "Whisper Small",
            description = "Fast",
            sizeBytes = 500_000_000L,
            installed = true,
            benchmark = SettingsVoiceBenchmark(cpuSeconds = 2.4, gpuSeconds = 0.6),
        )
        val cpuSubtitle = SettingsMicrophoneModel.modelSubtitle(model, acceleration = "cpu")
        assertTrue(cpuSubtitle.contains("CPU 2.4 s"))
        assertFalse("CPU-only acceleration must not report GPU benchmark", cpuSubtitle.contains("GPU"))

        val gpuSubtitle = SettingsMicrophoneModel.modelSubtitle(model, acceleration = "gpu:metal")
        assertTrue(gpuSubtitle.contains("GPU 0.6 s"))

        val errPage = SettingsPages.build(
            SettingsRoute.MICROPHONE,
            SettingsSuiteFixtures.snapshot(),
            SettingsPageUi(selectedVoiceEnvironmentId = "env-studio", voiceErrorMessage = "Could not load voice models."),
        )
        val voiceModelsSection = errPage.sections.first { it.title == SettingsMicrophoneModel.SECTION_VOICE_MODELS }
        assertNull("Voice error must not duplicate in section footer", voiceModelsSection.footer)
    }
}

package si.goat.mobile

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.core.AppPreferences
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsActionEffect
import si.goat.mobile.features.settingssuite.SettingsAppThemeStore
import si.goat.mobile.features.settingssuite.SettingsAppearanceModel
import si.goat.mobile.features.settingssuite.SettingsColorScheme
import si.goat.mobile.features.settingssuite.SettingsControl
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsRoute
import si.goat.mobile.features.settingssuite.SettingsScheduledTask
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsSuiteFixtures
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.SettingsTarget
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.settingssuite.resolveExternalTarget
import si.goat.mobile.features.settingssuite.scheduled
import si.goat.mobile.features.settingssuite.scheduledTaskTargets
import si.goat.mobile.features.settingssuite.settingsActions
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName

/** Parity pass 5 rows of lane 12F: N6-301, N6-302 and the Settings side of N6-105. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2Pass5Test {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    private class FakeThemeStore(initial: AppPreferences, override val dynamicColorAvailable: Boolean = true) : SettingsAppThemeStore {
        val prefs = MutableStateFlow(initial)
        val calls = mutableListOf<String>()
        var result: CoreActionResult = CoreActionResult.Accepted
        override val preferences: StateFlow<AppPreferences> = prefs
        override suspend fun setThemeMode(mode: AppThemeMode): CoreActionResult {
            calls += "mode:$mode"
            if (result == CoreActionResult.Accepted) prefs.value = prefs.value.copy(themeMode = mode)
            return result
        }
        override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult {
            calls += (if (darkTheme) "dark:" else "light:") + themeId
            if (result == CoreActionResult.Accepted) prefs.value = prefs.value.withThemeIdForAppearance(darkTheme, themeId)
            return result
        }
    }

    private class CountingService(private val delegate: SettingsSuiteService = PreviewSettingsSuiteService()) : SettingsSuiteService by delegate {
        val applied = mutableListOf<SettingsMutation>()
        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
            applied += mutation
            return delegate.apply(mutation)
        }
    }

    private fun choice(vm: SettingsSuiteViewModel, id: String): SettingsControl.Choice =
        vm.uiState.value.page(SettingsRoute.APPEARANCE)!!.sections.flatMap { it.controls }
            .filterIsInstance<SettingsControl.Choice>().single { it.id == id }

    @Test
    fun n6302AppearanceThemeControlsWriteTheAppPreferencesAndShowThem() = runTest(dispatcher) {
        val store = FakeThemeStore(AppPreferences())
        val service = CountingService()
        val vm = SettingsSuiteViewModel(service, appThemeStore = store)
        vm.load()
        advanceUntilIdle()

        val options = SettingsAppearanceModel.availableThemeOptions(dynamicColorAvailable = true)
        assertEquals(options.indexOfFirst { it.id == "goat-code" }, choice(vm, SettingsControlIds.APPEARANCE_DARK_THEME).selectedIndex)

        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_DARK_THEME, options.indexOfFirst { it.id == "ocean" }))
        advanceUntilIdle()
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_SCHEME, SettingsColorScheme.entries.indexOf(SettingsColorScheme.DARK)))
        advanceUntilIdle()
        assertEquals(listOf("dark:ocean", "mode:DARK"), store.calls)
        assertTrue("theme writes never reach the host snapshot", service.applied.isEmpty())
        // N8-507: Light and Dark are separate; picking Dark leaves Light on GOAT.
        assertEquals(options.indexOfFirst { it.id == "ocean" }, choice(vm, SettingsControlIds.APPEARANCE_DARK_THEME).selectedIndex)
        assertEquals(options.indexOfFirst { it.id == "goat-code" }, choice(vm, SettingsControlIds.APPEARANCE_LIGHT_THEME).selectedIndex)
        assertEquals("stock", store.prefs.value.activeThemeId(darkTheme = false))
        assertEquals("ocean", store.prefs.value.activeThemeId(darkTheme = true))
        assertEquals(SettingsColorScheme.entries.indexOf(SettingsColorScheme.DARK), choice(vm, SettingsControlIds.APPEARANCE_SCHEME).selectedIndex)

        // Material You on Light only; Dark keeps Ocean. GOAT writes the stock id for Light.
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_LIGHT_THEME, options.indexOfFirst { it.id == SettingsAppearanceModel.MATERIAL_YOU_ID }))
        advanceUntilIdle()
        assertEquals(options.indexOfFirst { it.id == SettingsAppearanceModel.MATERIAL_YOU_ID }, choice(vm, SettingsControlIds.APPEARANCE_LIGHT_THEME).selectedIndex)
        assertEquals(options.indexOfFirst { it.id == "ocean" }, choice(vm, SettingsControlIds.APPEARANCE_DARK_THEME).selectedIndex)
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_LIGHT_THEME, options.indexOfFirst { it.id == "goat-code" }))
        advanceUntilIdle()
        assertEquals(listOf("light:material-you", "light:stock"), store.calls.drop(2))
        assertEquals("ocean", store.prefs.value.activeThemeId(darkTheme = true))

        // Other Appearance controls still go to the service; a refused theme write shows its reason.
        vm.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_RENDER_MATH, false))
        advanceUntilIdle()
        assertEquals(1, service.applied.size)
        store.result = CoreActionResult.Unavailable("Theme preferences are not attached to this runtime yet.")
        vm.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_SCHEME, 0))
        advanceUntilIdle()
        assertEquals("Theme preferences are not attached to this runtime yet.", vm.uiState.value.actionErrorMessage)
    }

    @Test
    fun n6301TaskRowsOpenTheirEditorAndNewTaskNeedsAConnectedEnvironment() {
        val snapshot = SettingsSuiteFixtures.snapshot().copy(
            scheduledTasks = listOf(SettingsScheduledTask("task-1", "Nightly triage", "Every day at 9:00 AM", enabled = true)),
        )
        val row = scheduled(snapshot).sections.flatMap { it.controls }.single() as SettingsControl.Action
        assertEquals("Nightly triage", row.label)
        assertEquals(SettingsTarget.ScheduledTaskEdit("task-1"), resolveExternalTarget(row.effect as SettingsActionEffect.External))

        assertTrue(scheduledTaskTargets(snapshot, SettingsScope()).isNotEmpty())
        val offline = snapshot.copy(environments = snapshot.environments.map { it.copy(connected = false) })
        assertTrue(scheduledTaskTargets(offline, SettingsScope()).isEmpty())

        val registry = GoatDestinationRegistry().apply { registerSettingsSuite(PreviewGoatCoreClient()) }
        val actions = settingsActions(GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})) {}
        assertTrue(actions.canOpen(SettingsTarget.ScheduledTaskNew))
        assertTrue(actions.canOpen(SettingsTarget.ScheduledTaskEdit("task-1")))
    }

    @Test
    fun n6105UsageOpensAboveTheSettingsList() {
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerSettingsSuite(client)
            registerUsageDestinations(client)
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        assertTrue(navigator.openSettings(GoatRoute.settingsPageRoute(GoatRouteName.SettingsUsage)!!))
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.SettingsUsage), navigator.stack.map { it.route.name })
    }
}

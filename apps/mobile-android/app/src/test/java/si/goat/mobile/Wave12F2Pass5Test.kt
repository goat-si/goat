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
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.pages.SettingsAppThemeStore
import si.goat.mobile.features.settings.pages.SettingsAppearanceModel
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.pages.SettingsControl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel

/** Theme choices are saved in the app and never sent to a computer (N6-302). */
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
}

package si.goat.mobile.features.settingssuite

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * What the Settings view model follows besides the host snapshot: the app's theme preferences and the app locale.
 */
internal fun observeSettingsSources(
    scope: CoroutineScope,
    state: MutableStateFlow<SettingsSuiteUiState>,
    themeStore: SettingsAppThemeStore?,
    localeStore: SettingsAppLocaleStore?,
) {
    themeStore?.let { store ->
        scope.launch {
            store.preferences.collect { prefs ->
                state.update { it.copy(appTheme = SettingsAppTheme(prefs, store.dynamicColorAvailable)) }
            }
        }
    }
    localeStore?.let { store ->
        scope.launch { store.locale.collect { locale -> state.update { it.copy(appLocale = locale) } } }
    }
}

/**
 * Stores the scope as it applies to the snapshot now. A snapshot without the selected project clears the stored
 * choice, so the project does not come back if it appears again later (review fix-forward after N9-305).
 * The machine selection is kept as chosen, an empty set included.
 */
internal fun SettingsSuiteUiState.withReconciledScope(): SettingsSuiteUiState =
    effectiveScope.let { if (it == scope) this else copy(scope = it) }

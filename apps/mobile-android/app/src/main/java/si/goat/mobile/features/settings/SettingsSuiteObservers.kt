package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.i18n.SettingsAppLocaleStore
import si.goat.mobile.features.settings.pages.SettingsAppTheme
import si.goat.mobile.features.settings.pages.SettingsAppThemeStore
import si.goat.mobile.features.settings.notifications.SettingsLockScreenPreviewStore

/**
 * What the Settings view model follows besides the host snapshot: the app's theme preferences, the app locale and the
 * lock-screen preview preference when its store reports changes (pass-14 N15-303).
 */
internal fun observeSettingsSources(
    scope: CoroutineScope,
    state: MutableStateFlow<SettingsSuiteUiState>,
    themeStore: SettingsAppThemeStore?,
    localeStore: SettingsAppLocaleStore?,
    lockScreenStore: SettingsLockScreenPreviewStore,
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
    lockScreenStore.updates?.let { updates ->
        scope.launch { updates.collect { mode -> state.update { it.copy(lockScreenPreview = mode) } } }
    }
}

/**
 * Stores the scope as it applies to the snapshot now. A snapshot without the selected project clears the stored
 * choice, so the project does not come back if it appears again later (review fix-forward after N9-305).
 * The machine selection is kept as chosen, an empty set included.
 */
internal fun SettingsSuiteUiState.withReconciledScope(): SettingsSuiteUiState =
    effectiveScope.let { if (it == scope) this else copy(scope = it) }

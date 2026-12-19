package si.goat.mobile.features.settingssuite

import android.os.Build
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.AppPreferences
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient

/**
 * The app's own theme preferences (AppPreferences), which MainActivity themes the running app from. RN keeps
 * appearance on the device and applies it at once (AppearancePreferencesProvider.tsx:137-151); the Settings
 * Appearance page reads and writes these instead of the host snapshot (pass-5 N6-302).
 *
 * AppPreferences holds one theme id for both appearances, so Themes (Light) and Themes (Dark) both write it and
 * show it; separate light and dark ids need the AppPreferences fields named in N6-105 (lane A13 hook).
 */
interface SettingsAppThemeStore {
    val preferences: StateFlow<AppPreferences>
    val dynamicColorAvailable: Boolean
    suspend fun setThemeMode(mode: AppThemeMode): CoreActionResult
    suspend fun setThemeId(themeId: String): CoreActionResult
    suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult
}

/** The theme store of a core client; Material You needs Android 12 (AppPreferences.isMaterialYouActive). */
fun GoatCoreClient.settingsAppThemeStore(sdkInt: Int = Build.VERSION.SDK_INT): SettingsAppThemeStore {
    val client = this
    return object : SettingsAppThemeStore {
        override val preferences: StateFlow<AppPreferences> = client.preferences
        override val dynamicColorAvailable: Boolean = sdkInt >= 31
        override suspend fun setThemeMode(mode: AppThemeMode) = client.updateAppTheme(mode)
        override suspend fun setThemeId(themeId: String) = client.setThemeId(themeId)
        override suspend fun setDynamicColorEnabled(enabled: Boolean) = client.setDynamicColorEnabled(enabled)
    }
}

/** What the Appearance page shows from the app: its theme preferences and whether Material You is offered. */
data class SettingsAppTheme(val preferences: AppPreferences, val dynamicColorAvailable: Boolean)

/** One write to the app's theme preferences. */
sealed interface SettingsAppThemeWrite {
    data class Mode(val mode: AppThemeMode) : SettingsAppThemeWrite
    data class Theme(val themeId: String) : SettingsAppThemeWrite
}

/** The app theme write a Settings mutation stands for, or null when the mutation is not a theme control. */
internal fun appThemeWriteFor(mutation: SettingsMutation, dynamicColorAvailable: Boolean): SettingsAppThemeWrite? {
    if (mutation !is SettingsMutation.Choose) return null
    return when (mutation.id) {
        SettingsControlIds.APPEARANCE_SCHEME -> SettingsColorScheme.entries.getOrNull(mutation.index)?.let {
            SettingsAppThemeWrite.Mode(
                when (it) {
                    SettingsColorScheme.SYSTEM -> AppThemeMode.SYSTEM
                    SettingsColorScheme.LIGHT -> AppThemeMode.LIGHT
                    SettingsColorScheme.DARK -> AppThemeMode.DARK
                },
            )
        }
        SettingsControlIds.APPEARANCE_LIGHT_THEME, SettingsControlIds.APPEARANCE_DARK_THEME ->
            SettingsAppearanceModel.availableThemeOptions(dynamicColorAvailable).getOrNull(mutation.index)?.let {
                SettingsAppThemeWrite.Theme(AppPreferences.normalizeThemeId(it.id))
            }
        else -> null
    }
}

/** Runs [write] against [store]; the error to show, or null when the app accepted it. */
internal suspend fun runAppThemeWrite(store: SettingsAppThemeStore, write: SettingsAppThemeWrite): String? {
    val results = when (write) {
        is SettingsAppThemeWrite.Mode -> listOf(store.setThemeMode(write.mode))
        is SettingsAppThemeWrite.Theme -> buildList {
            add(store.setThemeId(write.themeId))
            // The older Material You switch also turns system colors on; another theme turns it off.
            if (write.themeId != AppPreferences.MATERIAL_YOU_THEME_ID && store.preferences.value.dynamicColorEnabled) {
                add(store.setDynamicColorEnabled(false))
            }
        }
    }
    return results.firstNotNullOfOrNull {
        when (it) {
            CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
            is CoreActionResult.Unavailable -> it.reason
            is CoreActionResult.Rejected -> it.message
        }
    }
}

/** The snapshot with the theme controls showing what the app uses. */
internal fun SettingsSuiteSnapshot.withAppTheme(app: SettingsAppTheme?): SettingsSuiteSnapshot {
    if (app == null) return this
    val prefs = app.preferences
    val materialYou = app.dynamicColorAvailable &&
        (prefs.themeId == AppPreferences.MATERIAL_YOU_THEME_ID || prefs.dynamicColorEnabled)
    val themeId = when {
        materialYou -> SettingsAppearanceModel.MATERIAL_YOU_ID
        prefs.themeId == AppPreferences.DEFAULT_THEME_ID -> SettingsThemePalette.GOAT.id
        else -> SettingsThemePalette.entries.firstOrNull { it.id == prefs.themeId }?.id ?: SettingsThemePalette.GOAT.id
    }
    val scheme = when (prefs.themeMode) {
        AppThemeMode.SYSTEM -> SettingsColorScheme.SYSTEM
        AppThemeMode.LIGHT -> SettingsColorScheme.LIGHT
        AppThemeMode.DARK -> SettingsColorScheme.DARK
    }
    return copy(
        dynamicColorAvailable = app.dynamicColorAvailable,
        appearance = appearance.copy(
            colorScheme = scheme,
            lightThemeId = themeId,
            darkThemeId = themeId,
            palette = SettingsThemePalette.entries.firstOrNull { it.id == themeId } ?: appearance.palette,
            useMaterialYou = materialYou,
        ),
    )
}

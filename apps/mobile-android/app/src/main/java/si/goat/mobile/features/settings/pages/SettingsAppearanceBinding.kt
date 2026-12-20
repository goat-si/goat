package si.goat.mobile.features.settings.pages

import android.os.Build
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsThemePalette

/**
 * The app's own theme preferences (AppPreferences), which MainActivity themes the running app from. RN keeps
 * appearance on the device and applies it at once (AppearancePreferencesProvider.tsx:137-151); the Settings
 * Appearance page reads and writes these instead of the host snapshot (pass-5 N6-302).
 *
 * Themes (Light) and Themes (Dark) read AppPreferences.activeThemeId(false/true) and write each appearance's id
 * with setThemeIdForAppearance, so picking one never overwrites the other (pass-7 N8-507, lane A13's #6646).
 */
interface SettingsAppThemeStore {
    val preferences: StateFlow<AppPreferences>
    val dynamicColorAvailable: Boolean
    suspend fun setThemeMode(mode: AppThemeMode): CoreActionResult
    suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult
}

/** The theme store of a core client; Material You needs Android 12 (AppPreferences.isMaterialYouActive). */
fun GoatCoreClient.settingsAppThemeStore(sdkInt: Int = Build.VERSION.SDK_INT): SettingsAppThemeStore {
    val client = this
    return object : SettingsAppThemeStore {
        override val preferences: StateFlow<AppPreferences> = client.preferences
        override val dynamicColorAvailable: Boolean = sdkInt >= 31
        override suspend fun setThemeMode(mode: AppThemeMode) = client.updateAppTheme(mode)
        override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) =
            client.setThemeIdForAppearance(darkTheme, themeId)
    }
}

/** What the Appearance page shows from the app: its theme preferences and whether Material You is offered. */
data class SettingsAppTheme(val preferences: AppPreferences, val dynamicColorAvailable: Boolean)

/** One write to the app's theme preferences. */
sealed interface SettingsAppThemeWrite {
    data class Mode(val mode: AppThemeMode) : SettingsAppThemeWrite
    data class Theme(val darkTheme: Boolean, val themeId: String) : SettingsAppThemeWrite
    data class BothThemes(val themeId: String) : SettingsAppThemeWrite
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
                SettingsAppThemeWrite.Theme(
                    darkTheme = mutation.id == SettingsControlIds.APPEARANCE_DARK_THEME,
                    themeId = AppPreferences.normalizeThemeId(it.id),
                )
            }
        SettingsControlIds.APPEARANCE_BOTH_THEMES ->
            SettingsAppearanceModel.availableThemeOptions(dynamicColorAvailable).getOrNull(mutation.index)?.let {
                SettingsAppThemeWrite.BothThemes(themeId = AppPreferences.normalizeThemeId(it.id))
            }
        else -> null
    }
}

/** Runs [write] against [store]; the error to show, or null when the app accepted it. */
internal suspend fun runAppThemeWrite(store: SettingsAppThemeStore, write: SettingsAppThemeWrite): String? {
    val results = when (write) {
        is SettingsAppThemeWrite.Mode -> listOf(store.setThemeMode(write.mode))
        // AppPreferences.withThemeIdForAppearance keeps the other appearance and settles Material You itself.
        is SettingsAppThemeWrite.Theme -> listOf(store.setThemeIdForAppearance(write.darkTheme, write.themeId))
        is SettingsAppThemeWrite.BothThemes -> listOf(
            store.setThemeIdForAppearance(false, write.themeId),
            store.setThemeIdForAppearance(true, write.themeId),
        )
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
    val sdk = if (app.dynamicColorAvailable) 31 else 0
    fun shown(darkTheme: Boolean): String {
        if (prefs.isMaterialYouActive(darkTheme, sdk)) return SettingsAppearanceModel.MATERIAL_YOU_ID
        val id = prefs.activeThemeId(darkTheme)
        if (id == AppPreferences.DEFAULT_THEME_ID) return SettingsThemePalette.GOAT.id
        return SettingsThemePalette.entries.firstOrNull { it.id == id }?.id ?: SettingsThemePalette.GOAT.id
    }
    val lightThemeId = shown(darkTheme = false)
    val darkThemeId = shown(darkTheme = true)
    val scheme = when (prefs.themeMode) {
        AppThemeMode.SYSTEM -> SettingsColorScheme.SYSTEM
        AppThemeMode.LIGHT -> SettingsColorScheme.LIGHT
        AppThemeMode.DARK -> SettingsColorScheme.DARK
    }
    return copy(
        dynamicColorAvailable = app.dynamicColorAvailable,
        appearance = appearance.copy(
            colorScheme = scheme,
            lightThemeId = lightThemeId,
            darkThemeId = darkThemeId,
            palette = SettingsThemePalette.entries.firstOrNull { it.id == lightThemeId } ?: appearance.palette,
            useMaterialYou = lightThemeId == SettingsAppearanceModel.MATERIAL_YOU_ID ||
                darkThemeId == SettingsAppearanceModel.MATERIAL_YOU_ID,
        ),
    )
}

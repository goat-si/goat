package si.goat.mobile.core

import android.content.Context
import android.content.SharedPreferences
import android.content.res.Configuration

/**
 * Local durable store for [AppPreferences] so appearance and privacy settings survive process
 * restarts even before the Rust runtime (`M3-INT`) is linked.
 */
interface AppPreferencesStore {
    fun load(): AppPreferences
    fun save(preferences: AppPreferences)
    fun isSystemDarkTheme(): Boolean = false
}

/**
 * [SharedPreferences]-backed [AppPreferencesStore] scoped to app-private storage.
 */
class SharedPreferencesAppPreferencesStore(
    context: Context,
    prefsName: String = PREFS_NAME,
) : AppPreferencesStore {
    private val appContext: Context = context.applicationContext
    private val prefs: SharedPreferences =
        appContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)

    override fun isSystemDarkTheme(): Boolean =
        (appContext.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES

    override fun load(): AppPreferences {
        val mode = prefs.getString(KEY_THEME_MODE, null)
            ?.let { raw -> AppThemeMode.entries.firstOrNull { it.name == raw } }
            ?: AppThemeMode.SYSTEM

        val legacyThemeId = AppPreferences.normalizeThemeId(prefs.getString(KEY_THEME_ID, null))
        val lightThemeId = prefs.getString(KEY_LIGHT_THEME_ID, null)
            ?.let(AppPreferences::normalizeThemeId)
            ?: legacyThemeId
        val darkThemeId = prefs.getString(KEY_DARK_THEME_ID, null)
            ?.let(AppPreferences::normalizeThemeId)
            ?: legacyThemeId

        val dynamicColor = prefs.getBoolean(
            KEY_DYNAMIC_COLOR,
            lightThemeId == AppPreferences.MATERIAL_YOU_THEME_ID &&
                darkThemeId == AppPreferences.MATERIAL_YOU_THEME_ID,
        )

        val privacy = prefs.getString(KEY_NOTIFICATION_PRIVACY, null)
            ?.let { raw ->
                NotificationPrivacyMode.entries.firstOrNull { it.name == raw || it.wireName == raw }
            }
            ?: NotificationPrivacyMode.SAFE_GENERIC

        return AppPreferences(
            themeMode = mode,
            themeId = legacyThemeId,
            lightThemeId = lightThemeId,
            darkThemeId = darkThemeId,
            dynamicColorEnabled = dynamicColor,
            notificationPrivacy = privacy,
        )
    }

    override fun save(preferences: AppPreferences) {
        prefs.edit()
            .putString(KEY_THEME_MODE, preferences.themeMode.name)
            .putString(KEY_THEME_ID, AppPreferences.normalizeThemeId(preferences.themeId))
            .putString(KEY_LIGHT_THEME_ID, AppPreferences.normalizeThemeId(preferences.lightThemeId))
            .putString(KEY_DARK_THEME_ID, AppPreferences.normalizeThemeId(preferences.darkThemeId))
            .putBoolean(KEY_DYNAMIC_COLOR, preferences.dynamicColorEnabled)
            .putString(KEY_NOTIFICATION_PRIVACY, preferences.notificationPrivacy.wireName)
            .apply()
    }

    fun clear() {
        prefs.edit().clear().apply()
    }

    companion object {
        const val PREFS_NAME = "si.goat.mobile.app_preferences"
        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_THEME_ID = "theme_id"
        private const val KEY_LIGHT_THEME_ID = "light_theme_id"
        private const val KEY_DARK_THEME_ID = "dark_theme_id"
        private const val KEY_DYNAMIC_COLOR = "dynamic_color_enabled"
        private const val KEY_NOTIFICATION_PRIVACY = "notification_privacy"
    }
}

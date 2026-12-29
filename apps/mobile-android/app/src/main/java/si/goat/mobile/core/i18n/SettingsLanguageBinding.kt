package si.goat.mobile.core.i18n

import android.app.LocaleManager
import android.content.Context
import android.content.SharedPreferences
import android.content.res.Configuration
import android.os.Build
import android.os.LocaleList
import androidx.annotation.RequiresApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.Locale
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.pages.language

/**
 * Per-app locale store for this device. RN keeps the language choice as a device preference applied
 * immediately (`apps/mobile/src/features/settings/SettingsLanguageRouteScreen.tsx:18,43`); the Settings
 * Language page and Settings hub read and write this store instead of the host snapshot (N8-205).
 */
interface SettingsAppLocaleStore {
    val locale: StateFlow<SettingsLocale>

    /** Applies [locale] on this device (clearing to system default for [SettingsLocale.SYSTEM]); null on success, error text on failure. */
    fun setLocale(locale: SettingsLocale): String?
}

/**
 * Android per-app locale store without AppCompat:
 * - On Android 13+ (API 33+, [Build.VERSION_CODES.TIRAMISU]), reads and writes
 *   [android.app.LocaleManager.getApplicationLocales] / [android.app.LocaleManager.setApplicationLocales].
 *   Picking [SettingsLocale.SYSTEM] sets [LocaleList.getEmptyLocaleList] to clear the per-app override.
 * - Below API 33, `LocaleManager` does not exist and this app has no AppCompat dependency. The picked
 *   locale code is persisted in [SharedPreferences] ([PREFS_NAME] / [KEY_LOCALE]) so Settings reflects the
 *   choice across restarts, while the running process locale stays unchanged.
 *
 * **Hook for lane A1 (below API 33):** to apply the stored locale below Android 13, override
 * `MainActivity.attachBaseContext(newBase)` to read [readStoredLocaleCode] and wrap `newBase` via
 * `Configuration.setLocale(Locale.forLanguageTag(code))` + `newBase.createConfigurationContext(config)`,
 * and recreate the activity when the preference changes.
 */
class AndroidSettingsAppLocaleStore(
    context: Context,
    private val prefs: SharedPreferences = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE),
    private val sdkInt: Int = Build.VERSION.SDK_INT,
    onLegacyLocaleChanged: ((SettingsLocale) -> Unit)? = null,
) : SettingsAppLocaleStore {
    private val appContext = context.applicationContext
    private val state = MutableStateFlow(readCurrent())
    @Volatile private var legacyLocaleListener: ((SettingsLocale) -> Unit)? = onLegacyLocaleChanged
    override val locale: StateFlow<SettingsLocale> = state.asStateFlow()

    fun setLegacyLocaleChangedListener(listener: ((SettingsLocale) -> Unit)?) {
        legacyLocaleListener = listener
    }

    override fun setLocale(locale: SettingsLocale): String? {
        if (sdkInt >= Build.VERSION_CODES.TIRAMISU) {
            val error = writePlatformLocale(appContext, locale)
            if (error != null) return error
            state.value = locale
            return null
        }
        val previous = state.value
        writeStoredLocale(prefs, locale)
        state.value = locale
        if (previous != locale) {
            legacyLocaleListener?.invoke(locale)
        }
        return null
    }

    private fun readCurrent(): SettingsLocale = if (sdkInt >= Build.VERSION_CODES.TIRAMISU) {
        readPlatformLocale(appContext)
    } else {
        resolveSettingsLocale(prefs.getString(KEY_LOCALE, null))
    }

    companion object {
        const val PREFS_NAME = "goat_settings_app_locale"
        const val KEY_LOCALE = "app_locale"
        private const val LANGUAGE_SERVICE_AWAY = "Language service is unavailable on this device."

        /** Hook for `MainActivity.attachBaseContext` below API 33: returns the saved BCP-47 tag or null for system default. */
        fun readStoredLocaleCode(context: Context): String? =
            context.applicationContext
                .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .getString(KEY_LOCALE, null)
                ?.takeIf { it.isNotBlank() }

        /**
         * Wraps [base] in a localized [Context] when a shipping locale tag is stored (or passed via
         * [overrideCode]), leaving [base] untouched when system default is active or the tag is unknown.
         */
        fun wrapLocaleContext(
            base: Context,
            overrideCode: String? = readStoredLocaleCode(base),
        ): Context {
            val resolved = resolveSettingsLocale(overrideCode)
            if (resolved == SettingsLocale.SYSTEM) return base
            val targetLocale = Locale.forLanguageTag(resolved.code)
            val config = Configuration(base.resources.configuration)
            config.setLocale(targetLocale)
            config.setLayoutDirection(targetLocale)
            return base.createConfigurationContext(config)
        }

        @RequiresApi(Build.VERSION_CODES.TIRAMISU)
        private fun readPlatformLocale(context: Context): SettingsLocale {
            // The language service runs in another process and can be away.
            val locales = runCatching { context.getSystemService(LocaleManager::class.java)?.applicationLocales }.getOrNull() ?: return SettingsLocale.SYSTEM
            if (locales.isEmpty) return SettingsLocale.SYSTEM
            return resolveSettingsLocale(locales[0]?.toLanguageTag())
        }

        @RequiresApi(Build.VERSION_CODES.TIRAMISU)
        private fun writePlatformLocale(context: Context, locale: SettingsLocale): String? {
            val manager = context.getSystemService(LocaleManager::class.java)
                ?: return LANGUAGE_SERVICE_AWAY
            val chosen = if (locale == SettingsLocale.SYSTEM) LocaleList.getEmptyLocaleList() else LocaleList.forLanguageTags(locale.code)
            return if (runCatching { manager.applicationLocales = chosen }.isSuccess) null else LANGUAGE_SERVICE_AWAY
        }

        private fun writeStoredLocale(prefs: SharedPreferences, locale: SettingsLocale) {
            val editor = prefs.edit()
            if (locale == SettingsLocale.SYSTEM) {
                editor.remove(KEY_LOCALE)
            } else {
                editor.putString(KEY_LOCALE, locale.code)
            }
            editor.apply()
        }
    }
}

/** Resolves a BCP-47 language tag (or `"system"` / blank) to the matching [SettingsLocale]. */
internal fun resolveSettingsLocale(tag: String?): SettingsLocale {
    val normalized = tag?.trim()?.replace('_', '-') ?: return SettingsLocale.SYSTEM
    if (normalized.isEmpty() || normalized.equals(SettingsLocale.SYSTEM.code, ignoreCase = true)) {
        return SettingsLocale.SYSTEM
    }
    SettingsLocale.SHIPPING.firstOrNull { it.code.equals(normalized, ignoreCase = true) }?.let { return it }
    val language = normalized.substringBefore('-')
    return SettingsLocale.SHIPPING.firstOrNull {
        it.code.substringBefore('-').equals(language, ignoreCase = true)
    } ?: SettingsLocale.SYSTEM
}

/** The app locale write a Settings mutation stands for, or null when the mutation is not the Language control. */
internal fun appLocaleWriteFor(mutation: SettingsMutation): SettingsLocale? {
    if (mutation !is SettingsMutation.Choose || mutation.id != SettingsControlIds.LANGUAGE_LOCALE) return null
    return SettingsLocale.entries.getOrNull(mutation.index)
}

/** The snapshot with the Language control showing what this device uses. */
internal fun SettingsSuiteSnapshot.withAppLocale(appLocale: SettingsLocale?): SettingsSuiteSnapshot =
    if (appLocale == null) this else copy(locale = appLocale)

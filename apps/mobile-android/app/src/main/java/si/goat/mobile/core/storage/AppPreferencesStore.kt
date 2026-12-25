package si.goat.mobile.core.storage

import android.content.Context
import android.content.SharedPreferences
import android.content.res.Configuration
import android.os.Looper
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.models.GoatCoreLog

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
 *
 * Lazily opens [SharedPreferences] so construction never performs disk I/O on the main thread.
 * When [deferMainThreadDiskRead] is true (production cold start), calling [load] on the main
 * thread before [preloadAsync] completes returns defaults immediately instead of blocking Frame 0,
 * while [preferencesFlow] emits the disk-backed preferences once off-main-thread loading finishes.
 */
class SharedPreferencesAppPreferencesStore(
    context: Context,
    prefsName: String = PREFS_NAME,
    private val deferMainThreadDiskRead: Boolean = false,
) : AppPreferencesStore {
    private val appContext: Context = context.applicationContext
    private val prefs: SharedPreferences by lazy {
        appContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
    }
    private val cacheLock = Any()
    private val writeGeneration = AtomicLong(0L)
    private val preloadStarted = AtomicBoolean(false)

    @Volatile
    private var cached: AppPreferences? = null

    private val _preferencesFlow = MutableStateFlow<AppPreferences?>(null)
    val preferencesFlow: StateFlow<AppPreferences?> = _preferencesFlow.asStateFlow()

    private val _previewNotice = MutableStateFlow(false)
    private val _hidesByOldDefault = MutableStateFlow(false)
    /** Alerts still hide their content as older versions did. Saving the full preview ends it and asks for the notice. */
    val hidesByOldDefault: StateFlow<Boolean> = _hidesByOldDefault.asStateFlow()

    /** The person has not yet been told that alerts now show their content. */
    val previewNotice: StateFlow<Boolean> = _previewNotice.asStateFlow()

    override fun isSystemDarkTheme(): Boolean =
        (appContext.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES

    fun preloadAsync(
        scope: CoroutineScope,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
    ) {
        if (cached != null) return
        if (!preloadStarted.compareAndSet(false, true)) return
        scope.launch(dispatcher) {
            // A warm-up only: load() reads the file itself when this could not run.
            runCatching { readFromDiskAndCache() }
                .onFailure { GoatCoreLog.w("App preferences preload skipped: ${it.javaClass.simpleName}") }
        }
    }

    override fun load(): AppPreferences {
        cached?.let { return it }
        if (deferMainThreadDiskRead && isMainThread()) {
            return AppPreferences()
        }
        return readFromDiskAndCache()
    }

    private fun readFromDiskAndCache(): AppPreferences {
        cached?.let { return it }
        val startGen = writeGeneration.get()
        val loaded = readFromPrefs()
        synchronized(cacheLock) {
            val currentCached = cached
            if (currentCached != null || writeGeneration.get() != startGen) {
                return currentCached ?: loaded
            }
            cached = loaded
            _preferencesFlow.value = loaded
            return loaded
        }
    }

    private fun readFromPrefs(): AppPreferences {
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

        val privacy = readPrivacy()

        return AppPreferences(
            themeMode = mode,
            themeId = legacyThemeId,
            lightThemeId = lightThemeId,
            darkThemeId = darkThemeId,
            dynamicColorEnabled = dynamicColor,
            notificationPrivacy = privacy,
        )
    }

    /**
     * Alerts show their content from this version on. Older ones saved "hidden" with every setting, so a choice cannot be
     * told from the old default. A phone that had the app keeps hiding until the app is opened and can say so: a push can
     * start the app too, and nothing changes then.
     */
    private fun readPrivacy(): NotificationPrivacyMode {
        val stored = prefs.getString(KEY_NOTIFICATION_PRIVACY, null)
        if (prefs.getBoolean(KEY_CONTENT_SHOWN, false)) {
            _previewNotice.value = prefs.getBoolean(KEY_PREVIEW_NOTICE, false)
        } else if (stored in OLD_HIDDEN || (stored == null && isUpdatedInstall())) {
            _hidesByOldDefault.value = true
            return NotificationPrivacyMode.SAFE_GENERIC
        } else {
            prefs.edit().putBoolean(KEY_CONTENT_SHOWN, true).apply()
        }
        return NotificationPrivacyMode.fromStored(stored)
    }

    private fun isUpdatedInstall(): Boolean = runCatching {
        appContext.packageManager.getPackageInfo(appContext.packageName, 0).let { it.lastUpdateTime > it.firstInstallTime }
    }.getOrDefault(false)

    fun previewNoticeAnswered() {
        _previewNotice.value = false
        prefs.edit().putBoolean(KEY_PREVIEW_NOTICE, false).apply()
    }

    override fun save(preferences: AppPreferences) {
        synchronized(cacheLock) {
            writeGeneration.incrementAndGet()
            cached = preferences
            _preferencesFlow.value = preferences
        }
        val moved = _hidesByOldDefault.value && preferences.notificationPrivacy == NotificationPrivacyMode.FULL
        prefs.edit()
            .putString(KEY_THEME_MODE, preferences.themeMode.name)
            .putString(KEY_THEME_ID, AppPreferences.normalizeThemeId(preferences.themeId))
            .putString(KEY_LIGHT_THEME_ID, AppPreferences.normalizeThemeId(preferences.lightThemeId))
            .putString(KEY_DARK_THEME_ID, AppPreferences.normalizeThemeId(preferences.darkThemeId))
            .putBoolean(KEY_DYNAMIC_COLOR, preferences.dynamicColorEnabled)
            .putString(KEY_NOTIFICATION_PRIVACY, preferences.notificationPrivacy.wireName)
            .apply { if (moved) putBoolean(KEY_CONTENT_SHOWN, true).putBoolean(KEY_PREVIEW_NOTICE, true) }
            .apply()
        if (moved) {
            _hidesByOldDefault.value = false
            _previewNotice.value = true
        }
    }

    fun clear() {
        synchronized(cacheLock) {
            writeGeneration.incrementAndGet()
            cached = null
            _preferencesFlow.value = null
            preloadStarted.set(false)
        }
        prefs.edit().clear().apply()
    }

    private fun isMainThread(): Boolean =
        runCatching { Looper.myLooper() == Looper.getMainLooper() }.getOrDefault(false)

    companion object {
        const val PREFS_NAME = "si.goat.mobile.app_preferences"
        private const val KEY_THEME_MODE = "theme_mode"
        private const val KEY_THEME_ID = "theme_id"
        private const val KEY_LIGHT_THEME_ID = "light_theme_id"
        private const val KEY_DARK_THEME_ID = "dark_theme_id"
        private const val KEY_DYNAMIC_COLOR = "dynamic_color_enabled"
        private const val KEY_NOTIFICATION_PRIVACY = "notification_privacy"
        private const val KEY_CONTENT_SHOWN = "notification_content_shown"
        private const val KEY_PREVIEW_NOTICE = "notification_preview_notice"
        private val OLD_HIDDEN = setOf("safe_generic", "thread_title_only", "full_preview")
    }
}

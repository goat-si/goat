package si.goat.mobile.features.threads.list

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.pages.SettingsControlIds

/** The switches in Settings that change what the thread list shows on this phone. */
internal data class ThreadListSettings(
    /** Settings > Threads > Working section (RN `workingShelfEnabled`, SettingsThreadsRouteScreen.tsx:265-275). */
    val workingSection: Boolean = true,
    /** Settings > Threads and Settings > GOAT Bot > Show GOAT Bot threads (RN `goatBotThreadVisibility.ts:17-26`). */
    val showGoatBotThreads: Boolean = false,
)

/** What the two pages with "Show GOAT Bot threads" have saved, null while a page has saved nothing, and what the list made of it. */
internal data class BotThreadsSwitch(val threadsPage: Boolean?, val botPage: Boolean?, val shown: Boolean) {
    companion object {
        /** Each page saves the switch under its own id. When they differ, the one that changed since [before] decides. */
        fun resolve(threadsPage: Boolean?, botPage: Boolean?, before: BotThreadsSwitch?): BotThreadsSwitch {
            val shown = when {
                threadsPage == null || botPage == null || threadsPage == botPage -> threadsPage ?: botPage ?: false
                before == null || threadsPage != before.threadsPage -> threadsPage
                botPage != before.botPage -> botPage
                else -> before.shown
            }
            return BotThreadsSwitch(threadsPage, botPage, shown)
        }
    }
}

/** Reads [ThreadListSettings] where Settings saves them, and again whenever the person changes one. */
internal object ThreadListSettingsStore {
    private const val BOT_SWITCH_KEY = "goat.threads.botThreadsSwitch.v1"

    private val lock = Any()
    private var preferences: SharedPreferences? = null
    private val _settings = MutableStateFlow(ThreadListSettings())
    val settings: StateFlow<ThreadListSettings> = _settings.asStateFlow()

    // Android keeps only a weak reference to a preference listener, so this object holds it.
    private var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null

    fun attach(context: Context) = synchronized(lock) {
        val app = context.applicationContext
        val prefs = app.getSharedPreferences(SettingsLocalPrefsStore.PREFS_NAME, Context.MODE_PRIVATE)
        if (preferences === prefs) return@synchronized
        preferences?.unregisterOnSharedPreferenceChangeListener(listener)
        preferences = prefs
        listener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> _settings.value = read(app) }
            .also(prefs::registerOnSharedPreferenceChangeListener)
        _settings.value = read(app)
    }

    private fun read(context: Context): ThreadListSettings {
        val (toggles, _, _) = SettingsLocalPrefsStore { context }.snapshot()
        val stored = context.getSharedPreferences(ThreadsFilterStore.PREFS_NAME, Context.MODE_PRIVATE)
        val before = decode(stored.getString(BOT_SWITCH_KEY, null))
        val botThreads = BotThreadsSwitch.resolve(
            threadsPage = toggles[SettingsControlIds.THREAD_SHOW_GOAT_BOT],
            botPage = toggles[SettingsControlIds.GOAT_BOT_SHOW_THREADS],
            before = before,
        )
        // Kept over a restart, because two saved values do not say which one is newer.
        if (botThreads != before) stored.edit().putString(BOT_SWITCH_KEY, encode(botThreads)).apply()
        return ThreadListSettings(
            workingSection = toggles[SettingsControlIds.THREAD_WORKING_SECTION] ?: true,
            showGoatBotThreads = botThreads.shown,
        )
    }

    private fun encode(value: BotThreadsSwitch): String =
        JSONObject().putOpt("threadsPage", value.threadsPage).putOpt("botPage", value.botPage).put("shown", value.shown).toString()

    private fun decode(raw: String?): BotThreadsSwitch? {
        val stored = raw?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
        return BotThreadsSwitch(stored.opt("threadsPage") as? Boolean, stored.opt("botPage") as? Boolean, stored.optBoolean("shown"))
    }
}

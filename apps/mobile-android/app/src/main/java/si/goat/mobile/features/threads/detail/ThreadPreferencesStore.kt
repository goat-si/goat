package si.goat.mobile.features.threads.detail

import java.util.Collections
import java.util.WeakHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior

/** The saved settings a thread screen reads: Follow-ups, Tool calls and the Return key. */
data class ThreadPreferences(
    val followUp: ComposerDispatchMode = ComposerDispatchMode.STEER,
    val toolCalls: SettingsToolCallVisibility = SettingsToolCallVisibility.SHOW_ALL,
    val returnKey: SettingsReturnKeyBehavior = SettingsReturnKeyBehavior.SEND_MESSAGE,
)

/** One copy per app client, so the composer and the feed of a thread read the same values. */
internal class ThreadPreferencesStore private constructor(private val load: suspend () -> M4CResult<*>?) {
    private val _preferences = MutableStateFlow(ThreadPreferences())
    val preferences: StateFlow<ThreadPreferences> = _preferences.asStateFlow()

    /** Reads the settings again, e.g. when the person comes back from Settings. A failed read keeps the last values. */
    suspend fun refresh() {
        val result = try {
            load()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            return
        }
        val saved = (result as? M4CResult.Success)?.value as? si.goat.mobile.features.settings.SettingsSuiteSnapshot ?: return
        _preferences.value = ThreadPreferences(
            followUp = when (saved.followUp) {
                SettingsFollowUpBehavior.QUEUE -> ComposerDispatchMode.QUEUE
                SettingsFollowUpBehavior.STEER -> ComposerDispatchMode.STEER
            },
            toolCalls = saved.threadBehavior.toolCalls,
            returnKey = saved.keyboard.returnKey,
        )
    }

    companion object {
        private val stores = Collections.synchronizedMap(WeakHashMap<GoatCoreClient, ThreadPreferencesStore>())

        fun of(client: GoatCoreClient): ThreadPreferencesStore = synchronized(stores) {
            stores.getOrPut(client) {
                val service = java.lang.ref.WeakReference(client)
                ThreadPreferencesStore { service.get()?.settingsSuite?.loadSnapshot() }
            }
        }
    }
}

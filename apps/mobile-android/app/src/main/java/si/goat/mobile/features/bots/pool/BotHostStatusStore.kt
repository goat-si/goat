package si.goat.mobile.features.bots.pool

import android.content.Context
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus

/**
 * The latest host_status of each paired computer, as the bot views need it. A computer sends host_status when the phone
 * connects, before any bot chat opens, so the roster attaches this store with the client ([attach]).
 */
internal object BotHostStatusStore {
    private val _statuses = MutableStateFlow<Map<String, BotHostStatus>>(emptyMap())
    val statuses: StateFlow<Map<String, BotHostStatus>> = _statuses.asStateFlow()
    private val listener: (String, JSONObject) -> Unit = { environmentId, frame ->
        // A frame about another machine says nothing about the computer that relayed it.
        if (frame.optString("type") == "host_status" && frame.isNull("machine")) {
            _statuses.update { it + (environmentId to parseBotHostStatus(frame)) }
        }
    }

    /** The bus keeps one copy of the same listener, so every client may attach. */
    fun attach() {
        HostLiveFeatureFrameBus.register(listener)
    }

    fun current(environmentId: String?): BotHostStatus? = environmentId?.let { _statuses.value[it] }

    fun observe(environmentId: String?): Flow<BotHostStatus?> = _statuses.map { all -> environmentId?.let(all::get) }.distinctUntilChanged()

    /** A computer that went away no longer says who answers. */
    fun clear(environmentId: String) = _statuses.update { it - environmentId }
}

/** Failover notices the person dismissed on this phone. A new brain lease has a new id and shows again. */
internal object BotPoolDismissals {
    private const val PREFERENCES = "goat2_bot_pool"
    private const val KEY = "failovers_dismissed"
    private val _ids = MutableStateFlow<List<String>?>(null)

    /** Null until the kept dismissals are read, so a dismissed notice does not flash. */
    val ids: StateFlow<List<String>?> = _ids.asStateFlow()

    fun load(context: Context) {
        if (_ids.value == null) _ids.value = BotPoolRules.parseDismissed(preferences(context).getString(KEY, null))
    }

    fun dismiss(context: Context, id: String) {
        val next = BotPoolRules.addDismissed(_ids.value.orEmpty(), id)
        _ids.value = next
        preferences(context).edit().putString(KEY, JSONArray(next).toString()).apply()
    }

    private fun preferences(context: Context) = context.applicationContext.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)
}

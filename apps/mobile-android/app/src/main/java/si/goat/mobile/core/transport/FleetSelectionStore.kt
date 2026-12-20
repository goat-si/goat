package si.goat.mobile.core.transport

import android.content.Context
import android.content.SharedPreferences
import android.os.Looper
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

interface FleetKeyValueStore {
    fun get(key: String): String?
    fun put(key: String, value: String)
}

class InMemoryFleetKeyValueStore : FleetKeyValueStore {
    private val values = mutableMapOf<String, String>()
    override fun get(key: String): String? = values[key]
    override fun put(key: String, value: String) { values[key] = value }
}

class FleetPreferences(internal val preferences: SharedPreferences) : FleetKeyValueStore {
    override fun get(key: String): String? = preferences.getString(key, null)
    override fun put(key: String, value: String) { preferences.edit().putString(key, value).apply() }
}

data class FleetSelectionState(
    val selectedMachineId: String? = null,
    val pinnedIds: List<String> = emptyList(),
    val recentIds: List<String> = emptyList(),
    val selectionRevision: Long = 0,
)

/** Machine selection and preferences: RN features/fleet/fleetModel.ts:523-812. */
class FleetSelectionStore(
    private val storage: FleetKeyValueStore,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val shared: SharedState = run {
        val prefsStorage = storage as? FleetPreferences
        if (prefsStorage == null) {
            synchronized(stores) {
                stores.getOrPut(storage) { SharedState(read()) }.also { existing ->
                    synchronized(existing) {
                        existing.state.value = read()
                        existing.hydrated = true
                    }
                }
            }
        } else {
            val prefs = prefsStorage.preferences
            val entry = synchronized(stores) {
                stores.getOrPut(prefs) {
                    SharedState(FleetSelectionState()).also { stateHolder ->
                        val listener = SharedPreferences.OnSharedPreferenceChangeListener { changedPrefs, changedKey ->
                            if (changedKey != null && changedKey != KEY) return@OnSharedPreferenceChangeListener
                            val currentRaw = if (changedKey == KEY) changedPrefs.getString(KEY, null) else null
                            synchronized(stateHolder) {
                                if (changedKey == KEY && currentRaw != null && currentRaw == stateHolder.lastWrittenJson) {
                                    return@synchronized
                                }
                                stateHolder.writeGeneration += 1L
                                stateHolder.hydrated = false
                                stateHolder.hydrationInFlight = false
                                stateHolder.lastWrittenJson = null
                                if (changedKey == null) {
                                    stateHolder.state.value = FleetSelectionState()
                                }
                            }
                        }
                        stateHolder.prefListener = listener
                        prefs.registerOnSharedPreferenceChangeListener(listener)
                    }
                }
            }
            hydrateSharedPreferencesIfNeeded(entry)
            entry
        }
    }

    private val mutableState get() = shared.state
    val stateFlow = shared.readOnlyState
    var state: FleetSelectionState
        get() = mutableState.value
        private set(value) { mutableState.value = value }

    /** RN features/fleet/fleetModel.ts:739-769. */
    fun select(id: String?) = synchronized(shared) {
        val recent = if (id == null) state.recentIds else (listOf(id) + state.recentIds.filterNot { it == id }).take(5)
        state = state.copy(selectedMachineId = id, recentIds = recent,
            selectionRevision = state.selectionRevision + if (id != state.selectedMachineId) 1 else 0)
        persistMutationLocked()
    }

    /** RN features/fleet/fleetModel.ts:792-803. */
    fun recordRecent(id: String) = synchronized(shared) {
        state = state.copy(recentIds = (listOf(id) + state.recentIds.filterNot { it == id }).take(5))
        persistMutationLocked()
    }

    /** RN features/fleet/fleetModel.ts:771-790. */
    fun togglePin(id: String) = synchronized(shared) {
        val pins = if (id in state.pinnedIds) state.pinnedIds - id else (listOf(id) + state.pinnedIds).take(5)
        state = state.copy(pinnedIds = pins)
        persistMutationLocked()
    }

    private fun persistMutationLocked() {
        shared.writeGeneration += 1L
        shared.hydrated = true
        val serialized = encodeState(state)
        shared.lastWrittenJson = serialized
        storage.put(KEY, serialized)
    }

    private fun hydrateSharedPreferencesIfNeeded(entry: SharedState) {
        val startGen: Long
        synchronized(entry) {
            if (entry.hydrated || entry.hydrationInFlight) return
            startGen = entry.writeGeneration
            if (isMainThread()) {
                entry.hydrationInFlight = true
            }
        }
        if (isMainThread()) {
            hydrationScope.launch(ioDispatcher) {
                val loaded = read()
                synchronized(entry) {
                    entry.hydrationInFlight = false
                    if (entry.writeGeneration == startGen) {
                        entry.state.value = loaded
                        entry.hydrated = true
                    }
                }
            }
        } else {
            val loaded = read()
            synchronized(entry) {
                if (entry.writeGeneration == startGen) {
                    entry.state.value = loaded
                    entry.hydrated = true
                }
            }
        }
    }

    private fun read(): FleetSelectionState {
        val raw = storage.get(KEY) ?: return FleetSelectionState()
        return try {
            val json = JSONObject(raw)
            fun ids(name: String): List<String> {
                val array = json.optJSONArray(name) ?: return emptyList()
                return (0 until array.length()).mapNotNull { array.opt(it) as? String }
                    .filter { it.isNotEmpty() }.distinct().take(5)
            }
            FleetSelectionState((json.opt("selectedEnvironmentId") as? String)?.takeIf { it.isNotEmpty() },
                ids("pinnedIds"), ids("recentIds"), json.optLong("selectionRevision", 0))
        } catch (_: org.json.JSONException) { FleetSelectionState() }
    }

    private fun encodeState(target: FleetSelectionState): String =
        JSONObject().put("selectedEnvironmentId", target.selectedMachineId ?: JSONObject.NULL)
            .put("pinnedIds", JSONArray(target.pinnedIds)).put("recentIds", JSONArray(target.recentIds))
            .put("selectionRevision", target.selectionRevision)
            .toString()

    private class SharedState(initial: FleetSelectionState) {
        val state = MutableStateFlow(initial)
        val readOnlyState = state.asStateFlow()
        var hydrated: Boolean = false
        var hydrationInFlight: Boolean = false
        var writeGeneration: Long = 0L
        var lastWrittenJson: String? = null
        var prefListener: SharedPreferences.OnSharedPreferenceChangeListener? = null
    }

    companion object {
        const val KEY = "goat.fleet.ui.v1"
        const val PREFS_NAME = "goat.fleet.ui"
        private val hydrationScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        // SharedPreferences is cached by storage name by Android; retain its holder for the process.
        private val stores = mutableMapOf<Any, SharedState>()

        /**
         * Pre-warms `goat.fleet.ui` SharedPreferences and parsed JSON state off the main thread
         * so Frame 0 reads from memory without blocking on disk I/O or JSON parsing.
         */
        fun preload(context: Context) {
            val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            FleetSelectionStore(FleetPreferences(prefs))
        }

        private fun isMainThread(): Boolean =
            runCatching { Looper.myLooper() == Looper.getMainLooper() }.getOrDefault(false)
    }
}

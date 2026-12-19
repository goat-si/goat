package si.goat.mobile.core

import android.content.SharedPreferences
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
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
class FleetSelectionStore(private val storage: FleetKeyValueStore) {
    private val shared = synchronized(stores) {
        val key = (storage as? FleetPreferences)?.preferences ?: storage
        stores.getOrPut(key) { SharedState(read()) }.also { shared ->
            synchronized(shared) { shared.state.value = read() }
        }
    }
    private val mutableState get() = shared.state
    val stateFlow = shared.state.asStateFlow()
    var state: FleetSelectionState
        get() = mutableState.value
        private set(value) { mutableState.value = value }

    /** RN features/fleet/fleetModel.ts:739-769. */
    fun select(id: String?) = synchronized(shared) {
        val recent = if (id == null) state.recentIds else (listOf(id) + state.recentIds.filterNot { it == id }).take(5)
        state = state.copy(selectedMachineId = id, recentIds = recent,
            selectionRevision = state.selectionRevision + if (id != state.selectedMachineId) 1 else 0)
        save()
    }

    /** RN features/fleet/fleetModel.ts:792-803. */
    fun recordRecent(id: String) = synchronized(shared) {
        state = state.copy(recentIds = (listOf(id) + state.recentIds.filterNot { it == id }).take(5))
        save()
    }

    /** RN features/fleet/fleetModel.ts:771-790. */
    fun togglePin(id: String) = synchronized(shared) {
        val pins = if (id in state.pinnedIds) state.pinnedIds - id else (listOf(id) + state.pinnedIds).take(5)
        state = state.copy(pinnedIds = pins)
        save()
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

    private fun save() {
        val json = JSONObject().put("selectedEnvironmentId", state.selectedMachineId ?: JSONObject.NULL)
            .put("pinnedIds", JSONArray(state.pinnedIds)).put("recentIds", JSONArray(state.recentIds))
            .put("selectionRevision", state.selectionRevision)
        storage.put(KEY, json.toString())
    }

    private class SharedState(initial: FleetSelectionState) {
        val state = MutableStateFlow(initial)
    }

    companion object {
        const val KEY = "goat.fleet.ui.v1"
        const val PREFS_NAME = "goat_fleet_ui"
        // SharedPreferences is cached by storage name by Android; retain its holder for the process.
        private val stores = mutableMapOf<Any, SharedState>()
    }
}

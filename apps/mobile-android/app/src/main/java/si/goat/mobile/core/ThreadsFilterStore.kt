package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Persisted shelf expansion and launch group state matching RN `useThreadListV2ShelfPreferences`
 * (`features/threads/use-thread-list-v2-shelf-preferences.ts:6-44`) and
 * `threadListLaunchGroupsExpanded` (`persistence/mobile-preferences.ts:167-180`).
 *
 * RN defaults: `workingShelfEnabled = true`, all three shelves (`Working`, `Snoozed`, `Settled`)
 * default to collapsed (`false`), and shelf headers stay disabled while [preferencesLoaded] is false.
 */
data class ThreadsShelfPreferences(
    val preferencesLoaded: Boolean = true,
    val workingShelfEnabled: Boolean = true,
    val workingShelfExpanded: Boolean = false,
    val snoozedShelfExpanded: Boolean = false,
    val settledShelfExpanded: Boolean = false,
    val launchGroupsExpanded: Map<String, Boolean> = emptyMap(),
)

/**
 * Persists the Threads tab's selected project filter and shelf expansion preferences in device
 * preferences; machine selection lives in the shared [FleetSelectionStore]
 * (RN features/home/home-list-options.ts:50-71,
 * features/threads/use-thread-list-v2-shelf-preferences.ts:6-54).
 */
class ThreadsFilterStore(
    private val storage: FleetKeyValueStore,
    initialPreferencesLoaded: Boolean = true,
) {
    private val _selectedProjectKey = MutableStateFlow(readProjectKey())
    val selectedProjectKeyFlow: StateFlow<String?> = _selectedProjectKey.asStateFlow()

    private val _shelfPreferences = MutableStateFlow(readShelfPreferences(initialPreferencesLoaded))
    val shelfPreferencesFlow: StateFlow<ThreadsShelfPreferences> = _shelfPreferences.asStateFlow()

    val selectedProjectKey: String?
        get() = _selectedProjectKey.value

    val shelfPreferences: ThreadsShelfPreferences
        get() = _shelfPreferences.value

    fun selectProject(projectKey: String?) {
        val normalized = projectKey?.trim()?.takeIf { it.isNotEmpty() }
        if (_selectedProjectKey.value == normalized) return
        _selectedProjectKey.value = normalized
        saveProjectKey(normalized)
    }

    fun setPreferencesLoaded(loaded: Boolean) {
        if (_shelfPreferences.value.preferencesLoaded == loaded) return
        _shelfPreferences.value = _shelfPreferences.value.copy(preferencesLoaded = loaded)
    }

    fun toggleWorkingShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(workingShelfExpanded = !current.workingShelfExpanded)
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleSnoozedShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(snoozedShelfExpanded = !current.snoozedShelfExpanded)
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleSettledShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(settledShelfExpanded = !current.settledShelfExpanded)
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun setWorkingShelfEnabled(enabled: Boolean) {
        val current = _shelfPreferences.value
        if (current.workingShelfEnabled == enabled) return
        val next = current.copy(workingShelfEnabled = enabled)
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleLaunchGroup(parentKey: String, expanded: Boolean) {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val updated = current.launchGroupsExpanded.toMutableMap()
        updated[parentKey] = !expanded
        val next = current.copy(launchGroupsExpanded = updated)
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    private fun readProjectKey(): String? {
        val raw = storage.get(KEY) ?: return null
        val map = parseJsonObject(raw) ?: return null
        return (map["projectKey"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }

    private fun saveProjectKey(projectKey: String?) {
        val encoded = projectKey?.let(::encodeJsonString) ?: "null"
        storage.put(KEY, """{"projectKey":$encoded}""")
    }

    private fun readShelfPreferences(loaded: Boolean): ThreadsShelfPreferences {
        val raw = storage.get(SHELVES_KEY) ?: return ThreadsShelfPreferences(preferencesLoaded = loaded)
        val map = parseJsonObject(raw) ?: return ThreadsShelfPreferences(preferencesLoaded = loaded)
        val workingEnabled = (map["workingShelfEnabled"] as? Boolean) ?: true
        val workingExpanded = (map["workingShelfExpanded"] as? Boolean) ?: false
        val snoozedExpanded = (map["snoozedShelfExpanded"] as? Boolean) ?: false
        val settledExpanded = (map["settledShelfExpanded"] as? Boolean) ?: false
        val rawGroups = map["launchGroupsExpanded"] as? Map<*, *>
        val groups = buildMap {
            rawGroups?.forEach { (k, v) ->
                if (k is String && v is Boolean) put(k, v)
            }
        }
        return ThreadsShelfPreferences(
            preferencesLoaded = loaded,
            workingShelfEnabled = workingEnabled,
            workingShelfExpanded = workingExpanded,
            snoozedShelfExpanded = snoozedExpanded,
            settledShelfExpanded = settledExpanded,
            launchGroupsExpanded = groups,
        )
    }

    private fun saveShelfPreferences(prefs: ThreadsShelfPreferences) {
        val groupsJson = prefs.launchGroupsExpanded.entries.joinToString(",", "{", "}") { (k, v) ->
            "${encodeJsonString(k)}:$v"
        }
        val json = buildString {
            append("{")
            append("\"workingShelfEnabled\":${prefs.workingShelfEnabled},")
            append("\"workingShelfExpanded\":${prefs.workingShelfExpanded},")
            append("\"snoozedShelfExpanded\":${prefs.snoozedShelfExpanded},")
            append("\"settledShelfExpanded\":${prefs.settledShelfExpanded},")
            append("\"launchGroupsExpanded\":$groupsJson")
            append("}")
        }
        storage.put(SHELVES_KEY, json)
    }

    companion object {
        const val KEY = "goat.threads.filters.v1"
        const val SHELVES_KEY = "goat.threads.shelves.v1"
        const val PREFS_NAME = "goat_threads_filters"
    }
}

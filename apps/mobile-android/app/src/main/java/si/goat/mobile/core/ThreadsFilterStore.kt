package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Persists the Threads tab's selected project filter in device preferences; machine selection
 * lives in the shared [FleetSelectionStore] (RN features/home/home-list-options.ts:50-71).
 */
class ThreadsFilterStore(private val storage: FleetKeyValueStore) {
    private val _selectedProjectKey = MutableStateFlow(read())
    val selectedProjectKeyFlow: StateFlow<String?> = _selectedProjectKey.asStateFlow()

    val selectedProjectKey: String?
        get() = _selectedProjectKey.value

    fun selectProject(projectKey: String?) {
        val normalized = projectKey?.trim()?.takeIf { it.isNotEmpty() }
        if (_selectedProjectKey.value == normalized) return
        _selectedProjectKey.value = normalized
        save(normalized)
    }

    private fun read(): String? {
        val raw = storage.get(KEY) ?: return null
        val map = parseJsonObject(raw) ?: return null
        return (map["projectKey"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }

    private fun save(projectKey: String?) {
        val encoded = projectKey?.let(::encodeJsonString) ?: "null"
        storage.put(KEY, """{"projectKey":$encoded}""")
    }

    companion object {
        const val KEY = "goat.threads.filters.v1"
        const val PREFS_NAME = "goat_threads_filters"
    }
}

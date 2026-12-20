package si.goat.mobile.core

import android.content.Context
import android.content.SharedPreferences
import android.os.Looper
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import java.util.WeakHashMap
import java.util.concurrent.atomic.AtomicLong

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
 *
 * When backed by disk [FleetPreferences] on the main thread, skips synchronous SharedPreferences
 * and JSON reads on Frame 0 (using preloaded memory state if warm, or hydrating asynchronously on
 * [ioDispatcher] with `preferencesLoaded = false` until ready).
 */
class ThreadsFilterStore(
    private val storage: FleetKeyValueStore,
    private val initialPreferencesLoaded: Boolean = true,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
) {
    private val projectWriteGen = AtomicLong(0L)
    private val shelfWriteGen = AtomicLong(0L)

    private val _selectedProjectKey: MutableStateFlow<String?>
    val selectedProjectKeyFlow: StateFlow<String?>

    private val _shelfPreferences: MutableStateFlow<ThreadsShelfPreferences>
    val shelfPreferencesFlow: StateFlow<ThreadsShelfPreferences>

    init {
        val prefsStorage = storage as? FleetPreferences
        if (prefsStorage == null) {
            _selectedProjectKey = MutableStateFlow(readProjectKey())
            _shelfPreferences = MutableStateFlow(readShelfPreferences(initialPreferencesLoaded))
        } else {
            val cached = getPreloadedSnapshot(prefsStorage.preferences)
            if (cached != null) {
                _selectedProjectKey = MutableStateFlow(cached.projectKey)
                _shelfPreferences = MutableStateFlow(
                    cached.shelfPreferences.copy(preferencesLoaded = initialPreferencesLoaded),
                )
            } else if (isMainThread()) {
                _selectedProjectKey = MutableStateFlow(null)
                _shelfPreferences = MutableStateFlow(ThreadsShelfPreferences(preferencesLoaded = false))
                val startProjectGen = projectWriteGen.get()
                val startShelfGen = shelfWriteGen.get()
                hydrationScope.launch(ioDispatcher) {
                    val loadedProject = readProjectKey()
                    val loadedShelves = readShelfPreferences(initialPreferencesLoaded)
                    cachePreloadedSnapshot(prefsStorage.preferences, loadedProject, loadedShelves)
                    if (projectWriteGen.get() == startProjectGen) {
                        _selectedProjectKey.value = loadedProject
                    }
                    if (shelfWriteGen.get() == startShelfGen) {
                        _shelfPreferences.value = loadedShelves
                    } else if (initialPreferencesLoaded && !_shelfPreferences.value.preferencesLoaded) {
                        _shelfPreferences.value = _shelfPreferences.value.copy(preferencesLoaded = true)
                    }
                }
            } else {
                val loadedProject = readProjectKey()
                val loadedShelves = readShelfPreferences(initialPreferencesLoaded)
                cachePreloadedSnapshot(prefsStorage.preferences, loadedProject, loadedShelves)
                _selectedProjectKey = MutableStateFlow(loadedProject)
                _shelfPreferences = MutableStateFlow(loadedShelves)
            }
        }
        selectedProjectKeyFlow = _selectedProjectKey.asStateFlow()
        shelfPreferencesFlow = _shelfPreferences.asStateFlow()
    }

    val selectedProjectKey: String?
        get() = _selectedProjectKey.value

    val shelfPreferences: ThreadsShelfPreferences
        get() = _shelfPreferences.value

    fun selectProject(projectKey: String?) {
        val normalized = projectKey?.trim()?.takeIf { it.isNotEmpty() }
        if (_selectedProjectKey.value == normalized) return
        projectWriteGen.incrementAndGet()
        _selectedProjectKey.value = normalized
        saveProjectKey(normalized)
    }

    fun setPreferencesLoaded(loaded: Boolean) {
        if (_shelfPreferences.value.preferencesLoaded == loaded) return
        shelfWriteGen.incrementAndGet()
        _shelfPreferences.value = _shelfPreferences.value.copy(preferencesLoaded = loaded)
    }

    fun toggleWorkingShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(workingShelfExpanded = !current.workingShelfExpanded)
        shelfWriteGen.incrementAndGet()
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleSnoozedShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(snoozedShelfExpanded = !current.snoozedShelfExpanded)
        shelfWriteGen.incrementAndGet()
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleSettledShelf() {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val next = current.copy(settledShelfExpanded = !current.settledShelfExpanded)
        shelfWriteGen.incrementAndGet()
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun setWorkingShelfEnabled(enabled: Boolean) {
        val current = _shelfPreferences.value
        if (current.workingShelfEnabled == enabled) return
        val next = current.copy(workingShelfEnabled = enabled)
        shelfWriteGen.incrementAndGet()
        _shelfPreferences.value = next
        saveShelfPreferences(next)
    }

    fun toggleLaunchGroup(parentKey: String, expanded: Boolean) {
        val current = _shelfPreferences.value
        if (!current.preferencesLoaded) return
        val updated = current.launchGroupsExpanded.toMutableMap()
        updated[parentKey] = !expanded
        val next = current.copy(launchGroupsExpanded = updated)
        shelfWriteGen.incrementAndGet()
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
        writeGuarded {
            storage.put(KEY, """{"projectKey":$encoded}""")
        }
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
        writeGuarded {
            storage.put(SHELVES_KEY, json)
        }
    }

    private fun writeGuarded(writeAction: () -> Unit) {
        val prefs = (storage as? FleetPreferences)?.preferences
        if (prefs == null) {
            writeAction()
            return
        }
        val entry = synchronized(preloadedSnapshots) { preloadedSnapshots[prefs] }
        if (entry != null) {
            synchronized(entry) {
                entry.writingSelf = true
                try {
                    writeAction()
                    entry.projectKey = _selectedProjectKey.value
                    entry.shelfPreferences = _shelfPreferences.value
                } finally {
                    entry.writingSelf = false
                }
            }
        } else {
            writeAction()
            cachePreloadedSnapshot(prefs, _selectedProjectKey.value, _shelfPreferences.value)
        }
    }

    private class PreloadedSnapshot(
        var projectKey: String?,
        var shelfPreferences: ThreadsShelfPreferences,
    ) {
        var writingSelf: Boolean = false
        var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null
    }

    companion object {
        const val KEY = "goat.threads.filters.v1"
        const val SHELVES_KEY = "goat.threads.shelves.v1"
        const val PREFS_NAME = "goat_threads_filters"

        private val hydrationScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        private val preloadedSnapshots = WeakHashMap<SharedPreferences, PreloadedSnapshot>()

        /**
         * Pre-warms `goat_threads_filters` SharedPreferences and parsed JSON filter state off
         * the main thread so Frame 0 reads from memory without blocking on disk I/O or JSON parsing.
         */
        fun preload(context: Context) {
            val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            ThreadsFilterStore(FleetPreferences(prefs))
        }

        private fun getPreloadedSnapshot(prefs: SharedPreferences): PreloadedSnapshot? =
            synchronized(preloadedSnapshots) { preloadedSnapshots[prefs] }

        private fun cachePreloadedSnapshot(
            prefs: SharedPreferences,
            projectKey: String?,
            shelfPreferences: ThreadsShelfPreferences,
        ) {
            synchronized(preloadedSnapshots) {
                val existing = preloadedSnapshots[prefs]
                if (existing != null) {
                    synchronized(existing) {
                        existing.projectKey = projectKey
                        existing.shelfPreferences = shelfPreferences
                    }
                    return
                }
                val entry = PreloadedSnapshot(projectKey, shelfPreferences)
                val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, changedKey ->
                    if (changedKey != null && changedKey != KEY && changedKey != SHELVES_KEY) {
                        return@OnSharedPreferenceChangeListener
                    }
                    synchronized(entry) {
                        if (entry.writingSelf) return@synchronized
                    }
                    synchronized(preloadedSnapshots) {
                        if (preloadedSnapshots[prefs] === entry) {
                            preloadedSnapshots.remove(prefs)
                        }
                    }
                }
                entry.listener = listener
                prefs.registerOnSharedPreferenceChangeListener(listener)
                preloadedSnapshots[prefs] = entry
            }
        }

        private fun isMainThread(): Boolean =
            runCatching { Looper.myLooper() == Looper.getMainLooper() }.getOrDefault(false)
    }
}

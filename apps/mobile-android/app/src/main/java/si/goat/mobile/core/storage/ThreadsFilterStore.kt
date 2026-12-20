package si.goat.mobile.core.storage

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
import java.lang.ref.WeakReference
import java.util.WeakHashMap
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.models.encodeJsonString
import si.goat.mobile.core.models.parseJsonObject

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
    private val stateLock = Any()
    private var projectWriteGen: Long = 0L
    private var shelfWriteGen: Long = 0L
    private var projectHydrated: Boolean = true
    private var shelvesHydrated: Boolean = true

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
                val (cachedProject, cachedShelves) = synchronized(cached) {
                    cached.projectKey to cached.shelfPreferences
                }
                _selectedProjectKey = MutableStateFlow(cachedProject)
                _shelfPreferences = MutableStateFlow(
                    cachedShelves.copy(preferencesLoaded = initialPreferencesLoaded),
                )
            } else if (isMainThread()) {
                projectHydrated = false
                shelvesHydrated = false
                _selectedProjectKey = MutableStateFlow(null)
                _shelfPreferences = MutableStateFlow(ThreadsShelfPreferences(preferencesLoaded = false))
                val startProjectGen = synchronized(stateLock) { projectWriteGen }
                val startShelfGen = synchronized(stateLock) { shelfWriteGen }
                hydrationScope.launch(ioDispatcher) {
                    val loadedProject = readProjectKey()
                    val loadedShelves = readShelfPreferences(initialPreferencesLoaded)
                    synchronized(stateLock) {
                        if (projectWriteGen == startProjectGen) {
                            _selectedProjectKey.value = loadedProject
                        }
                        projectHydrated = true
                        if (shelfWriteGen == startShelfGen) {
                            _shelfPreferences.value = loadedShelves
                        } else if (initialPreferencesLoaded && !_shelfPreferences.value.preferencesLoaded) {
                            _shelfPreferences.value = _shelfPreferences.value.copy(preferencesLoaded = true)
                        }
                        shelvesHydrated = true
                        // Publish only the post-merge authoritative state so an in-flight hydration
                        // can never clobber a newer user mutation in `preloadedSnapshots`.
                        cachePreloadedSnapshot(
                            prefs = prefsStorage.preferences,
                            projectKey = _selectedProjectKey.value,
                            shelfPreferences = _shelfPreferences.value,
                        )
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
        synchronized(stateLock) {
            // Even an explicit selectProject(null) ("All projects") while unhydrated must
            // bump projectWriteGen so an in-flight disk hydration does not resurrect the old filter.
            if (_selectedProjectKey.value == normalized && projectHydrated) return
            projectWriteGen += 1L
            projectHydrated = true
            _selectedProjectKey.value = normalized
            saveProjectKeyLocked(normalized)
        }
    }

    fun setPreferencesLoaded(loaded: Boolean) {
        synchronized(stateLock) {
            if (_shelfPreferences.value.preferencesLoaded == loaded) return
            shelfWriteGen += 1L
            _shelfPreferences.value = _shelfPreferences.value.copy(preferencesLoaded = loaded)
        }
    }

    fun toggleWorkingShelf() {
        mutateShelves(requireLoaded = true) { current ->
            current.copy(workingShelfExpanded = !current.workingShelfExpanded)
        }
    }

    fun toggleSnoozedShelf() {
        mutateShelves(requireLoaded = true) { current ->
            current.copy(snoozedShelfExpanded = !current.snoozedShelfExpanded)
        }
    }

    fun toggleSettledShelf() {
        mutateShelves(requireLoaded = true) { current ->
            current.copy(settledShelfExpanded = !current.settledShelfExpanded)
        }
    }

    fun setWorkingShelfEnabled(enabled: Boolean) {
        mutateShelves(requireLoaded = false) { current ->
            if (current.workingShelfEnabled == enabled) null else current.copy(workingShelfEnabled = enabled)
        }
    }

    fun toggleLaunchGroup(parentKey: String, expanded: Boolean) {
        mutateShelves(requireLoaded = true) { current ->
            val updated = current.launchGroupsExpanded.toMutableMap()
            updated[parentKey] = !expanded
            current.copy(launchGroupsExpanded = updated)
        }
    }

    private inline fun mutateShelves(
        requireLoaded: Boolean,
        transform: (ThreadsShelfPreferences) -> ThreadsShelfPreferences?,
    ) {
        synchronized(stateLock) {
            val current = _shelfPreferences.value
            if (requireLoaded && !current.preferencesLoaded) return
            val next = transform(current) ?: return
            shelfWriteGen += 1L
            _shelfPreferences.value = next
            saveShelfPreferencesLocked(next)
        }
    }

    private fun readProjectKey(): String? {
        val raw = storage.get(KEY) ?: return null
        val map = parseJsonObject(raw) ?: return null
        return (map["projectKey"] as? String)?.trim()?.takeIf { it.isNotEmpty() }
    }

    private fun saveProjectKeyLocked(projectKey: String?) {
        val encoded = encodeProjectKeyJson(projectKey)
        writeGuardedLocked(
            projectJson = encoded,
            shelvesJson = null,
        ) {
            storage.put(KEY, encoded)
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

    private fun saveShelfPreferencesLocked(prefs: ThreadsShelfPreferences) {
        val json = encodeShelfPreferencesJson(prefs)
        writeGuardedLocked(
            projectJson = null,
            shelvesJson = json,
        ) {
            storage.put(SHELVES_KEY, json)
        }
    }

    private fun writeGuardedLocked(
        projectJson: String?,
        shelvesJson: String?,
        writeAction: () -> Unit,
    ) {
        val prefs = (storage as? FleetPreferences)?.preferences
        if (prefs == null) {
            writeAction()
            return
        }
        val existing = getPreloadedSnapshot(prefs)
        val entry = when {
            existing != null -> existing
            projectHydrated && shelvesHydrated -> cachePreloadedSnapshot(
                prefs = prefs,
                projectKey = _selectedProjectKey.value,
                shelfPreferences = _shelfPreferences.value,
            )
            else -> null
        }
        if (entry != null) {
            synchronized(entry) {
                if (projectJson != null) entry.lastWrittenProjectJson = projectJson
                if (shelvesJson != null) entry.lastWrittenShelvesJson = shelvesJson
                entry.projectKey = _selectedProjectKey.value
                entry.shelfPreferences = _shelfPreferences.value
            }
        }
        writeAction()
    }

    private class PreloadedSnapshot(
        var projectKey: String?,
        var shelfPreferences: ThreadsShelfPreferences,
    ) {
        var lastWrittenProjectJson: String? = null
        var lastWrittenShelvesJson: String? = null
        var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null
    }

    companion object {
        const val KEY = "goat.threads.filters.v1"
        const val SHELVES_KEY = "goat.threads.shelves.v1"
        const val PREFS_NAME = "goat_threads_filters"

        private val hydrationScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        private val preloadedSnapshots = WeakHashMap<SharedPreferences, PreloadedSnapshot>()

        private fun encodeProjectKeyJson(projectKey: String?): String {
            val encoded = projectKey?.let(::encodeJsonString) ?: "null"
            return """{"projectKey":$encoded}"""
        }

        private fun encodeShelfPreferencesJson(prefs: ThreadsShelfPreferences): String {
            val groupsJson = prefs.launchGroupsExpanded.entries.joinToString(",", "{", "}") { (k, v) ->
                "${encodeJsonString(k)}:$v"
            }
            return buildString {
                append("{")
                append("\"workingShelfEnabled\":${prefs.workingShelfEnabled},")
                append("\"workingShelfExpanded\":${prefs.workingShelfExpanded},")
                append("\"snoozedShelfExpanded\":${prefs.snoozedShelfExpanded},")
                append("\"settledShelfExpanded\":${prefs.settledShelfExpanded},")
                append("\"launchGroupsExpanded\":$groupsJson")
                append("}")
            }
        }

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
        ): PreloadedSnapshot {
            synchronized(preloadedSnapshots) {
                val existing = preloadedSnapshots[prefs]
                if (existing != null) {
                    synchronized(existing) {
                        existing.projectKey = projectKey
                        existing.shelfPreferences = shelfPreferences
                    }
                    return existing
                }
                val entry = PreloadedSnapshot(projectKey, shelfPreferences)
                val prefsRef = WeakReference(prefs)
                val listener = SharedPreferences.OnSharedPreferenceChangeListener { changedPrefs, changedKey ->
                    if (changedKey != null && changedKey != KEY && changedKey != SHELVES_KEY) {
                        return@OnSharedPreferenceChangeListener
                    }
                    val currentRaw = if (changedKey != null) changedPrefs.getString(changedKey, null) else null
                    val isOwnWrite = synchronized(entry) {
                        when (changedKey) {
                            KEY -> currentRaw != null && currentRaw == entry.lastWrittenProjectJson
                            SHELVES_KEY -> currentRaw != null && currentRaw == entry.lastWrittenShelvesJson
                            else -> false
                        }
                    }
                    if (isOwnWrite) return@OnSharedPreferenceChangeListener
                    val targetPrefs = prefsRef.get() ?: return@OnSharedPreferenceChangeListener
                    synchronized(preloadedSnapshots) {
                        if (preloadedSnapshots[targetPrefs] === entry) {
                            preloadedSnapshots.remove(targetPrefs)
                        }
                    }
                }
                entry.listener = listener
                prefs.registerOnSharedPreferenceChangeListener(listener)
                preloadedSnapshots[prefs] = entry
                return entry
            }
        }

        private fun isMainThread(): Boolean =
            runCatching { Looper.myLooper() == Looper.getMainLooper() }.getOrDefault(false)
    }
}

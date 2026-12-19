package si.goat.mobile.features.pullrequests.list

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.pullrequests.data.PullRequestInvolvement
import si.goat.mobile.features.pullrequests.data.PullRequestListFilters
import si.goat.mobile.features.pullrequests.data.PullRequestListState

/**
 * Constants from `packages/goat2-client/src/shared/pullRequestSavedViews.ts:1-3`.
 */
const val PULL_REQUEST_VIEW_NAME_MAX_LENGTH = 80
const val PULL_REQUEST_SAVED_VIEWS_MAX_COUNT = 50
const val PULL_REQUEST_VIEW_FIELD_MAX_LENGTH = 200

/** Sort order for the PR list (`persistence/mobile-preferences.ts:46`). */
enum class PullRequestListSort(val wire: String) {
    UPDATED("updated"),
    CREATED("created"),
    OLDEST("oldest"),
    ;

    companion object {
        fun fromWire(value: String?): PullRequestListSort? = entries.firstOrNull { it.wire == value }
    }
}

/**
 * Per-environment PR list controls (`persistence/mobile-preferences.ts:39-47`,
 * `features/pull-requests/pullRequestList.ts:18-23`).
 */
data class PullRequestListControls(
    val state: PullRequestListState = PullRequestListState.OPEN,
    val involvement: PullRequestInvolvement = PullRequestInvolvement.ALL,
    val filters: PullRequestListFilters = PullRequestListFilters(),
    val projectId: String? = null,
    val projectEnvironmentId: String? = null,
    val includeUpstream: Boolean = false,
    val sort: PullRequestListSort = PullRequestListSort.UPDATED,
)

val DEFAULT_PR_LIST_CONTROLS = PullRequestListControls()

/**
 * Persisted PR list preferences (`persistence/mobile-preferences.ts:74-78`).
 * Key `""` stores the controls for "All environments".
 */
data class PullRequestListPreferences(
    val environmentId: String? = null,
    val controls: Map<String, PullRequestListControls> = emptyMap(),
) {
    fun controlsFor(environmentId: String?): PullRequestListControls =
        controls[environmentId.orEmpty()] ?: DEFAULT_PR_LIST_CONTROLS
}

/**
 * A named PR list view (`persistence/mobile-preferences.ts:50-65`).
 */
data class PullRequestSavedView(
    val id: String,
    val name: String,
    val environmentId: String?,
    val controls: PullRequestListControls,
    val query: String,
)

/** The filter/query scope captured by a saved view (`features/pull-requests/pullRequestSavedViews.ts:3-6`). */
data class PullRequestSavedViewScope(
    val environmentId: String?,
    val controls: PullRequestListControls,
    val query: String,
)

/** Storage status for saved views (`persistence/mobile-preferences.ts:185`, `PullRequestSavedViewsMenu.tsx:101-120`). */
enum class SavedViewsStatus { OVERFLOW, UNREADABLE }

/** Snapshot exposed by [PullRequestListPreferencesStore]. */
data class PullRequestListPreferencesState(
    val preferences: PullRequestListPreferences = PullRequestListPreferences(),
    val savedViews: List<PullRequestSavedView> = emptyList(),
    val savedViewsStatus: SavedViewsStatus? = null,
    val ready: Boolean = true,
)

/**
 * `pullRequestViewNameError` (`packages/goat2-client/src/shared/pullRequestSavedViews.ts:5-19`).
 */
fun pullRequestViewNameError(
    name: String,
    views: List<PullRequestSavedView>,
    editingId: String? = null,
): String? {
    val trimmed = name.trim()
    if (trimmed.isEmpty()) return "Enter a name for this view."
    if (trimmed.length > PULL_REQUEST_VIEW_NAME_MAX_LENGTH) {
        return "Use $PULL_REQUEST_VIEW_NAME_MAX_LENGTH characters or fewer."
    }
    return if (views.any { it.id != editingId && it.name.equals(trimmed, ignoreCase = true) }) {
        "A view with this name already exists."
    } else {
        null
    }
}

/**
 * `pullRequestViewMatches` (`features/pull-requests/pullRequestSavedViews.ts:8-31`).
 */
fun pullRequestViewMatches(
    view: PullRequestSavedView,
    scope: PullRequestSavedViewScope,
): Boolean = canonicalViewScopeKey(
    PullRequestSavedViewScope(view.environmentId, view.controls, view.query),
) == canonicalViewScopeKey(scope)

private fun canonicalViewScopeKey(scope: PullRequestSavedViewScope): List<Any?> {
    val c = scope.controls
    val sortedLabels = c.filters.labels
        ?.map { group -> group.sorted() }
        ?.sortedBy { it.joinToString("\u001F") }
    val sortedExcluded = c.filters.excludedLabels?.sorted()
    return listOf(
        scope.environmentId,
        scope.query.trim(),
        c.state,
        c.involvement,
        c.sort,
        c.includeUpstream,
        c.projectId,
        c.projectEnvironmentId,
        c.filters.draft,
        c.filters.review,
        c.filters.checks,
        c.filters.author,
        sortedLabels,
        sortedExcluded,
    )
}

/**
 * `pullRequestSavedViewPreferences` (`features/pull-requests/pullRequestSavedViews.ts:34-44`):
 * applies the view's environment and controls while retaining other environments' controls.
 */
fun pullRequestSavedViewPreferences(
    current: PullRequestListPreferences,
    view: PullRequestSavedView,
): PullRequestListPreferences = PullRequestListPreferences(
    environmentId = view.environmentId,
    controls = current.controls + (view.environmentId.orEmpty() to view.controls),
)

/**
 * Device-local persistence boundary for PR list filters and saved views.
 */
interface PullRequestListPreferencesStore {
    val state: StateFlow<PullRequestListPreferencesState>

    suspend fun updateListFilters(
        transform: (PullRequestListPreferences) -> PullRequestListPreferences,
    ): Result<Unit>

    suspend fun updateSavedViews(
        transform: (List<PullRequestSavedView>) -> List<PullRequestSavedView>,
    ): Result<Unit>

    suspend fun applySavedView(view: PullRequestSavedView): Result<Unit>
}

/** Validates a saved view against RN schema bounds (`persistence/mobile-preferences.ts:50-65`). */
internal fun isValidSavedView(view: PullRequestSavedView): Boolean {
    if (view.id.isBlank()) return false
    val trimmedName = view.name.trim()
    if (trimmedName.isEmpty() || trimmedName.length > PULL_REQUEST_VIEW_NAME_MAX_LENGTH) return false
    if (view.environmentId != null && view.environmentId.length > PULL_REQUEST_VIEW_FIELD_MAX_LENGTH) return false
    if (view.controls.projectId != null && view.controls.projectId.length > PULL_REQUEST_VIEW_FIELD_MAX_LENGTH) return false
    if (
        view.controls.projectEnvironmentId != null &&
        view.controls.projectEnvironmentId.length > PULL_REQUEST_VIEW_FIELD_MAX_LENGTH
    ) return false
    if (view.query.length > PULL_REQUEST_VIEW_FIELD_MAX_LENGTH) return false
    return true
}

/**
 * In-memory implementation for unit tests, headless renders, and previews.
 */
class InMemoryPullRequestListPreferencesStore(
    initialPreferences: PullRequestListPreferences = PullRequestListPreferences(),
    initialViews: List<PullRequestSavedView> = emptyList(),
    initialStatus: SavedViewsStatus? = null,
    initialOverflowTail: List<PullRequestSavedView> = emptyList(),
    var failNextWrite: Boolean = false,
) : PullRequestListPreferencesStore {
    private val mutex = Mutex()
    private var overflowTail: List<PullRequestSavedView> = initialOverflowTail
    private val _state = MutableStateFlow(
        PullRequestListPreferencesState(
            preferences = initialPreferences,
            savedViews = initialViews.take(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT),
            savedViewsStatus = initialStatus,
            ready = true,
        ),
    )
    override val state: StateFlow<PullRequestListPreferencesState> = _state.asStateFlow()

    override suspend fun updateListFilters(
        transform: (PullRequestListPreferences) -> PullRequestListPreferences,
    ): Result<Unit> = mutex.withLock {
        if (failNextWrite) {
            failNextWrite = false
            return@withLock Result.failure(IllegalStateException("Simulated preference write failure"))
        }
        val current = _state.value
        _state.value = current.copy(preferences = transform(current.preferences))
        Result.success(Unit)
    }

    override suspend fun updateSavedViews(
        transform: (List<PullRequestSavedView>) -> List<PullRequestSavedView>,
    ): Result<Unit> = mutex.withLock {
        if (failNextWrite) {
            failNextWrite = false
            return@withLock Result.failure(IllegalStateException("Simulated saved view write failure"))
        }
        val current = _state.value
        val next = transform(current.savedViews)
        if (!next.all(::isValidSavedView)) {
            return@withLock Result.failure(IllegalArgumentException("Invalid saved pull request views"))
        }
        val totalBefore = current.savedViews.size + overflowTail.size
        if (next.size > current.savedViews.size && totalBefore >= PULL_REQUEST_SAVED_VIEWS_MAX_COUNT) {
            return@withLock Result.failure(IllegalStateException("Saved view limit reached"))
        }
        if (next.size > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT) {
            return@withLock Result.failure(IllegalStateException("Saved view limit reached"))
        }
        if (current.savedViewsStatus == SavedViewsStatus.UNREADABLE && next.isEmpty()) {
            overflowTail = emptyList()
            _state.value = current.copy(savedViews = emptyList(), savedViewsStatus = null)
            return@withLock Result.success(Unit)
        }
        val combined = next + overflowTail
        val visible = combined.take(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT)
        overflowTail = combined.drop(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT)
        val status = if (overflowTail.isNotEmpty()) SavedViewsStatus.OVERFLOW else null
        _state.value = current.copy(savedViews = visible, savedViewsStatus = status)
        Result.success(Unit)
    }

    override suspend fun applySavedView(view: PullRequestSavedView): Result<Unit> =
        updateListFilters { current -> pullRequestSavedViewPreferences(current, view) }
}

/**
 * SharedPreferences-backed store using [PullRequestListPreferencesCodec] (versioned `v1` format).
 */
class SharedPreferencesPullRequestListPreferencesStore(
    context: Context,
    prefsName: String = DEFAULT_PREFS_NAME,
) : PullRequestListPreferencesStore {
    private val prefs = context.applicationContext.getSharedPreferences(prefsName, Context.MODE_PRIVATE)
    private val mutex = Mutex()
    private var overflowTail: List<PullRequestSavedView>
    private val _state: MutableStateFlow<PullRequestListPreferencesState>
    override val state: StateFlow<PullRequestListPreferencesState>

    init {
        val raw = prefs.getString(KEY_PAYLOAD, null)
        val decoded = if (raw == null) {
            DecodedPullRequestListPreferences()
        } else {
            PullRequestListPreferencesCodec.decode(raw)
        }
        overflowTail = decoded.overflowTail
        _state = MutableStateFlow(
            PullRequestListPreferencesState(
                preferences = decoded.preferences,
                savedViews = decoded.savedViews,
                savedViewsStatus = decoded.savedViewsStatus,
                ready = true,
            ),
        )
        state = _state.asStateFlow()
    }

    override suspend fun updateListFilters(
        transform: (PullRequestListPreferences) -> PullRequestListPreferences,
    ): Result<Unit> = mutex.withLock {
        val current = _state.value
        val nextPrefs = transform(current.preferences)
        persist(
            preferences = nextPrefs,
            views = current.savedViews + overflowTail,
            status = current.savedViewsStatus,
            nextVisible = current.savedViews,
            nextOverflow = overflowTail,
        )
    }

    override suspend fun updateSavedViews(
        transform: (List<PullRequestSavedView>) -> List<PullRequestSavedView>,
    ): Result<Unit> = mutex.withLock {
        val current = _state.value
        val next = transform(current.savedViews)
        if (!next.all(::isValidSavedView)) {
            return@withLock Result.failure(IllegalArgumentException("Invalid saved pull request views"))
        }
        val totalBefore = current.savedViews.size + overflowTail.size
        if (next.size > current.savedViews.size && totalBefore >= PULL_REQUEST_SAVED_VIEWS_MAX_COUNT) {
            return@withLock Result.failure(IllegalStateException("Saved view limit reached"))
        }
        if (next.size > PULL_REQUEST_SAVED_VIEWS_MAX_COUNT) {
            return@withLock Result.failure(IllegalStateException("Saved view limit reached"))
        }
        val combined = if (current.savedViewsStatus == SavedViewsStatus.UNREADABLE && next.isEmpty()) {
            emptyList()
        } else {
            next + overflowTail
        }
        val visible = combined.take(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT)
        val tail = combined.drop(PULL_REQUEST_SAVED_VIEWS_MAX_COUNT)
        val nextStatus = if (tail.isNotEmpty()) SavedViewsStatus.OVERFLOW else null
        persist(
            preferences = current.preferences,
            views = combined,
            status = nextStatus,
            nextVisible = visible,
            nextOverflow = tail,
        )
    }

    override suspend fun applySavedView(view: PullRequestSavedView): Result<Unit> =
        updateListFilters { current -> pullRequestSavedViewPreferences(current, view) }

    private fun persist(
        preferences: PullRequestListPreferences,
        views: List<PullRequestSavedView>,
        status: SavedViewsStatus?,
        nextVisible: List<PullRequestSavedView>,
        nextOverflow: List<PullRequestSavedView>,
    ): Result<Unit> {
        val encoded = PullRequestListPreferencesCodec.encode(preferences, views)
        val committed = prefs.edit().putString(KEY_PAYLOAD, encoded).commit()
        if (!committed) return Result.failure(IllegalStateException("SharedPreferences commit failed"))
        overflowTail = nextOverflow
        _state.value = PullRequestListPreferencesState(
            preferences = preferences,
            savedViews = nextVisible,
            savedViewsStatus = status,
            ready = true,
        )
        return Result.success(Unit)
    }

    companion object {
        const val DEFAULT_PREFS_NAME = "goat_pr_list_preferences"
        internal const val KEY_PAYLOAD = "payload_v1"
    }
}

/** Shares one [SharedPreferencesPullRequestListPreferencesStore] across PullRequests and PullRequestFilterSearch. */
internal object PullRequestListStoreRegistry {
    @Volatile
    private var shared: SharedPreferencesPullRequestListPreferencesStore? = null

    fun forContext(context: Context): PullRequestListPreferencesStore {
        return shared ?: synchronized(this) {
            shared ?: SharedPreferencesPullRequestListPreferencesStore(context.applicationContext).also {
                shared = it
            }
        }
    }
}

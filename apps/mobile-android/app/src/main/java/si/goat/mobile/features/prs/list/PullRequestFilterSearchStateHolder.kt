package si.goat.mobile.features.prs.list

import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestFilterOptions
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput

/** UI state for [PullRequestFilterSearchScreen] (`PullRequestFilterSearchScreen.tsx:86-215`). */
data class PullRequestFilterSearchUiState(
    val kind: PullRequestFilterOptionKind,
    val query: String = "",
    val rows: List<String> = emptyList(),
    val selected: List<String> = emptyList(),
    val labelColors: Map<String, String> = emptyMap(),
    val waiting: Boolean = true,
    val failed: Boolean = false,
) {
    fun isSelected(value: String): Boolean =
        selected.any { it.equals(value, ignoreCase = true) }
}

/**
 * Plain-Kotlin state holder for `PullRequestFilterSearchScreen.tsx`:
 * debounces query text by 250ms, searches all targeted environments in parallel, merges
 * selected values + initial suggestions + hosted answers via [PullRequestListLogic.pullRequestFilterChoices],
 * and retains seen label colors across searches.
 */
class PullRequestFilterSearchStateHolder(
    private val kind: PullRequestFilterOptionKind,
    private val environmentId: String?,
    private val environmentIds: List<String>,
    private val suggestions: List<String>,
    private val initialLabelColors: Map<String, String>,
    private val coreClient: GoatCoreClient,
    private val preferencesStore: PullRequestListPreferencesStore,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
) {
    private val _uiState = MutableStateFlow(
        PullRequestFilterSearchUiState(
            kind = kind,
            labelColors = initialLabelColors,
        ),
    )
    val uiState: StateFlow<PullRequestFilterSearchUiState> = _uiState.asStateFlow()

    private var started = false
    private var query = ""
    private var sentQuery = ""
    private var hostedValues: List<PullRequestFilterOptions> = emptyList()
    private var seenColors: Map<String, String> = emptyMap()
    private var waiting = false
    private var failed = false
    private var searchJob: Job? = null
    private var debounceJob: Job? = null
    private val searchGeneration = AtomicLong(0L)

    fun start() {
        if (started) return
        started = true
        scope.launch(dispatcher) {
            preferencesStore.state.collect {
                publish()
            }
        }
        runHostSearch("")
    }

    fun updateQuery(next: String) {
        query = next
        debounceJob?.cancel()
        publish()
        val typed = query.trim().take(MAX_QUERY_LEN)
        if (typed == sentQuery) return
        debounceJob = scope.launch(dispatcher) {
            delay(DEBOUNCE_MS)
            sentQuery = typed
            runHostSearch(typed)
        }
    }

    /**
     * Toggles a label (staying on screen) or picks/clears an author.
     * Returns `true` when the screen should navigate back (author selection, matching
     * `PullRequestFilterSearchScreen.tsx:136-143`).
     */
    fun toggleChoice(value: String): Boolean {
        val controls = preferencesStore.state.value.preferences.controlsFor(environmentId)
        if (kind == PullRequestFilterOptionKind.AUTHORS) {
            val current = controls.filters.author
            val nextAuthor = if (current != null && current.equals(value, ignoreCase = true)) null else value
            scope.launch(dispatcher) {
                preferencesStore.updateListFilters { prefs ->
                    val latest = prefs.controlsFor(environmentId)
                    prefs.copy(
                        controls = prefs.controls + (
                            environmentId.orEmpty() to latest.copy(
                                filters = latest.filters.copy(author = nextAuthor),
                            )
                        ),
                    )
                }
            }
            return true
        }
        val selectedLabels = controls.filters.labels?.flatten().orEmpty()
        val nextLabels = PullRequestListLogic.toggledPullRequestLabels(selectedLabels, value)
        scope.launch(dispatcher) {
            preferencesStore.updateListFilters { prefs ->
                val latest = prefs.controlsFor(environmentId)
                prefs.copy(
                    controls = prefs.controls + (
                        environmentId.orEmpty() to latest.copy(
                            filters = latest.filters.copy(
                                labels = nextLabels.takeIf { it.isNotEmpty() }?.map { listOf(it) },
                            ),
                        )
                    ),
                )
            }
        }
        return false
    }

    private fun runHostSearch(queryToSend: String) {
        searchJob?.cancel()
        if (environmentIds.isEmpty()) {
            waiting = false
            failed = false
            hostedValues = emptyList()
            publish()
            return
        }
        val controls = preferencesStore.state.value.preferences.controlsFor(environmentId)
        val input = PullRequestFilterOptionsInput(
            kind = kind,
            projectId = controls.projectId,
            includeUpstream = if (controls.includeUpstream) true else null,
            query = queryToSend.ifEmpty { null },
        )
        val gen = searchGeneration.incrementAndGet()
        waiting = true
        failed = false
        publish()
        searchJob = scope.launch(dispatcher) {
            try {
                val semaphore = Semaphore(MAX_CONCURRENT_HOST_RPCS)
                val results = supervisorScope {
                    environmentIds.map { envId ->
                        async {
                            semaphore.withPermit {
                                try {
                                    coreClient.loadPullRequestFilterOptions(envId, input)
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (error: Throwable) {
                                    CoreValueResult.Failure(
                                        error.message?.takeIf { it.isNotBlank() } ?: "Could not load filter options.",
                                    )
                                }
                            }
                        }
                    }.awaitAll()
                }
                if (gen != searchGeneration.get() || sentQuery != queryToSend) return@launch
                val values = results.mapNotNull { (it as? CoreValueResult.Success)?.value }
                val anyFailed = results.any { it is CoreValueResult.Failure }
                hostedValues = values
                val hostedColors = PullRequestListLogic.pullRequestLabelColors(values.flatMap { it.labels })
                if (hostedColors.isNotEmpty()) {
                    seenColors = seenColors + hostedColors
                }
                waiting = false
                failed = anyFailed
                publish()
            } finally {
                if (gen == searchGeneration.get() && sentQuery == queryToSend && waiting) {
                    waiting = false
                    publish()
                }
            }
        }
    }

    private fun publish() {
        val controls = preferencesStore.state.value.preferences.controlsFor(environmentId)
        val selectedLabels = controls.filters.labels?.flatten().orEmpty()
        val author = controls.filters.author
        val selected = if (kind == PullRequestFilterOptionKind.LABELS) {
            selectedLabels
        } else {
            listOfNotNull(author)
        }
        val typed = query.trim().take(MAX_QUERY_LEN)
        val settled = sentQuery == typed
        val hostedNames = if (settled) {
            hostedValues.flatMap { opts ->
                if (kind == PullRequestFilterOptionKind.LABELS) {
                    opts.labels.map { it.name }
                } else {
                    opts.authors.map { it.login }
                }
            }
        } else {
            emptyList()
        }
        val rows = PullRequestListLogic.pullRequestFilterChoices(
            selected = selected,
            suggestions = suggestions,
            hosted = hostedNames,
            query = query,
        )
        _uiState.value = PullRequestFilterSearchUiState(
            kind = kind,
            query = query,
            rows = rows,
            selected = selected,
            labelColors = seenColors + initialLabelColors,
            waiting = waiting || !settled,
            failed = failed,
        )
    }

    companion object {
        private const val DEBOUNCE_MS = 250L
        private const val MAX_QUERY_LEN = 100
        private const val MAX_CONCURRENT_HOST_RPCS = 4
    }
}

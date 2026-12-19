package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestListInput

/** Complete UI snapshot for [PullRequestsScreen]. */
data class PullRequestListUiState(
    val environments: List<PullRequestEnvironment> = emptyList(),
    val selectedEnvironmentId: String? = null,
    val controls: PullRequestListControls = DEFAULT_PR_LIST_CONTROLS,
    val menuControls: PullRequestListControls = DEFAULT_PR_LIST_CONTROLS,
    val searchOpen: Boolean = false,
    val typedQuery: String = "",
    val debouncedQuery: String = "",
    val entries: List<EnvironmentPullRequestListEntry> = emptyList(),
    val knownAuthors: List<String> = emptyList(),
    val knownLabels: List<String> = emptyList(),
    val labelColors: Map<String, String> = emptyMap(),
    val projects: List<PullRequestProjectOption> = emptyList(),
    val savedViews: List<PullRequestSavedView> = emptyList(),
    val savedViewsStatus: SavedViewsStatus? = null,
    val savedViewsReady: Boolean = true,
    val selectedSavedViewId: String? = null,
    val savedViewsBusy: Boolean = false,
    val isPending: Boolean = true,
    val refreshing: Boolean = false,
    val loadingMore: Boolean = false,
    val hasMore: Boolean = false,
    val loadMoreError: String? = null,
    val errorMessages: List<String> = emptyList(),
    val emptyState: PullRequestListEmptyState? = null,
    val busyRowKey: String? = null,
    val actionError: Pair<String, String>? = null,
    val savedViewAlert: Pair<String, String>? = null,
    val targetEnvironmentIds: List<String> = emptyList(),
)

internal data class PullRequestListTarget(
    val environment: PullRequestEnvironment,
    val input: PullRequestListInput,
)

internal data class FacetMemory(
    val environmentId: String? = null,
    val authors: List<String> = emptyList(),
    val labels: List<String> = emptyList(),
    val labelColors: Map<String, String> = emptyMap(),
)

internal data class ProjectedListSnapshot(
    val uiState: PullRequestListUiState,
    val facetMemory: FacetMemory,
    val selectedSavedViewId: String?,
)

/**
 * Pure projection from cached per-environment pages, stats, errors, and preferences to
 * [PullRequestListUiState]. Mirrors the memoized derivations in `PullRequestsScreen.tsx`.
 */
internal fun projectPullRequestListUiState(
    environments: List<PullRequestEnvironment>,
    environmentsError: String?,
    selectedEnvironmentId: String?,
    controls: PullRequestListControls,
    targets: List<PullRequestListTarget>,
    pagesByEnv: Map<String, PullRequestListPages>,
    errorsByEnv: Map<String, EnvironmentPullRequestListError>,
    statsCacheByEnv: Map<String, PullRequestStatsCache>,
    knownProjects: Collection<PullRequestProjectOption>,
    previousFacets: FacetMemory,
    prefsState: PullRequestListPreferencesState,
    previousSelectedSavedViewId: String?,
    searchOpen: Boolean,
    typedQuery: String,
    debouncedQuery: String,
    savedViewsBusy: Boolean,
    isPending: Boolean,
    refreshing: Boolean,
    loadingMore: Boolean,
    loadMoreError: String?,
    busyRowKey: String?,
    actionError: Pair<String, String>?,
    savedViewAlert: Pair<String, String>?,
): ProjectedListSnapshot {
    val activeTyped = if (searchOpen) typedQuery else ""
    val activeQuery = if (searchOpen) debouncedQuery else ""
    val menuControls = controls.copy(
        filters = PullRequestQuery.menuFilters(PullRequestQuery.parse(activeTyped).filters, controls.filters),
    )
    val connectedIds = targets.filter { it.environment.connected }.map { it.environment.id }.toSet()
    val envLabels = environments.associate { it.id to it.name }

    val sources = targets.mapNotNull { target ->
        val pages = pagesByEnv[target.environment.id] ?: return@mapNotNull null
        val stats = statsCacheByEnv[target.environment.id]?.stats.orEmpty()
        val withStats = pages.copy(
            entries = pages.entries.map { entry ->
                val stat = PullRequestListLogic.pullRequestStatOf(stats, entry)
                if (stat != null && entry.additions + entry.deletions == 0 && stat.additions + stat.deletions > 0) {
                    entry.copy(additions = stat.additions, deletions = stat.deletions)
                } else {
                    entry
                }
            },
        )
        target.environment.id to withStats
    }
    val merged = PullRequestListLogic.mergeEnvironmentPullRequestPages(sources)
    val targetErrors = targets.mapNotNull { errorsByEnv[it.environment.id] }
    val allErrors = merged.errors + targetErrors
    val filteredEntries = PullRequestListLogic.filterPullRequestList(
        entries = merged.entries,
        controls = controls,
        viewers = merged.viewers,
        query = activeQuery,
        localSearchHosts = merged.localSearchHosts,
        connectedEnvironmentIds = connectedIds,
    )

    val currentFacets = PullRequestListLogic.pullRequestListFacets(merged.entries.map { it.entry })
    val nextFacets = if (previousFacets.environmentId != selectedEnvironmentId) {
        FacetMemory(selectedEnvironmentId, currentFacets.authors, currentFacets.labels, currentFacets.labelColors)
    } else {
        FacetMemory(
            environmentId = selectedEnvironmentId,
            authors = PullRequestListLogic.distinctIgnoringCase(previousFacets.authors + currentFacets.authors).sorted(),
            labels = PullRequestListLogic.distinctIgnoringCase(previousFacets.labels + currentFacets.labels).sorted(),
            labelColors = currentFacets.labelColors + previousFacets.labelColors,
        )
    }

    val projects = PullRequestListLogic.pullRequestProjectChoices(
        projects = knownProjects.toList(),
        environmentId = selectedEnvironmentId,
        controls = controls,
        environmentLabels = envLabels,
        servesPullRequests = { id -> environments.any { it.id == id } },
    )

    val scopeNow = PullRequestSavedViewScope(selectedEnvironmentId, controls, activeTyped)
    val matchedView = prefsState.savedViews.firstOrNull { it.id == previousSelectedSavedViewId }
        ?: prefsState.savedViews.firstOrNull { pullRequestViewMatches(it, scopeNow) }
    val nextSelectedSavedViewId = when {
        previousSelectedSavedViewId == null && matchedView != null -> matchedView.id
        previousSelectedSavedViewId != null && prefsState.savedViews.none { it.id == previousSelectedSavedViewId } ->
            matchedView?.id
        else -> previousSelectedSavedViewId
    }

    val hasMore = targets.any { target ->
        target.environment.connected &&
            pagesByEnv[target.environment.id]?.let {
                PullRequestListLogic.nextPullRequestListInput(it, target.input) != null
            } == true
    }

    val errorMessages = PullRequestListLogic.pullRequestListErrorMessages(allErrors, envLabels)
    val topError = environmentsError
        ?: PullRequestListLogic.pullRequestListErrorMessages(targetErrors, envLabels, includeErrorLabels = false)
            .joinToString("\n").ifEmpty { null }
        ?: errorMessages.joinToString("\n").ifEmpty { null }

    val emptyState = if (isPending || filteredEntries.isNotEmpty()) {
        null
    } else {
        PullRequestListActions.resolveEmptyState(
            emptyError = topError,
            hasTargets = targets.isNotEmpty(),
            hasConnectedTargets = connectedIds.isNotEmpty(),
            loadedSourceCount = merged.loadedSourceCount,
            hasProviders = merged.hasProviders,
            projectScoped = controls.projectId != null,
            hasQuery = activeQuery.isNotEmpty(),
        )
    }

    val uiState = PullRequestListUiState(
        environments = environments,
        selectedEnvironmentId = selectedEnvironmentId,
        controls = controls,
        menuControls = menuControls,
        searchOpen = searchOpen,
        typedQuery = typedQuery,
        debouncedQuery = debouncedQuery,
        entries = filteredEntries,
        knownAuthors = nextFacets.authors,
        knownLabels = nextFacets.labels,
        labelColors = nextFacets.labelColors,
        projects = projects,
        savedViews = prefsState.savedViews,
        savedViewsStatus = prefsState.savedViewsStatus,
        savedViewsReady = prefsState.ready,
        selectedSavedViewId = nextSelectedSavedViewId,
        savedViewsBusy = savedViewsBusy,
        isPending = isPending,
        refreshing = refreshing,
        loadingMore = loadingMore,
        hasMore = hasMore,
        loadMoreError = loadMoreError,
        errorMessages = if (filteredEntries.isNotEmpty()) errorMessages else emptyList(),
        emptyState = emptyState,
        busyRowKey = busyRowKey,
        actionError = actionError,
        savedViewAlert = savedViewAlert,
        targetEnvironmentIds = targets.map { it.environment.id },
    )
    return ProjectedListSnapshot(uiState, nextFacets, nextSelectedSavedViewId)
}

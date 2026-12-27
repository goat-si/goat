package si.goat.mobile.features.threads.list

import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetSelectionState
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.storage.ThreadsShelfPreferences
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.fleetMachines

internal data class ThreadsLocalState(
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val debouncedSearchQuery: String = searchQuery,
    val isSearchPending: Boolean = false,
    val searchFailed: Boolean = false,
    val searchHasMore: Boolean = false,
    val searchHiddenCount: Int = 0,
    val searchMatchesByThreadId: Map<String, ThreadMessageSearchMatch> = emptyMap(),
    val settledLimit: Int = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
    val priorityHolds: Map<String, Boolean> = emptyMap(),
    val priorityReleases: Set<String> = emptySet(),
    val isLoadingMore: Boolean = false,
    val isLoadMoreFailed: Boolean = false,
    val indexHasMore: Boolean? = null,
    val indexHiddenCount: Int = 0,
    val isRefreshing: Boolean = false,
    val feedbackMessage: String? = null,
    val botsFoldExpanded: Boolean = false,
)

/**
 * Heavy-projection local inputs (fed into the `Dispatchers.Default` partition pipeline).
 * Intentionally excludes raw keystroke `searchQuery`, `isSearchOpen`, `isSearchPending`,
 * `isRefreshing`, and `feedbackMessage` so typing and transient chrome updates never trigger
 * 1,000-thread re-partitioning or `buildThreadProjectOptions`.
 */
internal data class ThreadsPartitionLocalState(
    val debouncedSearchQuery: String = "",
    val searchFailed: Boolean = false,
    val searchHasMore: Boolean = false,
    val searchHiddenCount: Int = 0,
    val searchMatchesByThreadId: Map<String, ThreadMessageSearchMatch> = emptyMap(),
    /** Names of the machines that did not answer the search. */
    val searchUnavailableHosts: List<String> = emptyList(),
    val settledLimit: Int = THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
    val priorityReleaseVersions: Map<String, Long> = emptyMap(),
    val isLoadingMore: Boolean = false,
    val isLoadMoreFailed: Boolean = false,
    val indexHasMore: Boolean? = null,
    val indexHiddenCount: Int = 0,
    val botsFoldExpanded: Boolean = false,
    /** Counts the times a kept bot thread was due to leave the fold, which projects the list again. */
    val botsFoldReleases: Int = 0,
    /** How many quiet threads each project of the project view lists. */
    val projectLimits: Map<String, Int> = emptyMap(),
)

/** Lightweight UI chrome state overlaid in O(1) without re-running thread partitioning. */
internal data class ThreadsChromeState(
    val isSearchOpen: Boolean = false,
    val searchQuery: String = "",
    val isSearchPending: Boolean = false,
    val isRefreshing: Boolean = false,
    val feedbackMessage: String? = null,
    val botsFoldExpanded: Boolean = false,
)

/** Subset of [WorkspaceSnapshot] that affects Threads projection (ignores Inbox/Bots/Library churn). */
internal data class ThreadsWorkspaceProjectionSlice(
    val connectionState: CoreConnectionState,
    val isOffline: Boolean,
    val isLoading: Boolean,
    val awaitsThreads: Boolean,
    val hosts: List<HostConnectionSummary>,
    val threads: List<ThreadSummary>,
    val bots: List<si.goat.mobile.core.models.BotSummary>,
    val threadPagination: ThreadPageCursor,
) {
    companion object {
        fun from(snapshot: WorkspaceSnapshot): ThreadsWorkspaceProjectionSlice =
            ThreadsWorkspaceProjectionSlice(
                connectionState = snapshot.connectionState,
                isOffline = snapshot.isOffline,
                isLoading = snapshot.isLoading,
                awaitsThreads = snapshot.awaitsThreads,
                hosts = snapshot.hosts,
                threads = snapshot.threads,
                bots = snapshot.bots,
                threadPagination = snapshot.threadPagination,
            )
    }
}

internal data class ThreadsSeamSnapshot(
    val projects: List<PaletteProject> = emptyList(),
    val terminals: List<ThreadsTerminalSummary>? = null,
    val shellSummaryCounts: Map<String, ThreadsShellMachineCounts> = emptyMap(),
)

internal data class ThreadsFilterInputs(
    val fleet: FleetSelectionState,
    val projectKey: String?,
    val tabFilter: ThreadsTabFilter,
    val hubId: String?,
    val shelves: ThreadsShelfPreferences,
    val settings: ThreadListSettings = ThreadListSettings(),
)

internal data class ThreadsPartitionFilterInputs(
    val selectedMachineId: String?,
    val projectKey: String?,
    val shelves: ThreadsShelfPreferences,
    val groupingMode: SettingsProjectGrouping = SettingsProjectGrouping.REPOSITORY,
    val settings: ThreadListSettings = ThreadListSettings(),
)

internal data class ThreadsListSeamInputs(
    val metadata: Map<String, ThreadListItemMetadata>,
    val drafts: List<PendingThreadDraft>,
    val seam: ThreadsSeamSnapshot,
    val rowActions: ThreadsRowActionsUiState = ThreadsRowActionsUiState(),
)

internal data class ThreadsPartitionSeamInputs(
    val metadata: Map<String, ThreadListItemMetadata>,
    val drafts: List<PendingThreadDraft>,
    val projects: List<PaletteProject>,
    val launched: LaunchedSlice = LaunchedSlice(),
    val fill: MainListFill = MainListFill(),
)

/** Everything one projection of the thread list reads. */
internal class ThreadsProjectionInputs(
    val workspace: ThreadsWorkspaceProjectionSlice,
    val filters: ThreadsPartitionFilterInputs,
    val localState: ThreadsPartitionLocalState,
    val seams: ThreadsPartitionSeamInputs,
) {
    /** What the person chose, and the connection and loading states that decide which screen shows. */
    fun urgentKey(): Any = listOf(
        filters, localState, workspace.connectionState, workspace.isOffline, workspace.isLoading, workspace.awaitsThreads, workspace.threads.isEmpty(),
    )
}

internal data class ThreadsUiProjection(
    val uiState: ThreadsUiState,
    val partition: ThreadListV2PartitionResult,
)

internal data class ThreadsHeavyProjection(
    val workspace: ThreadsWorkspaceProjectionSlice,
    val fleetMachines: List<si.goat.mobile.core.transport.FleetMachine>,
    val selectedMachineId: String?,
    val selectedProjectKey: String?,
    val shelves: ThreadsShelfPreferences,
    val settings: ThreadListSettings,
    val projectGrouping: ThreadProjectGrouping,
    val availableProjects: List<ThreadProjectOption>,
    val metadataByThreadId: Map<String, ThreadListItemMetadata>,
    val partition: ThreadListV2PartitionResult,
    val hasMorePages: Boolean,
    val isLoadingMore: Boolean,
    val searchFailed: Boolean,
    val searchUnavailableHosts: List<String>,
    val hasPrioritySeam: Boolean,
    val availableActionCalls: Set<ThreadListActionCall>,
)

package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadSummary

class ThreadsViewModel(
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    private data class LocalThreadsState(
        val searchQuery: String = "",
        val groupingMode: ThreadGroupingMode = ThreadGroupingMode.BY_PROJECT,
        val statusFilter: ThreadStatusFilter = ThreadStatusFilter.ACTIVE,
        val selectedMachine: String? = null,
        val ownedAgentsOnly: Boolean = false,
        val isLoadingMore: Boolean = false,
        val undoArchive: UndoArchiveState? = null,
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(LocalThreadsState())

    val uiState: StateFlow<ThreadsUiState> = combine(
        coreClient.workspace,
        local,
    ) { workspace, localState ->
        val machines = workspace.threads
            .map { it.environmentName }
            .filter { it.isNotBlank() }
            .distinct()
            .sorted()
        val effectiveMachine = localState.selectedMachine?.takeIf { it in machines }
        val filtered = projectThreads(
            threads = workspace.threads,
            query = localState.searchQuery,
            statusFilter = localState.statusFilter,
            selectedMachine = effectiveMachine,
            ownedAgentsOnly = localState.ownedAgentsOnly,
        )
        ThreadsUiState(
            connectionState = workspace.connectionState,
            isLoading = workspace.isLoading,
            searchQuery = localState.searchQuery,
            groupingMode = localState.groupingMode,
            statusFilter = localState.statusFilter,
            selectedMachine = effectiveMachine,
            ownedAgentsOnly = localState.ownedAgentsOnly,
            availableMachines = machines,
            allThreads = workspace.threads,
            flatThreads = filtered,
            projectGroups = groupThreadsByProject(filtered),
            hasMorePages = workspace.threadPagination.hasMore,
            isLoadingMore = localState.isLoadingMore,
            undoArchive = localState.undoArchive,
            feedbackMessage = localState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = ThreadsUiState(
            connectionState = coreClient.workspace.value.connectionState,
            allThreads = coreClient.workspace.value.threads,
            hasMorePages = coreClient.workspace.value.threadPagination.hasMore,
        ),
    )

    fun updateSearchQuery(query: String) {
        local.update { it.copy(searchQuery = query) }
    }

    fun setGroupingMode(mode: ThreadGroupingMode) {
        local.update { it.copy(groupingMode = mode) }
    }

    fun toggleGroupingMode() {
        local.update { current ->
            val next = if (current.groupingMode == ThreadGroupingMode.BY_PROJECT) {
                ThreadGroupingMode.FLAT
            } else {
                ThreadGroupingMode.BY_PROJECT
            }
            current.copy(groupingMode = next)
        }
    }

    fun setStatusFilter(filter: ThreadStatusFilter) {
        local.update { it.copy(statusFilter = filter) }
    }

    fun selectMachine(machineName: String?) {
        local.update { it.copy(selectedMachine = machineName) }
    }

    fun toggleOwnedAgentsOnly() {
        local.update { it.copy(ownedAgentsOnly = !it.ownedAgentsOnly) }
    }

    fun openArchivedView() {
        local.update {
            it.copy(
                searchQuery = "",
                statusFilter = ThreadStatusFilter.ARCHIVED,
                selectedMachine = null,
                ownedAgentsOnly = false,
            )
        }
    }

    fun resetFilters() {
        local.update {
            it.copy(
                searchQuery = "",
                statusFilter = ThreadStatusFilter.ACTIVE,
                selectedMachine = null,
                ownedAgentsOnly = false,
            )
        }
    }

    fun togglePin(threadId: String) {
        scope.launch {
            when (val result = coreClient.toggleThreadPin(threadId)) {
                CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun setArchived(thread: ThreadSummary, archived: Boolean) {
        scope.launch {
            when (val result = coreClient.setThreadArchived(thread.id, archived)) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(
                        undoArchive = UndoArchiveState(
                            threadId = thread.id,
                            title = thread.title,
                            wasArchived = archived,
                            wasPinnedBeforeChange = thread.isPinned,
                        ),
                        feedbackMessage = null,
                    )
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun undoLastArchiveChange() {
        val pending = local.value.undoArchive ?: return
        scope.launch {
            when (val result = coreClient.setThreadArchived(pending.threadId, !pending.wasArchived)) {
                CoreActionResult.Accepted -> {
                    if (pending.wasArchived && pending.wasPinnedBeforeChange) {
                        val restored = coreClient.workspace.value.threads.find { it.id == pending.threadId }
                        if (restored != null && !restored.isPinned) {
                            coreClient.toggleThreadPin(pending.threadId)
                        }
                    }
                    local.update { it.copy(undoArchive = null, feedbackMessage = null) }
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun dismissUndoArchive() {
        local.update { it.copy(undoArchive = null) }
    }

    fun loadMore() {
        if (local.value.isLoadingMore) return
        scope.launch {
            local.update { it.copy(isLoadingMore = true) }
            when (val result = coreClient.loadMoreThreads()) {
                CoreActionResult.Accepted -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = null)
                }
                is CoreActionResult.Unavailable -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = result.reason)
                }
                is CoreActionResult.Rejected -> local.update {
                    it.copy(isLoadingMore = false, feedbackMessage = result.message)
                }
                is CoreActionResult.QueuedOffline -> local.update { it.copy(isLoadingMore = false) }
            }
        }
    }

    fun refresh() {
        scope.launch {
            try {
                when (val result = coreClient.refreshWorkspace()) {
                    CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                    is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
                    is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                    is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                }
            } catch (ce: CancellationException) {
                throw ce
            } catch (t: Throwable) {
                val detail = t.message?.trim()?.takeIf { it.isNotEmpty() } ?: "Unable to refresh threads."
                local.update { it.copy(feedbackMessage = detail) }
            }
        }
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }
}

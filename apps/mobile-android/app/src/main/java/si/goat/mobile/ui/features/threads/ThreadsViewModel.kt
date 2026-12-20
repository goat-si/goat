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
        val isSearchOpen: Boolean = false,
        val searchQuery: String = "",
        val groupingMode: ThreadGroupingMode = ThreadGroupingMode.BY_PROJECT,
        val showProjectSections: Boolean = false,
        val statusFilter: ThreadStatusFilter = ThreadStatusFilter.ACTIVE,
        val selectedMachine: String? = null,
        val selectedProject: String? = null,
        val ownedAgentsOnly: Boolean = false,
        val terminalsFilterSelected: Boolean = false,
        val snoozedThreadIds: Set<String> = emptySet(),
        val isLoadingMore: Boolean = false,
        val undoArchive: UndoArchiveState? = null,
        val undoSnooze: UndoSnoozeState? = null,
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(LocalThreadsState())

    val uiState: StateFlow<ThreadsUiState> = combine(
        coreClient.workspace,
        local,
    ) { workspace, localState ->
        val machines = (workspace.threads.map { it.environmentName } + workspace.hosts.map { it.name })
            .filter { it.isNotBlank() }
            .distinct()
            .sorted()
        val effectiveMachine = localState.selectedMachine?.takeIf { it in machines }
        val projects = workspace.threads
            .filter { !it.isArchived }
            .filter { effectiveMachine == null || it.environmentName == effectiveMachine }
            .map { it.projectName.trim() }
            .filter { it.isNotEmpty() }
            .distinct()
            .sorted()
        val effectiveProject = when (localState.selectedProject) {
            null -> null
            NO_PROJECT_FILTER_KEY -> NO_PROJECT_FILTER_KEY
            in projects -> localState.selectedProject
            else -> null
        }
        val filtered = projectThreads(
            threads = workspace.threads,
            query = localState.searchQuery,
            statusFilter = localState.statusFilter,
            selectedMachine = effectiveMachine,
            ownedAgentsOnly = localState.ownedAgentsOnly,
            selectedProject = effectiveProject,
            snoozedThreadIds = localState.snoozedThreadIds,
        )
        ThreadsUiState(
            connectionState = workspace.connectionState,
            isLoading = workspace.isLoading,
            isSearchOpen = localState.isSearchOpen,
            searchQuery = localState.searchQuery,
            groupingMode = localState.groupingMode,
            showProjectSections = localState.showProjectSections,
            statusFilter = localState.statusFilter,
            selectedMachine = effectiveMachine,
            selectedProject = effectiveProject,
            ownedAgentsOnly = localState.ownedAgentsOnly,
            terminalsFilterSelected = localState.terminalsFilterSelected,
            activeTerminalCount = 0,
            availableMachines = machines,
            availableProjects = projects,
            hosts = workspace.hosts,
            needsYouCount = workspace.needsYouCount,
            allThreads = workspace.threads,
            flatThreads = filtered,
            projectGroups = groupThreadsByProject(filtered),
            pendingInboxKindByThreadId = mapPendingInboxKindByThread(workspace.inboxItems),
            hasMorePages = workspace.threadPagination.hasMore,
            isLoadingMore = localState.isLoadingMore,
            undoArchive = localState.undoArchive,
            undoSnooze = localState.undoSnooze,
            feedbackMessage = localState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = ThreadsUiState(
            connectionState = coreClient.workspace.value.connectionState,
            hosts = coreClient.workspace.value.hosts,
            needsYouCount = coreClient.workspace.value.needsYouCount,
            allThreads = coreClient.workspace.value.threads,
            hasMorePages = coreClient.workspace.value.threadPagination.hasMore,
        ),
    )

    fun toggleSearchOpen() {
        local.update { current ->
            if (current.isSearchOpen) {
                current.copy(isSearchOpen = false, searchQuery = "")
            } else {
                current.copy(isSearchOpen = true, terminalsFilterSelected = false)
            }
        }
    }

    fun closeSearch() {
        local.update { it.copy(isSearchOpen = false, searchQuery = "") }
    }

    fun updateSearchQuery(query: String) {
        local.update { it.copy(searchQuery = query) }
    }

    fun setGroupingMode(mode: ThreadGroupingMode) {
        local.update {
            it.copy(
                groupingMode = mode,
                showProjectSections = mode == ThreadGroupingMode.BY_PROJECT,
            )
        }
    }

    fun toggleGroupingMode() {
        local.update { current ->
            val next = if (current.groupingMode == ThreadGroupingMode.BY_PROJECT) {
                ThreadGroupingMode.FLAT
            } else {
                ThreadGroupingMode.BY_PROJECT
            }
            current.copy(
                groupingMode = next,
                showProjectSections = next == ThreadGroupingMode.BY_PROJECT,
            )
        }
    }

    fun setShowProjectSections(show: Boolean) {
        local.update {
            it.copy(
                showProjectSections = show,
                groupingMode = if (show) ThreadGroupingMode.BY_PROJECT else ThreadGroupingMode.FLAT,
            )
        }
    }

    fun setStatusFilter(filter: ThreadStatusFilter) {
        local.update { it.copy(statusFilter = filter, terminalsFilterSelected = false) }
    }

    fun selectMachine(machineName: String?) {
        local.update { it.copy(selectedMachine = machineName) }
    }

    fun selectProject(projectKey: String?) {
        local.update { it.copy(selectedProject = projectKey) }
    }

    fun toggleOwnedAgentsOnly() {
        local.update { it.copy(ownedAgentsOnly = !it.ownedAgentsOnly) }
    }

    fun toggleTerminalsFilter() {
        local.update { it.copy(terminalsFilterSelected = !it.terminalsFilterSelected) }
    }

    fun openArchivedView() {
        local.update {
            it.copy(
                isSearchOpen = false,
                searchQuery = "",
                statusFilter = ThreadStatusFilter.ARCHIVED,
                selectedMachine = null,
                selectedProject = null,
                ownedAgentsOnly = false,
                terminalsFilterSelected = false,
            )
        }
    }

    fun resetFilters() {
        local.update {
            it.copy(
                searchQuery = "",
                statusFilter = ThreadStatusFilter.ACTIVE,
                selectedMachine = null,
                selectedProject = null,
                ownedAgentsOnly = false,
                terminalsFilterSelected = false,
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
                        undoSnooze = null,
                        feedbackMessage = null,
                    )
                }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> Unit
            }
        }
    }

    fun settleThread(thread: ThreadSummary) {
        setArchived(thread, archived = !thread.isArchived)
    }

    fun snoozeThread(thread: ThreadSummary, preset: ThreadSnoozePreset) {
        scope.launch {
            val linkedInbox = coreClient.workspace.value.inboxItems
                .firstOrNull { it.threadId == thread.id }
            var queuedFeedback: String? = null
            if (linkedInbox != null) {
                when (val result = coreClient.snoozeInboxItem(linkedInbox.id, preset.durationLabel)) {
                    CoreActionResult.Accepted -> Unit
                    is CoreActionResult.Unavailable -> {
                        local.update { it.copy(feedbackMessage = result.reason) }
                        return@launch
                    }
                    is CoreActionResult.Rejected -> {
                        local.update { it.copy(feedbackMessage = result.message) }
                        return@launch
                    }
                    is CoreActionResult.QueuedOffline -> {
                        queuedFeedback = result.message
                    }
                }
            }
            local.update {
                it.copy(
                    snoozedThreadIds = it.snoozedThreadIds + thread.id,
                    undoSnooze = UndoSnoozeState(
                        threadId = thread.id,
                        title = thread.title,
                        durationLabel = preset.label,
                        linkedInboxItemId = linkedInbox?.id,
                    ),
                    undoArchive = null,
                    feedbackMessage = queuedFeedback,
                )
            }
        }
    }

    fun undoLastSnooze() {
        val pending = local.value.undoSnooze ?: return
        scope.launch {
            val inboxId = pending.linkedInboxItemId
            if (inboxId != null) {
                coreClient.unsnoozeInboxItem(inboxId)
            }
            local.update {
                it.copy(
                    snoozedThreadIds = it.snoozedThreadIds - pending.threadId,
                    undoSnooze = null,
                    feedbackMessage = null,
                )
            }
        }
    }

    fun dismissUndoSnooze() {
        local.update { it.copy(undoSnooze = null) }
    }

    fun markAllRead() {
        scope.launch {
            when (val result = coreClient.markAllInboxRead()) {
                CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = null) }
                is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
                is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
                is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
            }
        }
    }

    fun notifyCopied(message: String) {
        local.update { it.copy(feedbackMessage = message) }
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

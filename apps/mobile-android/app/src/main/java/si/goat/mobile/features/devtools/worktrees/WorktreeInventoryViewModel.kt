package si.goat.mobile.features.devtools.worktrees

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult

/** A removal waiting for the person's answer; [force] is the second question, after the host found unsaved work. */
data class WorktreeRemovalPrompt(val row: WorktreeInventoryRow, val force: Boolean)

data class WorktreeInventoryUiState(
    val isLoading: Boolean = false,
    val errorMessage: String? = null,
    val inventory: WorktreeInventory? = null,
    val filter: WorktreeInventoryFilter = WorktreeInventoryFilter.ALL,
    val threadWorkspaceStatus: ThreadWorkspaceStatus? = null,
    val isLoadingWorkspaceStatus: Boolean = false,
    val removalPrompt: WorktreeRemovalPrompt? = null,
    val removingPath: String? = null,
    val removalErrors: Map<String, String> = emptyMap(),
    val query: String = "",
) {
    val visibleWorktrees: List<WorktreeInventoryRow>
        get() {
            val rows = inventory?.worktrees.orEmpty()
            val inFilter = when (filter) {
                WorktreeInventoryFilter.ALL -> rows
                WorktreeInventoryFilter.MANAGED -> rows.filter { it.managed }
                WorktreeInventoryFilter.DIRTY -> rows.filter { (it.dirtyCount ?: 0) > 0 }
                WorktreeInventoryFilter.CLEANUP_PLANNED -> rows.filter { it.cleanup?.planned == true }
            }
            return inFilter.filter { it.matches(query) }
        }
}

/** ViewModel backing [WorktreeInventoryScreen] (`list_worktrees`, `get_thread_workspace_status`, `remove_worktree`). */
class WorktreeInventoryViewModel(
    private val hostCalls: WorktreeInventoryHostCalls,
    private val environmentId: String? = null,
    private val repoPath: String? = null,
    private val scope: CoroutineScope? = null,
    private val thread: WorktreeThreadScope? = null,
) : ViewModel() {

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(WorktreeInventoryUiState())
    val uiState: StateFlow<WorktreeInventoryUiState> = _uiState.asStateFlow()

    val isRelayed: Boolean get() = thread?.relayed == true

    private var loadGeneration = 0L
    private var workspaceStatusGeneration = 0L

    fun selectFilter(filter: WorktreeInventoryFilter) {
        _uiState.update { it.copy(filter = filter) }
    }

    fun setQuery(query: String) {
        _uiState.update { it.copy(query = query) }
    }

    fun inspectOwnThread() {
        thread?.let { inspectThreadWorkspace(it.environmentId, it.threadId) }
    }

    /** Asks before removing the worktree of the thread this list was opened from. */
    fun requestOwnRemoval() {
        val status = _uiState.value.threadWorkspaceStatus ?: return
        val path = status.worktreePath ?: return
        if (thread == null || status.state != ThreadWorkspaceState.PRESENT) return
        requestRemoval(WorktreeInventoryRow(path = path, repository = "", branch = status.branch, managed = true))
    }

    fun dismissError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun load() {
        inspectOwnThread()
        if (isRelayed) return
        val gen = ++loadGeneration
        _uiState.update { it.copy(isLoading = true, errorMessage = null) }
        activeScope.launch {
            val res = hostCalls.listWorktrees(environmentId = environmentId, repoPath = repoPath)
            if (gen != loadGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isLoading = false, errorMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(isLoading = false, errorMessage = null, inventory = res.value)
                }
            }
        }
    }

    fun requestRemoval(row: WorktreeInventoryRow) {
        if (!row.removable || _uiState.value.removingPath != null) return
        _uiState.update { it.copy(removalPrompt = WorktreeRemovalPrompt(row, force = false)) }
    }

    fun dismissRemoval() {
        _uiState.update { it.copy(removalPrompt = null) }
    }

    /** Removes the prompted worktree. Unsaved work asks once more; any other refusal stays on its row (web parity). */
    fun confirmRemoval() {
        val prompt = _uiState.value.removalPrompt ?: return
        if (_uiState.value.removingPath != null) return
        val path = prompt.row.path
        _uiState.update { it.copy(removalPrompt = null, removingPath = path, removalErrors = it.removalErrors - path) }
        activeScope.launch {
            val res = try {
                if (thread?.relayed == true) hostCalls.removeThreadWorktree(thread.environmentId, thread.threadId, prompt.force)
                else hostCalls.removeWorktree(environmentId, path, prompt.force)
            } finally {
                _uiState.update { it.copy(removingPath = null) }
            }
            when (res) {
                is CoreValueResult.Success -> {
                    if (res.value.removed) {
                        _uiState.update { state ->
                            state.copy(inventory = state.inventory?.let { inv -> inv.copy(worktrees = inv.worktrees.filterNot { it.path == path }) })
                        }
                    }
                    load()
                }
                is CoreValueResult.Failure -> if (res.errorCode == WorktreeInventoryHostCalls.REASON_UNSAVED_WORK && !prompt.force) {
                    _uiState.update { it.copy(removalPrompt = prompt.copy(force = true)) }
                } else {
                    _uiState.update { it.copy(removalErrors = it.removalErrors + (path to res.message)) }
                    // A lost answer can hide a finished removal, so read the list again.
                    if (res.isUnavailable) load()
                }
            }
        }
    }

    fun inspectThreadWorkspace(targetEnvId: String, threadId: String) {
        val gen = ++workspaceStatusGeneration
        _uiState.update { it.copy(isLoadingWorkspaceStatus = true, errorMessage = null) }
        activeScope.launch {
            val res = hostCalls.getThreadWorkspaceStatus(targetEnvId, threadId)
            if (gen != workspaceStatusGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isLoadingWorkspaceStatus = false, errorMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(isLoadingWorkspaceStatus = false, threadWorkspaceStatus = res.value)
                }
            }
        }
    }
}

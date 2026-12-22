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

data class WorktreeInventoryUiState(
    val isLoading: Boolean = false,
    val errorMessage: String? = null,
    val inventory: WorktreeInventory? = null,
    val filter: WorktreeInventoryFilter = WorktreeInventoryFilter.ALL,
    val threadWorkspaceStatus: ThreadWorkspaceStatus? = null,
    val isLoadingWorkspaceStatus: Boolean = false,
) {
    val visibleWorktrees: List<WorktreeInventoryRow>
        get() {
            val rows = inventory?.worktrees.orEmpty()
            return when (filter) {
                WorktreeInventoryFilter.ALL -> rows
                WorktreeInventoryFilter.MANAGED -> rows.filter { it.managed }
                WorktreeInventoryFilter.DIRTY -> rows.filter { (it.dirtyCount ?: 0) > 0 }
                WorktreeInventoryFilter.CLEANUP_PLANNED -> rows.filter { it.cleanup?.planned == true }
            }
        }
}

/** ViewModel backing [WorktreeInventoryScreen] (`list_worktrees` + `get_thread_workspace_status`). */
class WorktreeInventoryViewModel(
    private val hostCalls: WorktreeInventoryHostCalls,
    private val environmentId: String? = null,
    private val repoPath: String? = null,
    private val scope: CoroutineScope? = null,
) : ViewModel() {

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(WorktreeInventoryUiState())
    val uiState: StateFlow<WorktreeInventoryUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L
    private var workspaceStatusGeneration = 0L

    fun selectFilter(filter: WorktreeInventoryFilter) {
        _uiState.update { it.copy(filter = filter) }
    }

    fun dismissError() {
        _uiState.update { it.copy(errorMessage = null) }
    }

    fun load() {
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

package si.goat.mobile.features.settingssuite

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.settings.M4CResult

data class ScheduledTaskAlertDialog(
    val title: String,
    val message: String,
)

data class SettingsScheduledTaskEditorUiState(
    val loading: Boolean = false,
    val loaded: Boolean = false,
    val loadError: String? = null,
    val catalog: ScheduledTaskEditorCatalog = ScheduledTaskEditorCatalog(),
    val environmentId: String? = null,
    val environmentLabel: String = "",
    val initialDraft: ScheduledTaskDraft? = null,
    val draft: ScheduledTaskDraft? = null,
    val editingTaskId: String? = null,
    val taskMissing: Boolean = false,
    val saving: Boolean = false,
    val acting: Boolean = false,
    val rotatingWebhook: Boolean = false,
    val saveCompletions: Int = 0,
    val deleteCompletions: Int = 0,
    val statusNotice: String? = null,
    val alertDialog: ScheduledTaskAlertDialog? = null,
    val pendingDeleteTitle: String? = null,
    val pendingRotateConfirm: Boolean = false,
    val pendingDiscardConfirm: Boolean = false,
    val branches: List<ScheduledTaskBranchOption> = emptyList(),
    val branchesLoading: Boolean = false,
    val branchesError: String? = null,
    val branchQuery: String = "",
) {
    val activeEnvironment: ScheduledTaskEnvironmentCatalog?
        get() = catalog.environments.firstOrNull { it.environmentId == environmentId }

    val availableProjects: List<ScheduledTaskProjectOption>
        get() = activeEnvironment?.projects.orEmpty()

    val availableModels: List<ScheduledTaskModelOption>
        get() = activeEnvironment?.models.orEmpty()

    val environmentUnavailable: Boolean
        get() = environmentId != null && activeEnvironment == null

    val hasChanges: Boolean
        get() = initialDraft != null && draft != null && hasScheduledTaskDraftChanges(initialDraft, draft)

    val resolvedBaseBranch: String
        get() {
            val current = draft?.baseRef?.trim().orEmpty()
            if (current.isNotEmpty()) return current
            val project = availableProjects.firstOrNull { it.id == draft?.projectId }
            return project?.defaultBranch ?: "main"
        }
}

/**
 * Shared editor ViewModel across SettingsScheduledTaskNew, SettingsScheduledTaskEdit,
 * SettingsScheduledTaskBranch, and SettingsScheduledTaskModel (RN useScheduledTaskEditor).
 */
class SettingsScheduledTaskEditorViewModel(
    private val service: SettingsSuiteService = UnconfiguredSettingsSuiteService(),
) : ViewModel() {
    private val state = MutableStateFlow(SettingsScheduledTaskEditorUiState())
    val uiState: StateFlow<SettingsScheduledTaskEditorUiState> = state.asStateFlow()

    /** Each open starts a new session; a load answer from an older session is dropped (review round 1 #2). */
    private var loadSession = 0
    private var loadJob: Job? = null
    private var branchRequest = 0

    fun openNew() {
        val current = state.value
        if (current.loaded && current.draft != null && current.draft.task == null && current.editingTaskId == null) {
            return
        }
        state.update {
            it.copy(
                draft = null,
                initialDraft = null,
                loading = true,
                loadError = null,
                editingTaskId = null,
                taskMissing = false,
                statusNotice = null,
                alertDialog = null,
                pendingDeleteTitle = null,
                pendingDiscardConfirm = false,
            )
        }
        val session = startLoadSession()
        loadJob = viewModelScope.launch {
            val result = service.loadScheduledTaskEditorData()
            if (session != loadSession) return@launch
            when (result) {
                is M4CResult.Success -> {
                    val catalog = result.value
                    val env = catalog.environments.firstOrNull()
                    val draft = env?.let { draftForEnvironment(it) }
                    state.update {
                        it.copy(
                            loading = false,
                            loaded = true,
                            catalog = catalog,
                            environmentId = env?.environmentId,
                            environmentLabel = env?.label.orEmpty(),
                            initialDraft = draft,
                            draft = draft,
                        )
                    }
                }
                is M4CResult.Failure -> state.update {
                    it.copy(loading = false, loaded = true, loadError = result.error.message)
                }
            }
        }
    }

    /**
     * The open draft belongs to the route being edited and is not loading: only then may it be saved, run,
     * deleted or rotated (a New draft has no task and no editing id).
     */
    private fun SettingsScheduledTaskEditorUiState.isCurrentSession(): Boolean =
        !loading && draft != null && draft.task?.id == editingTaskId

    private fun startLoadSession(): Int {
        loadJob?.cancel()
        branchRequest++
        return ++loadSession
    }

    fun openEdit(taskId: String?, environmentIdHint: String? = null) {
        if (taskId.isNullOrBlank()) {
            state.update { it.copy(loaded = true, loading = false, draft = null, taskMissing = true) }
            return
        }
        val current = state.value
        if (current.loaded && current.editingTaskId == taskId && current.draft?.task?.id == taskId) {
            return
        }
        state.update {
            it.copy(
                loading = true,
                loadError = null,
                editingTaskId = taskId,
                // A new route never shows (or acts on) the previous task while its own load runs (review round 2).
                draft = null,
                initialDraft = null,
                taskMissing = false,
                statusNotice = null,
                alertDialog = null,
                pendingDeleteTitle = null,
                pendingDiscardConfirm = false,
            )
        }
        val session = startLoadSession()
        loadJob = viewModelScope.launch {
            val result = service.loadScheduledTaskEditorData()
            if (session != loadSession || state.value.editingTaskId != taskId) return@launch
            when (result) {
                is M4CResult.Success -> {
                    val catalog = result.value
                    val task = catalog.tasks.firstOrNull { candidate ->
                        candidate.id == taskId && (environmentIdHint == null || candidate.environmentId == environmentIdHint)
                    } ?: catalog.tasks.firstOrNull { it.id == taskId }
                    if (task == null) {
                        state.update {
                            it.copy(
                                loading = false,
                                loaded = true,
                                catalog = catalog,
                                draft = null,
                                initialDraft = null,
                                taskMissing = true,
                            )
                        }
                    } else {
                        val env = catalog.environments.firstOrNull { it.environmentId == task.environmentId }
                        val draft = editScheduledTaskDraft(task)
                        state.update {
                            it.copy(
                                loading = false,
                                loaded = true,
                                catalog = catalog,
                                environmentId = task.environmentId,
                                environmentLabel = env?.label ?: task.environmentId,
                                initialDraft = draft,
                                draft = draft,
                                taskMissing = false,
                            )
                        }
                    }
                }
                is M4CResult.Failure -> state.update {
                    it.copy(loading = false, loaded = true, loadError = result.error.message)
                }
            }
        }
    }

    private fun draftForEnvironment(env: ScheduledTaskEnvironmentCatalog): ScheduledTaskDraft {
        val project = env.projects.firstOrNull()
        val model = project?.defaultModelSelection
            ?: env.models.firstOrNull { it.isDefault }?.selection
            ?: env.models.firstOrNull()?.selection
        return createScheduledTaskDraft(project?.id, model)
    }

    fun updateDraft(transform: (ScheduledTaskDraft) -> ScheduledTaskDraft) {
        if (state.value.saving) return
        state.update { current ->
            val draft = current.draft ?: return@update current
            current.copy(draft = transform(draft), statusNotice = null)
        }
    }

    fun changeEnvironment(targetEnvironmentId: String) {
        val current = state.value
        val draft = current.draft ?: return
        if (current.saving || draft.task != null || targetEnvironmentId == current.environmentId) return
        val target = current.catalog.environments.firstOrNull { it.environmentId == targetEnvironmentId } ?: return
        val fresh = draftForEnvironment(target).copy(
            title = draft.title,
            prompt = draft.prompt,
            schedule = draft.schedule,
            enabled = draft.enabled,
        )
        state.update {
            it.copy(
                environmentId = target.environmentId,
                environmentLabel = target.label,
                draft = fresh,
                branches = emptyList(),
            )
        }
    }

    fun selectProject(projectId: String) {
        val env = state.value.activeEnvironment ?: return
        val project = env.projects.firstOrNull { it.id == projectId } ?: return
        updateDraft { draft ->
            val model = if (draft.modelSelectionIsExplicit) {
                draft.modelSelection
            } else {
                project.defaultModelSelection
                    ?: env.models.firstOrNull { it.isDefault }?.selection
                    ?: env.models.firstOrNull()?.selection
            }
            withProject(
                draft.copy(modelSelection = model),
                project.id,
                threadModes = env.supportsThreadModes,
            )
        }
    }

    fun selectModel(selection: ScheduledTaskModelSelection) {
        updateDraft { it.copy(modelSelection = selection, modelSelectionIsExplicit = true) }
    }

    fun setRuntimeMode(runtimeMode: ScheduledTaskRuntimeMode) {
        updateDraft { it.copy(runtimeMode = runtimeMode) }
    }

    fun selectBranch(branchName: String) {
        updateDraft { it.copy(baseRef = branchName) }
    }

    fun setStartFromOrigin(startFromOrigin: Boolean) {
        updateDraft { it.copy(startFromOrigin = startFromOrigin) }
    }

    fun loadBranches(query: String = state.value.branchQuery) {
        val current = state.value
        val envId = current.environmentId ?: return
        val projectId = current.draft?.projectId
        if (projectId == null) {
            state.update { it.copy(branches = emptyList(), branchesError = "This project is no longer available.", branchQuery = query) }
            return
        }
        state.update { it.copy(branchQuery = query, branchesLoading = true, branchesError = null) }
        val request = ++branchRequest
        val session = loadSession
        viewModelScope.launch {
            val result = service.loadScheduledTaskBranches(envId, projectId, query)
            // Only the newest search of the open editor may show its branches.
            if (request != branchRequest || session != loadSession) return@launch
            when (result) {
                is M4CResult.Success -> state.update {
                    it.copy(branchesLoading = false, branches = result.value, branchesError = null)
                }
                is M4CResult.Failure -> state.update {
                    it.copy(branchesLoading = false, branchesError = result.error.message)
                }
            }
        }
    }

    fun save() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val env = current.activeEnvironment ?: return
        val draft = current.draft ?: return
        if (current.saving || current.taskMissing || !env.canOperate) return
        val projectIds = env.projects.map { it.id }
        val baseRef = current.resolvedBaseBranch
        val validationError = validateScheduledTaskSave(draft, projectIds, baseRef)
        if (validationError != null) {
            state.update {
                it.copy(alertDialog = ScheduledTaskAlertDialog(validationError.title, validationError.message))
            }
            return
        }
        val schedule = scheduleFromDraft(draft.schedule) ?: return
        val context = scheduledTaskContextFields(draft.copy(baseRef = baseRef), projectIds) as? ScheduledTaskContextFields.Fields ?: return
        val input = ScheduledTaskUpsertRequest(
            id = draft.task?.id,
            requireExisting = draft.task != null,
            title = draft.title.trim(),
            prompt = draft.prompt.trim(),
            projectId = context.projectId,
            modelSelection = context.modelSelection,
            schedule = schedule,
            enabled = draft.enabled,
            notificationPolicy = draft.notificationPolicy.takeIf { it in setOf("all_runs", "failed_runs_only", "important_updates") },
            threadId = draft.task?.threadId,
            threadMode = if (env.supportsThreadModes) draft.threadMode else null,
            workspaceStrategy = context.workspaceStrategy,
            runtimeMode = draft.runtimeMode,
        )
        state.update { it.copy(saving = true, statusNotice = null) }
        viewModelScope.launch {
            when (val result = service.upsertScheduledTask(env.environmentId, input)) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        saving = false,
                        initialDraft = editScheduledTaskDraft(result.value),
                        draft = editScheduledTaskDraft(result.value),
                        saveCompletions = it.saveCompletions + 1,
                    )
                }
                is M4CResult.Failure -> state.update {
                    it.copy(
                        saving = false,
                        alertDialog = ScheduledTaskAlertDialog("Could not save task", result.error.message),
                    )
                }
            }
        }
    }

    fun runNow() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val envId = current.environmentId ?: return
        val task = current.draft?.task ?: return
        if (current.acting || current.saving || current.activeEnvironment?.canOperate != true) return
        state.update { it.copy(acting = true, statusNotice = null) }
        viewModelScope.launch {
            when (val result = service.runScheduledTaskNow(envId, task.id)) {
                is M4CResult.Success -> state.update {
                    it.copy(acting = false, statusNotice = "Started ${task.title}.")
                }
                is M4CResult.Failure -> state.update {
                    it.copy(
                        acting = false,
                        alertDialog = ScheduledTaskAlertDialog("Could not run task", result.error.message),
                    )
                }
            }
        }
    }

    fun requestDelete() {
        if (!state.value.isCurrentSession()) return
        if (state.value.draft?.task == null || state.value.saving || state.value.acting) return
        state.update { it.copy(pendingDeleteTitle = "Delete task?") }
    }

    fun dismissDelete() = state.update { it.copy(pendingDeleteTitle = null) }

    fun confirmDelete() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val envId = current.environmentId ?: return
        val task = current.draft?.task ?: return
        state.update { it.copy(pendingDeleteTitle = null, acting = true) }
        viewModelScope.launch {
            when (val result = service.deleteScheduledTask(envId, task.id)) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        acting = false,
                        draft = null,
                        initialDraft = null,
                        editingTaskId = null,
                        deleteCompletions = it.deleteCompletions + 1,
                    )
                }
                is M4CResult.Failure -> state.update {
                    it.copy(
                        acting = false,
                        alertDialog = ScheduledTaskAlertDialog("Could not delete task", result.error.message),
                    )
                }
            }
        }
    }

    fun requestRotateWebhook() = state.update { it.copy(pendingRotateConfirm = true) }

    fun dismissRotateWebhook() = state.update { it.copy(pendingRotateConfirm = false) }

    fun confirmRotateWebhook() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val envId = current.environmentId ?: return
        val task = current.draft?.task ?: return
        state.update { it.copy(pendingRotateConfirm = false, rotatingWebhook = true) }
        viewModelScope.launch {
            when (val result = service.rotateScheduledTaskWebhookToken(envId, task.id)) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        rotatingWebhook = false,
                        draft = it.draft?.copy(task = result.value),
                        statusNotice = "Webhook URL rotated.",
                    )
                }
                is M4CResult.Failure -> state.update {
                    it.copy(
                        rotatingWebhook = false,
                        alertDialog = ScheduledTaskAlertDialog("Could not rotate URL", result.error.message),
                    )
                }
            }
        }
    }

    fun requestBack(onLeave: () -> Unit) {
        val current = state.value
        when {
            current.saving -> state.update {
                it.copy(
                    alertDialog = ScheduledTaskAlertDialog(
                        "Saving task",
                        "Wait for the task to finish saving before leaving.",
                    ),
                )
            }
            current.hasChanges -> state.update { it.copy(pendingDiscardConfirm = true) }
            else -> {
                discardSession()
                onLeave()
            }
        }
    }

    fun dismissDiscard() = state.update { it.copy(pendingDiscardConfirm = false) }

    fun confirmDiscard(onLeave: () -> Unit) {
        discardSession()
        onLeave()
    }

    fun discardSession() {
        startLoadSession() // a load still running for the abandoned session must not restore it
        state.update {
            it.copy(
                initialDraft = null,
                draft = null,
                editingTaskId = null,
                pendingDiscardConfirm = false,
                statusNotice = null,
            )
        }
    }

    fun dismissAlert() = state.update { it.copy(alertDialog = null) }
}

private const val SCHEDULED_TASK_HOLDER_KEY = "goat-scheduled-task-editor"

/** Activity-scoped holder sharing the Scheduled Task editor VM across New/Edit/Branch/Model routes. */
class SettingsScheduledTaskEditorHolder : ViewModel() {
    private var client: GoatCoreClient? = null
    private var store = ViewModelStore()
    private var current: SettingsScheduledTaskEditorViewModel? = null

    fun forClient(coreClient: GoatCoreClient): SettingsScheduledTaskEditorViewModel {
        current?.takeIf { client === coreClient }?.let { return it }
        store.clear()
        store = ViewModelStore()
        client = coreClient
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsScheduledTaskEditorViewModel(coreClient.settingsSuite) as T
        }
        return ViewModelProvider(store, factory)[SettingsScheduledTaskEditorViewModel::class.java].also { current = it }
    }

    override fun onCleared() {
        store.clear()
        current = null
        client = null
    }
}

@Composable
fun rememberScheduledTaskEditorViewModel(coreClient: GoatCoreClient): SettingsScheduledTaskEditorViewModel {
    val activity = LocalContext.current.findComponentActivity()
    val holder: SettingsScheduledTaskEditorHolder = viewModel(viewModelStoreOwner = activity, key = SCHEDULED_TASK_HOLDER_KEY)
    return remember(holder, coreClient) { holder.forClient(coreClient) }
}

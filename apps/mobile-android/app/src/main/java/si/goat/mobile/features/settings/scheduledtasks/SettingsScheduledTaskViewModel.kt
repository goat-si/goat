package si.goat.mobile.features.settings.scheduledtasks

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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.settings.findComponentActivity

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

    fun openNew(environmentIdHint: String? = null) {
        val current = state.value
        if (current.loaded && current.draft != null && current.draft.task == null && current.editingTaskId == null &&
            (environmentIdHint == null || environmentIdHint == current.environmentId)) {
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
                    val env = catalog.environments.firstOrNull {
                        it.manageable && (environmentIdHint == null || it.environmentId == environmentIdHint)
                    }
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
        state.update { it.copy(rotatingWebhook = false, webhookSecretOnce = null, pendingRotateConfirm = false,
            secretAlreadyRevealed = false, acting = false, saving = false) }
        branchRequest++
        return ++loadSession
    }

    fun openEdit(taskId: String?, environmentIdHint: String? = null) {
        if (taskId.isNullOrBlank()) {
            startLoadSession()
            state.update { it.copy(loaded = true, loading = false, draft = null, taskMissing = true) }
            return
        }
        val current = state.value
        if (current.loaded && current.editingTaskId == taskId && current.draft?.task?.id == taskId &&
            (environmentIdHint == null || environmentIdHint == current.environmentId)) {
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
                    }
                    val unread = catalog.taskErrors.filterKeys { environmentIdHint == null || it == environmentIdHint }.values.firstOrNull()
                    if (task == null && unread != null) {
                        // The list could not be read, so nobody knows whether the task still exists.
                        state.update { it.copy(loading = false, loaded = true, catalog = catalog, loadError = unread) }
                    } else if (task == null) {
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
        if (state.value.busy || state.value.webhookReadOnly || !state.value.canManage) return
        state.update { current ->
            val draft = current.draft ?: return@update current
            val changed = transform(draft)
            if (changed.task != draft.task || changed.schedule.mode !in current.scheduleModes ||
                (current.fixedRunContext && draft.task != null && changed.projectId != draft.projectId)) return@update current
            current.copy(draft = changed, statusNotice = null)
        }
    }

    fun changeEnvironment(targetEnvironmentId: String) {
        val current = state.value
        val draft = current.draft ?: return
        if (current.saving || draft.task != null || targetEnvironmentId == current.environmentId) return
        val target = current.catalog.environments.firstOrNull { it.environmentId == targetEnvironmentId && it.manageable } ?: return
        val defaults = draftForEnvironment(target)
        val fresh = defaults.copy(
            title = draft.title,
            prompt = draft.prompt,
            schedule = if (target.goat2Host && draft.schedule.mode == ScheduleMode.WEBHOOK) defaults.schedule else draft.schedule,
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
        if (!current.canSave) return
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
            threadId = draft.task?.threadId ?: draft.botThreadId.takeIf { draft.task == null },
            threadMode = if (env.supportsThreadModes) draft.threadMode else null,
            workspaceStrategy = context.workspaceStrategy,
            runtimeMode = draft.runtimeMode,
        )
        val session = loadSession
        state.update { it.copy(saving = true, statusNotice = null) }
        viewModelScope.launch {
            val baseline = current.initialDraft?.task
            val result = if (env.goat2Host && baseline != null) {
                service.updateScheduledTask(env.environmentId, baseline.id, input.delta(baseline))
            } else service.upsertScheduledTask(env.environmentId, input)
            if (session != loadSession) return@launch
            when (result) {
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
        if (current.busy || task.schedule is ScheduledTaskSchedule.Webhook || current.activeEnvironment?.canOperate != true) return
        state.update { it.copy(acting = true, statusNotice = null) }
        val session = loadSession
        viewModelScope.launch {
            if (session != loadSession) return@launch
            val result = service.runScheduledTaskNow(envId, task.id)
            if (session != loadSession) return@launch
            when (result) {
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
        if (state.value.draft?.task == null || !state.value.canManage || state.value.busy) return
        state.update { it.copy(pendingDeleteTitle = "Delete task?") }
    }

    fun dismissDelete() = state.update { it.copy(pendingDeleteTitle = null) }

    fun confirmDelete() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val envId = current.environmentId ?: return
        val task = current.draft?.task ?: return
        if (!current.canManage || current.busy || current.pendingDeleteTitle == null) return
        state.update { it.copy(pendingDeleteTitle = null, acting = true) }
        val session = loadSession
        viewModelScope.launch {
            if (session != loadSession) return@launch
            val result = service.deleteScheduledTask(envId, task.id)
            if (session != loadSession) return@launch
            when (result) {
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

    fun requestRotateWebhook() = state.update { it.copy(pendingRotateConfirm = it.canRotateWebhook) }

    fun dismissRotateWebhook() = state.update { it.copy(pendingRotateConfirm = false) }

    fun confirmRotateWebhook() {
        if (!state.value.isCurrentSession()) return
        val current = state.value
        val envId = current.environmentId ?: return
        val task = current.draft?.task ?: return
        if (!current.pendingRotateConfirm || !current.canRotateWebhook) {
            state.update { it.copy(pendingRotateConfirm = false) }
            return
        }
        state.update { it.copy(pendingRotateConfirm = false, rotatingWebhook = true, secretAlreadyRevealed = false) }
        if (current.fixedRunContext) {
            rotateSigningSecret(envId, task.id)
            return
        }
        val session = loadSession
        viewModelScope.launch {
            if (session != loadSession) return@launch
            val result = service.rotateScheduledTaskWebhookToken(envId, task.id)
            if (session != loadSession) return@launch
            when (result) {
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

    /** RN SettingsScheduledTasksRouteScreen.tsx:1180-1198: a GOAT 2 host rotates the signing secret only. */
    private fun rotateSigningSecret(envId: String, taskId: String) {
        val session = loadSession
        viewModelScope.launch {
            if (session != loadSession) return@launch
            val result = service.rotateScheduledTaskWebhookSecret(envId, taskId)
            if (session != loadSession) return@launch
            when (result) {
                is M4CResult.Success -> state.update {
                    it.copy(
                        rotatingWebhook = false,
                        webhookSecretOnce = result.value.webhookSecretOnce,
                        secretAlreadyRevealed = result.value.webhookSecretOnce == null && result.value.secretAlreadyRevealed,
                    )
                }
                is M4CResult.Failure -> state.update {
                    it.copy(
                        rotatingWebhook = false,
                        alertDialog = ScheduledTaskAlertDialog(
                            "Could not rotate signing secret",
                            result.error.message,
                            titleRes = si.goat.mobile.R.string.scheduled_tasks_rotate_signing_secret_failed,
                        ),
                    )
                }
            }
        }
    }

    /** Closing the sheet drops the secret; nothing keeps it. */
    fun leaveWebhook() {
        if (state.value.rotatingWebhook) startLoadSession()
        state.update { it.copy(webhookSecretOnce = null, pendingRotateConfirm = false) }
    }

    fun dismissWebhookSecret() = state.update { it.copy(webhookSecretOnce = null) }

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
                webhookSecretOnce = null,
                secretAlreadyRevealed = false,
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

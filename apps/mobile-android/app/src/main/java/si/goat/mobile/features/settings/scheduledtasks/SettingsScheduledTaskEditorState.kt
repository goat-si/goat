package si.goat.mobile.features.settings.scheduledtasks

data class ScheduledTaskAlertDialog(
    val title: String,
    val message: String,
    /** The catalog string of [title] when it has one; [title] is its English. */
    val titleRes: Int? = null,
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
    /** A new signing secret, shown once in a sheet and dropped when it closes (RN WebhookSecretOnceSheet). */
    val webhookSecretOnce: String? = null,
    val secretAlreadyRevealed: Boolean = false,
) {
    override fun toString() = "SettingsScheduledTaskEditorUiState(redacted)"

    val canManage: Boolean
        get() = activeEnvironment?.manageable == true && !taskMissing && !loading && draft?.task?.readOnlyTrigger == null
    val busy: Boolean get() = saving || acting || rotatingWebhook || webhookSecretOnce != null
    val activeEnvironment: ScheduledTaskEnvironmentCatalog?
        get() = catalog.environments.firstOrNull { it.environmentId == environmentId }

    /** RN fixedRunContext = goat2Phone: only Project (locked on edit), the note and [fixedThreadModes]; no Model or Workspace. */
    val fixedRunContext: Boolean
        get() = activeEnvironment?.goat2Host == true

    /** RN webhookReadOnly: an existing webhook routine on a GOAT 2 host keeps its schedule. */
    val webhookReadOnly: Boolean
        get() = fixedRunContext && draft?.task?.schedule is ScheduledTaskSchedule.Webhook

    /** The schedule modes offered (RN SettingsScheduledTasksRouteScreen.tsx:802-813). */
    val scheduleModes: List<ScheduleMode>
        get() = when {
            webhookReadOnly -> listOf(ScheduleMode.WEBHOOK)
            fixedRunContext -> listOf(ScheduleMode.FIXED_TIME, ScheduleMode.INTERVAL)
            else -> ScheduleMode.entries
        }

    /** The webhook's signature as the saved task holds it. */
    val signatureConfigured: Boolean
        get() = (draft?.task?.schedule as? ScheduledTaskSchedule.Webhook)?.signature != null

    /**
     * RN canRotate = !goat2Phone || signatureConfigured. A GOAT 2 host rotates the signing secret of a saved routine and
     * keeps the address to itself (#7046), so only the older hosts, which rotate the address, need one here.
     */
    val canRotateWebhook: Boolean
        get() = canManage && !busy && draft?.task?.schedule is ScheduledTaskSchedule.Webhook &&
            if (fixedRunContext) signatureConfigured else !draft.task.webhookUrl.isNullOrBlank()

    /**
     * Where a GOAT 2 host can send the runs of this routine. It binds a thread itself when runs share one, each in a fresh
     * session; one ongoing conversation needs a thread that is bound already, and a phone cannot unbind it.
     */
    val fixedThreadModes: List<ScheduledTaskThreadMode>
        get() = if (draft?.task?.threadId != null) {
            listOf(ScheduledTaskThreadMode.CONTINUE, ScheduledTaskThreadMode.FRESH_SESSION)
        } else {
            listOf(ScheduledTaskThreadMode.NEW_THREAD, ScheduledTaskThreadMode.FRESH_SESSION)
        }

    val canSave: Boolean
        get() = canManage && !webhookReadOnly && !busy && draft != null && draft.schedule.mode in scheduleModes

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

internal val ScheduledTaskEnvironmentCatalog.manageable: Boolean
    get() = canOperate && settingsWrite && (!goat2Host || mobileRoutineCrud)

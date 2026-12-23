package si.goat.mobile.features.settings.scheduledtasks

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsScheduledTask
import si.goat.mobile.features.settings.SettingsSuiteSnapshot

/**
 * Domain models and preview store for SettingsScheduledTaskNew / Edit / Branch / Model
 * (RN SettingsScheduledTasksRouteScreen.tsx, ScheduledTaskPickerScreens.tsx).
 */

data class ScheduledTaskRecord(
    val id: String,
    val environmentId: String,
    val title: String,
    val prompt: String,
    val enabled: Boolean,
    val schedule: ScheduledTaskSchedule,
    val projectId: String,
    val threadId: String? = null,
    val threadMode: ScheduledTaskThreadMode = ScheduledTaskThreadMode.NEW_THREAD,
    val workspaceStrategy: ScheduledTaskWorkspaceStrategy = ScheduledTaskWorkspaceStrategy.Worktree("main", true),
    val modelSelection: ScheduledTaskModelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
    val runtimeMode: ScheduledTaskRuntimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
    val notificationPolicy: String? = "all_runs",
    val goatBotRoutine: Boolean = false,
    val webhookUrl: String? = null,
    /** Null when the computer did not report it. */
    val lastRunStatus: ScheduledTaskRunStatus? = null,
    val lastRunAt: String? = null,
    val lastRunError: String? = null,
    val nextRunAt: String? = null,
    /** The thread of the last run, on the routine's own computer. */
    val lastRunThreadId: String? = null,
    /** A trigger this app shows but cannot edit. [schedule] says nothing about the task then. */
    val readOnlyTrigger: ScheduledTaskReadOnlyTrigger? = null,
)

/** What starts a task that is set up on the computer. The phone can only pause and resume it. */
sealed interface ScheduledTaskReadOnlyTrigger {
    /** An event of an app, such as a new message or a push. [provider] is the app's name on the wire. */
    data class AppEvent(val provider: String) : ScheduledTaskReadOnlyTrigger

    /** From a newer computer. A guess would name a time at which nothing happens. */
    data object Unknown : ScheduledTaskReadOnlyTrigger
}

/** A bot a new task can be given to. Its runs go to [threadId], the bot's own chat. */
data class ScheduledTaskBot(val threadId: String, val name: String)

data class ScheduledTaskProjectOption(
    val id: String,
    val environmentId: String,
    val title: String,
    val workspaceRoot: String,
    val defaultBranch: String = "main",
    val defaultModelSelection: ScheduledTaskModelSelection? = null,
)

data class ScheduledTaskModelOption(
    val providerName: String,
    val selection: ScheduledTaskModelSelection,
    val label: String,
    val isDefault: Boolean = false,
)

data class ScheduledTaskBranchOption(
    val name: String,
    val isDefault: Boolean = false,
    val isCurrent: Boolean = false,
)

data class ScheduledTaskEnvironmentCatalog(
    val environmentId: String,
    val label: String,
    /** The zone the computer keeps its times in; null when it did not say. */
    val timeZone: String? = "UTC",
    val supportsThreadModes: Boolean = true,
    val canOperate: Boolean = true,
    /**
     * A paired phone on a GOAT 2 host (RN isGoat2PairedPhonePresentation): the host sets where and with what a
     * routine runs, only signed webhooks rotate (their signing secret), and a webhook's schedule is not edited here.
     */
    val goat2Host: Boolean = false,
    val mobileRoutineCrud: Boolean = false,
    val settingsWrite: Boolean = false,
    val projects: List<ScheduledTaskProjectOption> = emptyList(),
    val models: List<ScheduledTaskModelOption> = emptyList(),
)

/**
 * The answer to a signing-secret rotation (RN rotateScheduledTaskWebhookSecret): the new secret once, or a note that
 * this rotation already happened and its secret was shown before.
 */
data class ScheduledTaskWebhookSecretRotation(
    val webhookSecretOnce: String?,
    val secretAlreadyRevealed: Boolean,
) {
    override fun toString() = "ScheduledTaskWebhookSecretRotation(redacted)"
}

data class ScheduledTaskEditorCatalog(
    val environments: List<ScheduledTaskEnvironmentCatalog> = emptyList(),
    val tasks: List<ScheduledTaskRecord> = emptyList(),
    /** Why a computer's tasks could not be read, by environment id. Its list is unknown then, which is not the same as empty. */
    val taskErrors: Map<String, String> = emptyMap(),
)

data class ScheduledTaskUpsertRequest(
    val id: String? = null,
    val requireExisting: Boolean = false,
    val title: String,
    val prompt: String,
    val projectId: String,
    val modelSelection: ScheduledTaskModelSelection,
    val schedule: ScheduledTaskSchedule,
    val enabled: Boolean,
    val notificationPolicy: String? = null,
    val threadId: String? = null,
    val threadMode: ScheduledTaskThreadMode? = null,
    val workspaceStrategy: ScheduledTaskWorkspaceStrategy,
    val runtimeMode: ScheduledTaskRuntimeMode,
)

/** Preview demo store for Scheduled Task editor and pickers on the Preview machines. */
internal class SettingsScheduledTaskPreviewStore(
    private val snapshotProvider: () -> SettingsSuiteSnapshot,
    private val snapshotUpdater: (SettingsSuiteSnapshot) -> Unit,
) {
    private val tasks = mutableListOf(
        ScheduledTaskRecord(
            id = "task-daily-checks",
            environmentId = "env-studio",
            title = "Daily repository check",
            prompt = "Review open PRs and summarize failing CI checks.",
            enabled = true,
            schedule = ScheduledTaskSchedule.FixedTime(timeOfDay = "09:00", weekdays = listOf(1, 2, 3, 4, 5)),
            projectId = "proj-goat",
            workspaceStrategy = ScheduledTaskWorkspaceStrategy.Worktree("main", startFromOrigin = true),
            modelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
            runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
            notificationPolicy = "all_runs",
        ),
        ScheduledTaskRecord(
            id = "task-webhook-triage",
            environmentId = "env-studio",
            title = "Issue webhook triage",
            prompt = DEFAULT_WEBHOOK_PROMPT,
            enabled = true,
            schedule = ScheduledTaskSchedule.Webhook(
                signature = WebhookSignatureConfig("x-hub-signature-256", "hex", "sha256="),
                maxDeliveryAgeMinutes = 60,
                replayKey = "{{headers.delivery-id}}",
                coalesceKey = "{{body.id}}",
                coalesceWindowSeconds = 120,
            ),
            projectId = "proj-goat",
            workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root,
            modelSelection = ScheduledTaskModelSelection("claude", "claude-sonnet-4-5"),
            runtimeMode = ScheduledTaskRuntimeMode.APPROVAL_REQUIRED,
            notificationPolicy = "failed_runs_only",
            webhookUrl = "https://studio.local/webhooks/task-webhook-triage/tok_preview_01",
        ),
    )

    private val branchesByProject = mapOf(
        "proj-goat" to listOf(
            ScheduledTaskBranchOption("main", isDefault = true, isCurrent = true),
            ScheduledTaskBranchOption("goat2"),
            ScheduledTaskBranchOption("release/2.0"),
            ScheduledTaskBranchOption("feat/android-native"),
        ),
        "proj-infra" to listOf(
            ScheduledTaskBranchOption("main", isDefault = true, isCurrent = true),
            ScheduledTaskBranchOption("staging"),
        ),
    )

    private var nextTaskId = 1
    private var tokenCounter = 1

    private fun environments(): List<ScheduledTaskEnvironmentCatalog> {
        val snap = snapshotProvider()
        val defaultModels = listOf(
            ScheduledTaskModelOption("Codex", ScheduledTaskModelSelection("codex", "gpt-5"), "GPT-5", isDefault = true),
            ScheduledTaskModelOption("Codex", ScheduledTaskModelSelection("codex", "gpt-5-mini"), "GPT-5 Mini"),
            ScheduledTaskModelOption("Claude", ScheduledTaskModelSelection("claude", "claude-sonnet-4-5"), "Claude Sonnet 4.5"),
            ScheduledTaskModelOption("Claude", ScheduledTaskModelSelection("claude", "claude-opus-4-5"), "Claude Opus 4.5"),
        )
        return snap.environments.filter { it.connected }.map { env ->
            val projects = if (env.id == "env-studio") {
                listOf(
                    ScheduledTaskProjectOption(
                        id = "proj-goat",
                        environmentId = env.id,
                        title = "goat",
                        workspaceRoot = "/Users/avery/Developer/goat",
                        defaultBranch = "main",
                        defaultModelSelection = ScheduledTaskModelSelection("codex", "gpt-5"),
                    ),
                    ScheduledTaskProjectOption(
                        id = "proj-infra",
                        environmentId = env.id,
                        title = "infra",
                        workspaceRoot = "/Users/avery/Developer/infra",
                        defaultBranch = "main",
                    ),
                )
            } else {
                listOf(
                    ScheduledTaskProjectOption(
                        id = "proj-infra",
                        environmentId = env.id,
                        title = "infra",
                        workspaceRoot = "/srv/infra",
                        defaultBranch = "main",
                    ),
                )
            }
            ScheduledTaskEnvironmentCatalog(
                environmentId = env.id,
                label = env.label,
                timeZone = if (env.id == "env-studio") "America/Los_Angeles" else "UTC",
                supportsThreadModes = true,
                canOperate = env.canOperateRoutines,
                goat2Host = env.kind == SettingsEnvironmentKind.GOAT2,
                mobileRoutineCrud = env.mobileRoutineCrud,
                settingsWrite = env.settingsWrite,
                projects = projects,
                models = defaultModels,
            )
        }
    }

    private fun syncSnapshotTasks() {
        val snap = snapshotProvider()
        snapshotUpdater(
            snap.copy(
                scheduledTasks = tasks.map { record ->
                    SettingsScheduledTask(
                        id = record.id,
                        title = record.title,
                        scheduleLabel = describeScheduledTaskSchedule(record.schedule),
                        enabled = record.enabled,
                    )
                },
            ),
        )
    }

    fun forBot(environmentId: String, threadId: String) =
        tasks.filter { it.environmentId == environmentId && it.threadId == threadId && it.goatBotRoutine }

    fun loadCatalog(): M4CResult<ScheduledTaskEditorCatalog> {
        syncSnapshotTasks()
        return M4CResult.Success(ScheduledTaskEditorCatalog(environments = environments(), tasks = tasks.toList()))
    }

    fun loadBranches(environmentId: String, projectId: String, query: String): M4CResult<List<ScheduledTaskBranchOption>> {
        val envExists = environments().any { it.environmentId == environmentId }
        if (!envExists) return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        val needle = query.trim().lowercase()
        val all = branchesByProject[projectId] ?: listOf(ScheduledTaskBranchOption("main", isDefault = true))
        val filtered = if (needle.isEmpty()) all else all.filter { it.name.lowercase().contains(needle) }
        return M4CResult.Success(filtered)
    }

    fun patch(environmentId: String, id: String, patch: SettingsTaskPatch): M4CResult<ScheduledTaskRecord> {
        val index = tasks.indexOfFirst { it.id == id && it.environmentId == environmentId }
        if (index < 0) return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        val saved = patch.applyTo(tasks[index])
        tasks[index] = saved
        syncSnapshotTasks()
        return M4CResult.Success(saved)
    }

    fun upsert(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> {
        val existingIndex = input.id?.let { id -> tasks.indexOfFirst { it.id == id && it.environmentId == environmentId } } ?: -1
        if (input.requireExisting && existingIndex < 0) {
            return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        }
        val existing = if (existingIndex >= 0) tasks[existingIndex] else null
        val id = input.id ?: "task-custom-${nextTaskId++}"
        val resolvedSchedule = when (val sched = input.schedule) {
            is ScheduledTaskSchedule.Webhook -> {
                val existingFilters = (existing?.schedule as? ScheduledTaskSchedule.Webhook)?.filters
                sched.copy(filters = sched.filters ?: existingFilters)
            }
            else -> sched
        }
        val webhookUrl = if (resolvedSchedule is ScheduledTaskSchedule.Webhook) {
            existing?.webhookUrl ?: "https://studio.local/webhooks/$id/tok_preview_${++tokenCounter}"
        } else {
            null
        }
        val saved = ScheduledTaskRecord(
            id = id,
            environmentId = environmentId,
            title = input.title,
            prompt = input.prompt,
            enabled = input.enabled,
            schedule = resolvedSchedule,
            projectId = input.projectId,
            threadId = input.threadId,
            threadMode = input.threadMode ?: existing?.threadMode ?: ScheduledTaskThreadMode.NEW_THREAD,
            workspaceStrategy = input.workspaceStrategy,
            modelSelection = input.modelSelection,
            runtimeMode = input.runtimeMode,
            notificationPolicy = input.notificationPolicy ?: existing?.notificationPolicy ?: "all_runs",
            goatBotRoutine = existing?.goatBotRoutine ?: (input.threadId != null && input.id?.startsWith("goat-bot-") == true),
            webhookUrl = webhookUrl,
        )
        if (existingIndex >= 0) tasks[existingIndex] = saved else tasks.add(saved)
        syncSnapshotTasks()
        return M4CResult.Success(saved)
    }

    fun runNow(environmentId: String, taskId: String): M4CResult<Unit> {
        val task = tasks.firstOrNull { it.id == taskId && it.environmentId == environmentId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        if (task.schedule is ScheduledTaskSchedule.Webhook) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Webhook tasks run when a webhook is received."))
        }
        return M4CResult.Success(Unit)
    }

    fun delete(environmentId: String, taskId: String): M4CResult<Unit> {
        val removed = tasks.removeAll { it.id == taskId && it.environmentId == environmentId }
        if (!removed) return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        syncSnapshotTasks()
        return M4CResult.Success(Unit)
    }

    fun rotateWebhookToken(environmentId: String, taskId: String): M4CResult<ScheduledTaskRecord> {
        val index = tasks.indexOfFirst { it.id == taskId && it.environmentId == environmentId }
        if (index < 0) return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        val updated = tasks[index].copy(
            webhookUrl = "https://studio.local/webhooks/$taskId/tok_preview_${++tokenCounter}",
        )
        tasks[index] = updated
        return M4CResult.Success(updated)
    }

    fun rotateWebhookSecret(environmentId: String, taskId: String): M4CResult<ScheduledTaskWebhookSecretRotation> {
        val task = tasks.firstOrNull { it.id == taskId && it.environmentId == environmentId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Scheduled task"))
        val schedule = task.schedule as? ScheduledTaskSchedule.Webhook
        if (schedule?.signature == null) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("This routine has no signing secret."))
        }
        return M4CResult.Success(
            ScheduledTaskWebhookSecretRotation("whsec_preview_${taskId}_${++tokenCounter}", secretAlreadyRevealed = false),
        )
    }
}

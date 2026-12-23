package si.goat.mobile.features.settings.scheduledtasks

import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import java.util.Locale
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.settings.SettingsTarget

/**
 * Pure draft types, navigation helpers, draft transitions, and presentation formatting for Scheduled Tasks
 * (RN features/settings/scheduledTaskDraft.ts:57-85, 193-383, scheduledTaskPresentation.ts:177-265).
 */

/** Control keys for SettingsPagesAutomations.kt (worker w4 / lead hook) to open New / Edit in one line. */
object ScheduledTaskControlIds {
    const val NEW_TASK = "scheduledTasks.new"
    const val EDIT_TASK_PREFIX = "scheduledTasks.edit."

    fun editTaskKey(taskId: String): String = EDIT_TASK_PREFIX + taskId
}

/** Public route helpers for SettingsScheduledTask* (param-less pages via GoatRoute.settingsPageRoute; taskId in GoatRouteParams). */
object ScheduledTaskRoutes {
    const val TASK_ID = "taskId"

    fun newTaskRoute(): GoatRoute? = GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTaskNew)

    fun editTaskRoute(taskId: String, environmentId: String? = null): GoatRoute? {
        val params = buildMap {
            put(TASK_ID, taskId)
            if (environmentId != null) put(SettingsSuiteRoutes.ENVIRONMENT_ID, environmentId)
        }
        return GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTaskEdit, GoatRouteParams(params))
    }

    fun branchPickerRoute(): GoatRoute? = GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTaskBranch)

    fun modelPickerRoute(): GoatRoute? = GoatRoute.settingsPageRoute(GoatRouteName.SettingsScheduledTaskModel)

    fun taskIdOf(route: GoatRoute): String? = (route as? GoatRoute.SettingsPage)?.params?.get(TASK_ID)

    fun newTaskTarget(): SettingsTarget = SettingsTarget.ScheduledTaskNew

    fun editTaskTarget(taskId: String, environmentId: String? = null): SettingsTarget =
        SettingsTarget.ScheduledTaskEdit(taskId, environmentId)
}

enum class ScheduleMode(val label: String) {
    FIXED_TIME("At a time"),
    INTERVAL("Interval"),
    WEBHOOK("On webhook"),
}

enum class ScheduledTaskWorkspace(val id: String, val label: String) {
    WORKTREE("worktree", "New worktree"),
    ROOT("root", "Project checkout"),
    EXISTING_WORKTREE("existing_worktree", "Specific checkout"),
}

enum class ScheduledTaskThreadMode(val id: String, val label: String) {
    NEW_THREAD("new_thread", "New thread each run"),
    CONTINUE("continue", "One thread, same conversation"),
    FRESH_SESSION("fresh_session", "One thread, fresh session"),
}

enum class ScheduledTaskRuntimeMode(val id: String, val label: String) {
    FULL_ACCESS("full-access", "Full access"),
    APPROVAL_REQUIRED("approval-required", "Supervised"),
}

enum class WebhookFilterOp(val id: String, val label: String) {
    EQUALS("equals", "equals"),
    NOT_EQUALS("notEquals", "does not equal"),
    IN("in", "is one of"),
    STARTS_WITH("startsWith", "starts with"),
    EXISTS("exists", "exists"),
}

data class WebhookSignatureConfig(
    val header: String,
    val encoding: String,
    val prefix: String,
)

sealed interface WebhookFilterValue {
    val path: String
    val op: WebhookFilterOp

    data class Text(
        override val path: String,
        override val op: WebhookFilterOp,
        val value: String,
    ) : WebhookFilterValue

    data class InList(
        override val path: String,
        val values: List<String>,
    ) : WebhookFilterValue {
        override val op: WebhookFilterOp = WebhookFilterOp.IN
    }

    data class Exists(
        override val path: String,
    ) : WebhookFilterValue {
        override val op: WebhookFilterOp = WebhookFilterOp.EXISTS
    }
}

data class WebhookFilterDraft(
    val id: String,
    val path: String = "",
    val op: WebhookFilterOp = WebhookFilterOp.EQUALS,
    val value: String = "",
)

data class ScheduledTaskModelSelection(
    val instanceId: String,
    val model: String,
    val options: List<Pair<String, String>> = emptyList(),
)

sealed interface ScheduledTaskWorkspaceStrategy {
    data object Root : ScheduledTaskWorkspaceStrategy
    data class Worktree(val baseRef: String, val startFromOrigin: Boolean = true) : ScheduledTaskWorkspaceStrategy
    data class ExistingWorktree(val worktreePath: String) : ScheduledTaskWorkspaceStrategy
}

sealed interface ScheduledTaskSchedule {
    data class FixedTime(
        val timeOfDay: String,
        val weekdays: List<Int>? = null,
    ) : ScheduledTaskSchedule

    data class Interval(
        val everyMs: Long,
    ) : ScheduledTaskSchedule

    data class Webhook(
        val signature: WebhookSignatureConfig? = null,
        val maxDeliveryAgeMinutes: Int? = null,
        val replayKey: String? = null,
        val coalesceKey: String? = null,
        val coalesceWindowSeconds: Int? = null,
        /** Null means untouched on edit so server preserves stored filters; empty list clears them. */
        val filters: List<WebhookFilterValue>? = null,
    ) : ScheduledTaskSchedule
}

data class ScheduleDraft(
    val mode: ScheduleMode = ScheduleMode.FIXED_TIME,
    val timeOfDay: String = "09:00",
    val weekdays: List<Int> = listOf(1, 2, 3, 4, 5),
    val intervalMinutes: String = "15",
    val signature: WebhookSignatureConfig? = null,
    val maxDeliveryAgeMinutes: String = "",
    val replayKey: String = "",
    val coalesceKey: String = "",
    val coalesceWindowSeconds: String = "",
    val filters: List<WebhookFilterDraft> = emptyList(),
    val savedFilters: List<WebhookFilterDraft> = emptyList(),
)

val DEFAULT_SCHEDULE_DRAFT: ScheduleDraft = ScheduleDraft()

data class ScheduledTaskDraft(
    val task: ScheduledTaskRecord? = null,
    val title: String = "",
    val prompt: String = "",
    val projectId: String? = null,
    val modelSelection: ScheduledTaskModelSelection? = null,
    val modelSelectionIsExplicit: Boolean = false,
    val schedule: ScheduleDraft = DEFAULT_SCHEDULE_DRAFT,
    val threadMode: ScheduledTaskThreadMode = ScheduledTaskThreadMode.NEW_THREAD,
    val notificationPolicyReset: Boolean = false,
    val workspace: ScheduledTaskWorkspace = ScheduledTaskWorkspace.WORKTREE,
    val baseRef: String = "",
    val checkoutPath: String = "",
    val enabled: Boolean = true,
    val notificationPolicy: String = "all_runs",
    val startFromOrigin: Boolean = true,
    val runtimeMode: ScheduledTaskRuntimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
    /** The chat of the bot a new task goes to. A saved task keeps its thread; only the computer can change it. */
    val botThreadId: String? = null,
)

sealed interface ScheduledTaskContextFields {
    data class Fields(
        val projectId: String,
        val modelSelection: ScheduledTaskModelSelection,
        val workspaceStrategy: ScheduledTaskWorkspaceStrategy,
    ) : ScheduledTaskContextFields

    data object Incomplete : ScheduledTaskContextFields
    data object ProjectUnavailable : ScheduledTaskContextFields
}

data class ScheduledTaskValidationError(
    val title: String,
    val message: String,
)

sealed interface ParsedDeliveryAge {
    data class Valid(val minutes: Int?) : ParsedDeliveryAge
    data object Invalid : ParsedDeliveryAge
}

sealed interface ParsedWebhookFilters {
    data class Valid(val filters: List<WebhookFilterValue>) : ParsedWebhookFilters
    data class Error(val message: String) : ParsedWebhookFilters
}

private fun draftSignature(draft: ScheduledTaskDraft): List<Any?> = listOf(
    draft.title,
    draft.prompt,
    draft.projectId,
    draft.modelSelection?.instanceId,
    draft.modelSelection?.model,
    draft.modelSelection?.options?.sortedBy { it.first },
    draft.schedule.mode,
    draft.schedule.timeOfDay,
    draft.schedule.weekdays.sorted(),
    draft.schedule.intervalMinutes,
    draft.schedule.maxDeliveryAgeMinutes,
    draft.schedule.replayKey,
    draft.schedule.coalesceKey,
    draft.schedule.coalesceWindowSeconds,
    draft.schedule.filters.map { Triple(it.path, it.op, it.value) },
    draft.threadMode,
    draft.workspace,
    draft.baseRef,
    draft.checkoutPath,
    draft.enabled,
    draft.notificationPolicy,
    draft.startFromOrigin,
    draft.runtimeMode,
    draft.botThreadId,
)

/** Matches RN features/settings/scheduledTaskDraft.ts:244-249. */
fun hasScheduledTaskDraftChanges(initial: ScheduledTaskDraft, current: ScheduledTaskDraft): Boolean =
    draftSignature(initial) != draftSignature(current)

/** Matches RN features/settings/scheduledTaskDraft.ts:251-272. */
fun createScheduledTaskDraft(
    projectId: String?,
    modelSelection: ScheduledTaskModelSelection?,
): ScheduledTaskDraft = ScheduledTaskDraft(
    task = null,
    title = "",
    prompt = "",
    projectId = projectId,
    modelSelection = modelSelection,
    modelSelectionIsExplicit = false,
    schedule = DEFAULT_SCHEDULE_DRAFT,
    threadMode = ScheduledTaskThreadMode.NEW_THREAD,
    workspace = ScheduledTaskWorkspace.WORKTREE,
    baseRef = "",
    checkoutPath = "",
    enabled = true,
    notificationPolicy = "all_runs",
    startFromOrigin = true,
    runtimeMode = ScheduledTaskRuntimeMode.FULL_ACCESS,
)

/** Matches RN features/settings/scheduledTaskDraft.ts:274-298. */
fun editScheduledTaskDraft(task: ScheduledTaskRecord): ScheduledTaskDraft {
    val workspace = when (task.workspaceStrategy) {
        is ScheduledTaskWorkspaceStrategy.Root -> ScheduledTaskWorkspace.ROOT
        is ScheduledTaskWorkspaceStrategy.ExistingWorktree -> ScheduledTaskWorkspace.EXISTING_WORKTREE
        is ScheduledTaskWorkspaceStrategy.Worktree -> ScheduledTaskWorkspace.WORKTREE
    }
    return ScheduledTaskDraft(
        task = task,
        title = task.title,
        prompt = task.prompt,
        projectId = task.projectId,
        modelSelection = task.modelSelection,
        modelSelectionIsExplicit = true,
        schedule = scheduleDraftForTask(task.schedule),
        threadMode = task.threadMode,
        workspace = workspace,
        baseRef = (task.workspaceStrategy as? ScheduledTaskWorkspaceStrategy.Worktree)?.baseRef.orEmpty(),
        checkoutPath = (task.workspaceStrategy as? ScheduledTaskWorkspaceStrategy.ExistingWorktree)?.worktreePath.orEmpty(),
        enabled = task.enabled,
        notificationPolicy = task.notificationPolicy ?: "all_runs",
        startFromOrigin = (task.workspaceStrategy as? ScheduledTaskWorkspaceStrategy.Worktree)?.startFromOrigin ?: true,
        runtimeMode = task.runtimeMode,
    )
}

/** Matches RN features/settings/scheduledTaskDraft.ts:313-343. */
fun scheduledTaskContextFields(
    draft: ScheduledTaskDraft,
    availableProjectIds: List<String>,
): ScheduledTaskContextFields {
    val existing = draft.task
    if (existing?.goatBotRoutine == true) {
        return ScheduledTaskContextFields.Fields(
            projectId = existing.projectId,
            modelSelection = existing.modelSelection,
            workspaceStrategy = existing.workspaceStrategy,
        )
    }
    if (draft.projectId == null ||
        draft.modelSelection == null ||
        (draft.workspace == ScheduledTaskWorkspace.EXISTING_WORKTREE && draft.checkoutPath.trim().isEmpty())
    ) {
        return ScheduledTaskContextFields.Incomplete
    }
    if (draft.projectId !in availableProjectIds) return ScheduledTaskContextFields.ProjectUnavailable
    val strategy = when (draft.workspace) {
        ScheduledTaskWorkspace.ROOT -> ScheduledTaskWorkspaceStrategy.Root
        ScheduledTaskWorkspace.EXISTING_WORKTREE ->
            ScheduledTaskWorkspaceStrategy.ExistingWorktree(draft.checkoutPath.trim())
        ScheduledTaskWorkspace.WORKTREE -> ScheduledTaskWorkspaceStrategy.Worktree(
            baseRef = draft.baseRef.trim().ifEmpty { "main" },
            startFromOrigin = draft.startFromOrigin,
        )
    }
    return ScheduledTaskContextFields.Fields(
        projectId = draft.projectId,
        modelSelection = draft.modelSelection,
        workspaceStrategy = strategy,
    )
}

/** Matches RN features/settings/scheduledTaskDraft.ts:349-383. */
fun keepsThread(draft: ScheduledTaskDraft, threadModes: Boolean = true): Boolean =
    if (draft.task == null) draft.botThreadId != null && draft.threadMode != ScheduledTaskThreadMode.NEW_THREAD else draft.task.threadId != null &&
        draft.threadMode != ScheduledTaskThreadMode.NEW_THREAD &&
        (!threadModes || draft.projectId == draft.task.projectId)

/** Important updates go to a thread that is there already, or to the one a saved fresh-session routine is about to make. */
fun offersImportantUpdates(draft: ScheduledTaskDraft, threadModes: Boolean = true): Boolean =
    keepsThread(draft, threadModes) || (draft.task != null && draft.threadMode == ScheduledTaskThreadMode.FRESH_SESSION)

private fun settleNotice(draft: ScheduledTaskDraft): ScheduledTaskDraft =
    if (keepsThread(draft)) draft.copy(notificationPolicyReset = false) else draft

fun withThreadMode(draft: ScheduledTaskDraft, threadMode: ScheduledTaskThreadMode): ScheduledTaskDraft =
    if (threadMode == ScheduledTaskThreadMode.NEW_THREAD && draft.notificationPolicy == "important_updates") {
        draft.copy(threadMode = threadMode, notificationPolicy = "all_runs", notificationPolicyReset = true)
    } else {
        settleNotice(draft.copy(threadMode = threadMode))
    }

/** Gives a new task to the bot whose chat is [threadId], or takes it back with null. A bot's runs continue in its chat. */
fun withBot(draft: ScheduledTaskDraft, threadId: String?): ScheduledTaskDraft = when {
    draft.task != null || threadId == draft.botThreadId -> draft
    threadId == null -> withThreadMode(draft.copy(botThreadId = null), ScheduledTaskThreadMode.NEW_THREAD)
    else -> withThreadMode(draft.copy(botThreadId = threadId), ScheduledTaskThreadMode.CONTINUE)
}

fun withProject(
    draft: ScheduledTaskDraft,
    projectId: String,
    threadModes: Boolean = true,
): ScheduledTaskDraft {
    if (projectId == draft.projectId) return draft
    val moved = draft.copy(projectId = projectId, baseRef = "", checkoutPath = "")
    return if (keepsThread(draft, threadModes) && !keepsThread(moved, threadModes) &&
        draft.notificationPolicy == "important_updates"
    ) {
        moved.copy(notificationPolicy = "all_runs", notificationPolicyReset = true)
    } else {
        settleNotice(moved)
    }
}

val SCHEDULED_TASK_DAYS: List<Pair<Int, String>> = listOf(
    1 to "Mon",
    2 to "Tue",
    3 to "Wed",
    4 to "Thu",
    5 to "Fri",
    6 to "Sat",
    0 to "Sun",
)

/** Matches RN features/settings/scheduledTaskPresentation.ts:253-265. */
fun repeatLabel(weekdays: Collection<Int>): String {
    val days = weekdays.toSet()
    if (days.size == 7 && (0..6).all { it in days }) return "Every day"
    if (days.size == 5 && listOf(1, 2, 3, 4, 5).all { it in days }) return "Weekdays"
    val joined = SCHEDULED_TASK_DAYS.filter { it.first in days }.joinToString(", ") { it.second }
    return joined.ifEmpty { "Choose days" }
}

/** Formats wall-clock HH:mm for display without timezone shift (RN scheduledTaskPresentation.ts:227-238). */
fun formatWallTime(value: String): String {
    val parts = value.split(":")
    val hours = parts.getOrNull(0)?.toIntOrNull() ?: return value
    val minutes = parts.getOrNull(1)?.toIntOrNull() ?: return value
    if (hours !in 0..23 || minutes !in 0..59) return value
    val suffix = if (hours < 12) "AM" else "PM"
    val displayHour = when {
        hours == 0 -> 12
        hours > 12 -> hours - 12
        else -> hours
    }
    return String.format(Locale.US, "%d:%02d %s", displayHour, minutes, suffix)
}

fun describeScheduledTaskSchedule(schedule: ScheduledTaskSchedule): String = when (schedule) {
    is ScheduledTaskSchedule.Webhook -> "On webhook"
    is ScheduledTaskSchedule.Interval -> {
        val minutes = maxOf(1L, schedule.everyMs / 60_000L)
        if (minutes == 1L) "Every minute" else "Every $minutes minutes"
    }
    is ScheduledTaskSchedule.FixedTime -> {
        val days = if (schedule.weekdays.isNullOrEmpty()) "Every day" else repeatLabel(schedule.weekdays)
        "$days at ${formatWallTime(schedule.timeOfDay)}"
    }
}

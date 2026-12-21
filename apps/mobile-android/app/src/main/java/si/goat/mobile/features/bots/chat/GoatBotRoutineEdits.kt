package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWorkspaceStrategy
import si.goat.mobile.features.settings.scheduledtasks.parseScheduledTaskTime

/** No context until the host's presentation, permissions and bound conversation are known. */
data class BotRoutineContext(
    val environmentId: String,
    val projectId: String,
    val threadId: String,
    val model: ScheduledTaskModelSelection,
    val goat2: Boolean,
    val mobileRoutineCrud: Boolean,
    val canWrite: Boolean,
    val canOperate: Boolean,
) {
    val showCrud get() = goat2 && mobileRoutineCrud
    val canManage get() = showCrud && canWrite && canOperate
    val checkInId get() = "goat-bot-check-in:$threadId"

    // packages/goat2-client/runtime/scheduledTasks/checkInPreset.ts
    fun checkIn(time: String, days: Set<Int>) = ScheduledTaskUpsertRequest(
        id = checkInId, title = "Check in",
        prompt = "Look over my GOAT Bot tasks: anything failed, stuck, waiting on my answer, or finished since you last checked in. " +
            "If something needs me, tell me in one short message. If nothing needs me, report no update.",
        projectId = projectId, threadId = threadId, enabled = true, notificationPolicy = "important_updates",
        schedule = ScheduledTaskSchedule.FixedTime(time, days.sorted()), modelSelection = model,
        workspaceStrategy = ScheduledTaskWorkspaceStrategy.Root, runtimeMode = ScheduledTaskRuntimeMode.APPROVAL_REQUIRED,
    )
}

internal val GoatBotFullSnapshot.canCheckIn: Boolean
    get() {
        val ctx = routineContext ?: return false
        return isOnline && routinesKnown && ctx.canWrite && ctx.canOperate && (!ctx.goat2 || ctx.mobileRoutineCrud) &&
            ctx.threadId.isNotBlank() && ctx.environmentId.isNotBlank() && ctx.projectId.isNotBlank() &&
            routines.none { it.id == ctx.checkInId }
    }

internal data class RoutineEditState(
    val pending: GoatBotRoutine? = null,
    val busy: Boolean = false,
    val deleteError: String? = null,
    val createError: String? = null,
)

internal class RoutineEdits(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val mutex: Mutex,
    private val snapshot: () -> GoatBotFullSnapshot?,
    private val commit: (GoatBotFullSnapshot) -> Unit,
) {
    private val mutable = MutableStateFlow(RoutineEditState())
    val state = mutable.asStateFlow()
    private var confirmationContext: BotRoutineContext? = null

    fun requestDelete(row: GoatBotRoutine) {
        val current = snapshot() ?: return
        if (mutable.value.busy || !current.isOnline || current.routineContext?.canManage != true || row !in current.routines) return
        confirmationContext = current.routineContext
        mutable.value = RoutineEditState(pending = row)
    }

    fun cancel() {
        if (!mutable.value.busy) {
            confirmationContext = null
            mutable.value = RoutineEditState()
        }
    }

    fun confirmDelete(row: GoatBotRoutine): Boolean {
        val ctx = confirmationContext ?: return false
        if (mutable.value.pending != row || mutable.value.busy) return false
        confirmationContext = null
        return write(ctx, row) { service.deleteRoutine(ctx, row.id) }
    }

    fun createCheckIn(time: String, days: Set<Int>): Boolean {
        val current = snapshot() ?: return false
        if (!current.canCheckIn || mutable.value.busy || mutable.value.pending != null ||
            time.length != 5 || parseScheduledTaskTime(time) == null || days.isEmpty() || days.any { it !in 0..6 }) return false
        val ctx = current.routineContext ?: return false
        val request = ctx.checkIn(time, days)
        return write(ctx, null) { service.saveCheckIn(ctx, request) }
    }

    private fun write(ctx: BotRoutineContext, row: GoatBotRoutine?, send: suspend () -> M4CResult<GoatBotFullSnapshot>): Boolean {
        fun allowed(): Boolean {
            val now = snapshot() ?: return false
            return now.isOnline && now.routineContext == ctx &&
                if (row == null) now.canCheckIn else ctx.canManage && row in now.routines
        }
        if (!allowed()) {
            cancel()
            return false
        }
        mutable.value = RoutineEditState(busy = true)
        scope.launch {
            try {
                mutex.withLock {
                    if (!allowed()) return@withLock
                    val result = send()
                    if (snapshot()?.routineContext != ctx) return@withLock
                    when (result) {
                        is M4CResult.Success -> commit(result.value)
                        is M4CResult.Failure -> mutable.value = if (row == null) {
                            RoutineEditState(createError = result.error.message)
                        } else RoutineEditState(deleteError = result.error.message)
                    }
                }
            } finally {
                mutable.value = mutable.value.copy(busy = false)
            }
        }
        return true
    }
}

internal fun ScheduledTaskRecord.toBotRoutine(previous: GoatBotRoutine? = null): GoatBotRoutine {
    val timing = when (val value = schedule) {
        is ScheduledTaskSchedule.Webhook -> GoatBotRoutineSchedule.Webhook
        is ScheduledTaskSchedule.Interval -> GoatBotRoutineSchedule.Interval(value.everyMs)
        is ScheduledTaskSchedule.FixedTime -> {
            val time = java.time.LocalTime.parse(value.timeOfDay)
            GoatBotRoutineSchedule.Calendar(value.weekdays.orEmpty().map {
                java.time.DayOfWeek.of(if (it == 0) 7 else it)
            }.toSet(), time.hour, time.minute)
        }
    }
    return GoatBotRoutine(id, title, prompt, enabled, timing, previous?.nextRunAtMillis, previous?.lastRunAtMillis,
        previous?.lastRunLabel, previous?.lastFailed ?: false, previous?.lastError, previous?.workTrigger ?: false,
        previous?.recentRuns.orEmpty())
}

/** The Preview roster and pairing fixtures use different identifiers for the same Preview machines. */
internal fun previewRoutineService(
    snapshot: GoatBotFullSnapshot, settings: PreviewSettingsSuiteService, botId: String?,
): PreviewGoatBotFullService {
    val environment = when (snapshot.environmentId) {
        "host-mac-lan", "env-studio" -> "env-studio"
        "host-cc03-ts", "env-build" -> "env-build"
        else -> return PreviewGoatBotFullService(snapshot.copy(routineContext = null))
    }
    val context = requireNotNull(snapshot.routineContext).copy(
        environmentId = environment, threadId = "preview:" + (botId ?: "main"),
        projectId = if (environment == "env-studio") "proj-goat" else "proj-infra",
    )
    val store = settings.scheduledTaskPreview
    val initial = snapshot.routines.map { row ->
        val input = context.checkIn("09:00", emptySet()).copy(
            id = "goat-bot-daily:" + context.threadId, title = row.title, prompt = row.prompt,
        )
        row.copy(id = (store.upsert(environment, input) as M4CResult.Success).value.id)
    }
    return PreviewGoatBotFullService(snapshot.copy(routineContext = context, routines = initial)).apply { sharedTasks = store }
}

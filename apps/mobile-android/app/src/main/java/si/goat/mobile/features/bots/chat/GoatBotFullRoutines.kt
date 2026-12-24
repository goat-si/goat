package si.goat.mobile.features.bots.chat

import java.text.Collator
import java.time.DayOfWeek
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import java.util.Locale

sealed interface GoatBotRoutineSchedule {
    data object Webhook : GoatBotRoutineSchedule

    data class Interval(val everyMillis: Long) : GoatBotRoutineSchedule

    data class Calendar(
        val weekdays: Set<DayOfWeek>,
        val hour: Int,
        val minute: Int,
    ) : GoatBotRoutineSchedule
}

enum class GoatBotRoutineRunOutcome {
    NEVER,
    RUNNING,
    COMPLETED,
    UNCONFIRMED,
    FAILED,
}

data class GoatBotRoutineRecentRun(
    val firingId: String,
    val status: String,
    val quiet: Boolean = false,
    val dispatchFailed: Boolean = false,
    val requestedAtMillis: Long? = null,
    val completedAtMillis: Long? = null,
    val origin: String? = null,
    val error: String? = null,
)

data class GoatBotRoutine(
    val id: String,
    val title: String,
    val prompt: String,
    val enabled: Boolean,
    val schedule: GoatBotRoutineSchedule,
    val nextRunAtMillis: Long?,
    val lastRunAtMillis: Long?,
    val lastRunLabel: String?,
    val lastFailed: Boolean,
    val lastError: String?,
    val workTrigger: Boolean = false,
    val recentRuns: List<GoatBotRoutineRecentRun> = emptyList(),
    /** The host could not read this routine's run history, so [recentRuns] may miss some. */
    val recentRunsIncomplete: Boolean = false,
)

data class GoatBotRunConfirmation(
    val routineId: String,
    val routineTitle: String,
    val machineName: String,
) {
    val title: String
        get() = "Run routine on $machineName?"

    val message: String
        get() = "Start “$routineTitle” now on $machineName?"

    val confirmLabel: String
        get() = "Run on $machineName"

    val cancelLabel: String
        get() = "Cancel"
}

object GoatBotRoutineFormat {
    const val VISIBLE_LIMIT = 5
    const val SHOW_MORE = "Show more"
    const val SHOW_LESS = "Show less"

    private val weekdayLabels = listOf("Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat")

    fun sort(routines: List<GoatBotRoutine>): List<GoatBotRoutine> {
        val collator = Collator.getInstance(Locale.ROOT).apply { strength = Collator.TERTIARY }
        return routines.sortedWith(
            compareBy<GoatBotRoutine>({ !it.enabled }, { it.nextRunAtMillis ?: Long.MAX_VALUE })
                .thenComparator { left, right -> collator.compare(left.title, right.title) },
        )
    }

    fun scheduleText(schedule: GoatBotRoutineSchedule, locale: Locale = Locale.US): String = when (schedule) {
        GoatBotRoutineSchedule.Webhook -> "On webhook"
        is GoatBotRoutineSchedule.Interval -> intervalText(schedule.everyMillis)
        is GoatBotRoutineSchedule.Calendar -> calendarText(schedule, locale)
    }

    fun nextText(routine: GoatBotRoutine, nowMillis: Long): String {
        if (!routine.enabled) return "Paused"
        if (routine.schedule is GoatBotRoutineSchedule.Webhook) return "Listening"
        val next = routine.nextRunAtMillis ?: return "Not scheduled"
        val diff = next - nowMillis
        return if (diff <= 60_000L) "Next run due" else "Next run ${timeUntil(diff)}"
    }

    fun resolveOutcome(routine: GoatBotRoutine): GoatBotRoutineRunOutcome {
        if (routine.lastRunAtMillis == null && routine.lastRunLabel.isNullOrBlank() && routine.lastError.isNullOrBlank()) {
            return GoatBotRoutineRunOutcome.NEVER
        }
        val label = routine.lastRunLabel?.trim()?.lowercase(Locale.ROOT).orEmpty()
        val err = routine.lastError?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (isUnconfirmedMessage(err) || label in UNCONFIRMED_LABELS) {
            return GoatBotRoutineRunOutcome.UNCONFIRMED
        }
        if (routine.lastFailed || label == "failed" || label == "dispatch failed" || label == "error") {
            return GoatBotRoutineRunOutcome.FAILED
        }
        if (err.isNotEmpty() && (label == "completed" || label == "succeeded" || label.isEmpty())) {
            return GoatBotRoutineRunOutcome.UNCONFIRMED
        }
        if (label in RUNNING_LABELS) {
            return GoatBotRoutineRunOutcome.RUNNING
        }
        if (label == "completed" || label == "succeeded") {
            return GoatBotRoutineRunOutcome.COMPLETED
        }
        return if (routine.lastRunAtMillis != null) GoatBotRoutineRunOutcome.UNCONFIRMED else GoatBotRoutineRunOutcome.NEVER
    }

    fun resolveRecentRunOutcome(run: GoatBotRoutineRecentRun): GoatBotRoutineRunOutcome {
        val status = run.status.trim().lowercase(Locale.ROOT)
        val err = run.error?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (isUnconfirmedMessage(err) || status in UNCONFIRMED_LABELS) {
            return GoatBotRoutineRunOutcome.UNCONFIRMED
        }
        if (run.dispatchFailed || status == "failed" || status == "error") {
            return GoatBotRoutineRunOutcome.FAILED
        }
        if (err.isNotEmpty() && (status == "completed" || status == "succeeded")) {
            return GoatBotRoutineRunOutcome.UNCONFIRMED
        }
        if (status in RUNNING_LABELS) return GoatBotRoutineRunOutcome.RUNNING
        if (status == "completed" || status == "succeeded") return GoatBotRoutineRunOutcome.COMPLETED
        return GoatBotRoutineRunOutcome.UNCONFIRMED
    }

    fun isUnconfirmedMessage(lowerText: String): Boolean {
        if (lowerText.isEmpty()) return false
        return lowerText.contains("could not confirm") ||
            lowerText.contains("couldn't confirm") ||
            lowerText.contains("unconfirmed") ||
            lowerText.contains("outcome unavailable") ||
            lowerText.contains("could not verify")
    }

    fun lastText(routine: GoatBotRoutine, nowMillis: Long): String {
        val outcome = resolveOutcome(routine)
        if (outcome == GoatBotRoutineRunOutcome.NEVER) return "Not run yet"
        val ago = routine.lastRunAtMillis?.let { " ${agoText(it, nowMillis)}" }.orEmpty()
        val label = when (outcome) {
            GoatBotRoutineRunOutcome.UNCONFIRMED -> "unconfirmed"
            GoatBotRoutineRunOutcome.FAILED -> routine.lastRunLabel?.trim()?.lowercase(Locale.ROOT)
                ?.takeIf { it.isNotEmpty() && it != "completed" && it != "succeeded" } ?: "failed"
            GoatBotRoutineRunOutcome.RUNNING -> routine.lastRunLabel?.trim()?.lowercase(Locale.ROOT)
                ?.takeIf { it.isNotEmpty() } ?: "running"
            GoatBotRoutineRunOutcome.COMPLETED -> "completed"
            GoatBotRoutineRunOutcome.NEVER -> "not run yet"
        }
        val error = routine.lastError?.lineSequence()?.firstOrNull()?.trim().orEmpty()
        return "Last run$ago · $label" + if (error.isEmpty()) "" else ": $error"
    }

    fun agoTextPublic(atMillis: Long, nowMillis: Long): String = agoText(atMillis, nowMillis)

    private val RUNNING_LABELS = setOf("running", "dispatching", "queued", "in_progress")
    private val UNCONFIRMED_LABELS = setOf(
        "unconfirmed",
        "interrupted",
        "rolled_back",
        "rolled back",
        "outcome unavailable",
        "unknown",
        "dispatched (legacy)",
        "cancelled",
    )

    fun switchLabel(enabled: Boolean, title: String): String = if (enabled) "Pause $title" else "Resume $title"

    fun webhookDetail(enabled: Boolean): String = if (enabled) {
        "Deliveries to the webhook URL start this routine."
    } else {
        "Resume this trigger to run it on incoming deliveries."
    }

    fun pauseError(detail: String) = "Couldn't pause this routine: $detail"

    fun resumeError(detail: String) = "Couldn't resume this routine: $detail"

    fun runError(detail: String) = "Couldn't run this routine: $detail"

    private fun intervalText(everyMillis: Long): String {
        if (everyMillis % 60_000L == 0L) return "Every ${everyMillis / 60_000L} min"
        return "Every ${(everyMillis + 500L) / 1_000L} sec"
    }

    private fun calendarText(schedule: GoatBotRoutineSchedule.Calendar, locale: Locale): String {
        val ordered = schedule.weekdays.sortedBy { it.value % 7 }
        val days = when {
            ordered.isEmpty() -> "Daily"
            ordered.size == 5 && ordered.map { it.value % 7 }.toSet() == setOf(1, 2, 3, 4, 5) -> "Weekdays"
            else -> ordered.joinToString(", ") { weekdayLabels[it.value % 7] }
        }
        val time = DateTimeFormatter.ofPattern("h:mm a", locale).format(LocalTime.of(schedule.hour, schedule.minute))
        return "$days at $time"
    }

    private fun timeUntil(diffMs: Long): String {
        val minutes = (diffMs + 59_999L) / 60_000L
        if (minutes < 60L) return "in ${minutes}m"
        val hours = (minutes + 30L) / 60L
        if (hours < 24L) return "in ${hours}h"
        return "in ${(hours + 12L) / 24L}d"
    }

    private fun agoText(atMillis: Long, nowMillis: Long): String {
        val minutes = (nowMillis - atMillis).coerceAtLeast(0L) / 60_000L
        return when {
            minutes < 1L -> "just now"
            minutes < 60L -> "${minutes}m ago"
            minutes < 1_440L -> "${minutes / 60L}h ago"
            else -> "${minutes / 1_440L}d ago"
        }
    }
}

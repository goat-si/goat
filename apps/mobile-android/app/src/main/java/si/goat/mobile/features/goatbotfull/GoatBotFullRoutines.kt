package si.goat.mobile.features.goatbotfull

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

    fun lastText(routine: GoatBotRoutine, nowMillis: Long): String {
        if (routine.lastRunAtMillis == null && routine.lastRunLabel.isNullOrBlank()) return "Not run yet"
        val ago = routine.lastRunAtMillis?.let { " ${agoText(it, nowMillis)}" }.orEmpty()
        val label = routine.lastRunLabel?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.isNotEmpty() }
            ?: "outcome unavailable"
        val error = routine.lastError?.lineSequence()?.firstOrNull()?.trim().orEmpty()
        return "Last run$ago · $label" + if (error.isEmpty()) "" else ": $error"
    }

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

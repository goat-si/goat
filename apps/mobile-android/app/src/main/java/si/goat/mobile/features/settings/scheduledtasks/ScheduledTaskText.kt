package si.goat.mobile.features.settings.scheduledtasks

import android.text.format.DateFormat
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.settings.localizedSettingsText

/** [repeatLabel] in the app's language. A hand-picked set of days is translated one day at a time. */
@Composable
internal fun localizedRepeatLabel(weekdays: Collection<Int>): String {
    val label = repeatLabel(weekdays)
    val picked = SCHEDULED_TASK_DAYS.filter { it.first in weekdays }
    val names = picked.map { localizedSettingsText(it.second) }
    val listsDays = picked.isNotEmpty() && label == picked.joinToString(", ") { it.second }
    return if (listsDays) names.joinToString(", ") else localizedSettingsText(label)
}

/** [describeScheduledTaskSchedule] in the app's language. English keeps that exact text. */
@Composable
internal fun localizedScheduleDescription(schedule: ScheduledTaskSchedule): String {
    val canonical = describeScheduledTaskSchedule(schedule)
    val translated = localizedSettingsText("Every day") != "Every day"
    if (!translated || schedule !is ScheduledTaskSchedule.FixedTime) return localizedSettingsText(canonical)
    val weekdays = schedule.weekdays?.takeIf { it.isNotEmpty() } ?: SCHEDULED_TASK_DAYS.map { it.first }
    val time = scheduledTaskTimeLabel(schedule.timeOfDay, DateFormat.is24HourFormat(LocalContext.current))
    val label = repeatLabel(weekdays)
    // "Mon, Wed at 9:00" has too few fixed words to be matched as a whole, so its parts are joined here.
    return if (label == "Every day" || label == "Weekdays") {
        localizedSettingsText("$label at $time")
    } else {
        "${localizedRepeatLabel(weekdays)} · $time"
    }
}

/** What starts the task, for a trigger that is set up on the computer. */
@Composable
internal fun ScheduledTaskReadOnlyTrigger.localizedLabel(): String = when (this) {
    is ScheduledTaskReadOnlyTrigger.AppEvent -> {
        val event = stringResource(R.string.b26_task_app_event)
        val app = provider.replace('_', ' ').trim().replaceFirstChar(Char::titlecase)
        if (app.isEmpty()) event else "$event · $app"
    }
    ScheduledTaskReadOnlyTrigger.Unknown -> stringResource(R.string.b26_task_unknown_trigger)
}

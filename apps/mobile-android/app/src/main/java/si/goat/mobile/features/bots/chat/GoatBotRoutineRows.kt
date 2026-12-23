package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.WarningAmber
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.time.DayOfWeek
import java.time.LocalTime
import java.time.format.DateTimeFormatter
import java.util.Locale

@Composable
internal fun GoatBotRoutineBlock(
    routine: GoatBotRoutine,
    nowMillis: Long,
    toggling: Boolean,
    running: Boolean,
    access: BotRoutineContext?,
    editing: Boolean,
    onEdit: (() -> Unit)?,
    onDelete: () -> Unit,
    onToggle: (Boolean) -> Unit,
    onRun: () -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember(routine.id) { mutableStateOf(false) }
    val busy = toggling || running || editing
    val operate = !busy && access?.canOperate != false
    val webhook = routine.schedule is GoatBotRoutineSchedule.Webhook
    val outcome = GoatBotRoutineFormat.resolveOutcome(routine)
    val nextLabel = localizedRoutineNextText(routine, nowMillis)
    val lastLabel = localizedRoutineLastText(routine, outcome, nowMillis)

    val outcomeIcon = when (outcome) {
        GoatBotRoutineRunOutcome.COMPLETED -> Icons.Outlined.CheckCircle
        GoatBotRoutineRunOutcome.UNCONFIRMED -> Icons.Outlined.WarningAmber
        GoatBotRoutineRunOutcome.FAILED -> Icons.Outlined.ErrorOutline
        GoatBotRoutineRunOutcome.RUNNING,
        GoatBotRoutineRunOutcome.NEVER,
        -> Icons.Outlined.Schedule
    }
    val outcomeTint = when (outcome) {
        GoatBotRoutineRunOutcome.COMPLETED -> colors.statusOnline
        GoatBotRoutineRunOutcome.UNCONFIRMED -> colors.warning
        GoatBotRoutineRunOutcome.FAILED -> colors.danger
        GoatBotRoutineRunOutcome.RUNNING -> colors.focus
        GoatBotRoutineRunOutcome.NEVER -> colors.foregroundMuted
    }
    val outcomeTextColor = when (outcome) {
        GoatBotRoutineRunOutcome.UNCONFIRMED -> colors.warning
        GoatBotRoutineRunOutcome.FAILED -> colors.danger
        else -> colors.foregroundMuted
    }
    val outcomeTag = when (outcome) {
        GoatBotRoutineRunOutcome.UNCONFIRMED -> "routine-outcome-unconfirmed-${routine.id}"
        GoatBotRoutineRunOutcome.FAILED -> "routine-outcome-failed-${routine.id}"
        GoatBotRoutineRunOutcome.COMPLETED -> "routine-outcome-completed-${routine.id}"
        GoatBotRoutineRunOutcome.RUNNING -> "routine-outcome-running-${routine.id}"
        GoatBotRoutineRunOutcome.NEVER -> "routine-outcome-never-${routine.id}"
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val promptToggleLabel = stringResource(
                if (expanded) R.string.bot_routine_hide_prompt else R.string.bot_routine_show_prompt,
            )
            val scheduleLabel = localizedRoutineScheduleText(routine.schedule)
            Column(
                modifier = Modifier
                    .weight(1f)
                    .clickable(onClickLabel = promptToggleLabel) { expanded = !expanded }
                    .padding(end = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = routine.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = if (webhook) Icons.Outlined.Link else Icons.Outlined.Schedule,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = "$scheduleLabel · $nextLabel",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Row(
                    modifier = Modifier.testTag(outcomeTag),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Icon(
                        imageVector = outcomeIcon,
                        contentDescription = null,
                        tint = outcomeTint,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = lastLabel,
                        style = MaterialTheme.typography.bodySmall,
                        color = outcomeTextColor,
                    )
                }
                if (webhook) {
                    Text(
                        text = when {
                            routine.enabled && routine.workTrigger -> stringResource(R.string.bot_routine_webhook_work_trigger)
                            routine.enabled -> stringResource(R.string.bot_routine_webhook_active)
                            else -> stringResource(R.string.bot_routine_webhook_paused)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Switch(
                checked = routine.enabled,
                onCheckedChange = onToggle,
                enabled = operate && (!routine.workTrigger || access?.canManage == true),
                modifier = Modifier.semantics {
                    contentDescription = GoatBotRoutineFormat.switchLabel(routine.enabled, routine.title)
                },
                colors = SwitchDefaults.colors(
                    checkedTrackColor = colors.switchActiveTrack,
                    checkedThumbColor = colors.switchActiveThumb,
                    uncheckedTrackColor = colors.switchInactiveTrack,
                    uncheckedThumbColor = colors.switchInactiveThumb,
                    uncheckedBorderColor = colors.border,
                ),
            )
        }

        if (routine.recentRuns.isNotEmpty()) {
            GoatBotRoutineRecentRunsStrip(
                routineId = routine.id,
                runs = routine.recentRuns,
                nowMillis = nowMillis,
            )
        }

        if (routine.recentRunsIncomplete) {
            Text(stringResource(R.string.b22_bot_runs_unread), style = MaterialTheme.typography.bodySmall, color = colors.warning)
        }

        if (expanded && routine.prompt.isNotBlank()) {
            Text(
                text = routine.prompt,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (webhook && routine.workTrigger) {
            Text(
                text = if (access?.canManage == true) {
                    stringResource(R.string.goat_bot_routine_rotate_from_edit)
                } else {
                    stringResource(R.string.bot_routine_webhook_manage_desktop)
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }

        val showCrud = access?.showCrud == true
        if (!webhook || showCrud) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (!webhook) {
                    val runNowLabel = stringResource(R.string.fleet_run_now)
                    TextButton(
                        onClick = onRun,
                        enabled = operate,
                        modifier = Modifier
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .semantics { contentDescription = "$runNowLabel ${routine.title}" },
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.foreground,
                            disabledContentColor = colors.foregroundMuted,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.PlayArrow,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(runNowLabel, style = MaterialTheme.typography.labelLarge)
                    }
                }
                if (showCrud && onEdit != null) {
                    TextButton(
                        enabled = !busy && access!!.canManage,
                        onClick = onEdit,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.foregroundMuted,
                            disabledContentColor = colors.foregroundTertiary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Edit,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(stringResource(R.string.action_edit), style = MaterialTheme.typography.labelLarge)
                    }
                }
                Spacer(modifier = Modifier.weight(1f))
                if (showCrud) {
                    TextButton(
                        enabled = !busy && access!!.canManage,
                        onClick = onDelete,
                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                        colors = ButtonDefaults.textButtonColors(
                            contentColor = colors.danger.copy(alpha = 0.85f),
                            disabledContentColor = colors.foregroundTertiary,
                        ),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.DeleteOutline,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp),
                        )
                        Spacer(modifier = Modifier.size(4.dp))
                        Text(stringResource(R.string.library_rn_da49b8271b9dffa0), style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }
    }
}

@Composable
internal fun localizedRoutineScheduleText(schedule: GoatBotRoutineSchedule): String = when (schedule) {
    GoatBotRoutineSchedule.Webhook -> stringResource(R.string.bot_routine_schedule_webhook)
    is GoatBotRoutineSchedule.Interval -> {
        val minutes = (schedule.everyMillis / 60_000L).coerceAtLeast(1L)
        if (minutes < 60L || minutes % 60L != 0L) {
            stringResource(R.string.bot_routine_schedule_every_minutes, minutes)
        } else {
            val hours = minutes / 60L
            if (hours == 1L) {
                stringResource(R.string.bot_routine_schedule_every_hour)
            } else {
                stringResource(R.string.bot_routine_schedule_every_hours, hours)
            }
        }
    }
    is GoatBotRoutineSchedule.Calendar -> {
        val time = LocalTime.of(schedule.hour.coerceIn(0, 23), schedule.minute.coerceIn(0, 59))
            .format(DateTimeFormatter.ofPattern("h:mm a", Locale.getDefault()))
        val days = schedule.weekdays
        when {
            days.isEmpty() || days.size == 7 -> stringResource(R.string.bot_routine_schedule_daily, time)
            days == setOf(DayOfWeek.MONDAY, DayOfWeek.TUESDAY, DayOfWeek.WEDNESDAY, DayOfWeek.THURSDAY, DayOfWeek.FRIDAY) ->
                stringResource(R.string.bot_routine_schedule_weekdays, time)
            days == setOf(DayOfWeek.SATURDAY, DayOfWeek.SUNDAY) ->
                stringResource(R.string.bot_routine_schedule_weekends, time)
            else -> {
                val ordered = listOf(
                    DayOfWeek.SUNDAY to stringResource(R.string.bot_routine_weekday_sun),
                    DayOfWeek.MONDAY to stringResource(R.string.bot_routine_weekday_mon),
                    DayOfWeek.TUESDAY to stringResource(R.string.bot_routine_weekday_tue),
                    DayOfWeek.WEDNESDAY to stringResource(R.string.bot_routine_weekday_wed),
                    DayOfWeek.THURSDAY to stringResource(R.string.bot_routine_weekday_thu),
                    DayOfWeek.FRIDAY to stringResource(R.string.bot_routine_weekday_fri),
                    DayOfWeek.SATURDAY to stringResource(R.string.bot_routine_weekday_sat),
                ).filter { it.first in days }.joinToString(", ") { it.second }
                stringResource(R.string.bot_routine_schedule_days_at, ordered, time)
            }
        }
    }
}

@Composable
private fun localizedRoutineNextText(routine: GoatBotRoutine, nowMillis: Long): String {
    if (!routine.enabled) return stringResource(R.string.bot_routine_next_paused)
    if (routine.schedule is GoatBotRoutineSchedule.Webhook) return stringResource(R.string.bot_routine_next_listening)
    val next = routine.nextRunAtMillis ?: return stringResource(R.string.bot_routine_next_unscheduled)
    val diff = next - nowMillis
    if (diff <= 60_000L) return stringResource(R.string.bot_routine_next_due_soon)
    val minutes = (diff + 59_999L) / 60_000L
    if (minutes < 60L) return stringResource(R.string.bot_routine_next_in_minutes, minutes)
    val hours = (minutes + 30L) / 60L
    if (hours < 24L) return stringResource(R.string.bot_routine_next_in_hours, hours)
    val days = (hours + 12L) / 24L
    return stringResource(R.string.bot_routine_next_in_days, days)
}

@Composable
internal fun localizedRoutineAgoText(timestampMillis: Long, nowMillis: Long): String {
    val diff = (nowMillis - timestampMillis).coerceAtLeast(0L)
    val minutes = diff / 60_000L
    if (minutes < 1L) return stringResource(R.string.bot_routine_ago_just_now)
    if (minutes < 60L) return stringResource(R.string.bot_routine_ago_minutes, minutes)
    val hours = minutes / 60L
    if (hours < 24L) return stringResource(R.string.bot_routine_ago_hours, hours)
    return stringResource(R.string.bot_routine_ago_days, hours / 24L)
}

@Composable
private fun localizedRoutineLastText(
    routine: GoatBotRoutine,
    outcome: GoatBotRoutineRunOutcome,
    nowMillis: Long,
): String {
    if (outcome == GoatBotRoutineRunOutcome.NEVER) return stringResource(R.string.bot_routine_status_never)
    val prefix = stringResource(R.string.bot_routine_last_run_prefix)
    val ago = routine.lastRunAtMillis?.let { " ${localizedRoutineAgoText(it, nowMillis)}" }.orEmpty()
    val statusWord = localizedRoutineOutcomeLabel(outcome)
    val error = routine.lastError?.lineSequence()?.firstOrNull()?.trim().orEmpty()
    return "$prefix$ago · $statusWord" + if (error.isEmpty()) "" else ": $error"
}

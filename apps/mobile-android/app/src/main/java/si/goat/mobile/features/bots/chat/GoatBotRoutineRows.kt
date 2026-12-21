package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.foundation.clickable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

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
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(
                modifier = Modifier
                    .weight(1f)
                    .clickable(onClickLabel = if (expanded) "Hide prompt" else "Show prompt") { expanded = !expanded }
                    .padding(end = 12.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = routine.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Text(
                    text = GoatBotRoutineFormat.scheduleText(routine.schedule) +
                        " · " + GoatBotRoutineFormat.nextText(routine, nowMillis),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
                Text(
                    text = GoatBotRoutineFormat.lastText(routine, nowMillis),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (routine.lastFailed) colors.danger else colors.foregroundMuted,
                )
                if (webhook) {
                    Text(
                        text = if (routine.enabled && routine.workTrigger) "Signed deliveries to the webhook URL start work in its project."
                            else GoatBotRoutineFormat.webhookDetail(routine.enabled),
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
        if (expanded) Text(routine.prompt, color = colors.foregroundMuted)
        if (webhook && routine.workTrigger) {
            Text(if (access?.canManage == true) stringResource(R.string.goat_bot_routine_rotate_from_edit)
                else "Manage the URL and signing secret on web or desktop.", color = colors.foregroundMuted)
        }
        if (access?.showCrud == true) {
            Row {
                if (onEdit != null) TextButton(enabled = !busy && access.canManage, onClick = onEdit) { Text(stringResource(R.string.action_edit)) }
                TextButton(enabled = !busy && access.canManage, onClick = onDelete) { Text(stringResource(R.string.library_rn_da49b8271b9dffa0)) }
            }
        }
        if (!webhook) {
            val runNowLabel = stringResource(R.string.fleet_run_now)
            TextButton(
                onClick = onRun,
                enabled = operate,
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "$runNowLabel " + routine.title },
                colors = ButtonDefaults.textButtonColors(
                    contentColor = colors.foreground,
                    disabledContentColor = colors.foregroundMuted,
                ),
            ) {
                Text(runNowLabel, style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

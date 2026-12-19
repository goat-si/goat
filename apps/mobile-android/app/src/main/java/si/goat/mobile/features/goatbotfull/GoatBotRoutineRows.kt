package si.goat.mobile.features.goatbotfull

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
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun GoatBotRoutineBlock(
    routine: GoatBotRoutine,
    nowMillis: Long,
    toggling: Boolean,
    running: Boolean,
    onToggle: (Boolean) -> Unit,
    onRun: () -> Unit,
) {
    val colors = GoatTheme.colors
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
                        text = GoatBotRoutineFormat.webhookDetail(routine.enabled),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Switch(
                checked = routine.enabled,
                onCheckedChange = onToggle,
                enabled = !toggling,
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
        if (!webhook) {
            TextButton(
                onClick = onRun,
                enabled = !running,
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = "Run now " + routine.title },
                colors = ButtonDefaults.textButtonColors(
                    contentColor = colors.foreground,
                    disabledContentColor = colors.foregroundMuted,
                ),
            ) {
                Text("Run now", style = MaterialTheme.typography.labelLarge)
            }
        }
    }
}

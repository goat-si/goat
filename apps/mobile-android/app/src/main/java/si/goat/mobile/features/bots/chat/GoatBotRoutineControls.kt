package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskTimeRow
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun RoutineManagement(snapshot: GoatBotFullSnapshot, edits: RoutineEdits) {
    val state by edits.state.collectAsStateWithLifecycle()
    state.pending?.let { row ->
        AlertDialog(
            onDismissRequest = edits::cancel,
            title = { Text(stringResource(R.string.goat_bot_routine_delete_title)) },
            text = { Text(row.title) },
            confirmButton = {
                TextButton(onClick = { edits.confirmDelete(row) }) {
                    Text(stringResource(R.string.library_rn_da49b8271b9dffa0), color = GoatTheme.colors.danger)
                }
            },
            dismissButton = { TextButton(onClick = edits::cancel) { Text(stringResource(R.string.bot_roster_cancel)) } },
        )
    }
    state.deleteError?.let {
        Text(stringResource(R.string.goat_bot_routine_delete_failed, it), color = GoatTheme.colors.danger,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
    }
    if (snapshot.canCheckIn) CheckInForm(edits, state)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CheckInForm(edits: RoutineEdits, state: RoutineEditState) {
    var open by remember { mutableStateOf(false) }
    var time by remember { mutableStateOf("09:00") }
    var days by remember { mutableStateOf(setOf(1, 2, 3, 4, 5)) }
    if (!open) {
        TextButton(onClick = { open = true }, enabled = !state.busy) { Text(stringResource(R.string.bot_routine_check_in)) }
        return
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.bot_routine_check_in), style = MaterialTheme.typography.titleMedium)
        ScheduledTaskTimeRow(time, null, !state.busy) { time = it }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            val names = listOf(
                stringResource(R.string.bot_routine_weekday_sun),
                stringResource(R.string.bot_routine_weekday_mon),
                stringResource(R.string.bot_routine_weekday_tue),
                stringResource(R.string.bot_routine_weekday_wed),
                stringResource(R.string.bot_routine_weekday_thu),
                stringResource(R.string.bot_routine_weekday_fri),
                stringResource(R.string.bot_routine_weekday_sat),
            )
            for (day in listOf(1, 2, 3, 4, 5, 6, 0)) {
                FilterChip(
                    selected = day in days,
                    enabled = !state.busy,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                    onClick = {
                        val next = if (day in days) days - day else days + day
                        if (next.isNotEmpty()) days = next
                    },
                    label = { Text(names[day]) },
                )
            }
        }
        state.createError?.let {
            Text(stringResource(R.string.bot_routine_checkin_save_failed, it), color = GoatTheme.colors.danger)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            TextButton(enabled = !state.busy, onClick = { edits.cancel(); open = false }) { Text(stringResource(R.string.bot_roster_cancel)) }
            TextButton(enabled = !state.busy, onClick = { edits.createCheckIn(time, days) }) { Text(stringResource(R.string.library_rn_762fcce45b65eea9)) }
        }
    }
}

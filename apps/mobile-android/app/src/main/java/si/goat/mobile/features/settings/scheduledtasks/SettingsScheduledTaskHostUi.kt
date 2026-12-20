package si.goat.mobile.features.settings.scheduledtasks

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import android.text.format.DateFormat
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Calendar
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * RN ScheduledTaskContextSections.tsx fixedRunContext (R14-B10): on a GOAT 2 host the routine runs with its bound
 * thread's model and folder, or the machine's default model in the project folder, so only the project shows, locked
 * once the routine is saved, with that note.
 */
@Composable
internal fun ScheduledTaskFixedContext(
    state: SettingsScheduledTaskEditorUiState,
    draft: ScheduledTaskDraft,
    viewModel: SettingsScheduledTaskEditorViewModel,
    locked: Boolean,
) {
    val colors = GoatTheme.colors
    val projects = state.availableProjects
    val projectTitle = projects.firstOrNull { it.id == draft.projectId }?.title
        ?: if (projects.isNotEmpty()) "Choose project" else "No projects available"
    TaskSectionCard("Context") {
        if (draft.task != null) {
            TaskPickerRow(label = "Project", value = projectTitle, enabled = false, onClick = {})
        } else {
            TaskSelectRow(
                label = "Project",
                value = projectTitle,
                enabled = !locked,
                choices = projects.map { TaskMenuChoice(it.id, it.title, it.id == draft.projectId) },
                onSelect = viewModel::selectProject,
            )
        }
        HorizontalDivider(color = colors.divider)
        Text(
            stringResource(R.string.scheduled_tasks_fixed_context_note),
            modifier = Modifier.padding(16.dp),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}

/**
 * RN WebhookSecretOnceSheet.tsx (R14-B13): the new signing secret, shown once. It lives only in the editor's state
 * while the sheet is open and is dropped when the sheet closes. The copy is marked sensitive so Android 13+ hides it
 * in the clipboard preview.
 */
@Composable
@OptIn(ExperimentalMaterial3Api::class)
internal fun WebhookSecretOnceSheet(secret: String, onClose: () -> Unit) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    GoatModalSheet(
        onDismissRequest = onClose,
        title = stringResource(R.string.scheduled_tasks_webhook_signing_secret_title),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(
                stringResource(R.string.scheduled_tasks_webhook_secret_once_warning),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            SelectionContainer {
                Text(secret, style = GoatTokens.MonoStyle, color = colors.foreground)
            }
            OutlinedButton(
                onClick = {
                    copySensitiveText(context, secret)
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) { Text(stringResource(R.string.scheduled_tasks_copy_secret)) }
            Button(
                onClick = onClose,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) { Text("Done") }
        }
    }
}

private fun copySensitiveText(context: Context, text: String) {
    val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return
    val clip = ClipData.newPlainText("Webhook signing secret", text)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    }
    clipboard.setPrimaryClip(clip)
}

/** "09:30" shown in the phone's time format, or the text as typed when it is not a time. */
internal fun scheduledTaskTimeLabel(timeOfDay: String, is24Hour: Boolean, locale: java.util.Locale = java.util.Locale.getDefault()): String {
    val (hour, minute) = parseScheduledTaskTime(timeOfDay) ?: return timeOfDay
    val calendar = Calendar.getInstance(locale).apply {
        set(Calendar.HOUR_OF_DAY, hour)
        set(Calendar.MINUTE, minute)
    }
    val pattern = if (is24Hour) "HH:mm" else "h:mm a"
    return java.text.SimpleDateFormat(pattern, locale).format(calendar.time)
}

internal fun parseScheduledTaskTime(timeOfDay: String): Pair<Int, Int>? {
    val match = Regex("^(\\d{1,2}):(\\d{2})$").matchEntire(timeOfDay.trim()) ?: return null
    val hour = match.groupValues[1].toInt()
    val minute = match.groupValues[2].toInt()
    return if (hour in 0..23 && minute in 0..59) hour to minute else null
}

/**
 * RN's Time row with the platform time picker (SettingsScheduledTasksRouteScreen.tsx:830-862; R14-B10): the row
 * shows the time in the phone's format with the environment's time zone and opens a Material 3 time picker.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ScheduledTaskTimeRow(
    timeOfDay: String,
    timeZone: String?,
    enabled: Boolean,
    onTimeChange: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val is24Hour = DateFormat.is24HourFormat(context)
    val shown = scheduledTaskTimeLabel(timeOfDay, is24Hour) + if (timeZone.isNullOrBlank()) "" else " $timeZone"
    var open by remember { mutableStateOf(false) }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button) { open = true }
            .semantics { contentDescription = "Time, $shown" }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Time", style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        Text(
            shown,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            textAlign = androidx.compose.ui.text.style.TextAlign.End,
        )
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
    }
    if (open) {
        val (hour, minute) = parseScheduledTaskTime(timeOfDay) ?: (9 to 0)
        val pickerState = rememberTimePickerState(initialHour = hour, initialMinute = minute, is24Hour = is24Hour)
        AlertDialog(
            onDismissRequest = { open = false },
            text = { TimePicker(state = pickerState) },
            confirmButton = {
                TextButton(onClick = {
                    open = false
                    onTimeChange(String.format(java.util.Locale.ROOT, "%02d:%02d", pickerState.hour, pickerState.minute))
                }) { Text("OK") }
            },
            dismissButton = { TextButton(onClick = { open = false }) { Text("Cancel") } },
            containerColor = colors.card,
        )
    }
}

package si.goat.mobile.features.settings.scheduledtasks

import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.SheetValue
import androidx.compose.material3.ModalBottomSheetProperties
import android.content.Context
import android.text.format.DateFormat
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.Calendar
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.copyText
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * RN ScheduledTaskContextSections.tsx fixedRunContext (R14-B10): on a GOAT 2 host the routine runs with its bound
 * thread's model and folder, or the machine's default model in the project folder, so only the project shows, locked
 * once the routine is saved, with that note, and where the runs go, which the host does keep.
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
    val matchedProject = projects.firstOrNull { it.id == draft.projectId }?.title
    val createProjectTitle = matchedProject
        ?: localizedSettingsText(if (projects.isNotEmpty()) "Choose project" else "No projects available")
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        TaskSectionCard(localizedSettingsText("Context")) {
            if (draft.task != null) {
                val savedProjectLabel = matchedProject
                    ?: draft.projectId?.takeIf { it.isNotBlank() }
                    ?: localizedSettingsText("Bound thread / default")
                ScheduledTaskLockedProjectRow(
                    value = savedProjectLabel,
                    lockedBadge = localizedSettingsText("Locked"),
                )
            } else {
                TaskSelectRow(
                    label = "Project",
                    value = createProjectTitle,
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
        // A webhook routine is not saved from here, so there is nothing to choose.
        if (!state.webhookReadOnly) ScheduledTaskDestination(draft, state.fixedThreadModes, enabled = !locked && state.canSave, viewModel)
    }
}

/**
 * Read-only project context row for saved GOAT 2 routines (`UpdateScheduledTask` cannot rebind
 * a routine's project over Pen). Replaces a dead disabled picker chevron with an honest locked indicator.
 */
@Composable
private fun ScheduledTaskLockedProjectRow(
    value: String,
    lockedBadge: String,
) {
    val colors = GoatTheme.colors
    val projectWord = localizedSettingsText("Project")
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = "$projectWord, $value, $lockedBadge" }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(projectWord, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        Text(
            text = value,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            textAlign = androidx.compose.ui.text.style.TextAlign.End,
        )
        Surface(
            color = colors.groupedCard,
            shape = RoundedCornerShape(999.dp),
            border = BorderStroke(1.dp, colors.border),
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Lock,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(12.dp),
                )
                Text(
                    text = lockedBadge,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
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
        // The secret is never shown again, so only Done closes the sheet.
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { it != SheetValue.Hidden }),
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
        title = stringResource(R.string.scheduled_tasks_webhook_signing_secret_title),
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(
                stringResource(R.string.scheduled_tasks_webhook_secret_once_warning),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            GoatSelectionContainer {
                Text(secret, style = GoatTokens.MonoStyle, color = colors.foreground)
            }
            OutlinedButton(
                onClick = {
                    context.copyText("Webhook signing secret", secret, sensitive = true)
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) { Text(stringResource(R.string.scheduled_tasks_copy_secret)) }
            Button(
                onClick = onClose,
                colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) { Text(localizedSettingsText("Done")) }
        }
    }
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
    val timeWord = localizedSettingsText("Time")
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button) { open = true }
            .semantics { contentDescription = "$timeWord, $shown" }
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(timeWord, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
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
                }) { Text(localizedSettingsText("OK")) }
            },
            dismissButton = { TextButton(onClick = { open = false }) { Text(localizedSettingsText("Cancel")) } },
            containerColor = colors.card,
        )
    }
}

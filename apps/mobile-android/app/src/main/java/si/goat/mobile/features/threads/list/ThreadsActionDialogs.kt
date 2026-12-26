package si.goat.mobile.features.threads.list

import android.text.format.DateFormat
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.TimePickerDefaults
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.time.Instant
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSegmentedControl
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private enum class CustomSnoozeDateSubPicker {
    DATE,
    TIME,
}

/**
 * Prefilled Rename thread dialog rejecting empty titles
 * (RN `features/home/useThreadListActions.ts:712-742`, `thread-title-rename.ts:1-14`).
 */
@Composable
internal fun RenameThreadDialog(
    initialTitle: String,
    externalError: String?,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var draft by remember(initialTitle) { mutableStateOf(initialTitle) }
    var localError by remember(initialTitle, externalError) { mutableStateOf(externalError) }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(24.dp),
        title = {
            Text(
                text = tr("Rename thread"),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = draft,
                    onValueChange = {
                        draft = it
                        localError = null
                    },
                    singleLine = true,
                    placeholder = { Text(tr("Thread title"), color = colors.foregroundTertiary) },
                    isError = localError != null,
                    shape = RoundedCornerShape(12.dp),
                    colors = OutlinedTextFieldDefaults.colors(
                        focusedBorderColor = colors.focus,
                        unfocusedBorderColor = colors.border,
                        errorBorderColor = colors.danger,
                        focusedContainerColor = colors.screen,
                        unfocusedContainerColor = colors.screen,
                        focusedTextColor = colors.foreground,
                        unfocusedTextColor = colors.foreground,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = tr("Rename thread title") },
                )
                if (!localError.isNullOrBlank()) {
                    Text(
                        text = tr.message(localError.orEmpty()),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                    )
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(tr("Cancel"), color = colors.foregroundMuted)
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    when (val res = resolveThreadTitleRename(draft, initialTitle)) {
                        ThreadTitleRenameResolution.RejectEmpty -> {
                            localError = tr("Thread title cannot be empty.")
                        }
                        ThreadTitleRenameResolution.Noop -> onDismiss()
                        is ThreadTitleRenameResolution.Rename -> onConfirm(res.title)
                    }
                },
            ) {
                Text(
                    text = tr("Rename"),
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
        },
    )
}

/**
 * Destructive Delete confirmation dialog matching RN `confirmThreadDeletion`
 * (`features/home/useThreadListActions.ts:255-313`).
 */
@Composable
internal fun DeleteThreadConfirmDialog(
    message: String,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(24.dp),
        title = {
            Text(
                text = tr("Delete thread?"),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        },
        text = {
            Text(
                text = tr.message(message),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(tr("Cancel"), color = colors.foregroundMuted)
            }
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(
                    text = tr("Delete"),
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.danger,
                )
            }
        },
    )
}

/**
 * Android Material 3 Custom snooze dialog matching RN `CustomSnoozeSheet.android.tsx:49-274`
 * with Date and time / Duration modes and future-time validation.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun CustomSnoozeDialog(
    nowEpochMs: Long,
    onDismiss: () -> Unit,
    onSnooze: (wakeEpochMs: Long, wakeLabel: String) -> Unit,
    initialMode: CustomSnoozeMode = CustomSnoozeMode.DATE,
    zoneId: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val is24Hour = remember(context) { runCatching { DateFormat.is24HourFormat(context) }.getOrDefault(false) }

    var mode by remember { mutableStateOf(initialMode) }
    var selectedEpochMs by remember { mutableLongStateOf(nowEpochMs + 3_600_000L) }
    var activePicker by remember { mutableStateOf(CustomSnoozeDateSubPicker.DATE) }
    var durationAmount by remember { mutableIntStateOf(2) }
    var durationUnit by remember { mutableStateOf(SnoozeDurationUnit.HOURS) }
    var errorMessage by remember { mutableStateOf<String?>(null) }

    val selectedZdt = Instant.ofEpochMilli(selectedEpochMs).atZone(zoneId)
    val initialUtcDateMillis = remember(selectedZdt.toLocalDate()) {
        selectedZdt.toLocalDate().atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()
    }
    val datePickerState = rememberDatePickerState(initialSelectedDateMillis = initialUtcDateMillis)
    val timePickerState = rememberTimePickerState(
        initialHour = selectedZdt.hour,
        initialMinute = selectedZdt.minute,
        is24Hour = is24Hour,
    )

    // Sync Compose DatePicker (UTC midnight) back into local calendar date (RN customSnoozeDate.ts:6-10).
    LaunchedEffect(datePickerState.selectedDateMillis) {
        val utcMillis = datePickerState.selectedDateMillis ?: return@LaunchedEffect
        val pickedDate = Instant.ofEpochMilli(utcMillis).atZone(ZoneOffset.UTC).toLocalDate()
        val currentZdt = Instant.ofEpochMilli(selectedEpochMs).atZone(zoneId)
        val merged = pickedDate.atTime(currentZdt.toLocalTime()).atZone(zoneId).toInstant().toEpochMilli()
        if (merged != selectedEpochMs) {
            selectedEpochMs = merged
            errorMessage = null
        }
    }

    // Sync Compose TimePicker back into local hour/minute (RN customSnoozeDate.ts:12-16).
    LaunchedEffect(timePickerState.hour, timePickerState.minute) {
        val currentZdt = Instant.ofEpochMilli(selectedEpochMs).atZone(zoneId)
        val pickedTime = LocalTime.of(timePickerState.hour, timePickerState.minute)
        val merged = currentZdt.toLocalDate().atTime(pickedTime).atZone(zoneId).toInstant().toEpochMilli()
        if (merged != selectedEpochMs) {
            selectedEpochMs = merged
            errorMessage = null
        }
    }

    val (dateLabel, timeLabel) = formatSnoozePickerLabels(selectedEpochMs, zoneId, locale, is24Hour)

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            shape = RoundedCornerShape(GoatTokens.SheetRadius),
            color = colors.card,
            modifier = Modifier
                .padding(horizontal = 16.dp)
                .widthIn(max = 360.dp)
                .fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 24.dp, end = 24.dp, top = 24.dp, bottom = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Text(
                        text = tr("Custom snooze"),
                        style = MaterialTheme.typography.titleLarge,
                        color = colors.foreground,
                    )
                    GoatSegmentedControl(
                        options = CustomSnoozeMode.entries.map { it to it.label },
                        selected = mode,
                        onSelect = {
                            mode = it
                            errorMessage = null
                        },
                    )
                    if (mode == CustomSnoozeMode.DATE) {
                        GoatSegmentedControl(
                            options = listOf(
                                CustomSnoozeDateSubPicker.DATE to dateLabel,
                                CustomSnoozeDateSubPicker.TIME to timeLabel,
                            ),
                            selected = activePicker,
                            onSelect = { activePicker = it },
                        )
                    }
                }

                if (mode == CustomSnoozeMode.DATE) {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        if (activePicker == CustomSnoozeDateSubPicker.DATE) {
                            DatePicker(
                                state = datePickerState,
                                title = null,
                                headline = null,
                                showModeToggle = false,
                                colors = DatePickerDefaults.colors(containerColor = colors.card),
                            )
                        } else {
                            TimePicker(
                                state = timePickerState,
                                colors = TimePickerDefaults.colors(
                                    clockDialColor = colors.groupedCard,
                                    selectorColor = colors.primary,
                                    containerColor = colors.card,
                                ),
                                modifier = Modifier.padding(vertical = 8.dp),
                            )
                        }
                    }
                } else {
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 24.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(16.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceEvenly,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            FilledTonalIconButton(
                                enabled = durationAmount > 1,
                                onClick = {
                                    durationAmount = (durationAmount - 1).coerceAtLeast(1)
                                    errorMessage = null
                                },
                                colors = IconButtonDefaults.filledTonalIconButtonColors(
                                    containerColor = colors.groupedCard,
                                    contentColor = colors.foreground,
                                ),
                                modifier = Modifier
                                    .size(GoatTokens.MinTouchTarget)
                                    .semantics { contentDescription = tr("Decrease duration") },
                            ) {
                                Text("−", style = MaterialTheme.typography.titleLarge)
                            }
                            Text(
                                text = durationAmount.toString(),
                                style = MaterialTheme.typography.headlineSmall,
                                color = colors.foreground,
                            )
                            FilledTonalIconButton(
                                enabled = durationAmount < 99,
                                onClick = {
                                    durationAmount = (durationAmount + 1).coerceAtMost(99)
                                    errorMessage = null
                                },
                                colors = IconButtonDefaults.filledTonalIconButtonColors(
                                    containerColor = colors.groupedCard,
                                    contentColor = colors.foreground,
                                ),
                                modifier = Modifier
                                    .size(GoatTokens.MinTouchTarget)
                                    .semantics { contentDescription = tr("Increase duration") },
                            ) {
                                Text("+", style = MaterialTheme.typography.titleLarge)
                            }
                        }
                        GoatSegmentedControl(
                            options = SnoozeDurationUnit.entries.map { it to it.label },
                            selected = durationUnit,
                            onSelect = {
                                durationUnit = it
                                errorMessage = null
                            },
                        )
                    }
                }

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 24.dp, end = 24.dp, top = 8.dp, bottom = 20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    if (!errorMessage.isNullOrBlank()) {
                        Text(
                            text = tr.message(errorMessage.orEmpty()),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                        )
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.End,
                    ) {
                        TextButton(onClick = onDismiss) {
                            Text(tr("Cancel"), color = colors.foregroundMuted)
                        }
                        TextButton(
                            onClick = {
                                val input = when (mode) {
                                    CustomSnoozeMode.DATE -> CustomSnoozeInput.DateTime(
                                        date = localSnoozeDate(selectedEpochMs, zoneId),
                                        time = localSnoozeTime(selectedEpochMs, zoneId),
                                    )
                                    CustomSnoozeMode.DURATION -> CustomSnoozeInput.Duration(
                                        amount = durationAmount.toString(),
                                        unit = durationUnit,
                                    )
                                }
                                val validation = resolveCustomSnooze(input, nowEpochMs, zoneId)
                                val wakeMs = validation.wakeEpochMs
                                if (wakeMs == null) {
                                    errorMessage = validation.errorMessage
                                } else {
                                    onSnooze(wakeMs, formatSnoozeWakeShortLabel(wakeMs, nowEpochMs))
                                    onDismiss()
                                }
                            },
                        ) {
                            Text(
                                text = tr("Snooze"),
                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                            )
                        }
                    }
                }
            }
        }
    }
}

/** Failure/validation alert matching RN `Dialog.alert` (`useThreadListActions.ts`). */
@Composable
internal fun ThreadsActionAlertDialog(
    title: String,
    message: String,
    onDismiss: () -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(24.dp),
        title = {
            Text(
                text = title,
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
        },
        text = {
            Text(
                text = tr.message(message),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text(
                    text = stringResource(R.string.action_ok),
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
            }
        },
    )
}

package si.goat.mobile.features.settings.scheduledtasks

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.overlay.wave11fDictationTranscriber
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * New scheduled task route screen (RN SettingsScheduledTasksRouteScreen.tsx:324-327).
 */
@Composable
fun SettingsScheduledTaskNewScreen(
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    environmentId: String? = null,
) {
    val viewModel = rememberScheduledTaskEditorViewModel(coreClient)
    LaunchedEffect(viewModel, environmentId) { viewModel.openNew(environmentId) }
    SettingsScheduledTaskEditorContent(
        title = "New scheduled task",
        isEdit = false,
        viewModel = viewModel,
        actions = actions,
        modifier = modifier,
        transcriber = remember(coreClient) { wave11fDictationTranscriber(coreClient, wave11fServicesFor(coreClient)) },
    )
}

/**
 * Edit scheduled task route screen (RN SettingsScheduledTasksRouteScreen.tsx:329-332).
 * Reads taskId (and optional environmentId) from GoatRouteParams and provides Run now / Delete menu.
 */
@Composable
fun SettingsScheduledTaskEditScreen(
    taskId: String?,
    environmentId: String?,
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val viewModel = rememberScheduledTaskEditorViewModel(coreClient)
    LaunchedEffect(viewModel, taskId, environmentId) { viewModel.openEdit(taskId, environmentId) }
    SettingsScheduledTaskEditorContent(
        title = "Edit scheduled task",
        isEdit = true,
        viewModel = viewModel,
        actions = actions,
        modifier = modifier,
        transcriber = remember(coreClient) { wave11fDictationTranscriber(coreClient, wave11fServicesFor(coreClient)) },
    )
}

@Composable
internal fun SettingsScheduledTaskEditorContent(
    title: String,
    isEdit: Boolean,
    viewModel: SettingsScheduledTaskEditorViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
    transcriber: VoiceTranscriber? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val shownTitle = localizedSettingsText(title)
    val initialSaves = remember { state.saveCompletions }
    val initialDeletes = remember { state.deleteCompletions }
    var editMenuOpen by remember { mutableStateOf(false) }
    val dictationKey = scheduledTaskDictationKey(state.environmentId, state.draft?.task?.id)
    val dictating = transcriber != null && isScheduledTaskDictating(dictationKey)
    val voiceDraft = rememberScheduledTaskVoiceDraft(dictationKey, state.draft?.prompt.orEmpty()) { prompt ->
        viewModel.updateDraft { it.copy(prompt = prompt) }
    }

    LaunchedEffect(state.saveCompletions) {
        if (state.saveCompletions > initialSaves) {
            viewModel.discardSession()
            actions.back()
        }
    }
    LaunchedEffect(state.deleteCompletions) {
        if (state.deleteCompletions > initialDeletes) actions.back()
    }

    androidx.compose.runtime.DisposableEffect(viewModel) {
        onDispose { viewModel.leaveWebhook() }
    }
    val preventRemove = true
    BackHandler(enabled = preventRemove) {
        viewModel.requestBack(actions.back)
    }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            Modifier.fillMaxWidth().padding(end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = { viewModel.requestBack(actions.back) }) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"))
            }
            Text(shownTitle, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            val task = state.draft?.task
            if (isEdit && task != null) {
                val canOperate = state.activeEnvironment?.canOperate == true && !state.saving && !state.acting
                Box {
                    IconButton(onClick = { editMenuOpen = true }) {
                        Icon(Icons.Rounded.MoreVert, contentDescription = localizedSettingsText("Task actions"))
                    }
                    DropdownMenu(expanded = editMenuOpen, onDismissRequest = { editMenuOpen = false }) {
                        if (task.schedule !is ScheduledTaskSchedule.Webhook) {
                            DropdownMenuItem(
                                text = { Text(localizedSettingsText("Run now")) },
                                enabled = canOperate,
                                onClick = {
                                    editMenuOpen = false
                                    viewModel.runNow()
                                },
                            )
                        }
                        DropdownMenuItem(
                            text = { Text(localizedSettingsText("Delete"), color = colors.danger) },
                            enabled = state.canManage && !state.busy,
                            onClick = {
                                editMenuOpen = false
                                viewModel.requestDelete()
                            },
                        )
                    }
                }
            }
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when {
                state.loading && state.draft == null -> item {
                    Row(
                        Modifier.padding(vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator()
                        Text(localizedSettingsText("Loading task\u2026"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                }
                state.loadError != null && state.draft == null -> item {
                    Text(localizedSettingsText(state.loadError!!), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                }
                state.taskMissing -> item {
                    Text(localizedSettingsText("This task no longer exists."), style = MaterialTheme.typography.bodyLarge, color = colors.danger)
                }
                state.draft == null -> item {
                    Text(
                        localizedSettingsText("Connect an environment to create a scheduled task."),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundMuted,
                    )
                }
                else -> {
                    val draft = state.draft!!
                    if (state.environmentUnavailable) {
                        item {
                            Text(
                                localizedSettingsText("This environment is disconnected. Reconnect before saving."),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.danger,
                            )
                        }
                    }
                    state.statusNotice?.let { notice ->
                        item {
                            Text(localizedSettingsText(notice), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                        }
                    }
                    item {
                        TaskSectionCard {
                            TaskSelectRow(
                                label = "Runs on",
                                value = state.environmentLabel,
                                enabled = draft.task == null && !state.saving,
                                choices = if (draft.task != null) emptyList() else state.catalog.environments.filter { it.manageable }.map { env ->
                                    TaskMenuChoice(env.environmentId, env.label, env.environmentId == state.environmentId)
                                },
                                onSelect = viewModel::changeEnvironment,
                            )
                        }
                    }
                    item {
                        TaskSectionCard(localizedSettingsText("Task")) {
                            TaskFormField(
                                label = "Name",
                                value = draft.title,
                                placeholder = "Check for issues",
                                enabled = state.canSave,
                                onValueChange = { name -> viewModel.updateDraft { it.copy(title = name) } },
                            )
                            HorizontalDivider(color = colors.divider)
                            TaskFormField(
                                label = "Prompt",
                                value = draft.prompt,
                                placeholder = "What should GOAT do on each run?",
                                enabled = state.canSave && draft.task?.prompt != TEAM_REDACTION,
                                singleLine = false,
                                minLines = 3,
                                onValueChange = { prompt -> viewModel.updateDraft { it.copy(prompt = prompt) } },
                            )
                            if (transcriber != null && draft.task?.prompt != TEAM_REDACTION) {
                                Box(Modifier.fillMaxWidth().padding(horizontal = 12.dp), contentAlignment = Alignment.CenterEnd) {
                                    ScheduledTaskDictation(
                                        ownerKey = dictationKey,
                                        draft = voiceDraft,
                                        transcriber = transcriber,
                                        label = draft.title.ifBlank { shownTitle },
                                        enabled = state.canSave,
                                    )
                                }
                            }
                        }
                    }
                    item { ScheduledTaskContextBlocks(state, draft, viewModel, actions) }
                    item { ScheduledTaskScheduleSection(state, draft, viewModel) }
                    if (draft.schedule.mode == ScheduleMode.FIXED_TIME) {
                        item {
                            Text(
                                localizedSettingsText("Time uses the environment's time zone, which may differ from your phone's."),
                                modifier = Modifier.padding(horizontal = 4.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    if (state.webhookReadOnly) {
                        // RN SettingsScheduledTasksRouteScreen.tsx:1026-1030 (R14-B11).
                        item {
                            Text(
                                stringResource(R.string.scheduled_tasks_webhook_schedule_read_only),
                                modifier = Modifier.padding(horizontal = 4.dp),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    item {
                        val canSave = state.canSave && !dictating
                        Button(
                            onClick = viewModel::save,
                            enabled = canSave,
                            colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                            modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                        ) {
                            Text(
                                localizedSettingsText(
                                    when {
                                        state.saving -> "Saving\u2026"
                                        draft.task != null -> "Save changes"
                                        else -> "Create task"
                                    },
                                ),
                            )
                        }
                    }
                }
            }
        }
    }

    state.alertDialog?.let { dialog ->
        AlertDialog(
            onDismissRequest = viewModel::dismissAlert,
            title = { Text(dialog.titleRes?.let { stringResource(it) } ?: localizedSettingsText(dialog.title)) },
            text = { Text(localizedSettingsText(dialog.message)) },
            confirmButton = { TextButton(onClick = viewModel::dismissAlert) { Text(localizedSettingsText("OK")) } },
            containerColor = colors.card,
        )
    }

    state.pendingDeleteTitle?.let { deleteTitle ->
        AlertDialog(
            onDismissRequest = viewModel::dismissDelete,
            title = { Text(localizedSettingsText(deleteTitle)) },
            text = { Text(state.draft?.task?.title.orEmpty()) },
            confirmButton = {
                TextButton(onClick = viewModel::confirmDelete) { Text(localizedSettingsText("Delete"), color = colors.danger) }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissDelete) { Text(localizedSettingsText("Cancel")) } },
            containerColor = colors.card,
        )
    }

    if (state.pendingRotateConfirm) {
        // RN WebhookScheduleDetails: a GOAT 2 host rotates the signing secret, other hosts the URL (R14-B12).
        val signingSecret = state.fixedRunContext
        AlertDialog(
            onDismissRequest = viewModel::dismissRotateWebhook,
            title = {
                Text(if (signingSecret) stringResource(R.string.scheduled_tasks_rotate_signing_secret_title) else localizedSettingsText("Rotate URL?"))
            },
            text = {
                Text(
                    if (signingSecret) {
                        stringResource(R.string.scheduled_tasks_rotate_signing_secret_detail)
                    } else {
                        localizedSettingsText("The current URL stops working immediately.")
                    },
                )
            },
            confirmButton = {
                TextButton(onClick = viewModel::confirmRotateWebhook) { Text(localizedSettingsText("Rotate"), color = colors.danger) }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissRotateWebhook) { Text(localizedSettingsText("Cancel")) } },
            containerColor = colors.card,
        )
    }

    state.webhookSecretOnce?.let { secret -> WebhookSecretOnceSheet(secret, viewModel::dismissWebhookSecret) }

    if (state.pendingDiscardConfirm) {
        AlertDialog(
            onDismissRequest = viewModel::dismissDiscard,
            title = { Text(localizedSettingsText("Discard changes?")) },
            text = { Text(localizedSettingsText("Your unsaved changes will be lost.")) },
            confirmButton = {
                TextButton(onClick = { viewModel.confirmDiscard(actions.back) }) {
                    Text(localizedSettingsText("Discard changes"), color = colors.danger)
                }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissDiscard) { Text(localizedSettingsText("Keep editing")) } },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun ScheduledTaskScheduleSection(
    state: SettingsScheduledTaskEditorUiState,
    draft: ScheduledTaskDraft,
    viewModel: SettingsScheduledTaskEditorViewModel,
) {
    val colors = GoatTheme.colors
    val schedule = draft.schedule
    val timeZone = state.activeEnvironment?.timeZone
    TaskSectionCard(localizedSettingsText("Schedule")) {
        ScheduleModeSegmentedRow(
            modes = state.scheduleModes,
            selected = schedule.mode,
            enabled = state.canSave,
            onSelect = { mode ->
                viewModel.updateDraft { cur ->
                    cur.copy(
                        prompt = if (mode == ScheduleMode.WEBHOOK && cur.prompt.trim().isEmpty()) {
                            DEFAULT_WEBHOOK_PROMPT
                        } else {
                            cur.prompt
                        },
                        schedule = cur.schedule.copy(mode = mode),
                    )
                }
            },
        )
        when (schedule.mode) {
            ScheduleMode.FIXED_TIME -> {
                HorizontalDivider(color = colors.divider)
                val timeValid = scheduleFromDraft(schedule.copy(weekdays = listOf(1))) != null
                ScheduledTaskTimeRow(
                    timeOfDay = schedule.timeOfDay,
                    timeZone = timeZone,
                    enabled = state.canSave,
                    onTimeChange = { t ->
                        viewModel.updateDraft { it.copy(schedule = it.schedule.copy(timeOfDay = t)) }
                    },
                )
                if (!timeValid) {
                    Text(
                        localizedSettingsText("Enter a valid 24-hour time such as 09:00."),
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                    )
                }
                HorizontalDivider(color = colors.divider)
                val daysSet = schedule.weekdays.toSet()
                val everyDay = localizedSettingsText("Every day")
                val weekdaysOnly = localizedSettingsText("Weekdays")
                val dayNames = SCHEDULED_TASK_DAYS.map { (index, day) -> index to localizedSettingsText(day) }
                val choices = buildList {
                    add(TaskMenuChoice("every_day", everyDay, daysSet.size == 7))
                    add(
                        TaskMenuChoice(
                            "weekdays",
                            weekdaysOnly,
                            daysSet.size == 5 && listOf(1, 2, 3, 4, 5).all { it in daysSet },
                        ),
                    )
                    dayNames.forEach { (index, dayLabel) ->
                        add(TaskMenuChoice(index.toString(), dayLabel, index in daysSet))
                    }
                }
                TaskSelectRow(
                    label = "Repeat",
                    value = localizedRepeatLabel(schedule.weekdays),
                    enabled = state.canSave,
                    choices = choices,
                    onSelect = { id ->
                        val nextDays = when (id) {
                            "every_day" -> SCHEDULED_TASK_DAYS.map { it.first }
                            "weekdays" -> listOf(1, 2, 3, 4, 5)
                            else -> {
                                val index = id.toIntOrNull() ?: return@TaskSelectRow
                                if (index in schedule.weekdays) schedule.weekdays - index else schedule.weekdays + index
                            }
                        }
                        viewModel.updateDraft { it.copy(schedule = it.schedule.copy(weekdays = nextDays)) }
                    },
                )
            }
            ScheduleMode.INTERVAL -> {
                HorizontalDivider(color = colors.divider)
                TaskFormField(
                    label = "Minutes between runs",
                    value = schedule.intervalMinutes,
                    placeholder = "15",
                    enabled = state.canSave,
                    keyboardType = KeyboardType.Decimal,
                    onValueChange = { mins ->
                        viewModel.updateDraft { it.copy(schedule = it.schedule.copy(intervalMinutes = mins)) }
                    },
                )
                val parsed = parseIntervalMinutes(schedule.intervalMinutes)
                if (!parsed.isFinite() || parsed < 1.0) {
                    Text(
                        localizedSettingsText("Intervals must be at least 1 minute. Update this interval before saving."),
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                    )
                } else if ((draft.task?.schedule as? ScheduledTaskSchedule.Interval)?.everyMs?.let { it < 60_000L } == true) {
                    Text(
                        localizedSettingsText("This task previously ran more than once per minute. Saving requires an interval of at least 1 minute."),
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            ScheduleMode.WEBHOOK -> ScheduledTaskWebhookFields(state, draft, viewModel)
        }
        ScheduledTaskNotificationAndEnabledRows(
            draft = draft,
            threadModes = state.activeEnvironment?.supportsThreadModes == true,
            saving = !state.canSave,
            viewModel = viewModel,
        )
    }
}

@Composable
private fun ScheduleModeSegmentedRow(
    modes: List<ScheduleMode>,
    selected: ScheduleMode,
    enabled: Boolean,
    onSelect: (ScheduleMode) -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = Modifier.fillMaxWidth().padding(16.dp),
        color = colors.groupedCard,
        shape = RoundedCornerShape(999.dp),
    ) {
        Row(Modifier.fillMaxWidth().padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            modes.forEach { mode ->
                val isSelected = mode == selected
                Surface(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 36.dp)
                        .clickable(enabled = enabled, role = Role.Tab) { onSelect(mode) },
                    color = if (isSelected) colors.primary else colors.groupedCard,
                    shape = RoundedCornerShape(999.dp),
                ) {
                    Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp)) {
                        Text(
                            localizedSettingsText(mode.label),
                            style = MaterialTheme.typography.labelLarge,
                            color = if (isSelected) colors.onPrimary else colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

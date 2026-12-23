package si.goat.mobile.features.settings.scheduledtasks

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.settings.AttachedLiveSettings
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.pages.choice
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.pages.SettingsSwitch
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Form primitives and sections for SettingsScheduledTaskEditorScreen
 * (RN SettingsScheduledTasksRouteScreen.tsx, ScheduledTaskContextSections.tsx,
 * ScheduledTaskNotificationPolicySection.tsx).
 */

@Composable
internal fun TaskSectionCard(
    title: String? = null,
    footer: String? = null,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        title?.let { Text(it, style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted) }
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
        footer?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    }
}

@Composable
internal fun TaskFormField(
    label: String,
    value: String,
    placeholder: String,
    enabled: Boolean,
    singleLine: Boolean = true,
    minLines: Int = 1,
    keyboardType: KeyboardType = KeyboardType.Text,
    onValueChange: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val shownLabel = localizedSettingsText(label)
    val shownPlaceholder = localizedSettingsText(placeholder)
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(shownLabel, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        OutlinedTextField(
            value = value,
            onValueChange = onValueChange,
            enabled = enabled,
            singleLine = singleLine,
            minLines = minLines,
            placeholder = { Text(shownPlaceholder) },
            keyboardOptions = KeyboardOptions(keyboardType = keyboardType),
            modifier = Modifier.fillMaxWidth().semantics { contentDescription = shownLabel },
        )
    }
}

data class TaskMenuChoice(
    val id: String,
    val label: String,
    val selected: Boolean = false,
)

@Composable
internal fun TaskSelectRow(
    label: String,
    value: String,
    choices: List<TaskMenuChoice>,
    enabled: Boolean = true,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val interactive = enabled && choices.isNotEmpty()
    Box(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .alpha(if (interactive) 1f else 0.6f)
                .clickable(enabled = interactive, role = Role.Button) { expanded = true }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(
                value,
                modifier = Modifier.weight(1f),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (interactive) {
                Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
            }
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            choices.forEach { choice ->
                DropdownMenuItem(
                    text = { Text((if (choice.selected) "\u2713 " else "") + choice.label) },
                    onClick = {
                        expanded = false
                        onSelect(choice.id)
                    },
                )
            }
        }
    }
}

@Composable
internal fun TaskPickerRow(
    label: String,
    value: String,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .alpha(if (enabled) 1f else 0.45f)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        Text(
            value,
            modifier = Modifier.weight(1f),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
    }
}

/**
 * Whether a bot answers [task]. A GOAT 2 computer does not mark such a routine, so one bound to a chat of a bot counts
 * too. [botByThread] has the bot's name for each of its chats.
 */
internal fun botRoutineName(task: ScheduledTaskRecord?, botByThread: Map<String, String>): String? {
    if (task == null) return null
    val thread = task.threadId?.let { HostScopedThreadId.parse(it, task.environmentId).threadId }
    return botByThread[thread] ?: "GOAT Bot".takeIf { task.goatBotRoutine }
}

@Composable
private fun attachedBotsByThread(environmentId: String?): Map<String, String> {
    val roster = AttachedLiveSettings.service?.runtime?.frames?.botRoster ?: return emptyMap()
    val machines by roster.machines.collectAsStateWithLifecycle()
    return machines[environmentId]?.profiles?.values.orEmpty().flatMap { bot ->
        (listOf(bot.session) + bot.chatTabs.map { it.threadId }).map { it to bot.entry.name }
    }.toMap()
}

/** The bots of a computer that have a chat a task can run in. */
@Composable
internal fun attachedTaskBots(environmentId: String?): List<ScheduledTaskBot> {
    val roster = AttachedLiveSettings.service?.runtime?.frames?.botRoster ?: return emptyList()
    val machines by roster.machines.collectAsStateWithLifecycle()
    return machines[environmentId]?.profiles?.values.orEmpty()
        .filter { it.session.isNotBlank() }
        .map { ScheduledTaskBot(it.session, it.entry.name) }
}

/** Lets a new task answer in a bot's chat (iOS SettingsScheduledTaskDestinationSection.swift). */
@Composable
internal fun ScheduledTaskBotSection(
    bots: List<ScheduledTaskBot>,
    draft: ScheduledTaskDraft,
    enabled: Boolean,
    onSelect: (threadId: String?) -> Unit,
) {
    if (draft.task != null || bots.isEmpty()) return
    val noBot = stringResource(R.string.b26_task_no_bot)
    val chosen = bots.firstOrNull { it.threadId == draft.botThreadId }
    TaskSectionCard(
        title = stringResource(R.string.b26_task_bot),
        footer = if (chosen == null) stringResource(R.string.b26_task_bot_footer) else stringResource(R.string.b21_routine_note, chosen.name),
    ) {
        TaskSelectRow(
            label = stringResource(R.string.b26_task_bot),
            value = chosen?.name ?: noBot,
            enabled = enabled,
            choices = listOf(TaskMenuChoice("", noBot, chosen == null)) + bots.map { TaskMenuChoice(it.threadId, it.name, it == chosen) },
            onSelect = { onSelect(it.ifEmpty { null }) },
        )
    }
}

/** RN ScheduledTaskContextSections.tsx:77-279. */
@Composable
internal fun ScheduledTaskContextBlocks(
    state: SettingsScheduledTaskEditorUiState,
    draft: ScheduledTaskDraft,
    viewModel: SettingsScheduledTaskEditorViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val locked = state.saving || state.environmentUnavailable
    // First, on every host: a paired GOAT 2 computer also fixes the run context, but a bot answers with its own model.
    val botName = botRoutineName(draft.task, attachedBotsByThread(draft.task?.environmentId))
    if (botName != null) {
        TaskSectionCard(botName) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.b21_routine_model), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(stringResource(R.string.b21_routine_bot_model, botName), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
            HorizontalDivider(color = colors.divider)
            Text(
                stringResource(R.string.b21_routine_note, botName),
                modifier = Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        return
    }

    val projects = state.availableProjects
    if (state.fixedRunContext) {
        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            ScheduledTaskFixedContext(state, draft, viewModel, locked)
            ScheduledTaskBotSection(attachedTaskBots(state.environmentId), draft, enabled = !locked) { thread ->
                viewModel.updateDraft { withBot(it, thread) }
            }
        }
        return
    }
    val models = state.availableModels
    val selectedProjectLabel = projects.firstOrNull { it.id == draft.projectId }?.title
        ?: localizedSettingsText(if (projects.isNotEmpty()) "Choose project" else "No projects available")
    val selectedModelLabel = models.firstOrNull {
        it.selection.instanceId == draft.modelSelection?.instanceId &&
            it.selection.model == draft.modelSelection.model
    }?.label ?: draft.modelSelection?.model
        ?: localizedSettingsText(if (models.isNotEmpty()) "Choose model" else "No models available")

    TaskSectionCard(localizedSettingsText("Context")) {
        TaskSelectRow(
            label = "Project",
            value = selectedProjectLabel,
            enabled = !locked,
            choices = projects.map { TaskMenuChoice(it.id, it.title, it.id == draft.projectId) },
            onSelect = viewModel::selectProject,
        )
        if (actions.canOpen(SettingsTarget.ScheduledTaskModel)) {
            HorizontalDivider(color = colors.divider)
            TaskPickerRow(
                label = "Model",
                value = selectedModelLabel,
                enabled = !locked,
                onClick = { actions.open(SettingsTarget.ScheduledTaskModel) },
            )
        }
    }

    if (state.activeEnvironment?.supportsThreadModes == true) {
        ScheduledTaskDestination(draft, ScheduledTaskThreadMode.entries, enabled = !locked, viewModel)
    }

    TaskSectionCard(localizedSettingsText("Workspace")) {
        TaskSelectRow(
            label = "Run in",
            value = localizedSettingsText(draft.workspace.label),
            enabled = !locked,
            choices = ScheduledTaskWorkspace.entries.map {
                TaskMenuChoice(it.id, localizedSettingsText(it.label), it == draft.workspace)
            },
            onSelect = { id ->
                val ws = ScheduledTaskWorkspace.entries.firstOrNull { it.id == id } ?: return@TaskSelectRow
                viewModel.updateDraft { it.copy(workspace = ws) }
            },
        )
        if (draft.workspace == ScheduledTaskWorkspace.WORKTREE && actions.canOpen(SettingsTarget.ScheduledTaskBranch)) {
            HorizontalDivider(color = colors.divider)
            val branchLabel = buildString {
                append(state.resolvedBaseBranch)
                if (draft.startFromOrigin) append(" (origin)")
            }
            TaskPickerRow(
                label = "Base branch",
                value = branchLabel,
                enabled = draft.projectId != null && !locked,
                onClick = { actions.open(SettingsTarget.ScheduledTaskBranch) },
            )
        }
        if (draft.workspace == ScheduledTaskWorkspace.EXISTING_WORKTREE) {
            HorizontalDivider(color = colors.divider)
            TaskFormField(
                label = "Checkout path",
                value = draft.checkoutPath,
                placeholder = "/path/to/checkout",
                enabled = !state.saving,
                onValueChange = { path -> viewModel.updateDraft { it.copy(checkoutPath = path) } },
            )
        }
    }
}

/** Where the runs go, with what each choice means for the thread. */
@Composable
internal fun ScheduledTaskDestination(
    draft: ScheduledTaskDraft,
    modes: List<ScheduledTaskThreadMode>,
    enabled: Boolean,
    viewModel: SettingsScheduledTaskEditorViewModel,
) {
    val footer = when {
        draft.threadMode == ScheduledTaskThreadMode.NEW_THREAD -> "Each run starts a new thread."
        keepsThread(draft) && draft.threadMode == ScheduledTaskThreadMode.CONTINUE ->
            "Each run continues this conversation. Deleting the thread also deletes this task."
        keepsThread(draft) ->
            "Each run starts a fresh session in this thread, without earlier runs' context. Deleting the thread also deletes this task."
        draft.threadMode == ScheduledTaskThreadMode.CONTINUE ->
            "Runs continue one conversation. The first run starts the thread. Deleting it also deletes this task."
        else ->
            "Runs share one thread, each in a fresh session without earlier runs' context. The first run starts the thread. Deleting it also deletes this task."
    }
    TaskSectionCard(title = localizedSettingsText("Destination"), footer = localizedSettingsText(footer)) {
        TaskSelectRow(
            label = "Runs go to",
            value = localizedSettingsText(draft.threadMode.label),
            enabled = enabled,
            choices = modes.map { TaskMenuChoice(it.id, localizedSettingsText(it.label), it == draft.threadMode) },
            onSelect = { id -> modes.firstOrNull { it.id == id }?.let { mode -> viewModel.updateDraft { withThreadMode(it, mode) } } },
        )
    }
}

/** RN SettingsScheduledTasksRouteScreen.tsx:833-902, 964-1053. */
@Composable
internal fun ScheduledTaskWebhookFields(
    state: SettingsScheduledTaskEditorUiState,
    draft: ScheduledTaskDraft,
    viewModel: SettingsScheduledTaskEditorViewModel,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val schedule = draft.schedule
    val task = draft.task
    val canOperate = state.activeEnvironment?.canOperate == true

    HorizontalDivider(color = colors.divider)
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            localizedSettingsText("The prompt can use {{body.a.b}}, {{headers.name}}, {{query.name}}, {{body}}, {{request}}. The filled-in prompt is all the agent sees."),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        val webhookUrl = task?.webhookUrl
        if (task == null) {
            Text(
                localizedSettingsText("Save the task to get its webhook URL."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        } else {
            if (webhookUrl.isNullOrBlank()) Text(
                stringResource(R.string.b25_task_webhook_address),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            ) else Column(
                Modifier
                    .fillMaxWidth()
                    .clickable(role = Role.Button) { clipboard.setText(AnnotatedString(webhookUrl)) }
                    .padding(vertical = 4.dp),
            ) {
                Text(localizedSettingsText("Webhook URL"), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(webhookUrl, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 2)
            }
            // RN canRotate: a GOAT 2 host rotates only a signed routine's signing secret (R14-B12).
            if (state.canRotateWebhook) {
                Button(
                    onClick = viewModel::requestRotateWebhook,
                    enabled = canOperate && !state.saving && !state.environmentUnavailable && !state.rotatingWebhook,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.danger, contentColor = colors.onPrimary),
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        when {
                            state.rotatingWebhook -> localizedSettingsText("Rotating\u2026")
                            state.fixedRunContext -> stringResource(R.string.scheduled_tasks_rotate_signing_secret)
                            else -> localizedSettingsText("Rotate URL")
                        },
                    )
                }
            }
            if (state.secretAlreadyRevealed) {
                Text(
                    stringResource(R.string.scheduled_tasks_rotate_signing_secret_already_revealed),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (schedule.signature != null) {
            Text(
                localizedSettingsText("Signature check configured on desktop/web."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
    }

    if (state.webhookReadOnly) return
    HorizontalDivider(color = colors.divider)
    TaskFormField(
        label = "Skip requests older than (minutes)",
        value = schedule.maxDeliveryAgeMinutes,
        placeholder = "Run every request",
        enabled = !state.saving,
        keyboardType = KeyboardType.Number,
        onValueChange = { age ->
            viewModel.updateDraft { it.copy(schedule = it.schedule.copy(maxDeliveryAgeMinutes = age)) }
        },
    )

    schedule.filters.forEachIndexed { index, filter ->
        HorizontalDivider(color = colors.divider)
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(localizedSettingsText("Filter ${index + 1}"), Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            IconButton(
                enabled = !state.saving,
                onClick = {
                    viewModel.updateDraft { cur ->
                        cur.copy(schedule = cur.schedule.copy(filters = cur.schedule.filters.filterNot { it.id == filter.id }))
                    }
                },
            ) {
                Icon(Icons.Rounded.Delete, contentDescription = localizedSettingsText("Remove filter ${index + 1}"), tint = colors.danger)
            }
        }
        TaskFormField(
            label = "Path",
            value = filter.path,
            placeholder = "body.action",
            enabled = !state.saving,
            onValueChange = { path ->
                viewModel.updateDraft { cur ->
                    val next = cur.schedule.filters.mapIndexed { i, f -> if (i == index) f.copy(path = path) else f }
                    cur.copy(schedule = cur.schedule.copy(filters = next))
                }
            },
        )
        TaskSelectRow(
            label = "Test",
            value = localizedSettingsText(filter.op.label),
            enabled = !state.saving,
            choices = WebhookFilterOp.entries.map { TaskMenuChoice(it.id, localizedSettingsText(it.label), it == filter.op) },
            onSelect = { opId ->
                val op = WebhookFilterOp.entries.firstOrNull { it.id == opId } ?: return@TaskSelectRow
                viewModel.updateDraft { cur ->
                    val next = cur.schedule.filters.mapIndexed { i, f -> if (i == index) f.copy(op = op) else f }
                    cur.copy(schedule = cur.schedule.copy(filters = next))
                }
            },
        )
        if (filter.op != WebhookFilterOp.EXISTS) {
            TaskFormField(
                label = if (filter.op == WebhookFilterOp.IN) "Values, comma-separated" else "Value",
                value = filter.value,
                placeholder = if (filter.op == WebhookFilterOp.IN) "opened, reopened" else "opened",
                enabled = !state.saving,
                onValueChange = { v ->
                    viewModel.updateDraft { cur ->
                        val next = cur.schedule.filters.mapIndexed { i, f -> if (i == index) f.copy(value = v) else f }
                        cur.copy(schedule = cur.schedule.copy(filters = next))
                    }
                },
            )
        }
    }

    if (schedule.filters.size < MAX_WEBHOOK_FILTERS) {
        HorizontalDivider(color = colors.divider)
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(enabled = !state.saving, role = Role.Button) {
                    viewModel.updateDraft { cur ->
                        cur.copy(schedule = cur.schedule.copy(filters = cur.schedule.filters + nextWebhookFilterDraft()))
                    }
                }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(localizedSettingsText("Add filter"), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Icon(Icons.Rounded.Add, contentDescription = null, tint = colors.foregroundMuted)
        }
    }

    HorizontalDivider(color = colors.divider)
    TaskFormField(
        label = "Duplicate request key",
        value = schedule.replayKey,
        placeholder = "{{headers.delivery-id}}",
        enabled = !state.saving,
        onValueChange = { key ->
            viewModel.updateDraft { it.copy(schedule = it.schedule.copy(replayKey = key)) }
        },
    )
    Text(
        localizedSettingsText("Requests with the same key run only once within 7 days."),
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
    )
    HorizontalDivider(color = colors.divider)
    TaskFormField(
        label = "Coalesce key template",
        value = schedule.coalesceKey,
        placeholder = "{{body.id}}",
        enabled = !state.saving,
        onValueChange = { key ->
            viewModel.updateDraft { it.copy(schedule = it.schedule.copy(coalesceKey = key)) }
        },
    )
    HorizontalDivider(color = colors.divider)
    TaskFormField(
        label = "Coalesce window (seconds, 10\u20133600)",
        value = schedule.coalesceWindowSeconds,
        placeholder = "120",
        enabled = !state.saving,
        keyboardType = KeyboardType.Number,
        onValueChange = { win ->
            viewModel.updateDraft { it.copy(schedule = it.schedule.copy(coalesceWindowSeconds = win)) }
        },
    )
    Text(
        localizedSettingsText("Coalescing runs the latest payload when the window from the first delivery closes. Empty keys run normally."),
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
    )
}

/** RN ScheduledTaskNotificationPolicySection.tsx:6-60 & Enabled switch. */
@Composable
internal fun ScheduledTaskNotificationAndEnabledRows(
    draft: ScheduledTaskDraft,
    threadModes: Boolean,
    saving: Boolean,
    viewModel: SettingsScheduledTaskEditorViewModel,
) {
    val colors = GoatTheme.colors
    val allChoices = listOf(
        "all_runs" to "All runs",
        "failed_runs_only" to "Failed runs only",
        "important_updates" to "Important updates",
    )
    val label = allChoices.firstOrNull { it.first == draft.notificationPolicy }?.second
    val allowedChoices = allChoices.filter { (id, _) ->
        id != "important_updates" || offersImportantUpdates(draft, threadModes)
    }
    HorizontalDivider(color = colors.divider)
    TaskSelectRow(
        label = "Notifications",
        value = localizedSettingsText(label ?: "Unsupported policy (kept)"),
        enabled = !saving,
        choices = allowedChoices.map { (id, title) ->
            TaskMenuChoice(id, localizedSettingsText(title), id == draft.notificationPolicy)
        },
        onSelect = { id ->
            viewModel.updateDraft { it.copy(notificationPolicy = id, notificationPolicyReset = false) }
        },
    )
    if (draft.notificationPolicyReset) {
        Text(
            localizedSettingsText("Notifications changed to All runs because Important updates requires an existing thread."),
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
    if (label == null) {
        Text(
            localizedSettingsText("This environment uses a newer policy. It stays saved unless you choose another option."),
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
    HorizontalDivider(color = colors.divider)
    val enabledDescription = localizedSettingsText("Task enabled")
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = enabledDescription }
            .toggleable(value = draft.enabled, enabled = !saving, role = Role.Switch) { enabled ->
                viewModel.updateDraft { it.copy(enabled = enabled) }
            }
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(localizedSettingsText("Enabled"), Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        SettingsSwitch(checked = draft.enabled, onCheckedChange = null, enabled = !saving)
    }
}

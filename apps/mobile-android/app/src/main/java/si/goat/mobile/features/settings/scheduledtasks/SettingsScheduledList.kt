package si.goat.mobile.features.settings.scheduledtasks

import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.R

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsTarget
import si.goat.mobile.features.settings.TASKS_NOT_LOADED
import si.goat.mobile.features.settings.bot.scheduled
import si.goat.mobile.features.settings.bot.scheduledTaskTargets
import si.goat.mobile.features.settings.pages.SettingsSwitch
import si.goat.mobile.features.settings.localizedSettingsText

internal val SettingsEnvironment.canManageTasks: Boolean
    get() = connected && canOperateRoutines && settingsWrite && (kind == SettingsEnvironmentKind.V1 || mobileRoutineCrud)

internal enum class TaskOperation { TOGGLE, RUN, DELETE }

internal fun SettingsEnvironment.permits(task: ScheduledTaskRecord, operation: TaskOperation): Boolean =
    task.environmentId == id && connected && canOperateRoutines && when (operation) {
        TaskOperation.TOGGLE -> canToggleRoutines
        TaskOperation.RUN -> canRunRoutines && task.schedule !is ScheduledTaskSchedule.Webhook && task.readOnlyTrigger == null
        TaskOperation.DELETE -> canManageTasks && task.readOnlyTrigger == null
    }

internal data class ScheduledListState(
    val tasks: List<ScheduledTaskRecord> = emptyList(),
    val busy: Boolean = false,
    val error: String? = null,
    /** Why one computer's list could not be read, by environment id. */
    val hostErrors: Map<String, String> = emptyMap(),
)

/** Read back from the editor service so list and editor always see the same machine-scoped records. */
internal class ScheduledListController(private val service: SettingsSuiteService, private val scope: CoroutineScope) {
    private val mutable = MutableStateFlow(ScheduledListState())
    val state = mutable.asStateFlow()

    fun refresh() {
        if (mutable.value.busy) return
        mutable.value = ScheduledListState(busy = true)
        scope.launch { read() }
    }

    private suspend fun read() {
        mutable.value = when (val result = service.loadScheduledTaskEditorData()) {
            is M4CResult.Success -> ScheduledListState(tasks = result.value.tasks, hostErrors = result.value.taskErrors)
            is M4CResult.Failure -> ScheduledListState(error = result.error.message)
        }
    }

    fun perform(host: SettingsEnvironment, task: ScheduledTaskRecord, operation: TaskOperation): Boolean {
        val before = mutable.value
        if (before.busy || task !in before.tasks || !host.permits(task, operation)) return false
        mutable.value = before.copy(busy = true, error = null)
        scope.launch {
            val result = when (operation) {
                TaskOperation.TOGGLE -> service.setScheduledTaskEnabled(host.id, task.id, !task.enabled)
                TaskOperation.RUN -> service.runScheduledTaskNow(host.id, task.id)
                TaskOperation.DELETE -> service.deleteScheduledTask(host.id, task.id)
            }
            when (result) {
                is M4CResult.Success -> read()
                is M4CResult.Failure -> mutable.value = before.copy(error = result.error.message)
            }
        }
        return true
    }
}

@Composable
internal fun TaskCreateButton(hosts: List<SettingsEnvironment>, actions: SettingsActions) {
    if (hosts.isEmpty()) return
    var choosing by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = {
            if (hosts.size == 1) actions.open(SettingsTarget.CreateTaskOn(hosts.single().id)) else choosing = true
        }) { Icon(Icons.Rounded.Add, contentDescription = stringResource(R.string.settings_suite_new_task)) }
        DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
            hosts.forEach { host ->
                DropdownMenuItem(text = { Text(host.label) }, onClick = {
                    choosing = false
                    actions.open(SettingsTarget.CreateTaskOn(host.id))
                })
            }
        }
    }
}

@Composable
internal fun ScheduledList(controller: ScheduledListController, state: SettingsSuiteUiState, actions: SettingsActions) {
    val snapshot = state.snapshotFor(SettingsRoute.SCHEDULED_TASKS) ?: return
    val list by controller.state.collectAsStateWithLifecycle()
    val hosts = scheduledTaskTargets(snapshot, state.effectiveScope)
    val project = snapshot.projectGroups.firstOrNull { it.key == state.effectiveScope.selectedProjectKey }
    LaunchedEffect(controller, hosts) { if (hosts.isNotEmpty()) controller.refresh() }
    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (hosts.isEmpty()) item { Text(localizedSettingsText(scheduled(snapshot, SettingsPageUi(scope = state.effectiveScope)).emptyTitle.orEmpty())) }
        if (list.busy) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
        list.error?.let { message ->
            item {
                Text(localizedSettingsText(message), color = GoatTheme.colors.danger)
                TextButton(onClick = controller::refresh) { Text(stringResource(R.string.settings_suite_retry)) }
            }
        }
        hosts.forEach { host ->
            val rows = list.tasks.filter { task ->
                task.environmentId == host.id && (project == null || project.checkouts.any {
                    it.environmentId == host.id && it.id == task.projectId
                })
            }
            val operational = host.kind == SettingsEnvironmentKind.GOAT2 && !host.mobileRoutineCrud
            val footer = when {
                operational -> "Edit or delete routines on desktop."
                !host.settingsWrite -> "Settings write permission is required on this device."
                else -> null
            }
            val hostError = list.hostErrors[host.id]
            if (rows.isNotEmpty() || (!list.busy && list.error == null)) item(key = host.id) {
                TaskSectionCard(title = host.label, footer = footer?.let { localizedSettingsText(it) }) {
                    if (hostError != null) Column(Modifier.fillMaxWidth().padding(16.dp)) {
                        Text(stringResource(R.string.b22_task_load_failed), color = GoatTheme.colors.danger)
                        if (hostError != TASKS_NOT_LOADED) Text(
                            localizedSettingsText(hostError), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
                        )
                        TextButton(onClick = controller::refresh) { Text(stringResource(R.string.settings_suite_retry)) }
                    } else if (rows.isEmpty()) Text(
                        if (project == null) stringResource(R.string.settings_suite_no_scheduled_tasks) else localizedSettingsText("No tasks in this project."),
                        Modifier.padding(16.dp),
                    )
                    rows.forEach { task ->
                        key(task.id) { TaskListRow(host, task, operational, list.busy, actions, controller) }
                    }
                }
            }
        }
    }
}

@Composable
private fun TaskListRow(
    host: SettingsEnvironment, task: ScheduledTaskRecord, operational: Boolean,
    busy: Boolean, actions: SettingsActions, controller: ScheduledListController,
) {
    var menu by remember(task) { mutableStateOf(false) }
    var deleting by remember(task) { mutableStateOf(false) }
    val target = SettingsTarget.ScheduledTaskEdit(task.id, host.id)
    val readOnly = task.readOnlyTrigger != null
    val canEdit = !busy && !readOnly && host.canManageTasks && actions.canOpen(target)
    val run = !readOnly && task.schedule !is ScheduledTaskSchedule.Webhook
    val toggleLabel = stringResource(if (task.enabled) R.string.settings_suite_pause else R.string.settings_suite_resume)
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).heightIn(min = 48.dp).clickable(enabled = canEdit) { actions.open(target) }) {
                Text(task.title, style = MaterialTheme.typography.titleMedium)
                Text((task.readOnlyTrigger?.localizedLabel() ?: localizedScheduleDescription(task.schedule)) + if (task.enabled) "" else " · " + localizedSettingsText("Paused"),
                    color = GoatTheme.colors.foregroundMuted)
                ScheduledTaskRunFacts(task)
                if (readOnly) Text(
                    stringResource(R.string.b26_task_read_only), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted,
                )
            }
            if (operational || readOnly) {
                SettingsSwitch(checked = task.enabled, enabled = !busy && host.permits(task, TaskOperation.TOGGLE),
                    onCheckedChange = { controller.perform(host, task, TaskOperation.TOGGLE) },
                    modifier = Modifier.semantics { contentDescription = "$toggleLabel, ${task.title}" })
            } else Box {
                IconButton(enabled = !busy, onClick = { menu = true }) {
                    Icon(Icons.Rounded.MoreVert, contentDescription = localizedSettingsText("Actions for ${task.title}"))
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem({ Text(stringResource(R.string.settings_suite_edit)) }, { menu = false; actions.open(target) }, enabled = canEdit)
                    DropdownMenuItem({ Text(toggleLabel) }, {
                        menu = false
                        controller.perform(host, task, TaskOperation.TOGGLE)
                    }, enabled = host.permits(task, TaskOperation.TOGGLE))
                    if (run) DropdownMenuItem({ Text(stringResource(R.string.settings_suite_run_now)) }, {
                        menu = false
                        controller.perform(host, task, TaskOperation.RUN)
                    }, enabled = host.permits(task, TaskOperation.RUN))
                    DropdownMenuItem({ Text(stringResource(R.string.settings_suite_delete), color = GoatTheme.colors.danger) },
                        { menu = false; deleting = true }, enabled = host.canManageTasks)
                }
            }
        }
        val lastRun = task.lastRunThreadId?.let { SettingsTarget.Thread(host.id, it) }?.takeIf(actions.canOpen)
        if (lastRun != null) TextButton(onClick = { actions.open(lastRun) }) { Text(stringResource(R.string.b25_task_open_last_run)) }
        if (operational && run) TextButton(enabled = !busy && host.permits(task, TaskOperation.RUN),
            onClick = { controller.perform(host, task, TaskOperation.RUN) }) { Text(stringResource(R.string.settings_suite_run_now)) }
    }
    if (deleting && host.canManageTasks) AlertDialog(
        onDismissRequest = { deleting = false },
        title = { Text(localizedSettingsText("Delete task?")) },
        text = { Text(task.title) },
        confirmButton = { TextButton(enabled = !busy, onClick = {
            deleting = false
            controller.perform(host, task, TaskOperation.DELETE)
        }) { Text(stringResource(R.string.settings_suite_delete), color = GoatTheme.colors.danger) } },
        dismissButton = { TextButton(onClick = { deleting = false }) { Text(stringResource(R.string.settings_suite_cancel)) } },
    )
}

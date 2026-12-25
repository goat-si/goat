package si.goat.mobile.features.threads.list

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** Moves the thread of [row] through the host. A refusal stays in the dialog, so another project can be picked. */
@Composable
internal fun ThreadProjectMoveSheet(
    row: ThreadListV2Entry.ThreadRow,
    projectId: String?,
    blockedReason: String?,
    access: ThreadHostAccessSnapshot,
    client: GoatCoreClient,
    onMoved: () -> Unit,
    onDismiss: () -> Unit,
) {
    val rpc = client as? LiveViewHostRpc ?: return
    val tr = appCopy()
    val catalog by client.newTaskCatalog.collectAsStateWithLifecycle()
    var isLoading by remember(row.thread.id) { mutableStateOf(true) }
    var loadError by remember(row.thread.id) { mutableStateOf<String?>(null) }
    var move by remember(row.thread.id) { mutableStateOf(ThreadProjectMoveState()) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(row.thread.id) {
        if (blockedReason == null) loadError = ThreadProjectMove.loadProjects(client, row.thread, access)
        isLoading = false
    }
    ThreadProjectMoveDialog(
        threadTitle = row.thread.title,
        projects = catalog.projects.filter { it.environmentId == row.thread.environmentId },
        currentProjectId = projectId,
        blockedReason = blockedReason,
        status = loadError ?: if (isLoading) tr("Loading projects…") else null,
        move = move,
        onDismiss = onDismiss,
        onPick = { target ->
            // Also for the project the thread is in. That takes along side chats an earlier move left behind.
            move = ThreadProjectMoveState(movingTo = target ?: NO_PROJECT)
            scope.launch {
                when (val answer = ThreadProjectMove.send(rpc, row.thread, target, access)) {
                    CoreActionResult.Accepted -> { onMoved(); onDismiss() }
                    is CoreActionResult.Rejected -> move = ThreadProjectMoveState(error = answer.message)
                    is CoreActionResult.Unavailable -> move = ThreadProjectMoveState(error = answer.reason)
                    else -> move = ThreadProjectMoveState(error = tr("Could not move the thread"))
                }
            }
        },
    )
}

private const val NO_PROJECT = ""

/** The project a move is on its way to, or why the last one failed. */
internal data class ThreadProjectMoveState(val movingTo: String? = null, val error: String? = null)

@Composable
internal fun ThreadProjectMoveDialog(
    threadTitle: String,
    projects: List<NewTaskProject>,
    currentProjectId: String?,
    blockedReason: String?,
    status: String?,
    move: ThreadProjectMoveState,
    onDismiss: () -> Unit,
    onPick: (projectId: String?) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    var query by remember { mutableStateOf("") }
    val targets = remember(projects, query) { ThreadProjectMove.targets(projects, query) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foreground,
        title = { Text(tr("Move to project"), style = MaterialTheme.typography.titleMedium) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    threadTitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (blockedReason != null) {
                    Text(tr(blockedReason), style = MaterialTheme.typography.bodyMedium)
                    return@Column
                }
                OutlinedTextField(
                    value = query, onValueChange = { query = it }, label = { Text(tr("Search projects")) }, singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                LazyColumn(Modifier.weight(1f, fill = false).heightIn(max = 320.dp)) {
                    if (query.isBlank()) {
                        item(key = "no-project") {
                            ProjectRow(tr("No project"), tr("Works in the default folder"), currentProjectId.isNullOrBlank(), NO_PROJECT, move) { onPick(null) }
                        }
                    }
                    items(targets, key = { "project:" + it.id }) { project ->
                        ProjectRow(project.title, project.workspaceRoot, project.id == currentProjectId, project.id, move) { onPick(project.id) }
                    }
                    val message = status ?: if (targets.isEmpty() && query.isNotBlank()) tr("No projects match") else null
                    if (message != null) {
                        item(key = "status") {
                            Text(
                                message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted,
                                modifier = Modifier.padding(vertical = 8.dp),
                            )
                        }
                    }
                }
                if (move.error != null) {
                    Text(
                        tr(move.error), style = MaterialTheme.typography.bodySmall, color = colors.danger,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
                Text(
                    tr("The messages stay. The working folder changes to the project's. Agents other than Codex continue in a new session with the recent history."),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted,
                )
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), color = colors.foreground) } },
    )
}

@Composable
private fun ProjectRow(title: String, detail: String, isCurrent: Boolean, target: String, move: ThreadProjectMoveState, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = move.movingTo == null, role = Role.Button, onClick = onClick)
            .semantics { selected = isCurrent }
            .padding(vertical = 8.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail.isNotBlank()) {
                Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (move.movingTo == target) {
            CircularProgressIndicator(Modifier.size(16.dp), color = colors.foreground, strokeWidth = 2.dp)
        } else if (isCurrent) {
            Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(16.dp))
        }
    }
}

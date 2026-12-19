package si.goat.mobile.features.newtask

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme

/** The draft a picker serves: the nearest draft thread below the picker (RN useNewTaskFlow of that route). */
internal fun GoatNavigator.draftBelowTop(): GoatThreadDraft? =
    stack.dropLast(1).asReversed().firstNotNullOfOrNull { ((it.route as? GoatRoute.Thread)?.target as? GoatThreadTarget.Draft)?.draft }

internal fun GoatThreadDraft.projectRef(): NewTaskProjectRef? {
    val environment = environmentId ?: return null
    val project = projectId ?: return null
    return NewTaskProjectRef(environment, project)
}

/** RN environmentStatusText, the short form for a phase without a host-supplied status. */
internal fun NewTaskConnectionPhase.statusText(): String = when (this) {
    NewTaskConnectionPhase.CONNECTED -> "Connected"
    NewTaskConnectionPhase.CONNECTING -> "Connecting"
    NewTaskConnectionPhase.AVAILABLE -> "Available"
    NewTaskConnectionPhase.RECONNECTING -> "Reconnecting"
    NewTaskConnectionPhase.OFFLINE -> "Offline"
    NewTaskConnectionPhase.ERROR -> "Connection error"
    NewTaskConnectionPhase.UNSUPPORTED -> "Client not supported"
}

/** RN NewTaskEnvironmentPickerRouteScreen (NewTaskContextPickerScreens.tsx:259-330): the draft's machine. */
@Composable
fun NewTaskEnvironmentScreen(coreClient: GoatCoreClient, store: NewTaskFlowStore) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val project = draft?.projectRef()?.let { resolveDraftProject(catalog, it) }
    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(title = "Environment", onBack = { navigator.goBack() })
        LazyColumn(Modifier.fillMaxSize().navigationBarsPadding(), contentPadding = PaddingValues(16.dp)) {
            item("environments") {
                NewTaskGroupedCard {
                    catalog.environments.forEachIndexed { index, environment ->
                        if (index > 0) NewTaskRowDivider()
                        val status = environment.statusText.ifEmpty { environment.phase.statusText() }
                        NewTaskSelectionRow(
                            title = environment.label,
                            subtitle = status,
                            selected = environment.environmentId == draft?.environmentId,
                            leading = { Icon(Icons.Outlined.Computer, null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp)) },
                            trailing = { NewTaskStatusDot(environment.phase == NewTaskConnectionPhase.CONNECTED) },
                            onClick = {
                                navigator.goBack()
                                if (draft == null || environment.environmentId == draft.environmentId) return@NewTaskSelectionRow
                                val target = project?.let { projectOnEnvironment(catalog, it, environment.environmentId) }
                                    ?: noProjectStartLocation(environment.environmentId)
                                store.resetWorkspace(draft.requestId)
                                navigator.navigate(
                                    GoatRoute.Thread(GoatThreadTarget.Draft(draft.copy(environmentId = target.environmentId, projectId = target.id))),
                                )
                            },
                        )
                    }
                }
            }
        }
    }
}

/** RN NewTaskBranchPickerRouteScreen + BranchPickerScreen (NewTaskContextPickerScreens.tsx:332-635). */
@Composable
fun NewTaskBranchScreen(coreClient: GoatCoreClient, store: NewTaskFlowStore) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val controller = remember(coreClient, store, scope) { NewTaskDraftController(coreClient, store, scope) }
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val drafts by store.all.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val project = draft?.projectRef()?.let { resolveDraftProject(catalog, it) }
    val state = draft?.let { drafts[it.requestId] ?: store.get(it.requestId) }
    var query by rememberSaveable { mutableStateOf("") }
    var switching by remember { mutableStateOf<String?>(null) }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    val worktree = state?.workspaceMode == NewTaskWorkspaceMode.WORKTREE
    val branches = filterNewTaskBranches(state?.availableBranches.orEmpty(), query)
    val selectedName = state?.effectiveBranch

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(
            title = if (worktree) "Base branch" else "Branch",
            onBack = { navigator.goBack() },
            below = {
                GoatSearchField(query = query, placeholder = "Find a branch", onQueryChange = { query = it }, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
            },
        )
        LazyColumn(Modifier.fillMaxSize().navigationBarsPadding(), contentPadding = PaddingValues(16.dp)) {
            if (state != null && state.workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
                item("origin") {
                    Row(
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NewTaskCardRadius)).background(colors.groupedCard)
                            .heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Start from remote", style = MaterialTheme.typography.bodyLarge, color = colors.foreground, modifier = Modifier.weight(1f))
                        Switch(
                            checked = state.startFromOrigin,
                            onCheckedChange = { controller.setStartFromOrigin(state.requestId, it) },
                            colors = SwitchDefaults.colors(checkedTrackColor = colors.switchActiveTrack, checkedThumbColor = colors.switchActiveThumb),
                        )
                    }
                }
                item("origin-gap") { Spacer(Modifier.height(12.dp)) }
            }
            if (branches.isEmpty()) {
                item("empty") {
                    BranchEmptyState(state?.branches, query.isNotBlank()) {
                        if (draft != null && project != null) controller.loadBranches(draft.requestId, project.ref)
                    }
                }
            } else {
                itemsIndexed(branches, key = { _, branch -> (if (branch.isRemote) "remote:" else "local:") + branch.name + ":" + branch.worktreePath.orEmpty() }) { index, branch ->
                    val top = if (index == 0) NewTaskCardRadius else 0.dp
                    val bottom = if (index == branches.lastIndex) NewTaskCardRadius else 0.dp
                    Column(Modifier.clip(RoundedCornerShape(top, top, bottom, bottom)).background(colors.groupedCard)) {
                        if (index > 0) NewTaskRowDivider()
                        NewTaskSelectionRow(
                            title = branch.name,
                            subtitle = newTaskBranchBadge(branch, project?.workspaceRoot),
                            selected = branch.name == selectedName,
                            enabled = switching == null,
                            leading = { Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp)) },
                            trailing = if (switching == branch.name) {
                                { CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp)) }
                            } else {
                                null
                            },
                            onClick = {
                                if (draft == null || project == null) return@NewTaskSelectionRow
                                switching = branch.name
                                scope.launch {
                                    val error = controller.selectBranch(draft.requestId, project, branch)
                                    switching = null
                                    if (error == null) navigator.goBack() else alert = NewTaskAlert("Could not switch branch", error)
                                }
                            },
                        )
                    }
                }
            }
        }
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

@Composable
private fun BranchEmptyState(load: NewTaskLoad<*>?, searching: Boolean, onRetry: () -> Unit) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val loading = load == null || load is NewTaskLoad.Loading || load is NewTaskLoad.Idle
        if (loading) CircularProgressIndicator(color = colors.foregroundMuted, modifier = Modifier.size(24.dp))
        val message = when {
            loading -> "Loading branches…"
            load is NewTaskLoad.Failed -> load.message
            searching -> "No matching branches"
            else -> "No branches available"
        }
        Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, textAlign = TextAlign.Center)
        if (load is NewTaskLoad.Failed) {
            Button(onClick = onRetry, colors = ButtonDefaults.buttonColors(containerColor = colors.groupedCard, contentColor = colors.foreground)) {
                Text("Try again")
            }
        }
    }
}

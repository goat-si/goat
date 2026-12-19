package si.goat.mobile.features.newtask

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.NewTaskFleetStatus
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme

/** RN BRANCH_SEARCH_DEBOUNCE_MS (NewTaskContextPickerScreens.tsx:70). */
private const val BRANCH_SEARCH_DEBOUNCE_MS = 150L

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
                        val fleet = environment.fleet
                        // A fleet machine shows its status and the paired machine that relays it; only an online or
                        // connecting one can be picked (RN FleetEnvironmentPickerRow).
                        val status = if (fleet != null) fleetStatusLine(catalog, environment) else environment.statusText.ifEmpty { environment.phase.statusText() }
                        val reachable = if (fleet != null) fleet.status == NewTaskFleetStatus.ONLINE else environment.phase == NewTaskConnectionPhase.CONNECTED
                        NewTaskSelectionRow(
                            title = environment.label,
                            subtitle = status,
                            selected = environment.environmentId == draft?.environmentId,
                            enabled = fleet?.status?.selectable != false,
                            leading = { Icon(Icons.Outlined.Computer, null, tint = colors.foregroundMuted, modifier = Modifier.size(20.dp)) },
                            trailing = { NewTaskStatusDot(reachable) },
                            onClick = {
                                if (draft == null || environment.environmentId == draft.environmentId) {
                                    navigator.goBack()
                                    return@NewTaskSelectionRow
                                }
                                val target = when {
                                    fleet == null -> project?.let { projectOnEnvironment(catalog, it, environment.environmentId) }
                                        ?: noProjectStartLocation(environment.environmentId)
                                    else -> when (val switch = project?.let { fleetSwitch(catalog, it, environment.environmentId) }) {
                                        is FleetSwitch.Switched -> switch.project
                                        // No single copy of the draft's project there: the draft stays; pick one of that machine's projects.
                                        FleetSwitch.ChooseProject, null -> {
                                            navigator.replace(GoatRoute.NewTaskProject(params = GoatRouteParams(mapOf("machine" to environment.environmentId))))
                                            return@NewTaskSelectionRow
                                        }
                                    }
                                }
                                navigator.goBack()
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
fun NewTaskBranchScreen(coreClient: GoatCoreClient, flow: NewTaskFlow) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val store = flow.store
    val controller = flow.controller
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val drafts by store.all.collectAsStateWithLifecycle()
    val draft = navigator.draftBelowTop()
    val project = draft?.projectRef()?.let { resolveDraftProject(catalog, it) }
    val state = draft?.let { drafts[it.requestId] ?: store.get(it.requestId) }
    var query by rememberSaveable { mutableStateOf("") }
    var alert by remember { mutableStateOf<NewTaskAlert?>(null) }
    val worktree = state?.workspaceMode == NewTaskWorkspaceMode.WORKTREE
    // RN usePaginatedBranches: the host searches the typed query (debounced) and pages; the list shows that search.
    val searchQuery = branchSearchQuery(query)
    LaunchedEffect(searchQuery, project?.ref) {
        val requestId = draft?.requestId ?: return@LaunchedEffect
        val ref = project?.ref ?: return@LaunchedEffect
        val current = store.get(requestId).branchSearch
        if (current != null && current.project == ref && current.query == searchQuery && current.load !is NewTaskLoad.Failed) return@LaunchedEffect
        if (current != null && current.query != searchQuery) delay(BRANCH_SEARCH_DEBOUNCE_MS)
        controller.searchBranches(requestId, ref, searchQuery)
    }
    val search = state?.branchSearch?.takeIf { it.project == project?.ref && it.query == searchQuery }
    val branches = filterNewTaskBranches(search?.branches.orEmpty(), query)
    val selectedName = state?.effectiveBranch
    // RN usePreventRemove while the checkout runs: Back, the back gesture and the header arrow all wait for it.
    val checkingOut = draft != null && state?.branchCheckout is BranchCheckout.Running && controller.isCheckingOut(draft.requestId)
    val switching = (state?.branchCheckout as? BranchCheckout.Running)?.branch?.takeIf { checkingOut }
    BackHandler(enabled = checkingOut) {}
    LaunchedEffect(state?.branchCheckout) {
        val requestId = draft?.requestId ?: return@LaunchedEffect
        when (val checkout = state?.branchCheckout) {
            is BranchCheckout.Done -> {
                controller.consumeCheckout(requestId)
                if (navigator.topRoute is GoatRoute.NewTaskBranch) navigator.goBack()
            }
            is BranchCheckout.Failed -> {
                controller.consumeCheckout(requestId)
                alert = NewTaskAlert("Could not switch branch", checkout.message)
            }
            else -> Unit
        }
    }

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(
            title = if (worktree) "Base branch" else "Branch",
            onBack = { if (!checkingOut) navigator.goBack() },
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
                    BranchEmptyState(search?.load ?: NewTaskLoad.Loading, query.isNotBlank()) {
                        if (draft != null && project != null) controller.searchBranches(draft.requestId, project.ref, searchQuery)
                    }
                }
            } else {
                itemsIndexed(branches, key = { _, branch -> (if (branch.isRemote) "remote:" else "local:") + branch.name + ":" + branch.worktreePath.orEmpty() }) { index, branch ->
                    // RN onEndReached: the last row asks for the next page while there is one.
                    if (index == branches.lastIndex && search?.nextCursor != null) {
                        LaunchedEffect(search.nextCursor) {
                            if (draft != null && project != null) controller.loadMoreBranches(draft.requestId, project.ref)
                        }
                    }
                    val top = if (index == 0) NewTaskCardRadius else 0.dp
                    val bottom = if (index == branches.lastIndex) NewTaskCardRadius else 0.dp
                    val pick = project?.let { planNewTaskBranchPick(catalog, it, branch, state?.workspaceMode ?: NewTaskWorkspaceMode.LOCAL) }
                    Column(Modifier.clip(RoundedCornerShape(top, top, bottom, bottom)).background(colors.groupedCard)) {
                        if (index > 0) NewTaskRowDivider()
                        NewTaskSelectionRow(
                            title = branch.name,
                            subtitle = newTaskBranchBadge(branch, project?.workspaceRoot),
                            selected = branch.name == selectedName,
                            // RN returns at once for a checkout this device may not write; the row says so by being off.
                            enabled = !checkingOut && pick != BranchPick.NotAllowed,
                            leading = { Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp)) },
                            trailing = if (switching == branch.name) {
                                { CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp)) }
                            } else {
                                null
                            },
                            onClick = {
                                if (draft == null || project == null) return@NewTaskSelectionRow
                                when (pick) {
                                    is BranchPick.FleetStaysOnBranch -> alert = NewTaskAlert(
                                        "${pick.machineLabel} stays on its branch",
                                        "Start in a new worktree from this branch, or switch branches on ${pick.machineLabel} first.",
                                    )
                                    BranchPick.Select, BranchPick.Checkout -> controller.checkoutBranch(draft.requestId, project, branch)
                                    BranchPick.NotAllowed, null -> Unit
                                }
                            },
                        )
                    }
                }
                if (search?.loadingMore == true) {
                    item("more") {
                        Box(Modifier.fillMaxWidth().padding(vertical = 16.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(color = colors.foregroundMuted, modifier = Modifier.size(20.dp))
                        }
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

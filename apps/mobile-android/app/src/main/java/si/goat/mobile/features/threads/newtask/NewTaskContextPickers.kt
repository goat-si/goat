package si.goat.mobile.features.threads.newtask

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.cardAlt
import si.goat.mobile.designsystem.l10n.appCopy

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

/** RN NewTaskBranchPickerRouteScreen + BranchPickerScreen (NewTaskContextPickerScreens.tsx:332-635). */
@Composable
fun NewTaskBranchScreen(coreClient: GoatCoreClient, flow: NewTaskFlow) {
    val tr = appCopy()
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
    val pickerSession = rememberSaveable { java.util.UUID.randomUUID().toString() }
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
    val createFailed = stringResource(R.string.b25a1_create_branch_failed)
    val newBranch = newBranchName(query, search, state?.workspaceMode, catalog.environment(project?.environmentId))
    LaunchedEffect(state?.branchCheckout) {
        val requestId = draft?.requestId ?: return@LaunchedEffect
        when (val checkout = state?.branchCheckout) {
            is BranchCheckout.Done -> {
                controller.consumeCheckout(requestId)
                if (checkout.sessionToken == pickerSession && navigator.topRoute is GoatRoute.NewTaskBranch) navigator.goBack()
            }
            is BranchCheckout.Failed -> {
                controller.consumeCheckout(requestId)
                if (checkout.sessionToken == pickerSession) alert = NewTaskAlert(if (checkout.creating) createFailed else tr("Could not switch branch"), checkout.message)
            }
            else -> Unit
        }
    }

    Column(Modifier.fillMaxSize().background(colors.screen)) {
        NewTaskScreenHeader(
            title = if (worktree) stringResource(R.string.a8_git_base_branch) else stringResource(R.string.gitwrite_branch),
            onBack = { if (!checkingOut) navigator.goBack() },
        )
        LazyColumn(
            modifier = Modifier.weight(1f).fillMaxWidth(),
            contentPadding = PaddingValues(16.dp),
        ) {
            if (state != null && state.workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
                item("origin") {
                    Row(
                        modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(NewTaskCardRadius)).background(colors.cardAlt)
                            .heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(tr("Start from remote"), style = MaterialTheme.typography.bodyLarge, color = colors.foreground, modifier = Modifier.weight(1f))
                        Switch(
                            checked = state.startFromOrigin,
                            onCheckedChange = { controller.setStartFromOrigin(state.requestId, it) },
                            colors = SwitchDefaults.colors(checkedTrackColor = colors.switchActiveTrack, checkedThumbColor = colors.switchActiveThumb),
                        )
                    }
                }
                item("origin-gap") { Spacer(Modifier.height(12.dp)) }
            }
            if (newBranch != null && draft != null && project != null) {
                item("create") {
                    CreateBranchCard(newBranch, creating = switching == newBranch, enabled = !checkingOut) {
                        controller.createBranch(draft.requestId, project, newBranch, pickerSession)
                    }
                }
                item("create-gap") { Spacer(Modifier.height(12.dp)) }
            }
            if (branches.isEmpty()) {
                item("empty") {
                    BranchEmptyState(search?.load ?: NewTaskLoad.Loading, query.isNotBlank()) {
                        if (draft != null && project != null) controller.searchBranches(draft.requestId, project.ref, searchQuery)
                    }
                }
            } else {
                itemsIndexed(branches, key = { _, branch -> "branch:" + (if (branch.isRemote) "remote:" else "local:") + branch.name + ":" + branch.worktreePath.orEmpty() }) { index, branch ->
                    // RN onEndReached: the last row asks for the next page while there is one.
                    if (index == branches.lastIndex && search?.nextCursor != null) {
                        LaunchedEffect(search.nextCursor) {
                            if (draft != null && project != null) controller.loadMoreBranches(draft.requestId, project.ref)
                        }
                    }
                    val top = if (index == 0) NewTaskCardRadius else 0.dp
                    val bottom = if (index == branches.lastIndex) NewTaskCardRadius else 0.dp
                    val pick = project?.let { planNewTaskBranchPick(catalog, it, branch, state?.workspaceMode ?: NewTaskWorkspaceMode.LOCAL) }
                    Column(Modifier.clip(RoundedCornerShape(top, top, bottom, bottom)).background(colors.cardAlt)) {
                        if (index > 0) NewTaskRowDivider()
                        NewTaskSelectionRow(
                            title = branch.name,
                            subtitle = newTaskBranchBadge(branch, project?.workspaceRoot)?.let { tr.phrase(it) },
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
                                        tr("${pick.machineLabel} stays on its branch"),
                                        tr("Start in a new worktree from this branch, or switch branches on ${pick.machineLabel} first."),
                                    )
                                    BranchPick.Select, BranchPick.Checkout -> controller.checkoutBranch(draft.requestId, project, branch, pickerSession)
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
        // RN NewTaskBranch bottom search bar (pinned above navigation bar and keyboard).
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp, vertical = 12.dp),
        ) {
            GoatSearchField(
                query = query,
                placeholder = tr("Find a branch"),
                onQueryChange = { query = it },
            )
        }
    }
    alert?.let { NewTaskAlertDialog(it) { alert = null } }
}

@Composable
private fun BranchEmptyState(load: NewTaskLoad<*>?, searching: Boolean, onRetry: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val loading = load == null || load is NewTaskLoad.Loading || load is NewTaskLoad.Idle
        if (loading) CircularProgressIndicator(color = colors.foregroundMuted, modifier = Modifier.size(24.dp))
        val message = when {
            loading -> stringResource(R.string.a8_git_loading_branches)
            load is NewTaskLoad.Failed -> load.message
            searching -> tr("No matching branches")
            else -> tr("No branches available")
        }
        Text(tr.message(message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, textAlign = TextAlign.Center)
        if (load is NewTaskLoad.Failed) {
            Button(onClick = onRetry, colors = ButtonDefaults.buttonColors(containerColor = colors.groupedCard, contentColor = colors.foreground)) {
                Text(stringResource(R.string.bot_roster_retry))
            }
        }
    }
}

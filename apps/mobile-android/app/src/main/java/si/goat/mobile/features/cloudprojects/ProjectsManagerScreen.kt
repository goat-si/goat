package si.goat.mobile.features.cloudprojects

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Project overview screen (`SettingsProjectOverview`): header with title, Back, Android Settings
 * environment/project scope filter, RN empty/no-project states, rename + Save, Organize
 * (Pin / Archive), Checkouts (with displayUrl), Actions (`ProjectActionsSettings`), and Danger removal.
 *
 * RN truth:
 * - `apps/mobile/src/components/ui/Dialog.android.tsx:81-83`
 * - `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:54-506`
 * - `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229`
 */
@Composable
fun ProjectsManagerScreen(
    viewModel: CloudAndProjectsViewModel,
    modifier: Modifier = Modifier,
    onBack: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val navigator = currentGoatNavigatorOrNull()
    val resolvedOnBack: (() -> Unit)? = onBack ?: navigator?.let { nav -> { nav.goBack() } }
    LaunchedEffect(viewModel) { viewModel.loadProjects() }
    var handledRemovedSignal by remember(viewModel) { mutableStateOf(state.projectRemovedSignal) }
    LaunchedEffect(state.projectRemovedSignal) {
        if (state.projectRemovedSignal > handledRemovedSignal) {
            handledRemovedSignal = state.projectRemovedSignal
            resolvedOnBack?.invoke()
        }
    }
    val pending = state.pendingRemoval
    if (pending != null) {
        AlertDialog(
            onDismissRequest = { if (!state.removing) viewModel.cancelRemoval() },
            title = {
                Text(pending.title, color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(pending.message, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmRemoval,
                    enabled = !state.removing,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = pending.confirmLabel },
                ) {
                    Text(pending.confirmLabel, color = colors.danger, style = MaterialTheme.typography.labelMedium)
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelRemoval,
                    enabled = !state.removing,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Cancel" },
                ) {
                    Text("Cancel", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                }
            },
            containerColor = colors.card,
        )
    }
    val alert = state.alert
    if (alert != null) {
        AlertDialog(
            onDismissRequest = viewModel::dismissAlert,
            title = {
                Text(alert.title, color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(alert.message, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::dismissAlert,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "OK" },
                ) {
                    Text("OK", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                }
            },
            containerColor = colors.card,
        )
    }
    Column(modifier = modifier.fillMaxSize().background(colors.screen)) {
        ProjectOverviewTopBar(
            projects = state.projects,
            filter = state.overviewFilter,
            onBack = resolvedOnBack,
            onSelectAllEnvironments = viewModel::selectAllOverviewEnvironments,
            onToggleEnvironment = viewModel::toggleOverviewEnvironment,
            onSelectProject = viewModel::selectOverviewProject,
        )
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(top = 16.dp, bottom = 36.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            val body = ProjectOverviewFilterLogic.resolveBodyState(
                projects = state.projects,
                state = state.overviewFilter,
                loadError = state.projectsLoadError,
            )
            val refreshError = state.projectsLoadError
            if (refreshError != null && body !is ProjectOverviewBodyState.LoadFailed) {
                ProjectOverviewErrorState(
                    message = refreshError,
                    loading = state.projectsLoading,
                    onRetry = viewModel::loadProjects,
                )
            }
            when (body) {
                is ProjectOverviewBodyState.LoadFailed -> {
                    ProjectOverviewErrorState(
                        message = body.message,
                        loading = state.projectsLoading,
                        onRetry = viewModel::loadProjects,
                    )
                }
                ProjectOverviewBodyState.ChooseProject -> {
                    ProjectOverviewEmptyState(ProjectOverviewFilterLogic.EMPTY_CHOOSE_PROJECT)
                }
                ProjectOverviewBodyState.NoCheckoutInScope -> {
                    ProjectOverviewEmptyState(ProjectOverviewFilterLogic.EMPTY_NO_CHECKOUT)
                }
                is ProjectOverviewBodyState.Selected -> {
                    val overview = body.overview
                    key(
                        overview.fullGroup.id,
                        overview.visibleMembers.joinToString(",") { "${it.environmentId}:${it.projectId}" },
                    ) {
                        ProjectGroupCard(
                            fullGroup = overview.fullGroup,
                            scopedGroup = overview.scopedGroup,
                            removing = state.removing,
                            savingName = state.savingProjectGroupId == overview.fullGroup.id,
                            organizing = state.organizingProjectGroupId == overview.fullGroup.id,
                            updatingActions = state.updatingActionsCheckout != null,
                            onRename = { nextName -> viewModel.renameProject(overview.fullGroup.id, nextName) },
                            onSetPinned = { pinned -> viewModel.organizeProject(overview.fullGroup.id, pinned = pinned) },
                            onSetArchived = { archived -> viewModel.organizeProject(overview.fullGroup.id, archived = archived) },
                            onSetActionsEnabled = { key, enabled ->
                                viewModel.setProjectActionsEnabled(key.environmentId, key.projectId, enabled)
                            },
                            onRemoveGroup = {
                                viewModel.requestRemoval(
                                    groupId = overview.fullGroup.id,
                                    scopedMembers = overview.visibleMembers,
                                )
                            },
                            onRemoveCheckout = { key ->
                                viewModel.requestRemoval(
                                    groupId = overview.fullGroup.id,
                                    checkout = key,
                                    scopedMembers = overview.visibleMembers,
                                )
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ProjectGroupCard(
    fullGroup: ProjectGroup,
    scopedGroup: ProjectGroup,
    removing: Boolean,
    savingName: Boolean,
    organizing: Boolean,
    updatingActions: Boolean,
    onRename: (String) -> Unit,
    onSetPinned: (Boolean) -> Unit,
    onSetArchived: (Boolean) -> Unit,
    onSetActionsEnabled: (CheckoutKey, Boolean) -> Unit,
    onRemoveGroup: () -> Unit,
    onRemoveCheckout: (CheckoutKey) -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    val danger = ProjectRemovalPlanner.dangerRow(scopedGroup)
    val canRemoveGroup = !removing && scopedGroup.members.all { it.canOperate }
    val showCheckout = ProjectRemovalPlanner.showsPerCheckoutRemove(scopedGroup)
    var draftName by remember(scopedGroup.id, scopedGroup.name) { mutableStateOf<String?>(null) }
    val currentName = draftName ?: scopedGroup.name
    val trimmedName = currentName.trim()
    val canSaveName = !savingName && trimmedName.isNotEmpty() && trimmedName != scopedGroup.name

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column {
            Text(scopedGroup.name, color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            // SettingsProjectOverviewRouteScreen.tsx:340-343
            Text(
                if (scopedGroup.members.size == 1) "1 checkout" else "${scopedGroup.members.size} checkouts",
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
        }

        // SettingsProjectOverviewRouteScreen.tsx:347-370 (Project rename + Save)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Project", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
            Text("Name", color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OutlinedTextField(
                    value = currentName,
                    onValueChange = { draftName = it },
                    enabled = !savingName,
                    singleLine = true,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 48.dp)
                        .semantics { contentDescription = "Project name" },
                )
                if (canSaveName) {
                    Button(
                        onClick = { onRename(trimmedName) },
                        enabled = !savingName,
                        modifier = Modifier
                            .heightIn(min = 48.dp)
                            .semantics { contentDescription = "Save project name" },
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.foreground,
                            contentColor = colors.screen,
                        ),
                    ) {
                        Text("Save", style = MaterialTheme.typography.labelMedium)
                    }
                }
            }
        }

        // SettingsProjectOverviewRouteScreen.tsx:372-398 (Organize: Pin / Archive belong to the whole group)
        if (fullGroup.canOrganize) {
            val offline = fullGroup.hasOfflineMember
            val archiveLabel = if (fullGroup.archived) "Unarchive project" else "Archive project"
            val archiveDesc = if (fullGroup.archived) {
                "Hidden from project pickers. Threads and files are kept."
            } else {
                "Hides the project from project pickers. Threads and files are kept."
            }
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Organize", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
                Row(
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("Pin", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            if (offline) {
                                "Connect every machine with this project to change this."
                            } else {
                                "Pinned projects come first in project pickers."
                            },
                            color = colors.foregroundMuted,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Switch(
                        checked = fullGroup.pinned,
                        onCheckedChange = onSetPinned,
                        enabled = !organizing && !offline,
                        modifier = Modifier.semantics { contentDescription = "Pin" },
                    )
                }
                Column {
                    TextButton(
                        onClick = { onSetArchived(!fullGroup.archived) },
                        enabled = !organizing && !offline,
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = archiveLabel },
                    ) {
                        Text(archiveLabel, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                    }
                    Text(archiveDesc, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
                }
            }
        }

        // SettingsProjectOverviewRouteScreen.tsx:400-437 (Checkouts + displayUrl)
        Text("Checkouts", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        scopedGroup.members.forEach { member ->
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    member.environmentLabel ?: "Environment",
                    color = colors.foreground,
                    style = MaterialTheme.typography.bodyMedium,
                )
                val displayUrl = member.displayUrl?.takeIf { it.isNotBlank() }
                if (displayUrl != null) {
                    Text(
                        displayUrl,
                        color = colors.foregroundMuted,
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                Text(
                    member.workspaceRoot,
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
                if (showCheckout) {
                    val canRemove = !removing && member.canOperate
                    val label = "Remove checkout " + member.workspaceRoot
                    TextButton(
                        onClick = { onRemoveCheckout(member.key) },
                        enabled = canRemove,
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
                    ) {
                        Text(
                            "Remove checkout",
                            color = if (canRemove) colors.danger else colors.danger.copy(alpha = 0.4f),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }

        // SettingsProjectOverviewRouteScreen.tsx:438-453 (ProjectActionsSettings)
        ProjectActionsSection(
            group = scopedGroup,
            busy = updatingActions,
            onSetActionsEnabled = onSetActionsEnabled,
        )

        // SettingsProjectOverviewRouteScreen.tsx:454-481 (Danger)
        Text("Danger", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        Column {
            TextButton(
                onClick = onRemoveGroup,
                enabled = canRemoveGroup,
                modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = danger.label },
            ) {
                Text(
                    danger.label,
                    color = if (canRemoveGroup) colors.danger else colors.danger.copy(alpha = 0.4f),
                    style = MaterialTheme.typography.labelMedium,
                )
            }
            Text(danger.description, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        }
    }
}

package si.goat.mobile.features.settings.projectoverview

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.bot.AutomationToggleRow
import si.goat.mobile.features.settings.bot.AutomationValueRow
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.pages.ProjectOverviewState
import si.goat.mobile.features.settings.pages.SettingsProjectCheckout
import si.goat.mobile.features.settings.projectoverview.servers.projectServerItems
import si.goat.mobile.features.settings.projectoverview.servers.rememberProjectServers
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsProjectOverviewLogic
import si.goat.mobile.features.settings.SettingsProjectGroup
import si.goat.mobile.features.settings.SettingsScopeFilter
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.pages.selected

/**
 * Interactive Project overview screen (RN SettingsProjectOverviewRouteScreen.tsx:95-474).
 * Provides scope filter selection, scope hints when no project or checkout matches, rename + Save,
 * Pin, Archive/Unarchive project, checkouts list with per-checkout removal, and Remove project confirm.
 */
@Composable
internal fun SettingsProjectOverviewScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    var scopeOpen by remember { mutableStateOf(false) }
    val resolved = SettingsProjectOverviewLogic.resolve(snapshot, state.effectiveScope)
    val checkouts = (resolved as? ProjectOverviewState.Ready)?.visibleCheckouts.orEmpty()
    val details = rememberProjectDetails(checkouts)
    val servers = rememberProjectServers(checkouts, snapshot.environments)
    val detailState = details?.uiState?.collectAsStateWithLifecycle()?.value ?: ProjectDetailsUiState()

    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            val envIds = snapshot.environments.map { it.id }.toSet()
            val scopeSummary = listOf(
                localizedSettingsText(SettingsScopeFilter.environmentsActionTitle(state.effectiveScope.selectedEnvironmentIds?.size, envIds.size)),
                scopeProjectTitle(state.effectiveScope.selectedProjectKey, snapshot.projectGroups),
            ).joinToString(" \u00b7 ")
            Text(
                text = scopeSummary,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.weight(1f),
            )
            Box {
                IconButton(onClick = { scopeOpen = true }) {
                    Icon(
                        imageVector = Icons.Outlined.FilterList,
                        contentDescription = localizedSettingsText(SettingsScopeFilter.A11Y),
                        tint = colors.foregroundMuted,
                    )
                }
                DropdownMenu(expanded = scopeOpen, onDismissRequest = { scopeOpen = false }) {
                    Text(
                        text = localizedSettingsText(SettingsScopeFilter.MENU_TITLE),
                        style = MaterialTheme.typography.labelLarge,
                        modifier = Modifier.padding(16.dp),
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.settings_suite_scope_all_envs)) },
                        onClick = { viewModel.setScope(state.effectiveScope.copy(selectedEnvironmentIds = null)) },
                    )
                    snapshot.environments.forEach { env ->
                        val selected = state.effectiveScope.selectedEnvironmentIds ?: envIds
                        DropdownMenuItem(
                            text = { Text((if (env.id in selected) "\u2713 " else "") + env.label) },
                            onClick = {
                                val next = if (env.id in selected) selected - env.id else selected + env.id
                                viewModel.setScope(SettingsScopeFilter.select(state.effectiveScope, next, envIds))
                            },
                        )
                    }
                    HorizontalDivider(color = colors.divider)
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.settings_suite_scope_all_projects)) },
                        onClick = {
                            viewModel.setScope(state.effectiveScope.copy(selectedProjectKey = null))
                            scopeOpen = false
                        },
                    )
                    snapshot.projectGroups.forEach { group ->
                        DropdownMenuItem(
                            text = { Text(scopeProjectTitle(group.key, snapshot.projectGroups)) },
                            onClick = {
                                viewModel.setScope(state.effectiveScope.copy(selectedProjectKey = group.key))
                                scopeOpen = false
                            },
                        )
                    }
                }
            }
        }

        LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            when (resolved) {
                ProjectOverviewState.NoProjectSelected -> {
                    item {
                        Text(
                            text = localizedSettingsText(SettingsProjectOverviewLogic.HINT_NO_PROJECT),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                ProjectOverviewState.NoCheckoutsInScope -> {
                    item {
                        Text(
                            text = localizedSettingsText(SettingsProjectOverviewLogic.HINT_NO_CHECKOUTS),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                is ProjectOverviewState.Ready -> {
                    item {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            if (details != null) {
                                val icon = checkouts.firstNotNullOfOrNull { detailState.projects[ProjectRef(it.environmentId, it.id)]?.icon }
                                ProjectIconBadge(icon, size = 48.dp)
                            }
                            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(
                                    text = resolved.displayName,
                                    style = MaterialTheme.typography.titleLarge,
                                    color = colors.foreground,
                                )
                                Text(
                                    text = localizedSettingsText(SettingsProjectOverviewLogic.checkoutCountLabel(resolved.visibleCheckouts.size)),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                    }

                    item {
                        var draftName by remember(resolved.group.key, resolved.displayName) {
                            mutableStateOf(resolved.displayName)
                        }
                        val trimmed = draftName.trim()
                        val canSave = !state.isMutating && trimmed.isNotEmpty() && trimmed != resolved.displayName
                        val nameFieldLabel = localizedSettingsText("Project name")
                        AutomationInsetSection(title = stringResource(R.string.settings_suite_project)) {
                            Column(
                                modifier = Modifier.fillMaxWidth().padding(16.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(stringResource(R.string.settings_suite_name), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    OutlinedTextField(
                                        value = draftName,
                                        onValueChange = { draftName = it },
                                        singleLine = true,
                                        enabled = !state.isMutating,
                                        modifier = Modifier
                                            .weight(1f)
                                            .semantics { contentDescription = nameFieldLabel },
                                    )
                                    if (canSave) {
                                        AutomationPillButton(
                                            label = stringResource(R.string.settings_suite_save),
                                            accessibilityLabel = localizedSettingsText("Save project name"),
                                            enabled = canSave,
                                            onClick = {
                                                viewModel.apply(SettingsMutation.RenameProject(resolved.group.key, trimmed))
                                            },
                                        )
                                    }
                                }
                            }
                        }
                    }

                    if (resolved.canOrganize) {
                        item {
                            AutomationInsetSection(title = stringResource(R.string.settings_suite_organize)) {
                                AutomationToggleRow(
                                    label = stringResource(R.string.settings_suite_pin),
                                    subtitle = localizedSettingsText(SettingsProjectOverviewLogic.pinSubtitle(resolved.anyMemberOffline)),
                                    checked = resolved.group.pinned,
                                    enabled = !state.isMutating && !resolved.anyMemberOffline,
                                    onCheckedChange = { pinned ->
                                        viewModel.apply(SettingsMutation.SetProjectPinned(resolved.group.key, pinned))
                                    },
                                )
                                HorizontalDivider(color = colors.divider)
                                AutomationValueRow(
                                    label = localizedSettingsText(SettingsProjectOverviewLogic.archiveLabel(resolved.group.archived)),
                                    subtitle = localizedSettingsText(SettingsProjectOverviewLogic.archiveDescription(resolved.group.archived)),
                                    value = null,
                                    enabled = !state.isMutating && !resolved.anyMemberOffline,
                                    onClick = {
                                        viewModel.apply(
                                            SettingsMutation.SetProjectArchived(
                                                resolved.group.key,
                                                !resolved.group.archived,
                                            ),
                                        )
                                    },
                                )
                            }
                        }
                    }

                    item {
                        val showRemoveCheckout = resolved.visibleCheckouts.size > 1 || resolved.hasOtherMembers
                        AutomationInsetSection(title = stringResource(R.string.settings_suite_checkouts)) {
                            resolved.visibleCheckouts.forEachIndexed { index, checkout ->
                                if (index > 0) HorizontalDivider(color = colors.divider)
                                Column(
                                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Text(
                                        text = checkout.environmentLabel,
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = colors.foreground,
                                    )
                                    checkout.displayUrl?.takeIf { it.isNotBlank() }?.let { url ->
                                        Text(url, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                    }
                                    Text(
                                        text = checkout.workspaceRoot,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
                                    )
                                    if (showRemoveCheckout) {
                                        AutomationPillButton(
                                            label = stringResource(R.string.settings_suite_remove_checkout),
                                            accessibilityLabel = localizedSettingsText(
                                                SettingsProjectOverviewLogic.removeCheckoutAccessibility(checkout.workspaceRoot),
                                            ),
                                            destructive = true,
                                            enabled = !state.isMutating && checkout.canRemove,
                                            onClick = {
                                                viewModel.request(
                                                    SettingsConfirmation.RemoveCheckout(
                                                        projectKey = resolved.group.key,
                                                        checkoutId = checkout.id,
                                                        environmentId = checkout.environmentId,
                                                        path = checkout.workspaceRoot,
                                                    ),
                                                )
                                            },
                                            modifier = Modifier.padding(top = 6.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }

                    if (details != null) projectDetailItems(checkouts, snapshot.environments, detailState, details)
                    projectServerItems(checkouts, servers)

                    item {
                        AutomationInsetSection(title = stringResource(R.string.settings_suite_danger)) {
                            AutomationValueRow(
                                label = localizedSettingsText(
                                    SettingsProjectOverviewLogic.removeLabel(resolved.hasOtherMembers, resolved.visibleCheckouts.size),
                                ),
                                subtitle = localizedSettingsText(
                                    SettingsProjectOverviewLogic.removeDescription(resolved.hasOtherMembers, resolved.visibleCheckouts.size),
                                ),
                                value = null,
                                destructive = true,
                                enabled = !state.isMutating && resolved.canRemove,
                                onClick = {
                                    viewModel.request(SettingsConfirmation.RemoveProject(resolved.displayName))
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

/** A project's own name stays as typed. The words around it, or instead of it, are translated. */
@Composable
private fun scopeProjectTitle(key: String?, groups: List<SettingsProjectGroup>): String {
    val title = SettingsScopeFilter.projectTitle(key, groups)
    return if (groups.any { it.key == key && !it.archived }) title else localizedSettingsText(title)
}

/** Null in previews and demo, where no machine can be asked. */
@Composable
private fun rememberProjectDetails(checkouts: List<SettingsProjectCheckout>): ProjectDetailsViewModel? {
    val rpc = LiveSettingsSuiteRuntimeBindings.liveViewHttp ?: return null
    val details: ProjectDetailsViewModel = viewModel(
        // A new client (another pairing, or demo off) starts from an empty page instead of the old client's rows.
        key = "settings-project-details-${System.identityHashCode(rpc)}",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only ProjectDetailsViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T = ProjectDetailsViewModel(rpc) as T
        },
    )
    val environmentIds = checkouts.mapTo(LinkedHashSet()) { it.environmentId }
    LaunchedEffect(details, environmentIds) { details.follow(environmentIds) }
    return details
}

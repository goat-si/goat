package si.goat.mobile.features.settings.scheduledtasks

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.pages.SettingsSwitch
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Base branch picker for Scheduled Tasks (RN features/settings/ScheduledTaskPickerScreens.tsx:116-180).
 * Registered on GoatRouteName.SettingsScheduledTaskBranch.
 */
@Composable
fun SettingsScheduledTaskBranchScreen(
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val viewModel = rememberScheduledTaskEditorViewModel(coreClient)
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val draft = state.draft

    LaunchedEffect(viewModel, state.environmentId, draft?.projectId) {
        if (draft != null) viewModel.loadBranches(state.branchQuery)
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
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = localizedSettingsText("Back"))
            }
            Text(
                localizedSettingsText(if (draft == null) "Scheduled task" else "Base branch"),
                Modifier.weight(1f),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
            if (draft != null) {
                IconButton(onClick = { viewModel.loadBranches(state.branchQuery) }) {
                    Icon(Icons.Rounded.Refresh, contentDescription = localizedSettingsText("Refresh branches"))
                }
            }
        }

        if (draft == null) {
            Text(
                localizedSettingsText("Open a scheduled task form first."),
                modifier = Modifier.padding(20.dp),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foregroundMuted,
            )
            return
        }

        GoatSearchField(
            query = state.branchQuery,
            placeholder = localizedSettingsText("Search branches"),
            onQueryChange = { query -> viewModel.loadBranches(query) },
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
        )

        val selectedBranch = draft.baseRef.trim().ifEmpty { state.resolvedBaseBranch }
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            item {
                TaskSectionCard {
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .toggleable(
                                value = draft.startFromOrigin,
                                role = Role.Switch,
                                onValueChange = viewModel::setStartFromOrigin,
                            )
                            .padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(Modifier.weight(1f).padding(end = 12.dp)) {
                            Text(localizedSettingsText("Start from origin"), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                            Text(
                                localizedSettingsText("Fetch and branch from the remote base branch before each run."),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                        SettingsSwitch(checked = draft.startFromOrigin, onCheckedChange = null)
                    }
                }
            }

            when {
                state.branchesLoading && state.branches.isEmpty() -> item {
                    Row(
                        Modifier.padding(vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator()
                        Text(localizedSettingsText("Loading branches\u2026"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                }
                state.branchesError != null -> item {
                    Text(localizedSettingsText(state.branchesError!!), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                }
                state.branches.isEmpty() -> item {
                    Text(localizedSettingsText("No matching branches."), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                }
                else -> item {
                    TaskSectionCard(localizedSettingsText("Local branches")) {
                        state.branches.forEachIndexed { index, branch ->
                            if (index > 0) HorizontalDivider(color = colors.divider)
                            val isSelected = branch.name == selectedBranch
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clickable(role = Role.Button) {
                                        viewModel.selectBranch(branch.name)
                                        actions.back()
                                    }
                                    .padding(horizontal = 16.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text(branch.name, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                    val meta = listOfNotNull(
                                        if (branch.isDefault) localizedSettingsText("Default") else null,
                                        if (branch.isCurrent) localizedSettingsText("Current") else null,
                                    ).joinToString(" \u00b7 ")
                                    if (meta.isNotEmpty()) {
                                        Text(meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                    }
                                }
                                if (isSelected) {
                                    Icon(Icons.Rounded.Check, contentDescription = localizedSettingsText("Selected"), tint = colors.foreground)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

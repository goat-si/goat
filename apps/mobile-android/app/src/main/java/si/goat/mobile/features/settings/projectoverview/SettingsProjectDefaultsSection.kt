package si.goat.mobile.features.settings.projectoverview

import androidx.annotation.StringRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.bot.AutomationInsetSection
import si.goat.mobile.features.settings.pages.SettingsSwitch

/** The model new threads of a project start with; [instanceId] is the provider account. */
internal data class ProjectModel(val instanceId: String, val model: String, val label: String = model)

/** Host `ThreadEnvModeKnown`. Null on a project means the computer decides. */
internal enum class ProjectWorkspaceMode(val wire: String, @StringRes val label: Int) {
    LOCAL("local", R.string.b25_project_workspace_local),
    WORKTREE("worktree", R.string.b25_project_workspace_worktree),
}

/** The models a computer offers now. */
internal fun projectModelChoices(environmentId: String): List<ProjectModel> =
    AttachedLiveSettings.service?.runtime?.frames?.usageAndCatalog?.availableModels(environmentId).orEmpty()
        .map { ProjectModel(it.providerInstanceId ?: it.provider.lowercase(Locale.US), it.id, "${it.provider} · ${it.label}") }

/** What new threads of the project start with (web ProjectsSettingsPage.tsx:462-526). */
@Composable
internal fun ProjectDefaultsSection(
    title: String,
    ref: ProjectRef,
    project: ProjectDetails,
    state: ProjectDetailsUiState,
    access: ProjectEditAccess,
    viewModel: ProjectDetailsViewModel,
    models: List<ProjectModel> = projectModelChoices(ref.environmentId),
) {
    val enabled = access.canOperate && ref !in state.saving
    val automatic = stringResource(R.string.b25_project_automatic)
    val current = project.defaultModel
    AutomationInsetSection(title = title) {
        DefaultsPicker(
            label = stringResource(R.string.b25_project_model),
            value = current?.let { chosen -> models.firstOrNull { it.sameAs(chosen) }?.label ?: chosen.model } ?: automatic,
            // Without a model list there is still something to do: a chosen model can be reset.
            enabled = enabled && (models.isNotEmpty() || current != null),
            choices = listOf(automatic to { viewModel.saveDefaultModel(ref, null) }) +
                models.map { model -> model.label to { viewModel.saveDefaultModel(ref, model) } },
        )
        SectionDivider()
        DefaultsPicker(
            label = stringResource(R.string.b25_project_workspace),
            value = project.workspaceMode?.let { stringResource(it.label) } ?: project.unknownWorkspaceMode ?: automatic,
            enabled = enabled,
            choices = listOf(automatic to { viewModel.saveWorkspaceMode(ref, null) }) +
                ProjectWorkspaceMode.entries.map { mode -> stringResource(mode.label) to { viewModel.saveWorkspaceMode(ref, mode) } },
        )
        SectionDivider()
        AutoPullRow(project.autoPull, enabled) { viewModel.saveAutoPull(ref, it) }
        val error = state.errors[ref to ProjectEditArea.DEFAULTS]
        if (error != null || !access.canOperate) {
            SectionPadding {
                ProjectEditErrorText(error)
                if (!access.canOperate) ProjectReadOnlyText(access)
            }
        }
    }
}

@Composable
private fun DefaultsPicker(label: String, value: String, enabled: Boolean, choices: List<Pair<String, () -> Unit>>) {
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(enabled = enabled, role = Role.DropdownList) { open = true }
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(label, Modifier.weight(1f), style = GoatType.RowTitle, color = colors.foreground)
            Text(value, style = GoatType.Caption, color = colors.foregroundMuted)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }, containerColor = colors.card) {
            choices.forEach { (text, choose) ->
                DropdownMenuItem(
                    text = { Text(text, color = colors.foreground) },
                    onClick = {
                        open = false
                        choose()
                    },
                )
            }
        }
    }
}

@Composable
private fun AutoPullRow(on: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .toggleable(value = on, enabled = enabled, role = Role.Switch, onValueChange = onChange)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.b25_project_auto_pull), style = GoatType.RowTitle, color = colors.foreground)
            Text(stringResource(R.string.b25_project_auto_pull_detail), style = GoatType.Caption, color = colors.foregroundMuted)
        }
        SettingsSwitch(checked = on, onCheckedChange = null, enabled = enabled)
    }
}

internal fun ProjectModel.sameAs(other: ProjectModel): Boolean = instanceId == other.instanceId && model == other.model

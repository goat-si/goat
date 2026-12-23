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
import androidx.compose.foundation.selection.selectable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Model and runtime-mode picker for Scheduled Tasks
 * (RN features/settings/ScheduledTaskPickerScreens.tsx:31-114).
 * Registered on GoatRouteName.SettingsScheduledTaskModel.
 */
@Composable
fun SettingsScheduledTaskModelScreen(
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val viewModel = rememberScheduledTaskEditorViewModel(coreClient)
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val draft = state.draft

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
                localizedSettingsText(if (draft == null) "Scheduled task" else "Model"),
                Modifier.weight(1f),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
            if (draft != null) {
                TextButton(onClick = actions.back) { Text(localizedSettingsText("Done")) }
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

        val grouped = state.availableModels.groupBy { it.providerName }
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (grouped.isEmpty()) {
                item {
                    Text(localizedSettingsText("No models available"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                }
            } else {
                grouped.forEach { (providerName, options) ->
                    item(key = providerName) {
                        TaskSectionCard(providerName) {
                            options.forEachIndexed { index, option ->
                                if (index > 0) HorizontalDivider(color = colors.divider)
                                val isSelected =
                                    draft.modelSelection?.instanceId == option.selection.instanceId &&
                                        draft.modelSelection.model == option.selection.model
                                Row(
                                    Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .clickable(role = Role.Button) {
                                            viewModel.selectModel(option.selection)
                                        }
                                        .padding(horizontal = 16.dp, vertical = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Column(Modifier.weight(1f)) {
                                        Text(option.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                        if (option.isDefault) {
                                            Text(localizedSettingsText("Default"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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

            item {
                TaskSectionCard(localizedSettingsText("Permissions")) {
                    ScheduledTaskRuntimeMode.entries.forEachIndexed { index, mode ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        val selected = draft.runtimeMode == mode
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .selectable(selected = selected, role = Role.RadioButton) {
                                    viewModel.setRuntimeMode(mode)
                                }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            RadioButton(selected = selected, onClick = null)
                            Text(localizedSettingsText(mode.label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                        }
                    }
                }
            }
        }
    }
}

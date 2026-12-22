package si.goat.mobile.features.settings.bot

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.archive.SettingsArchiveScreen
import si.goat.mobile.features.settings.projectoverview.SettingsProjectOverviewScreen
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.localizedSettingsText

/** Routes handled by dedicated interactive automation/project screens (registered via existing routes). */
internal fun isCustomAutomationOrProjectRoute(route: SettingsRoute): Boolean = when (route) {
    SettingsRoute.GOAT_BOT,
    SettingsRoute.CHANNELS,
    SettingsRoute.CONNECTORS,
    SettingsRoute.ARCHIVED_THREADS,
    SettingsRoute.PROJECT_OVERVIEW,
    -> true
    else -> false
}

@Composable
internal fun SettingsAutomationOrProjectBody(
    route: SettingsRoute,
    viewModel: SettingsSuiteViewModel,
    state: SettingsSuiteUiState,
    actions: SettingsActions,
) {
    val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return
    when (route) {
        SettingsRoute.GOAT_BOT -> SettingsGoatBotScreen(snapshot, state, viewModel)
        SettingsRoute.CHANNELS -> SettingsChannelsScreen(snapshot, state, viewModel)
        SettingsRoute.CONNECTORS -> SettingsConnectorsScreen(snapshot, state, viewModel, actions)
        SettingsRoute.ARCHIVED_THREADS -> SettingsArchiveScreen(snapshot, state, viewModel)
        SettingsRoute.PROJECT_OVERVIEW -> SettingsProjectOverviewScreen(snapshot, state, viewModel)
        else -> Unit
    }
}

@Composable
internal fun GoatBotProfileEditDialog(
    initialName: String,
    initialPurpose: String,
    initialInstructions: String = "",
    onDismiss: () -> Unit,
    onSave: (String, String, String?) -> Unit,
) {
    val colors = GoatTheme.colors
    var name by remember(initialName) { mutableStateOf(initialName) }
    var purpose by remember(initialPurpose) { mutableStateOf(initialPurpose) }
    var instructions by remember(initialInstructions) { mutableStateOf(initialInstructions) }
    val canSave = name.trim().isNotEmpty()
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Edit profile") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it },
                    label = { Text("Name") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = purpose,
                    onValueChange = { purpose = it },
                    label = { Text("Purpose") },
                    minLines = 2,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = instructions,
                    onValueChange = { instructions = it.take(si.goat.mobile.features.settings.LiveSettingsSuiteService.MAX_BOT_INSTRUCTIONS_CHARS) },
                    label = { Text("Instructions") },
                    minLines = 3,
                    maxLines = 6,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val trimmedInstructions = instructions.trim()
                    val instructionsArg = if (trimmedInstructions != initialInstructions.trim()) trimmedInstructions else null
                    onSave(name.trim(), purpose.trim(), instructionsArg)
                },
                enabled = canSave,
            ) {
                Text(localizedSettingsText("Save"), color = if (canSave) colors.foreground else colors.foregroundMuted)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(localizedSettingsText("Cancel")) } },
        containerColor = colors.card,
    )
}

@Composable
internal fun AutomationInsetSection(
    title: String? = null,
    footer: String? = null,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        title?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted) }
        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
            Column(Modifier.fillMaxWidth()) { content() }
        }
        footer?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    }
}

@Composable
internal fun AutomationValueRow(
    label: String,
    value: String?,
    enabled: Boolean,
    onClick: () -> Unit,
    subtitle: String? = null,
    destructive: Boolean = false,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .alpha(if (enabled) 1f else 0.5f)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = if (destructive) colors.danger else colors.foreground)
            subtitle?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
        }
        value?.let {
            Text(
                text = localizedSettingsText(it),
                style = MaterialTheme.typography.bodyMedium,
                color = if (destructive) colors.danger else colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
internal fun AutomationToggleRow(
    label: String,
    subtitle: String?,
    checked: Boolean,
    enabled: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(localizedSettingsText(label), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            subtitle?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
        }
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

@Composable
internal fun AutomationPillButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    primary: Boolean = false,
    destructive: Boolean = false,
    enabled: Boolean = true,
    accessibilityLabel: String = label,
    role: Role = Role.Button,
    selectedState: Boolean? = null,
) {
    val colors = GoatTheme.colors
    val container = when {
        primary -> colors.primary
        destructive -> colors.dangerSurface
        else -> colors.card
    }
    val content = when {
        primary -> colors.onPrimary
        destructive -> colors.danger
        else -> colors.foreground
    }
    val borderColor = when {
        primary -> null
        destructive -> colors.dangerBorder
        else -> colors.border
    }
    val pillShape = RoundedCornerShape(999.dp)
    Surface(
        color = container,
        shape = pillShape,
        modifier = modifier
            .heightIn(min = 44.dp)
            .then(if (borderColor != null) Modifier.border(1.dp, borderColor, pillShape) else Modifier)
            .alpha(if (enabled) 1f else 0.45f)
            .semantics {
                contentDescription = accessibilityLabel
                if (selectedState != null) selected = selectedState
            }
            .clickable(enabled = enabled, role = role, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                color = content,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
internal fun AutomationStatusBadge(
    label: String,
    tone: String = "neutral",
) {
    val colors = GoatTheme.colors
    val bg = when (tone) {
        "online" -> colors.statusOnlineSurface
        "danger" -> colors.dangerSurface
        else -> colors.card
    }
    val fg = when (tone) {
        "online" -> colors.statusOnline
        "danger" -> colors.danger
        else -> colors.foregroundMuted
    }
    val borderColor = when (tone) {
        "danger" -> colors.dangerBorder
        "online" -> colors.statusOnline.copy(alpha = 0.3f)
        else -> colors.border
    }
    val badgeShape = RoundedCornerShape(999.dp)
    Surface(
        color = bg,
        shape = badgeShape,
        modifier = Modifier.border(1.dp, borderColor, badgeShape),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = fg,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

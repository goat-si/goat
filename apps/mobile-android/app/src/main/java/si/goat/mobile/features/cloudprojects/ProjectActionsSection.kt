package si.goat.mobile.features.cloudprojects

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Project actions and task-folder summary section for project overview.
 *
 * RN truth:
 * - `apps/mobile/src/features/settings/ProjectActionsSettings.tsx:86-285`
 * - `apps/mobile/src/features/settings/MobileProjectTaskFolderSecretsCard.tsx:28-131`
 */
@Composable
internal fun ProjectActionsSection(
    group: ProjectGroup,
    busy: Boolean,
    onSetActionsEnabled: (CheckoutKey, Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    val showCheckoutHeader = group.members.size > 1
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Actions", color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        group.members.forEach { member ->
            val actions = member.actions ?: ProjectCheckoutActions()
            CheckoutActionsBlock(
                member = member,
                actions = actions,
                showCheckoutHeader = showCheckoutHeader,
                busy = busy,
                onSetEnabled = { enabled -> onSetActionsEnabled(member.key, enabled) },
            )
        }
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.groupedCard, shape)
                .border(GoatTokens.BorderWidth, colors.border, shape)
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                "Task Folder & Secrets",
                color = colors.foreground,
                style = MaterialTheme.typography.bodyMedium,
            )
            Text(
                "${group.members.size} attached folders",
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
            group.members.forEach { member ->
                Text(
                    member.workspaceRoot,
                    color = colors.foreground,
                    style = GoatTokens.MonoStyle,
                )
            }
        }
    }
}

@Composable
private fun CheckoutActionsBlock(
    member: ProjectCheckout,
    actions: ProjectCheckoutActions,
    showCheckoutHeader: Boolean,
    busy: Boolean,
    onSetEnabled: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    var expandedIds by remember(member.key) { mutableStateOf(emptySet<String>()) }
    val refusal = actions.refusal
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (showCheckoutHeader) {
            Text(
                member.environmentLabel ?: "Environment",
                color = colors.foreground,
                style = MaterialTheme.typography.bodyMedium,
            )
            Text(
                member.workspaceRoot,
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        when {
            actions.optedOut -> {
                Text(
                    "Actions are turned off for this project. Repository setup and inherited actions do not run here.",
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            actions.scripts.isEmpty() -> {
                Text(
                    actions.emptyNotice,
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            else -> {
                actions.scripts.forEach { script ->
                    val expanded = script.id in expandedIds
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(colors.groupedCard, shape)
                            .border(GoatTokens.BorderWidth, colors.border, shape)
                            .clickable(role = Role.Button) {
                                expandedIds = if (expanded) expandedIds - script.id else expandedIds + script.id
                            }
                            .heightIn(min = 48.dp)
                            .padding(12.dp)
                            .semantics { contentDescription = script.label },
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(script.label, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
                        Text(
                            actions.sourceLabel,
                            color = colors.foregroundMuted,
                            style = MaterialTheme.typography.bodySmall,
                        )
                        if (expanded) {
                            Text(
                                script.command,
                                color = colors.foregroundMuted,
                                style = GoatTokens.MonoStyle,
                            )
                        }
                    }
                }
            }
        }
        if (actions.optedOut) {
            val label = "Use inherited actions"
            val description = refusal
                ?: "Removes this project's empty action list so inherited actions run again."
            TextButton(
                onClick = { onSetEnabled(true) },
                enabled = refusal == null && !busy,
                modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
            ) {
                Text(label, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
            Text(description, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        } else if (actions.canTurnOff) {
            val label = "Turn off actions for this project"
            val description = refusal
                ?: "Saves an empty action list for this project, so repository setup and inherited actions stop running here."
            TextButton(
                onClick = { onSetEnabled(false) },
                enabled = refusal == null && !busy,
                modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
            ) {
                Text(label, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
            Text(description, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        }
    }
}

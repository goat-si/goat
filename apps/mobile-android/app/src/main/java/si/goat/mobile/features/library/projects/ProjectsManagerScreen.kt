package si.goat.mobile.features.library.projects

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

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
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

/** apps/mobile/src/components/ui/Dialog.android.tsx:81-83 and
 * apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:477,497.
 */
@Composable
fun ProjectsManagerScreen(
    viewModel: CloudAndProjectsViewModel,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(viewModel) { viewModel.loadProjects() }
    val pending = state.pendingRemoval
    if (pending != null) {
        AlertDialog(
            onDismissRequest = { if (!state.removing) viewModel.cancelRemoval() },
            title = {
                Text(tr(pending.title), color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(pending.message.lines().joinToString("\n") { tr(it) }, color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmRemoval,
                    enabled = !state.removing,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = tr(pending.confirmLabel) },
                ) {
                    Text(tr(pending.confirmLabel), color = colors.danger, style = MaterialTheme.typography.labelMedium)
                }
            },
            dismissButton = {
                val cancelLabel = stringResource(R.string.action_cancel)
                TextButton(
                    onClick = viewModel::cancelRemoval,
                    enabled = !state.removing,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = cancelLabel },
                ) {
                    Text(cancelLabel, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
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
                Text(tr(alert.title), color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            },
            text = {
                Text(tr.message(alert.message), color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
            },
            confirmButton = {
                val okLabel = stringResource(R.string.action_ok)
                TextButton(
                    onClick = viewModel::dismissAlert,
                    modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = okLabel },
                ) {
                    Text(okLabel, color = colors.foreground, style = MaterialTheme.typography.labelMedium)
                }
            },
            containerColor = colors.card,
        )
    }
    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (state.projects.isEmpty()) {
            val shape = RoundedCornerShape(GoatTokens.CardRadius)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.card, shape)
                    .border(GoatTokens.BorderWidth, colors.border, shape)
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    tr("No projects yet"),
                    color = colors.foreground,
                    style = MaterialTheme.typography.titleMedium,
                )
                Text(
                    tr("Projects on your connected computers will appear here once synced."),
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        } else {
            state.projects.forEach { group ->
                ProjectGroupCard(
                    group = group,
                    removing = state.removing,
                    onRemoveGroup = { viewModel.requestRemoval(group.id) },
                    onRemoveCheckout = { key -> viewModel.requestRemoval(group.id, key) },
                )
            }
        }
    }
}

@Composable
private fun ProjectGroupCard(
    group: ProjectGroup,
    removing: Boolean,
    onRemoveGroup: () -> Unit,
    onRemoveCheckout: (CheckoutKey) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatTokens.CardRadius)
    val danger = ProjectRemovalPlanner.dangerRow(group)
    val canRemoveGroup = !removing && group.members.all { it.canOperate }
    val showCheckout = ProjectRemovalPlanner.showsPerCheckoutRemove(group)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column {
            Text(group.name, color = colors.foreground, style = MaterialTheme.typography.titleMedium)
            // SettingsProjectOverviewRouteScreen.tsx:342-344
            Text(
                if (group.members.size == 1) "1 checkout" else group.members.size.toString() + " checkouts",
                color = colors.foregroundMuted,
                style = MaterialTheme.typography.bodySmall,
            )
        }
        // SettingsProjectOverviewRouteScreen.tsx:400
        Text(stringResource(R.string.settings_suite_checkouts), color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        group.members.forEach { member ->
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    // SettingsProjectOverviewRouteScreen.tsx:416
                    member.environmentLabel ?: stringResource(R.string.palette_hint_environment),
                    color = colors.foreground,
                    style = MaterialTheme.typography.bodyMedium,
                )
                Text(
                    member.workspaceRoot,
                    color = colors.foregroundMuted,
                    style = MaterialTheme.typography.bodySmall,
                )
                if (showCheckout) {
                    val canRemove = !removing && member.canOperate
                    val removeCheckoutLabel = stringResource(R.string.settings_suite_remove_checkout)
                    val label = "$removeCheckoutLabel ${member.workspaceRoot}"
                    TextButton(
                        onClick = { onRemoveCheckout(member.key) },
                        enabled = canRemove,
                        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
                    ) {
                        Text(
                            removeCheckoutLabel,
                            color = if (canRemove) colors.danger else colors.danger.copy(alpha = 0.4f),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                }
            }
        }
        // SettingsProjectOverviewRouteScreen.tsx:454
        Text(stringResource(R.string.settings_suite_danger), color = colors.foreground, style = MaterialTheme.typography.bodyMedium)
        Column {
            TextButton(
                onClick = onRemoveGroup,
                enabled = canRemoveGroup,
                modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = tr(danger.label) },
            ) {
                Text(
                    danger.label,
                    color = if (canRemoveGroup) colors.danger else colors.danger.copy(alpha = 0.4f),
                    style = MaterialTheme.typography.labelMedium,
                )
            }
            Text(tr(danger.description), color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall)
        }
    }
}

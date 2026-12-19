package si.goat.mobile.features.settingssuite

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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Environment detail route screen (RN features/settings/SettingsEnvironmentDetailRouteScreen.tsx:55-598).
 * Registered on GoatRouteName.SettingsEnvironmentDetail with typed GoatRoute.SettingsEnvironmentDetail(environmentId).
 */
@Composable
fun SettingsEnvironmentDetailScreen(
    environmentId: String,
    coreClient: GoatCoreClient,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    // The navigation entry's own ViewModelStore: the model is cleared (and its work cancelled) when the page pops.
    val service = coreClient.settingsSuite
    val viewModel: SettingsEnvironmentDetailViewModel = viewModel(
        key = "settings-environment-detail-$environmentId",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only SettingsEnvironmentDetailViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                SettingsEnvironmentDetailViewModel(environmentId, service) as T
        },
    )
    SettingsEnvironmentDetailContent(viewModel = viewModel, actions = actions, modifier = modifier)
}

@Composable
internal fun SettingsEnvironmentDetailContent(
    viewModel: SettingsEnvironmentDetailViewModel,
    actions: SettingsActions,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    LaunchedEffect(viewModel) { if (!state.loaded && !state.loading) viewModel.load() }
    LaunchedEffect(state.removed) { if (state.removed) actions.back() }

    Column(
        modifier
            .fillMaxSize()
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            Modifier.fillMaxWidth().padding(end = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = actions.back) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back")
            }
            Text(state.title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
        }

        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            when {
                state.loading && !state.loaded -> item {
                    Row(
                        Modifier.padding(vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        CircularProgressIndicator()
                        Text("Loading environment\u2026", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                }
                state.loadError != null && state.detail == null -> item {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(state.loadError!!, style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                        TextButton(onClick = viewModel::load) { Text("Retry") }
                    }
                }
                state.isMissing -> item {
                    Text(
                        "This environment is no longer saved on this device.",
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundMuted,
                    )
                }
                state.detail != null -> {
                    val detail = state.detail!!
                    item { EnvironmentConnectionSection(detail, state, viewModel) }
                    val hubCandidate = state.hubCandidate
                    if (hubCandidate != null) {
                        item { EnvironmentHubRoleSection(hubCandidate, state, viewModel) }
                    }
                    if (actions.canOpen(SettingsTarget.PairMachine(routeFor = detail.environmentId))) {
                        item {
                            DetailSectionCard("Connection routes") {
                                DetailActionRow(
                                    label = "Add connection route",
                                    onClick = { actions.open(SettingsTarget.PairMachine(routeFor = detail.environmentId)) },
                                )
                            }
                        }
                    }
                    EnvironmentStatusCopy(state, detail)?.let { statusCopy ->
                        item {
                            Text(
                                statusCopy,
                                modifier = Modifier.padding(horizontal = 4.dp),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    state.error?.let { err ->
                        item {
                            Text(err, modifier = Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.bodyMedium, color = colors.danger)
                        }
                    }
                    state.notice?.let { note ->
                        item {
                            Text(note, modifier = Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                        }
                    }
                    if (detail.hasConfig && !detail.outdated) {
                        val memoryTarget = SettingsTarget.Page(SettingsRoute.MEMORY, detail.environmentId)
                        if (detail.memoryReachable && actions.canOpen(memoryTarget)) {
                            item {
                                DetailSectionCard("Memory") {
                                    Row(
                                        Modifier
                                            .fillMaxWidth()
                                            .heightIn(min = GoatTokens.MinTouchTarget)
                                            .clickable(role = Role.Button) { actions.open(memoryTarget) }
                                            .padding(horizontal = 16.dp, vertical = 12.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Text("Memory", Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                        Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
                                    }
                                }
                            }
                        }
                        if (detail.capabilities.storageCleanup) {
                            item { WorktreeCleanupSectionContent(detail, viewModel) }
                        }
                        item { EnvironmentGoatSection(state, detail, viewModel) }
                        item { EnvironmentProvidersSection(state, detail, viewModel, actions) }
                    }
                }
            }
        }
    }

    state.pendingHubConfirm?.let { confirm ->
        AlertDialog(
            onDismissRequest = viewModel::dismissHubConfirm,
            title = { Text(confirm.title) },
            text = { Text(confirm.message) },
            confirmButton = { TextButton(onClick = viewModel::confirmSetAsHub) { Text(confirm.confirmLabel) } },
            dismissButton = { TextButton(onClick = viewModel::dismissHubConfirm) { Text(confirm.cancelLabel) } },
            containerColor = colors.card,
        )
    }

    state.pendingServerUpdateConfirm?.let { confirm ->
        AlertDialog(
            onDismissRequest = viewModel::dismissServerUpdateConfirm,
            title = { Text(confirm.title) },
            text = { Text(confirm.message) },
            confirmButton = { TextButton(onClick = viewModel::confirmServerUpdate) { Text(confirm.confirmLabel) } },
            dismissButton = { TextButton(onClick = viewModel::dismissServerUpdateConfirm) { Text(confirm.cancelLabel) } },
            containerColor = colors.card,
        )
    }

    if (state.pendingRemoveConfirm) {
        AlertDialog(
            onDismissRequest = viewModel::dismissRemoveConfirm,
            title = { Text("Remove ${state.title}?") },
            text = { Text("This removes the saved connection from this device. Files on that machine are not affected.") },
            confirmButton = {
                TextButton(onClick = viewModel::confirmRemove) { Text("Remove", color = colors.danger) }
            },
            dismissButton = { TextButton(onClick = viewModel::dismissRemoveConfirm) { Text("Cancel") } },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun EnvironmentConnectionSection(
    detail: EnvironmentDetailData,
    state: SettingsEnvironmentDetailUiState,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    val showHubBadge = detail.localEnvironmentCount >= 2 && state.hubCandidate?.isCurrentHub == true
    val statusText = when {
        !detail.enabled -> "Disabled"
        detail.connected -> "Connected"
        else -> "Offline"
    }
    DetailSectionCard("Connection") {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(role = Role.Button, onClick = viewModel::toggleConnectionExpanded)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f)) {
                Text(detail.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(
                    listOfNotNull(statusText, detail.displayUrl).joinToString(" \u00b7 "),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            if (showHubBadge) HubPillBadge()
            Icon(
                if (state.connectionExpanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                contentDescription = if (state.connectionExpanded) "Collapse connection actions" else "Expand connection actions",
                tint = colors.foregroundMuted,
            )
        }
        if (state.connectionExpanded) {
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = "Reconnect",
                loading = state.pendingAction == "reconnect",
                onClick = viewModel::reconnect,
            )
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = if (detail.enabled) "Disable connection" else "Enable connection",
                loading = state.pendingAction == "enable",
                onClick = { viewModel.setEnabled(!detail.enabled) },
            )
            HorizontalDivider(color = colors.divider)
            DetailActionRow(
                label = "Remove",
                destructive = true,
                loading = state.pendingAction == "remove",
                onClick = viewModel::requestRemove,
            )
        }
    }
}

@Composable
private fun EnvironmentHubRoleSection(
    candidate: MobileHubCandidateEvaluation,
    state: SettingsEnvironmentDetailUiState,
    viewModel: SettingsEnvironmentDetailViewModel,
) {
    val colors = GoatTheme.colors
    DetailSectionCard("Hub role") {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    if (candidate.isCurrentHub) "Current Hub" else "Secondary machine",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                if (candidate.isCurrentHub) HubPillBadge()
            }
            Text(
                "Always-on primary machine that coordinates your fleet, mobile sync, and bots.",
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
            if (!candidate.isCurrentHub) {
                if (candidate.sleepProne && candidate.canSetAsHub) {
                    Text(HUB_LAPTOP_WARNING, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                if (!candidate.canSetAsHub && candidate.disabledReason != null) {
                    Text(
                        hubDisabledReasonCopy(candidate.disabledReason),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
                Button(
                    onClick = viewModel::requestSetAsHub,
                    enabled = candidate.canSetAsHub && state.pendingAction == null,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Set as Hub")
                }
            }
        }
    }
}

@Composable
private fun HubPillBadge() {
    val colors = GoatTheme.colors
    Surface(color = colors.foreground, shape = RoundedCornerShape(999.dp)) {
        Text(
            "Hub",
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 2.dp),
            style = MaterialTheme.typography.labelMedium,
            color = colors.screen,
        )
    }
}

/** RN SettingsEnvironmentDetailRouteScreen.tsx:371-393. */
private fun EnvironmentStatusCopy(
    state: SettingsEnvironmentDetailUiState,
    detail: EnvironmentDetailData,
): String? = when {
    detail.outdated -> "Update GOAT on this machine."
    !state.isConnected -> if (detail.connectUnavailable) {
        "GOAT Connect \u00b7 Coming soon. Connect with Tailscale for now."
    } else {
        "Connect this environment to manage it."
    }
    !state.isAllowed -> if (detail.sessionFailed || !detail.sessionAuthenticated) {
        sessionPermissionsUnavailableMessage(
            connected = state.isConnected,
            failed = detail.sessionFailed,
            rejected = !detail.sessionFailed && !detail.sessionAuthenticated,
        )
    } else {
        "This connection does not have permission to manage the environment."
    }
    else -> null
}

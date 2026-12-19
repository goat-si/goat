package si.goat.mobile.features.fleetcontrol

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Memory
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.settings.rememberM4CRetainedViewModel
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun FleetControlScreen(
    service: FleetControlService,
    onNavigateBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val viewModel = rememberM4CRetainedViewModel(
        storeKey = "m4c:fleetcontrol",
        serviceKey = service,
    ) { scope ->
        FleetControlViewModel(service = service, scope = scope)
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is FleetControlLoadState.Idle) {
            viewModel.load()
        }
    }

    state.pendingConfirmation?.let { pending ->
        AlertDialog(
            onDismissRequest = viewModel::cancelConfirmation,
            title = { Text(pending.title, color = colors.foreground) },
            text = { Text(pending.message, color = colors.foregroundMuted) },
            containerColor = colors.card,
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmPendingAction,
                    enabled = state.busyItemId == null,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = pending.confirmButtonTitle,
                        color = if (pending.isDestructive) colors.danger else colors.foreground,
                    )
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelConfirmation,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Cancel", color = colors.foreground)
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onNavigateBack != null) {
                IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
                }
            }
            Text(
                text = "Bot & Fleet Control",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            IconButton(onClick = { viewModel.load() }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh fleet", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val load = state.loadState) {
            is FleetControlLoadState.Idle, is FleetControlLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Memory,
                    headline = "Loading bots and scheduled runs",
                    detail = "Fetching active fleet status and routine schedules.",
                    isLoading = true,
                )
            }
            is FleetControlLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load fleet status",
                    detail = load.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.load() },
                )
            }
            is FleetControlLoadState.Loaded -> {
                val snapshot = load.snapshot
                Column(
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GoatSearchField(
                        query = state.searchQuery,
                        placeholder = "Search bots, routines, or hosts",
                        onQueryChange = viewModel::updateSearchQuery,
                    )
                    // PHIL-05: Keep boolean toggle grammar separate from single-select status filter pills.
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .toggleable(
                                value = state.onlyMyAgents,
                                role = Role.Switch,
                                onValueChange = { viewModel.toggleOnlyMyAgents() },
                            )
                            .semantics(mergeDescendants = true) {},
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "Only my agents",
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                        )
                        Switch(
                            checked = state.onlyMyAgents,
                            onCheckedChange = null,
                            colors = SwitchDefaults.colors(
                                checkedThumbColor = colors.switchActiveThumb,
                                checkedTrackColor = colors.switchActiveTrack,
                                uncheckedThumbColor = colors.switchInactiveThumb,
                                uncheckedTrackColor = colors.switchInactiveTrack,
                            ),
                        )
                    }
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FleetStatusFilterOption.entries.forEach { option ->
                            GoatFilterPill(
                                label = option.label,
                                selected = state.statusFilter == option,
                                onClick = { viewModel.selectStatusFilter(option) },
                            )
                        }
                    }
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (snapshot.isOffline) {
                        item(key = "offline", contentType = "banner") {
                            GoatFeedbackBanner(
                                message = "Fleet telemetry is offline — showing last synced bot states.",
                                isWarning = true,
                            )
                        }
                    }
                    state.actionErrorMessage?.let { err ->
                        item(key = "error", contentType = "banner") { GoatFeedbackBanner(message = err, isDanger = true) }
                    } ?: state.statusBannerMessage?.let { msg ->
                        item(key = "banner", contentType = "banner") { GoatFeedbackBanner(message = msg) }
                    }
                    item(key = "summary", contentType = "summary") {
                        FleetSummaryMetricsCard(snapshot = snapshot)
                    }

                    val agents = state.filteredAgents
                    val routines = state.filteredRoutines
                    if (agents.isEmpty() && routines.isEmpty()) {
                        val hasActiveFilter = state.onlyMyAgents ||
                            state.statusFilter != FleetStatusFilterOption.ALL ||
                            state.searchQuery.trim().isNotEmpty()
                        item(key = "empty", contentType = "empty") {
                            GoatStateCard(
                                icon = Icons.Rounded.Memory,
                                headline = if (hasActiveFilter) {
                                    "No matching agents or schedules"
                                } else {
                                    "No agents or schedules configured"
                                },
                                detail = if (hasActiveFilter) {
                                    "Clear your search or \"Only my agents\" filter to inspect the full fleet."
                                } else {
                                    "Connect a host or create a scheduled bot routine to manage fleet runs here."
                                },
                                primaryLabel = if (hasActiveFilter) "Reset filters" else null,
                                onPrimaryClick = if (hasActiveFilter) viewModel::resetFilters else null,
                            )
                        }
                    } else {
                        if (agents.isNotEmpty()) {
                            item(key = "agents-header", contentType = "header") {
                                Text(
                                    text = "Active Bots",
                                    style = MaterialTheme.typography.titleMedium,
                                    color = colors.foregroundMuted,
                                    modifier = Modifier.semantics { heading() },
                                )
                            }
                            items(agents, key = { it.id }, contentType = { "agent" }) { agent ->
                                FleetAgentCard(
                                    agent = agent,
                                    isBusy = state.busyItemId != null,
                                    onTogglePause = { viewModel.requestAgentPauseToggle(agent.id) },
                                )
                            }
                        }
                        if (routines.isNotEmpty()) {
                            item(key = "routines-header", contentType = "header") {
                                Text(
                                    text = "Scheduled Runs",
                                    style = MaterialTheme.typography.titleMedium,
                                    color = colors.foregroundMuted,
                                    modifier = Modifier
                                        .padding(top = 4.dp)
                                        .semantics { heading() },
                                )
                            }
                            items(routines, key = { it.id }, contentType = { "routine" }) { routine ->
                                FleetRoutineCard(
                                    routine = routine,
                                    isBusy = state.busyItemId != null,
                                    onTogglePause = { viewModel.toggleRoutinePaused(routine.id) },
                                    onTriggerNow = { viewModel.requestTriggerRoutineNowConfirmation(routine.id) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

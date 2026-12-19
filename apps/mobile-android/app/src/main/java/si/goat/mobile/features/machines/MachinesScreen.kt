package si.goat.mobile.features.machines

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
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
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
fun MachinesScreen(
    service: MachinesService,
    onNavigateBack: (() -> Unit)? = null,
    onPairNewMachine: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val viewModel = rememberM4CRetainedViewModel(
        storeKey = "m4c:machines",
        serviceKey = service,
    ) { scope ->
        MachinesViewModel(service = service, scope = scope)
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is MachinesLoadState.Idle) {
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
                    onClick = viewModel::confirmForgetMachine,
                    enabled = state.busyHostId == null,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(pending.confirmButtonTitle, color = colors.danger)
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
                text = "Machines & Connections",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            if (onPairNewMachine != null) {
                IconButton(onClick = onPairNewMachine, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Add, contentDescription = "Pair machine", tint = colors.foreground)
                }
            }
            IconButton(onClick = { viewModel.load() }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh machines", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val load = state.loadState) {
            is MachinesLoadState.Idle, is MachinesLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Computer,
                    headline = "Checking host routes & latencies",
                    detail = "Probing Direct LAN, Tailscale, and Pen Relay endpoints.",
                    isLoading = true,
                )
            }
            is MachinesLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load machines",
                    detail = load.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.load() },
                )
            }
            is MachinesLoadState.Loaded -> {
                val snapshot = load.snapshot
                Column(
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GoatSearchField(
                        query = state.searchQuery,
                        placeholder = "Search host name, IP, or route",
                        onQueryChange = viewModel::updateSearchQuery,
                    )
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        MachinesFilterOption.entries.forEach { option ->
                            val count = when (option) {
                                MachinesFilterOption.ALL -> snapshot.hosts.size
                                MachinesFilterOption.ONLINE -> snapshot.onlineCount
                                else -> null
                            }
                            GoatFilterPill(
                                label = option.label,
                                count = count,
                                selected = state.filter == option,
                                onClick = { viewModel.selectFilter(option) },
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
                                message = "Device offline — showing last known host routes.",
                                isWarning = true,
                            )
                        }
                    }
                    state.actionErrorMessage?.let { err ->
                        item(key = "error", contentType = "banner") { GoatFeedbackBanner(message = err, isDanger = true) }
                    } ?: state.statusBannerMessage?.let { msg ->
                        item(key = "banner", contentType = "banner") { GoatFeedbackBanner(message = msg) }
                    }

                    // PHIL-07: Data before lists — overview metrics appear above the machine list.
                    item(key = "overview", contentType = "overview") {
                        MachinesOverviewMetricsCard(snapshot = snapshot)
                    }

                    val hosts = state.filteredHosts
                    if (hosts.isEmpty()) {
                        item(key = "empty", contentType = "empty") {
                            GoatStateCard(
                                icon = Icons.Rounded.Computer,
                                headline = if (snapshot.hosts.isEmpty()) "No machines connected" else "No matching machines",
                                detail = if (snapshot.hosts.isEmpty()) {
                                    "Pair a host or re-add a recently forgotten machine to get started."
                                } else {
                                    "Clear the search query or route filter to view all paired machines."
                                },
                                primaryLabel = if (snapshot.hosts.isEmpty()) null else "Reset filters",
                                onPrimaryClick = if (snapshot.hosts.isEmpty()) null else viewModel::resetFilters,
                            )
                        }
                    } else {
                        items(hosts, key = { it.id }, contentType = { "machine" }) { host ->
                            MachineHostCard(
                                host = host,
                                isBusy = state.busyHostId != null,
                                onSelect = { viewModel.selectMachine(host.id) },
                                onSetHome = { viewModel.setHomeMachine(host.id) },
                                onReconnect = { viewModel.reconnectMachine(host.id) },
                                onForget = { viewModel.requestForgetConfirmation(host) },
                            )
                        }
                    }

                    if (snapshot.forgottenHosts.isNotEmpty()) {
                        item(key = "forgotten-header", contentType = "header") {
                            Text(
                                text = "Recently forgotten",
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foregroundMuted,
                                modifier = Modifier
                                    .padding(top = 6.dp)
                                    .semantics { heading() },
                            )
                        }
                        items(snapshot.forgottenHosts, key = { "forgotten-${it.id}" }, contentType = { "forgotten" }) { host ->
                            ForgottenMachineRowCard(
                                host = host,
                                isBusy = state.busyHostId != null,
                                onReAdd = { viewModel.reAddMachine(host.id) },
                            )
                        }
                    }
                }
            }
        }
    }
}

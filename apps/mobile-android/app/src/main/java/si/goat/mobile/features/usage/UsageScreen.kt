package si.goat.mobile.features.usage

import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.pullToRefresh
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.settings.rememberWithLiveFleetUsage
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore
import si.goat.mobile.features.usage.widget.buildWidgetSnapshot
import si.goat.mobile.features.usage.widget.buildWidgetTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

@Composable
fun UsageScreen(
    coreClient: GoatCoreClient,
    initialTabParam: String? = null,
    onNavigateBack: (() -> Unit)? = null,
    onOpenAccount: (
        accountKey: String,
        windowId: String?,
        windowKind: UsageLimitWindowKind?,
        environmentIds: Set<String>?,
    ) -> Unit = { _, _, _, _ -> },
    onOpenConnections: (() -> Unit)? = null,
    onOpenScanQr: ((environmentId: String) -> Unit)? = null,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    onNewThread: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val factory = remember(coreClient, initialTabParam) {
        UsageViewModel.Factory(
            coreClient = coreClient,
            initialTabParam = initialTabParam,
        )
    }
    val usageViewModel: UsageViewModel = viewModel(
        key = "usage:${initialTabParam.orEmpty()}",
        factory = factory,
    )
    val state by usageViewModel.uiState.collectAsStateWithLifecycle()
    val preferences by coreClient.preferences.collectAsStateWithLifecycle()

    LaunchedEffect(state.snapshot, preferences) {
        val snap = state.snapshot ?: return@LaunchedEffect
        runCatching {
            val nowMs = state.nowEpochMs.takeIf { it > 0L } ?: System.currentTimeMillis()
            val widgetSnapshot = buildWidgetSnapshot(
                environments = snap.environments,
                nowEpochMs = nowMs,
                deepLinkUrl = SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(),
                zoneId = state.zoneId,
                theme = buildWidgetTheme(preferences = preferences, context = context),
            )
            SubscriptionUsageWidgetStore.publishSnapshot(
                context = context,
                snapshot = widgetSnapshot,
                nowEpochMs = nowMs,
            )
        }
    }

    val openExternalUrl: (String) -> Unit = remember(context) {
        { rawUrl ->
            runCatching {
                val uri = Uri.parse(rawUrl)
                val scheme = uri.scheme?.lowercase()
                if (scheme == "https" || scheme == "http") {
                    val intent = Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    context.startActivity(intent)
                }
            }
        }
    }

    val lifecycle = LocalLifecycleOwner.current.lifecycle
    if (state.tab == UsageTab.FLEET) {
        LaunchedEffect(usageViewModel, lifecycle) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { usageViewModel.followFleetThreads() }
        }
    }

    UsageScreenContent(
        state = rememberWithLiveFleetUsage(state, coreClient),
        onNavigateBack = onNavigateBack,
        onSelectTab = usageViewModel::selectTab,
        onSelectRange = usageViewModel::selectRange,
        onSelectMetric = usageViewModel::selectMetric,
        onSelectChartOption = { option ->
            when (option.trim().lowercase()) {
                UsageLongRangeView.HEATMAP.id -> usageViewModel.selectLongRangeView(UsageLongRangeView.HEATMAP)
                UsageChartKind.LINE.id -> {
                    usageViewModel.selectChartKind(UsageChartKind.LINE)
                    if (heatmapRangeOf(state.range) != null) {
                        usageViewModel.selectLongRangeView(UsageLongRangeView.CHART)
                    }
                }
                UsageChartKind.BAR.id -> {
                    usageViewModel.selectChartKind(UsageChartKind.BAR)
                    if (heatmapRangeOf(state.range) != null) {
                        usageViewModel.selectLongRangeView(UsageLongRangeView.CHART)
                    }
                }
            }
        },
        onSelectColumn = usageViewModel::selectColumn,
        onSelectHeatmapDay = usageViewModel::selectHeatmapDay,
        onSelectAllEnvironments = usageViewModel::selectAllEnvironments,
        onSelectAllMachines = usageViewModel::selectAllMachines,
        onSelectMachineScope = usageViewModel::selectPeerMachine,
        onToggleEnvironment = usageViewModel::toggleEnvironment,
        onRefresh = usageViewModel::refresh,
        onRefreshFleet = {
            if (!state.isSummaryRefreshing) {
                usageViewModel.load(refresh = true)
            }
        },
        onEnableCursorKeychain = usageViewModel::enableCursorKeychain,
        onOpenExternalUrl = openExternalUrl,
        onOpenAccount = onOpenAccount,
        onOpenConnections = onOpenConnections,
        onOpenScanQr = onOpenScanQr,
        onOpenThread = onOpenThread,
        onNewThread = onNewThread,
        modifier = modifier,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UsageScreenContent(
    state: UsageScreenUiState,
    onNavigateBack: (() -> Unit)? = null,
    onSelectTab: (UsageTab) -> Unit = {},
    onSelectRange: (UsageRange) -> Unit = {},
    onSelectMetric: (UsageMetric) -> Unit = {},
    onSelectChartOption: (String) -> Unit = {},
    onSelectColumn: (String?) -> Unit = {},
    onSelectHeatmapDay: (String?) -> Unit = {},
    onSelectAllEnvironments: () -> Unit = {},
    onSelectAllMachines: () -> Unit = {},
    onSelectMachineScope: (nodeId: String, name: String) -> Unit = { _, _ -> },
    onToggleEnvironment: (String) -> Unit = {},
    onRefresh: () -> Unit = {},
    onRefreshFleet: () -> Unit = onRefresh,
    onEnableCursorKeychain: (String) -> Unit = {},
    onOpenExternalUrl: (String) -> Unit = {},
    onOpenAccount: (
        accountKey: String,
        windowId: String?,
        windowKind: UsageLimitWindowKind?,
        environmentIds: Set<String>?,
    ) -> Unit = { _, _, _, _ -> },
    onOpenConnections: (() -> Unit)? = null,
    onOpenScanQr: ((environmentId: String) -> Unit)? = null,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)? = null,
    onNewThread: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var filterMenuExpanded by remember { mutableStateOf(false) }
    var limitsScrollToTopNonce by remember { mutableIntStateOf(0) }

    val showFilterButton = state.tab != UsageTab.FLEET &&
        (state.environments.isNotEmpty() || state.selectedEnvironmentIds != null)
    val allSelected = state.allEnvironmentsSelected &&
        (state.scope == UsageScope.Connected || (state.tab == UsageTab.LIMITS && state.scope == UsageScope.Fleet))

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
                IconButton(
                    onClick = onNavigateBack,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = stringResource(R.string.action_back),
                        tint = colors.foreground,
                    )
                }
            }
            Text(
                text = stringResource(R.string.usage_title),
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            if (showFilterButton) {
                Box {
                    IconButton(
                        onClick = { filterMenuExpanded = true },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Icon(
                                imageVector = Icons.Rounded.FilterList,
                                contentDescription = stringResource(R.string.usage_filter_environments_a11y),
                                tint = colors.foreground,
                            )
                            if (!allSelected) {
                                Box(
                                    modifier = Modifier
                                        .align(Alignment.TopEnd)
                                        .offset(x = 3.dp, y = (-2).dp)
                                        .size(6.dp)
                                        .clip(CircleShape)
                                        .background(colors.foreground),
                                )
                            }
                        }
                    }
                    UsageEnvironmentFilterMenu(
                        expanded = filterMenuExpanded,
                        state = state,
                        allSelected = allSelected,
                        onDismiss = { filterMenuExpanded = false },
                        onSelectAllEnvironments = {
                            filterMenuExpanded = false
                            onSelectAllEnvironments()
                        },
                        onSelectAllMachines = {
                            filterMenuExpanded = false
                            onSelectAllMachines()
                        },
                        onToggleEnvironment = { envId ->
                            filterMenuExpanded = false
                            onToggleEnvironment(envId)
                        },
                        onSelectPeer = { nodeId, name ->
                            filterMenuExpanded = false
                            onSelectMachineScope(nodeId, name)
                        },
                    )
                }
            }
        }

        Box(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 20.dp, vertical = 10.dp),
        ) {
            val fleetLabel = stringResource(R.string.fleet_title)
            val remainingLabel = stringResource(R.string.usage_tab_remaining)
            val usageLabel = stringResource(R.string.usage_tab_tokens_and_cost)
            UsageSegmentedControl(
                options = state.availableTabs,
                selected = state.tab,
                labelOf = { tab ->
                    when (tab) {
                        UsageTab.FLEET -> fleetLabel
                        UsageTab.LIMITS -> remainingLabel
                        UsageTab.USAGE -> usageLabel
                    }
                },
                onSelect = { tab ->
                    if (tab == state.tab && tab == UsageTab.LIMITS) {
                        limitsScrollToTopNonce += 1
                    } else {
                        onSelectTab(tab)
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            )
        }

        when (state.tab) {
            UsageTab.FLEET -> {
                val fleetPullState = rememberPullToRefreshState()
                val fleetCanRefresh = !state.isNotAttached
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .pullToRefresh(
                            isRefreshing = state.isSummaryRefreshing,
                            state = fleetPullState,
                            enabled = fleetCanRefresh,
                            onRefresh = onRefreshFleet,
                        ),
                ) {
                    UsageFleetPane(
                        state = state,
                        onSelectPeerTokens = { nodeId, name ->
                            onSelectMachineScope(nodeId, name)
                            onSelectTab(UsageTab.USAGE)
                        },
                        onOpenThread = onOpenThread,
                        onOpenConnections = onOpenConnections,
                        onOpenScanQr = onOpenScanQr,
                        onNewThread = onNewThread,
                        modifier = Modifier.fillMaxSize(),
                    )
                    if (fleetCanRefresh) {
                        PullToRefreshDefaults.Indicator(
                            state = fleetPullState,
                            isRefreshing = state.isSummaryRefreshing,
                            modifier = Modifier.align(Alignment.TopCenter),
                        )
                    }
                }
            }

            UsageTab.LIMITS -> {
                val pullState = rememberPullToRefreshState()
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .pullToRefresh(
                            isRefreshing = state.isRefreshing,
                            state = pullState,
                            enabled = state.canPullToRefresh,
                            onRefresh = onRefresh,
                        ),
                ) {
                    UsageLimitsPane(
                        state = state,
                        onOpenAccount = { accountKey, windowId, windowKind ->
                            onOpenAccount(accountKey, windowId, windowKind, state.selectedEnvironmentIds)
                        },
                        onEnableCursorKeychain = onEnableCursorKeychain,
                        onOpenExternalUrl = onOpenExternalUrl,
                        onRetry = onRefresh,
                        scrollToTopNonce = limitsScrollToTopNonce,
                        modifier = Modifier.fillMaxSize(),
                    )
                    if (state.canPullToRefresh) {
                        PullToRefreshDefaults.Indicator(
                            state = pullState,
                            isRefreshing = state.isRefreshing,
                            modifier = Modifier.align(Alignment.TopCenter),
                        )
                    }
                }
            }

            UsageTab.USAGE -> {
                val pullState = rememberPullToRefreshState()
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .pullToRefresh(
                            isRefreshing = state.isRefreshing,
                            state = pullState,
                            enabled = state.canPullToRefresh,
                            onRefresh = onRefresh,
                        ),
                ) {
                    UsageTokensPane(
                        state = state,
                        onSelectRange = onSelectRange,
                        onSelectMetric = onSelectMetric,
                        onSelectChartOption = onSelectChartOption,
                        onSelectColumn = onSelectColumn,
                        onSelectHeatmapDay = onSelectHeatmapDay,
                        onSelectConnectedScope = onSelectAllEnvironments,
                        onSelectFleetScope = onSelectAllMachines,
                        onSelectMachineScope = onSelectMachineScope,
                        onRetry = onRefresh,
                        onEnableCursorKeychain = onEnableCursorKeychain,
                        onOpenExternalUrl = onOpenExternalUrl,
                        modifier = Modifier.fillMaxSize(),
                    )
                    if (state.canPullToRefresh) {
                        PullToRefreshDefaults.Indicator(
                            state = pullState,
                            isRefreshing = state.isRefreshing,
                            modifier = Modifier.align(Alignment.TopCenter),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun UsageEnvironmentFilterMenu(
    expanded: Boolean,
    state: UsageScreenUiState,
    allSelected: Boolean,
    onDismiss: () -> Unit,
    onSelectAllEnvironments: () -> Unit,
    onSelectAllMachines: () -> Unit,
    onToggleEnvironment: (String) -> Unit,
    onSelectPeer: (nodeId: String, name: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val peers = state.snapshot?.peers.orEmpty()
    val hasLedgerHost = state.environments.any { it.connected && it.canReadDiagnostics }
    val showAllMachines = state.tab == UsageTab.USAGE && peers.isNotEmpty() && hasLedgerHost

    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        containerColor = colors.card,
    ) {
        DropdownMenuItem(
            text = {
                Text(
                    text = stringResource(R.string.settings_suite_scope_all_envs),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                )
            },
            trailingIcon = if (allSelected) {
                {
                    Icon(
                        imageVector = Icons.Rounded.Check,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
            } else {
                null
            },
            onClick = onSelectAllEnvironments,
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        )

        if (showAllMachines) {
            val fleetSelected = state.scope == UsageScope.Fleet
            DropdownMenuItem(
                text = {
                    Column {
                        Text(
                            text = stringResource(R.string.fleet_all_machines),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = stringResource(R.string.usage_filter_all_machines_desc),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                trailingIcon = if (fleetSelected) {
                    {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    null
                },
                onClick = onSelectAllMachines,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            )
        }

        for (env in state.environments) {
            val selected = allSelected ||
                (state.scope == UsageScope.Connected && state.selectedEnvironmentIds?.contains(env.environmentId) == true)
            DropdownMenuItem(
                text = {
                    Column {
                        Text(
                            text = env.label,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = UsageFormatting.usageEnvironmentStatus(env, state.isRefreshing).let { status ->
                                // An error is in the words of the computer.
                                if (env.errorMessage.isNullOrBlank()) tr(status) else tr.message(status)
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                trailingIcon = if (selected) {
                    {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    null
                },
                onClick = { onToggleEnvironment(env.environmentId) },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            )
        }

        for (peer in peers) {
            val peerSelected = (state.scope as? UsageScope.Machine)?.nodeId == peer.nodeId ||
                (allSelected && state.tab == UsageTab.LIMITS)
            DropdownMenuItem(
                text = {
                    Column {
                        Text(
                            text = peer.name,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        if (!peer.online) {
                            Text(
                                text = stringResource(R.string.common_offline),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                },
                trailingIcon = if (peerSelected) {
                    {
                        Icon(
                            imageVector = Icons.Rounded.Check,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    null
                },
                onClick = { onSelectPeer(peer.nodeId, peer.name) },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            )
        }
    }
}

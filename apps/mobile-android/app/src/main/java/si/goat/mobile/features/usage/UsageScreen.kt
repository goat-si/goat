package si.goat.mobile.features.usage

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.ui.components.GoatHapticEngine
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.components.LocalGoatHaptics
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Native Android Usage Tokens & Cost screen (`PHIL-07` Data Before Lists).
 *
 * Section order:
 * 1. Range selector (`7d` / `30d` / `All`) + single-line fleet status bar (always shown)
 * 2. Overview metric tiles with tabular numerals (`tnum`)
 * 3. Monochrome interactive daily tokens bar chart
 * 4. Model breakdown
 * 5. `By machine` list AT THE VERY BOTTOM
 */
@Composable
fun UsageScreen(
    repository: UsageLedgerRepository,
    onNavigateBack: (() -> Unit)? = null,
    initialRange: UsageRange = UsageRange.DAYS_7,
    haptics: GoatHapticEngine = LocalGoatHaptics.current,
    modifier: Modifier = Modifier,
) {
    val factory = remember(repository, initialRange) {
        UsageViewModel.Factory(repository = repository, initialRange = initialRange)
    }
    val usageViewModel: UsageViewModel = viewModel(factory = factory)
    UsageScreen(
        viewModel = usageViewModel,
        onNavigateBack = onNavigateBack,
        haptics = haptics,
        modifier = modifier,
    )
}

@Composable
fun UsageScreen(
    viewModel: UsageViewModel,
    onNavigateBack: (() -> Unit)? = null,
    haptics: GoatHapticEngine = LocalGoatHaptics.current,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val currentHaptics by rememberUpdatedState(haptics)
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is UsageLoadState.Idle) {
            viewModel.load()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        // Fixed pinned native header (DESIGN.md §10.2 Wave 3F Mobile Navigation Unification)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onNavigateBack != null) {
                IconButton(
                    onClick = {
                        currentHaptics.lightTap()
                        onNavigateBack()
                    },
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = "Back",
                        tint = colors.foreground,
                    )
                }
            }
            Text(
                text = "Usage",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            IconButton(
                onClick = {
                    currentHaptics.lightTap()
                    viewModel.refresh()
                },
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Refresh,
                    contentDescription = "Refresh usage",
                    tint = colors.foreground,
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        val snapshot = state.currentSnapshot
        val sections = state.renderedSections

        LazyColumn(
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
            modifier = Modifier.fillMaxSize(),
        ) {
            // 1. Range selector + single-line fleet status bar (always shown, incl. empty ledger)
            if (UsageSectionKind.RANGE_AND_FLEET_STATUS in sections) {
                item(key = "usage-range-and-fleet") {
                    UsageRangeAndFleetSection(
                        selectedRange = state.selectedRange,
                        fleetStatus = state.fleetStatus,
                        isRefreshing = state.isRefreshing,
                        activeMachineFilterLabel = state.activeMachineFilterLabel,
                        onSelectRange = viewModel::selectRange,
                        onClearMachineFilter = { viewModel.selectMachineFilter(null) },
                        haptics = currentHaptics,
                    )
                }
            }

            // Inline error banner when valid same-scope data remains visible (zero nested borders)
            val loadState = state.loadState
            if (loadState is UsageLoadState.Failed && snapshot != null) {
                item(key = "usage-error-banner") {
                    UsageInlineErrorBanner(
                        message = loadState.message,
                        onRetry = {
                            currentHaptics.mediumImpact()
                            viewModel.refresh()
                        },
                    )
                }
            }

            when {
                loadState is UsageLoadState.Idle || loadState is UsageLoadState.Loading -> {
                    item(key = "usage-loading") {
                        GoatStateCard(
                            icon = Icons.Rounded.BarChart,
                            headline = "Loading usage ledger",
                            detail = "Aggregating token counts and API cost estimates across connected machines.",
                            isLoading = true,
                        )
                    }
                }

                loadState is UsageLoadState.Failed && snapshot == null -> {
                    item(key = "usage-failed") {
                        GoatStateCard(
                            icon = Icons.Rounded.Warning,
                            headline = "Could not load usage telemetry",
                            detail = loadState.message,
                            primaryLabel = "Retry",
                            onPrimaryClick = {
                                currentHaptics.mediumImpact()
                                viewModel.refresh()
                            },
                        )
                    }
                }

                snapshot != null && snapshot.isEmptyLedger -> {
                    item(key = "usage-empty-ledger") {
                        UsageEmptyLedgerCard(
                            range = state.selectedRange,
                            onRefresh = {
                                currentHaptics.mediumImpact()
                                viewModel.refresh()
                            },
                        )
                    }
                }

                snapshot != null -> {
                    // 2. Overview metric tiles with tabular numerals (tnum)
                    if (UsageSectionKind.OVERVIEW_METRICS in sections) {
                        item(key = "usage-overview-metrics") {
                            UsageOverviewMetricsSection(snapshot = snapshot)
                        }
                    }

                    // 3. Monochrome interactive daily tokens bar chart
                    if (UsageSectionKind.DAILY_TOKENS_CHART in sections) {
                        item(key = "usage-daily-tokens-chart") {
                            UsageDailyTokensChartSection(
                                buckets = snapshot.chartBuckets,
                                selectedBucket = state.selectedBucket,
                                onSelectDay = viewModel::selectDay,
                                haptics = currentHaptics,
                            )
                        }
                    }

                    // 4. Model breakdown
                    if (UsageSectionKind.MODEL_BREAKDOWN in sections) {
                        item(key = "usage-model-breakdown") {
                            UsageModelBreakdownSection(models = snapshot.sortedModels)
                        }
                    }
                }
            }

            // 5. PHIL-07: By machine list STRICTLY AT THE VERY BOTTOM
            if (snapshot != null && UsageSectionKind.BY_MACHINE in sections) {
                item(key = "usage-by-machine") {
                    UsageMachinesBreakdownSection(
                        machines = snapshot.machines,
                        selectedMachineId = state.selectedMachineId,
                        onSelectMachine = { nodeId, label ->
                            viewModel.selectMachineFilter(nodeId = nodeId, label = label)
                        },
                        haptics = currentHaptics,
                    )
                }
            }
        }
    }
}

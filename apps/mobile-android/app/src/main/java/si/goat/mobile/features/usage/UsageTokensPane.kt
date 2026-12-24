package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.transport.fleetMachines
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private const val CHATGPT_USAGE_URL = "https://chatgpt.com/#settings/Usage"

@Composable
fun UsageTokensPane(
    state: UsageScreenUiState,
    onSelectRange: (UsageRange) -> Unit,
    onSelectMetric: (UsageMetric) -> Unit,
    onSelectChartOption: (String) -> Unit,
    onSelectColumn: (String?) -> Unit,
    onSelectHeatmapDay: (String?) -> Unit,
    onSelectConnectedScope: () -> Unit,
    onSelectFleetScope: () -> Unit,
    onSelectMachineScope: (nodeId: String, name: String) -> Unit,
    onRetry: () -> Unit,
    onEnableCursorKeychain: (environmentId: String) -> Unit,
    onOpenExternalUrl: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val series = state.mergedSeries
    val showsLiveSnapshots = state.scope == UsageScope.Connected && series?.showsLiveThreadSnapshots == true
    val viaHostLabel = state.scopedLedger?.viaHostLabel
        ?: state.environments.firstOrNull { it.connected && it.canReadDiagnostics }?.label
    val scopeMachines = remember(state.snapshot?.peers, state.scopedLedger?.machines) {
        val seen = LinkedHashMap<String, String>()
        state.snapshot?.peers.orEmpty().forEach { seen.putIfAbsent(it.nodeId, it.name.ifBlank { it.nodeId }) }
        state.scopedLedger?.machines.orEmpty().forEach { seen.putIfAbsent(it.nodeId, it.name.ifBlank { it.nodeId }) }
        seen.entries.map { it.key to it.value }
    }
    val showScopePicker = state.scope != UsageScope.Connected || scopeMachines.isNotEmpty()
    val scopedNotice = remember(state.scope, state.isLoading, state.scopedLedger, state.scopedErrorMessage, viaHostLabel) {
        resolveUsageScopedNotice(state, viaHostLabel)
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item(key = "controls") {
            if (showsLiveSnapshots) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(tr("Live thread snapshots"), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    UsageSegmentedControl(
                        options = UsageMetric.entries,
                        selected = state.metric,
                        labelOf = { it.label },
                        onSelect = onSelectMetric,
                        compact = true,
                        modifier = Modifier.width(148.dp),
                    )
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    UsageSegmentedControl(
                        options = UsageRange.entries,
                        selected = state.range,
                        labelOf = { it.label },
                        accessibilityLabelOf = { it.accessibilityLabel },
                        onSelect = onSelectRange,
                        compact = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    UsageSegmentedControl(
                        options = UsageMetric.entries,
                        selected = state.metric,
                        labelOf = { it.label },
                        onSelect = onSelectMetric,
                        compact = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
        }

        if (showScopePicker) {
            item(key = "scope_picker") {
                UsageScopePickerRow(
                    scope = state.scope,
                    machines = scopeMachines,
                    viaHostLabel = viaHostLabel,
                    onSelectConnected = onSelectConnectedScope,
                    onSelectFleet = onSelectFleetScope,
                    onSelectMachine = onSelectMachineScope,
                )
            }
        }

        if (scopedNotice != null) {
            item(key = "scoped_notice") {
                UsageScopedNoticeCard(
                    notice = scopedNotice,
                    onRetry = if (scopedNotice.canRetry) onRetry else null,
                    onShowAllMachines = if (scopedNotice.canShowAllMachines) onSelectFleetScope else null,
                )
            }
        } else {
            when (state.tokensContentPhase) {
                UsageContentPhase.LOADING -> item(key = "loading") {
                    val msg = if (series?.showsLiveThreadSnapshots == true) tr("Reading threads…") else tr("Scanning provider transcripts…")
                    UsageCenteredMessage(message = msg)
                }
                UsageContentPhase.EMPTY_MESSAGE -> item(key = "empty") {
                    UsageCenteredMessage(message = state.tokensEmptyOrErrorMessage ?: tr("No usage recorded for this period."))
                }
                UsageContentPhase.ERROR_MESSAGE -> item(key = "error") {
                    UsageCenteredMessage(
                        message = state.tokensEmptyOrErrorMessage ?: tr("Could not load usage telemetry."),
                        actionLabel = stringResource(R.string.action_try_again),
                        onAction = onRetry,
                    )
                }
                UsageContentPhase.READY -> if (series == null) {
                    item(key = "ready_empty") { UsageCenteredMessage("No usage recorded for this period.") }
                } else {
                    if (series.chatGptAccounts.isNotEmpty()) {
                        item(key = "chatgpt_shared") {
                            ChatGptSharedUsageCard(series.chatGptAccounts) { onOpenExternalUrl(CHATGPT_USAGE_URL) }
                        }
                    }
                    if (series.duplicateTranscriptSources.isNotEmpty() || series.sourceMessages.isNotEmpty()) {
                        item(key = "source_notices") {
                            Column(Modifier.padding(horizontal = 4.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                if (series.duplicateTranscriptSources.isNotEmpty()) {
                                    Text(
                                        text = tr("Counted once across environments sharing a transcript directory: ${series.duplicateTranscriptSources.joinToString(", ")}"),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
                                    )
                                }
                                for (msg in series.sourceMessages) {
                                    Text(tr.message(msg), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                }
                            }
                        }
                    }
                    if (!series.showsLiveThreadSnapshots) {
                        item(key = "chart_card") {
                            val options = if (heatmapRangeOf(state.range) != null) listOf("Heatmap", "Line", "Bar") else listOf("Line", "Bar")
                            UsageChartCard(
                                series = series,
                                range = state.range,
                                metric = state.metric,
                                chartKind = state.chartKind,
                                showHeatmap = state.showHeatmap,
                                chartOptions = options,
                                selectedColumnKey = state.selectedColumnKey,
                                selectedHeatmapDay = state.selectedHeatmapDay,
                                onSelectChartOption = onSelectChartOption,
                                onSelectColumn = onSelectColumn,
                                onSelectHeatmapDay = onSelectHeatmapDay,
                            )
                        }
                    }
                    if (series.providers.isNotEmpty() || series.cursorKeychainEnvs.isNotEmpty()) {
                        item(key = "providers") {
                            ProvidersBreakdownSection(
                                series = series,
                                metric = state.metric,
                                showCursorEnvLabel = series.cursorKeychainEnvs.size > 1 || state.environments.size > 1,
                                enablingCursorEnvId = state.enablingCursorEnvId,
                                onEnableCursorKeychain = onEnableCursorKeychain,
                            )
                        }
                    }
                    item(key = "totals") { TotalsGridSection(series) }
                    if (series.costUsd > 0.0) {
                        item(key = "cost") { CostBreakdownSection(series) }
                    }
                    if (series.models.isNotEmpty()) {
                        item(key = "models") { ModelsBreakdownSection(series, state.metric) }
                    }
                    val fleetMachines = state.scopedLedger?.machines.orEmpty()
                    if (state.scope is UsageScope.Fleet && fleetMachines.isNotEmpty()) {
                        item(key = "by_machine") {
                            MachinesBreakdownSection(
                                machines = fleetMachines,
                                omittedMachines = state.scopedLedger?.omittedMachines ?: 0,
                                metric = state.metric,
                                onSelectMachine = onSelectMachineScope,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ChatGptSharedUsageCard(accounts: List<String>, onManageUsage: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageInsetCard {
        Column(modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Text(tr("ChatGPT shared usage"), style = MaterialTheme.typography.titleMedium, color = colors.foreground, modifier = Modifier.weight(1f))
                TextButton(onClick = onManageUsage, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text(tr("Manage usage"), style = MaterialTheme.typography.labelLarge, color = colors.link)
                }
            }
            Text(
                text = tr("${accounts.joinToString(", ")}. Open ChatGPT with the account you connected."),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(end = 8.dp),
            )
        }
    }
}

@Composable
private fun ProvidersBreakdownSection(
    series: MergedUsageSeries,
    metric: UsageMetric,
    showCursorEnvLabel: Boolean,
    enablingCursorEnvId: String?,
    onEnableCursorKeychain: (environmentId: String) -> Unit,
) {
    val colors = GoatTheme.colors
    val insertAt = (maxOf(
        series.providers.indexOfFirst { it.provider == UsageProviderKind.CODEX },
        series.providers.indexOfFirst { it.provider == UsageProviderKind.CLAUDE },
    ) + 1).coerceIn(0, series.providers.size)
    val rows: List<Any> = buildList {
        addAll(series.providers.take(insertAt))
        addAll(series.cursorKeychainEnvs)
        addAll(series.providers.drop(insertAt))
    }

    UsageTitledCard(stringResource(R.string.settings_suite_providers)) {
        rows.forEachIndexed { index, row ->
            if (index > 0) HorizontalDivider(color = colors.divider)
            when (row) {
                is UsageProviderSlice -> ProviderRow(series, row, metric)
                is UsageEnvironmentSummary -> CursorEnableRow(
                    env = row,
                    showEnvLabel = showCursorEnvLabel,
                    isEnabling = enablingCursorEnvId == row.environmentId,
                    onEnable = { onEnableCursorKeychain(row.environmentId) },
                )
            }
        }
    }
}

@Composable
private fun ProviderRow(series: MergedUsageSeries, slice: UsageProviderSlice, metric: UsageMetric) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val ink = usageProviderInk(slice.provider, colors)
    val share = if (metric == UsageMetric.COST) {
        if (series.costUsd > 0.0) (slice.costUsd / series.costUsd).coerceIn(0.0, 1.0) else 0.0
    } else {
        if (series.totalTokens > 0L) (slice.totalTokens.toDouble() / series.totalTokens.toDouble()).coerceIn(0.0, 1.0) else 0.0
    }
    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Row(modifier = Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                UsageColorDot(ink, size = 10.dp)
                Text(slice.provider.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text(
                text = if (metric == UsageMetric.COST) UsageFormatting.formatUsd(slice.costUsd) else UsageFormatting.formatTokens(slice.totalTokens),
                style = MaterialTheme.typography.bodyLarge.tabular(),
                color = colors.foreground,
            )
        }
        Box(modifier = Modifier.fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)).background(colors.groupedCard)) {
            val fraction = share.toFloat().coerceIn(0f, 1f)
            if (fraction > 0f) {
                Box(modifier = Modifier.fillMaxWidth(fraction).fillMaxHeight().clip(RoundedCornerShape(2.dp)).background(ink))
            }
        }
        Text(
            text = if (metric == UsageMetric.COST) {
                tr("${UsageFormatting.formatPercent(share)} of cost · ${UsageFormatting.formatTokens(slice.totalTokens)} tokens")
            } else {
                tr("${UsageFormatting.formatPercent(share)} of tokens · ${UsageFormatting.formatUsd(slice.costUsd)}")
            },
            style = MaterialTheme.typography.bodySmall.tabular(),
            color = colors.foregroundMuted,
        )
    }
}

@Composable
private fun CursorEnableRow(env: UsageEnvironmentSummary, showEnvLabel: Boolean, isEnabling: Boolean, onEnable: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(modifier = Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            UsageColorDot(usageProviderInk(UsageProviderKind.CURSOR, colors), size = 10.dp)
            Text(if (showEnvLabel) "Cursor · ${env.label}" else "Cursor", style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        UsageTonalButton(label = if (isEnabling) tr("Enabling…") else tr("Enable"), onClick = onEnable, primary = true, enabled = !isEnabling)
    }
}

@Composable
private fun TotalsGridSection(series: MergedUsageSeries) {
    val tr = appCopy()
    val processedDetail = when {
        series.periodOnlyModel != null -> null
        series.showsLiveThreadSnapshots -> tr("Across ${UsageFormatting.formatCount(series.sessions)} ${if (series.sessions == 1) "thread" else "threads"}")
        series.usesHourlyColumns -> tr("${UsageFormatting.formatTokens(series.tokensPerActiveUnit)} per active hour")
        else -> tr("${UsageFormatting.formatTokens(series.tokensPerActiveUnit)} per active day")
    }
    val savingsDetail = UsageFormatting.formatRatio(series.cacheSavingsUsd, series.costUsd)?.let { tr("$it the raw cost") } ?: tr("vs full input rates")

    UsageTitledCard(tr("Totals")) {
        Row(Modifier.fillMaxWidth()) {
            TotalsMetricCell(tr("Processed tokens"), UsageFormatting.formatTokens(series.totalTokens), processedDetail, Modifier.weight(1f))
            TotalsMetricCell(stringResource(R.string.usage_cache_savings), UsageFormatting.formatUsd(series.cacheSavingsUsd), savingsDetail, Modifier.weight(1f))
        }
        Row(Modifier.fillMaxWidth()) {
            TotalsMetricCell(stringResource(R.string.usage_cached_input), UsageFormatting.formatTokens(series.cachedInputTokens), tr("${UsageFormatting.formatPercent(series.cachedInputShare)} of observed input"), Modifier.weight(1f))
            TotalsMetricCell(tr("Uncached input"), UsageFormatting.formatTokens(series.uncachedInputTokens), tr("${UsageFormatting.formatTokens(series.cacheWriteTokens)} cache writes"), Modifier.weight(1f))
        }
        Row(Modifier.fillMaxWidth()) {
            TotalsMetricCell(tr("Output"), UsageFormatting.formatTokens(series.outputTokens), tr("incl. ${UsageFormatting.formatTokens(series.reasoningTokens)} reasoning"), Modifier.weight(1f))
            TotalsMetricCell(tr("Unpriced"), UsageFormatting.formatPercent(series.unpricedShare), tr("of records, excluded from cost"), Modifier.weight(1f))
        }
    }
}

@Composable
private fun TotalsMetricCell(label: String, value: String, detail: String?, modifier: Modifier = Modifier) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(modifier = modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(tr.phrase(label), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        Text(value, style = MaterialTheme.typography.titleLarge.tabular(), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (detail != null) Text(detail, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundTertiary)
    }
}

private data class CostMixSegment(val label: String, val value: Double, val color: Color)

@Composable
private fun CostBreakdownSection(series: MergedUsageSeries) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val byType = listOf(
        CostMixSegment(tr("Input"), series.categoryCost.inputUsd, colors.foregroundMuted),
        CostMixSegment(tr("Cache read"), series.categoryCost.cacheReadUsd, colors.border),
        CostMixSegment(tr("Cache write"), series.categoryCost.cacheWriteUsd, colors.foregroundTertiary),
        CostMixSegment(tr("Output"), series.categoryCost.outputUsd, colors.foreground),
        CostMixSegment(tr("Other"), series.categoryCost.unsplitUsd(series.costUsd).takeIf { it >= 0.005 } ?: 0.0, colors.focus),
    ).filter { it.value > 0.0 }
    val bySpeed = if (series.speedCost.premiumUsd > 0.0) {
        listOf(
            CostMixSegment(tr("Standard"), series.speedCost.resolvedStandardUsd(series.costUsd), colors.border),
            CostMixSegment(tr("Fast"), series.speedCost.fastUsd, colors.attention),
            CostMixSegment(tr("Ultrafast"), series.speedCost.ultrafastUsd, colors.danger),
        ).filter { it.value > 0.0 }
    } else {
        emptyList()
    }
    if (byType.isEmpty() && bySpeed.isEmpty()) return

    UsageTitledCard(tr("Cost")) {
        if (byType.isNotEmpty()) CostShareBar(tr("By type"), byType, null)
        if (bySpeed.isNotEmpty()) {
            if (byType.isNotEmpty()) HorizontalDivider(color = colors.divider)
            CostShareBar(tr("By speed"), bySpeed, tr("${UsageFormatting.formatUsd(series.speedCost.premiumUsd)} premium"))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CostShareBar(label: String, segments: List<CostMixSegment>, aside: String?) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(tr.phrase(label), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (aside != null) Text(aside, style = MaterialTheme.typography.bodyMedium.tabular(), color = colors.foregroundMuted)
        }
        Row(modifier = Modifier.fillMaxWidth().height(8.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            for (seg in segments) {
                Box(modifier = Modifier.weight(seg.value.toFloat().coerceAtLeast(0.0001f)).fillMaxHeight().clip(RoundedCornerShape(3.dp)).background(seg.color))
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (seg in segments) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(modifier = Modifier.size(8.dp).clip(RoundedCornerShape(2.dp)).background(seg.color))
                    Text(tr.phrase(seg.label), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    Text(UsageFormatting.formatUsd(seg.value), style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foreground)
                }
            }
        }
    }
}

@Composable
private fun ModelsBreakdownSection(series: MergedUsageSeries, metric: UsageMetric) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    UsageTitledCard(tr("By model")) {
        series.models.forEachIndexed { index, model ->
            if (index > 0) HorizontalDivider(color = colors.divider)
            ModelBreakdownRow(series, model, metric)
        }
    }
}

@Composable
private fun ModelBreakdownRow(series: MergedUsageSeries, model: UsageModelSummary, metric: UsageMetric) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val tokenShare = if (series.totalTokens > 0L) (model.totalTokens.toDouble() / series.totalTokens.toDouble()).coerceIn(0.0, 1.0) else 0.0
    val costShare = if (series.costUsd > 0.0 && model.costUsd != null) (model.costUsd / series.costUsd).coerceIn(0.0, 1.0) else 0.0
    val subtitle = when (metric) {
        UsageMetric.TOKENS -> if (model.costUsd == null) {
            tr("${UsageFormatting.formatPercent(tokenShare)} of tokens · no known rates")
        } else {
            tr("${UsageFormatting.formatPercent(tokenShare)} of tokens · ${UsageFormatting.formatUsd(model.costUsd)}")
        }
        UsageMetric.COST -> if (model.costUsd == null) {
            tr("no known rates · ${UsageFormatting.formatTokens(model.totalTokens)} tokens")
        } else {
            tr("${UsageFormatting.formatPercent(costShare)} of cost · ${UsageFormatting.formatTokens(model.totalTokens)} tokens")
        }
    }
    val primary = when (metric) {
        UsageMetric.TOKENS -> UsageFormatting.formatTokens(model.totalTokens)
        UsageMetric.COST -> if (model.costUsd == null) tr("Unpriced") else UsageFormatting.formatUsd(model.costUsd)
    }

    Row(modifier = Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        UsageColorDot(usageProviderInk(model.provider, colors), size = 10.dp)
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(model.displayName, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(subtitle, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
        }
        Text(primary, style = MaterialTheme.typography.bodyLarge.tabular(), color = colors.foreground)
    }
}

@Composable
private fun MachinesBreakdownSection(
    machines: List<UsageMachineLedgerReport>,
    omittedMachines: Int,
    metric: UsageMetric,
    onSelectMachine: (nodeId: String, name: String) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        UsageTitledCard(tr("By machine")) {
            machines.forEachIndexed { index, machine ->
                if (index > 0) HorizontalDivider(color = colors.divider)
                val displayName = machine.name.ifBlank { machine.nodeId }
                val isReporting = machine.status == UsageMachineLedgerStatus.REPORTING
                val subtitle = when (machine.status) {
                    UsageMachineLedgerStatus.UNSUPPORTED -> tr("Runs an older build that doesn't share its usage")
                    UsageMachineLedgerStatus.UNREACHABLE -> tr("Didn't answer: it may be offline or asleep")
                    UsageMachineLedgerStatus.REPORTING -> if (metric == UsageMetric.TOKENS) {
                        UsageFormatting.formatUsd(machine.costUsd ?: 0.0)
                    } else {
                        "${UsageFormatting.formatTokens(machine.totalTokens ?: 0L)} tokens"
                    }
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = tr("Show usage of: $displayName") }
                        .clickable(role = Role.Button) { onSelectMachine(machine.nodeId, displayName) }
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(displayName, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(subtitle, style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foregroundMuted)
                    }
                    if (isReporting) {
                        Text(
                            text = if (metric == UsageMetric.TOKENS) UsageFormatting.formatTokens(machine.totalTokens ?: 0L) else UsageFormatting.formatUsd(machine.costUsd ?: 0.0),
                            style = MaterialTheme.typography.bodyLarge.tabular(),
                            color = colors.foreground,
                        )
                    }
                    Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(18.dp))
                }
            }
        }
        if (omittedMachines > 0) {
            Text(
                text = UsageFormatting.omittedMachinesNotice(omittedMachines),
                style = MaterialTheme.typography.bodySmall.tabular(),
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 4.dp),
            )
        }
    }
}

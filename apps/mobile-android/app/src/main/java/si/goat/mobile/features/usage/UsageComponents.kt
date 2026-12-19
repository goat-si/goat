package si.goat.mobile.features.usage

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.components.GoatHapticEngine
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.components.LocalGoatHaptics
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val ChartPlotHeight = 168.dp
private val ChartInspectionHeaderHeight = 52.dp
private val ChartBarVisualWidth = 20.dp

/**
 * Pure color resolution for a `By machine` row (PHIL-01, PHIL-03):
 * selected rows use a single full-bodied monochrome ink fill (`primary` / `onPrimary`),
 * guaranteeing >= 3.0:1 control contrast against `card` and >= 4.5:1 text contrast across
 * all 12 curated Light & Dark palettes without adding checkmarks or borders.
 */
@Immutable
data class UsageMachineRowColors(
    val container: Color,
    val content: Color,
    val secondaryContent: Color,
    val warningTint: Color,
)

fun usageMachineRowColors(
    selected: Boolean,
    colors: GoatColorTokens,
): UsageMachineRowColors = if (selected) {
    UsageMachineRowColors(
        container = colors.primary,
        content = colors.onPrimary,
        secondaryContent = colors.onPrimary,
        warningTint = colors.onPrimary,
    )
} else {
    UsageMachineRowColors(
        container = Color.Transparent,
        content = colors.foreground,
        secondaryContent = colors.foregroundMuted,
        warningTint = colors.warning,
    )
}

/**
 * Section 1 (PHIL-07): Monochrome range selector (`7d` / `30d` / `All`) + single-line fleet
 * status bar. Always visible, including on empty ledgers.
 */
@Composable
fun UsageRangeAndFleetSection(
    selectedRange: UsageRange,
    fleetStatus: UsageFleetStatus,
    isRefreshing: Boolean,
    activeMachineFilterLabel: String?,
    onSelectRange: (UsageRange) -> Unit,
    onClearMachineFilter: () -> Unit,
    modifier: Modifier = Modifier,
    haptics: GoatHapticEngine = LocalGoatHaptics.current,
) {
    val currentHaptics by rememberUpdatedState(haptics)
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        UsageRangeSelector(
            selectedRange = selectedRange,
            onSelectRange = { next ->
                currentHaptics.selection()
                onSelectRange(next)
            },
        )
        UsageFleetStatusBar(
            fleetStatus = fleetStatus,
            isRefreshing = isRefreshing,
        )
        if (activeMachineFilterLabel != null) {
            UsageActiveMachineFilterRow(
                machineLabel = activeMachineFilterLabel,
                onClear = {
                    currentHaptics.lightTap()
                    onClearMachineFilter()
                },
            )
        }
    }
}

/**
 * Recessed concentric segmented selector (`14dp` outer / `4dp` inset / `10dp` active pill,
 * INV-05, PHIL-01/03) with >= 48dp touch targets and zero nested borders.
 */
@Composable
fun UsageRangeSelector(
    selectedRange: UsageRange,
    onSelectRange: (UsageRange) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(colors.groupedCard)
            .padding(4.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        UsageRange.entries.forEach { range ->
            val isSelected = range == selectedRange
            val containerColor = if (isSelected) colors.primary else Color.Transparent
            val contentColor = if (isSelected) colors.onPrimary else colors.foregroundMuted

            Box(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(10.dp))
                    .background(containerColor)
                    .semantics {
                        contentDescription = range.accessibilityLabel
                        stateDescription = if (isSelected) "Selected" else "Not selected"
                    }
                    .selectable(
                        selected = isSelected,
                        role = Role.Tab,
                        onClick = { onSelectRange(range) },
                    ),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = range.label,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                    ),
                    color = contentColor,
                    maxLines = 1,
                )
            }
        }
    }
}

/**
 * Single-line fleet telemetry status bar resting directly on the canvas (zero bordered chrome).
 * Keeps full horizontal width so the fleet summary is never squeezed by filter chips.
 */
@Composable
fun UsageFleetStatusBar(
    fleetStatus: UsageFleetStatus,
    isRefreshing: Boolean,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val summary = fleetStatus.summaryLine()
    val dotColor = when {
        fleetStatus.hasDegradedMachines -> colors.warning
        fleetStatus.reportingCount > 0 -> colors.statusOnline
        else -> colors.foregroundTertiary
    }

    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "Fleet status: $summary"
                liveRegion = LiveRegionMode.Polite
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(
            modifier = Modifier
                .size(8.dp)
                .clip(CircleShape)
                .background(dotColor),
        )
        Text(
            text = summary,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFeatureSettings = GoatTokens.TabularFontFeature,
            ),
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (isRefreshing) {
            CircularProgressIndicator(
                color = colors.foregroundMuted,
                strokeWidth = 1.75.dp,
                modifier = Modifier.size(14.dp),
            )
        }
    }
}

/**
 * Dedicated reset row shown whenever a machine filter is active (even if the filtered ledger
 * is empty or fails to load), guaranteeing the user can always return to all machines.
 */
@Composable
private fun UsageActiveMachineFilterRow(
    machineLabel: String,
    onClear: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(colors.groupedCard)
            .padding(start = 12.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = "Machine: $machineLabel",
            style = MaterialTheme.typography.bodySmall.copy(fontWeight = FontWeight.Medium),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        TextButton(
            onClick = onClear,
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { contentDescription = "Show all machines" },
        ) {
            Text(
                text = "Show all",
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
                maxLines = 1,
            )
        }
    }
}

/**
 * Inline danger banner with a borderless retry action so there are zero nested borders
 * (PHIL-01 / INV-03).
 */
@Composable
fun UsageInlineErrorBanner(
    message: String,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.dangerSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                onClick = onRetry,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = "Retry",
                    style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.danger,
                )
            }
        }
    }
}

/**
 * Section 2 (PHIL-07): Overview metric tiles in a single bordered container separated only by
 * hairline dividers (zero nested bordered boxes) with tabular numerals (`tnum`) and >= 12sp floor.
 */
@Composable
fun UsageOverviewMetricsSection(
    snapshot: UsageLedgerSnapshot,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val sessionsLabel = if (snapshot.activeSessions == 1) {
        "1 session"
    } else {
        "${UsageFormatting.formatCount(snapshot.activeSessions)} sessions"
    }
    val avgPerDayDetail = if (snapshot.activeDayCount > 0) {
        "${UsageFormatting.formatTokens(snapshot.averageTokensPerActiveDay)}/active day"
    } else {
        sessionsLabel
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(modifier = Modifier.fillMaxWidth()) {
                UsageMetricTile(
                    label = "Processed tokens",
                    value = UsageFormatting.formatTokens(snapshot.totalTokens),
                    detail = avgPerDayDetail,
                    modifier = Modifier.weight(1f),
                )
                UsageMetricTile(
                    label = "Est. cost",
                    value = UsageFormatting.formatUsd(snapshot.costUsd),
                    detail = sessionsLabel,
                    modifier = Modifier.weight(1f),
                )
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Row(modifier = Modifier.fillMaxWidth()) {
                UsageMetricTile(
                    label = "Cached input",
                    value = UsageFormatting.formatTokens(snapshot.cachedInputTokens),
                    detail = "${UsageFormatting.formatPercent(snapshot.cachedInputRatio)} of tokens",
                    modifier = Modifier.weight(1f),
                )
                UsageMetricTile(
                    label = "Cache savings",
                    value = UsageFormatting.formatUsd(snapshot.cacheSavingsUsd),
                    detail = "vs uncached rates",
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

@Composable
private fun UsageMetricTile(
    label: String,
    value: String,
    detail: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .padding(horizontal = 16.dp, vertical = 14.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = "$label: $value, $detail"
            },
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = value,
            style = MaterialTheme.typography.headlineSmall.copy(
                fontFeatureSettings = GoatTokens.TabularFontFeature,
            ),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = detail,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFeatureSettings = GoatTokens.TabularFontFeature,
            ),
            color = colors.foregroundTertiary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Section 3 (PHIL-07, PHIL-03, PHIL-04): Monochrome interactive daily tokens bar chart.
 *
 * Uses bounded period aggregation ([UsageChartMath.aggregateBuckets], max 31 columns) so long
 * histories never collapse, gives every bar slot a guaranteed `48dp` x `168dp` touch target
 * inside a horizontally scrollable track, reserves fixed inspection header height (zero vertical
 * layout shift), keeps all axis labels >= 12sp, and uses zero nested bordered boxes.
 */
@Composable
fun UsageDailyTokensChartSection(
    buckets: List<UsageDailyBucket>,
    selectedBucket: UsageDailyBucket?,
    onSelectDay: (String?) -> Unit,
    modifier: Modifier = Modifier,
    haptics: GoatHapticEngine = LocalGoatHaptics.current,
) {
    val colors = GoatTheme.colors
    val currentHaptics by rememberUpdatedState(haptics)
    val aggregated = UsageChartMath.aggregateBuckets(buckets)
    val isGroupedPeriods = aggregated.size < buckets.size || aggregated.any { it.dayIso.contains("..") }
    val peak = aggregated.maxOfOrNull { it.totalTokens } ?: 0L
    val scaleMax = UsageChartMath.niceScaleMax(peak)
    val scrollState = rememberScrollState()

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = if (isGroupedPeriods) "Tokens by period" else "Daily tokens",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                // Fixed-height inspection header guarantees zero vertical plot jump (PHIL-04).
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(ChartInspectionHeaderHeight),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (selectedBucket != null) {
                        Row(
                            modifier = Modifier
                                .fillMaxSize()
                                .clip(RoundedCornerShape(10.dp))
                                .background(colors.groupedCard)
                                .padding(start = 12.dp, end = 4.dp)
                                .semantics {
                                    liveRegion = LiveRegionMode.Polite
                                },
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = selectedBucket.label,
                                    style = MaterialTheme.typography.labelMedium,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                Text(
                                    text = "${UsageFormatting.formatTokens(selectedBucket.totalTokens)} tokens · " +
                                        UsageFormatting.formatUsd(selectedBucket.costUsd),
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                                    ),
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            IconButton(
                                onClick = {
                                    currentHaptics.lightTap()
                                    onSelectDay(null)
                                },
                                modifier = Modifier.size(GoatTokens.MinTouchTarget),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Close,
                                    contentDescription = "Clear selected day",
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
                    } else {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = "Tap a bar to inspect",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                            Text(
                                text = if (isGroupedPeriods) {
                                    "Peak ${UsageFormatting.formatTokens(peak)} / period"
                                } else {
                                    "Peak ${UsageFormatting.formatTokens(peak)}"
                                },
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }

                if (aggregated.isEmpty() || scaleMax <= 0L) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(ChartPlotHeight),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "No daily activity in this window.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                } else {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(ChartPlotHeight + 24.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        // Y-axis ticks aligned strictly to the plot height above X-axis labels
                        Column(
                            modifier = Modifier
                                .width(52.dp)
                                .height(ChartPlotHeight),
                            verticalArrangement = Arrangement.SpaceBetween,
                            horizontalAlignment = Alignment.End,
                        ) {
                            Text(
                                text = UsageFormatting.formatTokens(scaleMax),
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontSize = 12.sp,
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                textAlign = TextAlign.End,
                            )
                            Text(
                                text = UsageFormatting.formatTokens(scaleMax / 2L),
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontSize = 12.sp,
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                textAlign = TextAlign.End,
                            )
                            Text(
                                text = "0",
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontSize = 12.sp,
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                textAlign = TextAlign.End,
                            )
                        }

                        // Horizontally scrollable plot with guaranteed 48dp touch slots per column
                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxHeight(),
                        ) {
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(ChartPlotHeight),
                                verticalArrangement = Arrangement.SpaceBetween,
                            ) {
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                            }

                            Row(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .horizontalScroll(scrollState),
                                verticalAlignment = Alignment.Bottom,
                            ) {
                                aggregated.forEach { bucket ->
                                    val isSelected = selectedBucket?.dayIso == bucket.dayIso
                                    val fraction = if (scaleMax > 0L && bucket.totalTokens > 0L) {
                                        (bucket.totalTokens.toFloat() / scaleMax.toFloat()).coerceIn(0.05f, 1f)
                                    } else {
                                        0f
                                    }
                                    val barColor = when {
                                        selectedBucket == null || isSelected -> colors.primary
                                        else -> colors.foregroundTertiary
                                    }
                                    val barDescription =
                                        "${bucket.label}: ${UsageFormatting.formatTokens(bucket.totalTokens)} tokens, " +
                                            UsageFormatting.formatUsd(bucket.costUsd)

                                    Column(
                                        modifier = Modifier
                                            .width(GoatTokens.MinTouchTarget)
                                            .fillMaxHeight()
                                            .semantics(mergeDescendants = true) {
                                                contentDescription = barDescription
                                                selected = isSelected
                                            }
                                            .clickable(
                                                role = Role.Button,
                                                onClick = {
                                                    currentHaptics.selection()
                                                    onSelectDay(bucket.dayIso)
                                                },
                                            ),
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                    ) {
                                        Box(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .height(ChartPlotHeight),
                                            contentAlignment = Alignment.BottomCenter,
                                        ) {
                                            if (fraction > 0f) {
                                                Box(
                                                    modifier = Modifier
                                                        .width(ChartBarVisualWidth)
                                                        .fillMaxHeight(fraction)
                                                        .clip(RoundedCornerShape(topStart = 4.dp, topEnd = 4.dp))
                                                        .background(barColor),
                                                )
                                            }
                                        }
                                        Spacer(modifier = Modifier.height(6.dp))
                                        Text(
                                            text = bucket.label.substringBefore('–'),
                                            style = MaterialTheme.typography.bodySmall.copy(
                                                fontSize = 12.sp,
                                                fontFeatureSettings = GoatTokens.TabularFontFeature,
                                            ),
                                            color = if (isSelected) colors.foreground else colors.foregroundTertiary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Clip,
                                            textAlign = TextAlign.Center,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Section 4 (PHIL-07): Model breakdown inside a single bordered card separated by hairlines.
 */
@Composable
fun UsageModelBreakdownSection(
    models: List<UsageModelBreakdown>,
    modifier: Modifier = Modifier,
) {
    if (models.isEmpty()) return
    val colors = GoatTheme.colors

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = "By model",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                models.forEachIndexed { index, model ->
                    if (index > 0) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    val costLabel = model.costUsd?.let(UsageFormatting::formatUsd) ?: "Unpriced"
                    val shareLabel = UsageFormatting.formatPercent(model.tokenShare)
                    val tokensLabel = UsageFormatting.formatTokens(model.totalTokens)
                    val barFraction = model.tokenShare.toFloat().coerceIn(0f, 1f)

                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .padding(horizontal = 16.dp, vertical = 12.dp)
                            .semantics(mergeDescendants = true) {
                                contentDescription =
                                    "${model.displayName}, ${model.providerName}: $tokensLabel tokens, $shareLabel, $costLabel"
                            },
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Text(
                                text = model.displayName,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontWeight = FontWeight.Medium,
                                ),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            Text(
                                text = tokensLabel,
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontWeight = FontWeight.SemiBold,
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foreground,
                                maxLines = 1,
                            )
                        }
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(4.dp)
                                .clip(RoundedCornerShape(2.dp))
                                .background(colors.groupedCard),
                        ) {
                            if (barFraction > 0f) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxHeight()
                                        .fillMaxWidth(barFraction)
                                        .clip(RoundedCornerShape(2.dp))
                                        .background(colors.primary),
                                )
                            }
                        }
                        Text(
                            text = "${model.providerName} · $shareLabel · $costLabel",
                            style = MaterialTheme.typography.bodySmall.copy(
                                fontFeatureSettings = GoatTokens.TabularFontFeature,
                            ),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
    }
}

/**
 * Section 5 (PHIL-07 — ALWAYS VERY LAST): Variable-length `By machine` breakdown list.
 *
 * Follows PHIL-02 (Default Is Silent): healthy reporting rows stay clean with no repeated green
 * status dots; only degraded machines (`UNREACHABLE` / `UNSUPPORTED`) surface a warning indicator.
 * Selected rows use full-bodied monochrome ink (`usageMachineRowColors`, PHIL-01/03).
 */
@Composable
fun UsageMachinesBreakdownSection(
    machines: List<UsageMachineBreakdown>,
    selectedMachineId: String?,
    onSelectMachine: (nodeId: String, label: String) -> Unit,
    modifier: Modifier = Modifier,
    haptics: GoatHapticEngine = LocalGoatHaptics.current,
) {
    if (machines.isEmpty()) return
    val colors = GoatTheme.colors
    val currentHaptics by rememberUpdatedState(haptics)

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = "By machine",
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        Surface(
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                machines.forEachIndexed { index, machine ->
                    if (index > 0) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    }
                    val isSelected = machine.nodeId == selectedMachineId
                    val rowColors = usageMachineRowColors(selected = isSelected, colors = colors)
                    val isDegraded = machine.status != UsageMachineStatus.REPORTING
                    val secondaryText = machine.secondaryStatusLine()
                    val tokensLabel = machine.totalTokens?.let(UsageFormatting::formatTokens)
                    val accessibilitySummary = buildString {
                        append(machine.name)
                        if (tokensLabel != null) {
                            append(": ")
                            append(tokensLabel)
                            append(" tokens, ")
                        } else {
                            append(": ")
                        }
                        append(secondaryText)
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .background(rowColors.container)
                            .semantics(mergeDescendants = true) {
                                contentDescription = accessibilitySummary
                                selected = isSelected
                            }
                            .clickable(
                                role = Role.Button,
                                onClick = {
                                    currentHaptics.selection()
                                    onSelectMachine(machine.nodeId, machine.name)
                                },
                            )
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        if (isDegraded) {
                            Icon(
                                imageVector = Icons.Rounded.Warning,
                                contentDescription = null,
                                tint = rowColors.warningTint,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Text(
                                text = machine.name,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    fontWeight = FontWeight.Medium,
                                ),
                                color = rowColors.content,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Text(
                                text = secondaryText,
                                style = MaterialTheme.typography.bodySmall.copy(
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = rowColors.secondaryContent,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (tokensLabel != null) {
                            Text(
                                text = tokensLabel,
                                style = MaterialTheme.typography.labelLarge.copy(
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = rowColors.content,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }
    }
}

/** Honest empty-ledger card shown below the persistent range selector + fleet status bar. */
@Composable
fun UsageEmptyLedgerCard(
    range: UsageRange,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier,
) {
    GoatStateCard(
        icon = Icons.Rounded.BarChart,
        headline = "No usage recorded for ${range.accessibilityLabel.lowercase()}",
        detail = "Run a thread or scheduled bot on a connected machine to see token volume and API cost estimates here.",
        primaryLabel = "Refresh",
        onPrimaryClick = onRefresh,
        modifier = modifier,
    )
}

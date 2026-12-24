package si.goat.mobile.features.usage

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import kotlin.math.roundToLong
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

private val HEATMAP_GRADE_ALPHAS = floatArrayOf(0.07f, 0.25f, 0.45f, 0.70f, 1.0f)
private val PLOT_HEIGHT = 180.dp
private val EMPTY_PLOT_HEIGHT = 160.dp

@Composable
fun UsageChartCard(
    series: MergedUsageSeries,
    range: UsageRange,
    metric: UsageMetric,
    chartKind: UsageChartKind,
    showHeatmap: Boolean,
    chartOptions: List<String>,
    selectedColumnKey: String?,
    selectedHeatmapDay: String?,
    onSelectChartOption: (String) -> Unit,
    onSelectColumn: (String?) -> Unit,
    onSelectHeatmapDay: (String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val selectedOption = remember(chartOptions, showHeatmap, chartKind) {
        when {
            chartOptions.isEmpty() -> ""
            showHeatmap -> chartOptions.firstOrNull { it.equals("Heatmap", true) } ?: chartOptions.first()
            chartKind == UsageChartKind.LINE -> chartOptions.firstOrNull { it.equals("Line", true) } ?: chartOptions.first()
            else -> chartOptions.firstOrNull { it.equals("Bar", true) } ?: chartOptions.first()
        }
    }

    UsageInsetCard(modifier = modifier) {
        Column(modifier = Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.Top) {
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(
                        text = if (metric == UsageMetric.COST) tr("Raw token cost") else tr("Processed tokens"),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = if (metric == UsageMetric.COST) "${UsageFormatting.formatUsd(series.costUsd)}*" else UsageFormatting.formatTokens(series.totalTokens),
                        style = TextStyle(
                            fontFamily = FontFamily.SansSerif,
                            fontWeight = FontWeight.Bold,
                            fontSize = 32.sp,
                            lineHeight = 38.sp,
                            letterSpacing = (-0.5).sp,
                            fontFeatureSettings = GoatTokens.TabularFontFeature,
                        ),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = if (metric == UsageMetric.COST) {
                            tr("* if billed at full API rate")
                        } else {
                            tr("Across ${UsageFormatting.formatCount(series.sessions)} ${if (series.sessions == 1) "session" else "sessions"}")
                        },
                        style = MaterialTheme.typography.bodyMedium.tabular(),
                        color = colors.foregroundMuted,
                    )
                }

                if (series.periodOnlyModel == null && chartOptions.isNotEmpty()) {
                    UsageSegmentedControl(
                        options = chartOptions,
                        selected = selectedOption,
                        labelOf = { it },
                        onSelect = onSelectChartOption,
                        compact = true,
                        modifier = Modifier.width(if (chartOptions.size >= 3) 168.dp else 116.dp),
                    )
                }
            }

            val periodModel = series.periodOnlyModel
            when {
                periodModel != null -> PeriodOnlyModelView(series, periodModel, range)
                showHeatmap && series.heatmap != null -> UsageHeatmapView(series.heatmap, metric, selectedHeatmapDay, onSelectHeatmapDay)
                else -> UsageColumnChartView(series, metric, chartKind, selectedColumnKey, onSelectColumn)
            }
        }
    }
}

@Composable
private fun PeriodOnlyModelView(series: MergedUsageSeries, model: UsageModelSummary, range: UsageRange) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Surface(shape = RoundedCornerShape(12.dp), color = colors.groupedCard, modifier = Modifier.fillMaxWidth()) {
            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("${model.displayName}, ${range.label}", style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                val costLabel = if (model.costUsd == null) tr("Unpriced") else UsageFormatting.formatUsd(series.costUsd)
                Text(
                    text = "${UsageFormatting.formatTokens(series.totalTokens)} tokens · $costLabel",
                    style = MaterialTheme.typography.titleMedium.tabular(),
                    color = usageProviderInk(model.provider, colors),
                )
            }
        }
        Text(tr("Daily usage by model isn't available yet. This shows the total for the period."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}

@Composable
private fun UsageHeatmapView(
    heatmap: HeatmapLayoutSpec,
    metric: UsageMetric,
    selectedDay: String?,
    onSelectDay: (String?) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val scrollState = rememberScrollState()
    var hasAutoScrolled by remember(heatmap.weeks, heatmap.scrolls) { mutableStateOf(false) }

    LaunchedEffect(heatmap.weeks, heatmap.scrolls, scrollState.maxValue) {
        if (heatmap.scrolls && !hasAutoScrolled && scrollState.maxValue > 0) {
            scrollState.scrollTo(scrollState.maxValue)
            hasAutoScrolled = true
        }
    }

    val weekColumns = remember(heatmap) {
        val grouped = Array(heatmap.weeks) { mutableListOf<HeatmapCell>() }
        for (cell in heatmap.cells) if (cell.weekIndex in grouped.indices) grouped[cell.weekIndex].add(cell)
        grouped.map { week -> week.sortedBy { it.dayOfWeek } }
    }
    val selectedCell = remember(heatmap, selectedDay) {
        selectedDay?.let { target -> heatmap.cells.firstOrNull { it.inRange && it.day == target } }
    }

    val cellDp = heatmap.cellDp
    val gapDp = heatmap.gapDp
    val stepDp = cellDp + gapDp
    val gridWidthDp = if (heatmap.weeks > 0) (heatmap.weeks * stepDp - gapDp).dp else 0.dp
    val gridHeightDp = (7 * cellDp + 6 * gapDp).dp
    val monthHeaderHeight = 18.dp
    val cellShape = RoundedCornerShape(3.dp)

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(modifier = Modifier.fillMaxWidth()) {
            Box(modifier = Modifier.width(36.dp).padding(top = monthHeaderHeight).height(gridHeightDp)) {
                for ((row, label) in listOf(1 to tr("Mon"), 3 to tr("Wed"), 5 to tr("Fri"))) {
                    val topOffset = (row * stepDp + (cellDp - 16) / 2f).coerceAtLeast(0f).dp
                    Box(modifier = Modifier.offset(y = topOffset).height(16.dp), contentAlignment = Alignment.CenterStart) {
                        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, softWrap = false)
                    }
                }
            }

            Box(modifier = if (heatmap.scrolls) Modifier.weight(1f).horizontalScroll(scrollState) else Modifier.weight(1f)) {
                Column(modifier = Modifier.width(gridWidthDp)) {
                    Box(modifier = Modifier.width(gridWidthDp).height(monthHeaderHeight)) {
                        for (marker in heatmap.months) {
                            Text(
                                text = marker.label,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                softWrap = false,
                                modifier = Modifier.offset(x = (marker.weekIndex * stepDp).dp),
                            )
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(gapDp.dp)) {
                        for (week in weekColumns) {
                            Column(verticalArrangement = Arrangement.spacedBy(gapDp.dp)) {
                                for (cell in week) {
                                    val isSelected = cell.inRange && cell.day == selectedDay
                                    val base = Modifier.size(cellDp.dp).clip(cellShape)
                                    val mod = if (cell.inRange) {
                                        val desc = if (metric == UsageMetric.COST) UsageFormatting.formatUsd(cell.costUsd) else "${UsageFormatting.formatTokens(cell.totalTokens)} tokens"
                                        val alpha = HEATMAP_GRADE_ALPHAS[cell.grade.coerceIn(0, 4)]
                                        base
                                            .background(colors.foreground.copy(alpha = alpha))
                                            .then(if (isSelected) Modifier.border(1.dp, colors.foreground, cellShape) else Modifier)
                                            .semantics {
                                                contentDescription = "${UsageFormatting.formatDayLong(cell.day)}: $desc"
                                                selected = isSelected
                                            }
                                            .clickable(
                                                interactionSource = remember { MutableInteractionSource() },
                                                indication = null,
                                                role = Role.Button,
                                            ) {
                                                onSelectDay(if (isSelected) null else cell.day)
                                            }
                                    } else {
                                        base
                                    }
                                    Box(modifier = mod)
                                }
                            }
                        }
                    }
                }
            }
        }

        if (selectedCell != null) {
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = colors.groupedCard,
                modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
            ) {
                Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(UsageFormatting.formatDayLong(selectedCell.day), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground)
                    val sess = if (selectedCell.sessions == 1) "session" else "sessions"
                    Text(
                        text = "${UsageFormatting.formatTokens(selectedCell.totalTokens)} tokens · ${UsageFormatting.formatUsd(selectedCell.costUsd)} · ${UsageFormatting.formatCount(selectedCell.sessions)} $sess",
                        style = MaterialTheme.typography.bodySmall.tabular(),
                        color = colors.foregroundMuted,
                    )
                }
            }
        }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = tr("${UsageFormatting.formatCount(heatmap.activeDayCount)} ${if (heatmap.activeDayCount == 1) "active day" else "active days"}"),
                style = MaterialTheme.typography.bodySmall.tabular(),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(tr("Less"), style = MaterialTheme.typography.bodySmall, color = colors.foregroundTertiary)
                for (alpha in HEATMAP_GRADE_ALPHAS) {
                    Box(modifier = Modifier.size(11.dp).clip(cellShape).background(colors.foreground.copy(alpha = alpha)))
                }
                Text(stringResource(R.string.common_more), style = MaterialTheme.typography.bodySmall, color = colors.foregroundTertiary)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UsageColumnChartView(
    series: MergedUsageSeries,
    metric: UsageMetric,
    chartKind: UsageChartKind,
    selectedColumnKey: String?,
    onSelectColumn: (String?) -> Unit,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val columns = series.columns
    val peak = remember(columns, metric) { columns.maxOfOrNull { it.valueFor(metric) } ?: 0.0 }

    if (columns.isEmpty() || peak <= 0.0) {
        Box(modifier = Modifier.fillMaxWidth().height(EMPTY_PLOT_HEIGHT), contentAlignment = Alignment.Center) {
            Text(tr("No activity in this window."), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
        }
        return
    }

    val scaleMax = remember(peak) { niceMax(peak).coerceAtLeast(peak) }
    val selectedIndex = remember(columns, selectedColumnKey) {
        selectedColumnKey?.let { key -> columns.indexOfFirst { it.key == key }.takeIf { it >= 0 } }
    }
    val selectedColumn = selectedIndex?.let { columns[it] }
    val bands = remember(columns, metric, chartKind) {
        if (chartKind == UsageChartKind.LINE) stackedLineBands(columns, metric) else emptyList()
    }
    val tickStyle = MaterialTheme.typography.bodySmall.tabular()

    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (selectedColumn != null) ColumnInspectionCallout(selectedColumn, metric) { onSelectColumn(null) }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(
                modifier = Modifier.width(48.dp).height(PLOT_HEIGHT),
                verticalArrangement = Arrangement.SpaceBetween,
                horizontalAlignment = Alignment.End,
            ) {
                Text(formatChartMetricValue(scaleMax, metric), style = tickStyle, color = colors.foregroundTertiary, maxLines = 1)
                Text(formatChartMetricValue(scaleMax / 2.0, metric), style = tickStyle, color = colors.foregroundTertiary, maxLines = 1)
                Text("0", style = tickStyle, color = colors.foregroundTertiary, maxLines = 1)
            }

            val summary = if (selectedColumn != null) {
                "${selectedColumn.label}: ${formatChartMetricValue(selectedColumn.valueFor(metric), metric)}"
            } else {
                tr("Usage chart, ${columns.size} intervals, peak ${formatChartMetricValue(peak, metric)}")
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .height(PLOT_HEIGHT)
                    .semantics { contentDescription = summary }
                    .pointerInput(columns, chartKind, selectedColumnKey) {
                        detectTapGestures { offset ->
                            if (columns.isEmpty() || size.width <= 0) return@detectTapGestures
                            val idx = when {
                                columns.size == 1 -> 0
                                chartKind == UsageChartKind.LINE ->
                                    ((offset.x / size.width.toFloat()) * columns.lastIndex).roundToInt().coerceIn(0, columns.lastIndex)
                                else ->
                                    ((offset.x / size.width.toFloat()) * columns.size).toInt().coerceIn(0, columns.lastIndex)
                            }
                            val key = columns[idx].key
                            onSelectColumn(if (selectedColumnKey == key) null else key)
                        }
                    },
            ) {
                Canvas(modifier = Modifier.fillMaxSize()) {
                    drawGridlines(colors)
                    if (chartKind == UsageChartKind.BAR) {
                        drawStackedBars(columns, metric, scaleMax, selectedIndex, colors)
                    } else {
                        drawStackedLines(columns, bands, metric, scaleMax, selectedIndex, colors)
                    }
                }
            }
        }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(columns.first().label, style = tickStyle, color = colors.foregroundTertiary, maxLines = 1)
            Text(columns.last().label, style = tickStyle, color = colors.foregroundTertiary, maxLines = 1)
        }

        if (series.providers.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (slice in series.providers) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        UsageColorDot(usageProviderInk(slice.provider, colors), size = 8.dp)
                        Text(slice.provider.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
            }
        }
    }
}

private fun DrawScope.drawGridlines(colors: GoatColorTokens) {
    val hairline = 1.dp.toPx()
    val soft = colors.divider.copy(alpha = 0.7f)
    drawLine(soft, Offset(0f, hairline / 2f), Offset(size.width, hairline / 2f), hairline)
    drawLine(soft, Offset(0f, size.height / 2f), Offset(size.width, size.height / 2f), hairline)
    drawLine(colors.divider, Offset(0f, size.height - hairline / 2f), Offset(size.width, size.height - hairline / 2f), hairline)
}

private fun DrawScope.drawStackedBars(
    columns: List<UsageChartColumn>,
    metric: UsageMetric,
    scaleMax: Double,
    selectedIndex: Int?,
    colors: GoatColorTokens,
) {
    val isSingle = columns.size == 1
    val slotWidth = size.width / columns.size.toFloat()
    val gapPx = if (columns.size > 35) 1.dp.toPx() else 4.dp.toPx()
    val maxBarPx = if (isSingle) 44.dp.toPx() else 28.dp.toPx()
    val barWidth = if (isSingle) minOf(maxBarPx, size.width) else minOf(maxBarPx, (slotWidth - gapPx).coerceAtLeast(1.dp.toPx()))
    val minHeightPx = 2.dp.toPx()
    val corner = CornerRadius(3.dp.toPx(), 3.dp.toPx())

    for (i in columns.indices) {
        val col = columns[i]
        val total = col.valueFor(metric)
        if (total <= 0.0) continue
        val totalHeight = ((total / scaleMax) * size.height).toFloat().coerceIn(minHeightPx, size.height)
        val left = if (isSingle) (size.width - barWidth) / 2f else i * slotWidth + (slotWidth - barWidth) / 2f
        val top = size.height - totalHeight
        val alpha = if (selectedIndex != null && selectedIndex != i) 0.45f else 1f
        val slices = orderedNonZeroSlices(col, metric)

        val clip = Path().apply {
            addRoundRect(RoundRect(left, top, left + barWidth, size.height, corner, corner, CornerRadius.Zero, CornerRadius.Zero))
        }
        clipPath(clip) {
            if (slices.isEmpty()) {
                drawRect(colors.foreground.copy(alpha = alpha), Offset(left, top), Size(barWidth, totalHeight))
            } else {
                val sliceSum = slices.sumOf { it.second }.coerceAtLeast(1e-9)
                var bottom = size.height
                for ((provider, value) in slices) {
                    val segTop = (bottom - ((value / sliceSum) * totalHeight).toFloat()).coerceAtLeast(top)
                    drawRect(usageProviderInk(provider, colors).copy(alpha = alpha), Offset(left, segTop), Size(barWidth, (bottom - segTop).coerceAtLeast(0f)))
                    bottom = segTop
                }
            }
        }
    }
}

private fun DrawScope.drawStackedLines(
    columns: List<UsageChartColumn>,
    bands: List<UsageStackedBand>,
    metric: UsageMetric,
    scaleMax: Double,
    selectedIndex: Int?,
    colors: GoatColorTokens,
) {
    val areaAlpha = if (selectedIndex == null) 0.28f else 0.16f
    val stroke = Stroke(width = 1.75.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
    fun xAt(index: Int): Float = if (columns.size == 1) size.width / 2f else (index.toFloat() / columns.lastIndex.toFloat()) * size.width
    fun yAt(value: Double): Float = (size.height - (value / scaleMax) * size.height).toFloat().coerceIn(0f, size.height)

    for (band in bands) {
        val ink = usageProviderInk(band.provider, colors)
        if (columns.size == 1) {
            drawCircle(ink, radius = 3.5.dp.toPx(), center = Offset(xAt(0), yAt(band.points[0].second)))
            continue
        }
        val area = Path().apply {
            moveTo(xAt(0), yAt(band.points[0].second))
            for (i in 1 until band.points.size) lineTo(xAt(i), yAt(band.points[i].second))
            for (i in band.points.lastIndex downTo 0) lineTo(xAt(i), yAt(band.points[i].first))
            close()
        }
        drawPath(area, ink.copy(alpha = areaAlpha))
        val line = Path().apply {
            moveTo(xAt(0), yAt(band.points[0].second))
            for (i in 1 until band.points.size) lineTo(xAt(i), yAt(band.points[i].second))
        }
        drawPath(line, ink, style = stroke)
    }

    if (selectedIndex != null) {
        val sx = xAt(selectedIndex)
        val sy = yAt(columns[selectedIndex].valueFor(metric))
        drawLine(colors.foregroundTertiary, Offset(sx, 0f), Offset(sx, size.height), 1.dp.toPx())
        drawCircle(colors.card, radius = 5.5.dp.toPx(), center = Offset(sx, sy))
        drawCircle(colors.foreground, radius = 4.dp.toPx(), center = Offset(sx, sy))
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ColumnInspectionCallout(column: UsageChartColumn, metric: UsageMetric, onClear: () -> Unit) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val breakdown = remember(column, metric) { orderedNonZeroSlices(column, metric) }
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Column(modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Row(modifier = Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(column.label, style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(formatChartMetricValue(column.valueFor(metric), metric), style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold).tabular(), color = colors.foreground, maxLines = 1)
                }
                TextButton(onClick = onClear, modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget)) {
                    Text(tr("Clear"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                }
            }
            if (breakdown.isNotEmpty()) {
                FlowRow(modifier = Modifier.padding(end = 8.dp), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    for ((provider, value) in breakdown) {
                        Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                            UsageColorDot(usageProviderInk(provider, colors), size = 8.dp)
                            Text(provider.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            Text(formatChartMetricValue(value, metric), style = MaterialTheme.typography.bodySmall.tabular(), color = colors.foreground)
                        }
                    }
                }
            }
        }
    }
}

private fun orderedNonZeroSlices(column: UsageChartColumn, metric: UsageMetric): List<Pair<UsageProviderKind, Double>> {
    if (column.byProvider.isEmpty()) return emptyList()
    return UsageProviderKind.displayOrder.mapNotNull { provider ->
        val sum = column.byProvider.asSequence().filter { it.provider == provider }.sumOf { sliceMetric(it, metric) }
        if (sum > 0.0) provider to sum else null
    }
}

private fun sliceMetric(slice: UsageProviderSlice, metric: UsageMetric): Double = when (metric) {
    UsageMetric.TOKENS -> slice.totalTokens.toDouble()
    UsageMetric.COST -> slice.costUsd
}

private fun formatChartMetricValue(value: Double, metric: UsageMetric): String {
    if (!value.isFinite() || value <= 0.0) return "0"
    return when (metric) {
        UsageMetric.COST -> UsageFormatting.formatUsd(value)
        UsageMetric.TOKENS -> UsageFormatting.formatTokens(value.roundToLong())
    }
}

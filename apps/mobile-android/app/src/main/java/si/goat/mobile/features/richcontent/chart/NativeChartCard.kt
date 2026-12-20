package si.goat.mobile.features.richcontent.chart

import android.content.res.Resources
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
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
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Native Jetpack Compose `chart-json` card ported from
 * `apps/mobile/src/features/threads/NativeChartCard.tsx` with Recessed Precision styling.
 */

const val NATIVE_CHART_SKELETON_HEIGHT: Int = 240
const val NATIVE_CHART_DEFAULT_WIDTH: Int = 320
const val MIN_TOUCH_HIT_SIZE: Double = 44.0

internal enum class ChartCardRenderMode {
    CHART,
    SKELETON,
    FALLBACK,
}

internal data class ChartCardResolution(
    val mode: ChartCardRenderMode,
    val activeSpec: NormalizedChartSpec?,
    val nextLastValidSpec: NormalizedChartSpec?,
)

/**
 * Pure state-transition resolver matching RN `NativeChartCard.tsx:96-110`:
 * - While streaming (`!isFinal`), parses with `streaming = true` and holds `previousValidSpec` across
 *   unparseable intermediate frames (zero flicker).
 * - Before the first valid frame while streaming, enters [ChartCardRenderMode.SKELETON].
 * - Once final (`isFinal`), parses strictly; invalid JSON enters [ChartCardRenderMode.FALLBACK].
 */
internal fun resolveChartCardState(
    rawJson: String,
    isFinal: Boolean,
    previousValidSpec: NormalizedChartSpec?,
): ChartCardResolution {
    val parseResult = parseChartJson(rawJson, streaming = !isFinal)
    val parsedSpec = (parseResult as? ChartJsonParseResult.Ok)?.spec
    val nextLastValid = if (!isFinal && parsedSpec != null) parsedSpec else previousValidSpec
    val activeSpec = if (isFinal) parsedSpec else (parsedSpec ?: previousValidSpec)
    val mode = when {
        isFinal && activeSpec == null -> ChartCardRenderMode.FALLBACK
        activeSpec == null -> ChartCardRenderMode.SKELETON
        else -> ChartCardRenderMode.CHART
    }
    return ChartCardResolution(
        mode = mode,
        activeSpec = activeSpec,
        nextLastValidSpec = nextLastValid,
    )
}

internal fun resolveReadoutHint(
    spec: NormalizedChartSpec,
    allHidden: Boolean,
    allHiddenText: String,
    inspectWithAxisText: (String) -> String,
    tapToInspectText: String,
): String = when {
    allHidden -> allHiddenText
    !spec.yLabel.isNullOrEmpty() -> inspectWithAxisText(spec.yLabel)
    else -> tapToInspectText
}

internal fun resolveReadoutHint(
    spec: NormalizedChartSpec,
    allHidden: Boolean,
    resources: Resources,
): String = resolveReadoutHint(
    spec = spec,
    allHidden = allHidden,
    allHiddenText = resources.getString(R.string.chart_all_series_hidden),
    inspectWithAxisText = { label -> resources.getString(R.string.chart_inspect_with_axis, label) },
    tapToInspectText = resources.getString(R.string.chart_tap_to_inspect),
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NativeChartCard(
    rawJson: String,
    isFinal: Boolean,
    modifier: Modifier = Modifier,
    title: String? = null,
    renderFallback: (@Composable (String) -> Unit)? = null,
) {
    val tokens = GoatTheme.colors
    val context = LocalContext.current
    val colors = remember(tokens) { resolveChartThemeColors(tokens) }
    val density = LocalDensity.current

    var containerWidth by remember { mutableIntStateOf(NATIVE_CHART_DEFAULT_WIDTH) }
    var hiddenSeries by remember { mutableStateOf<Set<Int>>(emptySet()) }
    var selectedTargetId by remember { mutableStateOf<String?>(null) }
    var lastValidSpec by remember { mutableStateOf<NormalizedChartSpec?>(null) }

    val resolution = remember(rawJson, isFinal, lastValidSpec) {
        resolveChartCardState(rawJson, isFinal, lastValidSpec)
    }

    LaunchedEffect(resolution.nextLastValidSpec) {
        if (resolution.nextLastValidSpec != lastValidSpec) {
            lastValidSpec = resolution.nextLastValidSpec
        }
    }

    // Invalid final chart-json -> clean monospace code fallback.
    if (resolution.mode == ChartCardRenderMode.FALLBACK) {
        if (renderFallback != null) {
            Box(modifier = modifier.fillMaxWidth()) {
                renderFallback(rawJson)
            }
        } else {
            ChartJsonCodeFallback(rawJson = rawJson, modifier = modifier)
        }
        return
    }

    val activeSpec = resolution.activeSpec
    if (resolution.mode == ChartCardRenderMode.SKELETON || activeSpec == null) {
        ChartStreamingSkeletonCard(
            title = title,
            colors = colors,
            modifier = modifier,
        )
        return
    }

    val layout = remember(activeSpec, containerWidth, hiddenSeries) {
        val nextHeight = computeChartHeight(activeSpec)
        computeChartLayout(
            spec = activeSpec,
            rawWidth = containerWidth,
            opts = ChartLayoutOptions(height = nextHeight, hiddenSeries = hiddenSeries),
        )
    }

    val selectedTarget = remember(layout, selectedTargetId) {
        if (selectedTargetId == null) null
        else layout.hitTargets.firstOrNull { it.id == selectedTargetId }
    }

    val displayTitle = activeSpec.title ?: title?.trim()?.takeIf { it.isNotEmpty() }
    val allHidden = layout.legend.isNotEmpty() && layout.legend.all { it.index in hiddenSeries }
    val cardA11yLabel = stringResource(
        R.string.chart_card_a11y,
        displayTitle ?: activeSpec.type.wireValue,
    )

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp)
            .semantics { contentDescription = cardA11yLabel },
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.grid),
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            if (displayTitle != null || activeSpec.subtitle != null || !isFinal) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        if (displayTitle != null) {
                            Text(
                                text = displayTitle,
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (activeSpec.subtitle != null) {
                            Text(
                                text = activeSpec.subtitle,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.mutedForeground,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.padding(top = 2.dp),
                            )
                        }
                    }
                    if (!isFinal) {
                        Box(
                            modifier = Modifier
                                .clip(CircleShape)
                                .background(colors.subtle)
                                .padding(horizontal = 8.dp, vertical = 2.dp),
                        ) {
                            Text(
                                text = stringResource(R.string.rich_badge_live),
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.mutedForeground,
                            )
                        }
                    }
                }
            }

            // Interactive readout strip
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 8.dp)
                    .defaultMinSize(minHeight = 28.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(colors.subtle)
                    .padding(horizontal = 10.dp, vertical = 4.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (selectedTarget != null) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = selectedTarget.title,
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.align(Alignment.CenterVertically),
                        )
                        selectedTarget.items.forEach { item ->
                            Row(
                                modifier = Modifier.align(Alignment.CenterVertically),
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(
                                            resolveSeriesColor(
                                                item.color,
                                                item.colorIndex,
                                                colors.palette,
                                                colors.foreground,
                                            ),
                                        ),
                                )
                                Text(
                                    text = if (item.name == selectedTarget.title) {
                                        item.value
                                    } else {
                                        "${item.name}: ${item.value}"
                                    },
                                    style = GoatTokens.TabularNumericStyle.copy(fontWeight = FontWeight.Normal),
                                    color = colors.mutedForeground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                } else {
                    Text(
                        text = resolveReadoutHint(activeSpec, allHidden, context.resources),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.mutedForeground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            // Plot canvas
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(layout.height.dp)
                    .onSizeChanged { intSize ->
                        val measuredDp = with(density) { intSize.width.toDp().value }.roundToInt()
                        if (measuredDp >= 200) {
                            val clamped = max(240, measuredDp)
                            if (abs(containerWidth - clamped) >= 2) {
                                containerWidth = clamped
                            }
                        }
                    },
            ) {
                NativeChartCanvas(
                    spec = activeSpec,
                    layout = layout,
                    colors = colors,
                    selectedTarget = selectedTarget,
                    displayTitle = displayTitle,
                    onSelectTarget = { targetId ->
                        selectedTargetId = if (selectedTargetId == targetId) null else targetId
                    },
                )
            }

            // Interactive series legend (>= 48dp Android touch targets)
            if (activeSpec.showLegend && layout.legend.isNotEmpty()) {
                Spacer(modifier = Modifier.height(8.dp))
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    layout.legend.forEach { entry ->
                        val isHidden = entry.index in hiddenSeries
                        val toggleA11y = stringResource(R.string.chart_toggle_series_a11y, entry.name)
                        val stateLabel = stringResource(
                            if (isHidden) R.string.chart_series_hidden else R.string.chart_series_visible,
                        )
                        val swatchColor = resolveSeriesColor(
                            entry.color,
                            entry.colorIndex,
                            colors.palette,
                            colors.foreground,
                        )
                        Row(
                            modifier = Modifier
                                .defaultMinSize(minHeight = GoatTokens.MinTouchTarget)
                                .clip(CircleShape)
                                .background(colors.subtle)
                                .border(GoatTokens.BorderWidth, colors.grid, CircleShape)
                                .clickable {
                                    hiddenSeries = if (isHidden) {
                                        hiddenSeries - entry.index
                                    } else {
                                        hiddenSeries + entry.index
                                    }
                                    selectedTargetId = null
                                }
                                .semantics {
                                    role = Role.Button
                                    contentDescription = toggleA11y
                                    selected = !isHidden
                                    stateDescription = stateLabel
                                }
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(10.dp)
                                    .clip(CircleShape)
                                    .background(swatchColor.copy(alpha = if (isHidden) 0.35f else 1f)),
                            )
                            Text(
                                text = entry.name,
                                style = MaterialTheme.typography.bodySmall.copy(
                                    textDecoration = if (isHidden) TextDecoration.LineThrough else TextDecoration.None,
                                ),
                                color = if (isHidden) colors.mutedForeground else colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }

            if (activeSpec.footer != null) {
                Text(
                    text = activeSpec.footer,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        }
    }
}

@Composable
private fun ChartJsonCodeFallback(
    rawJson: String,
    modifier: Modifier = Modifier,
) {
    val tokens = GoatTheme.colors
    val fallbackA11y = stringResource(R.string.chart_json_fallback_a11y)
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp)
            .semantics { contentDescription = fallbackA11y },
        shape = RoundedCornerShape(12.dp),
        color = tokens.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, tokens.border),
    ) {
        Text(
            text = rawJson,
            style = GoatTokens.MonoStyle,
            color = tokens.foreground,
            modifier = Modifier.padding(12.dp),
        )
    }
}

@Composable
private fun ChartStreamingSkeletonCard(
    title: String?,
    colors: ResolvedChartColors,
    modifier: Modifier = Modifier,
) {
    val skeletonTitle = title?.trim()?.takeIf { it.isNotEmpty() }
        ?: stringResource(R.string.artifacts_kind_chart)
    val loadingA11y = stringResource(R.string.common_loading_named, skeletonTitle)
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp)
            .semantics { contentDescription = loadingA11y },
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.grid),
    ) {
        Column(modifier = Modifier.padding(12.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 8.dp),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = skeletonTitle,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Text(
                    text = stringResource(R.string.chart_streaming),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(NATIVE_CHART_SKELETON_HEIGHT.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(colors.subtle),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = stringResource(R.string.chart_preparing),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.mutedForeground,
                )
            }
        }
    }
}

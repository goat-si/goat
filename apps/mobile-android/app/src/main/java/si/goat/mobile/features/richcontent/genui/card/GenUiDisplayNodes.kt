package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.features.richcontent.genui.GenUiAlign
import si.goat.mobile.features.richcontent.genui.GenUiListStyle
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiTextStyle
import si.goat.mobile.features.richcontent.genui.GenUiTone
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun HeadingNodeView(node: GenUiNode.Heading, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val style = when (node.level) {
        1 -> MaterialTheme.typography.titleLarge
        3 -> MaterialTheme.typography.titleMedium.copy(fontSize = 14.sp)
        else -> MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp)
    }
    Text(
        text = textOverride ?: node.text,
        style = style,
        color = colors.foreground,
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-heading-${node.id}")
            .semantics { heading() },
    )
}

@Composable
internal fun TextNodeView(node: GenUiNode.Text, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val isSmallMuted = node.style == GenUiTextStyle.CAPTION || node.style == GenUiTextStyle.MUTED
    val style = when (node.style) {
        GenUiTextStyle.MONO -> GoatTokens.MonoStyle
        GenUiTextStyle.CAPTION, GenUiTextStyle.MUTED -> MaterialTheme.typography.bodySmall
        GenUiTextStyle.BODY, null -> MaterialTheme.typography.bodyMedium
    }
    val color = if (isSmallMuted) colors.foregroundMuted else toneColor(node.tone, colors)
    Text(
        text = textOverride ?: node.text,
        style = style,
        color = color,
        modifier = modifier.testTag("genui-node-text-${node.id}"),
    )
}

@Composable
internal fun BadgeNodeView(node: GenUiNode.Badge, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val isDanger = node.tone == GenUiTone.DANGER
    val shape = RoundedCornerShape(12.dp)
    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .testTag("genui-node-badge-${node.id}")
            .clip(shape)
            .background(if (isDanger) colors.dangerSurface else colors.groupedCard)
            .border(GoatTokens.BorderWidth, if (isDanger) colors.dangerBorder else colors.border, shape)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Text(
            text = textOverride ?: node.label,
            style = MaterialTheme.typography.labelMedium,
            color = toneColor(node.tone, colors),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun MetricNodeView(node: GenUiNode.Metric, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-metric-${node.id}")
            .clip(shape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = node.label,
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = textOverride ?: node.value,
                style = MaterialTheme.typography.titleLarge.copy(
                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                ),
                color = colors.foreground,
            )
            if (!node.unit.isNullOrEmpty()) {
                Text(
                    text = node.unit,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
            if (!node.delta.isNullOrEmpty()) {
                Text(
                    text = node.delta,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                )
            }
        }
    }
}

@Composable
internal fun KeyValueNodeView(node: GenUiNode.KeyValue, modifier: Modifier) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-key_value-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        node.items.forEach { item ->
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Text(
                        text = item.key,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.weight(1f),
                    )
                    val valueStyle = if (item.mono == true) {
                        GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp)
                    } else {
                        MaterialTheme.typography.bodySmall
                    }
                    Text(
                        text = item.value,
                        style = valueStyle,
                        color = colors.foreground,
                        textAlign = TextAlign.End,
                        modifier = Modifier.weight(1f),
                    )
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
            }
        }
    }
}

@Composable
internal fun TableNodeView(node: GenUiNode.Table, modifier: Modifier) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    val columnCount = node.columns.size.coerceAtLeast(1)

    BoxWithConstraints(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-table-${node.id}")
            .clip(shape)
            .border(GoatTokens.BorderWidth, colors.border, shape),
    ) {
        val (totalWidthDp, colWidthDp) = genUiTableDimensionsDp(
            columnCount = columnCount,
            availableWidthDp = maxWidth.value,
        )
        val totalWidth = totalWidthDp.dp
        val colWidth = colWidthDp.dp
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
        ) {
            Column(modifier = Modifier.width(totalWidth)) {
                if (!node.caption.isNullOrEmpty()) {
                    Text(
                        text = node.caption,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(8.dp),
                    )
                }
                Row(
                    modifier = Modifier
                        .width(totalWidth)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .background(colors.groupedCard),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    node.columns.forEach { column ->
                        Box(
                            modifier = Modifier
                                .width(colWidth)
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .padding(8.dp),
                            contentAlignment = cellAlignment(column.align),
                        ) {
                            Text(
                                text = column.label,
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foreground,
                                textAlign = cellTextAlign(column.align),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                node.rows.forEach { row ->
                    Row(
                        modifier = Modifier
                            .width(totalWidth)
                            .heightIn(min = GoatTokens.MinTouchTarget),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        node.columns.forEachIndexed { colIndex, column ->
                            Box(
                                modifier = Modifier
                                    .width(colWidth)
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .padding(8.dp),
                                contentAlignment = cellAlignment(column.align),
                            ) {
                                Text(
                                    text = row.getOrElse(colIndex) { "" },
                                    style = MaterialTheme.typography.bodySmall.copy(
                                        fontFeatureSettings = if (column.numeric == true) {
                                            GoatTokens.TabularFontFeature
                                        } else {
                                            null
                                        },
                                    ),
                                    color = colors.foreground,
                                    textAlign = cellTextAlign(column.align),
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                    }
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
                }
            }
        }
    }
}

private fun cellTextAlign(align: GenUiAlign?): TextAlign = when (align) {
    GenUiAlign.END -> TextAlign.End
    GenUiAlign.CENTER -> TextAlign.Center
    GenUiAlign.START, GenUiAlign.STRETCH, null -> TextAlign.Start
}

private fun cellAlignment(align: GenUiAlign?): Alignment = when (align) {
    GenUiAlign.END -> Alignment.CenterEnd
    GenUiAlign.CENTER -> Alignment.Center
    GenUiAlign.START, GenUiAlign.STRETCH, null -> Alignment.CenterStart
}

@Composable
internal fun CodeNodeView(
    node: GenUiNode.Code,
    textOverride: String?,
    disabled: Boolean,
    copy: GenUiCardCopy,
    modifier: Modifier,
    onCopyInline: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    val codeText = textOverride ?: node.code

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-code-${node.id}")
            .clip(shape)
            .background(colors.groupedCard)
            .border(GoatTokens.BorderWidth, colors.border, shape),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = node.language.orEmpty(),
                style = GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp),
                color = colors.foregroundMuted,
                modifier = Modifier.weight(1f),
            )
            if (node.copyable != false) {
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(8.dp))
                        .testTag("genui-code-copy-${node.id}")
                        .clickable(
                            enabled = !disabled,
                            role = Role.Button,
                            onClickLabel = copy.copyLabel,
                            onClick = { onCopyInline(codeText) },
                        )
                        .semantics { if (disabled) disabled() }
                        .padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = copy.copyLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = if (disabled) colors.foregroundMuted else colors.foreground,
                    )
                }
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(12.dp),
        ) {
            GoatSelectionContainer {
                Text(
                    text = codeText,
                    style = GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp),
                    color = colors.foreground,
                    softWrap = false,
                )
            }
        }
    }
}

@Composable
internal fun ProgressNodeView(node: GenUiNode.Progress, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val effectiveMax = if (node.max != null && node.max.isFinite() && node.max > 0.0) node.max else 100.0
    val percent = genUiProgressPercent(node.value, node.max)
    val fillFraction = genUiProgressFraction(percent)
    val rangeInfo = genUiSafeProgressRange(node.value, 0.0, effectiveMax)
    val labelText = textOverride ?: node.label.orEmpty()

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-progress-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = labelText,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = "$percent%",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(8.dp)
                .clip(RoundedCornerShape(4.dp))
                .background(colors.border)
                .semantics {
                    progressBarRangeInfo = ProgressBarRangeInfo(
                        current = rangeInfo.current,
                        range = rangeInfo.start..rangeInfo.end,
                    )
                    stateDescription = "$percent%"
                    if (labelText.isNotEmpty()) {
                        contentDescription = labelText
                    }
                },
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .fillMaxWidth(fillFraction)
                    .clip(RoundedCornerShape(4.dp))
                    .background(colors.primary),
            )
        }
    }
}

@Composable
internal fun CalloutNodeView(node: GenUiNode.Callout, textOverride: String?, modifier: Modifier) {
    val colors = GoatTheme.colors
    val isDanger = node.tone == GenUiTone.DANGER
    val shape = RoundedCornerShape(12.dp)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-callout-${node.id}")
            .clip(shape)
            .background(if (isDanger) colors.dangerSurface else colors.groupedCard)
            .border(GoatTokens.BorderWidth, if (isDanger) colors.dangerBorder else colors.border, shape)
            .semantics(mergeDescendants = true) {
                if (isDanger) {
                    liveRegion = LiveRegionMode.Assertive
                }
            }
            .padding(12.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (!node.title.isNullOrEmpty()) {
            Text(
                text = node.title,
                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                color = toneColor(node.tone, colors),
            )
        }
        Text(
            text = textOverride ?: node.body,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
        )
    }
}

@Composable
internal fun ListNodeView(node: GenUiNode.ListNode, modifier: Modifier) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-list-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        node.items.forEachIndexed { index, item ->
            val marker = when (node.style) {
                GenUiListStyle.ORDERED -> "${index + 1}."
                GenUiListStyle.CHECKLIST -> if (item.checked == true) "[x]" else "[ ]"
                GenUiListStyle.UNORDERED, null -> "-"
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = marker,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.width(32.dp),
                )
                Text(
                    text = item.text,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

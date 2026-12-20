package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.genui.GenUiAlign
import si.goat.mobile.features.richcontent.genui.GenUiDirection
import si.goat.mobile.features.richcontent.genui.GenUiEvaluatedBindings
import si.goat.mobile.features.richcontent.genui.GenUiJustify
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiSpacing
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.features.richcontent.genui.GenUiTone
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal fun gapDp(spacing: GenUiSpacing?): Dp = when (spacing) {
    GenUiSpacing.COMPACT -> 6.dp
    GenUiSpacing.RELAXED -> 16.dp
    GenUiSpacing.DEFAULT, null -> 10.dp
}

internal fun toneColor(tone: GenUiTone?, colors: GoatColorTokens): Color = when (tone) {
    GenUiTone.MUTED -> colors.foregroundMuted
    GenUiTone.INFO -> colors.focus
    GenUiTone.DANGER -> colors.danger
    GenUiTone.NEUTRAL, null -> colors.foreground
}

/**
 * Recursive Compose renderer for all 22 declarative GenUI interactive card node types.
 * Layout nodes live here; display nodes live in `GenUiDisplayNodes.kt`; interactive controls live
 * in `GenUiInputNodes.kt` and `GenUiControlNodes.kt`.
 * Mirrors RN `apps/mobile/src/features/genui/GenUiNodeView.tsx`.
 */
@Composable
fun GenUiNodeView(
    node: GenUiNode,
    evaluated: GenUiEvaluatedBindings,
    interactive: Boolean,
    copy: GenUiCardCopy,
    onStateChange: (String, GenUiStateValue) -> Unit,
    onTriggerIntent: (String) -> Unit,
    onCopyInline: (String) -> Unit,
    modifier: Modifier = Modifier,
    canTriggerIntent: ((String) -> Boolean)? = null,
) {
    if (node.id in evaluated.hiddenNodeIds) return
    val evaluatedDisabled = node.id in evaluated.disabledNodeIds
    val disabled = !interactive || evaluatedDisabled
    val textOverride = evaluated.textOverrides[node.id]

    val renderChild: @Composable (GenUiNode, Modifier) -> Unit = { child, childModifier ->
        GenUiNodeView(
            node = child,
            evaluated = evaluated,
            interactive = interactive,
            copy = copy,
            onStateChange = onStateChange,
            onTriggerIntent = onTriggerIntent,
            onCopyInline = onCopyInline,
            modifier = childModifier,
            canTriggerIntent = canTriggerIntent,
        )
    }

    when (node) {
        // --- Layout nodes (6) ---
        is GenUiNode.Stack -> StackNodeView(node, evaluated.hiddenNodeIds, modifier, renderChild)
        is GenUiNode.Grid -> GridNodeView(node, modifier, renderChild)
        is GenUiNode.Section -> SectionNodeView(node, disabled, copy, modifier, renderChild)
        is GenUiNode.Divider -> DividerNodeView(node, textOverride, modifier)
        is GenUiNode.Spacer -> Spacer(
            modifier = modifier
                .height(gapDp(node.size))
                .testTag("genui-node-spacer-${node.id}"),
        )
        is GenUiNode.Tabs -> TabsNodeView(node, evaluated, disabled, modifier, onStateChange, renderChild)

        // --- Display nodes (10) ---
        is GenUiNode.Heading -> HeadingNodeView(node, textOverride, modifier)
        is GenUiNode.Text -> TextNodeView(node, textOverride, modifier)
        is GenUiNode.Badge -> BadgeNodeView(node, textOverride, modifier)
        is GenUiNode.Metric -> MetricNodeView(node, textOverride, modifier)
        is GenUiNode.KeyValue -> KeyValueNodeView(node, modifier)
        is GenUiNode.Table -> TableNodeView(node, modifier)
        is GenUiNode.Code -> CodeNodeView(node, textOverride, disabled, copy, modifier, onCopyInline)
        is GenUiNode.Progress -> ProgressNodeView(node, textOverride, modifier)
        is GenUiNode.Callout -> CalloutNodeView(node, textOverride, modifier)
        is GenUiNode.ListNode -> ListNodeView(node, modifier)

        // --- Interactive input & action nodes (6) ---
        is GenUiNode.Button -> ButtonNodeView(
            node = node,
            textOverride = textOverride,
            interactive = interactive,
            evaluatedDisabled = evaluatedDisabled,
            modifier = modifier,
            canTriggerIntent = canTriggerIntent,
            onTriggerIntent = onTriggerIntent,
        )
        is GenUiNode.TextInput -> TextInputNodeView(
            node = node,
            evaluated = evaluated,
            disabled = disabled,
            modifier = modifier,
            canTriggerIntent = canTriggerIntent,
            onStateChange = onStateChange,
            onTriggerIntent = onTriggerIntent,
        )
        is GenUiNode.Select -> SelectNodeView(
            node = node,
            evaluated = evaluated,
            disabled = disabled,
            modifier = modifier,
            onStateChange = onStateChange,
        )
        is GenUiNode.Toggle -> ToggleNodeView(
            node = node,
            evaluated = evaluated,
            disabled = disabled,
            modifier = modifier,
            onStateChange = onStateChange,
        )
        is GenUiNode.Slider -> SliderNodeView(
            node = node,
            evaluated = evaluated,
            disabled = disabled,
            modifier = modifier,
            onStateChange = onStateChange,
        )
        is GenUiNode.RadioGroup -> RadioGroupNodeView(
            node = node,
            evaluated = evaluated,
            disabled = disabled,
            modifier = modifier,
            onStateChange = onStateChange,
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun StackNodeView(
    node: GenUiNode.Stack,
    hiddenNodeIds: Set<String>,
    modifier: Modifier,
    renderChild: @Composable (GenUiNode, Modifier) -> Unit,
) {
    val gap = gapDp(node.gap)
    val tagMod = modifier.fillMaxWidth().testTag("genui-node-stack-${node.id}")
    val visibleChildren = node.children.filter { it.id !in hiddenNodeIds }
    if (node.direction == GenUiDirection.HORIZONTAL) {
        val horizontal = when (node.justify) {
            GenUiJustify.BETWEEN -> Arrangement.SpaceBetween
            GenUiJustify.CENTER -> Arrangement.spacedBy(gap, Alignment.CenterHorizontally)
            GenUiJustify.END -> Arrangement.spacedBy(gap, Alignment.End)
            GenUiJustify.START, null -> Arrangement.spacedBy(gap)
        }
        val verticalAlign = when (node.align) {
            GenUiAlign.START -> Alignment.Top
            GenUiAlign.END -> Alignment.Bottom
            GenUiAlign.CENTER -> Alignment.CenterVertically
            GenUiAlign.STRETCH, null -> Alignment.Top
        }
        if (node.wrap == true) {
            FlowRow(
                modifier = tagMod,
                horizontalArrangement = horizontal,
                verticalArrangement = Arrangement.spacedBy(gap),
            ) {
                visibleChildren.forEach { child ->
                    renderChild(child, Modifier.align(verticalAlign))
                }
            }
        } else {
            val hasWeightedChild = visibleChildren.any { genUiNodeExpandsInRow(it) }
            val rowHorizontal = if (hasWeightedChild && node.justify == GenUiJustify.BETWEEN) {
                Arrangement.spacedBy(gap)
            } else {
                horizontal
            }
            Row(
                modifier = tagMod,
                horizontalArrangement = rowHorizontal,
                verticalAlignment = verticalAlign,
            ) {
                visibleChildren.forEach { child ->
                    val childModifier = if (genUiNodeExpandsInRow(child)) {
                        Modifier.weight(1f)
                    } else {
                        Modifier
                    }
                    renderChild(child, childModifier)
                }
            }
        }
    } else {
        val vertical = when (node.justify) {
            GenUiJustify.BETWEEN -> Arrangement.SpaceBetween
            GenUiJustify.CENTER -> Arrangement.spacedBy(gap, Alignment.CenterVertically)
            GenUiJustify.END -> Arrangement.spacedBy(gap, Alignment.Bottom)
            GenUiJustify.START, null -> Arrangement.spacedBy(gap)
        }
        val horizontalAlign = when (node.align) {
            GenUiAlign.CENTER -> Alignment.CenterHorizontally
            GenUiAlign.END -> Alignment.End
            GenUiAlign.START, GenUiAlign.STRETCH, null -> Alignment.Start
        }
        Column(
            modifier = tagMod,
            verticalArrangement = vertical,
            horizontalAlignment = horizontalAlign,
        ) {
            visibleChildren.forEach { child -> renderChild(child, Modifier) }
        }
    }
}

@Composable
private fun GridNodeView(
    node: GenUiNode.Grid,
    modifier: Modifier,
    renderChild: @Composable (GenUiNode, Modifier) -> Unit,
) {
    val windowWidthDp = LocalConfiguration.current.screenWidthDp
    val columns = genUiGridColumns(node.columns, windowWidthDp)
    val gap = gapDp(node.gap)
    val rows = remember(node.children, columns) { node.children.chunked(columns) }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-grid-${node.id}-$columns"),
        verticalArrangement = Arrangement.spacedBy(gap),
    ) {
        rows.forEach { row ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(gap),
            ) {
                row.forEach { child ->
                    Box(modifier = Modifier.weight(1f)) {
                        renderChild(child, Modifier)
                    }
                }
                repeat(columns - row.size) {
                    Spacer(modifier = Modifier.weight(1f))
                }
            }
        }
    }
}

@Composable
private fun SectionNodeView(
    node: GenUiNode.Section,
    disabled: Boolean,
    copy: GenUiCardCopy,
    modifier: Modifier,
    renderChild: @Composable (GenUiNode, Modifier) -> Unit,
) {
    val colors = GoatTheme.colors
    var collapsed by remember(node.id, node.defaultCollapsed) {
        mutableStateOf(node.defaultCollapsed == true)
    }
    val expandedDesc = stringResource(R.string.rich_details_expanded)
    val collapsedDesc = stringResource(R.string.rich_details_collapsed)

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-section-${node.id}"),
        shape = RoundedCornerShape(12.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = node.title,
                    style = MaterialTheme.typography.titleMedium.copy(fontSize = 14.sp),
                    color = colors.foreground,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { heading() },
                )
                if (node.collapsible == true) {
                    val actionLabel = if (collapsed) copy.expandLabel else copy.collapseLabel
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(12.dp))
                            .testTag("genui-section-toggle-${node.id}")
                            .clickable(
                                enabled = !disabled,
                                role = Role.Button,
                                onClickLabel = actionLabel,
                                onClick = { collapsed = !collapsed },
                            )
                            .semantics {
                                stateDescription = if (collapsed) collapsedDesc else expandedDesc
                                if (disabled) disabled()
                            }
                            .padding(horizontal = 12.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = actionLabel,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            if (!collapsed) {
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    node.children.forEach { child -> renderChild(child, Modifier) }
                }
            }
        }
    }
}

@Composable
private fun DividerNodeView(
    node: GenUiNode.Divider,
    textOverride: String?,
    modifier: Modifier,
) {
    val colors = GoatTheme.colors
    val labelText = if (node.label != null) (textOverride ?: node.label) else textOverride
    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(GoatTokens.MinTouchTarget)
            .testTag("genui-node-divider-${node.id}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
        if (!labelText.isNullOrEmpty()) {
            Text(
                text = labelText,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
            )
            HorizontalDivider(
                modifier = Modifier.weight(1f),
                thickness = GoatTokens.BorderWidth,
                color = colors.border,
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TabsNodeView(
    node: GenUiNode.Tabs,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    onStateChange: (String, GenUiStateValue) -> Unit,
    renderChild: @Composable (GenUiNode, Modifier) -> Unit,
) {
    val colors = GoatTheme.colors
    val firstTabId = node.tabs.firstOrNull()?.id.orEmpty()
    var localTab by remember(node.id, firstTabId) { mutableStateOf(firstTabId) }
    val boundId = node.stateKey?.let { (evaluated.values[it] as? GenUiStateValue.Str)?.value }
    val activeTabId = when {
        boundId != null && node.tabs.any { it.id == boundId } -> boundId
        node.tabs.any { it.id == localTab } -> localTab
        else -> firstTabId
    }
    val activeTab = node.tabs.firstOrNull { it.id == activeTabId } ?: node.tabs.firstOrNull()

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-tabs-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        FlowRow(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(12.dp))
                .background(colors.groupedCard)
                .padding(4.dp)
                .selectableGroup(),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            node.tabs.forEach { tab ->
                val isSelected = tab.id == activeTabId
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(8.dp))
                        .background(if (isSelected) colors.card else Color.Transparent)
                        .testTag("genui-tab-${node.id}-${tab.id}")
                        .selectable(
                            selected = isSelected,
                            enabled = !disabled,
                            role = Role.Tab,
                            onClick = {
                                localTab = tab.id
                                if (node.stateKey != null) {
                                    onStateChange(node.stateKey, GenUiStateValue.Str(tab.id))
                                }
                            },
                        )
                        .semantics { if (disabled) disabled() }
                        .padding(horizontal = 12.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = tab.label,
                        style = MaterialTheme.typography.labelMedium.copy(
                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = if (isSelected) colors.foreground else colors.foregroundMuted,
                    )
                }
            }
        }
        if (activeTab != null) {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                activeTab.children.forEach { child -> renderChild(child, Modifier) }
            }
        }
    }
}

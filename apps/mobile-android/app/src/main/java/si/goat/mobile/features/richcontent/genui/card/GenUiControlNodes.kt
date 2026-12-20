package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.richcontent.genui.GenUiEvaluatedBindings
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

@Composable
internal fun ToggleNodeView(
    node: GenUiNode.Toggle,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    onStateChange: (String, GenUiStateValue) -> Unit,
) {
    val colors = GoatTheme.colors
    val key = evaluated.valueKeyByNodeId[node.id] ?: node.stateKey
    val checked = (evaluated.values[key] as? GenUiStateValue.Bool)?.value == true

    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .testTag("genui-node-toggle-${node.id}")
            .toggleable(
                value = checked,
                enabled = !disabled,
                role = Role.Switch,
                onValueChange = { next -> onStateChange(key, GenUiStateValue.Bool(next)) },
            )
            .semantics { if (disabled) disabled() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = node.label,
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
            )
            if (!node.description.isNullOrEmpty()) {
                Text(
                    text = node.description,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        Box(
            modifier = Modifier
                .size(width = 56.dp, height = 32.dp)
                .clip(CircleShape)
                .background(if (checked) colors.switchActiveTrack else colors.switchInactiveTrack)
                .border(GoatTokens.BorderWidth, if (checked) colors.primary else colors.border, CircleShape)
                .padding(4.dp),
            contentAlignment = if (checked) Alignment.CenterEnd else Alignment.CenterStart,
        ) {
            Box(
                modifier = Modifier
                    .size(20.dp)
                    .clip(CircleShape)
                    .background(if (checked) colors.switchActiveThumb else colors.switchInactiveThumb),
            )
        }
    }
}

@Composable
internal fun SliderNodeView(
    node: GenUiNode.Slider,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    onStateChange: (String, GenUiStateValue) -> Unit,
) {
    val colors = GoatTheme.colors
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    val key = evaluated.valueKeyByNodeId[node.id] ?: node.stateKey
    val raw = evaluated.values[key]
    val value = genUiSliderDisplayValue(raw, node.min, node.max)
    val fraction = genUiSliderFraction(value, node.min, node.max)
    val rangeInfo = genUiSafeProgressRange(value, node.min, node.max)
    val formattedValue = "${formatGenUiNumber(value)}${node.unit.orEmpty()}"

    val currentValue by rememberUpdatedState(value)
    val currentDisabled by rememberUpdatedState(disabled)
    val currentOnStateChange by rememberUpdatedState(onStateChange)

    fun commitNext(next: Double) {
        if (currentDisabled || !next.isFinite()) return
        if (next != currentValue) {
            currentOnStateChange(key, GenUiStateValue.Number(next))
        }
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-slider-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = node.label,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = formattedValue,
                style = MaterialTheme.typography.labelMedium.copy(
                    fontWeight = FontWeight.SemiBold,
                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                ),
                color = colors.foreground,
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard)
                    .testTag("genui-slider-dec-${node.id}")
                    .clickable(
                        enabled = !disabled,
                        role = Role.Button,
                        onClickLabel = "${node.label} -",
                        onClick = { commitNext(genUiSliderStepBy(currentValue, -1, node.min, node.max, node.step)) },
                    )
                    .semantics {
                        contentDescription = "${node.label} -"
                        if (disabled) disabled()
                    },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "-",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            }

            Box(
                modifier = Modifier
                    .weight(1f)
                    .height(GoatTokens.MinTouchTarget)
                    .testTag("genui-slider-track-${node.id}")
                    .padding(horizontal = 4.dp)
                    .pointerInput(node.id, node.min, node.max, node.step, rtl) {
                        detectTapGestures { offset ->
                            if (!currentDisabled && size.width > 0) {
                                val rawFraction = (offset.x / size.width.toFloat()).let { f ->
                                    if (f.isFinite()) f.coerceIn(0f, 1f) else 0f
                                }
                                val directed = if (rtl) 1f - rawFraction else rawFraction
                                commitNext(genUiSliderValueForFraction(directed, node.min, node.max, node.step))
                            }
                        }
                    }
                    .semantics {
                        contentDescription = node.label
                        stateDescription = formattedValue
                        progressBarRangeInfo = ProgressBarRangeInfo(
                            current = rangeInfo.current,
                            range = rangeInfo.start..rangeInfo.end,
                        )
                        if (disabled) {
                            disabled()
                        } else {
                            setProgress { target ->
                                val next = if (rangeInfo.isNormalized) {
                                    genUiSliderValueForFraction(target, node.min, node.max, node.step)
                                } else {
                                    genUiSliderStepValue(target.toDouble(), node.min, node.max, node.step)
                                }
                                commitNext(next)
                                true
                            }
                            customActions = listOf(
                                CustomAccessibilityAction("increment") {
                                    commitNext(genUiSliderStepBy(currentValue, +1, node.min, node.max, node.step))
                                    true
                                },
                                CustomAccessibilityAction("decrement") {
                                    commitNext(genUiSliderStepBy(currentValue, -1, node.min, node.max, node.step))
                                    true
                                },
                            )
                        }
                    },
                contentAlignment = Alignment.CenterStart,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(8.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(colors.border),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .fillMaxWidth(fraction)
                            .clip(RoundedCornerShape(4.dp))
                            .background(colors.primary),
                    )
                }
            }

            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(12.dp))
                    .background(colors.groupedCard)
                    .testTag("genui-slider-inc-${node.id}")
                    .clickable(
                        enabled = !disabled,
                        role = Role.Button,
                        onClickLabel = "${node.label} +",
                        onClick = { commitNext(genUiSliderStepBy(currentValue, +1, node.min, node.max, node.step)) },
                    )
                    .semantics {
                        contentDescription = "${node.label} +"
                        if (disabled) disabled()
                    },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "+",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            }
        }
    }
}

@Composable
internal fun RadioGroupNodeView(
    node: GenUiNode.RadioGroup,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    onStateChange: (String, GenUiStateValue) -> Unit,
) {
    val colors = GoatTheme.colors
    val key = evaluated.valueKeyByNodeId[node.id] ?: node.stateKey
    val raw = (evaluated.values[key] as? GenUiStateValue.Str)?.value
    val selected = raw ?: node.options.firstOrNull()?.value.orEmpty()

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-radio_group-${node.id}")
            .selectableGroup(),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = node.label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        node.options.forEach { option ->
            val checked = option.value == selected
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clip(RoundedCornerShape(12.dp))
                    .testTag("genui-radio-${node.id}-${option.value}")
                    .selectable(
                        selected = checked,
                        enabled = !disabled,
                        role = Role.RadioButton,
                        onClick = { onStateChange(key, GenUiStateValue.Str(option.value)) },
                    )
                    .semantics { if (disabled) disabled() }
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(20.dp)
                        .clip(CircleShape)
                        .border(
                            GoatTokens.BorderWidth,
                            if (checked) colors.primary else colors.border,
                            CircleShape,
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (checked) {
                        Box(
                            modifier = Modifier
                                .size(12.dp)
                                .clip(CircleShape)
                                .background(colors.primary),
                        )
                    }
                }
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = option.label,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                    if (!option.description.isNullOrEmpty()) {
                        Text(
                            text = option.description,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
        }
    }
}

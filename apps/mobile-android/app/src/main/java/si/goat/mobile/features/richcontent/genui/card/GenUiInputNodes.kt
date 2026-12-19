package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.genui.GenUiButtonVariant
import si.goat.mobile.features.richcontent.genui.GenUiEvaluatedBindings
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun ButtonNodeView(
    node: GenUiNode.Button,
    textOverride: String?,
    interactive: Boolean,
    evaluatedDisabled: Boolean,
    modifier: Modifier,
    canTriggerIntent: ((String) -> Boolean)?,
    onTriggerIntent: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val canTrigger = canTriggerIntent?.invoke(node.intentId) ?: true
    val isDisabled = genUiButtonDisabled(
        interactive = interactive,
        evaluatedDisabled = evaluatedDisabled,
        nodeDisabled = node.disabled,
        canTrigger = canTrigger,
    )
    val shape = RoundedCornerShape(12.dp)
    val variant = node.variant ?: GenUiButtonVariant.SECONDARY

    val containerColor: Color
    val borderColor: Color
    val labelColor: Color
    val labelWeight: FontWeight
    if (isDisabled) {
        containerColor = colors.groupedCard
        borderColor = colors.border
        labelColor = colors.foregroundMuted
        labelWeight = FontWeight.Medium
    } else {
        when (variant) {
            GenUiButtonVariant.PRIMARY -> {
                containerColor = colors.primary
                borderColor = colors.primary
                labelColor = colors.onPrimary
                labelWeight = FontWeight.SemiBold
            }
            GenUiButtonVariant.DANGER -> {
                containerColor = colors.card
                borderColor = colors.dangerBorder
                labelColor = colors.danger
                labelWeight = FontWeight.SemiBold
            }
            GenUiButtonVariant.GHOST -> {
                containerColor = Color.Transparent
                borderColor = Color.Transparent
                labelColor = colors.foreground
                labelWeight = FontWeight.Medium
            }
            GenUiButtonVariant.SECONDARY -> {
                containerColor = colors.secondarySurface
                borderColor = colors.border
                labelColor = colors.onSecondarySurface
                labelWeight = FontWeight.Medium
            }
        }
    }

    Box(
        modifier = modifier
            .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
            .testTag("genui-node-button-${node.id}")
            .alpha(if (isDisabled) 0.6f else 1f)
            .clip(shape)
            .background(containerColor)
            .border(GoatTokens.BorderWidth, borderColor, shape)
            .clickable(
                enabled = !isDisabled,
                role = Role.Button,
                onClick = { onTriggerIntent(node.intentId) },
            )
            .semantics { if (isDisabled) disabled() }
            .padding(horizontal = 16.dp, vertical = 10.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = textOverride ?: node.label,
            style = MaterialTheme.typography.labelLarge.copy(fontWeight = labelWeight),
            color = labelColor,
        )
    }
}

@Composable
internal fun TextInputNodeView(
    node: GenUiNode.TextInput,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    canTriggerIntent: ((String) -> Boolean)?,
    onStateChange: (String, GenUiStateValue) -> Unit,
    onTriggerIntent: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val key = evaluated.valueKeyByNodeId[node.id] ?: node.stateKey
    val text = genUiTextInputDisplayValue(evaluated.values[key])
    val multiline = node.multiline == true
    val submitIntentId = node.submitIntentId
    val canSubmit = genUiShouldSubmitTextInput(
        multiline = node.multiline,
        submitIntentId = submitIntentId,
        disabled = disabled,
        canTrigger = submitIntentId?.let { canTriggerIntent?.invoke(it) ?: true } ?: false,
    )
    val submitHandler = {
        if (canSubmit && submitIntentId != null) {
            onTriggerIntent(submitIntentId)
        }
    }
    val fieldShape = RoundedCornerShape(16.dp)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-text_input-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = node.label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        BasicTextField(
            value = text,
            onValueChange = { next ->
                if (!disabled) {
                    onStateChange(key, GenUiStateValue.Str(next))
                }
            },
            enabled = !disabled,
            singleLine = !multiline,
            textStyle = MaterialTheme.typography.bodyLarge.copy(
                color = if (disabled) colors.foregroundMuted else colors.foreground,
            ),
            cursorBrush = SolidColor(colors.foreground),
            keyboardOptions = KeyboardOptions(
                imeAction = if (!multiline && submitIntentId != null) ImeAction.Send else ImeAction.Default,
            ),
            keyboardActions = KeyboardActions(
                onSend = { submitHandler() },
                onDone = { submitHandler() },
            ),
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = if (multiline) 96.dp else GoatTokens.MinTouchTarget)
                .testTag("genui-text_input-field-${node.id}")
                .clip(fieldShape)
                .background(colors.card)
                .border(GoatTokens.BorderWidth, colors.border, fieldShape)
                .semantics {
                    contentDescription = node.label
                    if (disabled) disabled()
                },
            decorationBox = { innerTextField ->
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = if (multiline) 96.dp else GoatTokens.MinTouchTarget)
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                    contentAlignment = if (multiline) Alignment.TopStart else Alignment.CenterStart,
                ) {
                    if (text.isEmpty() && !node.placeholder.isNullOrEmpty()) {
                        Text(
                            text = node.placeholder,
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundTertiary,
                        )
                    }
                    innerTextField()
                }
            },
        )
    }
}

@Composable
internal fun SelectNodeView(
    node: GenUiNode.Select,
    evaluated: GenUiEvaluatedBindings,
    disabled: Boolean,
    modifier: Modifier,
    onStateChange: (String, GenUiStateValue) -> Unit,
) {
    val colors = GoatTheme.colors
    val key = evaluated.valueKeyByNodeId[node.id] ?: node.stateKey
    var open by remember(node.id) { mutableStateOf(false) }
    val rawValue = (evaluated.values[key] as? GenUiStateValue.Str)?.value
    val selected = if (rawValue != null && node.options.any { it.value == rawValue }) {
        rawValue
    } else {
        node.options.firstOrNull()?.value.orEmpty()
    }
    val selectedOption = node.options.firstOrNull { it.value == selected } ?: node.options.firstOrNull()
    val expandedDesc = stringResource(R.string.rich_details_expanded)
    val collapsedDesc = stringResource(R.string.rich_details_collapsed)
    val shape = RoundedCornerShape(12.dp)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .testTag("genui-node-select-${node.id}"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = node.label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
        )
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("genui-select-trigger-${node.id}")
                .clip(shape)
                .background(colors.card)
                .border(GoatTokens.BorderWidth, colors.border, shape)
                .clickable(
                    enabled = !disabled,
                    role = Role.Button,
                    onClickLabel = node.label,
                    onClick = { open = !open },
                )
                .semantics {
                    stateDescription = if (open) expandedDesc else collapsedDesc
                    if (disabled) disabled()
                }
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = selectedOption?.label.orEmpty(),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = if (open) "-" else "+",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
        }
        if (open && !disabled) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(shape)
                    .background(colors.card)
                    .border(GoatTokens.BorderWidth, colors.border, shape),
            ) {
                node.options.forEach { option ->
                    val isSelected = option.value == selected
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .testTag("genui-select-option-${node.id}-${option.value}")
                            .background(if (isSelected) colors.groupedCard else colors.card)
                            .selectable(
                                selected = isSelected,
                                enabled = !disabled,
                                role = Role.RadioButton,
                                onClick = {
                                    onStateChange(key, GenUiStateValue.Str(option.value))
                                    open = false
                                },
                            )
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Text(
                            text = option.label,
                            style = MaterialTheme.typography.bodyMedium,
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
}

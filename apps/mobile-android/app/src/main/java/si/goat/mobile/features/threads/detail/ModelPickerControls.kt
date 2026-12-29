package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection

@Composable
internal fun PickerDropdownMenu(
    expanded: Boolean,
    onDismissRequest: () -> Unit,
    cornerRadius: Dp = 14.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismissRequest,
        shape = RoundedCornerShape(cornerRadius),
        containerColor = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        content = content,
    )
}

/** A speed or mode in the phone's language. A name that this app does not know stays as the computer wrote it. */
@Composable
internal fun pickerChoiceLabel(choice: String): String =
    if (ComposerModeSemantics.isPersistent(choice)) stringResource(R.string.b30_picker_persistent) else appCopy().phrase(choice)

/** The heading of the effort rail. */
@Composable
internal fun pickerEffortTitle(picker: ModelPickerState, model: ComposerModelOption?): String {
    val title = picker.effortTitle(model)
    return when {
        title in ModelPickerState.effortSteps(model) -> effortLevelText(title)
        title == NO_REASONING -> stringResource(R.string.b30_picker_effort)
        else -> pickerChoiceLabel(title)
    }
}

@Composable
internal fun PickerMenuSectionHeader(text: String, verticalPadding: Dp = 6.dp) {
    Text(
        text = text,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Medium,
        color = GoatTheme.colors.foregroundTertiary,
        modifier = Modifier.padding(horizontal = 16.dp, vertical = verticalPadding),
    )
}

@Composable
internal fun PickerCheckMenuItem(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    leadingIcon: ImageVector? = null,
    subtitle: String? = null,
) {
    val colors = GoatTheme.colors
    DropdownMenuItem(
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontWeight = if (subtitle != null) FontWeight.SemiBold else MaterialTheme.typography.bodyMedium.fontWeight,
                    ),
                    color = colors.foreground,
                )
                if (!subtitle.isNullOrBlank()) {
                    Text(
                        text = subtitle,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        color = colors.foregroundMuted,
                    )
                }
            }
        },
        leadingIcon = leadingIcon?.let { icon ->
            {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = colors.foreground,
                    modifier = Modifier.size(16.dp),
                )
            }
        },
        trailingIcon = if (selected) {
            {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = appCopy()("Selected"),
                    tint = colors.foreground,
                    modifier = Modifier.size(16.dp),
                )
            }
        } else {
            null
        },
        onClick = onClick,
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    )
}

@Composable
internal fun EffortSliderDeckRow(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    steps: List<String>,
    showLabels: Boolean,
    onEffort: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val hasPersistence = ModelPickerState.persistenceSource(model) != PersistenceSource.NONE
    val persistentOn = ModelPickerState.isPersistent(draft)
    val switchLabel = stringResource(R.string.b30_picker_persistence_mode)
    val switchState = stringResource(if (persistentOn) R.string.b30_picker_on else R.string.b30_picker_off)
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Box(modifier = Modifier.weight(1f)) {
            val isOnFallback = !persistentOn && steps.none { it.equals(draft.effort, ignoreCase = true) }
            PickerEffortRail(
                steps = steps,
                selected = if (persistentOn) "" else ModelPickerState.displayedEffort(draft, model),
                dimmed = persistentOn,
                showLabels = showLabels,
                commitsCurrentStep = isOnFallback,
                onSelect = onEffort,
            )
        }
        if (hasPersistence) {
            Box(
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .clickable(role = Role.Switch, onClick = onTogglePersistent)
                    .semantics {
                        contentDescription = switchLabel
                        stateDescription = switchState
                    },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .size(34.dp)
                        .clip(CircleShape)
                        .background(if (persistentOn) colors.primary else colors.groupedCard)
                        .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.AllInclusive,
                        contentDescription = null,
                        tint = if (persistentOn) colors.onPrimary else colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }
    }
}

@Composable
internal fun SpeedCornerButton(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val speedChoices = ModelPickerState.speedModes(model)
    if (speedChoices.isEmpty()) {
        Spacer(modifier = Modifier.size(GoatTokens.MinTouchTarget))
        return
    }
    var expanded by remember { mutableStateOf(false) }
    val bolts = ComposerModeSemantics.speedBolts(draft.mode)
    val speedActive = bolts > 0
    Box {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Box(
                modifier = Modifier
                    .size(34.dp)
                    .clip(CircleShape)
                    .background(if (speedActive) colors.groupedCard else androidx.compose.ui.graphics.Color.Transparent),
                contentAlignment = Alignment.Center,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(
                        imageVector = Icons.Rounded.Bolt,
                        contentDescription = stringResource(R.string.b30_picker_speed, pickerChoiceLabel(draft.mode)),
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                    if (bolts >= 2) {
                        Icon(
                            imageVector = Icons.Rounded.Bolt,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp).offset(x = (-6).dp),
                        )
                    }
                }
            }
        }
        PickerDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            speedChoices.forEach { choice ->
                PickerCheckMenuItem(
                    label = pickerChoiceLabel(choice),
                    selected = choice == draft.mode,
                    onClick = {
                        expanded = false
                        onMode(choice)
                    },
                )
            }
        }
    }
}

@Composable
internal fun OptionsCornerButton(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val entries = ModelPickerState.optionEntries(model)
    val persistentOn = ModelPickerState.isPersistent(draft)
    val selectedRuntime = ComposerRuntimeMode.fromRaw(draft.runtimeMode) ?: ComposerRuntimeMode.DEFAULT
    val hasNonDefaultOption = persistentOn ||
        selectedRuntime != ComposerRuntimeMode.DEFAULT ||
        ModelPickerState.optionsSummary(draft, model) != null
    var expanded by remember { mutableStateOf(false) }

    Box {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier.size(GoatTokens.MinTouchTarget),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Rounded.Tune,
                    contentDescription = stringResource(R.string.b30_picker_options),
                    tint = colors.foreground,
                    modifier = Modifier.size(18.dp),
                )
                if (hasNonDefaultOption) {
                    Box(
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .offset(x = 3.dp, y = (-2).dp)
                            .size(5.dp)
                            .clip(CircleShape)
                            .background(colors.foreground),
                    )
                }
            }
        }
        PickerDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            if (entries.isNotEmpty()) {
                PickerMenuSectionHeader(stringResource(R.string.b30_picker_options))
                entries.forEach { entry ->
                    PickerCheckMenuItem(
                        label = pickerChoiceLabel(entry.label),
                        selected = if (entry.persistent) persistentOn else !persistentOn && entry.label == draft.mode,
                        leadingIcon = if (entry.persistent) Icons.Rounded.AllInclusive else null,
                        onClick = {
                            expanded = false
                            if (entry.persistent) onTogglePersistent() else onMode(entry.label)
                        },
                    )
                }
                HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
            }
            PickerMenuSectionHeader(ComposerCopy.runtimeSectionHeader())
            PICKER_RUNTIME_MODES.forEach { mode ->
                val parsedMode = ComposerRuntimeMode.fromRaw(mode)
                PickerCheckMenuItem(
                    label = parsedMode?.label() ?: mode,
                    subtitle = parsedMode?.detail(),
                    selected = parsedMode == selectedRuntime || mode == draft.runtimeMode,
                    onClick = {
                        expanded = false
                        onRuntimeMode(mode)
                    },
                )
            }
        }
    }
}

@Composable
internal fun PickerSettingsFooter(
    model: ComposerModelOption?,
    draft: ComposerSelection,
    onMode: (String) -> Unit,
    onRuntimeMode: (String) -> Unit,
    onTogglePersistent: () -> Unit,
) {
    val colors = GoatTheme.colors
    val entries = ModelPickerState.optionEntries(model)
    val speedChoices = ModelPickerState.speedModes(model)
    val nonSpeedEntries = entries.filterNot { it.label in speedChoices }
    val showLeftSpeed = speedChoices.isNotEmpty()
    val showLeftOptions = nonSpeedEntries.size > 1 || nonSpeedEntries.any { it.persistent }
    val summary = ModelPickerState.optionsSummary(draft, model)
    var speedExpanded by remember { mutableStateOf(false) }
    var optionsExpanded by remember { mutableStateOf(false) }
    var runtimeExpanded by remember { mutableStateOf(false) }

    Column(modifier = Modifier.fillMaxWidth()) {
        HorizontalDivider(thickness = 0.5.dp, color = colors.divider)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            if (showLeftSpeed || showLeftOptions) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (showLeftSpeed) {
                        val currentSpeed = speedChoices.firstOrNull { it == draft.mode } ?: speedChoices.first()
                        Box {
                            FooterMenuTrigger(
                                label = pickerChoiceLabel(currentSpeed),
                                leadingIcon = Icons.Rounded.Bolt,
                                trailingIcon = Icons.Rounded.ExpandMore,
                                semanticsLabel = stringResource(R.string.b30_picker_speed, pickerChoiceLabel(currentSpeed)),
                                onClick = { speedExpanded = true },
                            )
                            PickerDropdownMenu(expanded = speedExpanded, onDismissRequest = { speedExpanded = false }) {
                                speedChoices.forEach { choice ->
                                    PickerCheckMenuItem(
                                        label = pickerChoiceLabel(choice),
                                        selected = choice == draft.mode,
                                        onClick = {
                                            speedExpanded = false
                                            onMode(choice)
                                        },
                                    )
                                }
                            }
                        }
                    }
                    if (showLeftOptions) {
                        val nonSpeedSummary = summary?.takeUnless { it in speedChoices }
                        Box {
                            FooterMenuTrigger(
                                label = nonSpeedSummary?.let { pickerChoiceLabel(it) } ?: stringResource(R.string.b30_picker_options),
                                leadingIcon = null,
                                trailingIcon = Icons.Rounded.ExpandMore,
                                semanticsLabel = null,
                                onClick = { optionsExpanded = true },
                            )
                            PickerDropdownMenu(expanded = optionsExpanded, onDismissRequest = { optionsExpanded = false }) {
                                val persistentOn = ModelPickerState.isPersistent(draft)
                                nonSpeedEntries.forEach { entry ->
                                    PickerCheckMenuItem(
                                        label = pickerChoiceLabel(entry.label),
                                        selected = if (entry.persistent) persistentOn else !persistentOn && entry.label == draft.mode,
                                        onClick = {
                                            optionsExpanded = false
                                            if (entry.persistent) onTogglePersistent() else onMode(entry.label)
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            } else {
                Spacer(modifier = Modifier.width(1.dp))
            }

            // Right-aligned runtime permission control (shield-check + localized mode label).
            Box {
                val selectedRuntime = ComposerRuntimeMode.fromRaw(draft.runtimeMode) ?: ComposerRuntimeMode.DEFAULT
                FooterMenuTrigger(
                    label = selectedRuntime.label(),
                    leadingIcon = Icons.Outlined.VerifiedUser,
                    trailingIcon = Icons.Rounded.KeyboardArrowDown,
                    semanticsLabel = ComposerCopy.runtimeA11y(draft.runtimeMode),
                    spacing = 5.dp,
                    trailingSize = 15.dp,
                    onClick = { runtimeExpanded = true },
                )
                PickerDropdownMenu(expanded = runtimeExpanded, onDismissRequest = { runtimeExpanded = false }) {
                    PICKER_RUNTIME_MODES.forEach { mode ->
                        val parsedMode = ComposerRuntimeMode.fromRaw(mode)
                        PickerCheckMenuItem(
                            label = parsedMode?.label() ?: mode,
                            subtitle = parsedMode?.detail(),
                            selected = parsedMode == selectedRuntime || mode == draft.runtimeMode,
                            onClick = {
                                runtimeExpanded = false
                                onRuntimeMode(mode)
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun FooterMenuTrigger(
    label: String,
    leadingIcon: ImageVector?,
    trailingIcon: ImageVector,
    semanticsLabel: String?,
    spacing: Dp = 4.dp,
    trailingSize: Dp = 16.dp,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(10.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp)
            .then(
                if (semanticsLabel != null) {
                    Modifier.semantics { contentDescription = semanticsLabel }
                } else {
                    Modifier
                },
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(spacing),
    ) {
        if (leadingIcon != null) {
            Icon(
                imageVector = leadingIcon,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
        }
        Text(
            text = label,
            fontSize = 13.sp,
            lineHeight = 18.sp,
            fontWeight = FontWeight.Medium,
            color = colors.foregroundMuted,
            maxLines = 1,
        )
        Icon(
            imageVector = trailingIcon,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(trailingSize),
        )
    }
}

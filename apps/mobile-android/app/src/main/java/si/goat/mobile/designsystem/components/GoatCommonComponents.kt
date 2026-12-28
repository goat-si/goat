package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

/**
 * Pill search field built on [BasicTextField] with leading search icon and trailing clear action.
 *
 * Mirrors iOS `WorkspaceSearchField` (`WorkspaceTabHeader.swift:159-212`): 48dp height
 * ([GoatLayout.SearchFieldHeight]), 24dp radius ([GoatRadius.SearchField]), `card` fill, 1dp
 * `border`, 18dp `iconMuted` search glyph, and [GoatType.Input] text.
 * Android deviations: a focus-ink border while focused, the whole pill focusing the editor on tap,
 * [ImeAction.Search] clearing focus on submit, a 48dp ripple clear button,
 * and exposes [placeholder] as `contentDescription` on the text field node while keeping outer
 * padding with the caller. [onSubmit] also runs when the keyboard's search key is pressed.
 */
@Composable
fun GoatSearchField(
    query: String,
    placeholder: String,
    onQueryChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    autoFocus: Boolean = false,
    onSubmit: () -> Unit = {},
) {
    val colors = GoatTheme.colors
    val focusManager = LocalFocusManager.current
    val shape = RoundedCornerShape(GoatRadius.SearchField)
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val focusRequester = remember { FocusRequester() }
    if (autoFocus) {
        // RN and iOS WorkspaceSearchField focus the field when it appears (WorkspaceTabHeader.swift:220-222).
        LaunchedEffect(Unit) { focusRequester.requestFocusWhenShown() }
    }

    // The whole pill is the text field's decoration, so a tap anywhere outside the clear button
    // focuses the editor; the focused border uses the focus ink like the trunk field did.
    BasicTextField(
        value = query,
        onValueChange = onQueryChange,
        singleLine = true,
        textStyle = GoatType.Input.copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.focus),
        // Search terms are names and paths: no autocorrect (RN WorkspaceSearchField.tsx:56-57).
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onSearch = { focusManager.clearFocus(); onSubmit() }),
        interactionSource = interactionSource,
        modifier = modifier
            .fillMaxWidth()
            .focusRequester(focusRequester)
            .heightIn(min = GoatLayout.SearchFieldHeight)
            .semantics { contentDescription = placeholder },
        decorationBox = { innerTextField ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatLayout.SearchFieldHeight)
                    .clip(shape)
                    .background(colors.card, shape)
                    .border(GoatLayout.BorderWidth, if (focused) colors.focus else colors.border, shape)
                    .padding(start = 16.dp, end = if (query.isEmpty()) 16.dp else 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Search,
                    contentDescription = null,
                    tint = colors.iconMuted,
                    modifier = Modifier.size(GoatLayout.HeaderIconSize),
                )
                Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (query.isEmpty()) {
                        Text(
                            text = placeholder,
                            style = GoatType.Input,
                            color = colors.iconMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    innerTextField()
                }
                if (query.isNotEmpty()) {
                    val clearSearch = stringResource(R.string.fleet_clear)
                    Box(
                        modifier = Modifier
                            .size(GoatLayout.MinTouchTarget)
                            .clip(CircleShape)
                            .semantics { contentDescription = clearSearch }
                            .clickable(role = Role.Button, onClick = { onQueryChange("") }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Cancel,
                            contentDescription = null,
                            tint = colors.iconMuted,
                            modifier = Modifier.size(GoatLayout.HeaderIconSize),
                        )
                    }
                }
            }
        },
    )
}

/**
 * Neutral-ink selectable filter capsule with optional tabular count.
 *
 * Mirrors iOS `GoatFilterChip` (`GoatChromeComponents.swift:531-593`) and
 * `GoatChromeStyleResolver.filterChip` (`GoatChromeComponents.swift:144-168`): capsule shape,
 * 13dp x 8dp padding, `primary`/`onPrimary` without border when selected, `groupedCard` + 1dp
 * `border`/`foreground` when unselected.
 * Android deviations: keeps the existing `GoatFilterPill` signature, enforces the 48dp minimum
 * touch target (iOS uses 44pt), uses [Role.Tab] selectable semantics, and keeps platform ripple.
 */
@Composable
fun GoatFilterPill(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    count: Int? = null,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    // Disabled: the recessed screen fill with muted ink (iOS filterChip, GoatChromeComponents.swift:144-168).
    val container = when {
        !enabled -> colors.screen
        selected -> colors.primary
        else -> colors.groupedCard
    }
    val content = when {
        !enabled -> colors.iconMuted
        selected -> colors.onPrimary
        else -> colors.foreground
    }

    Box(
        modifier = modifier
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .selectable(
                selected = selected,
                enabled = enabled,
                role = Role.Tab,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .background(container, CircleShape)
                .then(
                    if (selected && enabled) {
                        Modifier
                    } else {
                        Modifier.border(GoatLayout.BorderWidth, colors.border, CircleShape)
                    },
                )
                .padding(horizontal = 13.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Text(
                text = label,
                style = GoatType.Pill,
                color = content,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (count != null) {
                Text(
                    text = count.toString(),
                    style = GoatType.Badge,
                    color = content,
                    maxLines = 1,
                )
            }
        }
    }
}

/**
 * Compact semantic status capsule with an optional leading dot.
 *
 * Mirrors the capsule badge proportions of iOS `GoatCardRouteBadge`
 * (`WorkspaceCardPrimitives.swift:320-345`) and `GoatRouteBadge`
 * (`GoatChromeComponents.swift:606-635`) using [GoatType.Badge] (12sp tabular numerals).
 * Android keeps the existing caller-driven color parameters.
 */
@Composable
fun GoatSemanticBadge(
    label: String,
    containerColor: Color,
    contentColor: Color,
    modifier: Modifier = Modifier,
    dotColor: Color? = null,
) {
    Row(
        modifier = modifier
            .clip(CircleShape)
            .background(containerColor, CircleShape)
            .padding(horizontal = 9.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        if (dotColor != null) {
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .clip(CircleShape)
                    .background(dotColor, CircleShape),
            )
        }
        Text(
            text = label,
            style = GoatType.Badge,
            color = contentColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Inline status/feedback banner with optional capsule text action and borderless dismiss button.
 *
 * Mirrors iOS card corner and border geometry (`GoatTokens.swift:191, :226`) and borderless
 * capsule action rhythm (`WorkspaceCardPrimitives.swift:168-217`).
 * Android deviations: preserves the existing `GoatFeedbackBanner` signature and uses 48dp ripple
 * targets for both action and dismiss controls without Material `TextButton` or `IconButton`.
 */
@Composable
fun GoatFeedbackBanner(
    message: String,
    isWarning: Boolean = false,
    isDanger: Boolean = false,
    actionLabel: String? = null,
    onAction: (() -> Unit)? = null,
    onDismiss: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val container = when {
        isDanger -> colors.dangerSurface
        isWarning -> colors.warningSurface
        else -> colors.groupedCard
    }
    val borderColor = when {
        isDanger -> colors.dangerBorder
        isWarning -> colors.warningBorder
        else -> colors.border
    }
    val textColor = when {
        isDanger -> colors.danger
        isWarning -> colors.warning
        else -> colors.foreground
    }
    val shape = RoundedCornerShape(GoatRadius.Card)

    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(container, shape)
            .border(GoatLayout.BorderWidth, borderColor, shape)
            .padding(
                start = 14.dp,
                end = if (onDismiss != null) 4.dp else 14.dp,
                top = 6.dp,
                bottom = 6.dp,
            ),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = message,
            style = GoatType.Caption,
            color = textColor,
            modifier = Modifier
                .weight(1f)
                .padding(vertical = 4.dp),
        )
        if (actionLabel != null && onAction != null) {
            Box(
                modifier = Modifier
                    .sizeIn(
                        minWidth = GoatLayout.MinTouchTarget,
                        minHeight = GoatLayout.MinTouchTarget,
                    )
                    .clip(CircleShape)
                    .clickable(
                        role = Role.Button,
                        onClick = onAction,
                    )
                    .padding(horizontal = 14.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = actionLabel,
                    style = GoatType.Pill,
                    color = textColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (onDismiss != null) {
            val dismiss = stringResource(R.string.action_dismiss)
            Box(
                modifier = Modifier
                    .size(GoatLayout.MinTouchTarget)
                    .clip(CircleShape)
                    .semantics { contentDescription = dismiss }
                    .clickable(
                        role = Role.Button,
                        onClick = onDismiss,
                    ),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = null,
                    tint = textColor,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

/**
 * Structured loading, empty, or error state card with primary and optional secondary actions.
 *
 * Mirrors iOS `GoatErrorStateView` / `GoatEmptyStateView` (`GoatChromeComponents.swift:694-790`)
 * action controls (`GoatPrimaryButton`, `GoatSecondaryButton`) inside an expanded card
 * (`GoatTokens.swift:193`, `GoatTokens.ExpandedCardRadius`).
 * Android deviations: preserves the existing `GoatStateCard` signature and card container,
 * marks [headline] as a TalkBack heading, and uses 48dp ripple buttons.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun GoatStateCard(
    icon: ImageVector,
    headline: String,
    detail: String,
    primaryLabel: String? = null,
    onPrimaryClick: (() -> Unit)? = null,
    secondaryLabel: String? = null,
    onSecondaryClick: (() -> Unit)? = null,
    isLoading: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    GoatCard(
        modifier = modifier.fillMaxWidth(),
        radius = GoatTokens.ExpandedCardRadius,
        contentPadding = PaddingValues(24.dp),
    ) {
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (isLoading) {
                CircularProgressIndicator(
                    color = colors.primary,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(24.dp),
                )
            } else {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = colors.icon,
                    modifier = Modifier.size(26.dp),
                )
            }
            Text(
                text = headline,
                style = GoatType.HeaderTitle,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                text = detail,
                style = GoatType.Body,
                color = colors.foregroundMuted,
            )
            if ((primaryLabel != null && onPrimaryClick != null) ||
                (secondaryLabel != null && onSecondaryClick != null)
            ) {
                Spacer(modifier = Modifier.height(2.dp))
                // Wraps to a second line instead of squeezing a long label (narrow width, large font).
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (primaryLabel != null && onPrimaryClick != null) {
                        GoatPrimaryButton(
                            text = primaryLabel,
                            onClick = onPrimaryClick,
                        )
                    }
                    if (secondaryLabel != null && onSecondaryClick != null) {
                        GoatSecondaryButton(
                            text = secondaryLabel,
                            onClick = onSecondaryClick,
                        )
                    }
                }
            }
        }
    }
}

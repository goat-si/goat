package si.goat.mobile.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatRadius
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatType
import si.goat.mobile.ui.theme.hairline
import si.goat.mobile.ui.theme.iconMuted

private const val DisabledSlotAlpha = 0.45f

/**
 * Flat opaque GOAT card container with a 1dp border and continuous rounded corners.
 *
 * Mirrors iOS `View.goatCardStyle(_:radius:)` (`GoatTokens.swift:270-279`).
 * Android deviations: when [onClick] is supplied, enforces the 48dp minimum touch target
 * ([GoatLayout.MinTouchTarget]), exposes [Role.Button], and uses platform ripple press state.
 */
@Composable
fun GoatCard(
    modifier: Modifier = Modifier,
    radius: Dp = GoatRadius.Card,
    contentPadding: PaddingValues = PaddingValues(GoatLayout.CardPadding),
    containerColor: Color = GoatTheme.colors.card,
    onClick: (() -> Unit)? = null,
    onClickLabel: String? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(radius)
    val cardModifier = modifier
        .then(
            if (onClick != null) {
                Modifier.sizeIn(
                    minWidth = GoatLayout.MinTouchTarget,
                    minHeight = GoatLayout.MinTouchTarget,
                )
            } else {
                Modifier
            },
        )
        .clip(shape)
        .background(containerColor, shape)
        .then(
            if (onClick != null) {
                Modifier.clickable(
                    role = Role.Button,
                    onClickLabel = onClickLabel,
                    onClick = onClick,
                )
            } else {
                Modifier
            },
        )
        .border(GoatLayout.BorderWidth, colors.border, shape)
        .padding(contentPadding)

    Column(
        modifier = cardModifier,
        content = content,
    )
}

/**
 * Inset-grouped list section with optional header title/trailing slot and optional footer caption.
 *
 * Mirrors iOS `RNInsetListSection` (`WorkspaceCardPrimitives.swift:101-153`): 24dp radius
 * ([GoatRadius.InsetSection]), `groupedCard` opaque fill, and 1dp `border`.
 * Android deviations: marks [title] as a TalkBack heading via `semantics { heading() }`.
 */
@Composable
fun GoatInsetSection(
    modifier: Modifier = Modifier,
    title: String? = null,
    footer: String? = null,
    trailing: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val containerShape = RoundedCornerShape(GoatRadius.InsetSection)

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (title != null || trailing != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (title != null) {
                    Text(
                        text = title,
                        style = GoatType.Caption.copy(fontWeight = FontWeight.Medium),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .semantics { heading() },
                    )
                } else {
                    Spacer(modifier = Modifier.weight(1f))
                }
                trailing?.invoke()
            }
        }

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(containerShape)
                .background(colors.groupedCard, containerShape)
                .border(GoatLayout.BorderWidth, colors.border, containerShape),
            content = content,
        )

        if (footer != null) {
            Text(
                text = footer,
                style = GoatType.Caption.copy(fontSize = 12.sp, lineHeight = 16.sp),
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 12.dp),
            )
        }
    }
}

/**
 * Flat list/choice row for inset sections and cards with optional leading/trailing slots,
 * selection checkmark, and bottom hairline divider.
 *
 * Mirrors iOS `GoatFlatChoiceRow` (`WorkspaceCardPrimitives.swift:258-306`) with the 70% border
 * hairline from `RNWorkspaceSurfaces.borderSubtle` (`WorkspaceCardPrimitives.swift:25-28`,
 * `GoatTokens.swift:181-184`).
 * Android deviations: uses the 48dp minimum touch height (iOS uses 44pt), platform ripple press
 * state, and optional [leading]/[trailing] slots and [enabled] state.
 */
@Composable
fun GoatListRow(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    selected: Boolean = false,
    showDivider: Boolean = false,
    enabled: Boolean = true,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val titleColor = if (enabled) colors.foreground else colors.iconMuted
    val subtitleColor = if (enabled) colors.foregroundMuted else colors.iconMuted
    val checkColor = if (enabled) colors.primary else colors.iconMuted

    val containerModifier = modifier
        .fillMaxWidth()
        .then(
            if (selected) {
                Modifier.semantics { this.selected = true }
            } else {
                Modifier
            },
        )
        .then(
            if (onClick != null) {
                Modifier
                    .sizeIn(
                        minWidth = GoatLayout.MinTouchTarget,
                        minHeight = GoatLayout.MinTouchTarget,
                    )
                    .clickable(
                        enabled = enabled,
                        role = Role.Button,
                        onClick = onClick,
                    )
            } else {
                Modifier.heightIn(min = GoatLayout.MinTouchTarget)
            },
        )

    Column(modifier = containerModifier) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatLayout.MinTouchTarget)
                .padding(horizontal = 16.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (leading != null) {
                Box(modifier = Modifier.alpha(if (enabled) 1f else DisabledSlotAlpha)) {
                    leading()
                }
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = title,
                    style = GoatType.Body.copy(
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                    color = titleColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (subtitle != null) {
                    Text(
                        text = subtitle,
                        style = GoatType.Caption,
                        color = subtitleColor,
                    )
                }
            }

            if (trailing != null) {
                Box(modifier = Modifier.alpha(if (enabled) 1f else DisabledSlotAlpha)) {
                    trailing()
                }
            }

            if (selected) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = checkColor,
                    modifier = Modifier.size(14.dp),
                )
            }
        }

        if (showDivider) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 16.dp)
                    .height(GoatLayout.HairlineWidth)
                    .background(colors.hairline),
            )
        }
    }
}

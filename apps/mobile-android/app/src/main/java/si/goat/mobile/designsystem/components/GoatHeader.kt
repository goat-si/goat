package si.goat.mobile.designsystem.components

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

private const val DISABLED_ALPHA = 0.45f

// Tight circular halo for 38dp header buttons so Skia's blur stays inside the 16dp edge inset
// without clipping against the screen edge or header boundary.
internal val HeaderCircleShadowRadius = 8.dp
internal val HeaderCircleShadowOffsetY = 2.dp

// Space between a 48dp touch slot's edge and the 38dp circle centred in it.
private val HeaderSlotInset = (GoatLayout.MinTouchTarget - GoatLayout.HeaderActionButtonSize) / 2

/**
 * Floating circular header action button rendered with an [ImageVector].
 *
 * Mirrors the trailing action button in iOS `WorkspaceTabHeader` (`WorkspaceTabHeader.swift:56-76`):
 * a 38dp ([GoatLayout.HeaderActionButtonSize]) [goatFloatingSurface] circle with an 18dp
 * ([GoatLayout.HeaderIconSize]) glyph tinted `colors.icon`.
 *
 * Android deviations: centres the 38dp circle inside a 48dp ([GoatLayout.MinTouchTarget]) touch
 * target with an unbounded circular Material ripple, exposes [contentDescription] on the clickable
 * node for TalkBack, and renders the disabled state with `iconMuted` tint at 0.45 alpha.
 *
 * [selected] marks a toggled action (RN `AppBarAction.selected`): the circle fills with `primary`
 * and the glyph turns `onPrimary`, and TalkBack reads it as selected. [destructive] (RN
 * `AppBarAction.destructive`) tints the glyph `danger`.
 */
@Composable
fun GoatHeaderCircleButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    selected: Boolean = false,
    destructive: Boolean = false,
) {
    GoatHeaderCircleButtonFrame(
        contentDescription = contentDescription,
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        selected = selected,
        destructive = destructive,
    ) { tint ->
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(GoatLayout.HeaderIconSize),
        )
    }
}

/**
 * Floating circular header action button rendered with a drawable resource.
 *
 * Mirrors iOS `WorkspaceTabHeader` (`WorkspaceTabHeader.swift:56-76`); see the [ImageVector]
 * overload for geometry and Android behaviour notes.
 */
@Composable
fun GoatHeaderCircleButton(
    @DrawableRes iconRes: Int,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    selected: Boolean = false,
    destructive: Boolean = false,
) {
    GoatHeaderCircleButtonFrame(
        contentDescription = contentDescription,
        onClick = onClick,
        modifier = modifier,
        enabled = enabled,
        selected = selected,
        destructive = destructive,
    ) { tint ->
        Icon(
            painter = painterResource(id = iconRes),
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(GoatLayout.HeaderIconSize),
        )
    }
}

@Composable
private fun GoatHeaderCircleButtonFrame(
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier,
    enabled: Boolean,
    selected: Boolean,
    destructive: Boolean,
    iconContent: @Composable (tint: Color) -> Unit,
) {
    val colors = GoatTheme.colors
    val tint = when {
        !enabled -> colors.iconMuted
        selected -> colors.onPrimary
        destructive -> colors.danger
        else -> colors.icon
    }
    val interactionSource = remember { MutableInteractionSource() }

    Box(
        modifier = modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .semantics {
                this.contentDescription = contentDescription
                if (selected) this.selected = true
            }
            .clickable(
                interactionSource = interactionSource,
                indication = ripple(bounded = false, radius = GoatLayout.MinTouchTarget / 2),
                enabled = enabled,
                role = Role.Button,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        val circleModifier = Modifier
            .size(GoatLayout.HeaderActionButtonSize)
            .let {
                if (enabled) it else it.graphicsLayer {
                    alpha = DISABLED_ALPHA
                    clip = false
                }
            }
            .goatFloatingSurface(
                colors = colors,
                shape = CircleShape,
                shadowRadius = HeaderCircleShadowRadius,
                shadowOffsetY = HeaderCircleShadowOffsetY,
            )
            .then(if (selected) Modifier.background(colors.primary, CircleShape) else Modifier)

        Box(
            modifier = circleModifier,
            contentAlignment = Alignment.Center,
        ) {
            iconContent(tint)
        }
    }
}

/**
 * Solid circular account avatar button displaying up to two uppercased initials.
 *
 * Mirrors the leading account button in iOS `WorkspaceTabHeader` (`WorkspaceTabHeader.swift:34-51`):
 * a 38dp ([GoatLayout.HeaderActionButtonSize]) `primary` circle with `onPrimary` [GoatType.Avatar]
 * text.
 *
 * Android deviations: centres the 38dp circle inside a 48dp ([GoatLayout.MinTouchTarget]) touch
 * target with an unbounded circular Material ripple and exposes [contentDescription] for TalkBack.
 */
@Composable
fun GoatAccountAvatarButton(
    initials: String,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val formattedInitials = initials.trim().take(2).uppercase()
    val interactionSource = remember { MutableInteractionSource() }

    Box(
        modifier = modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .semantics { this.contentDescription = contentDescription }
            .clickable(
                interactionSource = interactionSource,
                indication = ripple(bounded = false, radius = GoatLayout.MinTouchTarget / 2),
                role = Role.Button,
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(GoatLayout.HeaderActionButtonSize)
                .clip(CircleShape)
                .background(colors.primary, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = formattedInitials,
                style = GoatType.Avatar,
                color = colors.onPrimary,
                maxLines = 1,
                softWrap = false,
                // The button already announces contentDescription; the initials are decorative.
                modifier = Modifier.clearAndSetSemantics { },
            )
        }
    }
}

/**
 * Shared 52dp top tab header with symmetrical leading and trailing 48dp slots and zero bottom
 * divider, keeping chrome stable across tab switches.
 *
 * Mirrors iOS `WorkspaceTabHeader` (`WorkspaceTabHeader.swift:32-81`):
 * - Background `colors.screen` (`:80`), height [GoatLayout.HeaderHeight] (52dp, `:79`),
 *   horizontal padding [GoatLayout.ScreenHorizontalPadding] (16dp, `:78`), row spacing
 *   [GoatLayout.HeaderSpacing] (8dp, `:33`).
 * - When [trailing] is `null`, an empty 48dp slot is preserved so [center] stays optically centred.
 *
 * Android deviations: applies [windowInsets] via `windowInsetsPadding` on the `screen`-filled
 * container for edge-to-edge status bar inset handling and uses 48dp leading/trailing slots.
 */
@Composable
fun GoatTabHeader(
    leading: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    trailing: (@Composable () -> Unit)? = null,
    windowInsets: WindowInsets = WindowInsets.statusBars,
    center: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors

    Box(
        modifier = modifier
            .zIndex(1f)
            .fillMaxWidth()
            .background(colors.screen)
            .windowInsetsPadding(windowInsets),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatLayout.HeaderHeight)
                // The 38dp circles sit centred in 48dp touch slots; pull the row out by the 5dp
                // difference so their visible edge lands 16dp from the screen edge, as on iOS
                // (WorkspaceTabHeader.swift:78).
                .padding(horizontal = GoatLayout.ScreenHorizontalPadding - HeaderSlotInset),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(GoatLayout.HeaderSpacing),
        ) {
            Box(
                modifier = Modifier.sizeIn(
                    minWidth = GoatLayout.MinTouchTarget,
                    minHeight = GoatLayout.MinTouchTarget,
                ),
                contentAlignment = Alignment.CenterStart,
            ) {
                leading()
            }

            Box(
                modifier = Modifier.weight(1f),
                contentAlignment = Alignment.Center,
            ) {
                center()
            }

            Box(
                modifier = Modifier.sizeIn(
                    minWidth = GoatLayout.MinTouchTarget,
                    minHeight = GoatLayout.MinTouchTarget,
                ),
                contentAlignment = Alignment.CenterEnd,
            ) {
                if (trailing != null) {
                    trailing()
                }
            }
        }
    }
}

/**
 * Single-line header title for the `center` slot of [GoatTabHeader].
 *
 * Mirrors iOS `GoatTokens.Typography.headerTitle` (`GoatTokens.swift:232`) with `foreground` ink
 * and single-line ellipsis truncation. Exposes `heading()` semantics for TalkBack navigation.
 */
@Composable
fun GoatHeaderTitle(
    text: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = text,
        style = GoatType.HeaderTitle,
        color = GoatTheme.colors.foreground,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.semantics { heading() },
    )
}

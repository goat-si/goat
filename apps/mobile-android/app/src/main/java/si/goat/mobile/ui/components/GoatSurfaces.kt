package si.goat.mobile.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared recessed-precision surface primitive so a theme lane can restyle elevated capsules,
 * menus, and cards in one place (`DESIGN.md` PHIL-01, PHIL-03).
 */
@Composable
fun GoatSurface(
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(GoatTokens.CardRadius),
    elevated: Boolean = false,
    containerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Unspecified,
    borderWidth: Dp = GoatTokens.BorderWidth,
    shadowElevation: Dp = Dp.Unspecified,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val resolvedContainer = when {
        containerColor != Color.Unspecified -> containerColor
        elevated && colors.isDark -> colors.groupedCard
        else -> colors.card
    }
    val resolvedContent = if (contentColor != Color.Unspecified) contentColor else colors.foreground
    val resolvedBorder = when {
        borderColor != Color.Unspecified -> borderColor
        elevated -> colors.border.copy(alpha = if (colors.isDark) 0.68f else 0.85f)
        else -> colors.border
    }
    val resolvedElevation = when {
        shadowElevation != Dp.Unspecified -> shadowElevation
        elevated -> if (colors.isDark) 6.dp else 3.dp
        else -> 0.dp
    }
    Surface(
        modifier = modifier,
        shape = shape,
        color = resolvedContainer,
        contentColor = resolvedContent,
        border = if (borderWidth > 0.dp && resolvedBorder != Color.Transparent) {
            BorderStroke(borderWidth, resolvedBorder)
        } else {
            null
        },
        shadowElevation = resolvedElevation,
        content = content,
    )
}

/** Clickable [GoatSurface] preserving native Material ripple and TalkBack semantics. */
@Composable
fun GoatSurface(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    shape: Shape = RoundedCornerShape(GoatTokens.CardRadius),
    elevated: Boolean = false,
    containerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Unspecified,
    borderWidth: Dp = GoatTokens.BorderWidth,
    shadowElevation: Dp = Dp.Unspecified,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    val resolvedContainer = when {
        containerColor != Color.Unspecified -> containerColor
        elevated && colors.isDark -> colors.groupedCard
        else -> colors.card
    }
    val resolvedContent = if (contentColor != Color.Unspecified) contentColor else colors.foreground
    val resolvedBorder = when {
        borderColor != Color.Unspecified -> borderColor
        elevated -> colors.border.copy(alpha = if (colors.isDark) 0.68f else 0.85f)
        else -> colors.border
    }
    val resolvedElevation = when {
        shadowElevation != Dp.Unspecified -> shadowElevation
        elevated -> if (colors.isDark) 6.dp else 3.dp
        else -> 0.dp
    }
    Surface(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier,
        shape = shape,
        color = resolvedContainer,
        contentColor = resolvedContent,
        border = if (borderWidth > 0.dp && resolvedBorder != Color.Transparent) {
            BorderStroke(borderWidth, resolvedBorder)
        } else {
            null
        },
        shadowElevation = resolvedElevation,
        content = content,
    )
}

/**
 * Shared rounded pill/chip surface for attachment chips, metadata pills, and inline controls.
 */
@Composable
fun GoatPill(
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(20.dp),
    containerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Unspecified,
    borderWidth: Dp = GoatTokens.BorderWidth,
    horizontalPadding: Dp = 12.dp,
    verticalPadding: Dp = 6.dp,
    content: @Composable RowScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val resolvedContainer = if (containerColor != Color.Unspecified) containerColor else colors.groupedCard
    val resolvedContent = if (contentColor != Color.Unspecified) contentColor else colors.foreground
    val resolvedBorder = if (borderColor != Color.Unspecified) borderColor else colors.border
    GoatSurface(
        modifier = modifier,
        shape = shape,
        containerColor = resolvedContainer,
        contentColor = resolvedContent,
        borderColor = resolvedBorder,
        borderWidth = borderWidth,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = horizontalPadding, vertical = verticalPadding),
            verticalAlignment = Alignment.CenterVertically,
            content = content,
        )
    }
}

/** Clickable [GoatPill] enforcing Android's 48dp minimum touch target height. */
@Composable
fun GoatPill(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    shape: Shape = RoundedCornerShape(20.dp),
    containerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Unspecified,
    borderWidth: Dp = GoatTokens.BorderWidth,
    horizontalPadding: Dp = 12.dp,
    verticalPadding: Dp = 6.dp,
    content: @Composable RowScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val resolvedContainer = if (containerColor != Color.Unspecified) containerColor else colors.groupedCard
    val resolvedContent = if (contentColor != Color.Unspecified) contentColor else colors.foreground
    val resolvedBorder = if (borderColor != Color.Unspecified) borderColor else colors.border
    GoatSurface(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget),
        shape = shape,
        containerColor = resolvedContainer,
        contentColor = resolvedContent,
        borderColor = resolvedBorder,
        borderWidth = borderWidth,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = horizontalPadding, vertical = verticalPadding),
            verticalAlignment = Alignment.CenterVertically,
            content = content,
        )
    }
}

/**
 * Shared 48dp touch-target circular action button wrapping a crisp [circleSize] ink circle
 * (matching the floating composer's Send / Stop / Resume action geometry while keeping Material
 * ripple, opaque disabled contrast, and TalkBack semantics).
 */
@Composable
fun GoatCircleIconButton(
    onClick: () -> Unit,
    contentDescription: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    circleSize: Dp = 32.dp,
    containerColor: Color = Color.Unspecified,
    disabledContainerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    disabledContentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Transparent,
    content: @Composable BoxScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    val activeBg = if (containerColor != Color.Unspecified) containerColor else colors.primary
    val inactiveBg = if (disabledContainerColor != Color.Unspecified) {
        disabledContainerColor
    } else {
        colors.groupedCard
    }
    val activeFg = if (contentColor != Color.Unspecified) contentColor else colors.onPrimary
    val inactiveFg = if (disabledContentColor != Color.Unspecified) {
        disabledContentColor
    } else {
        colors.foregroundTertiary
    }
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = CircleShape,
        color = Color.Transparent,
        modifier = modifier
            .size(GoatTokens.MinTouchTarget)
            .semantics {
                this.role = Role.Button
                this.contentDescription = contentDescription
            },
    ) {
        Box(contentAlignment = Alignment.Center) {
            Surface(
                shape = CircleShape,
                color = if (enabled) activeBg else inactiveBg,
                contentColor = if (enabled) activeFg else inactiveFg,
                border = if (borderColor != Color.Transparent) {
                    BorderStroke(GoatTokens.BorderWidth, borderColor)
                } else {
                    null
                },
                modifier = Modifier.size(circleSize),
            ) {
                Box(contentAlignment = Alignment.Center, content = content)
            }
        }
    }
}

/** Convenience overload rendering a centered [ImageVector] inside [GoatCircleIconButton]. */
@Composable
fun GoatCircleIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    circleSize: Dp = 32.dp,
    iconSize: Dp = 18.dp,
    containerColor: Color = Color.Unspecified,
    disabledContainerColor: Color = Color.Unspecified,
    contentColor: Color = Color.Unspecified,
    disabledContentColor: Color = Color.Unspecified,
    borderColor: Color = Color.Transparent,
) {
    val colors = GoatTheme.colors
    val activeFg = if (contentColor != Color.Unspecified) contentColor else colors.onPrimary
    val inactiveFg = if (disabledContentColor != Color.Unspecified) {
        disabledContentColor
    } else {
        colors.foregroundTertiary
    }
    GoatCircleIconButton(
        onClick = onClick,
        contentDescription = contentDescription,
        modifier = modifier,
        enabled = enabled,
        circleSize = circleSize,
        containerColor = containerColor,
        disabledContainerColor = disabledContainerColor,
        contentColor = activeFg,
        disabledContentColor = inactiveFg,
        borderColor = borderColor,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = if (enabled) activeFg else inactiveFg,
            modifier = Modifier.size(iconSize),
        )
    }
}

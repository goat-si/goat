package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

private const val DisabledAlpha = 0.45f
private val ButtonIconSize: Dp = 14.dp
private val IconButtonGlyphSize: Dp = 18.dp
private val ChipTrailingIconSize: Dp = 11.dp

@Composable
fun GoatPrimaryButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    fullWidth: Boolean = false,
    maxLines: Int = 1,
) {
    val colors = GoatTheme.colors
    val backgroundColor = if (enabled) colors.primary else colors.navSelectedIndicator
    val contentColor = if (enabled) colors.onPrimary else colors.iconMuted
    val borderColor = if (enabled) null else colors.border

    GoatCapsuleButtonBody(
        text = text,
        onClick = onClick,
        backgroundColor = backgroundColor,
        contentColor = contentColor,
        borderColor = borderColor,
        horizontalPadding = 16.dp,
        icon = icon,
        enabled = enabled,
        fullWidth = fullWidth,
        maxLines = maxLines,
        modifier = modifier,
    )
}

@Composable
fun GoatSecondaryButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    destructive: Boolean = false,
    fullWidth: Boolean = false,
) {
    val colors = GoatTheme.colors
    val backgroundColor = if (enabled) colors.groupedCard else colors.screen
    val contentColor = when {
        !enabled -> colors.iconMuted
        destructive -> colors.danger
        else -> colors.foreground
    }

    GoatCapsuleButtonBody(
        text = text,
        onClick = onClick,
        backgroundColor = backgroundColor,
        contentColor = contentColor,
        borderColor = colors.border,
        horizontalPadding = 14.dp,
        icon = icon,
        enabled = enabled,
        fullWidth = fullWidth,
        modifier = modifier,
    )
}

@Composable
fun GoatPillButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    enabled: Boolean = true,
    destructive: Boolean = false,
    fullWidth: Boolean = false,
    maxLines: Int = 1,
) {
    val colors = GoatTheme.colors
    val contentColor = if (destructive) colors.danger else colors.foreground

    GoatCapsuleButtonBody(
        text = text,
        onClick = onClick,
        backgroundColor = colors.groupedCard,
        contentColor = contentColor,
        borderColor = null,
        horizontalPadding = 14.dp,
        icon = icon,
        enabled = enabled,
        fullWidth = fullWidth,
        alphaWhenDisabled = DisabledAlpha,
        maxLines = maxLines,
        modifier = modifier,
    )
}

@Composable
fun GoatIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    destructive: Boolean = false,
    bordered: Boolean = true,
) {
    val colors = GoatTheme.colors
    val backgroundColor = if (bordered && !enabled) colors.screen else colors.groupedCard
    val tint = when {
        bordered && !enabled -> colors.iconMuted
        destructive -> colors.danger
        else -> colors.icon
    }
    val visualAlpha = if (!bordered && !enabled) DisabledAlpha else 1f

    Box(
        modifier = modifier
            .size(GoatLayout.MinTouchTarget)
            .alpha(visualAlpha)
            .clip(CircleShape)
            .background(backgroundColor, CircleShape)
            .semantics { this.contentDescription = contentDescription }
            .clickable(
                enabled = enabled,
                role = Role.Button,
                onClick = onClick,
            )
            .then(
                if (bordered) {
                    Modifier.border(GoatLayout.BorderWidth, colors.border, CircleShape)
                } else {
                    Modifier
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(IconButtonGlyphSize),
        )
    }
}

@Composable
fun GoatChip(
    label: String,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    enabled: Boolean = true,
    glass: Boolean = false,
    trailingIcon: ImageVector? = null,
    leading: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.Chip)
    val labelColor = if (selected) colors.onPrimary else colors.foreground
    val trailingTint = if (selected) colors.onPrimary else colors.iconMuted

    val outerModifier = modifier
        .then(
            if (onClick != null) {
                Modifier
                    .semantics { this.selected = selected }
                    .sizeIn(
                        minWidth = GoatLayout.MinTouchTarget,
                        minHeight = GoatLayout.MinTouchTarget,
                    )
                    .clip(shape)
                    .clickable(
                        enabled = enabled,
                        role = Role.Button,
                        onClick = onClick,
                    )
            } else {
                Modifier.heightIn(min = GoatLayout.MinTouchTarget)
            },
        )
        .alpha(if (enabled) 1f else DisabledAlpha)

    val pillSurfaceModifier = if (glass && !selected) {
        Modifier.goatFloatingSurface(colors, shape)
    } else {
        Modifier
            .clip(shape)
            .background(if (selected) colors.primary else colors.card, shape)
            .then(
                if (selected) {
                    Modifier
                } else {
                    Modifier.border(GoatLayout.BorderWidth, colors.border, shape)
                },
            )
    }

    Box(
        modifier = outerModifier,
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = pillSurfaceModifier
                .heightIn(min = GoatLayout.ChipMinHeight)
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            leading?.invoke()
            Text(
                text = label,
                style = GoatType.Chip,
                color = labelColor,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (trailingIcon != null) {
                Icon(
                    imageVector = trailingIcon,
                    contentDescription = null,
                    tint = trailingTint,
                    modifier = Modifier.size(ChipTrailingIconSize),
                )
            }
        }
    }
}

@Composable
fun GoatSegmentedControl(
    options: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val trackShape = RoundedCornerShape(GoatRadius.SegmentedTrack)
    val segmentShape = RoundedCornerShape(GoatRadius.Segment)

    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val count = options.size.coerceAtLeast(1)
        val share = (maxWidth - GoatLayout.SegmentedPadding * (count + 1)) / count
        val overflows = share < GoatLayout.MinTouchTarget
        GoatSegmentedTrack(options, selectedIndex, onSelect, overflows, trackShape, segmentShape)
    }
}

@Composable
private fun GoatSegmentedTrack(
    options: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    overflows: Boolean,
    trackShape: Shape,
    segmentShape: Shape,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(trackShape)
            .background(colors.groupedCard, trackShape)
            .then(if (overflows) Modifier.horizontalScroll(rememberScrollState()) else Modifier)
            .padding(horizontal = GoatLayout.SegmentedPadding)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(GoatLayout.SegmentedPadding),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        options.forEachIndexed { index, option ->
            val isActive = index == selectedIndex
            Box(
                modifier = Modifier
                    .then(if (overflows) Modifier else Modifier.weight(1f))
                    .sizeIn(
                        minWidth = GoatLayout.MinTouchTarget,
                        minHeight = GoatLayout.MinTouchTarget,
                    )
                    .selectable(
                        selected = isActive,
                        role = Role.Tab,
                        onClick = { onSelect(index) },
                    )
                    .padding(vertical = GoatLayout.SegmentedPadding),
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatLayout.SegmentMinHeight)
                        .clip(segmentShape)
                        .then(
                            if (isActive) {
                                Modifier.background(colors.card, segmentShape)
                            } else {
                                Modifier
                            },
                        )
                        .padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = option,
                        style = GoatType.Segment.copy(
                            fontWeight = if (isActive) FontWeight.SemiBold else FontWeight.Medium,
                        ),
                        color = if (isActive) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun GoatCapsuleButtonBody(
    text: String,
    onClick: () -> Unit,
    backgroundColor: Color,
    contentColor: Color,
    borderColor: Color?,
    horizontalPadding: Dp,
    icon: ImageVector?,
    enabled: Boolean,
    fullWidth: Boolean,
    modifier: Modifier = Modifier,
    alphaWhenDisabled: Float = 1f,
    maxLines: Int = 1,
) {
    val visualAlpha = if (enabled) 1f else alphaWhenDisabled
    Row(
        modifier = modifier
            .then(if (fullWidth) Modifier.fillMaxWidth() else Modifier)
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .alpha(visualAlpha)
            .clip(CircleShape)
            .background(backgroundColor, CircleShape)
            .clickable(
                enabled = enabled,
                role = Role.Button,
                onClick = onClick,
            )
            .then(
                if (borderColor != null) {
                    Modifier.border(GoatLayout.BorderWidth, borderColor, CircleShape)
                } else {
                    Modifier
                },
            )
            .padding(horizontal = horizontalPadding, vertical = if (maxLines > 1) 8.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
    ) {
        if (icon != null) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = contentColor,
                modifier = Modifier.size(ButtonIconSize),
            )
        }
        Text(
            text = text,
            style = GoatType.Pill,
            color = contentColor,
            maxLines = maxLines,
            textAlign = if (maxLines > 1) TextAlign.Center else null,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

package si.goat.mobile.designsystem.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

enum class GoatEmptyStateVariant {
    PLAIN,
    CARD,
}

/**
 * Shared opaque card container matching native iOS `.goatCardStyle` and RN
 * `rounded-[14px] border border-border bg-card` (ThreadsTerminalsView.tsx:120-128).
 */
@Composable
fun GoatSurfaceCard(
    modifier: Modifier = Modifier,
    containerColor: Color = GoatTheme.colors.card,
    contentPadding: PaddingValues = PaddingValues(12.dp),
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = containerColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(contentPadding),
            content = content,
        )
    }
}

/**
 * Shared empty state surface matching RN `EmptyState` (`components/ui/EmptyState.tsx:8-67`)
 * and native iOS `ThreadsMessageView` / `ThreadsTerminalsView.emptyState`.
 */
@Composable
fun GoatEmptyState(
    title: String,
    detail: String,
    modifier: Modifier = Modifier,
    variant: GoatEmptyStateVariant = GoatEmptyStateVariant.PLAIN,
    icon: ImageVector? = null,
    actionLabel: String? = null,
    actionIcon: ImageVector? = null,
    onAction: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    when (variant) {
        GoatEmptyStateVariant.PLAIN -> {
            Column(
                modifier = modifier
                    .fillMaxWidth()
                    .padding(horizontal = 32.dp, vertical = 32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                if (icon != null) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier
                            .padding(bottom = 12.dp)
                            .size(24.dp),
                    )
                }
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    textAlign = TextAlign.Center,
                )
                Text(
                    text = detail,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(top = 8.dp),
                )
                if (actionLabel != null && onAction != null) {
                    Spacer(modifier = Modifier.height(20.dp))
                    GoatPrimaryPillButton(
                        label = actionLabel,
                        leadingIcon = actionIcon,
                        onClick = onAction,
                    )
                }
            }
        }

        GoatEmptyStateVariant.CARD -> {
            GoatSurfaceCard(
                modifier = modifier,
                contentPadding = PaddingValues(20.dp),
            ) {
                if (icon != null) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier
                            .padding(bottom = 10.dp)
                            .size(20.dp),
                    )
                }
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                )
                Text(
                    text = detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(top = 8.dp),
                )
                if (actionLabel != null && onAction != null) {
                    Spacer(modifier = Modifier.height(16.dp))
                    GoatPrimaryPillButton(
                        label = actionLabel,
                        leadingIcon = actionIcon,
                        onClick = onAction,
                    )
                }
            }
        }
    }
}

/**
 * Calm list skeleton matching RN `ResumeSafeThreadListSkeleton` (`HomeScreen.tsx:890`)
 * and iOS `GoatLoadingSkeletonView` (`ThreadsTabView.swift:284`).
 */
@Composable
fun GoatThreadListSkeleton(
    label: String,
    rowCount: Int = 6,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .semantics(mergeDescendants = true) { contentDescription = label }
            .padding(top = 8.dp),
    ) {
        repeat(rowCount) { index ->
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                val primaryFraction = when (index % 3) {
                    0 -> 0.68f
                    1 -> 0.54f
                    else -> 0.76f
                }
                Box(
                    modifier = Modifier
                        .fillMaxWidth(primaryFraction)
                        .height(14.dp)
                        .clip(RoundedCornerShape(7.dp))
                        .background(colors.groupedCard),
                )
                Box(
                    modifier = Modifier
                        .fillMaxWidth(0.42f)
                        .height(11.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(colors.groupedCard),
                )
            }
            if (index < rowCount - 1) {
                HorizontalDivider(
                    thickness = GoatTokens.BorderWidth,
                    color = colors.divider,
                    modifier = Modifier.padding(horizontal = 20.dp),
                )
            }
        }
    }
}

/**
 * Shared capsule filter chip with tabular count and optional attention dot matching RN
 * `ThreadsTerminalsView` (`ThreadsTerminalsView.tsx:220-268`) and iOS `ThreadsTerminalsView.filterChip`.
 */
@Composable
fun GoatCountFilterChip(
    label: String,
    count: Int,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    showAttentionDot: Boolean = false,
) {
    val colors = GoatTheme.colors
    val container = if (selected) colors.primary else colors.card
    val border = if (selected) colors.primary else colors.border
    val labelColor = if (selected) colors.onPrimary else colors.foreground
    val countColor = if (selected) colors.onPrimary else colors.foregroundMuted
    val dotColor = if (selected) colors.onPrimary else colors.focus

    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) {
                contentDescription = "$label $count"
                this.selected = selected
            }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = CircleShape,
            color = container,
            border = BorderStroke(GoatTokens.BorderWidth, border),
        ) {
            Row(
                modifier = Modifier
                    .heightIn(min = 38.dp)
                    .padding(horizontal = 14.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (showAttentionDot) {
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .clip(CircleShape)
                            .background(dotColor),
                    )
                }
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontSize = 13.sp,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    ),
                    color = labelColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = count.toString(),
                    style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                    color = countColor,
                    maxLines = 1,
                )
            }
        }
    }
}

/** Neutral monochrome primary pill button keeping a 48dp minimum touch target. */
@Composable
fun GoatPrimaryPillButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    compact: Boolean = false,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    GoatPillButtonCore(
        label = label,
        containerColor = if (enabled) colors.primary else colors.groupedCard,
        contentColor = if (enabled) colors.onPrimary else colors.foregroundMuted,
        leadingIcon = leadingIcon,
        compact = compact,
        enabled = enabled,
        onClick = onClick,
        modifier = modifier,
    )
}

/** Neutral monochrome secondary pill button keeping a 48dp minimum touch target. */
@Composable
fun GoatSecondaryPillButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    compact: Boolean = false,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    GoatPillButtonCore(
        label = label,
        containerColor = colors.secondarySurface,
        contentColor = if (enabled) colors.onSecondarySurface else colors.foregroundMuted,
        leadingIcon = leadingIcon,
        compact = compact,
        enabled = enabled,
        onClick = onClick,
        modifier = modifier,
    )
}

@Composable
private fun GoatPillButtonCore(
    label: String,
    containerColor: Color,
    contentColor: Color,
    leadingIcon: ImageVector?,
    compact: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics(mergeDescendants = true) { contentDescription = label }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = CircleShape,
            color = containerColor,
        ) {
            Row(
                modifier = Modifier
                    .heightIn(min = if (compact) 36.dp else 44.dp)
                    .padding(
                        horizontal = if (compact) 14.dp else 18.dp,
                        vertical = if (compact) 8.dp else 10.dp,
                    ),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (leadingIcon != null) {
                    Icon(
                        imageVector = leadingIcon,
                        contentDescription = null,
                        tint = contentColor,
                        modifier = Modifier.size(if (compact) 15.dp else 17.dp),
                    )
                }
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontSize = if (compact) 12.sp else 14.sp,
                        fontWeight = FontWeight.SemiBold,
                    ),
                    color = contentColor,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

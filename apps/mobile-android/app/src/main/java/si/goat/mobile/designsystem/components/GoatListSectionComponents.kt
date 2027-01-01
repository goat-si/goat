package si.goat.mobile.designsystem.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Shared hairline section divider / collapsible shelf header matching RN `ThreadListV2Section`
 * (`features/threads/thread-list-v2-section.tsx:7-91`) and native iOS `ThreadListSectionLabel`
 * (`apps/mobile-ios/Sources/Features/Threads/ThreadListSectionViews.swift:4-34`).
 */
@Composable
fun GoatListSectionHeader(
    label: String,
    modifier: Modifier = Modifier,
    snoozedTone: Boolean = false,
    expanded: Boolean? = null,
    disabled: Boolean = false,
    accessibilityLabel: String? = null,
    accessibilityHint: String? = null,
    onToggle: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val labelColor = if (snoozedTone) colors.foregroundMuted else colors.foregroundTertiary
    val lineColor = if (snoozedTone) colors.primary.copy(alpha = 0.20f) else colors.border
    val isInteractive = expanded != null && onToggle != null

    val rowModifier = modifier
        .fillMaxWidth()
        .then(
            if (isInteractive) {
                Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .clickable(
                        enabled = !disabled,
                        role = Role.Button,
                        onClickLabel = accessibilityHint,
                        onClick = onToggle!!,
                    )
                    .describedAs(state = stringResource(if (expanded == true) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                    .semantics(mergeDescendants = true) {
                        accessibilityLabel?.let { contentDescription = it }
                    }
                    .padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 0.dp)
            } else {
                Modifier.padding(start = 20.dp, end = if (trailing != null) 8.dp else 20.dp, top = 14.dp, bottom = 4.dp)
            },
        )
        .alpha(if (disabled) 0.5f else 1f)

    Row(
        modifier = rowModifier,
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium.copy(
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
            ),
            color = labelColor,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        HorizontalDivider(
            modifier = Modifier.weight(1f),
            thickness = GoatTokens.BorderWidth,
            color = lineColor,
        )
        if (expanded != null) {
            Icon(
                imageVector = Icons.Rounded.KeyboardArrowDown,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier
                    .size(16.dp)
                    .rotate(if (expanded) 180f else 0f),
            )
        }
        trailing?.invoke()
    }
}

/**
 * Shared dashed-border footer button matching RN `ThreadListV2ShowMoreRow`
 * (`features/threads/thread-list-v2-group-rows.tsx:117-150`) and native iOS `ThreadListPagingRow`
 * (`ThreadListSectionViews.swift:78-113`).
 */
@Composable
fun GoatDashedFooterButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    busy: Boolean = false,
    accessibilityHint: String? = null,
    /** Stands at the right end, with [label] at the left one. */
    trailing: String? = null,
) {
    val colors = GoatTheme.colors
    val borderColor = colors.border
    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 4.dp)
            .heightIn(min = GoatTokens.MinTouchTarget)
            .alpha(if (busy) 0.6f else 1f)
            .clickable(
                enabled = !busy,
                role = Role.Button,
                onClickLabel = accessibilityHint,
                onClick = onClick,
            )
            .semantics(mergeDescendants = true) {
                contentDescription = listOfNotNull(label, trailing).joinToString(", ")
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.MinTouchTarget),
        ) {
            val strokePx = 1.dp.toPx()
            val radiusPx = 8.dp.toPx()
            drawRoundRect(
                color = borderColor,
                cornerRadius = CornerRadius(radiusPx, radiusPx),
                style = Stroke(
                    width = strokePx,
                    pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 3.dp.toPx())),
                ),
            )
        }
        val style = MaterialTheme.typography.labelMedium.copy(fontSize = 12.sp, fontWeight = FontWeight.Medium)
        Row(
            modifier = Modifier.then(if (trailing == null) Modifier else Modifier.fillMaxWidth()).padding(horizontal = 16.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label, Modifier.weight(1f, fill = trailing != null), color = colors.foregroundMuted, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (trailing != null) Text(trailing, Modifier.padding(start = 12.dp), color = colors.foregroundTertiary, style = style, maxLines = 1)
        }
    }
}
